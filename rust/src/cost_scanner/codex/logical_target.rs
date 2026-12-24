use super::*;
use crate::core::{
    CodexArchiveState, CodexTotals, codex_archive_state, codex_rollout_source, codex_segment_ids,
};
#[cfg(test)]
use std::cell::Cell;
use std::collections::VecDeque;

mod thread_baseline;
use thread_baseline::{ThreadBaselines, continuation_raised_baseline, is_paginated_continuation};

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
    fn thread_logs<'a>(
        &'a self,
        cache: &'a CostUsageCache,
        owner_index: usize,
        cutoff: Option<&'a str>,
    ) -> impl Iterator<Item = usize> + 'a {
        std::iter::once(owner_index).chain(self.thread_segments_at(cache, owner_index, cutoff))
    }

    /// Segments of a thread not known to start after `cutoff`.
    fn thread_segments_at<'a>(
        &'a self,
        cache: &'a CostUsageCache,
        owner_index: usize,
        cutoff: Option<&'a str>,
    ) -> impl Iterator<Item = usize> + 'a {
        let starts_after_cutoff = move |index: usize| {
            cache
                .files
                .get(&self.nodes[index].path)
                .and_then(|usage| usage.codex_fork_timestamp.as_deref())
                .zip(cutoff)
                .and_then(|(start, cutoff)| JsonlScanner::codex_timestamp_cmp(start, cutoff))
                .is_some_and(std::cmp::Ordering::is_gt)
        };
        self.segments_of(owner_index)
            .iter()
            .copied()
            .filter(move |&index| !starts_after_cutoff(index))
    }

    /// Whether a thread, or one it was forked from, was continued in a segment.
    fn lineage_is_continued(&self, owner_index: usize) -> bool {
        std::iter::successors(Some(owner_index), |&index| self.parent_indices[index])
            .take(CODEX_MAX_LINEAGE_DEPTH)
            .any(|index| !self.segments_of(index).is_empty())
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

    /// Parent logs validated while `resolve` runs.
    #[cfg(test)]
    pub(crate) fn log_validations(resolve: impl FnOnce()) -> usize {
        thread_baseline::count_log_validations(resolve)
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
    /// the fork, which then has to be counted again. A fork without token rows
    /// hands its origin on, so a continued ancestor counts too.
    fn segments_changed_baseline(
        &self,
        usage: &CostUsageFileUsage,
        baseline: &CodexTotals,
    ) -> bool {
        self.parent_owner(usage.codex_forked_from_id.as_deref())
            .is_some_and(|(graph, owner_index)| graph.lineage_is_continued(owner_index))
            && !usage
                .codex_fork_accounting_state
                .as_ref()
                .is_some_and(|state| {
                    state.inherited_totals.as_ref() == Some(baseline)
                        || continuation_raised_baseline(state, baseline)
                })
    }

    /// Whether a fork's cached baseline is known to miss a continuation of its
    /// parent. An archived fork is reused from the cache without a live parent,
    /// so only such evidence, and not a parent that is gone, recounts it.
    pub(super) fn cached_baseline_is_stale(
        &self,
        cache: &CostUsageCache,
        usage: &CostUsageFileUsage,
    ) -> bool {
        match self.decision_for_usage(cache, usage) {
            CodexLineageDecision::Root => false,
            CodexLineageDecision::ParentReady(baseline) => {
                self.segments_changed_baseline(usage, &baseline)
            }
            CodexLineageDecision::ParentAbsent | CodexLineageDecision::Unsafe => usage
                .codex_fork_accounting_state
                .as_ref()
                .is_some_and(|state| self.baseline_omits_segment(cache, state)),
        }
    }

    /// Whether a cached baseline was never checked against a segment that can
    /// cover the fork, and the cached logs do not bear it out. This is the case
    /// for a baseline cached before the segment was known, or by a build that
    /// ignored segments, when the segment is archived before a live recheck.
    pub(super) fn baseline_omits_segment(
        &self,
        cache: &CostUsageCache,
        state: &CodexForkAccountingState,
    ) -> bool {
        let Some((graph, owner_index)) = self.parent_owner(state.forked_from_id.as_deref()) else {
            return false;
        };
        let Some(inherited) = state
            .inherited_totals
            .as_ref()
            .filter(|_| !state.locally_resolved)
        else {
            return false;
        };
        let cutoff = state.fork_timestamp.as_deref();
        let unchecked = graph
            .thread_segments_at(cache, owner_index, cutoff)
            .filter(|&index| {
                graph.nodes[index]
                    .session_id
                    .as_ref()
                    .is_none_or(|segment| !state.parent_segments.contains(segment))
            })
            .collect::<Vec<_>>();
        if unchecked.is_empty() {
            return false;
        }
        match ThreadBaselines::new(graph, cache, true).at_fork(owner_index, cutoff, 0) {
            Some(baseline) => {
                &baseline != inherited && !continuation_raised_baseline(state, &baseline)
            }
            // The counters at the fork cannot be told. A segment that never
            // counted past the baseline cannot have raised it, and a paginated
            // continuation takes its baseline from its own first row.
            None => {
                !is_paginated_continuation(state)
                    && unchecked.into_iter().any(|index| {
                        cache
                            .files
                            .get(&graph.nodes[index].path)
                            .and_then(|usage| usage.last_totals.as_ref())
                            .is_some_and(|last| {
                                last.input > inherited.input
                                    || last.cached > inherited.cached
                                    || last.output > inherited.output
                            })
                    })
            }
        }
    }

    /// Segments a baseline resolved at `child_fork_timestamp` was checked
    /// against, to be saved with it.
    pub(super) fn parent_segments(
        &self,
        cache: &CostUsageCache,
        parent_session_id: Option<&str>,
        child_fork_timestamp: Option<&str>,
    ) -> Vec<String> {
        self.parent_owner(parent_session_id)
            .map(|(graph, owner_index)| {
                graph
                    .thread_segments_at(cache, owner_index, child_fork_timestamp)
                    .filter_map(|index| graph.nodes[index].session_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The parent's graph node, when exactly one log owns its session ID.
    fn parent_owner(&self, parent_session_id: Option<&str>) -> Option<(&CodexLineageGraph, usize)> {
        let graph = self.graph()?;
        Some((graph, graph.unique_owner(parent_session_id?).ok()??))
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
            .any(|index| graph.archive_state(index) != CodexArchiveState::NotArchived)
        {
            return CodexLineageDecision::ParentAbsent;
        }
        ThreadBaselines::new(graph, cache, false)
            .at_fork(node_index, child_fork_timestamp, 0)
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
            .any(|index| graph.archive_state(index) == CodexArchiveState::Archived)
        {
            return None;
        }
        ThreadBaselines::new(graph, cache, true).at_fork(node_index, child_fork_timestamp, 0)
    }

    /// Whether every archived log of a continued parent still decodes to the
    /// counters cached for it, so the archive holds no growth that was never
    /// scanned. A fork whose own rows all follow the fork cannot show this by
    /// replay. Like any archive, a log is decoded whole. Also returns the
    /// decompressed bytes read, which the caller charges to its budget.
    ///
    /// A thread without segments is left to the replay check alone.
    pub(super) fn archived_logs_match_cache(
        &self,
        cache: &CostUsageCache,
        parent_session_id: Option<&str>,
        child_fork_timestamp: Option<&str>,
        range: &CostUsageDayRange,
        cancel: Option<&AtomicBool>,
        decompressed_limit: Option<u64>,
    ) -> (bool, i64) {
        let Some((graph, owner_index)) = self.parent_owner(parent_session_id) else {
            return (false, 0);
        };
        let logs = graph
            .thread_logs(cache, owner_index, child_fork_timestamp)
            .collect::<Vec<_>>();
        if logs.len() < 2 {
            return (false, 0);
        }
        let mut bytes_read = 0_i64;
        for index in logs {
            match graph.archive_state(index) {
                CodexArchiveState::NotArchived => continue,
                CodexArchiveState::Unknown => return (false, bytes_read),
                CodexArchiveState::Archived => {}
            }
            let path = &graph.nodes[index].path;
            let decoded = codex_rollout_source(Path::new(path)).and_then(|(archive, _)| {
                JsonlScanner::parse_codex_zst(
                    &archive,
                    range,
                    CodexParseMode::Standard {
                        start_offset: 0,
                        initial_model: None,
                        initial_totals: None,
                        previous_token_timestamp: None,
                        token_timestamps_monotonic: None,
                        request_ledger: None,
                    },
                    cancel,
                    None,
                    None,
                    decompressed_limit,
                )
                .ok()
            });
            let Some((decoded, usage)) = decoded.zip(cache.files.get(path)) else {
                return (false, bytes_read);
            };
            bytes_read = bytes_read.saturating_add(decoded.bytes_read);
            if !decoded.is_complete
                || decoded.last_totals != usage.last_totals
                || decoded.last_token_timestamp != usage.codex_last_token_timestamp
            {
                return (false, bytes_read);
            }
        }
        (true, bytes_read)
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

/// Cached forks that a segment in `candidates` can give another baseline, and
/// the forks that descend from them. Discovery judged them against the logs
/// cached before this pass, so they are checked again after the segment.
pub(super) fn cached_forks_of_segment_candidates(
    cache: &CostUsageCache,
    candidates: &[CodexPreparedCandidate],
) -> Vec<String> {
    let segments = candidates
        .iter()
        .filter_map(|candidate| {
            let (thread, segment) = codex_segment_ids(&candidate.path)?;
            let metadata = &candidate.session_metadata;
            (metadata.session_id.as_deref() == Some(segment))
                .then_some((thread, metadata.fork_timestamp.as_deref()))
        })
        .collect::<Vec<_>>();
    if segments.is_empty() {
        return Vec::new();
    }
    let mut forks = HashMap::<&str, Vec<(&String, &CostUsageFileUsage)>>::new();
    for (path, usage) in &cache.files {
        if super::codex_usage_uses_parent(usage)
            && let Some(parent) = usage.codex_forked_from_id.as_deref()
        {
            forks.entry(parent).or_default().push((path, usage));
        }
    }
    let forked_before = |usage: &CostUsageFileUsage, start: Option<&str>| {
        usage
            .codex_fork_timestamp
            .as_deref()
            .zip(start)
            .and_then(|(fork, start)| JsonlScanner::codex_timestamp_cmp(fork, start))
            .is_some_and(std::cmp::Ordering::is_lt)
    };
    let mut pending = VecDeque::new();
    for (thread, start) in segments {
        let direct = forks.get(thread).into_iter().flatten();
        pending.extend(direct.filter(|(_, usage)| !forked_before(usage, start)));
    }
    let mut found = HashSet::new();
    let mut ordered = Vec::new();
    while let Some((path, usage)) = pending.pop_front() {
        if !found.insert(path) {
            continue;
        }
        ordered.push(path.clone());
        if let Some(session) = usage.codex_session_id.as_deref() {
            pending.extend(forks.get(session).into_iter().flatten());
        }
    }
    ordered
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
