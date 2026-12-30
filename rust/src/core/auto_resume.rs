//! Shared auto-resume rules for reopening a local CLI session after its quota
//! window clears.
//!
//! The tray and desktop shells own the transition state machine and the
//! watcher cadence. This module holds the provider-independent parts: which
//! quota window blocks, how a snapshot names its credential source, which
//! local CLI session can be captured, and how the captured session is
//! reopened. Provider-specific answers come from [`AutoResumeRules`] on the
//! provider's module instead of matching provider ids here.

use std::path::{Path, PathBuf};

use crate::agent_sessions::{
    AgentSession, AgentSessionProvider, AgentSessionSource, AgentSessionState,
};
use crate::core::{ProviderId, ProviderStateKind};

/// Longest session id accepted from the CLI's session list.
pub const MAX_SESSION_ID_LEN: usize = 256;

/// A quota lane that can block a captured session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuotaSlot {
    Primary,
    Secondary,
}

/// The credential source a live snapshot came from. A session is only
/// reopened through the same source that reported its quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResumeSource {
    CodexPat,
    CodexOAuth,
    ClaudeCli,
}

/// One captured local CLI session that may be reopened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeTarget {
    pub provider: ProviderId,
    pub quota_source: ResumeSource,
    pub session_id: String,
    pub cwd: PathBuf,
    pub transcript_path: Option<PathBuf>,
    pub token_account_id: Option<uuid::Uuid>,
}

/// The exact command used to reopen a captured session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

/// What the shell should do with a captured session after revalidating it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeStep {
    /// A live process already owns the session; point the user at it.
    Attention,
    /// Reopen the session in a new console.
    Launch,
    /// The session disappeared or cannot be revalidated.
    Abandon,
}

/// Provider-owned answers for auto-resume. Each provider with auto-resume
/// declares a static value on its module and the dispatch factory hands it
/// back for that provider's id.
pub struct AutoResumeRules {
    /// The credential source a live snapshot names, or `None` when its source
    /// label is not an auto-resume source for this provider.
    pub quota_source: fn(&str, bool) -> Option<ResumeSource>,
    /// The agent-session provider the captured local CLI session must report.
    pub session_provider: AgentSessionProvider,
    /// Locates this provider's CLI binary for the resume command.
    pub locate_cli: fn() -> Option<PathBuf>,
    /// The CLI subcommand that resumes a session id.
    pub resume_arg: &'static str,
    /// The identity published by the credential source, when a managed lane
    /// can change accounts between arming and resuming.
    pub current_identity: Option<fn() -> Option<String>>,
    /// Whether the session transcript must still exist when no live process
    /// owns the captured session.
    pub resumes_from_transcript: bool,
}

/// Trim and drop an empty account identity.
pub fn normalize_identity(identity: Option<&str>) -> Option<String> {
    identity
        .map(str::trim)
        .filter(|identity| !identity.is_empty())
        .map(str::to_owned)
}

/// Whether a snapshot is a successful, non-offline reading.
pub fn is_live(has_error: bool, error_state: ProviderStateKind, source_label: &str) -> bool {
    !has_error
        && error_state == ProviderStateKind::Ready
        && !source_label.trim().eq_ignore_ascii_case("offline")
}

/// Whether a quota window blocks the captured session.
pub fn window_blocks(informational: bool, exhausted: bool, used: f64) -> bool {
    !informational && (exhausted || used >= 100.0)
}

/// Whether a quota window has room again.
pub fn window_available(informational: bool, exhausted: bool, used: f64) -> bool {
    !informational && !exhausted && used < 100.0
}

/// Validate a session id from the scanner. Whitespace is trimmed; empty,
/// oversized, `pid:`-prefixed and non-identifier ids are rejected.
pub fn valid_session_id(raw: &str) -> Option<&str> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > MAX_SESSION_ID_LEN
        || id.starts_with("pid:")
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'))
    {
        return None;
    }
    Some(id)
}

/// Build a resume target from one scanner session, requiring the provider's
/// agent-session kind, a local CLI session, a valid id and an existing
/// absolute workspace.
pub fn session_target(
    rules: &AutoResumeRules,
    provider: ProviderId,
    source: ResumeSource,
    session: &AgentSession,
    token_account_id: Option<uuid::Uuid>,
) -> Option<ResumeTarget> {
    if session.provider != rules.session_provider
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
        token_account_id,
    })
}

/// Capture the single active local CLI session. Multiple live candidates are
/// ambiguous, so fail closed.
pub fn sole_active_target(
    rules: &AutoResumeRules,
    provider: ProviderId,
    source: ResumeSource,
    sessions: &[AgentSession],
) -> Option<ResumeTarget> {
    let mut candidates = sessions
        .iter()
        .filter(|session| session.state == AgentSessionState::Active && session.pid.is_some())
        .filter_map(|session| session_target(rules, provider, source, session, None));
    let target = candidates.next()?;
    candidates.next().is_none().then_some(target)
}

/// The scanner session matching a captured target's provider, id and
/// workspace.
pub fn matching_session<'a>(
    rules: &AutoResumeRules,
    target: &ResumeTarget,
    sessions: &'a [AgentSession],
) -> Option<&'a AgentSession> {
    sessions.iter().find(|session| {
        session_target(
            rules,
            target.provider,
            target.quota_source,
            session,
            target.token_account_id,
        )
        .is_some_and(|candidate| {
            candidate.provider == target.provider
                && candidate.session_id == target.session_id
                && candidate.cwd == target.cwd
        })
    })
}

/// Whether a provider that resumes from transcripts still finds the captured
/// transcript on disk.
pub fn transcript_is_still_present(rules: &AutoResumeRules, target: &ResumeTarget) -> bool {
    rules.resumes_from_transcript
        && target
            .transcript_path
            .as_ref()
            .is_some_and(|path| path.is_file())
}

/// Decide what to do with a captured session after revalidating it against
/// the scanner: a matched live process needs attention, a matched idle or
/// unmatched session with a transcript is launched, and anything else is
/// abandoned.
pub fn resume_step(
    rules: &AutoResumeRules,
    target: &ResumeTarget,
    matched: Option<&AgentSession>,
) -> ResumeStep {
    if matched.is_some_and(|session| session.pid.is_some()) {
        return ResumeStep::Attention;
    }
    if matched.is_some() || transcript_is_still_present(rules, target) {
        ResumeStep::Launch
    } else {
        ResumeStep::Abandon
    }
}

/// Whether the current credential source still publishes the identity the
/// session was captured with. Providers without a published identity always
/// match.
pub fn identity_is_current(rules: &AutoResumeRules, expected: Option<&str>) -> bool {
    let Some(current_identity) = rules.current_identity else {
        return true;
    };
    normalize_identity(current_identity().as_deref()) == normalize_identity(expected)
}

/// Build the exact resume command for a captured target.
pub fn resume_command(
    rules: &AutoResumeRules,
    target: &ResumeTarget,
    executable: PathBuf,
) -> Result<ResumeCommand, String> {
    let session_id = valid_session_id(&target.session_id)
        .ok_or_else(|| "captured session id is invalid".to_string())?;
    if !target.cwd.is_absolute() {
        return Err("captured session workspace must be absolute".to_string());
    }

    Ok(ResumeCommand {
        program: executable,
        args: vec![rules.resume_arg.to_string(), session_id.to_string()],
        cwd: target.cwd.clone(),
    })
}

/// Locate the provider's CLI and reopen the captured session in a background
/// console window.
pub fn launch_resume(rules: &AutoResumeRules, target: &ResumeTarget) -> Result<(), String> {
    let executable = (rules.locate_cli)()
        .ok_or_else(|| format!("{} CLI was not found", target.provider.display_name()))?;

    let command = resume_command(rules, target, executable)?;
    // This runs after a background refresh, not a user action: the console
    // starts minimized and inactive, so it waits on the taskbar instead of
    // taking focus from the app the user is working in.
    crate::host::console_launch::spawn_minimized_console(
        &command.program,
        &command.args,
        &command.cwd,
    )
    .map_err(|error| {
        format!(
            "failed to launch {} CLI: {error}",
            target.provider.display_name()
        )
    })
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    std::env::var("COMPUTERNAME")
        .is_ok_and(|local| !local.trim().is_empty() && local.trim().eq_ignore_ascii_case(host))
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
        .filter(|path| path.is_dir())
}

fn canonical_transcript(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw.trim());
    path.is_file()
        .then(|| std::fs::canonicalize(path).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_sessions::{
        AgentSessionActivity, AgentSessionFocusTarget, AgentSessionWorkspace,
    };

    const SESSION_ID: &str = "12345678-1234-1234-1234-123456789abc";

    fn test_rules(resumes_from_transcript: bool) -> AutoResumeRules {
        fn quota_source(_label: &str, _has_cli_quota: bool) -> Option<ResumeSource> {
            Some(ResumeSource::ClaudeCli)
        }
        fn locate_cli() -> Option<PathBuf> {
            None
        }
        AutoResumeRules {
            quota_source,
            session_provider: AgentSessionProvider::Claude,
            locate_cli,
            resume_arg: "--resume",
            current_identity: None,
            resumes_from_transcript,
        }
    }

    fn target(transcript_path: Option<PathBuf>) -> ResumeTarget {
        ResumeTarget {
            provider: ProviderId::Claude,
            quota_source: ResumeSource::ClaudeCli,
            session_id: SESSION_ID.to_string(),
            cwd: PathBuf::from(if cfg!(windows) {
                r"C:\work space"
            } else {
                "/tmp/work space"
            }),
            transcript_path,
            token_account_id: None,
        }
    }

    fn session(id: &str, cwd: &Path, pid: Option<u32>) -> AgentSession {
        AgentSession {
            id: id.to_string(),
            provider: AgentSessionProvider::Claude,
            dialect: None,
            session_name: None,
            source: AgentSessionSource::Cli,
            state: AgentSessionState::Active,
            pid,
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
            focus_target: pid
                .map(|pid| AgentSessionFocusTarget::Process { pid })
                .unwrap_or(AgentSessionFocusTarget::None),
        }
    }

    #[test]
    fn resume_step_covers_the_four_session_cases() {
        let rules = test_rules(true);
        let cwd = Path::new("/tmp/work space");

        let live = session(SESSION_ID, cwd, Some(1234));
        assert_eq!(
            resume_step(&rules, &target(None), Some(&live)),
            ResumeStep::Attention
        );

        let idle = session(SESSION_ID, cwd, None);
        assert_eq!(
            resume_step(&rules, &target(None), Some(&idle)),
            ResumeStep::Launch
        );

        let transcript = std::env::temp_dir().join(format!(
            "codexbar-auto-resume-{}.jsonl",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&transcript, b"{}\n").expect("temporary transcript");
        assert_eq!(
            resume_step(&rules, &target(Some(transcript.clone())), None),
            ResumeStep::Launch
        );
        std::fs::remove_file(transcript).expect("remove temporary transcript");

        assert_eq!(
            resume_step(&rules, &target(None), None),
            ResumeStep::Abandon
        );
    }
}
