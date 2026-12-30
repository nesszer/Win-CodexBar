use super::*;

pub(super) async fn capture_session(
    provider: ProviderId,
    token_account_id: Option<uuid::Uuid>,
    quota_source: ResumeSource,
) -> Option<ResumeTarget> {
    // AgentSession has no account identity. A managed token account therefore
    // cannot be positively correlated with a discovered process; do not arm
    // a session that could belong to another account.
    if token_account_id.is_some() {
        return None;
    }
    let result = LocalAgentSessionScanner::default().scan().await;
    if result.error.is_some() {
        return None;
    }
    capture_target_from_sessions(provider, &result.sessions, token_account_id, quota_source)
}

pub(super) fn capture_target_from_sessions(
    provider: ProviderId,
    sessions: &[AgentSession],
    token_account_id: Option<uuid::Uuid>,
    quota_source: ResumeSource,
) -> Option<ResumeTarget> {
    if token_account_id.is_some() {
        return None;
    }
    let rules = auto_resume_rules_for(provider)?;
    // Scanner ordering is an activity/display concern, not an account
    // correlation. Multiple live candidates are ambiguous, so fail closed.
    auto_resume::sole_active_target(rules, provider, quota_source, sessions)
}

pub(super) fn matching_session<'a>(
    target: &ResumeTarget,
    sessions: &'a [AgentSession],
) -> Option<&'a AgentSession> {
    let rules = auto_resume_rules_for(target.provider)?;
    auto_resume::matching_session(rules, target, sessions)
}

#[cfg(test)]
pub(super) fn build_resume_command(
    target: &ResumeTarget,
    executable: PathBuf,
) -> Result<ResumeCommand, String> {
    let rules = auto_resume_rules_for(target.provider)
        .ok_or_else(|| "provider does not support auto-resume".to_string())?;
    auto_resume::resume_command(rules, target, executable)
}
