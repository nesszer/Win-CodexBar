//! Counters of a parent thread at a fork, from the cached logs of the thread.

use super::*;

#[cfg(test)]
thread_local! { static CODEX_LOG_VALIDATIONS: Cell<usize> = const { Cell::new(0) }; }

/// One resolution of a parent baseline.
///
/// Both logs of a continued fork name the same parent, so an unshared walk up
/// the chain doubles its work at every level. Each log is validated once per
/// depth instead: its validity does not depend on the fork time asked for, only
/// on the depth guard, on whether it is read as a segment, and on
/// `archived_parent`, which is fixed here. The results borrow the cache, so they
/// cannot outlive a change to it.
pub(super) struct ThreadBaselines<'a> {
    graph: &'a CodexLineageGraph,
    cache: &'a CostUsageCache,
    /// Whether the direct parent's archived logs may supply cached counters. The
    /// caller then has to prove them.
    archived_parent: bool,
    logs: HashMap<LogKey, Option<ValidatedLog<'a>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LogKey {
    node_index: usize,
    depth: usize,
    is_segment: bool,
}

impl<'a> ThreadBaselines<'a> {
    pub(super) fn new(
        graph: &'a CodexLineageGraph,
        cache: &'a CostUsageCache,
        archived_parent: bool,
    ) -> Self {
        Self {
            graph,
            cache,
            archived_parent,
            logs: HashMap::new(),
        }
    }

    /// Cumulative counters of one parent thread at a descendant's fork time.
    /// The segments of a continued thread carry one running counter, so the log
    /// with the latest token row at or before the fork holds them. A log whose
    /// counters at the fork cannot be told leaves the thread unresolved.
    pub(super) fn at_fork(
        &mut self,
        owner_index: usize,
        child_fork_timestamp: Option<&str>,
        depth: usize,
    ) -> Option<CodexTotals> {
        let mut latest: Option<(&str, &CodexTotals)> = None;
        let mut origin = None;
        let graph = self.graph;
        for node_index in graph.thread_logs(self.cache, owner_index, child_fork_timestamp) {
            let is_segment = node_index != owner_index;
            let log = self.validated_log(LogKey {
                node_index,
                depth,
                is_segment,
            })?;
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

    fn validated_log(&mut self, key: LogKey) -> Option<ValidatedLog<'a>> {
        if let Some(known) = self.logs.get(&key) {
            return *known;
        }
        let log = self.validate_log(key);
        self.logs.insert(key, log);
        log
    }

    /// One log of a parent thread whose cached counters may be used. Ancestors
    /// are revalidated on the way up, and a chain deeper than
    /// [`CODEX_MAX_LINEAGE_DEPTH`] stays unresolved.
    fn validate_log(&mut self, key: LogKey) -> Option<ValidatedLog<'a>> {
        #[cfg(test)]
        CODEX_LOG_VALIDATIONS.with(|count| count.set(count.get() + 1));
        let LogKey {
            node_index,
            depth,
            is_segment,
        } = key;
        if depth >= CODEX_MAX_LINEAGE_DEPTH {
            return None;
        }
        let graph = self.graph;
        let node = graph.nodes.get(node_index)?;
        if graph.gates[node_index] == CodexLineageGate::Unsafe || !node.may_author_parent {
            return None;
        }
        let cache = self.cache;
        let usage = cache.files.get(&node.path)?;
        if usage.codex_unresolved_fork_parent
            || usage.codex_token_timestamps_monotonic != Some(true)
            || codex_fork_uses_local_inference(usage)
        {
            return None;
        }

        let fork_origin = if codex_usage_uses_parent(usage) {
            let state = usage.codex_fork_accounting_state.as_ref()?;
            let inherited = state.inherited_totals.as_ref()?;
            let parent_index = graph.parent_indices[node_index]?;
            let baseline = self.at_fork(
                parent_index,
                usage.codex_fork_timestamp.as_deref(),
                depth + 1,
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
        // a child whose caller proves the result may use the cached counters, and
        // only from a complete parse. Archived ancestors stay unresolved, as on
        // main when the parent file is gone.
        match codex_archive_state(Path::new(&node.path)) {
            CodexArchiveState::Archived => {
                if !self.archived_parent
                    || depth > 0
                    || usage.parsed_bytes.unwrap_or(0) < usage.size
                {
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

#[cfg(test)]
pub(super) fn count_log_validations(resolve: impl FnOnce()) -> usize {
    CODEX_LOG_VALIDATIONS.with(|count| count.set(0));
    resolve();
    CODEX_LOG_VALIDATIONS.with(Cell::get)
}

/// Whether a fork continues another thread's history, so the parser raises its
/// baseline from the log's own first row.
pub(super) fn is_paginated_continuation(state: &CodexForkAccountingState) -> bool {
    state.history_base_thread_id.is_some() && state.history_base_thread_id != state.forked_from_id
}

/// Whether a paginated continuation billed from counters at or above its
/// parent's.
pub(super) fn continuation_raised_baseline(
    state: &CodexForkAccountingState,
    baseline: &CodexTotals,
) -> bool {
    is_paginated_continuation(state)
        && state.inherited_totals.as_ref().is_some_and(|inherited| {
            inherited.input >= baseline.input
                && inherited.cached >= baseline.cached
                && inherited.output >= baseline.output
        })
}

#[derive(Clone, Copy)]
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
