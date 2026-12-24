use super::*;

// ── Browser cookie import commands ────────────────────────────────────

/// Bridge-friendly detected browser entry.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct DetectedBrowserBridge {
    /// Stable key used when calling `import_browser_cookies`.
    pub browser_type: String,
    pub display_name: String,
    pub profile_count: usize,
}

/// List all browsers detected on this machine that CodexBar can read cookies from.
/// With a `provider_id`, a detected desktop app store that only that provider
/// may use (the Claude desktop app for Claude) is listed last.
///
/// On non-Windows platforms (e.g. Linux CI) this returns an empty list because
/// DPAPI is unavailable; the UI should hide/disable the import button in that case.
#[tauri::command]
pub fn list_detected_browsers(provider_id: Option<String>) -> Vec<DetectedBrowserBridge> {
    let provider = provider_id
        .as_deref()
        .and_then(|id| parse_provider_arg(id).ok());
    importable_cookie_stores(provider)
        .into_iter()
        .map(|b| DetectedBrowserBridge {
            browser_type: b.browser_type.key().to_string(),
            display_name: b.browser_type.display_name().to_string(),
            profile_count: b.profiles.len(),
        })
        .collect()
}

fn importable_cookie_stores(
    provider: Option<codexbar::core::ProviderId>,
) -> Vec<codexbar::browser::detection::DetectedBrowser> {
    use codexbar::browser::detection::BrowserDetector;

    let mut stores = BrowserDetector::detect_all();
    stores.extend(
        provider
            .and_then(|id| id.app_cookie_store())
            .and_then(BrowserDetector::detect),
    );
    stores
}

/// Where a Settings import reads a provider's browser cookies. A provider
/// with a request scope is read on its scan domain (which may be a parent
/// of the API host) and filtered to the cookies sent to the API host.
struct ImportTarget {
    /// The API host, named in user-facing messages.
    host: &'static str,
    scan_domain: &'static str,
    scope: Option<codexbar::browser::cookies::CookieRequestScope>,
}

impl ImportTarget {
    fn resolve(pid: codexbar::core::ProviderId, settings: &Settings) -> Option<Self> {
        if let Some(scope) = codexbar::providers::instantiate_provider(pid).cookie_request_scope() {
            return Some(Self {
                host: scope.host,
                scan_domain: scope.scan_domain,
                scope: Some(scope),
            });
        }
        let host = codexbar::providers::provider_cookie_domain(pid, settings)?;
        Some(Self {
            host,
            scan_domain: host,
            scope: None,
        })
    }

    fn retain(&self, cookies: &mut Vec<codexbar::browser::cookies::Cookie>) {
        if let Some(scope) = self.scope {
            scope.retain(cookies);
        }
    }
}

/// Import cookies for `provider_id` from the named browser and persist them as
/// a manual-cookie override, replacing any existing entry for that provider.
///
/// `browser_type` must be one of the keys returned by `list_detected_browsers`
/// (e.g. `"chrome"`, `"edge"`, `"brave"`).
///
/// Returns the updated manual-cookies list on success.
#[tauri::command]
pub fn import_browser_cookies(
    app: tauri::AppHandle,
    provider_id: String,
    browser_type: String,
) -> Result<Vec<CookieInfoBridge>, String> {
    use codexbar::browser::cookies::CookieExtractor;

    // Resolve the provider to get its cookie domain.
    let pid = parse_provider_arg(&provider_id)?;

    let target = ImportTarget::resolve(pid, &Settings::load())
        .ok_or_else(|| format!("Provider '{provider_id}' does not use cookie authentication"))?;
    let domain = target.host;

    // Find the requested browser.
    let browser = importable_cookie_stores(Some(pid))
        .into_iter()
        .find(|b| b.browser_type.key() == browser_type.as_str())
        .ok_or_else(|| format!("Browser '{browser_type}' not found or not installed"))?;

    // A provider whose cookies are only valid as one profile's set builds the
    // header itself. That result is the only value that may replace the saved
    // cookie: the pooled header can mix profiles and keep parent-domain
    // cookies the provider's own request filter drops, and a saved rejection
    // blocks the browser lane.
    let cookie_header = match codexbar::providers::instantiate_provider(pid).profile_cookie_header()
    {
        Some(header) => profile_import_header(
            codexbar::browser::session_scan::SystemCookieStore,
            &browser,
            &target,
            header,
        )
        .map_err(|e| e.user_message_for_browser(browser.browser_type))?
        .ok_or_else(|| {
            format!(
                "No cookies found for {domain} in {}. Make sure you are signed in to that site in the browser.",
                browser.browser_type.display_name()
            )
        })?,
        None => {
            let mut cookies = CookieExtractor::extract_for_domain(&browser, target.scan_domain)
                .map_err(|e| e.user_message_for_browser(browser.browser_type))?;
            target.retain(&mut cookies);

            if cookies.is_empty() {
                return Err(format!(
                    "No cookies found for {domain} in {}. Make sure you are signed in to that site in the browser.",
                    browser.browser_type.display_name()
                ));
            }

            CookieExtractor::build_cookie_header(&cookies)
        }
    };
    validate_single_line_secret(&cookie_header, "Cookie header", MAX_COOKIE_HEADER_LEN)?;

    // Persist as manual cookie.
    let mut manual = ManualCookies::load();
    let changed =
        super::credentials::store_manual_cookie(&mut manual, pid.cli_name(), &cookie_header);
    manual.save().map_err(|e| e.to_string())?;
    if changed {
        super::provider_refresh::credentials_changed(&app, pid);
    }

    Ok(get_manual_cookies())
}

/// Header that may replace the saved manual cookie.
///
/// `Ok(None)` means no profile produced a session the provider accepts. The
/// caller must leave the saved cookie in place: writing that absence, or the
/// unfiltered parent-domain jar, replaces a working credential with one the
/// manual lane will keep rejecting.
fn profile_import_header<S>(
    store: S,
    browser: &codexbar::browser::detection::DetectedBrowser,
    target: &ImportTarget,
    build: codexbar::browser::session_scan::CookieHeaderFn,
) -> Result<Option<String>, codexbar::browser::cookies::CookieError>
where
    S: codexbar::browser::session_scan::BrowserCookieStore,
{
    match codexbar::browser::session_scan::profile_session_header(
        store,
        browser,
        target.scan_domain,
        target.scope,
        build,
    )? {
        Some(header) if !header.trim().is_empty() => Ok(Some(header)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use codexbar::browser::cookies::{Cookie, CookieError};
    use codexbar::browser::detection::{BrowserProfile, BrowserType, DetectedBrowser};
    use codexbar::browser::session_scan::BrowserCookieStore;
    use codexbar::core::ProviderId;
    use codexbar::providers::instantiate_provider;

    fn cookie(name: &str, domain: &str) -> Cookie {
        Cookie {
            name: name.into(),
            value: "v".into(),
            domain: domain.into(),
            path: "/".into(),
            expires: None,
            is_secure: true,
            is_http_only: true,
        }
    }

    #[test]
    fn trae_cn_import_reads_the_parent_domain_and_keeps_api_cookies() {
        let target = ImportTarget::resolve(ProviderId::TraeCn, &Settings::default()).unwrap();
        assert_eq!(target.host, "api.trae.cn");
        assert_eq!(target.scan_domain, "trae.cn");

        let mut cookies = vec![
            cookie("session", ".trae.cn"),
            cookie("api_only", "api.trae.cn"),
            cookie("www_only", "www.trae.cn"),
        ];
        target.retain(&mut cookies);
        let names: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["session", "api_only"]);
    }

    #[test]
    fn unscoped_import_reads_and_keeps_the_provider_cookie_domain() {
        let settings = Settings::default();
        let pid = ProviderId::all()
            .iter()
            .copied()
            .find(|pid| {
                pid.cookie_domain().is_some()
                    && codexbar::providers::instantiate_provider(*pid)
                        .cookie_request_scope()
                        .is_none()
            })
            .expect("an unscoped cookie provider");
        let target = ImportTarget::resolve(pid, &settings).unwrap();
        assert_eq!(
            Some(target.host),
            codexbar::providers::provider_cookie_domain(pid, &settings)
        );
        assert_eq!(target.scan_domain, target.host);

        let mut cookies = vec![cookie("a", "unrelated.example")];
        target.retain(&mut cookies);
        assert_eq!(cookies.len(), 1, "no scope, no filtering");
    }

    fn session_cookie(name: &str, value: &str, domain: &str, expires: i64) -> Cookie {
        Cookie {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: "/".into(),
            expires: Some(expires),
            is_secure: true,
            is_http_only: true,
        }
    }

    /// One browser, several profiles. A read that is handed more than one
    /// profile fails, so a pooled import cannot look like a success.
    struct ProfileJar {
        profiles: Vec<(&'static str, Vec<Cookie>)>,
    }

    impl ProfileJar {
        fn browser(&self) -> DetectedBrowser {
            DetectedBrowser {
                browser_type: BrowserType::Chrome,
                user_data_dir: PathBuf::from("fake"),
                profiles: self
                    .profiles
                    .iter()
                    .enumerate()
                    .map(|(index, (name, _))| BrowserProfile {
                        name: (*name).into(),
                        path: PathBuf::from(format!("fake/{name}")),
                        is_default: index == 0,
                    })
                    .collect(),
            }
        }
    }

    impl BrowserCookieStore for &ProfileJar {
        fn detect_browsers(&self) -> Vec<DetectedBrowser> {
            vec![self.browser()]
        }

        fn read_cookies(
            &self,
            browser: &DetectedBrowser,
            _domain: &str,
        ) -> Result<Vec<Cookie>, CookieError> {
            let name = match browser.profiles.as_slice() {
                [profile] => profile.name.as_str(),
                _ => {
                    return Err(CookieError::Decryption(
                        "cookie import read more than one profile".into(),
                    ));
                }
            };
            Ok(self
                .profiles
                .iter()
                .find(|(profile, _)| *profile == name)
                .map(|(_, cookies)| cookies.clone())
                .unwrap_or_default())
        }
    }

    fn mimo_replacement(jar: &ProfileJar) -> Option<String> {
        let provider = instantiate_provider(ProviderId::MiMo);
        let build = provider
            .profile_cookie_header()
            .expect("MiMo import uses one profile's header");
        let target = ImportTarget::resolve(ProviderId::MiMo, &Settings::default())
            .expect("MiMo import target");
        profile_import_header(jar, &jar.browser(), &target, build).expect("profile read")
    }

    #[test]
    fn mimo_import_target_is_the_parent_domain_for_the_console_host() {
        let target = ImportTarget::resolve(ProviderId::MiMo, &Settings::default()).unwrap();
        assert_eq!(target.scan_domain, "mi.com");
        assert_eq!(target.host, "mimo.mi.com");
        let scope = target.scope.expect("console request scope");
        assert_eq!(scope.scan_domain, "mi.com");
        assert_eq!(scope.host, "mimo.mi.com");
        assert!(
            instantiate_provider(ProviderId::MiMo)
                .profile_cookie_header()
                .is_some()
        );
    }

    #[test]
    fn mimo_import_keeps_one_profile_and_drops_parent_domain_cookies() {
        let jar = ProfileJar {
            profiles: vec![
                (
                    "A",
                    vec![
                        session_cookie("userId", "user-a", ".mi.com", 1),
                        session_cookie("mimo-mi-st_serviceToken", "token-a", "mimo.mi.com", 1),
                        session_cookie("mimo-mi-st_ph", "host-ph", "mimo.mi.com", 1),
                        session_cookie("mimo-mi-st_ph", "parent-ph", ".mi.com", 9),
                        session_cookie("mimo-mi-st_slh", "parent-slh", ".mi.com", 9),
                        session_cookie("mimo-mi-st_serviceToken", "parent-token", ".mi.com", 9),
                        session_cookie("passport", "secret", ".mi.com", 9),
                        session_cookie("api-platform_serviceToken", "old-platform", ".mi.com", 9),
                        session_cookie("xm_device", "device", "www.mi.com", 9),
                    ],
                ),
                (
                    "B",
                    vec![
                        session_cookie("userId", "user-b", ".mi.com", 50),
                        session_cookie("mimo-mi-st_serviceToken", "token-b", "mimo.mi.com", 50),
                    ],
                ),
            ],
        };

        assert_eq!(
            mimo_replacement(&jar).as_deref(),
            Some("mimo-mi-st_ph=host-ph; mimo-mi-st_serviceToken=token-a; userId=user-a")
        );
    }

    #[test]
    fn mimo_import_does_not_pair_a_token_with_another_profiles_user_id() {
        // A pooled read would keep user-a: its expiry outranks user-b, and
        // profile B is the only profile with a console token.
        let jar = ProfileJar {
            profiles: vec![
                (
                    "A",
                    vec![
                        session_cookie("userId", "user-a", ".mi.com", 50),
                        session_cookie("passport", "secret", ".mi.com", 1),
                    ],
                ),
                (
                    "B",
                    vec![
                        session_cookie("userId", "user-b", ".mi.com", 1),
                        session_cookie("mimo-mi-st_serviceToken", "token-b", "mimo.mi.com", 1),
                    ],
                ),
            ],
        };

        assert_eq!(
            mimo_replacement(&jar).as_deref(),
            Some("mimo-mi-st_serviceToken=token-b; userId=user-b")
        );
    }

    #[test]
    fn mimo_import_without_a_token_and_user_id_does_not_replace_the_saved_cookie() {
        let split = ProfileJar {
            profiles: vec![
                ("A", vec![session_cookie("userId", "user-a", ".mi.com", 1)]),
                (
                    "B",
                    vec![session_cookie(
                        "mimo-mi-st_serviceToken",
                        "token-b",
                        "mimo.mi.com",
                        1,
                    )],
                ),
            ],
        };
        assert_eq!(mimo_replacement(&split), None);

        let wrong_domains = [
            vec![
                session_cookie("userId", "user-a", "mi.com", 1),
                session_cookie("mimo-mi-st_serviceToken", "token-a", "mimo.mi.com", 1),
            ],
            vec![
                session_cookie("userId", "user-a", ".mi.com", 1),
                session_cookie("mimo-mi-st_serviceToken", "parent-token", ".mi.com", 1),
            ],
            vec![
                session_cookie("userId", "user-a", ".mi.com", 1),
                session_cookie("mimo-mi-st_serviceToken", "store-token", "store.mi.com", 1),
            ],
            vec![
                session_cookie("userId", "user-a", ".mi.com", 1),
                session_cookie("api-platform_serviceToken", "old-platform", ".mi.com", 1),
            ],
        ];
        for cookies in wrong_domains {
            let jar = ProfileJar {
                profiles: vec![("A", cookies)],
            };
            assert_eq!(mimo_replacement(&jar), None);
        }
    }
}
