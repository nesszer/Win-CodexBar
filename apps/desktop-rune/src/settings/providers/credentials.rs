//! Providers pane credentials: cookie source, credential storage, API key, manual cookie header
//! and the WorkBuddy user agent. Owned by piece C3. Ported from the GPUI providers pane
//! (api_key.rs, cookie.rs, cookie_source.rs, credential_storage.rs, workbuddy_user_agent.rs).

use std::path::{Path, PathBuf};

use codexbar::browser::cookies::CookieExtractor;
use codexbar::browser::detection::{BrowserDetector, BrowserType};
use codexbar::core::{ProviderId, TokenAccountStore};
use codexbar::locale::LocaleKey as K;
use codexbar::providers::instantiate_provider;
use codexbar::secure_file::{self, SecureFileStatus};
use codexbar::settings::{
    ApiKeys, ManualCookies, ProviderConfigInfo, Settings, get_api_key_providers,
};
use rune::tok::TextStyle;
use rune::{Cx, El, TextEdit, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::settings::SettingsWin;
use crate::settings::ui;

mod gemini_cli;
mod jetbrains;
mod kiro;
mod openai_extras;
mod openrouter;
mod vercel;
mod vertex_ai;

const MAX_COOKIE_HEADER_LEN: usize = 64 * 1024;

#[derive(Default)]
pub struct State {
    api_key: Silo<ApiKeyDraft>,
    cookie: Silo<CookieDraft>,
    user_agent: Silo<TextEdit>,
    jetbrains_path: Silo<TextEdit>,
    jetbrains_found: Silo<Vec<PathBuf>>,
    openrouter_token: Silo<TextEdit>,
    vercel_token: Silo<TextEdit>,
    workspace: Silo<TextEdit>,
    workspace_error: Silo<String>,
    storage_error: Silo<String>,
}

/// Draft state kept for one provider at a time, so a value typed for one provider never shows under another.
struct Silo<T> {
    provider: Option<ProviderId>,
    value: Option<T>,
}

impl<T> Default for Silo<T> {
    fn default() -> Self {
        Self {
            provider: None,
            value: None,
        }
    }
}

impl<T> Silo<T> {
    fn get(&self, id: ProviderId) -> Option<&T> {
        if self.provider == Some(id) {
            self.value.as_ref()
        } else {
            None
        }
    }

    fn get_mut_with(&mut self, id: ProviderId, init: impl FnOnce() -> T) -> &mut T {
        if self.provider != Some(id) {
            self.provider = Some(id);
            self.value = None;
        }
        self.value.get_or_insert_with(init)
    }

    fn set(&mut self, id: ProviderId, value: Option<T>) {
        self.provider = Some(id);
        self.value = value;
    }
}

struct ApiKeyDraft {
    key: TextEdit,
    label: TextEdit,
    editing: bool,
    error: Option<String>,
}

impl Default for ApiKeyDraft {
    fn default() -> Self {
        Self {
            key: TextEdit::new("").secure(),
            label: TextEdit::default(),
            editing: false,
            error: None,
        }
    }
}

struct CookieDraft {
    header: TextEdit,
    browser: Option<BrowserType>,
    notice: Option<String>,
    error: Option<String>,
}

impl Default for CookieDraft {
    fn default() -> Self {
        Self {
            header: TextEdit::new("").secure(),
            browser: None,
            notice: None,
            error: None,
        }
    }
}

/// This part's groups for provider id, in Tauri order. Empty when the provider has none.
pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    k: &Kit,
    layer: &mut Vec<El>,
) -> Vec<El> {
    let mut out = Vec::new();
    if let Some(group) = cookie_source_group(s, id, k, layer) {
        out.push(group);
    }
    out.push(storage_group(s, id));
    match id {
        ProviderId::Gemini => out.push(gemini_cli::section(s, id)),
        ProviderId::JetBrains => out.push(jetbrains::section(s, id, k)),
        ProviderId::Kiro => out.push(kiro::section(s)),
        ProviderId::OpenRouter => out.push(openrouter::section(s, k)),
        ProviderId::Vercel => out.push(vercel::section(s, k)),
        ProviderId::VertexAI => out.push(vertex_ai::section(s, id)),
        _ => {}
    }
    if openai_extras::has_workspace_extra(id) {
        out.push(openai_extras::section(s, id, k));
    }
    let mut fields = api_key_fields(s, id, k);
    fields.extend(cookie_fields(s, id, k, layer));
    if accepts_user_agent(s, id) {
        fields.extend(user_agent_fields(s, id, k));
    }
    if !fields.is_empty() {
        out.push(ui::group(
            "provider-fields-group",
            Some(&s.t(K::CredentialsSectionTitle)),
            fields,
            None,
        ));
    }
    out
}

fn active(s: &SettingsWin) -> ProviderId {
    s.provider.unwrap_or(ProviderId::Codex)
}

fn credentials(s: &SettingsWin) -> &State {
    &s.panes.providers.credentials
}

fn credentials_mut(s: &mut SettingsWin) -> &mut State {
    &mut s.panes.providers.credentials
}

fn api_key_draft_mut(s: &mut SettingsWin, id: ProviderId) -> &mut ApiKeyDraft {
    credentials_mut(s)
        .api_key
        .get_mut_with(id, ApiKeyDraft::default)
}

fn cookie_draft_mut(s: &mut SettingsWin, id: ProviderId) -> &mut CookieDraft {
    credentials_mut(s)
        .cookie
        .get_mut_with(id, CookieDraft::default)
}

fn status_text(value: &str) -> El {
    text(value)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().text_2)
}

fn error_text(value: &str) -> El {
    text(value)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().error)
        .wrap()
}

fn accepts_user_agent(s: &SettingsWin, id: ProviderId) -> bool {
    instantiate_provider(id).accepts_manual_user_agent()
        && s.settings.cookie_source(id).to_string() == "manual"
}

// Cookie source

fn cookie_source_group(
    s: &SettingsWin,
    id: ProviderId,
    k: &Kit,
    layer: &mut Vec<El>,
) -> Option<El> {
    let values = id.cookie_source_values();
    if values.is_empty() {
        return None;
    }
    let stored = s.settings.cookie_source(id).to_string();
    let selected = if values.iter().any(|value| *value == stored) {
        stored
    } else {
        values[0].to_owned()
    };
    let options: Vec<(String, String)> = values
        .iter()
        .map(|value| ((*value).to_owned(), cookie_source_label(s, value)))
        .collect();
    let help = cookie_help_key(id, &selected).map(|key| s.t(key));
    let control = ui::select(
        k,
        layer,
        "cookie-source",
        &options,
        &selected,
        choose_cookie_source,
    );
    let footer = needs_automatic_fallback(id, values, &selected).then(|| {
        col()
            .gap(8.0)
            .child(ui::note(&s.t(K::ProviderManualCookieMissing)))
            .child(ui::button(
                "use-automatic-cookies",
                &s.t(K::ProviderUseAutomaticCookies),
                true,
                use_automatic_cookies,
            ))
    });
    let field = ui::field(
        "cookie-source",
        &s.t(K::ProviderCookieSource),
        help.as_deref(),
        control,
    );
    Some(ui::group(
        "provider-connection-group",
        None,
        vec![field],
        footer,
    ))
}

fn cookie_source_label(s: &SettingsWin, value: &str) -> String {
    match value {
        "auto" => s.t(K::Automatic),
        "manual" => s.t(K::CookieSourceManual),
        "off" => s.t(K::ProviderDisabled),
        other => other.to_owned(),
    }
}

fn cookie_help_key(id: ProviderId, value: &str) -> Option<K> {
    match (id, value) {
        (ProviderId::Codex, "manual") => Some(K::CookieHelpCodexManual),
        (ProviderId::Codex, "off") => Some(K::CookieHelpCodexOff),
        (ProviderId::Cursor, "manual") => Some(K::CookieHelpCursorManual),
        (ProviderId::Grok, "auto") => Some(K::CookieHelpGrokAuto),
        (ProviderId::Grok, "manual") => Some(K::CookieHelpGrokManual),
        (ProviderId::Grok, "off") => Some(K::CookieHelpGrokOff),
        (ProviderId::OpenCode, "auto") => Some(K::CookieHelpOpenCodeAuto),
        (ProviderId::OpenCode, "manual") => Some(K::CookieHelpOpenCodeManual),
        (ProviderId::Factory, "auto") => Some(K::CookieHelpFactoryAuto),
        (ProviderId::Factory, "manual") => Some(K::CookieHelpFactoryManual),
        (ProviderId::Ollama, "manual") => Some(K::CookieHelpOllamaManual),
        (_, "auto") => Some(K::CookieHelpAutoBrowserCookies),
        _ => None,
    }
}

fn needs_automatic_fallback(id: ProviderId, values: &[&str], selected: &str) -> bool {
    let header = ManualCookies::load()
        .get(id.cli_name())
        .map(|value| value.to_string())
        .unwrap_or_default();
    selected == "manual" && values.contains(&"auto") && header.trim().is_empty()
}

fn choose_cookie_source(s: &mut SettingsWin, value: &str) {
    let id = active(s);
    let value = value.to_owned();
    s.update(|settings| {
        settings.set_cookie_source(id, value);
    });
}

fn use_automatic_cookies(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    s.update(|settings| {
        settings.set_cookie_source(id, "auto");
    });
}

// Credential storage

fn storage_group(s: &SettingsWin, id: ProviderId) -> El {
    let has_token = s.settings.management_api_token(id).is_some();
    let stores: [(K, Option<PathBuf>); 4] = [
        (K::CredentialApiKeys, ApiKeys::keys_path()),
        (K::CredentialManualCookies, ManualCookies::cookies_path()),
        (
            K::CredentialTokenAccounts,
            Some(TokenAccountStore::default_path()),
        ),
        (
            K::CredentialAccessTokens,
            has_token.then(Settings::settings_path).flatten(),
        ),
    ];
    let mut fields = Vec::new();
    for (index, (label, path)) in stores.iter().enumerate() {
        let status = storage_status(s, path.as_deref());
        let desc = path.as_ref().map(|path| path.display().to_string());
        fields.push(ui::field(
            &format!("storage-{index}"),
            &s.t(*label),
            desc.as_deref(),
            status_text(&status),
        ));
    }
    let mut footer = col().gap(8.0).child(ui::button(
        "revoke-stored-credentials",
        &s.t(K::CredentialRevokeStored),
        false,
        revoke_stored,
    ));
    if let Some(message) = credentials(s).storage_error.get(id) {
        footer = footer.child(error_text(message));
    }
    ui::group(
        "provider-credential-storage-group",
        Some(&s.t(K::CredentialStorageTitle)),
        fields,
        Some(footer),
    )
}

fn storage_status(s: &SettingsWin, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return s.t(K::CredentialStatusNotCreated);
    };
    match secure_file::status(path) {
        SecureFileStatus::Missing => s.t(K::CredentialStatusNotCreated),
        SecureFileStatus::Plaintext => s.t(K::CredentialStatusPlaintext),
        SecureFileStatus::Protected(kind) => s.tf(K::CredentialProtectedPrefix, &[&kind]),
        SecureFileStatus::Unreadable(_) => s.t(K::CredentialStatusUnreadable),
    }
}

fn revoke_stored(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    match revoke_stored_credentials(id) {
        Ok(()) => {
            credentials_mut(s).storage_error.set(id, None);
            if s.settings.management_api_token(id).is_some() {
                s.update(|settings| {
                    settings.set_management_api_token(id, None);
                });
            }
        }
        Err(reason) => {
            let message = s.tf(K::SaveFailed, &[&reason]);
            credentials_mut(s).storage_error.set(id, Some(message));
        }
    }
}

fn revoke_stored_credentials(id: ProviderId) -> Result<(), String> {
    let name = id.cli_name();
    let mut api_keys = ApiKeys::load();
    api_keys.remove(name);
    api_keys.save().map_err(|err| err.to_string())?;
    let mut cookies = ManualCookies::load();
    cookies.remove(name);
    cookies.save().map_err(|err| err.to_string())?;
    let store = TokenAccountStore::new();
    let mut accounts = store.load().map_err(|err| err.to_string())?;
    accounts.remove(&id);
    store.save(&accounts).map_err(|err| err.to_string())?;
    Ok(())
}

// API key

fn api_key_info(id: ProviderId) -> Option<ProviderConfigInfo> {
    get_api_key_providers()
        .into_iter()
        .find(|info| info.id == id)
}

fn api_key_fields(s: &SettingsWin, id: ProviderId, k: &Kit) -> Vec<El> {
    let Some(info) = api_key_info(id) else {
        return Vec::new();
    };
    let saved = ApiKeys::load()
        .get_all_for_display()
        .into_iter()
        .find(|entry| entry.provider_id == info.id.cli_name());
    let blank = ApiKeyDraft::default();
    let draft = credentials(s).api_key.get(id).unwrap_or(&blank);
    let mut fields = Vec::new();

    if draft.editing {
        let key_input = TextInput::new(&draft.key)
            .placeholder(&s.t(K::PasteApiKeyHere))
            .on_edit(api_key_text)
            .on_submit(save_api_key)
            .build(k)
            .key("api-key-input");
        let label_input = TextInput::new(&draft.label)
            .placeholder(&s.t(K::ApiKeyLabelOptional))
            .on_edit(api_key_label_text)
            .on_submit(save_api_key)
            .build(k)
            .key("api-key-label-input");
        let actions = row()
            .gap(8.0)
            .child(ui::button(
                "api-key-save",
                &s.t(K::Save),
                true,
                save_api_key,
            ))
            .child(ui::button(
                "api-key-cancel",
                &s.t(K::Cancel),
                false,
                cancel_api_key_edit,
            ));
        let mut actions_column = col().gap(8.0).child(actions);
        if let Some(message) = &draft.error {
            actions_column = actions_column.child(error_text(message));
        }
        fields.push(ui::field(
            "api-key-input",
            &s.t(K::ApiKeyTitle),
            None,
            key_input,
        ));
        fields.push(ui::field(
            "api-key-label",
            &s.t(K::Label),
            Some(&s.t(K::ApiKeyLabelOptional)),
            label_input,
        ));
        fields.push(ui::field("api-key-actions", "", None, actions_column));
        return fields;
    }

    let status = match &saved {
        Some(_) => s.t(K::ApiKeySaved),
        None => s.t(K::ApiKeyNotSet),
    };
    let desc = saved
        .as_ref()
        .map(|entry| format!("{} · {}", entry.masked_key, entry.saved_at));
    let primary_label = if saved.is_some() {
        K::ApiKeyUpdate
    } else {
        K::AddKey
    };
    let mut actions = row().gap(8.0).child(status_text(&status)).child(ui::button(
        "api-key-edit",
        &s.t(primary_label),
        true,
        begin_api_key_edit,
    ));
    if saved.is_some() {
        actions = actions.child(ui::button(
            "api-key-remove",
            &s.t(K::Remove),
            false,
            remove_api_key,
        ));
    }
    if let Some(url) = info.dashboard_url {
        actions = actions.child(ui::button(
            "api-key-dashboard",
            &dashboard_label(url),
            false,
            open_dashboard,
        ));
    }
    if let Some(message) = &draft.error {
        actions = actions.child(error_text(message));
    }
    fields.push(ui::field(
        "api-key-status",
        &s.t(K::ApiKeyTitle),
        desc.as_deref(),
        actions,
    ));
    fields
}

fn dashboard_label(url: &str) -> String {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url);
    format!("{host} ↗")
}

fn api_key_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    &mut api_key_draft_mut(s, id).key
}

fn api_key_label_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    &mut api_key_draft_mut(s, id).label
}

fn begin_api_key_edit(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    api_key_draft_mut(s, id).editing = true;
}

fn cancel_api_key_edit(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    credentials_mut(s).api_key.set(id, None);
}

fn save_api_key(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let Some(info) = api_key_info(id) else {
        return;
    };
    let (key, label) = {
        let draft = credentials(s).api_key.get(id);
        (
            draft
                .map(|d| d.key.text.trim().to_owned())
                .unwrap_or_default(),
            draft
                .map(|d| d.label.text.trim().to_owned())
                .unwrap_or_default(),
        )
    };
    if key.is_empty() {
        let message = s.t(K::PasteApiKeyHere);
        api_key_draft_mut(s, id).error = Some(message);
        return;
    }
    let label = (!label.is_empty()).then_some(label);
    let mut keys = ApiKeys::load();
    keys.set(info.id.cli_name(), &key, label.as_deref());
    match keys.save() {
        Ok(()) => credentials_mut(s).api_key.set(id, None),
        Err(err) => {
            let message = s.tf(K::SaveFailed, &[&err.to_string()]);
            api_key_draft_mut(s, id).error = Some(message);
        }
    }
}

fn remove_api_key(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let Some(info) = api_key_info(id) else {
        return;
    };
    let mut keys = ApiKeys::load();
    keys.remove(info.id.cli_name());
    if let Err(err) = keys.save() {
        let message = s.tf(K::SaveFailed, &[&err.to_string()]);
        api_key_draft_mut(s, id).error = Some(message);
    }
}

fn open_dashboard(s: &mut SettingsWin, _tx: &mut Tx) {
    let Some(url) = api_key_info(active(s)).and_then(|info| info.dashboard_url) else {
        return;
    };
    if let Err(err) = open_url(url) {
        eprintln!("could not open the provider dashboard: {err}");
    }
}

#[cfg(windows)]
fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
}

// Cookie header

fn cookie_fields(s: &SettingsWin, id: ProviderId, k: &Kit, layer: &mut Vec<El>) -> Vec<El> {
    if id.cookie_domain().is_none() {
        return Vec::new();
    }
    let blank = CookieDraft::default();
    let draft = credentials(s).cookie.get(id).unwrap_or(&blank);
    let saved = ManualCookies::load().get(id.cli_name()).is_some();
    let mut fields = Vec::new();

    let status_label = s.t(if saved {
        K::BrowserCookieSavedBadge
    } else {
        K::BrowserCookieNoneSaved
    });
    let status_control = if saved {
        row().child(ui::button(
            "cookie-remove",
            &s.t(K::BrowserCookieRemove),
            false,
            remove_cookie,
        ))
    } else {
        row()
    };
    fields.push(ui::field(
        "cookie-status",
        &status_label,
        None,
        status_control,
    ));

    let detected = BrowserDetector::detect_all();
    if detected.is_empty() {
        fields.push(ui::field(
            "cookie-import",
            &s.t(K::BrowserCookieImportFromBrowser),
            None,
            ui::note(&s.t(K::NoBrowsersDetectedHint)),
        ));
    } else {
        let selected_browser = draft
            .browser
            .filter(|browser| detected.iter().any(|d| d.browser_type == *browser))
            .or_else(|| detected.first().map(|d| d.browser_type));
        let selected = selected_browser.map(browser_key).unwrap_or_default();
        let options: Vec<(String, String)> = detected
            .iter()
            .map(|d| {
                (
                    browser_key(d.browser_type),
                    d.browser_type.display_name().to_owned(),
                )
            })
            .collect();
        let profiles = detected
            .iter()
            .find(|d| Some(d.browser_type) == selected_browser)
            .map_or(0, |d| d.profiles.len());
        let profile_text = if profiles == 1 {
            s.tf(K::BrowserCookieProfileSingular, &[&profiles.to_string()])
        } else {
            s.tf(K::BrowserCookieProfilePlural, &[&profiles.to_string()])
        };
        let picker = ui::select(
            k,
            layer,
            "cookie-browser",
            &options,
            &selected,
            choose_cookie_browser,
        );
        let control = row().gap(8.0).child(picker).child(ui::button(
            "cookie-import-browser",
            &s.t(K::BrowserCookieImportFromBrowser),
            false,
            import_browser_cookies,
        ));
        fields.push(ui::field(
            "cookie-import",
            &s.t(K::BrowserCookieImport),
            Some(&profile_text),
            control,
        ));
    }

    let placeholder = match id {
        ProviderId::Ollama => K::BrowserCookiePlaceholderOllama,
        ProviderId::T3Chat => K::BrowserCookiePlaceholderCurl,
        _ => K::BrowserCookiePlaceholderDefault,
    };
    let header_input = TextInput::new(&draft.header)
        .placeholder(&s.t(placeholder))
        .on_edit(cookie_header_text)
        .on_submit(save_cookie_header)
        .build(k)
        .key("cookie-header-input");
    let mut paste = col().gap(8.0).child(header_input).child(ui::button(
        "cookie-save",
        &s.t(K::BrowserCookieSave),
        true,
        save_cookie_header,
    ));
    if let Some(message) = &draft.error {
        paste = paste.child(error_text(message));
    }
    if let Some(message) = &draft.notice {
        paste = paste.child(status_text(message));
    }
    fields.push(ui::field(
        "cookie-header",
        &s.t(K::CookieHeader),
        None,
        paste,
    ));
    fields
}

fn browser_key(browser: BrowserType) -> String {
    format!("{browser:?}")
}

fn choose_cookie_browser(s: &mut SettingsWin, value: &str) {
    let id = active(s);
    let browser = BrowserDetector::detect_all()
        .into_iter()
        .map(|d| d.browser_type)
        .find(|browser| browser_key(*browser) == value);
    cookie_draft_mut(s, id).browser = browser;
}

fn cookie_header_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    &mut cookie_draft_mut(s, id).header
}

fn cookie_header_error(s: &SettingsWin, header: &str) -> Option<String> {
    if header.is_empty() {
        return Some(s.t(K::ProviderManualCookieMissing));
    }
    if header.len() > MAX_COOKIE_HEADER_LEN {
        return Some(s.tf(K::CookieHeader, &[&MAX_COOKIE_HEADER_LEN.to_string()]));
    }
    if header.contains(['\r', '\n']) {
        return Some(s.tf(K::CookieHeader, &["single line"]));
    }
    None
}

fn save_cookie_header(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let header = credentials(s)
        .cookie
        .get(id)
        .map(|d| d.header.text.trim().to_owned())
        .unwrap_or_default();
    if let Some(message) = cookie_header_error(s, &header) {
        cookie_draft_mut(s, id).error = Some(message);
        return;
    }
    let mut cookies = ManualCookies::load();
    cookies.set(id.cli_name(), &header);
    match cookies.save() {
        Ok(()) => {
            let notice = s.tf(K::CookieSavedForProvider, &[&id.display_name().to_string()]);
            credentials_mut(s).cookie.set(
                id,
                Some(CookieDraft {
                    notice: Some(notice),
                    ..CookieDraft::default()
                }),
            );
        }
        Err(err) => {
            let message = s.tf(K::SaveFailed, &[&err.to_string()]);
            cookie_draft_mut(s, id).error = Some(message);
        }
    }
}

fn remove_cookie(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let mut cookies = ManualCookies::load();
    cookies.remove(id.cli_name());
    match cookies.save() {
        Ok(()) => {
            let notice = s.tf(
                K::CookieRemovedForProvider,
                &[&id.display_name().to_string()],
            );
            credentials_mut(s).cookie.set(
                id,
                Some(CookieDraft {
                    notice: Some(notice),
                    ..CookieDraft::default()
                }),
            );
        }
        Err(err) => {
            let message = s.tf(K::SaveFailed, &[&err.to_string()]);
            cookie_draft_mut(s, id).error = Some(message);
        }
    }
}

fn import_browser_cookies(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let Some(fallback_domain) = id.cookie_domain() else {
        return;
    };
    let detected = BrowserDetector::detect_all();
    let chosen = credentials(s).cookie.get(id).and_then(|d| d.browser);
    let Some(browser) = detected
        .iter()
        .find(|d| Some(d.browser_type) == chosen)
        .or_else(|| detected.first())
    else {
        let message = s.t(K::NoBrowsersDetectedHint);
        cookie_draft_mut(s, id).error = Some(message);
        return;
    };
    let scope = instantiate_provider(id).cookie_request_scope();
    let domain = scope.as_ref().map_or_else(
        || fallback_domain.to_owned(),
        |scope| scope.scan_domain.to_string(),
    );
    match CookieExtractor::extract_for_domain(browser, &domain) {
        Ok(mut found) => {
            if let Some(scope) = &scope {
                scope.retain(&mut found);
            }
            if found.is_empty() {
                let message = s.t(K::NoCookiesFoundInBrowser);
                cookie_draft_mut(s, id).error = Some(message);
                return;
            }
            let header = CookieExtractor::build_cookie_header(&found);
            let mut cookies = ManualCookies::load();
            cookies.set(id.cli_name(), &header);
            match cookies.save() {
                Ok(()) => {
                    let notice = s.tf(K::ImportSuccess, &[&id.display_name().to_string()]);
                    credentials_mut(s).cookie.set(
                        id,
                        Some(CookieDraft {
                            browser: chosen,
                            notice: Some(notice),
                            ..CookieDraft::default()
                        }),
                    );
                }
                Err(err) => {
                    let message = s.tf(K::SaveFailed, &[&err.to_string()]);
                    cookie_draft_mut(s, id).error = Some(message);
                }
            }
        }
        Err(err) => {
            let reason = err.user_message_for_browser(browser.browser_type);
            let message = s.tf(K::ImportFailed, &[&reason]);
            cookie_draft_mut(s, id).error = Some(message);
        }
    }
}

// WorkBuddy user agent

fn stored_user_agent(s: &SettingsWin, id: ProviderId) -> String {
    s.settings.manual_user_agent(id).to_string()
}

fn user_agent_fields(s: &SettingsWin, id: ProviderId, k: &Kit) -> Vec<El> {
    let blank = TextEdit::new(stored_user_agent(s, id));
    let draft = credentials(s).user_agent.get(id).unwrap_or(&blank);
    let input = TextInput::new(draft)
        .placeholder(&s.t(K::WorkBuddyUserAgentLabel))
        .on_edit(user_agent_text)
        .on_submit(save_user_agent)
        .build(k)
        .key("user-agent-input");
    let control = row()
        .gap(8.0)
        .child(input)
        .child(ui::button(
            "user-agent-save",
            &s.t(K::Save),
            true,
            save_user_agent,
        ))
        .child(ui::button(
            "user-agent-clear",
            &s.t(K::ShortcutClearButton),
            false,
            clear_user_agent,
        ));
    vec![ui::field(
        "user-agent",
        &s.t(K::WorkBuddyUserAgentLabel),
        Some(&s.t(K::WorkBuddyUserAgentHelp)),
        control,
    )]
}

fn user_agent_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    let stored = stored_user_agent(s, id);
    credentials_mut(s)
        .user_agent
        .get_mut_with(id, || TextEdit::new(stored))
}

fn save_user_agent(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let stored = stored_user_agent(s, id);
    let value = credentials(s)
        .user_agent
        .get(id)
        .map(|draft| draft.text.clone())
        .unwrap_or_else(|| stored.clone());
    if value == stored {
        return;
    }
    s.update(|settings| {
        settings.set_manual_user_agent(id, value);
    });
}

fn clear_user_agent(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    credentials_mut(s).user_agent.set(id, None);
    s.update(|settings| {
        settings.set_manual_user_agent(id, "");
    });
}
