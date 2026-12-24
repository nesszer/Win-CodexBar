//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/CookieSection.tsx (245 lines),
//! import backend: apps/desktop-tauri/src-tauri/src/commands/browser_import.rs.
//! Ported: the saved state (badge and save date only; the cookie header is never shown),
//! Remove, the paste box (masked, saved with Enter or Save, using set_manual_cookie's rules:
//! trimmed, non-empty, one line, at most 64 KiB), browser detection with an explicit browser
//! select (never a silent default browser: the first detected one is only pre-selected), and
//! Import from Browser. Detection and import run on the background executor. Save, remove and
//! import errors show inline via prov_error_set. Blur-save is not ported: Tauri has none.
//! Deviation: the browser list drops repeated browser keys; Tauri lists every store it finds.
use super::*;
use codexbar::locale::{format_locale, get_text};
use std::cell::RefCell;
use std::collections::HashMap;

use codexbar::browser::cookies::{CookieExtractor, CookieRequestScope};
use codexbar::browser::detection::{BrowserDetector, BrowserType, DetectedBrowser};
use codexbar::providers::{
    browser_choice_applies, instantiate_provider, manual_cookie_saved, provider_cookie_domain,
};
use codexbar::settings::{ManualCookies, Settings};

/// Same limit as Tauri's commands::MAX_COOKIE_HEADER_LEN.
const MAX_COOKIE_HEADER_LEN: usize = 64 * 1024;

/// One detected browser store, as the select shows it.
#[derive(Clone)]
struct BrowserChoice {
    key: &'static str,
    display: &'static str,
    profiles: usize,
}

/// Per-provider state for the browser select and Import from Browser.
#[derive(Clone, Default)]
struct CookieBrowsers {
    /// Detection has been started (it runs once per provider per session).
    loaded: bool,
    /// Detection has finished; `detected` holds the result.
    ready: bool,
    detected: Vec<BrowserChoice>,
    /// The key the user picked; None means the first detected browser.
    selected: Option<String>,
    busy: bool,
    imported: bool,
}

thread_local! {
    static COOKIE_BROWSERS: RefCell<HashMap<&'static str, CookieBrowsers>> =
        RefCell::new(HashMap::new());
}

/// Same mapping as Tauri's cookiePlaceholder: ollama and t3chat get their own hint.
fn placeholder_key(id: ProviderId) -> K {
    match id.cli_name() {
        "ollama" => K::BrowserCookiePlaceholderOllama,
        "t3chat" => K::BrowserCookiePlaceholderCurl,
        _ => K::BrowserCookiePlaceholderDefault,
    }
}

/// Tauri's validate_single_line_secret rules, on a trimmed value. The reason never includes the value.
fn cookie_header_error(value: &str) -> Option<K> {
    if value.is_empty() {
        Some(K::CookieHeaderEmpty)
    } else if value.len() > MAX_COOKIE_HEADER_LEN {
        Some(K::CookieHeaderTooLong)
    } else if value.contains('\r') || value.contains('\n') {
        Some(K::CookieHeaderSingleLine)
    } else {
        None
    }
}

fn store_manual_cookie(cookies: &mut ManualCookies, provider: &str, value: &str) -> bool {
    let before = cookies.get(provider).map(str::to_owned);
    cookies.set(provider, value);
    before.as_deref() != cookies.get(provider)
}

fn remove_stored_cookie(cookies: &mut ManualCookies, provider: &str) -> bool {
    let before = cookies.get(provider).map(str::to_owned);
    cookies.remove(provider);
    before.as_deref() != cookies.get(provider)
}

/// The key the select shows: the picked one if it is still detected, else the first one.
fn effective_selection(keys: &[&str], selected: Option<&str>) -> Option<String> {
    match selected {
        Some(s) if keys.contains(&s) => Some(s.to_string()),
        _ => keys.first().map(|k| k.to_string()),
    }
}

/// Same store list as Tauri's importable_cookie_stores: every detected browser, plus the
/// provider's own app store (Claude Desktop) when it is installed.
fn importable_cookie_stores(id: ProviderId) -> Vec<DetectedBrowser> {
    let mut stores = BrowserDetector::detect_all();
    stores.extend(id.app_cookie_store().and_then(BrowserDetector::detect));
    stores
}

/// Runs on the background executor: the browsers the select offers, one per key.
fn list_choices(id: ProviderId) -> Vec<BrowserChoice> {
    let mut out: Vec<BrowserChoice> = Vec::new();
    for store in importable_cookie_stores(id) {
        let key = store.browser_type.key();
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        out.push(BrowserChoice {
            key,
            display: store.browser_type.display_name(),
            profiles: store.profiles.len(),
        });
    }
    out
}

/// Starts detection the first time the section is drawn for `id`.
fn ensure_browsers_loaded(id: ProviderId, cx: &mut Context<SettingsView>) {
    let cli = id.cli_name();
    let started = COOKIE_BROWSERS.with(|m| {
        let mut m = m.borrow_mut();
        let s = m.entry(cli).or_default();
        if s.loaded {
            return false;
        }
        s.loaded = true;
        true
    });
    if !started {
        return;
    }
    let task = cx
        .background_executor()
        .spawn(async move { list_choices(id) });
    cx.spawn(async move |this, cx| {
        let found = task.await;
        COOKIE_BROWSERS.with(|m| {
            let mut m = m.borrow_mut();
            let s = m.entry(cli).or_default();
            s.detected = found;
            s.ready = true;
        });
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

/// Select pick: stores the browser the user chose for this provider. Ignored while an import runs.
fn pick_cookie_browser(this: &mut SettingsView, value: &str, cx: &mut Context<SettingsView>) {
    let Some(id) = this
        .nav
        .provider
        .as_deref()
        .and_then(ProviderId::from_cli_name)
    else {
        return;
    };
    COOKIE_BROWSERS.with(|m| {
        let mut m = m.borrow_mut();
        let s = m.entry(id.cli_name()).or_default();
        if !s.busy {
            s.selected = Some(value.to_string());
        }
    });
    cx.notify();
}

/// Select pick: stores the browser for automatic cookie imports for this provider.
fn pick_provider_browser(this: &mut SettingsView, value: &str, cx: &mut Context<SettingsView>) {
    let Some(id) = this
        .nav
        .provider
        .as_deref()
        .and_then(ProviderId::from_cli_name)
    else {
        return;
    };
    let v = value.to_string();
    this.update(cx, move |s| {
        codexbar::browser::choice::set_browser_id(s, id, &v);
    });
}

/// Where the import reads cookies: the provider's scan domain, plus the request scope that
/// filters what was read (Tauri's ImportTarget::resolve).
struct ImportTarget {
    domain: &'static str,
    scope: Option<CookieRequestScope>,
}

fn import_target(id: ProviderId, settings: &Settings) -> Option<ImportTarget> {
    if let Some(scope) = instantiate_provider(id).cookie_request_scope() {
        return Some(ImportTarget {
            domain: scope.scan_domain,
            scope: Some(scope),
        });
    }
    Some(ImportTarget {
        domain: provider_cookie_domain(id, settings)?,
        scope: None,
    })
}

/// Runs on the background executor. Reads the chosen browser's cookies for the provider and
/// saves them as the manual cookie header. No error message contains a cookie value.
fn import_browser_cookies(
    id: ProviderId,
    key: &str,
    lang: codexbar::settings::Language,
) -> Result<bool, String> {
    let settings = Settings::load();
    let target = import_target(id, &settings)
        .ok_or_else(|| format_locale(lang, K::CookieImportUnsupported, &[id.cli_name()]))?;
    let browser = importable_cookie_stores(id)
        .into_iter()
        .find(|b| b.browser_type.key() == key)
        .ok_or_else(|| format_locale(lang, K::CookieImportBrowserMissing, &[key]))?;
    let browser_name = browser.browser_type.display_name();
    let header = match instantiate_provider(id).profile_cookie_header() {
        Some(build) => codexbar::browser::session_scan::profile_session_header(
            codexbar::browser::session_scan::SystemCookieStore,
            &browser,
            target.domain,
            target.scope,
            build,
        )
        .map_err(|e| e.user_message_for_browser(browser.browser_type))?
        .ok_or_else(|| {
            format_locale(
                lang,
                K::CookieImportNoCookies,
                &[target.domain, browser_name],
            )
        })?,
        None => {
            let mut cookies = CookieExtractor::extract_for_domain(&browser, target.domain)
                .map_err(|e| e.user_message_for_browser(browser.browser_type))?;
            if let Some(scope) = target.scope {
                scope.retain(&mut cookies);
            }
            if cookies.is_empty() {
                return Err(format_locale(
                    lang,
                    K::CookieImportNoCookies,
                    &[target.domain, browser_name],
                ));
            }
            CookieExtractor::build_cookie_header(&cookies)
        }
    };
    if let Some(reason) = cookie_header_error(&header) {
        return Err(get_text(lang, reason));
    }
    let changed =
        ManualCookies::update(|manual| store_manual_cookie(manual, id.cli_name(), &header))
            .map_err(|_| get_text(lang, K::CookieImportSaveFailed))?;
    if changed {
        crate::auto_resume::clear(id);
    }
    Ok(changed)
}

impl SettingsView {
    /// Per-provider browser choice for automatic cookie imports. None until
    /// detection finishes and while there is nothing to choose.
    pub(crate) fn prov_browser_choice(
        &self,
        id: ProviderId,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !browser_choice_applies(id, &self.settings, || manual_cookie_saved(id)) {
            return None;
        }
        ensure_browsers_loaded(id, cx);
        let cli = id.cli_name();
        let browsers = COOKIE_BROWSERS.with(|m| m.borrow().get(cli).cloned().unwrap_or_default());
        if !browsers.ready {
            return None;
        }
        let installed: Vec<BrowserType> = browsers
            .detected
            .iter()
            .filter_map(|c| BrowserType::from_key(c.key))
            .collect();
        let saved = self.settings.browser_id(id).to_string();
        let options = codexbar::browser::choice::picker_options(
            self.settings.ui_language,
            &installed,
            &saved,
        );
        if options.is_empty() {
            return None;
        }
        let options: Vec<(String, SharedString)> = options
            .into_iter()
            .map(|(value, label)| (value, SharedString::from(label)))
            .collect();
        let control = self.select(
            "provider-cookie-browser",
            options,
            &saved,
            pick_provider_browser,
            cx,
        );
        Some(div().child(Self::field(self.t(K::ProviderCookieBrowser), None, control)))
    }

    /// Import from Browser: guarded against a second click while one runs and against no selection.
    fn cookie_import(&mut self, id: ProviderId, cx: &mut Context<Self>) {
        let cli = id.cli_name();
        let error_key = format!("cookie-import:{cli}");
        let Some(browser) = COOKIE_BROWSERS.with(|m| {
            let mut m = m.borrow_mut();
            let s = m.entry(cli).or_default();
            if s.busy {
                return None;
            }
            let keys: Vec<&str> = s.detected.iter().map(|c| c.key).collect();
            let key = effective_selection(&keys, s.selected.as_deref())?;
            s.busy = true;
            s.imported = false;
            Some(key)
        }) else {
            return;
        };
        self.prov_error_set(&error_key, None);
        cx.notify();
        let lang = self.lang();
        let task = cx
            .background_executor()
            .spawn(async move { import_browser_cookies(id, &browser, lang) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let imported = result.is_ok();
            let changed = matches!(&result, Ok(true));
            let error = result.err();
            COOKIE_BROWSERS.with(|m| {
                let mut m = m.borrow_mut();
                let s = m.entry(cli).or_default();
                s.busy = false;
                s.imported = imported;
            });
            if changed {
                // On the app, so the change counts when Settings has closed.
                cx.update(|cx| crate::credentials_changed(cx, id));
            }
            this.update(cx, |this, cx| {
                this.prov_error_set(&error_key, error);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn prov_cookie(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri renders nothing for providers without a cookie domain.
        if id.cookie_domain().is_none() {
            return div().hidden();
        }
        let cli = id.cli_name();
        ensure_browsers_loaded(id, cx);
        let browsers = COOKIE_BROWSERS.with(|m| m.borrow().get(cli).cloned().unwrap_or_default());
        // Save, remove and paste-box errors share one line, under the paste box.
        let save_key = format!("cookie-save:{cli}");
        let import_key = format!("cookie-import:{cli}");

        let saved = ManualCookies::load()
            .get_all_for_display()
            .into_iter()
            .find(|c| c.provider_id == cli);

        let saved_row = match saved {
            Some(entry) => {
                let badge = div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(white(0.05))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text))
                    .child(self.t(K::BrowserCookieSavedBadge));
                let date = div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(SharedString::from(entry.saved_at));
                let rk = save_key.clone();
                let remove = Self::button("cookie-remove", self.t(K::BrowserCookieRemove), false)
                    .on_press(cx.listener(move |this, _, _, cx| {
                        match ManualCookies::update(|cookies| remove_stored_cookie(cookies, cli)) {
                            Ok(changed) => {
                                this.prov_error_set(&rk, None);
                                if changed {
                                    crate::credentials_changed(cx, id);
                                }
                            }
                            Err(_) => {
                                let msg = get_text(this.lang(), K::CookieRemoveFailed);
                                this.prov_error_set(&rk, Some(msg))
                            }
                        }
                        cx.notify();
                    }));
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge)
                    .child(date)
                    .child(remove)
            }
            None => div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(self.t(K::BrowserCookieNoneSaved)),
        };

        // Browser select and Import from Browser. Empty detection shows the hint instead.
        let keys: Vec<&str> = browsers.detected.iter().map(|c| c.key).collect();
        let selected = effective_selection(&keys, browsers.selected.as_deref());
        let mut import = div().flex().flex_col().gap(px(6.0));
        if browsers.loaded && browsers.detected.is_empty() {
            import = import.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::NoBrowsersDetectedHint)),
            );
        } else if let Some(selected) = selected.clone() {
            let options: Vec<(String, SharedString)> = browsers
                .detected
                .iter()
                .map(|c| {
                    let unit = if c.profiles == 1 {
                        self.t(K::BrowserCookieProfileSingular)
                    } else {
                        self.t(K::BrowserCookieProfilePlural)
                    };
                    (
                        c.key.to_string(),
                        SharedString::from(format!("{} ({} {})", c.display, c.profiles, unit)),
                    )
                })
                .collect();
            let picker = self.select(
                "cookie-browser",
                options,
                &selected,
                pick_cookie_browser,
                cx,
            );
            let ready = !browsers.busy;
            let import_btn = Self::button(
                "cookie-import",
                self.t(K::BrowserCookieImportFromBrowser),
                ready,
            )
            .on_press(cx.listener(move |this, _, _, cx| this.cookie_import(id, cx)));
            import = import.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(picker)
                    .child(import_btn),
            );
        }
        if browsers.imported {
            import = import.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::BrowserCookieImportSuccess)),
            );
        }
        if let Some(e) = self.prov_error(&import_key) {
            import = import.child(e);
        }

        // Paste box: masked, editable. Enter and Save share one save closure.
        let box_key = format!("cookie:{cli}");
        let kb = box_key.clone();
        let sk = save_key.clone();
        let save = std::rc::Rc::new(
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let value = this.prov_field_text(&kb, cx);
                let value = value.trim().to_string();
                if value.is_empty() {
                    return;
                }
                if let Some(reason) = cookie_header_error(&value) {
                    let msg = get_text(this.lang(), reason);
                    this.prov_error_set(&sk, Some(msg));
                    cx.notify();
                    return;
                }
                let saved =
                    ManualCookies::update(|cookies| store_manual_cookie(cookies, cli, &value));
                let Ok(changed) = saved else {
                    let msg = get_text(this.lang(), K::CookieSaveFailed);
                    this.prov_error_set(&sk, Some(msg));
                    cx.notify();
                    return;
                };
                this.prov_error_set(&sk, None);
                if changed {
                    crate::credentials_changed(cx, id);
                }
                this.prov_field_clear(&kb, cx);
                cx.notify();
            },
        );
        let s1 = save.clone();
        let s2 = save.clone();
        let input = self.prov_field(
            &box_key,
            self.t(placeholder_key(id)),
            true,
            String::new,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let has_value = !input.read(cx).text().trim().is_empty();
        let mut paste = div().flex().flex_col().gap(px(6.0)).child(input).child(
            div().flex().flex_row().items_center().gap(px(8.0)).child(
                Self::button("cookie-save", self.t(K::BrowserCookieSave), has_value)
                    .on_press(cx.listener(move |this, _, _, cx| s2(this, cx))),
            ),
        );
        if let Some(e) = self.prov_error(&save_key) {
            paste = paste.child(e);
        }

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(saved_row)
            .child(import)
            .child(paste);
        Self::group(
            Some(self.t(K::BrowserCookiesSectionTitle)),
            vec![body.into_any_element()],
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_COOKIE_HEADER_LEN, cookie_header_error, effective_selection, remove_stored_cookie,
        store_manual_cookie,
    };
    use codexbar::locale::LocaleKey as K;
    use codexbar::settings::ManualCookies;

    #[test]
    fn storing_the_same_cookie_reports_unchanged() {
        let mut cookies = ManualCookies::default();
        assert!(store_manual_cookie(&mut cookies, "codex", "session=a"));
        assert!(!store_manual_cookie(&mut cookies, "codex", "session=a"));
        assert!(store_manual_cookie(&mut cookies, "codex", "session=b"));
        assert!(remove_stored_cookie(&mut cookies, "codex"));
        assert!(!remove_stored_cookie(&mut cookies, "codex"));
    }

    #[test]
    fn header_rules_match_tauri() {
        assert_eq!(cookie_header_error(""), Some(K::CookieHeaderEmpty));
        assert_eq!(
            cookie_header_error("a=b\nc=d"),
            Some(K::CookieHeaderSingleLine)
        );
        assert_eq!(
            cookie_header_error("a=b\rc=d"),
            Some(K::CookieHeaderSingleLine)
        );
        let long = "x".repeat(MAX_COOKIE_HEADER_LEN + 1);
        assert_eq!(cookie_header_error(&long), Some(K::CookieHeaderTooLong));
        assert_eq!(cookie_header_error("a=b; c=d"), None);
    }

    #[test]
    fn selection_defaults_to_first_detected_browser() {
        let keys = ["chrome", "edge"];
        assert_eq!(effective_selection(&keys, None).as_deref(), Some("chrome"));
        assert_eq!(
            effective_selection(&keys, Some("edge")).as_deref(),
            Some("edge")
        );
        // A pick that is no longer detected falls back to the first one.
        assert_eq!(
            effective_selection(&keys, Some("firefox")).as_deref(),
            Some("chrome")
        );
        assert_eq!(effective_selection(&[], None), None);
    }
}
