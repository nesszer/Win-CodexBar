//! Claude reconciliation state, ported from the Tauri shell's
//! `commands/claude_reconciliation.rs` (generation-token state machine) and from
//! `apps/desktop-tauri/src/hooks/useClaudeReconciliation.ts` (the snapshot
//! selection and local-outcome rules). The prompt in
//! `settings_window/providers_pane/claude_accounts.rs` drives it: a Claude account
//! switch begins a generation, and the reload after it completes the generation through
//! `result_from_steps`, the GPUI analogue of the shell's `from_refresh` (GPUI has no
//! provider refresh outcome). The Tauri `emit` call is not ported; the prompt reads the state.

/// Generation token handed out by `ClaudeReconciliationState::begin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeReconciliationToken(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeReconciliationStatus {
    Pending,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeReconciliationSnapshot {
    pub generation: u64,
    pub status: ClaudeReconciliationStatus,
    pub provider_refresh_generation: Option<u64>,
    pub detail: String,
}

/// Outcome of one reconciliation, before it is stamped with a generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeReconciliationResult {
    pub status: ClaudeReconciliationStatus,
    pub provider_refresh_generation: Option<u64>,
    pub detail: String,
}

impl ClaudeReconciliationResult {
    pub fn succeeded(provider_refresh_generation: Option<u64>, detail: impl Into<String>) -> Self {
        Self {
            status: ClaudeReconciliationStatus::Succeeded,
            provider_refresh_generation,
            detail: detail.into(),
        }
    }

    pub fn failed(provider_refresh_generation: Option<u64>, detail: impl Into<String>) -> Self {
        Self {
            status: ClaudeReconciliationStatus::Failed,
            provider_refresh_generation,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Default)]
pub struct ClaudeReconciliationState {
    next_generation: u64,
    current: Option<ClaudeReconciliationSnapshot>,
}

impl ClaudeReconciliationState {
    /// Starts a reconciliation. It supersedes any earlier one still pending.
    pub fn begin(&mut self) -> (ClaudeReconciliationToken, ClaudeReconciliationSnapshot) {
        self.next_generation = self.next_generation.wrapping_add(1);
        let token = ClaudeReconciliationToken(self.next_generation);
        let snapshot = ClaudeReconciliationSnapshot {
            generation: token.0,
            status: ClaudeReconciliationStatus::Pending,
            provider_refresh_generation: None,
            detail: "refreshing".to_string(),
        };
        self.current = Some(snapshot.clone());
        (token, snapshot)
    }

    /// Records a result. Returns `false` when a newer reconciliation has
    /// superseded `token`; the returned snapshot is then a Failed one that is
    /// not stored.
    pub fn complete(
        &mut self,
        token: ClaudeReconciliationToken,
        result: ClaudeReconciliationResult,
    ) -> (bool, ClaudeReconciliationSnapshot) {
        let is_current = self.current.as_ref().is_some_and(|snapshot| {
            snapshot.generation == token.0 && snapshot.status == ClaudeReconciliationStatus::Pending
        });
        let snapshot = if is_current {
            ClaudeReconciliationSnapshot {
                generation: token.0,
                status: result.status,
                provider_refresh_generation: result.provider_refresh_generation,
                detail: result.detail,
            }
        } else {
            let successor = self
                .current
                .as_ref()
                .map(|snapshot| snapshot.generation)
                .unwrap_or(self.next_generation);
            ClaudeReconciliationSnapshot {
                generation: token.0,
                status: ClaudeReconciliationStatus::Failed,
                provider_refresh_generation: result.provider_refresh_generation,
                detail: format!("superseded by Claude reconciliation generation {successor}"),
            }
        };
        if is_current {
            self.current = Some(snapshot.clone());
        }
        (is_current, snapshot)
    }

    pub fn snapshot(&self) -> Option<ClaudeReconciliationSnapshot> {
        self.current.clone()
    }
}

/// Ported from `localClaudeReconciliationOutcome`: the snapshot counts for an
/// operation only when it is terminal and carries that operation's generation.
#[allow(dead_code)] // no GPUI caller yet: Tauri's hook merges a second snapshot source
pub fn local_outcome(
    snapshot: Option<&ClaudeReconciliationSnapshot>,
    operation_generation: Option<u64>,
) -> Option<ClaudeReconciliationSnapshot> {
    let snapshot = snapshot?;
    if snapshot.status == ClaudeReconciliationStatus::Pending
        || Some(snapshot.generation) != operation_generation
    {
        return None;
    }
    Some(snapshot.clone())
}

/// Ported from `selectClaudeReconciliation`: a newer generation wins; within the
/// same generation a terminal snapshot is kept over a pending candidate, and a
/// pending snapshot is replaced by a terminal candidate.
#[allow(dead_code)] // no GPUI caller yet: Tauri's hook merges a second snapshot source
pub fn select(
    current: Option<&ClaudeReconciliationSnapshot>,
    candidate: ClaudeReconciliationSnapshot,
) -> ClaudeReconciliationSnapshot {
    let Some(current) = current else {
        return candidate;
    };
    if candidate.generation > current.generation {
        return candidate;
    }
    if candidate.generation < current.generation {
        return current.clone();
    }
    let current_terminal = current.status != ClaudeReconciliationStatus::Pending;
    if current_terminal || candidate.status == ClaudeReconciliationStatus::Pending {
        return current.clone();
    }
    candidate
}

/// GPUI analogue of the shell's `from_refresh`. A Claude switch and the usage reload that
/// follows it form the refresh; the first failing step sets the detail.
pub fn result_from_steps(
    switch: Result<(), String>,
    reload: Result<(), String>,
) -> ClaudeReconciliationResult {
    match (switch, reload) {
        (Err(e), _) | (Ok(()), Err(e)) => ClaudeReconciliationResult::failed(None, e),
        (Ok(()), Ok(())) => ClaudeReconciliationResult::succeeded(None, "reloaded"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_publishes_pending_snapshot() {
        let mut state = ClaudeReconciliationState::default();
        let (token, snapshot) = state.begin();
        assert_eq!(snapshot.generation, token.0);
        assert_eq!(snapshot.status, ClaudeReconciliationStatus::Pending);
        assert_eq!(state.snapshot(), Some(snapshot));
    }

    #[test]
    fn complete_stores_result_for_current_token() {
        let mut state = ClaudeReconciliationState::default();
        let (token, _) = state.begin();
        let (stored, snapshot) = state.complete(
            token,
            ClaudeReconciliationResult::succeeded(Some(7), "published"),
        );
        assert!(stored);
        assert_eq!(snapshot.status, ClaudeReconciliationStatus::Succeeded);
        assert_eq!(snapshot.provider_refresh_generation, Some(7));
        assert_eq!(state.snapshot(), Some(snapshot));
    }

    #[test]
    fn latest_reconciliation_stays_authoritative() {
        let mut state = ClaudeReconciliationState::default();
        let (older, _) = state.begin();
        let (newer, _) = state.begin();
        let (stored, stale) = state.complete(
            older,
            ClaudeReconciliationResult::succeeded(Some(1), "cacheFresh"),
        );
        assert!(!stored);
        assert_eq!(stale.status, ClaudeReconciliationStatus::Failed);
        assert_eq!(
            stale.detail,
            format!("superseded by Claude reconciliation generation {}", newer.0)
        );
        // The superseded result was not stored: the newer one is still pending.
        assert_eq!(
            state.snapshot().map(|s| s.status),
            Some(ClaudeReconciliationStatus::Pending)
        );
        let (stored, latest) =
            state.complete(newer, ClaudeReconciliationResult::failed(None, "boom"));
        assert!(stored);
        assert_eq!(latest.status, ClaudeReconciliationStatus::Failed);
        assert_eq!(latest.detail, "boom");
    }

    #[test]
    fn completing_twice_does_not_overwrite() {
        let mut state = ClaudeReconciliationState::default();
        let (token, _) = state.begin();
        state.complete(
            token,
            ClaudeReconciliationResult::succeeded(None, "noEnabledProviders"),
        );
        let (stored, _) = state.complete(token, ClaudeReconciliationResult::failed(None, "late"));
        assert!(!stored);
        assert_eq!(
            state.snapshot().map(|s| s.detail),
            Some("noEnabledProviders".to_string())
        );
    }
}

#[cfg(test)]
mod select_tests {
    use super::*;

    fn snap(generation: u64, status: ClaudeReconciliationStatus) -> ClaudeReconciliationSnapshot {
        ClaudeReconciliationSnapshot {
            generation,
            status,
            provider_refresh_generation: None,
            detail: format!("g{generation}"),
        }
    }

    #[test]
    fn select_takes_candidate_when_nothing_is_current() {
        let candidate = snap(1, ClaudeReconciliationStatus::Pending);
        assert_eq!(select(None, candidate.clone()), candidate);
    }

    #[test]
    fn select_newer_generation_wins_and_older_loses() {
        let current = snap(2, ClaudeReconciliationStatus::Succeeded);
        let newer = snap(3, ClaudeReconciliationStatus::Pending);
        assert_eq!(select(Some(&current), newer.clone()), newer);
        let older = snap(1, ClaudeReconciliationStatus::Failed);
        assert_eq!(select(Some(&current), older), current);
    }

    #[test]
    fn select_same_generation_keeps_terminal_over_pending() {
        let current = snap(4, ClaudeReconciliationStatus::Failed);
        let candidate = snap(4, ClaudeReconciliationStatus::Pending);
        assert_eq!(select(Some(&current), candidate), current);
    }

    #[test]
    fn select_same_generation_pending_yields_to_terminal() {
        let current = snap(4, ClaudeReconciliationStatus::Pending);
        let candidate = snap(4, ClaudeReconciliationStatus::Succeeded);
        assert_eq!(select(Some(&current), candidate.clone()), candidate);
    }

    #[test]
    fn local_outcome_requires_matching_terminal_generation() {
        let done = snap(5, ClaudeReconciliationStatus::Succeeded);
        assert_eq!(local_outcome(Some(&done), Some(5)), Some(done.clone()));
        assert_eq!(local_outcome(Some(&done), Some(6)), None);
        assert_eq!(local_outcome(Some(&done), None), None);
        assert_eq!(local_outcome(None, Some(5)), None);
        let pending = snap(5, ClaudeReconciliationStatus::Pending);
        assert_eq!(local_outcome(Some(&pending), Some(5)), None);
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn result_from_steps_succeeds_when_switch_and_reload_pass() {
        let r = result_from_steps(Ok(()), Ok(()));
        assert_eq!(r.status, ClaudeReconciliationStatus::Succeeded);
        assert_eq!(r.detail, "reloaded");
    }

    #[test]
    fn result_from_steps_reports_the_first_failing_step() {
        let r = result_from_steps(Err("switch failed".into()), Err("reload failed".into()));
        assert_eq!(r.status, ClaudeReconciliationStatus::Failed);
        assert_eq!(r.detail, "switch failed");
        let r = result_from_steps(Ok(()), Err("reload failed".into()));
        assert_eq!(r.status, ClaudeReconciliationStatus::Failed);
        assert_eq!(r.detail, "reload failed");
    }
}
