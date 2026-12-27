//! Auto-resume after a quota reset. Ports the non-Tauri logic of Tauri's
//! `auto_resume.rs` and `auto_resume/session_target.rs`. When a Codex or Claude CLI
//! session is running while its quota window blocks, the session is captured in
//! memory; once the window clears, the session is reopened. The state lives only in
//! memory on purpose: restarting the app drops every arm rather than guessing which
//! account or session should be reopened.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use codexbar::agent_sessions::{AgentSession, LocalAgentSessionScanner, request_session_attention};
use codexbar::core::auto_resume::{
    self as shared, QuotaSlot, ResumeSource, ResumeStep, ResumeTarget,
};
use codexbar::core::{ProviderId, ProviderStateKind, TokenAccountStore};
use codexbar::providers::dispatch::{auto_resume_providers, auto_resume_rules_for};
use codexbar::settings::Settings;

use crate::model::{Lane, Provider, RateWindow};
use crate::settings_window;

/// How often the watcher wakes, and how often it fetches at normal power.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// Under Low Power the watcher checks no more often than this.
const LOW_POWER_MIN_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// A wake this much too early still counts, so timer jitter never skips a fetch.
const WAKE_JITTER: Duration = Duration::from_secs(1);

/// One capture or resume attempt. The generation detects a clear that happened
/// while the attempt ran; the token tells two attempts in the same generation apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct InFlightOp {
    generation: u64,
    token: u64,
}

/// A running session scan, with the quota source and account it was started for.
#[derive(Clone, PartialEq, Eq, Debug)]
struct InFlightCapture {
    op: InFlightOp,
    source: ResumeSource,
    identity: String,
}

/// A running resume attempt. Once `launched` it can no longer be taken back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct InFlightResume {
    op: InFlightOp,
    launched: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ResumeArm {
    target: ResumeTarget,
    blocked_slots: Vec<QuotaSlot>,
    account_identity: Option<String>,
}

/// A newer round alone doesn't end in-flight work; what it observed can:
/// - another account, another source or the setting turned off clears the provider;
/// - the same account still blocked takes back a resume that hasn't launched, and
///   keeps the arm and a running capture;
/// - the same account restored keeps a running capture, which arms for the next round.
#[derive(Default)]
struct AutoResumeState {
    arms: HashMap<ProviderId, ResumeArm>,
    captures_in_progress: HashMap<ProviderId, InFlightCapture>,
    resumes_in_progress: HashMap<ProviderId, InFlightResume>,
    capture_generations: HashMap<ProviderId, u64>,
    newest_observed_round: Option<u64>,
}

impl AutoResumeState {
    /// Remembers the newest observed round; an older round is ignored.
    fn accept_round(&mut self, round: u64) -> bool {
        if self
            .newest_observed_round
            .is_some_and(|newest| round < newest)
        {
            return false;
        }
        self.newest_observed_round = Some(round);
        true
    }

    fn generation(&self, provider: ProviderId) -> u64 {
        self.capture_generations
            .get(&provider)
            .copied()
            .unwrap_or(0)
    }

    fn new_op(&self, provider: ProviderId) -> InFlightOp {
        InFlightOp {
            generation: self.generation(provider),
            token: next_token(),
        }
    }

    /// Drops the arm and all in-flight work for one provider, and bumps its generation
    /// so attempts that started before this call cannot land afterwards.
    fn clear_provider(&mut self, provider: ProviderId) {
        self.arms.remove(&provider);
        self.captures_in_progress.remove(&provider);
        self.resumes_in_progress.remove(&provider);
        let generation = self.generation(provider).wrapping_add(1);
        self.capture_generations.insert(provider, generation);
    }

    fn clear_disabled(&mut self, enabled: &[ProviderId]) {
        for provider in auto_resume_providers() {
            if !enabled.contains(&provider) {
                self.clear_provider(provider);
            }
        }
    }

    fn clear_provider_if_resume_owner(&mut self, provider: ProviderId, op: InFlightOp) {
        if self.owns_resume(provider, op) {
            self.clear_provider(provider);
        }
    }

    fn owns_resume(&self, provider: ProviderId, op: InFlightOp) -> bool {
        self.resumes_in_progress
            .get(&provider)
            .is_some_and(|resume| resume.op == op)
    }

    /// Clears the provider when its running capture is for another source or account.
    fn clear_capture_for_other_binding(
        &mut self,
        provider: ProviderId,
        source: ResumeSource,
        identity: &str,
    ) {
        if self
            .captures_in_progress
            .get(&provider)
            .is_some_and(|capture| capture.source != source || capture.identity != identity)
        {
            self.clear_provider(provider);
        }
    }

    /// Called for a blocked observation.
    fn begin_capture(
        &mut self,
        provider: ProviderId,
        source: ResumeSource,
        identity: &str,
    ) -> Option<InFlightOp> {
        if let Some(arm) = self.arms.get(&provider) {
            if resume_binding_matches(arm, source, Some(identity)) {
                if self
                    .resumes_in_progress
                    .get(&provider)
                    .is_some_and(|resume| !resume.launched)
                {
                    self.resumes_in_progress.remove(&provider);
                }
                return None;
            }
            self.clear_provider(provider);
        }
        self.clear_capture_for_other_binding(provider, source, identity);
        if self.captures_in_progress.contains_key(&provider) {
            return None;
        }
        let op = self.new_op(provider);
        self.captures_in_progress.insert(
            provider,
            InFlightCapture {
                op,
                source,
                identity: identity.to_owned(),
            },
        );
        Some(op)
    }

    fn finish_capture(
        &mut self,
        provider: ProviderId,
        op: InFlightOp,
        still_enabled: bool,
        arm: Option<ResumeArm>,
    ) {
        if self
            .captures_in_progress
            .get(&provider)
            .is_none_or(|capture| capture.op != op)
        {
            return;
        }
        self.captures_in_progress.remove(&provider);
        if !still_enabled
            || op.generation != self.generation(provider)
            || self.arms.contains_key(&provider)
        {
            return;
        }
        if let Some(arm) = arm {
            self.arms.insert(provider, arm);
        }
    }

    /// Called for a restored observation.
    fn begin_resume_attempt(
        &mut self,
        provider: ProviderId,
        source: ResumeSource,
        identity: &str,
        primary: Option<&RateWindow>,
        secondary: Option<&RateWindow>,
    ) -> Option<(InFlightOp, ResumeTarget)> {
        self.clear_capture_for_other_binding(provider, source, identity);
        let arm = self.arms.get(&provider)?.clone();
        if !resume_binding_matches(&arm, source, Some(identity)) {
            self.clear_provider(provider);
            return None;
        }
        if !restored(&arm, primary, secondary) || self.resumes_in_progress.contains_key(&provider) {
            return None;
        }
        let op = self.new_op(provider);
        self.resumes_in_progress.insert(
            provider,
            InFlightResume {
                op,
                launched: false,
            },
        );
        Some((op, arm.target))
    }

    /// The last check before a session is reopened. The check and the mark share one
    /// lock, so an observation either takes the attempt back first or comes too late.
    fn mark_launched(
        &mut self,
        provider: ProviderId,
        op: InFlightOp,
        target: &ResumeTarget,
        identity: &str,
    ) -> bool {
        let current = self.generation(provider) == op.generation
            && self.arms.get(&provider).is_some_and(|arm| {
                arm.target == *target
                    && resume_binding_matches(arm, target.quota_source, Some(identity))
            });
        match self.resumes_in_progress.get_mut(&provider) {
            Some(resume) if current && resume.op == op && !resume.launched => {
                resume.launched = true;
                true
            }
            _ => false,
        }
    }

    fn finish_resume_attempt(
        &mut self,
        provider: ProviderId,
        op: InFlightOp,
        target: &ResumeTarget,
        succeeded: bool,
    ) {
        if !self.owns_resume(provider, op) {
            return;
        }
        self.resumes_in_progress.remove(&provider);
        if !succeeded || op.generation != self.generation(provider) {
            return;
        }
        if self
            .arms
            .get(&provider)
            .is_some_and(|arm| arm.target == *target)
        {
            self.arms.remove(&provider);
        }
    }
}

fn cache() -> MutexGuard<'static, AutoResumeState> {
    static CACHE: OnceLock<Mutex<AutoResumeState>> = OnceLock::new();
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The state, only while `round` is still the newest observed one. Every change an
/// observation makes goes through this, so the check and the change share one lock.
fn cache_for_round(round: u64) -> Option<MutexGuard<'static, AutoResumeState>> {
    let mut state = cache();
    state.accept_round(round).then_some(state)
}

fn clear_for_round(round: u64, provider: ProviderId) {
    if let Some(mut state) = cache_for_round(round) {
        state.clear_provider(provider);
    }
}

fn next_token() -> u64 {
    static TOKEN: AtomicU64 = AtomicU64::new(1);
    TOKEN.fetch_add(1, Ordering::Relaxed)
}

fn block_on<F: Future>(future: F) -> Option<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    Some(runtime.block_on(future))
}

/// Drops the arm for one provider. Called when its accounts change.
pub fn clear(provider: ProviderId) {
    cache().clear_provider(provider);
}

/// Runs after every live refresh, off the UI thread.
pub fn observe_all(providers: &[Provider], round: u64) {
    let settings = Settings::load();
    let store = TokenAccountStore::new();
    let Some(mut state) = cache_for_round(round) else {
        return;
    };
    state.clear_disabled(&settings.get_enabled_provider_ids());
    drop(state);
    for provider in providers {
        if observes_snapshot(provider)
            && let Some(id) = ProviderId::from_cli_name(&provider.id)
        {
            observe(&settings, &store, id, provider, round);
        }
    }
}

/// A pending row was never fetched, so it must not clear an arm.
fn observes_snapshot(provider: &Provider) -> bool {
    !crate::live::is_pending(provider)
}

/// Reads "retained" from the row itself: a later round may already have changed the
/// shared set of stale providers.
fn row_is_live(row: &Provider) -> bool {
    snapshot_is_live(
        row.retained,
        row.error.is_some(),
        row.error_state,
        &row.source_label,
    )
}

/// A newer round may start observing at any point, so each change checks `round` again.
fn observe(
    settings: &Settings,
    store: &TokenAccountStore,
    id: ProviderId,
    snapshot: &Provider,
    round: u64,
) {
    if auto_resume_rules_for(id).is_none() {
        return;
    }
    if !settings.auto_resume_after_quota_reset(id)
        || !lane_is_available(store, id)
        || !snapshot_is_eligible(snapshot.token_account_id.as_deref())
    {
        clear_for_round(round, id);
        return;
    }
    let Some(identity) = shared::normalize_identity(snapshot.account_identity.as_deref()) else {
        clear_for_round(round, id);
        return;
    };
    let live = row_is_live(snapshot);
    let Some(source) = snapshot_resume_source(
        id,
        live,
        &snapshot.source_label,
        snapshot.has_successful_claude_cli_quota,
    ) else {
        if live {
            clear_for_round(round, id);
        }
        return;
    };
    let primary = lane_window(snapshot, Lane::Primary);
    let secondary = lane_window(snapshot, Lane::Secondary);
    let blocked = blocking_slots(primary, secondary);
    if blocked.is_empty() {
        let attempt = cache_for_round(round).and_then(|mut state| {
            state.begin_resume_attempt(id, source, &identity, primary, secondary)
        });
        if let Some((op, target)) = attempt {
            block_on(resume_captured_session(id, op, target, identity));
        }
        return;
    }
    let Some(op) =
        cache_for_round(round).and_then(|mut state| state.begin_capture(id, source, &identity))
    else {
        return;
    };
    let captured = block_on(capture_session(id, source)).flatten();
    let still_enabled = Settings::load().auto_resume_after_quota_reset(id);
    let arm = captured.map(|target| ResumeArm {
        target,
        blocked_slots: blocked,
        account_identity: Some(identity),
    });
    cache().finish_capture(id, op, still_enabled, arm);
}

/// A managed lane (an active token account) cannot be matched to a local process, so it never arms.
fn lane_flags(store: &TokenAccountStore, provider: ProviderId) -> (bool, bool) {
    store
        .load_provider(provider)
        .map(|data| {
            let managed = Settings::load()
                .selected_token_account(provider, Some(&data))
                .is_some();
            (managed, !managed)
        })
        .unwrap_or((false, false))
}

fn lane_is_eligible(managed: bool, unmanaged: bool) -> bool {
    unmanaged && !managed
}

fn lane_is_available(store: &TokenAccountStore, provider: ProviderId) -> bool {
    let (managed, unmanaged) = lane_flags(store, provider);
    lane_is_eligible(managed, unmanaged)
        && auto_resume_rules_for(provider)
            .and_then(|rules| rules.current_identity)
            .is_none_or(|current| current().is_some())
}

fn resume_source(
    provider: ProviderId,
    source_label: &str,
    has_cli_quota: bool,
) -> Option<ResumeSource> {
    let rules = auto_resume_rules_for(provider)?;
    (rules.quota_source)(source_label.trim(), has_cli_quota)
}

/// A row kept from an earlier refresh after a failed fetch carries no error, so it is told
/// apart by `retained`. It neither arms, resumes nor clears anything.
fn snapshot_is_live(
    retained: bool,
    has_error: bool,
    error_state: ProviderStateKind,
    source_label: &str,
) -> bool {
    !retained && shared::is_live(has_error, error_state, source_label)
}

fn snapshot_resume_source(
    provider: ProviderId,
    live: bool,
    source_label: &str,
    has_cli_quota: bool,
) -> Option<ResumeSource> {
    if !live {
        return None;
    }
    resume_source(provider, source_label, has_cli_quota)
}

fn snapshot_is_eligible(token_account_id: Option<&str>) -> bool {
    token_account_id.is_none()
}

fn lane_window(snapshot: &Provider, lane: Lane) -> Option<&RateWindow> {
    snapshot
        .windows
        .iter()
        .find(|(_, _, window_lane)| *window_lane == lane)
        .map(|(_, window, _)| window)
}

fn resume_binding_matches(arm: &ResumeArm, source: ResumeSource, identity: Option<&str>) -> bool {
    arm.target.quota_source == source && arm.account_identity.as_deref() == identity
}

fn blocking_slots(primary: Option<&RateWindow>, secondary: Option<&RateWindow>) -> Vec<QuotaSlot> {
    let mut slots = Vec::new();
    if primary.is_some_and(is_blocking_window) {
        slots.push(QuotaSlot::Primary);
    }
    if secondary.is_some_and(is_blocking_window) {
        slots.push(QuotaSlot::Secondary);
    }
    slots
}

fn is_blocking_window(window: &RateWindow) -> bool {
    shared::window_blocks(window.informational, window.exhausted, window.used)
}

fn is_available_window(window: Option<&RateWindow>) -> bool {
    window.is_some_and(|w| shared::window_available(w.informational, w.exhausted, w.used))
}

fn restored(arm: &ResumeArm, primary: Option<&RateWindow>, secondary: Option<&RateWindow>) -> bool {
    arm.blocked_slots.iter().all(|slot| match slot {
        QuotaSlot::Primary => is_available_window(primary),
        QuotaSlot::Secondary => is_available_window(secondary),
    })
}

async fn capture_session(provider: ProviderId, source: ResumeSource) -> Option<ResumeTarget> {
    // Managed lanes are ruled out by lane_is_available before this runs.
    let result = LocalAgentSessionScanner::default().scan().await;
    if result.error.is_some() {
        return None;
    }
    capture_target_from_sessions(provider, source, false, &result.sessions)
}

fn capture_target_from_sessions(
    provider: ProviderId,
    source: ResumeSource,
    managed: bool,
    sessions: &[AgentSession],
) -> Option<ResumeTarget> {
    if managed {
        return None;
    }
    let rules = auto_resume_rules_for(provider)?;
    shared::sole_active_target(rules, provider, source, sessions)
}

fn provider_arms_watcher(setting_on: bool, lane_available: bool) -> bool {
    setting_on && lane_available
}

/// Checks the attempt again and marks it launched. False means nothing may be reopened.
fn start_launch(
    provider: ProviderId,
    op: InFlightOp,
    target: &ResumeTarget,
    identity: &str,
) -> bool {
    let settings = Settings::load();
    if !settings.auto_resume_after_quota_reset(provider)
        || !lane_is_available(&TokenAccountStore::new(), provider)
    {
        return false;
    }
    let Some(rules) = auto_resume_rules_for(provider) else {
        return false;
    };
    if !shared::identity_is_current(rules, Some(identity)) {
        return false;
    }
    cache().mark_launched(provider, op, target, identity)
}

async fn resume_captured_session(
    provider: ProviderId,
    op: InFlightOp,
    target: ResumeTarget,
    identity: String,
) {
    let Some(rules) = auto_resume_rules_for(provider) else {
        cache().clear_provider_if_resume_owner(provider, op);
        return;
    };
    let result = LocalAgentSessionScanner::default().scan().await;
    if result.error.is_some() {
        cache().finish_resume_attempt(provider, op, &target, false);
        return;
    }
    let matched = shared::matching_session(rules, &target, &result.sessions);
    match shared::resume_step(rules, &target, matched) {
        ResumeStep::Attention => {
            let Some(session) = matched else {
                cache().finish_resume_attempt(provider, op, &target, false);
                return;
            };
            if !start_launch(provider, op, &target, &identity) {
                cache().clear_provider_if_resume_owner(provider, op);
                return;
            }
            // This runs after a background refresh, not a user action: flash the window's
            // taskbar button rather than restoring and activating it over the app the user is working in.
            let attention = request_session_attention(session);
            cache().finish_resume_attempt(provider, op, &target, attention.is_ok());
        }
        ResumeStep::Launch => {
            if !start_launch(provider, op, &target, &identity) {
                cache().clear_provider_if_resume_owner(provider, op);
                return;
            }
            let succeeded = shared::launch_resume(rules, &target).is_ok();
            cache().finish_resume_attempt(provider, op, &target, succeeded);
        }
        ResumeStep::Abandon => cache().finish_resume_attempt(provider, op, &target, false),
    }
}

/// Whether an enabled provider has auto-resume on and a lane to watch. The lane check reads
/// account, settings and credential files, so it runs only where the setting is on.
fn watcher_is_armed(settings: &Settings, lane_available: impl Fn(ProviderId) -> bool) -> bool {
    settings.get_enabled_provider_ids().into_iter().any(|id| {
        let setting_on = settings.auto_resume_after_quota_reset(id);
        auto_resume_rules_for(id).is_some()
            && provider_arms_watcher(setting_on, setting_on && lane_available(id))
    })
}

/// The watcher's cadence: None when no enabled provider has auto-resume on.
pub fn watcher_interval(settings: &Settings) -> Option<Duration> {
    if !watcher_is_armed(settings, |id| {
        lane_is_available(&TokenAccountStore::new(), id)
    }) {
        return None;
    }
    let low_power = settings
        .low_power_mode_preference
        .resolve(settings_window::battery_saver_on());
    Some(automatic_interval(REFRESH_INTERVAL, low_power))
}

fn automatic_interval(requested: Duration, low_power: bool) -> Duration {
    if low_power {
        requested.max(LOW_POWER_MIN_INTERVAL)
    } else {
        requested
    }
}

/// Whether the watcher fetches on this wake. `since_last` is the time since its last fetch
/// started; None means it has not fetched since it was armed, so it fetches now.
pub fn watcher_fetch_is_due(since_last: Option<Duration>, interval: Duration) -> bool {
    since_last.is_none_or(|elapsed| elapsed >= interval.saturating_sub(WAKE_JITTER))
}

#[cfg(test)]
mod idle_tests;

#[cfg(test)]
mod watch_cadence_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::agent_sessions::{
        AgentSessionActivity, AgentSessionFocusTarget, AgentSessionProvider, AgentSessionSource,
        AgentSessionState, AgentSessionWorkspace,
    };
    use codexbar::core::auto_resume::{ResumeCommand, normalize_identity, valid_session_id};
    use std::path::{Path, PathBuf};

    const SESSION_ID: &str = "12345678-1234-1234-1234-123456789abc";

    fn build_resume_command(
        target: &ResumeTarget,
        executable: &Path,
    ) -> Result<ResumeCommand, String> {
        let rules = auto_resume_rules_for(target.provider)
            .ok_or_else(|| "provider does not support auto-resume".to_string())?;
        shared::resume_command(rules, target, executable.to_path_buf())
    }

    fn window(used: f64, exhausted: bool, informational: bool) -> RateWindow {
        RateWindow {
            used,
            remaining: 100.0 - used,
            minutes: Some(300.0),
            reset: None,
            resets_at: None,
            regenerates: false,
            hidden: false,
            informational,
            exhausted,
            extra_id: None,
            pace: None,
            description_is_detail: false,
            daily_target: None,
            block: None,
        }
    }

    fn target(provider: ProviderId) -> ResumeTarget {
        let (quota_source, cwd) = match provider {
            ProviderId::Claude => (
                ResumeSource::ClaudeCli,
                if cfg!(windows) {
                    r"C:\work space"
                } else {
                    "/tmp/work space"
                },
            ),
            _ => (
                ResumeSource::CodexOAuth,
                if cfg!(windows) {
                    r"C:\work space"
                } else {
                    "/tmp/work space"
                },
            ),
        };
        ResumeTarget {
            provider,
            quota_source,
            session_id: SESSION_ID.to_string(),
            cwd: PathBuf::from(cwd),
            transcript_path: None,
            token_account_id: None,
        }
    }

    fn arm(provider: ProviderId) -> ResumeArm {
        ResumeArm {
            target: target(provider),
            blocked_slots: vec![QuotaSlot::Primary],
            account_identity: Some("acct-a".to_string()),
        }
    }

    fn capture(op: InFlightOp) -> InFlightCapture {
        InFlightCapture {
            op,
            source: ResumeSource::CodexOAuth,
            identity: "acct-a".to_string(),
        }
    }

    fn resume(op: InFlightOp) -> InFlightResume {
        InFlightResume {
            op,
            launched: false,
        }
    }

    fn active_cli_session(id: &str, cwd: &Path) -> AgentSession {
        AgentSession {
            id: id.to_string(),
            provider: AgentSessionProvider::Codex,
            dialect: None,
            session_name: None,
            source: AgentSessionSource::Cli,
            state: AgentSessionState::Active,
            pid: Some(1234),
            transcript_path: None,
            host: "localhost".to_string(),
            workspace: AgentSessionWorkspace {
                cwd: Some(cwd.to_string_lossy().into_owned()),
                project_name: None,
            },
            activity: AgentSessionActivity {
                started_at: None,
                last_activity_at: None,
            },
            focus_target: AgentSessionFocusTarget::Process { pid: 1234 },
        }
    }

    fn test_workspace(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "codexbar-auto-resume-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temporary workspace");
        std::fs::canonicalize(&path).expect("canonical workspace")
    }

    #[test]
    fn blocking_slots_ignore_informational_windows() {
        let primary = window(100.0, true, false);
        let secondary = window(100.0, true, true);
        assert_eq!(
            blocking_slots(Some(&primary), Some(&secondary)),
            vec![QuotaSlot::Primary]
        );
    }

    #[test]
    fn an_arm_can_be_consumed_only_after_its_blocked_window_is_available() {
        let arm = arm(ProviderId::Codex);
        let exhausted = window(100.0, true, false);
        let available = window(20.0, false, false);
        assert!(!restored(&arm, Some(&exhausted), None));
        assert!(restored(&arm, Some(&available), None));
    }

    #[test]
    fn exact_cli_arguments_have_no_prompt_argument() {
        let codex = build_resume_command(&target(ProviderId::Codex), Path::new("codex.exe"))
            .expect("codex command");
        assert_eq!(codex.program, PathBuf::from("codex.exe"));
        assert_eq!(
            codex.args,
            vec!["resume".to_string(), SESSION_ID.to_string()]
        );

        let claude = build_resume_command(&target(ProviderId::Claude), Path::new("claude.exe"))
            .expect("claude command");
        assert_eq!(
            claude.args,
            vec!["--resume".to_string(), SESSION_ID.to_string()]
        );
    }

    #[test]
    fn batch_shims_keep_exact_resume_arguments() {
        let shim = Path::new(r"C:\Program Files\Claude\claude.cmd");
        let command =
            build_resume_command(&target(ProviderId::Claude), shim).expect("shim command");
        assert_eq!(command.program, shim.to_path_buf());
        assert_eq!(
            command.args,
            vec!["--resume".to_string(), SESSION_ID.to_string()]
        );
    }

    #[test]
    fn unsafe_or_pid_session_ids_are_rejected() {
        assert!(valid_session_id("pid:42").is_none());
        assert!(valid_session_id("id with spaces").is_none());
        let mut bad = target(ProviderId::Claude);
        bad.session_id = "pid:42".to_string();
        assert!(build_resume_command(&bad, Path::new("claude.exe")).is_err());
    }

    #[test]
    fn capture_requires_one_active_local_cli_session() {
        let dir = test_workspace("capture-one");
        let first = "12345678-1234-1234-1234-123456789abc";
        let second = "87654321-4321-4321-4321-cba987654321";
        let one = vec![active_cli_session(first, &dir)];
        let captured =
            capture_target_from_sessions(ProviderId::Codex, ResumeSource::CodexOAuth, false, &one)
                .expect("one session captures");
        assert_eq!(captured.cwd, dir);

        let two = vec![
            active_cli_session(first, &dir),
            active_cli_session(second, &dir),
        ];
        assert!(
            capture_target_from_sessions(ProviderId::Codex, ResumeSource::CodexOAuth, false, &two)
                .is_none()
        );
    }

    #[test]
    fn managed_codex_without_account_correlation_stays_unarmed() {
        let dir = test_workspace("managed");
        let sessions = vec![active_cli_session(SESSION_ID, &dir)];
        assert!(
            capture_target_from_sessions(
                ProviderId::Codex,
                ResumeSource::CodexOAuth,
                true,
                &sessions
            )
            .is_none()
        );
    }

    #[test]
    fn claude_requires_proven_cli_quota_for_auto_resume() {
        assert!(resume_source(ProviderId::Claude, "web", false).is_none());
        assert_eq!(
            resume_source(ProviderId::Claude, "cli", true),
            Some(ResumeSource::ClaudeCli)
        );
    }

    #[test]
    fn auto_resume_source_is_bound_to_the_provider_snapshot() {
        assert_eq!(
            resume_source(ProviderId::Codex, "oauth", false),
            Some(ResumeSource::CodexOAuth)
        );
        assert_eq!(
            resume_source(ProviderId::Codex, "pat", false),
            Some(ResumeSource::CodexPat)
        );
        assert!(resume_source(ProviderId::Codex, "web", false).is_none());
    }

    #[test]
    fn codex_binding_requires_a_stable_account_identity() {
        assert_eq!(normalize_identity(None), None);
        assert_eq!(normalize_identity(Some("  ")), None);
        assert_eq!(
            normalize_identity(Some(" acct-a ")),
            Some("acct-a".to_string())
        );

        let bound = arm(ProviderId::Codex);
        assert!(resume_binding_matches(
            &bound,
            ResumeSource::CodexOAuth,
            Some("acct-a")
        ));
        assert!(!resume_binding_matches(
            &bound,
            ResumeSource::CodexPat,
            Some("acct-a")
        ));
        assert!(!resume_binding_matches(
            &bound,
            ResumeSource::CodexOAuth,
            Some("acct-b")
        ));
        assert!(!resume_binding_matches(
            &bound,
            ResumeSource::CodexOAuth,
            None
        ));
    }

    #[test]
    fn managed_token_account_lanes_are_not_auto_resume_eligible() {
        assert!(lane_is_eligible(false, true));
        assert!(!lane_is_eligible(true, true));
        assert!(!lane_is_eligible(false, false));
    }

    #[test]
    fn disabled_providers_clear_resume_state() {
        let mut state = AutoResumeState::default();
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .arms
            .insert(ProviderId::Claude, arm(ProviderId::Claude));
        state.clear_disabled(&[ProviderId::Claude]);
        assert!(!state.arms.contains_key(&ProviderId::Codex));
        assert!(state.arms.contains_key(&ProviderId::Claude));
    }

    #[test]
    fn failed_resume_attempt_keeps_the_arm() {
        let mut state = AutoResumeState::default();
        let op = InFlightOp {
            generation: 0,
            token: 1,
        };
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .resumes_in_progress
            .insert(ProviderId::Codex, resume(op));
        state.finish_resume_attempt(ProviderId::Codex, op, &target(ProviderId::Codex), false);
        assert!(state.arms.contains_key(&ProviderId::Codex));
        assert!(!state.resumes_in_progress.contains_key(&ProviderId::Codex));
    }

    #[test]
    fn stale_capture_completion_cannot_clear_a_newer_capture_marker() {
        let mut state = AutoResumeState::default();
        let first = InFlightOp {
            generation: 0,
            token: 1,
        };
        let second = InFlightOp {
            generation: 1,
            token: 2,
        };
        state
            .captures_in_progress
            .insert(ProviderId::Codex, capture(first));
        state.clear_provider(ProviderId::Codex);
        state
            .captures_in_progress
            .insert(ProviderId::Codex, capture(second));
        state.finish_capture(ProviderId::Codex, first, true, None);
        assert_eq!(
            state.captures_in_progress.get(&ProviderId::Codex),
            Some(&capture(second))
        );
        assert!(state.arms.is_empty());
    }

    #[test]
    fn stale_resume_completion_cannot_clear_a_newer_resume_marker_or_arm() {
        let mut state = AutoResumeState::default();
        let first = InFlightOp {
            generation: 0,
            token: 1,
        };
        let second = InFlightOp {
            generation: 1,
            token: 2,
        };
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .resumes_in_progress
            .insert(ProviderId::Codex, resume(first));
        state.clear_provider(ProviderId::Codex);
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .resumes_in_progress
            .insert(ProviderId::Codex, resume(second));
        state.finish_resume_attempt(ProviderId::Codex, first, &target(ProviderId::Codex), true);
        assert_eq!(
            state.resumes_in_progress.get(&ProviderId::Codex),
            Some(&resume(second))
        );
        assert!(state.arms.contains_key(&ProviderId::Codex));
    }

    #[test]
    fn stale_resume_invalidation_cannot_clear_a_newer_lease() {
        let mut state = AutoResumeState::default();
        let first = InFlightOp {
            generation: 0,
            token: 1,
        };
        let second = InFlightOp {
            generation: 1,
            token: 2,
        };
        state.clear_provider(ProviderId::Codex);
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .resumes_in_progress
            .insert(ProviderId::Codex, resume(second));
        state.clear_provider_if_resume_owner(ProviderId::Codex, first);
        assert!(state.arms.contains_key(&ProviderId::Codex));
        assert_eq!(
            state.resumes_in_progress.get(&ProviderId::Codex),
            Some(&resume(second))
        );
        assert_eq!(state.capture_generations.get(&ProviderId::Codex), Some(&1));
    }

    #[test]
    fn disabling_resume_cancels_an_in_flight_attempt() {
        let mut state = AutoResumeState::default();
        let op = InFlightOp {
            generation: 0,
            token: 1,
        };
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state
            .resumes_in_progress
            .insert(ProviderId::Codex, resume(op));
        state.clear_provider(ProviderId::Codex);
        assert!(state.arms.is_empty());
        assert!(state.resumes_in_progress.is_empty());
        assert_eq!(state.capture_generations.get(&ProviderId::Codex), Some(&1));
    }

    #[test]
    fn a_late_round_observation_keeps_the_newer_arm() {
        let mut state = AutoResumeState::default();
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        assert!(state.accept_round(2));
        assert!(!state.accept_round(1));
        assert!(state.arms.contains_key(&ProviderId::Codex));
    }

    #[test]
    fn an_observation_overtaken_by_a_newer_round_changes_nothing() {
        // Other tests clear arms in the shared state while they hold this lock.
        let _guard = crate::view_tests::save_lock();
        let claude = ProviderId::Claude;
        let settings = Settings::default();
        assert!(!settings.auto_resume_after_quota_reset(claude));
        let store = TokenAccountStore::with_path(PathBuf::from("unused"));
        let row = crate::live::pending_provider(claude);
        let newer = {
            let mut state = cache();
            let newer = state.newest_observed_round.unwrap_or(0) + 1;
            assert!(state.accept_round(newer));
            state.arms.insert(claude, arm(claude));
            newer
        };
        // The older round passed its first check before the newer one arrived.
        observe(&settings, &store, claude, &row, newer - 1);
        assert!(cache().arms.contains_key(&claude));
        assert!(cache_for_round(newer - 1).is_none());
        // The newest round still clears an arm whose setting is off.
        observe(&settings, &store, claude, &row, newer);
        assert!(!cache().arms.contains_key(&claude));
    }

    const CODEX: ProviderId = ProviderId::Codex;
    const OAUTH: ResumeSource = ResumeSource::CodexOAuth;

    /// An arm for `acct-a` with a resume attempt that hasn't launched.
    fn resuming_state() -> (AutoResumeState, InFlightOp, ResumeTarget) {
        let mut state = AutoResumeState::default();
        state.arms.insert(CODEX, arm(CODEX));
        let available = window(20.0, false, false);
        let (op, target) = state
            .begin_resume_attempt(CODEX, OAUTH, "acct-a", Some(&available), None)
            .expect("the restored window starts an attempt");
        (state, op, target)
    }

    #[test]
    fn a_newer_round_for_the_same_account_keeps_a_running_capture() {
        let available = window(20.0, false, false);
        for restored in [false, true] {
            let mut state = AutoResumeState::default();
            assert!(state.accept_round(1));
            let op = state.begin_capture(CODEX, OAUTH, "acct-a").unwrap();
            assert!(state.accept_round(2));
            if restored {
                let attempt =
                    state.begin_resume_attempt(CODEX, OAUTH, "acct-a", Some(&available), None);
                assert!(attempt.is_none());
            } else {
                assert!(state.begin_capture(CODEX, OAUTH, "acct-a").is_none());
            }
            state.finish_capture(CODEX, op, true, Some(arm(CODEX)));
            assert!(state.arms.contains_key(&CODEX), "restored: {restored}");
        }
    }

    #[test]
    fn a_newer_round_for_another_account_or_source_drops_a_running_capture() {
        let available = window(20.0, false, false);
        for (source, identity) in [(OAUTH, "acct-b"), (ResumeSource::CodexPat, "acct-a")] {
            for restored in [false, true] {
                let mut state = AutoResumeState::default();
                let op = state.begin_capture(CODEX, OAUTH, "acct-a").unwrap();
                if restored {
                    let attempt =
                        state.begin_resume_attempt(CODEX, source, identity, Some(&available), None);
                    assert!(attempt.is_none());
                } else {
                    let newer = state.begin_capture(CODEX, source, identity);
                    assert!(newer.is_some_and(|newer| newer != op));
                }
                state.finish_capture(CODEX, op, true, Some(arm(CODEX)));
                assert!(state.arms.is_empty(), "{identity} restored: {restored}");
                assert_eq!(state.captures_in_progress.contains_key(&CODEX), !restored);
            }
        }
    }

    #[test]
    fn a_newer_blocked_round_takes_back_a_resume_that_has_not_launched() {
        let (mut state, op, target) = resuming_state();
        assert!(state.begin_capture(CODEX, OAUTH, "acct-a").is_none());
        assert!(!state.mark_launched(CODEX, op, &target, "acct-a"));
        // The attempt ends without touching the arm, which waits for the next reset.
        state.clear_provider_if_resume_owner(CODEX, op);
        assert!(state.arms.contains_key(&CODEX));
        let available = window(20.0, false, false);
        assert!(
            state
                .begin_resume_attempt(CODEX, OAUTH, "acct-a", Some(&available), None)
                .is_some()
        );
    }

    #[test]
    fn a_launched_resume_is_neither_taken_back_nor_started_twice() {
        let (mut state, op, target) = resuming_state();
        assert!(state.mark_launched(CODEX, op, &target, "acct-a"));
        assert!(!state.mark_launched(CODEX, op, &target, "acct-a"));
        assert!(state.begin_capture(CODEX, OAUTH, "acct-a").is_none());
        let available = window(20.0, false, false);
        assert!(
            state
                .begin_resume_attempt(CODEX, OAUTH, "acct-a", Some(&available), None)
                .is_none()
        );
        state.finish_resume_attempt(CODEX, op, &target, true);
        assert!(state.arms.is_empty());
        assert!(state.resumes_in_progress.is_empty());
    }

    #[test]
    fn a_resume_for_an_account_that_changed_cannot_launch() {
        let (mut state, op, target) = resuming_state();
        assert!(state.begin_capture(CODEX, OAUTH, "acct-b").is_some());
        assert!(!state.mark_launched(CODEX, op, &target, "acct-a"));
        assert!(state.arms.is_empty());
    }

    #[test]
    fn a_pending_row_observation_keeps_the_arm() {
        let pending = crate::live::pending_provider(ProviderId::Codex);
        assert!(!observes_snapshot(&pending));
        let mut state = AutoResumeState::default();
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        assert!(state.accept_round(1));
        if observes_snapshot(&pending) {
            state.clear_provider(ProviderId::Codex);
        }
        assert!(state.arms.contains_key(&ProviderId::Codex));
    }

    #[test]
    fn low_power_floors_the_watcher_interval() {
        assert_eq!(
            automatic_interval(REFRESH_INTERVAL, false),
            Duration::from_secs(60)
        );
        assert_eq!(
            automatic_interval(REFRESH_INTERVAL, true),
            Duration::from_secs(1800)
        );
    }

    #[test]
    fn claude_reduced_fidelity_cli_label_arms_with_proven_quota() {
        assert!(matches!(
            resume_source(ProviderId::Claude, "cli (reduced fidelity)", true),
            Some(ResumeSource::ClaudeCli)
        ));
        assert!(resume_source(ProviderId::Claude, "cli (reduced fidelity)", false).is_none());
    }

    #[test]
    fn snapshot_that_is_not_live_yields_no_resume_source() {
        use ProviderStateKind::{Ready, Unknown};

        // (retained, has_error, state, label, live)
        let cases = [
            (false, false, Ready, "cli (reduced fidelity)", true),
            (true, false, Ready, "cli (reduced fidelity)", false),
            (true, false, Ready, "cli", false),
            (false, true, Ready, "cli", false),
            (false, false, Unknown, "cli", false),
            (false, false, Ready, "offline", false),
        ];
        for (retained, has_error, state, label, expected) in cases {
            let live = snapshot_is_live(retained, has_error, state, label);
            assert_eq!(live, expected, "{retained} {has_error} {label}");
            assert_eq!(
                snapshot_resume_source(ProviderId::Claude, live, label, true).is_some(),
                expected,
                "{retained} {has_error} {label}"
            );
        }
    }

    #[test]
    fn a_later_round_does_not_change_whether_a_row_is_live() {
        let _guard = crate::view_tests::save_lock();
        let mut row = Provider {
            hidden_windows: Vec::new(),
            id: ProviderId::Claude.cli_name().into(),
            name: "Claude".into(),
            plan: None,
            email: None,
            updated_at: None,
            error: None,
            pace_authoritative: false,
            windows: Vec::new(),
            source_label: "cli".into(),
            cost: None,
            error_state: ProviderStateKind::Ready,
            token_account_id: None,
            organization: None,
            account_identity: None,
            balance_text: None,
            balance_label: None,
            has_successful_claude_cli_quota: false,
            retained: false,
        };

        crate::model::set_stale_providers([row.id.clone()].into());
        assert!(row_is_live(&row), "a fresh row stays live");
        row.retained = true;
        crate::model::set_stale_providers(Default::default());
        assert!(!row_is_live(&row), "a retained row stays not live");
    }

    #[test]
    fn snapshot_with_token_account_is_not_eligible() {
        assert!(!snapshot_is_eligible(Some("account")));
        assert!(snapshot_is_eligible(None));
    }

    #[test]
    fn watcher_arms_only_with_setting_and_available_lane() {
        assert!(provider_arms_watcher(true, true));
        assert!(!provider_arms_watcher(true, false));
        assert!(!provider_arms_watcher(false, true));
    }
}
