use super::*;
use crate::core::{
    CodexArchiveState, CodexTotals, codex_archive_state, codex_rollout_source, codex_segment_ids,
};
#[cfg(test)]
use std::cell::Cell;
use std::collections::VecDeque;

#[cfg(test)]
thread_local! { static CODEX_LINEAGE_GRAPH_BUILDS: Cell<usize> = const { Cell::new(0) }; }

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CodexLineageGate {
    #[default]
    Eligible,
    Unsafe,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CodexLineageDecision {
    Root,
    ParentAbsent,
    ParentReady(crate::core::CodexTotals),
    Unsafe,
}

/// Longest ancestor chain a parent baseline is resolved through.
const CODEX_MAX_LINEAGE_DEPTH: usize = 64;

struct CodexLineageNode {
    path: String,
    session_id: Option<String>,
    parent_id: Option<String>,
    candidate_index: Option<usize>,
    may_infer_missing_parent: bool,
    may_author_parent: bool,
    initially_unsafe: bool,
}

struct CodexLineageGraph {
    nodes: Vec<CodexLineageNode>,
    session_owners: HashMap<String, Vec<usize>>,
    /// Continuation logs of a paginated thread, keyed by the thread ID that
    /// only its unsuffixed rollout owns.
    thread_segments: HashMap<String, Vec<usize>>,
    parent_indices: Vec<Option<usize>>,
    gates: Vec<CodexLineageGate>,
    candidate_node_indices: Vec<usize>,
    ordered_candidate_indices: Vec<usize>,
}

impl CodexLineageGraph {
    fn new(cache: &CostUsageCache, candidates: Option<&[CodexPreparedCandidate]>) -> Self {
        #[cfg(test)]
        CODEX_LINEAGE_GRAPH_BUILDS.with(|builds| builds.set(builds.get() + 1));
        let candidate_paths = candidates
            .into_iter()
            .flatten()
            .map(|candidate| candidate.path.to_string_lossy().to_string())
            .collect::<HashSet<_>>();
        let mut cached_paths = cache
            .files
            .keys()
            .filter(|path| !candidate_paths.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        cached_paths.sort();

        let mut nodes = Vec::with_capacity(cached_paths.len() + candidate_paths.len());
        for path in cached_paths {
            let usage = &cache.files[&path];
            let uses_parent = codex_usage_uses_parent(usage);
            let locally_inferred = codex_fork_uses_local_inference(usage);
            nodes.push(CodexLineageNode {
                path,
                session_id: usage.codex_session_id.clone(),
                parent_id: uses_parent
                    .then(|| usage.codex_forked_from_id.clone())
                    .flatten(),
                candidate_index: None,
                may_infer_missing_parent: locally_inferred,
                may_author_parent: !locally_inferred && !usage.codex_unresolved_fork_parent,
                initially_unsafe: usage.codex_unresolved_fork_parent,
            });
        }

        let mut candidate_node_indices = Vec::new();
        if let Some(candidates) = candidates {
            candidate_node_indices.reserve(candidates.len());
            for (candidate_index, candidate) in candidates.iter().enumerate() {
                let cached = cache
                    .files
                    .get(&candidate.path.to_string_lossy().to_string());
                let cached_identity_matches = cached.is_some_and(|usage| {
                    let Ok(metadata) = fs::metadata(&candidate.path) else {
                        return false;
                    };
                    let expected = usage.codex_file_identity.as_deref();
                    let actual = JsonlScanner::codex_file_identity(&candidate.path, &metadata);
                    codex_file_identity_matches(expected, actual.as_deref())
                });
                let metadata_owns_identity = candidate.session_metadata.session_id.is_some();
                let uses_parent = if metadata_owns_identity {
                    candidate.session_metadata.lineage.uses_parent_baseline()
                        || candidate.session_metadata.forked_from_id.is_some()
                } else if cached_identity_matches {
                    cached.is_some_and(super::codex_usage_uses_parent)
                } else {
                    candidate.session_metadata.lineage.uses_parent_baseline()
                        || candidate.session_metadata.forked_from_id.is_some()
                };
                let session_id = candidate.session_metadata.session_id.clone().or_else(|| {
                    cached_identity_matches
                        .then(|| cached.and_then(|usage| usage.codex_session_id.clone()))
                        .flatten()
                });
                let parent_id = if metadata_owns_identity {
                    candidate.session_metadata.forked_from_id.clone()
                } else {
                    candidate
                        .session_metadata
                        .forked_from_id
                        .clone()
                        .or_else(|| {
                            (cached_identity_matches && uses_parent)
                                .then(|| {
                                    cached.and_then(|usage| usage.codex_forked_from_id.clone())
                                })
                                .flatten()
                        })
                };
                // Freshly read identity-bearing metadata owns this candidate's
                // current lineage state. Retain cached lineage flags only when
                // the bounded metadata read could not establish an identity.
                let cached_fallback = if metadata_owns_identity {
                    None
                } else {
                    cached_identity_matches.then_some(cached).flatten()
                };
                nodes.push(CodexLineageNode {
                    path: candidate.path.to_string_lossy().to_string(),
                    session_id,
                    parent_id: uses_parent.then_some(parent_id).flatten(),
                    candidate_index: Some(candidate_index),
                    may_infer_missing_parent: candidate.session_metadata.is_subagent
                        || cached_fallback.is_some_and(super::codex_fork_uses_local_inference),
                    may_author_parent: cached_fallback.is_none_or(|usage| {
                        !super::codex_fork_uses_local_inference(usage)
                            && !usage.codex_unresolved_fork_parent
                    }),
                    initially_unsafe: cached_fallback
                        .is_some_and(|usage| usage.codex_unresolved_fork_parent),
                });
                candidate_node_indices.push(nodes.len() - 1);
            }
        }

        let mut session_owners = HashMap::<String, Vec<usize>>::new();
        let mut thread_segments = HashMap::<String, Vec<usize>>::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(session_id) = node.session_id.as_ref() {
                if let Some((thread, segment)) = codex_segment_ids(Path::new(&node.path))
                    && segment == session_id
                {
                    thread_segments
                        .entry(thread.to_string())
                        .or_default()
                        .push(index);
                }
                session_owners
                    .entry(session_id.clone())
                    .or_default()
                    .push(index);
            }
        }

        let mut gates = nodes
            .iter()
            .map(|node| {
                if node.initially_unsafe {
                    CodexLineageGate::Unsafe
                } else {
                    CodexLineageGate::Eligible
                }
            })
            .collect::<Vec<_>>();
        for owners in session_owners.values().filter(|owners| owners.len() > 1) {
            for &index in owners {
                gates[index] = CodexLineageGate::Unsafe;
            }
        }

        let mut parent_indices = vec![None; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            let Some(parent_id) = node.parent_id.as_ref() else {
                continue;
            };
            match session_owners.get(parent_id) {
                Some(owners) if owners.len() == 1 => parent_indices[index] = Some(owners[0]),
                Some(_) => {
                    gates[index] = CodexLineageGate::Unsafe;
                }
                None if !node.may_infer_missing_parent => {
                    gates[index] = CodexLineageGate::Unsafe;
                }
                None => {}
            }
        }

        // This single topological pass both rejects cycles/unsafe ancestry and
        // orders candidates. Cached-parent validation consumes the same gates.
        let mut completed = vec![false; nodes.len()];
        let mut ordered_candidate_indices = Vec::with_capacity(candidate_node_indices.len());
        let mut children = vec![Vec::new(); nodes.len()];
        let mut ready = VecDeque::new();
        for (index, parent) in parent_indices.iter().enumerate() {
            match parent {
                Some(parent_index) => children[*parent_index].push(index),
                None if gates[index] == CodexLineageGate::Eligible => ready.push_back(index),
                None => {}
            }
        }
        while let Some(index) = ready.pop_front() {
            if completed[index] || gates[index] == CodexLineageGate::Unsafe {
                continue;
            }
            completed[index] = true;
            if let Some(candidate_index) = nodes[index].candidate_index {
                ordered_candidate_indices.push(candidate_index);
            }
            if nodes[index].may_author_parent {
                for child in &children[index] {
                    if gates[*child] == CodexLineageGate::Eligible {
                        ready.push_back(*child);
                    }
                }
            }
        }

        for index in 0..nodes.len() {
            if !completed[index] {
                gates[index] = CodexLineageGate::Unsafe;
                if let Some(candidate_index) = nodes[index].candidate_index {
                    ordered_candidate_indices.push(candidate_index);
                }
            }
        }

        Self {
            nodes,
            session_owners,
            thread_segments,
            parent_indices,
            gates,
            candidate_node_indices,
            ordered_candidate_indices,
        }
    }

    fn unique_owner(&self, session_id: &str) -> Result<Option<usize>, ()> {
        match self.session_owners.get(session_id).map(Vec::as_slice) {
            None | Some([]) => Ok(None),
            Some([index]) => Ok(Some(*index)),
            Some(_) => Err(()),
        }
    }

    /// Continuation logs of the thread that `owner_index` started.
    fn segments_of(&self, owner_index: usize) -> &[usize] {
        self.nodes[owner_index]
            .session_id
            .as_ref()
            .and_then(|thread| self.thread_segments.get(thread))
            .map_or(&[], Vec::as_slice)
    }

    /// Logs that can hold a thread's counters at `cutoff`: the rollout that
    /// owns the thread ID, then every segment not known to start after it.
    fn thread_logs(
        &self,
        cache: &CostUsageCache,
        owner_index: usize,
        cutoff: Option<&str>,
    ) -> Vec<usize> {
        let starts_after_cutoff = |index: usize| {
            cache
                .files
                .get(&self.nodes[index].path)
                .and_then(|usage| usage.codex_fork_timestamp.as_deref())
                .zip(cutoff)
                .and_then(|(start, cutoff)| JsonlScanner::codex_timestamp_cmp(start, cutoff))
                .is_some_and(std::cmp::Ordering::is_gt)
        };
        let segments = self.segments_of(owner_index).iter().copied();
        std::iter::once(owner_index)
            .chain(segments.filter(|&index| !starts_after_cutoff(index)))
            .collect()
    }

    fn archive_state(&self, index: usize) -> CodexArchiveState {
        codex_archive_state(Path::new(&self.nodes[index].path))
    }

    fn apply_candidate_plan(
        &self,
        candidates: &mut Vec<CodexPreparedCandidate>,
        sessions_dirs: &[PathBuf],
        range: &CostUsageDayRange,
    ) -> Vec<String> {
        if !candidates.is_empty() {
            for (candidate_index, candidate) in candidates.iter_mut().enumerate() {
                let node_index = self.candidate_node_indices[candidate_index];
                candidate.lineage_gate = self.gates[node_index];
                candidate.parent_owner_expected = self.parent_indices[node_index].is_some();
            }

            let mut remaining = candidates.drain(..).map(Some).collect::<Vec<_>>();
            for candidate_index in &self.ordered_candidate_indices {
                candidates.push(
                    remaining[*candidate_index]
                        .take()
                        .expect("candidate is ordered once"),
                );
            }
        }

        // Keep the complete graph for parent resolution, but invalidate only
        // unsafe cached nodes in the active range or in the ancestor closure
        // required to resolve an active node.
        let mut relevant = vec![false; self.nodes.len()];
        let mut pending = VecDeque::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if super::is_codex_path_in_scan_window(Path::new(&node.path), sessions_dirs, range) {
                relevant[index] = true;
                pending.push_back(index);
            }
        }
        while let Some(index) = pending.pop_front() {
            let Some(parent_id) = self.nodes[index].parent_id.as_deref() else {
                continue;
            };
            if let Some(owners) = self.session_owners.get(parent_id) {
                for &owner in owners {
                    if !relevant[owner] {
                        relevant[owner] = true;
                        pending.push_back(owner);
                    }
                }
            }
        }

        self.nodes
            .iter()
            .zip(&self.gates)
            .enumerate()
            .filter(|(index, (node, gate))| {
                relevant[*index]
                    && node.candidate_index.is_none()
                    && **gate == CodexLineageGate::Unsafe
                    && !node.initially_unsafe
                    // Upstream keeps archived rows; their parent may be gone. A
                    // state that cannot be told keeps them too: an archived
                    // child's days cannot be rebuilt from its `.zst`.
                    && codex_archive_state(Path::new(&node.path)) == CodexArchiveState::NotArchived
            })
            .map(|(_, (node, _))| node.path.clone())
            .collect()
    }
}

pub(super) struct CodexLineagePlanner {
    graph: Option<CodexLineageGraph>,
}

impl CodexLineagePlanner {
    pub(super) fn new(cache: &CostUsageCache) -> Self {
        Self {
            graph: Self::needs_graph(cache, None).then(|| CodexLineageGraph::new(cache, None)),
        }
    }

    pub(super) fn plan_candidates_by_lineage(
        cache: &CostUsageCache,
        candidates: &mut Vec<CodexPreparedCandidate>,
        sessions_dirs: &[PathBuf],
        range: &CostUsageDayRange,
    ) -> (Self, Vec<String>) {
        let graph = Self::needs_graph(cache, Some(candidates))
            .then(|| CodexLineageGraph::new(cache, Some(candidates)));
        let unsafe_paths = graph.as_ref().map_or_else(Vec::new, |graph| {
            graph.apply_candidate_plan(candidates, sessions_dirs, range)
        });
        (Self { graph }, unsafe_paths)
    }

    fn needs_graph(cache: &CostUsageCache, candidates: Option<&[CodexPreparedCandidate]>) -> bool {
        cache.files.values().any(super::codex_usage_uses_parent)
            || candidates.is_some_and(|items| {
                items.iter().any(|candidate| {
                    candidate.session_metadata.lineage.uses_parent_baseline()
                        || candidate.session_metadata.forked_from_id.is_some()
                })
            })
    }

    #[cfg(test)]
    pub(crate) fn reset_graph_build_count() {
        CODEX_LINEAGE_GRAPH_BUILDS.with(|count| count.set(0));
    }
    #[cfg(test)]
    pub(crate) fn graph_build_count() -> usize {
        CODEX_LINEAGE_GRAPH_BUILDS.with(Cell::get)
    }

    fn graph(&self) -> Option<&CodexLineageGraph> {
        self.graph.as_ref()
    }

    pub(super) fn cached_usage_is_safe(
        &self,
        cache: &CostUsageCache,
        usage: &CostUsageFileUsage,
    ) -> bool {
        let locally_resolved = super::codex_fork_uses_local_inference(usage);
        match self.decision_for_usage(cache, usage) {
            CodexLineageDecision::Root => true,
            CodexLineageDecision::ParentAbsent => locally_resolved,
            CodexLineageDecision::ParentReady(baseline) => {
                !locally_resolved && !self.segments_changed_baseline(usage, &baseline)
            }
            CodexLineageDecision::Unsafe => false,
        }
    }

    /// Whether a cached fork of a continued thread was billed against other
    /// counters than its parent's logs now give. A segment can be scanned after
    /// the fork, which then has to be counted again.
    fn segments_changed_baseline(
        &self,
        usage: &CostUsageFileUsage,
        baseline: &CodexTotals,
    ) -> bool {
        let parent_has_segments = self
            .graph()
            .zip(usage.codex_forked_from_id.as_deref())
            .and_then(|(graph, parent)| {
                let owner_index = graph.unique_owner(parent).ok()??;
                Some(!graph.segments_of(owner_index).is_empty())
            })
            .unwrap_or(false);
        parent_has_segments
            && !usage
                .codex_fork_accounting_state
                .as_ref()
                .is_some_and(|state| {
                    state.inherited_totals.as_ref() == Some(baseline)
                        || continuation_raised_baseline(state, baseline)
                })
    }

    pub(super) fn decision_for_scan(
        &self,
        cache: &CostUsageCache,
        uses_parent: bool,
        gate: CodexLineageGate,
        parent_id: Option<&str>,
        fork_timestamp: Option<&str>,
        parent_owner_expected: bool,
    ) -> CodexLineageDecision {
        if gate == CodexLineageGate::Unsafe {
            return CodexLineageDecision::Unsafe;
        }
        if !uses_parent {
            return CodexLineageDecision::Root;
        }
        parent_id.map_or(CodexLineageDecision::Unsafe, |parent_id| {
            self.resolve_parent(cache, parent_id, fork_timestamp, parent_owner_expected)
        })
    }

    pub(super) fn decision_for_usage(
        &self,
        cache: &CostUsageCache,
        usage: &CostUsageFileUsage,
    ) -> CodexLineageDecision {
        if usage.codex_unresolved_fork_parent {
            return CodexLineageDecision::Unsafe;
        }
        if !super::codex_usage_uses_parent(usage) {
            return CodexLineageDecision::Root;
        }
        usage
            .codex_forked_from_id
            .as_deref()
            .map_or(CodexLineageDecision::Unsafe, |parent_id| {
                self.resolve_parent(
                    cache,
                    parent_id,
                    usage.codex_fork_timestamp.as_deref(),
                    false,
                )
            })
    }

    /// Resolve one parent identity through the persisted graph. Absence is
    /// distinct from ambiguity and transitive unsafety so local inference is
    /// allowed only when no owner exists at all.
    fn resolve_parent(
        &self,
        cache: &CostUsageCache,
        parent_session_id: &str,
        child_fork_timestamp: Option<&str>,
        parent_owner_expected: bool,
    ) -> CodexLineageDecision {
        let Some(graph) = self.graph() else {
            return CodexLineageDecision::Unsafe;
        };
        let node_index = match graph.unique_owner(parent_session_id) {
            Ok(None) if !parent_owner_expected => return CodexLineageDecision::ParentAbsent,
            Ok(None) | Err(()) => return CodexLineageDecision::Unsafe,
            Ok(Some(index)) => index,
        };
        // An archived parent has no plain file, so nothing here proves its cached
        // counters reach this fork. Treat it as absent: a cached child keeps its
        // validated baseline, and a new child must prove the baseline from its
        // own replay (`archived_parent_baseline`). A parent whose archive state
        // cannot be told is treated the same way, so a cached child's days are
        // not dropped, and it never supplies a baseline to a new child.
        // The same holds when a segment that can cover the fork is archived.
        if graph
            .thread_logs(cache, node_index, child_fork_timestamp)
            .into_iter()
            .any(|index| graph.archive_state(index) != CodexArchiveState::NotArchived)
        {
            return CodexLineageDecision::ParentAbsent;
        }
        self.thread_baseline_at_depth(cache, node_index, child_fork_timestamp, 0, false)
            .map_or(
                CodexLineageDecision::Unsafe,
                CodexLineageDecision::ParentReady,
            )
    }

    /// Cached counters of an archived parent at a child's fork time, from a
    /// complete parse of its plain file. Growth after that parse and before the
    /// archive leaves the same cache, so the caller must check them against the
    /// counters the child replays before it bills against them.
    pub(super) fn archived_parent_baseline(
        &self,
        cache: &CostUsageCache,
        parent_session_id: Option<&str>,
        child_fork_timestamp: Option<&str>,
    ) -> Option<crate::core::CodexTotals> {
        let graph = self.graph()?;
        let node_index = graph.unique_owner(parent_session_id?).ok()??;
        if !graph
            .thread_logs(cache, node_index, child_fork_timestamp)
            .into_iter()
            .any(|index| graph.archive_state(index) == CodexArchiveState::Archived)
        {
            return None;
        }
        self.thread_baseline_at_depth(cache, node_index, child_fork_timestamp, 0, true)
    }

    /// Whether a fork's parent is cached and one of its logs is archived, or an
    /// archive state cannot be told. A cached baseline of such a child is tied
    /// to the physical file that replayed or resolved it, as nothing live can
    /// recheck it.
    pub(super) fn parent_may_be_archived(&self, parent_session_id: Option<&str>) -> bool {
        self.graph()
            .zip(parent_session_id)
            .and_then(|(graph, parent)| {
                let node_index = graph.unique_owner(parent).ok()??;
                Some(
                    std::iter::once(node_index)
                        .chain(graph.segments_of(node_index).iter().copied())
                        .any(|index| graph.archive_state(index) != CodexArchiveState::NotArchived),
                )
            })
            .unwrap_or(false)
    }

    /// Cumulative counters of one parent thread at a descendant's fork time.
    /// The segments of a continued thread carry one running counter, so the log
    /// with the latest token row at or before the fork holds them. A log whose
    /// counters at the fork cannot be told leaves the thread unresolved.
    fn thread_baseline_at_depth(
        &self,
        cache: &CostUsageCache,
        owner_index: usize,
        child_fork_timestamp: Option<&str>,
        depth: usize,
        archived_parent: bool,
    ) -> Option<CodexTotals> {
        let mut latest: Option<(&str, &CodexTotals)> = None;
        let mut origin = None;
        for index in self
            .graph()?
            .thread_logs(cache, owner_index, child_fork_timestamp)
        {
            let is_segment = index != owner_index;
            let log = self.validated_log(cache, index, depth, archived_parent, is_segment)?;
            match log.counters_at(child_fork_timestamp?)? {
                LogCounters::Own(timestamp, totals) => {
                    let order = latest.map_or(Some(std::cmp::Ordering::Greater), |(last, _)| {
                        JsonlScanner::codex_timestamp_cmp(timestamp, last)
                    })?;
                    match order {
                        std::cmp::Ordering::Greater => latest = Some((timestamp, totals)),
                        std::cmp::Ordering::Equal if latest.is_some_and(|(_, t)| t != totals) => {
                            return None;
                        }
                        _ => {}
                    }
                }
                LogCounters::Inherited(totals) if !is_segment => origin = Some(totals),
                LogCounters::Inherited(_) | LogCounters::Empty => {}
            }
        }
        latest.map(|(_, totals)| totals).or(origin).cloned()
    }

    /// One log of a parent thread whose cached counters may be used. Ancestors
    /// are revalidated on the way up, and a chain deeper than
    /// [`CODEX_MAX_LINEAGE_DEPTH`] stays unresolved.
    fn validated_log<'a>(
        &self,
        cache: &'a CostUsageCache,
        node_index: usize,
        depth: usize,
        archived_parent: bool,
        is_segment: bool,
    ) -> Option<ValidatedLog<'a>> {
        if depth >= CODEX_MAX_LINEAGE_DEPTH {
            return None;
        }
        let graph = self.graph()?;
        let node = graph.nodes.get(node_index)?;
        if graph.gates[node_index] == CodexLineageGate::Unsafe || !node.may_author_parent {
            return None;
        }
        let usage = cache.files.get(&node.path)?;
        if usage.codex_unresolved_fork_parent
            || usage.codex_token_timestamps_monotonic != Some(true)
            || super::codex_fork_uses_local_inference(usage)
        {
            return None;
        }

        let fork_origin = if super::codex_usage_uses_parent(usage) {
            let state = usage.codex_fork_accounting_state.as_ref()?;
            let inherited = state.inherited_totals.as_ref()?;
            let parent_index = graph.parent_indices[node_index]?;
            let baseline = self.thread_baseline_at_depth(
                cache,
                parent_index,
                usage.codex_fork_timestamp.as_deref(),
                depth + 1,
                false,
            )?;
            if &baseline != inherited
                && !(is_segment && continuation_raised_baseline(state, &baseline))
            {
                return None;
            }
            Some((state, inherited))
        } else {
            None
        };

        // An archived parent has no plain file to stat. Only the direct parent of
        // a child that checks the result against its own replay may use the
        // cached counters, and only from a complete parse. Archived ancestors
        // stay unresolved, as on main when the parent file is gone.
        match codex_archive_state(Path::new(&node.path)) {
            CodexArchiveState::Archived => {
                if !archived_parent || depth > 0 || usage.parsed_bytes.unwrap_or(0) < usage.size {
                    return None;
                }
            }
            CodexArchiveState::Unknown => return None,
            CodexArchiveState::NotArchived => {
                let metadata = fs::metadata(&node.path).ok()?;
                let expected_identity = usage.codex_file_identity.as_ref()?;
                let actual_identity =
                    JsonlScanner::codex_file_identity(Path::new(&node.path), &metadata)?;
                if expected_identity != &actual_identity {
                    return None;
                }
                let size = file_len_i64(&metadata);
                if usage.mtime_unix_ms != system_time_to_unix_ms(metadata.modified().ok())
                    || usage.size != size
                    || usage.parsed_bytes.unwrap_or(0) < size
                {
                    return None;
                }
            }
        }

        Some(ValidatedLog { usage, fork_origin })
    }
}

/// Whether a paginated continuation billed from counters at or above its
/// parent's: the parser raises such a baseline from the log's own first row.
fn continuation_raised_baseline(state: &CodexForkAccountingState, baseline: &CodexTotals) -> bool {
    state.history_base_thread_id.is_some()
        && state.history_base_thread_id != state.forked_from_id
        && state.inherited_totals.as_ref().is_some_and(|inherited| {
            inherited.input >= baseline.input
                && inherited.cached >= baseline.cached
                && inherited.output >= baseline.output
        })
}

struct ValidatedLog<'a> {
    usage: &'a CostUsageFileUsage,
    fork_origin: Option<(&'a CodexForkAccountingState, &'a CodexTotals)>,
}

/// What one log says about its thread's counters at a cutoff.
enum LogCounters<'a> {
    /// Its last token row, at or before the cutoff.
    Own(&'a str, &'a CodexTotals),
    /// No token row yet: a fork still at the counters it inherited.
    Inherited(&'a CodexTotals),
    /// No token row and nothing inherited; another log holds the counters.
    Empty,
}

impl<'a> ValidatedLog<'a> {
    /// `None` when the log does not prove its counters at `cutoff`, as when it
    /// has token rows on both sides of it: only its last counters are cached.
    fn counters_at(&self, cutoff: &str) -> Option<LogCounters<'a>> {
        let usage = self.usage;
        let last_token_timestamp = usage.codex_last_token_timestamp.as_deref();
        if let Some(last) = last_token_timestamp
            && JsonlScanner::codex_timestamp_cmp(last, cutoff)
                .is_some_and(std::cmp::Ordering::is_le)
        {
            return Some(LogCounters::Own(last, usage.last_totals.as_ref()?));
        }
        if self.fork_origin.is_none() && last_token_timestamp.is_none() {
            return Some(LogCounters::Empty);
        }

        // No token snapshot of this fork exists at the descendant's cutoff, so
        // its counters are still the origin it inherited when it forked.
        let (state, inherited) = self.fork_origin?;
        let forked_before_cutoff = usage.codex_fork_timestamp.as_deref().is_some_and(|forked| {
            JsonlScanner::codex_timestamp_cmp(forked, cutoff).is_some_and(std::cmp::Ordering::is_le)
        });
        let first_own_token_after_cutoff = last_token_timestamp.is_none()
            || state.first_token_timestamp.as_deref().is_some_and(|first| {
                JsonlScanner::codex_timestamp_cmp(cutoff, first)
                    .is_some_and(std::cmp::Ordering::is_lt)
            });
        (forked_before_cutoff && first_own_token_after_cutoff)
            .then_some(LogCounters::Inherited(inherited))
    }
}

impl CodexLineageDecision {
    pub(super) fn accounting_mode(
        &self,
        matching_cached_state: Option<&CodexForkAccountingState>,
        metadata: &CodexSessionMetadata,
        paginated_continuation: bool,
    ) -> CodexAccountingMode {
        match self {
            Self::Root => CodexAccountingMode::Standard,
            Self::Unsafe => CodexAccountingMode::Unresolved,
            Self::ParentReady(baseline) => {
                let replaces_cached_state = matching_cached_state.is_some_and(|state| {
                    state.locally_resolved || state.inherited_totals.as_ref() != Some(baseline)
                });
                CodexAccountingMode::Baseline {
                    baseline: baseline.clone(),
                    paginated_continuation,
                    provenance: CodexBaselineProvenance::ValidatedParent {
                        replaces_cached_state,
                    },
                }
            }
            Self::ParentAbsent => {
                if let Some(state) = matching_cached_state.filter(|state| !state.locally_resolved)
                    && let Some(baseline) = state.inherited_totals.clone()
                {
                    return CodexAccountingMode::Baseline {
                        baseline,
                        paginated_continuation,
                        provenance: CodexBaselineProvenance::CachedValidatedParent,
                    };
                }
                if metadata.is_subagent {
                    CodexAccountingMode::InferSubagent {
                        start_ordinal: metadata.subagent_history_start_ordinal,
                    }
                } else {
                    CodexAccountingMode::Unresolved
                }
            }
        }
    }
}

pub(super) fn cached_codex_file_is_fresh(
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
    entry: &CostUsageFileUsage,
    cache_covers_range: bool,
    mtime_unix_ms: i64,
    size: i64,
) -> bool {
    cache_covers_range
        && !entry.codex_unresolved_fork_parent
        && entry.mtime_unix_ms == mtime_unix_ms
        && entry.size == size
        && codex_scan_target_size(entry) == size
        && entry.parsed_bytes.unwrap_or(0) >= size
        && planner.cached_usage_is_safe(cache, entry)
}

/// Whether a cached append cursor may be resumed on the current file. A legacy
/// entry cached before identities existed may resume. A cached identity must
/// match the current one: a current identity that cannot be read is no proof
/// of the same file, so the file is reparsed.
pub(super) fn codex_identity_allows_resume(cached: Option<&str>, current: Option<&str>) -> bool {
    cached.is_none_or(|cached| current == Some(cached))
}

pub(super) fn codex_file_identity_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    expected
        .zip(actual)
        .is_some_and(|(expected, actual)| expected == actual)
}

/// Whether an archived rollout's cached entry is terminally truncated. The
/// `.zst` decode has no byte cursor, so a pass stopped by the decompressed
/// cap — or an unterminated tail — stores `parsed_bytes == 0` and can never
/// advance. Its partial day coverage stays billed; no pending work is queued.
pub(super) fn codex_archived_entry_is_truncated(usage: &CostUsageFileUsage) -> bool {
    usage.codex_archived == Some(true) && usage.parsed_bytes == Some(0)
}

pub(super) fn cached_codex_file_is_complete_for_range(
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
    path_key: &str,
    range: &CostUsageDayRange,
) -> bool {
    JsonlScanner::cache_covers_range(cache, range)
        && cache.files.get(path_key).is_some_and(|usage| {
            // An archived rollout's plain path has no file; its `.zst` twin
            // supplies the metadata and identity the entry was cached with.
            let Some((source_path, metadata)) = codex_rollout_source(Path::new(path_key)) else {
                return false;
            };
            let identity_matches = codex_file_identity_matches(
                usage.codex_file_identity.as_deref(),
                JsonlScanner::codex_file_identity(&source_path, &metadata).as_deref(),
            );
            let size = file_len_i64(&metadata);
            identity_matches
                && usage.mtime_unix_ms == system_time_to_unix_ms(metadata.modified().ok())
                && usage.size == size
                && codex_scan_target_size(usage) == size
                && (usage.parsed_bytes.unwrap_or(0) >= size
                    || codex_archived_entry_is_truncated(usage))
                && !usage.codex_unresolved_fork_parent
                // Reconsider locally inferred children after this pass has
                // had a chance to discover and cache their parent.
                && !super::codex_fork_uses_local_inference(usage)
                && planner.cached_usage_is_safe(cache, usage)
        })
}

/// Process cached local-inference children after all other candidates. A
/// parent discovered in this pass must enter the cache before its unchanged
/// child can decide whether the inferred baseline is still authoritative.
pub(super) fn defer_codex_locally_inferred_candidates(
    candidates: &mut Vec<CodexScanCandidate>,
    cache: &CostUsageCache,
) {
    if candidates.len() < 2 {
        return;
    }

    let mut other = Vec::with_capacity(candidates.len());
    let mut locally_inferred = Vec::new();
    for candidate in candidates.drain(..) {
        let path_key = candidate.path.to_string_lossy();
        if cache
            .files
            .get(path_key.as_ref())
            .is_some_and(super::codex_fork_uses_local_inference)
        {
            locally_inferred.push(candidate);
        } else {
            other.push(candidate);
        }
    }
    other.extend(locally_inferred);
    candidates.extend(other);
}

pub(super) fn invalidate_codex_unsafe_lineage(cache: &mut CostUsageCache, paths: &[String]) {
    for path in paths {
        let Some(usage) = cache.files.get_mut(path) else {
            continue;
        };
        usage.days.clear();
        usage.codex_request_split.clear();
        usage.parsed_bytes = Some(0);
        usage.codex_scan_target_size = None;
        usage.last_model = None;
        usage.last_totals = None;
        usage.codex_token_timestamps_monotonic = None;
        usage.codex_last_token_timestamp = None;
        usage.codex_fork_accounting_state = None;
        usage.codex_unresolved_fork_parent = true;
    }
}

/// Give paths already in the durable queue their saved turn before newly
/// discovered dirty paths. The scanner appends unfinished paths after this
/// pass, making the queue a round-robin cursor instead of a newest-first loop.
pub(super) fn prioritize_codex_pending_candidates(
    candidates: &mut Vec<CodexScanCandidate>,
    pending_paths: &[String],
) {
    if pending_paths.is_empty() || candidates.len() < 2 {
        return;
    }

    let mut pending = Vec::with_capacity(candidates.len());
    let mut fresh = Vec::with_capacity(candidates.len());
    for candidate in candidates.drain(..) {
        let key = candidate.path.to_string_lossy();
        if pending_paths
            .iter()
            .any(|path| path.as_str() == key.as_ref())
        {
            pending.push(candidate);
        } else {
            fresh.push(candidate);
        }
    }
    pending.extend(fresh);
    candidates.extend(pending);
}

/// Return the persisted logical end of a Codex parse. Older cache entries did
/// not have a frozen target, so their physical size remains the safe fallback.
pub(super) fn codex_scan_target_size(usage: &CostUsageFileUsage) -> i64 {
    usage.codex_scan_target_size.unwrap_or(usage.size).max(0)
}

/// A cached prefix is resumable toward its original target when the target is
/// still present in the current file. The caller separately validates the
/// byte-boundary/parser-state invariants before using the cursor.
pub(super) fn codex_resumable_scan_target_size(
    metadata_size: i64,
    usage: &CostUsageFileUsage,
) -> Option<i64> {
    let parsed_bytes = usage.parsed_bytes.unwrap_or(usage.size).max(0);
    let target_size = codex_scan_target_size(usage);
    (parsed_bytes < target_size && target_size <= metadata_size).then_some(target_size)
}

/// Whether a logically complete prefix still has physical bytes that must be
/// revisited. This is the catch-up cursor for a growing rollout or a retained
/// incomplete tail.
pub(super) fn codex_logical_target_has_unconsumed_tail(
    metadata_size: i64,
    usage: &CostUsageFileUsage,
) -> bool {
    let parsed_bytes = usage.parsed_bytes.unwrap_or(usage.size).max(0);
    let target_size = codex_scan_target_size(usage);
    parsed_bytes < metadata_size || target_size < metadata_size
}

/// Whether a completed empty fragment has no parser state worth resuming.
pub(super) fn codex_cached_entry_is_complete_empty_fragment(usage: &CostUsageFileUsage) -> bool {
    usage.days.is_empty()
        && usage.parsed_bytes == Some(usage.size)
        && usage.codex_scan_target_size == Some(usage.size)
        && usage.last_model.is_none()
        && usage.last_totals.is_none()
        && usage.codex_last_token_timestamp.is_none()
        && usage.codex_token_timestamps_monotonic != Some(false)
}
