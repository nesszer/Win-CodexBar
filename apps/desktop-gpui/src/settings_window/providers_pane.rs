//! Providers pane: the detail frame for the selected provider (header, subtitle,
//! issue notice, then the section groups in Tauri's order). Each section is a
//! stub in `providers_pane/`. The sidebar already exists in settings_window.rs
//! (`sidebar_providers`, `provider_row`) and is not ported here.
use super::*;
pub(crate) use crate::text_input::{TextInput, TextInputEvent};

mod accent_color;
mod api_key;
mod azure_api_version;
mod charts;
mod claude_accounts;
mod codex_accounts;
mod cookie;
mod cookie_source;
mod cost;
mod credential_storage;
mod credentials_dispatcher;
mod grok_accounts;
mod identity;
mod menu_bar_metric;
mod muse_browser_team;
mod options;
mod quick_actions;
mod quota_warnings;
mod region;
mod token_accounts;
mod usage;
mod usage_details;
mod usage_item_visibility;
mod usage_source;
mod wayfinder_gateway;
mod workbuddy_user_agent;

/// Per-window state for this pane: the provider list the detail frame reads.
pub(crate) struct ProvidersState {
    pub(crate) providers: Vec<crate::model::Provider>,
    /// Text boxes by "<section>:<provider>[:<part>]", made on first render.
    inputs: std::cell::RefCell<std::collections::HashMap<String, gpui::Entity<TextInput>>>,
    subs: std::cell::RefCell<Vec<gpui::Subscription>>,
    /// Keys whose box already has a blur handler (prov_field_on_blur).
    blur_keys: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Inline error line per section key (Tauri's role="alert" lines); see prov_error.
    errors: std::cell::RefCell<std::collections::HashMap<String, String>>,
    /// Sections with an open edit form, by the same kind of key.
    pub(crate) editing: std::collections::HashSet<String>,
}

impl ProvidersState {
    /// Reads `crate::load_providers()` (seed file only for now; no live refresh).
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {
            providers: crate::load_providers(),
            inputs: Default::default(),
            subs: Default::default(),
            blur_keys: Default::default(),
            errors: Default::default(),
            editing: Default::default(),
        }
    }
}

/// Placeholder group for a section with no GPUI port yet.
pub(crate) fn not_ported_section(name: &str) -> Div {
    SettingsView::group(
        Some(name.to_string().into()),
        vec![
            div()
                .py(px(10.0))
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child("Not ported to GPUI yet.")
                .into_any_element(),
        ],
        None,
    )
}

/// Stacks section output in one column (Tauri's SettingsGroup wrapper).
fn stack(children: Vec<Div>) -> Div {
    children
        .into_iter()
        .fold(div().flex().flex_col().gap(px(12.0)), |d, c| d.child(c))
}

impl SettingsView {
    /// The text box for `key`, made on first use with `initial` text. Enter runs
    /// `on_submit` with the box's text; Escape runs `on_cancel` when given.
    pub(crate) fn prov_field(
        &self,
        key: &str,
        placeholder: SharedString,
        masked: bool,
        initial: impl FnOnce() -> String,
        on_submit: impl Fn(&mut SettingsView, String, &mut Context<SettingsView>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<TextInput> {
        if let Some(e) = self.providers.inputs.borrow().get(key) {
            return e.clone();
        }
        let text = initial();
        let entity = cx.new(|cx| {
            TextInput::new(placeholder, cx)
                .masked(masked)
                .with_text(text)
        });
        let sub = cx.subscribe(&entity, move |this, _, ev: &TextInputEvent, cx| {
            if let TextInputEvent::Submit(t) = ev {
                on_submit(this, t.clone(), cx);
                cx.notify();
            }
        });
        self.providers.subs.borrow_mut().push(sub);
        self.providers
            .inputs
            .borrow_mut()
            .insert(key.to_string(), entity.clone());
        entity
    }

    /// Runs `on_blur` with the box's text when focus leaves the box at `key` (Tauri's
    /// blur-save). Call it right after prov_field; repeat calls for the same key are ignored.
    pub(crate) fn prov_field_on_blur(
        &self,
        key: &str,
        on_blur: impl Fn(&mut SettingsView, String, &mut Context<SettingsView>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self
            .providers
            .blur_keys
            .borrow_mut()
            .insert(key.to_string())
        {
            return;
        }
        let Some(entity) = self.providers.inputs.borrow().get(key).cloned() else {
            self.providers.blur_keys.borrow_mut().remove(key);
            return;
        };
        let sub = cx.subscribe(&entity, move |this, _, ev: &TextInputEvent, cx| {
            if let TextInputEvent::Blur(t) = ev {
                on_blur(this, t.clone(), cx);
                cx.notify();
            }
        });
        self.providers.subs.borrow_mut().push(sub);
    }

    /// Sets (Some) or clears (None) the inline error line for `key`.
    pub(crate) fn prov_error_set(&self, key: &str, error: Option<String>) {
        let mut errors = self.providers.errors.borrow_mut();
        match error {
            Some(e) => errors.insert(key.to_string(), e),
            None => errors.remove(key),
        };
    }

    /// The inline error line for `key`, in the error color, or None when there is none.
    pub(crate) fn prov_error(&self, key: &str) -> Option<AnyElement> {
        let msg = self.providers.errors.borrow().get(key).cloned()?;
        Some(
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().error_row))
                .child(SharedString::from(msg))
                .into_any_element(),
        )
    }

    /// Current text of the box at `key` ("" when it was never drawn).
    pub(crate) fn prov_field_text(&self, key: &str, cx: &App) -> String {
        self.providers
            .inputs
            .borrow()
            .get(key)
            .map(|e| e.read(cx).text())
            .unwrap_or_default()
    }

    /// Empties the box at `key` (after a save or a cancel).
    pub(crate) fn prov_field_clear(&self, key: &str, cx: &mut App) {
        if let Some(e) = self.providers.inputs.borrow().get(key).cloned() {
            e.update(cx, |i, cx| i.set_text("", cx));
        }
    }

    /// Opening the Providers tab with no provider picked selects the first one, as Tauri does,
    /// so the section callbacks (which read nav.provider) have a target.
    pub(crate) fn providers_ensure(&mut self, _cx: &mut Context<Self>) {
        if self.nav.pane == Pane::Providers && self.nav.provider.is_none() {
            // Proof runs may name one: CODEXBAR_PROOF_MODE=settings:providers:<id>.
            let proof = std::env::var("CODEXBAR_PROOF_MODE")
                .ok()
                .and_then(|m| m.strip_prefix("settings:providers:").map(str::to_string));
            self.nav.provider =
                proof.or_else(|| self.providers.providers.first().map(|p| p.id.clone()));
        }
    }

    pub(crate) fn providers_pane(&self, cx: &mut Context<Self>) -> Div {
        // No provider picked yet: show the first one, as Tauri's Providers tab does.
        let Some(id) = self
            .nav
            .provider
            .as_deref()
            .or_else(|| {
                std::env::var("CODEXBAR_PROOF_MODE")
                    .ok()
                    .and_then(|m| m.strip_prefix("settings:providers:").map(str::to_string))
                    .and_then(|p| ProviderId::from_cli_name(&p))
                    .map(|p| p.cli_name())
            })
            .or_else(|| self.providers.providers.first().map(|p| p.id.as_str()))
            .and_then(ProviderId::from_cli_name)
        else {
            return self.not_ported();
        };
        let cli = id.cli_name();
        let entry = self.providers.providers.iter().find(|p| p.id == cli);
        let updated = entry.and_then(|p| p.updated_at);
        let error = entry
            .and_then(|p| p.error.as_deref())
            .filter(|e| !e.is_empty());

        // Subtitle, as Tauri buildSubtitle: source label, then updated time or not-fetched.
        // TODO: prefix the time with the DetailUpdatedPrefix locale text; add the
        // ProviderUsageNotFetchedYet locale key for the fallback.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let mut parts: Vec<String> = Vec::new();
        if let Some(p) = entry {
            if !p.source_label.is_empty() {
                parts.push(p.source_label.clone());
            }
        }
        if updated.is_some() {
            parts.push(crate::model::relative_updated(updated, now));
        } else {
            parts.push("Not fetched yet".to_string());
        }
        let subtitle = parts.join(" \u{2022} ");

        let header = div()
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .child(id.display_name().to_string()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(subtitle),
            );

        let mut pane = div().flex().flex_col().gap(px(12.0)).child(Self::group(
            None,
            vec![header.into_any_element()],
            None,
        ));

        // Tauri order: Identity, usage group, item visibility, issue notice,
        // menu bar metric, connection group, token accounts, credential storage,
        // fields group, accounts group, accent color, quota warnings, options.
        pane = pane.child(self.prov_identity(id, cx));
        pane = pane.child(stack(vec![
            self.prov_usage(id, cx),
            self.prov_cost(id, cx),
            self.prov_usage_details(id, cx),
            self.prov_charts(id, cx),
            self.prov_quick_actions(id, cx),
        ]));
        pane = pane.child(self.prov_usage_item_visibility(id, cx));
        if let Some(err) = error {
            // TODO: port ProviderIssueNotice (Tauri providers/ProviderIssueNotice.tsx); plain text for now.
            pane = pane.child(Self::group(
                None,
                vec![
                    div()
                        .py(px(10.0))
                        .text_size(px(12.0))
                        .child(err.to_string())
                        .into_any_element(),
                ],
                None,
            ));
        }
        pane = pane.child(self.prov_menu_bar_metric(id, cx));

        let is_gateway = matches!(cli, "wayfinder" | "bifrost" | "aixy" | "clawrouter");
        let mut connection: Vec<Div> = vec![self.prov_usage_source(id, cx)];
        // TODO: hide CookieSource per usage-source policy (Tauri shouldShowCookieSource); needs live usage source.
        connection.push(self.prov_cookie_source(id, cx));
        if cli == "muse" {
            connection.push(self.prov_muse_browser_team(id, cx));
        }
        connection.push(self.prov_region(id, cx));
        if cli == "azureopenai" {
            connection.push(self.prov_azure_api_version(id, cx));
        }
        // TODO: Tauri also needs gatewayLoadedProviderId === id; only the id check is here.
        if is_gateway {
            connection.push(self.prov_wayfinder_gateway(id, cx));
        }
        pane = pane.child(stack(connection));

        // Tauri: TokenAccountsPanel for providers in tokenProviderIds, which the backend builds
        // from TokenAccountSupport::for_provider; prov_token_accounts returns an empty div otherwise.
        pane = pane.child(self.prov_token_accounts(id, cx));

        pane = pane.child(self.prov_credential_storage(id, cx));

        let mut fields = vec![
            self.prov_credentials_dispatcher(id, cx),
            self.prov_api_key(id, cx),
            self.prov_cookie(id, cx),
        ];
        // Tauri: WorkBuddyUserAgentField when the provider accepts a manual User-Agent.
        if codexbar::core::instantiate_provider(id).accepts_manual_user_agent() {
            fields.push(self.prov_workbuddy_user_agent(id, cx));
        }
        pane = pane.child(stack(fields));

        let mut accounts: Vec<Div> = Vec::new();
        match cli {
            "codex" => accounts.push(self.prov_codex_accounts(id, cx)),
            "claude" => accounts.push(self.prov_claude_accounts(id, cx)),
            "grok" => accounts.push(self.prov_grok_accounts(id, cx)),
            _ => {}
        }
        if !accounts.is_empty() {
            pane = pane.child(stack(accounts));
        }

        pane = pane.child(self.prov_accent_color(id, cx));
        pane = pane.child(self.prov_quota_warnings(id, cx));
        pane = pane.child(self.prov_options(id, cx));
        pane
    }
}
