use super::*;
use crate::core::{
    CodexArchiveState, CodexLogLineage, CodexRolloutPresence, codex_archive_state,
    codex_rollout_presence, codex_rollout_source,
};
#[cfg(test)]
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
    cached_fork_state_validated: bool,
}

struct CodexLineageGraph {
    nodes: Vec<CodexLineageNode>,
    session_owners: HashMap<String, Vec<usize>>,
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
                cached_fork_state_validated: codex_fork_cached_state_validated(usage),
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
                let parent_id = uses_parent.then_some(parent_id).flatten();
                let archived_cached_fork_validated = cached.is_some_and(|usage| {
                    !usage.codex_unresolved_fork_parent
                        && codex_fork_cached_state_validated(usage)
                        && usage.codex_session_id == session_id
                        && usage.codex_forked_from_id == parent_id
                        && usage.codex_fork_timestamp == candidate.session_metadata.fork_timestamp
                        && codex_archive_state(&candidate.path) == CodexArchiveState::Archived
                });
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
                    parent_id,
                    candidate_index: Some(candidate_index),
                    may_infer_missing_parent: candidate.session_metadata.is_subagent
                        || cached_fallback.is_some_and(super::codex_fork_uses_local_inference),
                    may_author_parent: cached_fallback.is_none_or(|usage| {
                        !super::codex_fork_uses_local_inference(usage)
                            && !usage.codex_unresolved_fork_parent
                    }),
                    initially_unsafe: cached_fallback
                        .is_some_and(|usage| usage.codex_unresolved_fork_parent),
                    cached_fork_state_validated: archived_cached_fork_validated,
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
                None if !node.may_infer_missing_parent
                    && !(node.candidate_index.is_some() && node.cached_fork_state_validated) =>
                {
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
        let scan_window = super::CodexScanWindow::new(sessions_dirs, range);
        for (index, node) in self.nodes.iter().enumerate() {
            if scan_window.contains(Path::new(&node.path)) {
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
                    // A validated cached fork baseline stays counted when its
                    // parent is gone; it is not reread or wiped. A parent that is
                    // still known but unsafe (two files claim its id) proves
                    // nothing, so the child waits like any other.
                    && !(node.cached_fork_state_validated
                        && node
                            .parent_id
                            .as_deref()
                            .is_none_or(|parent| !self.session_owners.contains_key(parent)))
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
            CodexLineageDecision::ParentAbsent => {
                locally_resolved || codex_fork_cached_state_validated(usage)
            }
            CodexLineageDecision::ParentReady(_) => !locally_resolved,
            CodexLineageDecision::Unsafe => false,
        }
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
        let parent_path = Path::new(&graph.nodes[node_index].path);
        if codex_rollout_presence(parent_path) != CodexRolloutPresence::Plain {
            return CodexLineageDecision::ParentAbsent;
        }
        self.parent_owner_baseline(cache, node_index, child_fork_timestamp)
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
        child_fork_timestamp: Option<&str>,
    ) -> Option<crate::core::CodexTotals> {
        let graph = self.graph()?;
        let node_index = graph.unique_owner(parent_session_id?).ok()??;
        if codex_archive_state(Path::new(&graph.nodes[node_index].path))
            != CodexArchiveState::Archived
        {
            return None;
        }
        self.parent_owner_baseline_at_depth(cache, node_index, child_fork_timestamp, 0, true)
    }

    /// Whether a fork's parent is cached and is archived, or its archive state
    /// cannot be told. A cached baseline of such a child is tied to the physical
    /// file that replayed or resolved it, as nothing live can recheck it.
    pub(super) fn parent_may_be_archived(&self, parent_session_id: Option<&str>) -> bool {
        self.graph()
            .zip(parent_session_id)
            .and_then(|(graph, parent)| {
                let node_index = graph.unique_owner(parent).ok()??;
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

        let fork_origin = if super::codex_usage_uses_parent(usage) {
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

/// Whether a cached fork entry carries a persisted baseline state that still
/// belongs to it: inherited totals are present, the baseline was not inferred
/// locally, and the state's identity matches the entry's own session, parent
/// and fork timestamp. Such an entry keeps its days when its parent is absent
/// (archived or deleted) instead of being reread on every scan.
pub(super) fn codex_fork_cached_state_validated(usage: &CostUsageFileUsage) -> bool {
    usage
        .codex_fork_accounting_state
        .as_ref()
        .is_some_and(|state| {
            state.inherited_totals.is_some()
                && !state.locally_resolved
                && state.session_id == usage.codex_session_id
                && state.forked_from_id == usage.codex_forked_from_id
                && state.fork_timestamp == usage.codex_fork_timestamp
        })
}

/// Whether this entry's parsed rows cover `range`. An entry stamped by its own
/// last parse or resume is judged by that stamp. An unstamped entry (cached
/// before the stamps existed) falls back to the cache-wide range.
pub(super) fn codex_entry_covers_range(
    cache: &CostUsageCache,
    entry: &CostUsageFileUsage,
    range: &CostUsageDayRange,
) -> bool {
    match (&entry.codex_parsed_since_key, &entry.codex_parsed_until_key) {
        (Some(parsed_since), Some(parsed_until)) => {
            let last_day = entry.codex_last_row_day.as_deref();
            codex_parsed_days_cover_range(parsed_since, parsed_until, last_day, range)
        }
        _ => JsonlScanner::cache_covers_range(cache, range),
    }
}

/// `codex_entry_covers_range`, except that an archived fork is judged by the
/// cache-wide range. Archived entries outside a pass's candidates are not checked
/// against its lineage plan, so a fork kept by its own range could stay billed
/// after its parent became ambiguous. Until a first full scan has finished there
/// is no cache-wide range, and an incomplete multi-pass scan must judge an
/// already-decoded archived fork by its own stamps, so the entry's own stamps
/// decide; otherwise every pass would queue the same forks again. The end is compared with the unpadded last day: a cache saved yesterday still covers its archived forks today. Their files no longer change, and decoding one again after its parent was archived would lose its usage.
pub(super) fn codex_source_entry_covers_range(
    cache: &CostUsageCache,
    entry: &CostUsageFileUsage,
    archived: bool,
    range: &CostUsageDayRange,
) -> bool {
    match (&cache.scan_since_key, &cache.scan_until_key) {
        (Some(since), Some(until))
            if archived
                && super::codex_usage_uses_parent(entry)
                && !cache.codex_scan_incomplete =>
        {
            since.as_str() <= range.scan_since_key.as_str()
                && until.as_str() >= range.until_key.as_str()
        }
        _ => codex_entry_covers_range(cache, entry, range),
    }
}

fn codex_mtime_day(mtime_unix_ms: i64) -> Option<String> {
    let at = DateTime::<Utc>::from_timestamp_millis(mtime_unix_ms)?;
    Some(CostUsageDayRange::day_key(
        crate::cost_reporting_period::cost_bucket_zone().date(at),
    ))
}

/// `codex_last_row_day` of an entry parsed from byte zero.
pub(super) fn codex_read_last_row_day(
    row_day: Option<String>,
    mtime_unix_ms: i64,
) -> Option<String> {
    codex_mtime_day(mtime_unix_ms).max(row_day)
}

/// `codex_last_row_day` of an entry extended from `entry`. It stays unknown when
/// the days of the earlier rows are unknown.
pub(super) fn codex_resumed_last_row_day(
    entry: &CostUsageFileUsage,
    row_day: Option<String>,
    mtime_unix_ms: i64,
) -> Option<String> {
    let earlier = entry.codex_last_row_day.clone()?;
    codex_read_last_row_day(row_day, mtime_unix_ms).max(Some(earlier))
}

/// Whether the rollout's readable source is still the file this entry was
/// cached from: same size, mtime and identity.
pub(super) fn codex_entry_matches_source(path: &Path, entry: &CostUsageFileUsage) -> bool {
    codex_rollout_source(path).is_some_and(|(source_path, metadata)| {
        entry.size == file_len_i64(&metadata)
            && entry.mtime_unix_ms == system_time_to_unix_ms(metadata.modified().ok())
            && codex_file_identity_matches(
                entry.codex_file_identity.as_deref(),
                JsonlScanner::codex_file_identity(&source_path, &metadata).as_deref(),
            )
    })
}

/// Pure form of `codex_entry_covers_range` over day keys. A file whose last
/// possible row day is on or before the parsed end holds no rows past that end,
/// so it needs no later parse even when the range reaches beyond it.
pub(super) fn codex_parsed_days_cover_range(
    parsed_since_key: &str,
    parsed_until_key: &str,
    last_day_key: Option<&str>,
    range: &CostUsageDayRange,
) -> bool {
    parsed_since_key <= range.since_key.as_str()
        && (parsed_until_key >= range.until_key.as_str()
            || last_day_key.is_some_and(|day| day <= parsed_until_key))
}

pub(super) fn cached_codex_file_is_fresh(
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
    entry: &CostUsageFileUsage,
    range: &CostUsageDayRange,
    mtime_unix_ms: i64,
    size: i64,
) -> bool {
    codex_entry_covers_range(cache, entry, range)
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
    cache.files.get(path_key).is_some_and(|usage| {
        // An archived rollout's plain path has no file; its `.zst` twin
        // supplies the metadata and identity the entry was cached with.
        let Some((source_path, metadata)) = codex_rollout_source(Path::new(path_key)) else {
            return false;
        };
        let archived = source_path.as_path() != Path::new(path_key);
        if !codex_source_entry_covers_range(cache, usage, archived, range) {
            return false;
        }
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
        usage.codex_parsed_since_key = None;
        usage.codex_parsed_until_key = None;
        usage.codex_last_row_day = None;
        usage.last_model = None;
        usage.last_totals = None;
        usage.codex_token_timestamps_monotonic = None;
        usage.codex_last_token_timestamp = None;
        usage.codex_fork_accounting_state = None;
        usage.codex_unresolved_fork_parent = true;
    }
}

/// Archived forks whose baseline comes from a session that two logs claim, and
/// what the logs above them say.
/// Their usage cannot be trusted while both claims stand, but the saved entry
/// may be the only copy of it, so it stays in the cache and is only left out of
/// the totals. A fork that is already withheld is let back in only once the
/// files on disk show that its claim ended. `history_read` says that every log
/// in range has been read.
pub(super) fn codex_forks_to_withhold(
    cache: &CostUsageCache,
    history_read: bool,
) -> (BTreeSet<String>, BTreeMap<String, CodexLogLineage>) {
    let saved_forks = &cache.codex_withheld_forks;
    let logs = CodexKnownLogs::new(cache);
    let mut withheld = BTreeSet::new();
    let mut lineage = BTreeMap::new();
    if saved_forks.is_empty() && logs.owners.values().all(|paths| paths.len() < 2) {
        return (withheld, lineage);
    }
    let mut seen_sessions = HashSet::new();
    for (path, usage) in &cache.files {
        let Some(parent) = codex_parent_session(usage) else {
            continue;
        };
        if usage.codex_unresolved_fork_parent {
            continue;
        }
        let was_withheld = saved_forks.contains(path);
        let claim = logs.claim_above(parent, was_withheld, history_read);
        if claim == CodexForkClaim::Settled {
            continue;
        }
        let withhold = match codex_archive_state(Path::new(path)) {
            CodexArchiveState::Archived => true,
            CodexArchiveState::Unknown => was_withheld,
            CodexArchiveState::NotArchived => false,
        };
        if !withhold {
            continue;
        }
        withheld.insert(path.clone());
        // An unread claim leaves nothing to save: the read that ends the wait
        // finds its logs again.
        if claim == CodexForkClaim::Contested {
            logs.collect_lineage_above(parent, history_read, &mut seen_sessions, &mut lineage);
        }
    }
    (withheld, lineage)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexForkClaim {
    /// Two logs on disk claim a session above the fork.
    Contested,
    /// The fork was withheld, and the logs that show why are not read yet.
    Unread,
    /// Nothing above the fork is contested.
    Settled,
}

/// The session a log takes its baseline from.
pub(super) fn codex_parent_session(usage: &CostUsageFileUsage) -> Option<&str> {
    usage
        .codex_forked_from_id
        .as_deref()
        .filter(|_| codex_usage_uses_parent(usage))
}

struct CodexKnownLog<'a> {
    parent: Option<&'a str>,
    file_identity: Option<&'a str>,
}

/// Every log whose session is known: the cached ones, and the saved lineage of
/// logs that are not cached now.
struct CodexKnownLogs<'a> {
    logs: HashMap<&'a str, CodexKnownLog<'a>>,
    owners: HashMap<&'a str, Vec<&'a str>>,
    /// Sessions whose claims were all read when their lineage was saved.
    complete_sessions: HashSet<&'a str>,
}

impl<'a> CodexKnownLogs<'a> {
    fn new(cache: &'a CostUsageCache) -> Self {
        let mut logs = HashMap::new();
        let mut owners = codex_session_owners(cache);
        for paths in owners.values() {
            for path in paths {
                let usage = &cache.files[*path];
                logs.insert(
                    *path,
                    CodexKnownLog {
                        parent: codex_parent_session(usage),
                        file_identity: usage.codex_file_identity.as_deref(),
                    },
                );
            }
        }
        for (path, saved) in &cache.codex_withheld_lineage {
            if logs.contains_key(path.as_str()) {
                continue;
            }
            owners
                .entry(saved.session_id.as_str())
                .or_default()
                .push(path);
            logs.insert(
                path,
                CodexKnownLog {
                    parent: saved.parent_session_id.as_deref(),
                    file_identity: saved.file_identity.as_deref(),
                },
            );
        }
        let complete_sessions = cache
            .codex_withheld_lineage
            .values()
            .filter(|saved| saved.session_complete)
            .map(|saved| saved.session_id.as_str())
            .collect();
        Self {
            logs,
            owners,
            complete_sessions,
        }
    }

    /// Logs that claim `session` and are not known to be gone. A log whose state
    /// cannot be read counts as present.
    fn present_owners(&self, session: &str) -> Vec<&'a str> {
        let mut present: Vec<&str> = self
            .owners
            .get(session)
            .into_iter()
            .flatten()
            .copied()
            .filter(|path| codex_rollout_presence(Path::new(path)) != CodexRolloutPresence::Absent)
            .collect();
        if present.len() > 1 {
            // Two paths can lead to one file once a root becomes a link to another.
            let mut files = HashSet::new();
            present.retain(|path| {
                files.insert(std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path)))
            });
        }
        present
    }

    /// Walk up from a fork's `parent` session to the nearest contested one. The
    /// walk ends at a parent without a plain file: `resolve_parent` treats that
    /// one as absent, so nothing above it reaches the fork.
    fn claim_above(
        &self,
        parent: &'a str,
        was_withheld: bool,
        history_read: bool,
    ) -> CodexForkClaim {
        let mut seen = HashSet::new();
        let mut next = Some(parent);
        while let Some(session) = next.filter(|session| seen.insert(*session)) {
            let present = self.present_owners(session);
            if present.len() > 1 {
                return CodexForkClaim::Contested;
            }
            if was_withheld && !history_read && !self.complete_sessions.contains(session) {
                return CodexForkClaim::Unread;
            }
            let Some(owner) = present.first() else {
                break;
            };
            match codex_rollout_presence(Path::new(owner)) {
                CodexRolloutPresence::Plain => {}
                CodexRolloutPresence::Unknown if was_withheld => {}
                _ => break,
            }
            next = self.logs[owner].parent;
        }
        CodexForkClaim::Settled
    }

    /// Save every known log above `parent`, through each log that claims a
    /// session, so any one claim can end without losing the others.
    fn collect_lineage_above(
        &self,
        parent: &'a str,
        history_read: bool,
        seen_sessions: &mut HashSet<&'a str>,
        lineage: &mut BTreeMap<String, CodexLogLineage>,
    ) {
        let mut sessions = vec![parent];
        while let Some(session) = sessions.pop() {
            if !seen_sessions.insert(session) {
                continue;
            }
            let session_complete = history_read || self.complete_sessions.contains(session);
            for path in self.present_owners(session) {
                let log = &self.logs[path];
                lineage.insert(
                    path.to_string(),
                    CodexLogLineage {
                        session_id: session.to_string(),
                        parent_session_id: log.parent.map(str::to_string),
                        file_identity: log.file_identity.map(str::to_string),
                        session_complete,
                    },
                );
                sessions.extend(log.parent);
            }
        }
    }
}

fn codex_session_owners(cache: &CostUsageCache) -> HashMap<&str, Vec<&str>> {
    let mut owners = HashMap::<&str, Vec<&str>>::new();
    for (path, usage) in &cache.files {
        if let Some(session_id) = usage.codex_session_id.as_deref() {
            owners.entry(session_id).or_default().push(path);
        }
    }
    owners
}

/// Drop cached logs that are gone from disk while another log on disk claims the
/// same session, so the remaining one is its only owner before lineage is
/// planned. Any other missing file waits for the reconciliation after the scan.
pub(super) fn drop_vanished_codex_session_copies(
    cache: &mut CostUsageCache,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) {
    let owners = codex_session_owners(cache);
    if owners.values().all(|paths| paths.len() < 2) {
        return;
    }
    let vanished: Vec<String> = missing_codex_cache_paths(cache, sessions_dirs, range)
        .into_iter()
        .filter(|path| {
            cache.files[path]
                .codex_session_id
                .as_deref()
                .and_then(|session_id| owners.get(session_id))
                .is_some_and(|paths| paths.iter().any(|path| codex_cache_path_present(path)))
        })
        .collect();
    for path in &vanished {
        drop_codex_cache_path(cache, path);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_fixtures::test_file_usage;
    use chrono::{NaiveDate, TimeZone, Utc};
    use std::collections::HashMap;

    fn day(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn december_range() -> CostUsageDayRange {
        CostUsageDayRange::new(day(2026, 12, 1), day(2026, 12, 20))
    }

    #[test]
    fn parsed_days_need_a_stamped_start_and_an_end_or_a_last_day_inside_it() {
        let range = december_range();
        assert!(!codex_parsed_days_cover_range(
            "2026-12-10",
            "2026-12-19",
            None,
            &range
        ));
        assert!(codex_parsed_days_cover_range(
            "2026-12-01",
            "2026-12-20",
            None,
            &range
        ));
        assert!(codex_parsed_days_cover_range(
            "2026-12-01",
            "2026-12-19",
            Some("2026-12-19"),
            &range
        ));
        assert!(!codex_parsed_days_cover_range(
            "2026-12-01",
            "2026-12-19",
            Some("2026-12-20"),
            &range
        ));
    }

    #[test]
    fn last_row_day_is_the_latest_of_rows_mtime_and_earlier_rows() {
        let mtime = Utc
            .with_ymd_and_hms(2026, 12, 19, 12, 0, 0)
            .unwrap()
            .timestamp_millis();
        let key = |day: &str| Some(day.to_string());
        assert_eq!(codex_read_last_row_day(None, mtime), key("2026-12-19"));
        assert_eq!(
            codex_read_last_row_day(key("2026-12-21"), mtime),
            key("2026-12-21")
        );

        let mut entry = test_file_usage(10, HashMap::new());
        assert_eq!(
            codex_resumed_last_row_day(&entry, key("2026-12-21"), mtime),
            None
        );
        entry.codex_last_row_day = key("2026-12-23");
        assert_eq!(
            codex_resumed_last_row_day(&entry, key("2026-12-21"), mtime),
            key("2026-12-23")
        );
    }

    #[test]
    fn entry_coverage_uses_its_own_stamps_and_falls_back_to_the_cache_range_when_unstamped() {
        let range = december_range();
        let mut entry = test_file_usage(10, HashMap::new());
        entry.codex_parsed_since_key = Some("2026-12-01".to_string());
        entry.codex_parsed_until_key = Some("2026-12-19".to_string());
        entry.codex_last_row_day = Some("2026-12-19".to_string());
        let mut cache = CostUsageCache::default();
        assert!(codex_entry_covers_range(&cache, &entry, &range));

        // A row dated past the parsed end, or rows whose days were never
        // checked: the parsed end proves nothing past itself.
        entry.codex_last_row_day = Some("2026-12-21".to_string());
        assert!(!codex_entry_covers_range(&cache, &entry, &range));
        entry.codex_last_row_day = None;
        assert!(!codex_entry_covers_range(&cache, &entry, &range));
        entry.codex_last_row_day = Some("2026-12-19".to_string());

        entry.codex_parsed_until_key = Some("2026-12-18".to_string());
        assert!(!codex_entry_covers_range(&cache, &entry, &range));

        entry.codex_parsed_since_key = None;
        entry.codex_parsed_until_key = None;
        assert!(!codex_entry_covers_range(&cache, &entry, &range));
        cache.scan_since_key = Some("2026-11-30".to_string());
        cache.scan_until_key = Some("2026-12-21".to_string());
        assert!(codex_entry_covers_range(&cache, &entry, &range));
    }

    #[test]
    fn an_archived_fork_is_judged_by_its_own_stamps_until_a_full_scan_has_finished() {
        let range = december_range();
        let mut entry = test_file_usage(10, HashMap::new());
        entry.codex_forked_from_id = Some("parent".to_string());
        entry.codex_parsed_since_key = Some("2026-12-01".to_string());
        entry.codex_parsed_until_key = Some("2026-12-20".to_string());
        let mut cache = CostUsageCache::default();
        assert!(codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));

        cache.scan_since_key = Some("2026-12-01".to_string());
        cache.scan_until_key = Some("2026-12-21".to_string());
        assert!(!codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
        cache.scan_since_key = Some("2026-11-30".to_string());
        assert!(codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));

        cache.scan_until_key = Some("2026-12-20".to_string());
        assert!(codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
        cache.scan_until_key = Some("2026-12-19".to_string());
        assert!(!codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
        (cache.scan_since_key, cache.scan_until_key) = (None, None);
        entry.codex_parsed_since_key = None;
        entry.codex_parsed_until_key = None;
        assert!(!codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
    }

    #[test]
    fn an_incomplete_scan_judges_an_archived_fork_by_its_own_stamps() {
        let range = december_range();
        let mut entry = test_file_usage(10, HashMap::new());
        entry.codex_forked_from_id = Some("parent".to_string());
        entry.codex_parsed_since_key = Some("2026-12-01".to_string());
        entry.codex_parsed_until_key = Some("2026-12-20".to_string());
        let mut cache = CostUsageCache {
            scan_since_key: Some("2026-12-05".to_string()),
            scan_until_key: Some("2026-12-21".to_string()),
            ..Default::default()
        };
        assert!(!codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));

        cache.codex_scan_incomplete = true;
        assert!(codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
        entry.codex_parsed_until_key = Some("2026-12-18".to_string());
        assert!(!codex_source_entry_covers_range(
            &cache, &entry, true, &range
        ));
    }
}
