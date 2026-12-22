use super::*;
use crate::core::{CodexArchiveState, codex_archive_state, codex_rollout_source};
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
    /// When this file's session_meta says it started.
    started_at: Option<String>,
    /// When a segment first reports its thread's counters. Read only for
    /// segments of a thread that something was forked from.
    first_token_at: Option<String>,
    parent_id: Option<String>,
    candidate_index: Option<usize>,
    may_infer_missing_parent: bool,
    may_author_parent: bool,
    initially_unsafe: bool,
}

impl CodexLineageNode {
    /// The thread a paginated segment continues. A segment is named
    /// `rollout-<time>-<thread>_<segment>.jsonl` and owns only its segment id.
    fn segment_thread_id(&self) -> Option<&str> {
        let segment = self.session_id.as_deref()?;
        let prefix = Path::new(&self.path)
            .file_name()?
            .to_str()?
            .strip_prefix("rollout-")?
            .strip_suffix(".jsonl")?
            .strip_suffix(segment)?
            .strip_suffix('_')?;
        let start = prefix.len().checked_sub(36)?;
        let thread = prefix.get(start..)?;
        if !prefix.get(..start)?.ends_with('-') || thread == segment {
            return None;
        }
        uuid::Uuid::parse_str(thread).ok()?;
        Some(thread)
    }
}

/// The child whose parent is being looked up.
#[derive(Clone, Copy)]
pub(super) struct CodexForkChild<'a> {
    pub(super) session_id: Option<&'a str>,
    pub(super) fork_timestamp: Option<&'a str>,
}

/// The file holding a thread's cumulative counters at `at`: the latest of
/// `segments` to report usage by then, else its unsuffixed rollout. `Err` means
/// it cannot be told.
fn thread_owner_at(
    nodes: &[CodexLineageNode],
    session_owners: &HashMap<String, Vec<usize>>,
    segments: Option<&[usize]>,
    thread_id: &str,
    at: Option<&str>,
) -> Result<Option<usize>, ()> {
    let root = match session_owners.get(thread_id).map(Vec::as_slice) {
        None | Some([]) => None,
        Some([index]) => Some(*index),
        Some(_) => return Err(()),
    };
    let Some(segments) = segments else {
        return Ok(root);
    };
    let at = at.ok_or(())?;
    let mut latest: Option<(usize, &str)> = None;
    for &index in segments {
        // A segment with no usage by `at` leaves the counter where it was.
        let Some(first) = nodes[index].first_token_at.as_deref() else {
            continue;
        };
        if JsonlScanner::codex_timestamp_cmp(first, at)
            .ok_or(())?
            .is_le()
            && latest.is_none_or(|(_, best)| {
                JsonlScanner::codex_timestamp_cmp(best, first)
                    .is_some_and(std::cmp::Ordering::is_lt)
            })
        {
            latest = Some((index, first));
        }
    }
    Ok(latest.map(|(index, _)| index).or(root))
}

struct CodexLineageGraph {
    nodes: Vec<CodexLineageNode>,
    session_owners: HashMap<String, Vec<usize>>,
    thread_segments: HashMap<String, Vec<usize>>,
    /// Session ids that belong to a paginated segment.
    segment_ids: HashSet<String>,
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
                started_at: usage.codex_fork_timestamp.clone(),
                first_token_at: None,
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
                let started_at = candidate
                    .session_metadata
                    .fork_timestamp
                    .clone()
                    .or_else(|| {
                        cached_identity_matches
                            .then(|| cached.and_then(|usage| usage.codex_fork_timestamp.clone()))
                            .flatten()
                    });
                nodes.push(CodexLineageNode {
                    path: candidate.path.to_string_lossy().to_string(),
                    session_id,
                    started_at,
                    first_token_at: None,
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
        for (index, node) in nodes.iter().enumerate() {
            if let Some(session_id) = node.session_id.as_ref() {
                session_owners
                    .entry(session_id.clone())
                    .or_default()
                    .push(index);
            }
        }

        let mut thread_segments = HashMap::<String, Vec<usize>>::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(thread) = node.segment_thread_id() {
                thread_segments
                    .entry(thread.to_string())
                    .or_default()
                    .push(index);
            }
        }

        let segment_ids = nodes
            .iter()
            .filter(|node| node.segment_thread_id().is_some())
            .filter_map(|node| node.session_id.clone())
            .collect::<HashSet<_>>();
        let parent_threads = nodes
            .iter()
            .filter_map(|node| node.parent_id.clone())
            .collect::<HashSet<_>>();
        for node in &mut nodes {
            if node
                .segment_thread_id()
                .is_some_and(|thread| parent_threads.contains(thread))
            {
                node.first_token_at =
                    JsonlScanner::read_codex_first_token_timestamp(Path::new(&node.path));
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
            // A segment forked from a thread inherits from its unsuffixed rollout.
            let segments = node
                .segment_thread_id()
                .is_none()
                .then(|| thread_segments.get(parent_id))
                .flatten()
                .map(Vec::as_slice);
            match thread_owner_at(
                &nodes,
                &session_owners,
                segments,
                parent_id,
                node.started_at.as_deref(),
            ) {
                Ok(Some(owner)) => parent_indices[index] = Some(owner),
                Ok(None) if node.may_infer_missing_parent => {}
                Ok(None) | Err(()) => gates[index] = CodexLineageGate::Unsafe,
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
            segment_ids,
            parent_indices,
            gates,
            candidate_node_indices,
            ordered_candidate_indices,
        }
    }

    /// A segment's own rows say how far its counter moved past the fork, so its
    /// parent's segments never supply its baseline. That also keeps a segment
    /// forked from its own thread from choosing itself.
    fn owner_at(&self, thread_id: &str, child: CodexForkChild<'_>) -> Result<Option<usize>, ()> {
        let child_is_segment = child
            .session_id
            .is_some_and(|id| self.segment_ids.contains(id));
        let segments = (!child_is_segment)
            .then(|| self.thread_segments.get(thread_id))
            .flatten()
            .map(Vec::as_slice);
        thread_owner_at(
            &self.nodes,
            &self.session_owners,
            segments,
            thread_id,
            child.fork_timestamp,
        )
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
            let owners = self
                .session_owners
                .get(parent_id)
                .into_iter()
                .chain(self.thread_segments.get(parent_id))
                .flatten();
            for &owner in owners {
                if !relevant[owner] {
                    relevant[owner] = true;
                    pending.push_back(owner);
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
                !locally_resolved && self.segmented_baseline_is_current(usage, &baseline)
            }
            CodexLineageDecision::Unsafe => false,
        }
    }

    /// Whether a segment found since this fork was cached now gives it another
    /// baseline. Only a parent that can be read says so.
    pub(super) fn cached_baseline_is_stale(
        &self,
        cache: &CostUsageCache,
        usage: &CostUsageFileUsage,
    ) -> bool {
        matches!(
            self.decision_for_usage(cache, usage),
            CodexLineageDecision::ParentReady(baseline)
                if !self.segmented_baseline_is_current(usage, &baseline)
        )
    }

    /// A segment found after a fork was cached changes which file supplies its
    /// baseline. A paginated continuation raises its own inherited totals above
    /// the parent's, so it is not compared.
    fn segmented_baseline_is_current(
        &self,
        usage: &CostUsageFileUsage,
        baseline: &crate::core::CodexTotals,
    ) -> bool {
        let Some(parent_id) = usage.codex_forked_from_id.as_deref() else {
            return true;
        };
        if !self
            .graph()
            .is_some_and(|graph| graph.thread_segments.contains_key(parent_id))
        {
            return true;
        }
        let Some(state) = usage.codex_fork_accounting_state.as_ref() else {
            return true;
        };
        if state
            .history_base_thread_id
            .as_deref()
            .is_some_and(|base| base != parent_id)
        {
            return true;
        }
        state
            .inherited_totals
            .as_ref()
            .is_none_or(|inherited| inherited == baseline)
    }

    pub(super) fn decision_for_scan(
        &self,
        cache: &CostUsageCache,
        uses_parent: bool,
        gate: CodexLineageGate,
        parent_id: Option<&str>,
        child: CodexForkChild<'_>,
        parent_owner_expected: bool,
    ) -> CodexLineageDecision {
        if gate == CodexLineageGate::Unsafe {
            return CodexLineageDecision::Unsafe;
        }
        if !uses_parent {
            return CodexLineageDecision::Root;
        }
        parent_id.map_or(CodexLineageDecision::Unsafe, |parent_id| {
            self.resolve_parent(cache, parent_id, child, parent_owner_expected)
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
                let child = CodexForkChild {
                    session_id: usage.codex_session_id.as_deref(),
                    fork_timestamp: usage.codex_fork_timestamp.as_deref(),
                };
                self.resolve_parent(cache, parent_id, child, false)
            })
    }

    /// Resolve one parent identity through the persisted graph. Absence is
    /// distinct from ambiguity and transitive unsafety so local inference is
    /// allowed only when no owner exists at all.
    fn resolve_parent(
        &self,
        cache: &CostUsageCache,
        parent_session_id: &str,
        child: CodexForkChild<'_>,
        parent_owner_expected: bool,
    ) -> CodexLineageDecision {
        let Some(graph) = self.graph() else {
            return CodexLineageDecision::Unsafe;
        };
        let node_index = match graph.owner_at(parent_session_id, child) {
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
        if codex_archive_state(Path::new(&graph.nodes[node_index].path))
            != CodexArchiveState::NotArchived
        {
            return CodexLineageDecision::ParentAbsent;
        }
        self.parent_owner_baseline(cache, node_index, child.fork_timestamp)
            .map_or(
                CodexLineageDecision::Unsafe,
                CodexLineageDecision::ParentReady,
            )
    }

    fn parent_owner_baseline(
        &self,
        cache: &CostUsageCache,
        node_index: usize,
        child_fork_timestamp: Option<&str>,
    ) -> Option<crate::core::CodexTotals> {
        self.parent_owner_baseline_at_depth(cache, node_index, child_fork_timestamp, 0, false)
    }

    /// Cached counters of an archived parent at a child's fork time, from a
    /// complete parse of its plain file. Growth after that parse and before the
    /// archive leaves the same cache, so the caller must check them against the
    /// counters the child replays before it bills against them.
    pub(super) fn archived_parent_baseline(
        &self,
        cache: &CostUsageCache,
        parent_session_id: Option<&str>,
        child: CodexForkChild<'_>,
    ) -> Option<crate::core::CodexTotals> {
        let graph = self.graph()?;
        let node_index = graph.owner_at(parent_session_id?, child).ok()??;
        if codex_archive_state(Path::new(&graph.nodes[node_index].path))
            != CodexArchiveState::Archived
        {
            return None;
        }
        self.parent_owner_baseline_at_depth(cache, node_index, child.fork_timestamp, 0, true)
    }

    /// Whether a fork's parent is cached and is archived, or its archive state
    /// cannot be told. A cached baseline of such a child is tied to the physical
    /// file that replayed or resolved it, as nothing live can recheck it.
    pub(super) fn parent_may_be_archived(
        &self,
        parent_session_id: Option<&str>,
        child: CodexForkChild<'_>,
    ) -> bool {
        self.graph()
            .zip(parent_session_id)
            .and_then(|(graph, parent)| {
                let node_index = graph.owner_at(parent, child).ok()??;
                Some(
                    codex_archive_state(Path::new(&graph.nodes[node_index].path))
                        != CodexArchiveState::NotArchived,
                )
            })
            .unwrap_or(false)
    }

    /// Cumulative counters of one parent at a descendant's fork time. Ancestors
    /// are revalidated on the way up, and a chain deeper than
    /// [`CODEX_MAX_LINEAGE_DEPTH`] stays unresolved.
    fn parent_owner_baseline_at_depth(
        &self,
        cache: &CostUsageCache,
        node_index: usize,
        child_fork_timestamp: Option<&str>,
        depth: usize,
        archived_parent: bool,
    ) -> Option<crate::core::CodexTotals> {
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

        // A segment that continues its own thread inherits from its opening
        // counter, not from the thread's fork parent.
        let continues_own_thread = node.segment_thread_id().is_some_and(|thread| {
            usage
                .codex_fork_accounting_state
                .as_ref()
                .and_then(|state| state.history_base_thread_id.as_deref())
                == Some(thread)
        });
        let fork_origin = if !continues_own_thread && super::codex_usage_uses_parent(usage) {
            let state = usage.codex_fork_accounting_state.as_ref()?;
            let inherited = state.inherited_totals.as_ref()?;
            let parent_index = graph.parent_indices[node_index]?;
            let baseline = self.parent_owner_baseline_at_depth(
                cache,
                parent_index,
                usage.codex_fork_timestamp.as_deref(),
                depth + 1,
                false,
            )?;
            if &baseline != inherited {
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

        let child_fork_timestamp = child_fork_timestamp?;
        if let Some(last_token_timestamp) = usage.codex_last_token_timestamp.as_deref()
            && JsonlScanner::codex_timestamp_cmp(last_token_timestamp, child_fork_timestamp)
                .is_some_and(std::cmp::Ordering::is_le)
        {
            return usage.last_totals.clone();
        }

        // No token snapshot of this fork exists at the descendant's cutoff, so
        // its counters are still the origin it inherited when it forked.
        let (state, inherited) = fork_origin?;
        let forked_before_cutoff = usage.codex_fork_timestamp.as_deref().is_some_and(|forked| {
            JsonlScanner::codex_timestamp_cmp(forked, child_fork_timestamp)
                .is_some_and(std::cmp::Ordering::is_le)
        });
        let first_own_token_after_cutoff = usage.codex_last_token_timestamp.is_none()
            || state.first_token_timestamp.as_deref().is_some_and(|first| {
                JsonlScanner::codex_timestamp_cmp(child_fork_timestamp, first)
                    .is_some_and(std::cmp::Ordering::is_lt)
            });
        (forked_before_cutoff && first_own_token_after_cutoff).then(|| inherited.clone())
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
