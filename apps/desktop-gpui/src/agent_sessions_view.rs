//! Agent sessions list in the flyout, the GPUI twin of the React `AgentSessions` component.

use crate::press::Press;
use codexbar::agent_sessions::{
    AgentSession, AgentSessionDiscovery, AgentSessionDiscoveryMode, AgentSessionDiscoveryResult,
    AgentSessionProvider, AgentSessionState, PiSessionDialect, SessionFocusResult, focus_session,
};
use codexbar::locale::{LocaleKey, get_text};
use codexbar::settings::Language;
use codexbar::settings::Settings;
use gpui::{Context, FontWeight, Role, SharedString, Window, div, prelude::*, px, rgb};

const PAD_Y: f32 = 10.0;
const GAP: f32 = 6.0;
const LINE_H: f32 = 16.0;
const ROW_H: f32 = 28.0;
const DIVIDER_H: f32 = 1.0;

pub struct AgentSessions {
    mode: AgentSessionDiscoveryMode,
    /// The language the list is written in; the panel updates it.
    lang: Language,
    /// None while the first scan runs.
    result: Option<AgentSessionDiscoveryResult>,
    /// A failed focus attempt or scan, shown under the list.
    error: Option<String>,
}

impl AgentSessions {
    /// Starts a scan right away, so each flyout open rescans.
    pub(crate) fn new(settings: &Settings, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            lang: settings.ui_language,
            mode: discovery_mode(
                settings.agent_sessions_enabled,
                settings.agent_sessions_local_only,
                settings.agent_session_ssh_hosts.clone(),
            ),
            result: None,
            error: None,
        };
        view.scan(cx);
        view
    }

    /// Re-renders in the new language when it changes.
    pub(crate) fn set_lang(&mut self, lang: Language, cx: &mut Context<Self>) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        cx.notify();
    }

    /// The language the list is written in, for tests.
    #[cfg(test)]
    pub(crate) fn lang_for_test(&self) -> Language {
        self.lang
    }

    /// Height of the section in px, so the flyout window can fit it.
    pub(crate) fn height(&self) -> f32 {
        let body = match &self.result {
            None => LINE_H,
            Some(AgentSessionDiscoveryResult::Disabled) => return 0.0,
            Some(AgentSessionDiscoveryResult::Hosts(hosts)) => {
                let groups: f32 = hosts.iter().map(host_height).sum();
                let empty = if hosts.iter().all(|h| h.sessions.is_empty()) {
                    LINE_H + GAP
                } else {
                    0.0
                };
                groups + empty
            }
        };
        let error = if self.error.is_some() {
            LINE_H + GAP
        } else {
            0.0
        };
        PAD_Y * 2.0 + DIVIDER_H + body + error
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        let mode = self.mode.clone();
        let task = cx
            .background_executor()
            .spawn(async move { scan_blocking(mode) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(result) => this.result = Some(result),
                    Err(message) => this.error = Some(message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn focus(&mut self, session: AgentSession, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { focus_session(&session) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    SessionFocusResult::Focused => {}
                    SessionFocusResult::Unsupported { message }
                    | SessionFocusResult::Failed { message } => this.error = Some(message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for AgentSessions {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = crate::theme::current();
        let lang = self.lang;
        let text = |key: LocaleKey| SharedString::from(get_text(lang, key));
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .px(px(12.0))
            .py(px(PAD_Y))
            .text_size(px(12.0))
            .text_color(rgb(pal.text));
        match &self.result {
            None => {
                section = section.child(
                    div()
                        .text_color(rgb(pal.text_2))
                        .child(text(LocaleKey::AgentSessionsLoading)),
                );
            }
            Some(AgentSessionDiscoveryResult::Disabled) => return div().into_any_element(),
            Some(AgentSessionDiscoveryResult::Hosts(hosts)) => {
                for (h, host) in hosts.iter().enumerate() {
                    let header = match host.error {
                        Some(_) => format!(
                            "{} — {}",
                            host.host,
                            get_text(lang, LocaleKey::AgentSessionsHostUnreachable)
                        ),
                        None => format!("{} — {}", host.host, host.sessions.len()),
                    };
                    let mut group = div().flex().flex_col().gap(px(GAP)).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(pal.text_2))
                            .child(SharedString::from(header)),
                    );
                    if let Some(message) = &host.error {
                        group = group.child(
                            div()
                                .text_color(rgb(pal.error))
                                .child(SharedString::from(message.clone())),
                        );
                    }
                    for (i, session) in host.sessions.iter().enumerate() {
                        let target = session.clone();
                        group =
                            group.child(
                                div()
                                    .id(format!("agent-session-{h}-{i}"))
                                    .role(Role::Button)
                                    .aria_label(SharedString::from(format!(
                                        "{}, {}, {}",
                                        text(provider_label_key(session)),
                                        session_name(session),
                                        state_label(session.state)
                                    )))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(pal.tint(0.06))
                                    .on_press(cx.listener(move |this, _, _, cx| {
                                        this.focus(target.clone(), cx)
                                    }))
                                    .child(
                                        div()
                                            .text_color(rgb(pal.text_2))
                                            .child(text(provider_label_key(session))),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(SharedString::from(session_name(session))),
                                    )
                                    .child(
                                        div()
                                            .text_color(rgb(pal.text_2))
                                            .child(SharedString::from(state_label(session.state))),
                                    ),
                            );
                    }
                    section = section.child(group);
                }
                if hosts.iter().all(|h| h.sessions.is_empty()) {
                    section = section.child(
                        div()
                            .text_color(rgb(pal.text_2))
                            .child(text(LocaleKey::AgentSessionsEmpty)),
                    );
                }
            }
        }
        if let Some(message) = &self.error {
            section = section.child(
                div()
                    .text_color(rgb(pal.error))
                    .child(SharedString::from(message.clone())),
            );
        }
        section
            .child(div().h(px(DIVIDER_H)).bg(pal.tint(0.08)))
            .into_any_element()
    }
}

fn scan_blocking(mode: AgentSessionDiscoveryMode) -> Result<AgentSessionDiscoveryResult, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    Ok(runtime.block_on(AgentSessionDiscovery::default().scan(mode)))
}

fn host_height(host: &codexbar::agent_sessions::AgentSessionHostResult) -> f32 {
    let error = if host.error.is_some() {
        LINE_H + GAP
    } else {
        0.0
    };
    LINE_H + GAP + error + host.sessions.len() as f32 * (ROW_H + GAP)
}

/// Same mapping as the Tauri `commands/agent_sessions.rs` scan.
fn discovery_mode(
    enabled: bool,
    local_only: bool,
    ssh_hosts: Vec<String>,
) -> AgentSessionDiscoveryMode {
    if !enabled {
        AgentSessionDiscoveryMode::Disabled
    } else if local_only {
        AgentSessionDiscoveryMode::LocalOnly
    } else {
        AgentSessionDiscoveryMode::Enabled { ssh_hosts }
    }
}

/// Reuses the Tauri labels: Codex, Claude, and Pi or Omp for the Pi family.
fn provider_label_key(session: &AgentSession) -> LocaleKey {
    match session.provider {
        AgentSessionProvider::Codex => LocaleKey::ProviderNameCodex,
        AgentSessionProvider::Claude => LocaleKey::ProviderNameClaude,
        AgentSessionProvider::Pi if session.dialect == Some(PiSessionDialect::Omp) => {
            LocaleKey::AgentSessionsProviderOmp
        }
        AgentSessionProvider::Pi => LocaleKey::AgentSessionsProviderPi,
    }
}

/// The React fallback: session name, then project name, then host.
fn session_name(session: &AgentSession) -> String {
    session
        .session_name
        .clone()
        .or_else(|| session.workspace.project_name.clone())
        .unwrap_or_else(|| session.host.clone())
}

fn state_label(state: AgentSessionState) -> &'static str {
    match state {
        AgentSessionState::Active => "active",
        AgentSessionState::Idle => "idle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_lang_notifies_only_when_the_language_changes() {
        use std::cell::Cell;
        use std::rc::Rc;
        let mut cx = crate::view_tests::test_cx();
        let view = cx.new(|cx| AgentSessions::new(&Settings::default(), cx));
        cx.run_until_parked();
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        cx.update(|app| {
            app.observe(&view, move |_, _| seen.set(seen.get() + 1))
                .detach();
        });
        view.update(&mut cx, |v, cx| v.set_lang(Language::English, cx));
        cx.run_until_parked();
        assert_eq!(count.get(), 0);
        view.update(&mut cx, |v, cx| v.set_lang(Language::Chinese, cx));
        cx.run_until_parked();
        assert_eq!(count.get(), 1);
    }
    use codexbar::agent_sessions::{
        AgentSessionActivity, AgentSessionFocusTarget, AgentSessionSource, AgentSessionWorkspace,
    };

    fn session(
        provider: AgentSessionProvider,
        dialect: Option<PiSessionDialect>,
        session_name: Option<&str>,
        project_name: Option<&str>,
    ) -> AgentSession {
        AgentSession {
            id: "session-1".to_string(),
            provider,
            dialect,
            session_name: session_name.map(str::to_string),
            source: AgentSessionSource::Cli,
            state: AgentSessionState::Idle,
            pid: None,
            transcript_path: None,
            host: "work-host".to_string(),
            workspace: AgentSessionWorkspace {
                cwd: None,
                project_name: project_name.map(str::to_string),
            },
            activity: AgentSessionActivity {
                started_at: None,
                last_activity_at: None,
            },
            focus_target: AgentSessionFocusTarget::None,
        }
    }

    #[test]
    fn discovery_mode_follows_enabled_then_local_only() {
        assert_eq!(
            discovery_mode(false, true, vec!["h".to_string()]),
            AgentSessionDiscoveryMode::Disabled
        );
        assert_eq!(
            discovery_mode(true, true, vec!["h".to_string()]),
            AgentSessionDiscoveryMode::LocalOnly
        );
        assert_eq!(
            discovery_mode(true, false, vec!["h".to_string()]),
            AgentSessionDiscoveryMode::Enabled {
                ssh_hosts: vec!["h".to_string()]
            }
        );
    }

    #[test]
    fn pi_family_label_uses_omp_dialect() {
        let omp = session(
            AgentSessionProvider::Pi,
            Some(PiSessionDialect::Omp),
            None,
            None,
        );
        let pi = session(
            AgentSessionProvider::Pi,
            Some(PiSessionDialect::Pi),
            None,
            None,
        );
        assert_eq!(
            provider_label_key(&omp),
            LocaleKey::AgentSessionsProviderOmp
        );
        assert_eq!(provider_label_key(&pi), LocaleKey::AgentSessionsProviderPi);
        let codex = session(AgentSessionProvider::Codex, None, None, None);
        assert_eq!(provider_label_key(&codex), LocaleKey::ProviderNameCodex);
    }

    #[test]
    fn session_name_falls_back_to_project_then_host() {
        let named = session(
            AgentSessionProvider::Claude,
            None,
            Some("Fix login"),
            Some("app"),
        );
        let project = session(AgentSessionProvider::Claude, None, None, Some("app"));
        let bare = session(AgentSessionProvider::Claude, None, None, None);
        assert_eq!(session_name(&named), "Fix login");
        assert_eq!(session_name(&project), "app");
        assert_eq!(session_name(&bare), "work-host");
    }
}
