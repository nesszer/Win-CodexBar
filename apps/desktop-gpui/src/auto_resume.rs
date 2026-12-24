//! Auto-resume after a quota reset. Ports the non-Tauri logic of Tauri's
//! `auto_resume.rs` and `auto_resume/session_target.rs`. When a Codex or Claude CLI
//! session is running while its quota window blocks, the session is captured in
//! memory; once the window clears, the session is reopened. The state lives only in
//! memory on purpose: restarting the app drops every arm rather than guessing which
//! account or session should be reopened.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use codexbar::agent_sessions::{
    AgentSession, AgentSessionProvider, AgentSessionSource, AgentSessionState,
    LocalAgentSessionScanner, request_session_attention,
};
use codexbar::core::{ProviderId, ProviderStateKind, TokenAccountStore};
use codexbar::providers::claude::auto_resume_identity;
use codexbar::settings::Settings;

use crate::model::{Lane, Provider, RateWindow};
use crate::settings_window;

/// Longest session id accepted from the CLI's session list.
const MAX_SESSION_ID_LEN: usize = 256;

/// How often the watcher checks for a reset while auto-resume is on.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// Under Low Power the watcher checks no more often than this.
const LOW_POWER_MIN_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum QuotaSlot {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResumeSource {
    CodexPat,
    CodexOAuth,
    ClaudeCli,
}

/// One capture or resume attempt. The generation detects a clear that happened
/// while the attempt ran; the token tells two attempts in the same generation apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct InFlightOp {
    generation: u64,
    token: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ResumeTarget {
    provider: ProviderId,
    quota_source: ResumeSource,
    session_id: String,
    cwd: PathBuf,
    transcript_path: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ResumeArm {
    target: ResumeTarget,
    blocked_slots: Vec<QuotaSlot>,
    account_identity: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ResumeCommand {
    program: PathBuf,
    args: Vec<String>,
}

#[derive(Default)]
struct AutoResumeState {
    arms: HashMap<ProviderId, ResumeArm>,
    captures_in_progress: HashMap<ProviderId, InFlightOp>,
    resumes_in_progress: HashMap<ProviderId, InFlightOp>,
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
        for provider in [ProviderId::Codex, ProviderId::Claude] {
            if !enabled.contains(&provider) {
                self.clear_provider(provider);
            }
        }
    }

    fn clear_provider_if_resume_owner(&mut self, provider: ProviderId, op: InFlightOp) {
        if self.resumes_in_progress.get(&provider) == Some(&op) {
            self.clear_provider(provider);
        }
    }

    fn begin_capture(
        &mut self,
        provider: ProviderId,
        source: ResumeSource,
        identity: &str,
    ) -> Option<InFlightOp> {
        if let Some(arm) = self.arms.get(&provider) {
            if resume_binding_matches(arm, source, Some(identity)) {
                return None;
            }
            self.clear_provider(provider);
        }
        if self.captures_in_progress.contains_key(&provider) {
            return None;
        }
        let op = self.new_op(provider);
        self.captures_in_progress.insert(provider, op);
        Some(op)
    }

    fn finish_capture(
        &mut self,
        provider: ProviderId,
        op: InFlightOp,
        still_enabled: bool,
        arm: Option<ResumeArm>,
    ) {
        if self.captures_in_progress.get(&provider) != Some(&op) {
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

    /// Finishes a capture started in `round`. Once a newer round has been observed the
    /// result is outdated: the capture ends, but nothing is armed.
    fn finish_capture_in_round(
        &mut self,
        round: u64,
        provider: ProviderId,
        op: InFlightOp,
        still_enabled: bool,
        arm: Option<ResumeArm>,
    ) {
        let current = self.accept_round(round);
        self.finish_capture(provider, op, still_enabled && current, arm);
    }

    fn begin_resume_attempt(
        &mut self,
        provider: ProviderId,
        source: ResumeSource,
        identity: &str,
        primary: Option<&RateWindow>,
        secondary: Option<&RateWindow>,
    ) -> Option<(InFlightOp, ResumeTarget)> {
        let arm = self.arms.get(&provider)?.clone();
        if !resume_binding_matches(&arm, source, Some(identity)) {
            self.clear_provider(provider);
            return None;
        }
        if !restored(&arm, primary, secondary) || self.resumes_in_progress.contains_key(&provider) {
            return None;
        }
        let op = self.new_op(provider);
        self.resumes_in_progress.insert(provider, op);
        Some((op, arm.target))
    }

    fn finish_resume_attempt(
        &mut self,
        provider: ProviderId,
        op: InFlightOp,
        target: &ResumeTarget,
        succeeded: bool,
    ) {
        if self.resumes_in_progress.get(&provider) != Some(&op) {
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

/// A newer round may start observing at any point, so each change checks `round` again.
fn observe(
    settings: &Settings,
    store: &TokenAccountStore,
    id: ProviderId,
    snapshot: &Provider,
    round: u64,
) {
    if !matches!(id, ProviderId::Codex | ProviderId::Claude) {
        return;
    }
    if !settings.auto_resume_after_quota_reset(id) || !lane_is_available(store, id) {
        clear_for_round(round, id);
        return;
    }
    let Some(identity) = normalize_identity(snapshot.account_identity.as_deref()) else {
        clear_for_round(round, id);
        return;
    };
    let Some(source) = resume_source(
        id,
        &snapshot.source_label,
        snapshot.has_successful_claude_cli_quota,
    ) else {
        if is_live_snapshot(snapshot) {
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
    cache().finish_capture_in_round(round, id, op, still_enabled, arm);
}

/// A managed lane (an active token account) cannot be matched to a local process, so it never arms.
fn lane_flags(store: &TokenAccountStore, provider: ProviderId) -> (bool, bool) {
    store
        .load_provider(provider)
        .map(|data| {
            let managed = data.active_account().is_some();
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
        && (provider != ProviderId::Claude || auto_resume_identity().is_some())
}

fn resume_source(
    provider: ProviderId,
    source_label: &str,
    has_successful_claude_cli_quota: bool,
) -> Option<ResumeSource> {
    let label = source_label.trim();
    match provider {
        ProviderId::Codex if label.eq_ignore_ascii_case("oauth") => Some(ResumeSource::CodexOAuth),
        ProviderId::Codex if label.eq_ignore_ascii_case("pat") => Some(ResumeSource::CodexPat),
        ProviderId::Claude
            if has_successful_claude_cli_quota && label.eq_ignore_ascii_case("cli") =>
        {
            Some(ResumeSource::ClaudeCli)
        }
        _ => None,
    }
}

fn normalize_identity(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|identity| !identity.is_empty())
        .map(str::to_string)
}

fn is_live_snapshot(snapshot: &Provider) -> bool {
    snapshot.error.is_none()
        && matches!(snapshot.error_state, ProviderStateKind::Ready)
        && !snapshot.source_label.trim().eq_ignore_ascii_case("offline")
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
    !window.informational && (window.exhausted || window.used >= 100.0)
}

fn is_available_window(window: Option<&RateWindow>) -> bool {
    window.is_some_and(|w| !w.informational && !w.exhausted && w.used < 100.0)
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
    let mut candidates = sessions
        .iter()
        .filter_map(|session| target_from_active_session(provider, source, session));
    let target = candidates.next()?;
    // Two live candidates cannot be told apart, so neither is captured.
    candidates.next().is_none().then_some(target)
}

fn target_from_active_session(
    provider: ProviderId,
    source: ResumeSource,
    session: &AgentSession,
) -> Option<ResumeTarget> {
    if session.state != AgentSessionState::Active || session.pid.is_none() {
        return None;
    }
    target_from_session(provider, source, session)
}

fn target_from_session(
    provider: ProviderId,
    source: ResumeSource,
    session: &AgentSession,
) -> Option<ResumeTarget> {
    let expected = match provider {
        ProviderId::Codex => AgentSessionProvider::Codex,
        ProviderId::Claude => AgentSessionProvider::Claude,
        _ => return None,
    };
    if session.provider != expected
        || session.source != AgentSessionSource::Cli
        || !is_local_host(&session.host)
    {
        return None;
    }
    let session_id = valid_session_id(&session.id)?.to_string();
    let cwd = canonical_workspace(session.workspace.cwd.as_deref())?;
    let transcript_path = session
        .transcript_path
        .as_deref()
        .and_then(canonical_transcript);
    Some(ResumeTarget {
        provider,
        quota_source: source,
        session_id,
        cwd,
        transcript_path,
    })
}

fn matching_session<'a>(
    target: &ResumeTarget,
    sessions: &'a [AgentSession],
) -> Option<&'a AgentSession> {
    sessions.iter().find(|session| {
        target_from_session(target.provider, target.quota_source, session).is_some_and(
            |candidate| {
                candidate.provider == target.provider
                    && candidate.session_id == target.session_id
                    && candidate.cwd == target.cwd
            },
        )
    })
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    std::env::var("COMPUTERNAME").is_ok_and(|name| {
        let name = name.trim();
        !name.is_empty() && name.eq_ignore_ascii_case(host)
    })
}

fn canonical_workspace(raw: Option<&str>) -> Option<PathBuf> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    std::fs::canonicalize(path)
        .ok()
        .filter(|canonical| canonical.is_dir())
}

fn canonical_transcript(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw.trim());
    path.is_file()
        .then(|| std::fs::canonicalize(path).ok())
        .flatten()
}

fn transcript_is_still_present(target: &ResumeTarget) -> bool {
    target.provider == ProviderId::Claude
        && target
            .transcript_path
            .as_ref()
            .is_some_and(|path| path.is_file())
}

fn valid_session_id(raw: &str) -> Option<&str> {
    let id = raw.trim();
    let valid = !id.is_empty()
        && id.len() <= MAX_SESSION_ID_LEN
        && !id.starts_with("pid:")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    valid.then_some(id)
}

fn resume_attempt_is_still_valid(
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
    if provider == ProviderId::Claude
        && normalize_identity(auto_resume_identity().as_deref()).as_deref() != Some(identity)
    {
        return false;
    }
    let state = cache();
    state.resumes_in_progress.get(&provider) == Some(&op)
        && state.generation(provider) == op.generation
        && state.arms.get(&provider).is_some_and(|arm| {
            arm.target == *target
                && resume_binding_matches(arm, target.quota_source, Some(identity))
        })
}

async fn resume_captured_session(
    provider: ProviderId,
    op: InFlightOp,
    target: ResumeTarget,
    identity: String,
) {
    let result = LocalAgentSessionScanner::default().scan().await;
    if result.error.is_some() {
        cache().finish_resume_attempt(provider, op, &target, false);
        return;
    }
    if let Some(session) = matching_session(&target, &result.sessions).filter(|s| s.pid.is_some()) {
        if !resume_attempt_is_still_valid(provider, op, &target, &identity) {
            cache().clear_provider_if_resume_owner(provider, op);
            return;
        }
        // This runs after a background refresh, not a user action: flash the window's
        // taskbar button rather than restoring and activating it over the app the user is working in.
        let attention = request_session_attention(session);
        cache().finish_resume_attempt(provider, op, &target, attention.is_ok());
        return;
    }
    if !transcript_is_still_present(&target) {
        cache().finish_resume_attempt(provider, op, &target, false);
        return;
    }
    if !resume_attempt_is_still_valid(provider, op, &target, &identity) {
        cache().clear_provider_if_resume_owner(provider, op);
        return;
    }
    let succeeded = launch_resume(&target).is_ok();
    cache().finish_resume_attempt(provider, op, &target, succeeded);
}

fn launch_resume(target: &ResumeTarget) -> Result<(), String> {
    let executable = match target.provider {
        ProviderId::Codex => codexbar::codex_cli::locate_codex_binary(),
        ProviderId::Claude => codexbar::claude_cli::locate_claude_binary(),
        _ => return Err("provider does not support auto-resume".to_string()),
    };
    let executable = executable
        .ok_or_else(|| format!("{} CLI was not found", target.provider.display_name()))?;
    let command = build_resume_command(target, &executable)?;
    // The console starts minimized and inactive, so it waits on the taskbar instead of
    // taking focus from the app the user is working in.
    codexbar::host::console_launch::spawn_minimized_console(
        &command.program,
        &command.args,
        &target.cwd,
    )
    .map_err(|error| {
        format!(
            "failed to launch {} CLI: {error}",
            target.provider.display_name()
        )
    })
}

fn build_resume_command(target: &ResumeTarget, executable: &Path) -> Result<ResumeCommand, String> {
    let id = valid_session_id(&target.session_id)
        .ok_or_else(|| "captured session id is invalid".to_string())?
        .to_string();
    if !target.cwd.is_absolute() {
        return Err("captured session workspace must be absolute".to_string());
    }
    let args = match target.provider {
        ProviderId::Codex => vec!["resume".to_string(), id],
        ProviderId::Claude => vec!["--resume".to_string(), id],
        _ => return Err("provider does not support auto-resume".to_string()),
    };
    // Batch shims such as npm's `claude.cmd` stay the program here; spawn_minimized_console
    // runs them through cmd.exe with quoting cmd.exe parses.
    Ok(ResumeCommand {
        program: executable.to_path_buf(),
        args,
    })
}

/// The watcher's cadence: None when no enabled provider has auto-resume on.
pub fn watcher_interval(settings: &Settings) -> Option<Duration> {
    let armed = settings.get_enabled_provider_ids().into_iter().any(|id| {
        matches!(id, ProviderId::Codex | ProviderId::Claude)
            && settings.auto_resume_after_quota_reset(id)
    });
    if !armed {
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

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::agent_sessions::{
        AgentSessionActivity, AgentSessionFocusTarget, AgentSessionWorkspace,
    };

    const SESSION_ID: &str = "12345678-1234-1234-1234-123456789abc";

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
        }
    }

    fn arm(provider: ProviderId) -> ResumeArm {
        ResumeArm {
            target: target(provider),
            blocked_slots: vec![QuotaSlot::Primary],
            account_identity: Some("acct-a".to_string()),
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
        state.resumes_in_progress.insert(ProviderId::Codex, op);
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
        state.captures_in_progress.insert(ProviderId::Codex, first);
        state.clear_provider(ProviderId::Codex);
        state.captures_in_progress.insert(ProviderId::Codex, second);
        state.finish_capture(ProviderId::Codex, first, true, None);
        assert_eq!(
            state.captures_in_progress.get(&ProviderId::Codex),
            Some(&second)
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
        state.resumes_in_progress.insert(ProviderId::Codex, first);
        state.clear_provider(ProviderId::Codex);
        state.arms.insert(ProviderId::Codex, arm(ProviderId::Codex));
        state.resumes_in_progress.insert(ProviderId::Codex, second);
        state.finish_resume_attempt(ProviderId::Codex, first, &target(ProviderId::Codex), true);
        assert_eq!(
            state.resumes_in_progress.get(&ProviderId::Codex),
            Some(&second)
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
        state.resumes_in_progress.insert(ProviderId::Codex, second);
        state.clear_provider_if_resume_owner(ProviderId::Codex, first);
        assert!(state.arms.contains_key(&ProviderId::Codex));
        assert_eq!(
            state.resumes_in_progress.get(&ProviderId::Codex),
            Some(&second)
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
        state.resumes_in_progress.insert(ProviderId::Codex, op);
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

    #[test]
    fn a_capture_overtaken_by_a_newer_round_arms_nothing() {
        let codex = ProviderId::Codex;
        let mut state = AutoResumeState::default();
        assert!(state.accept_round(1));
        let op = state.new_op(codex);
        state.captures_in_progress.insert(codex, op);
        assert!(state.accept_round(2));
        state.finish_capture_in_round(1, codex, op, true, Some(arm(codex)));
        assert!(!state.arms.contains_key(&codex));
        assert!(!state.captures_in_progress.contains_key(&codex));

        let op = state.new_op(codex);
        state.captures_in_progress.insert(codex, op);
        state.finish_capture_in_round(2, codex, op, true, Some(arm(codex)));
        assert!(state.arms.contains_key(&codex));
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
}
