//! Property tests for the Claude web API usage parsing, organization choice
//! and fallback. Regression net for bugs users already hit; each property
//! passes on the fixed code and fails with its fix reverted.
//!
//! The expected values are recomputed through the same production helpers the
//! fetch path uses, so a property fails only when the wiring — not the shared
//! arithmetic — is wrong. Helpers the fix itself introduced (`has_windows`,
//! `fallback_organization_ids`, `FALLBACK_MAX_ORGS`) are deliberately not
//! referenced: reverting a fix must leave these tests compilable so they fail
//! on the assertion, not on a missing symbol.

use super::*;
use proptest::prelude::*;

thread_local! {
    static FETCHER: ClaudeWebApiFetcher = ClaudeWebApiFetcher::new();
    /// One mock server and one fetcher per test thread: standing them up per
    /// case would dominate the runtime budget.
    static ORG_SERVER: std::cell::RefCell<mockito::ServerGuard> =
        std::cell::RefCell::new(mockito::Server::new());
    static ORG_FETCHER: ClaudeWebApiFetcher = ORG_SERVER.with(|server| {
        let mut fetcher = ClaudeWebApiFetcher::new().with_base_url(server.borrow().url());
        // Loopback mock calls must not go through the developer's app or
        // system proxy.
        fetcher.client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("direct HTTP client");
        fetcher
    });
    static RUNTIME: tokio::runtime::Runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    RUNTIME.with(|runtime| runtime.block_on(future))
}

/// Register a 200 JSON mock. Dropping the returned `Mock` keeps it registered
/// until the next `Server::reset`.
fn mock_get(server: &mut mockito::ServerGuard, path: &str, body: &str) {
    server
        .mock("GET", path)
        .with_status(200)
        .with_body(body)
        .create();
}

/// Reset-string shapes the wire format carries, including ones the lenient
/// parser must survive.
fn reset_text() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        5 => Just(serde_json::Value::Null),
        3 => Just(serde_json::json!("2026-08-13T12:49:59Z")),
        1 => Just(serde_json::json!("2026-08-13T12:49:59.578826+02:00")),
        1 => Just(serde_json::json!("not-a-date")),
        1 => Just(serde_json::json!("2026-13-45T99:99:99Z")),
    ]
}

/// `Option<String>` reset text for struct fields.
fn reset_opt() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        4 => Just(None),
        3 => Just(Some("2026-08-13T12:49:59Z".to_string())),
        1 => Just(Some("2026-08-13T12:49:59.578826+02:00".to_string())),
        1 => Just(Some("not-a-date".to_string())),
        1 => Just(Some("2026-13-45T99:99:99Z".to_string())),
    ]
}

/// A legacy `five_hour`/`seven_day` window object with any utilization.
fn legacy_window() -> impl Strategy<Value = serde_json::Value> {
    (-50.0f64..=250.0, reset_text()).prop_map(|(utilization, resets_at)| {
        serde_json::json!({"utilization": utilization, "resets_at": resets_at})
    })
}

/// `five_hour`/`seven_day` wire slot: key absent, JSON null, or a window.
fn optional_window() -> impl Strategy<Value = Option<serde_json::Value>> {
    prop_oneof![
        2 => Just(None),
        1 => Just(Some(serde_json::Value::Null)),
        4 => legacy_window().prop_map(Some),
    ]
}

fn usage_json(
    five_hour: Option<serde_json::Value>,
    seven_day: Option<serde_json::Value>,
    limits: Vec<serde_json::Value>,
) -> String {
    let mut map = serde_json::Map::new();
    if let Some(value) = five_hour {
        map.insert("five_hour".to_string(), value);
    }
    if let Some(value) = seven_day {
        map.insert("seven_day".to_string(), value);
    }
    map.insert("limits".to_string(), serde_json::Value::Array(limits));
    serde_json::Value::Object(map).to_string()
}

/// `limits[]` entries `session_window` never accepts: wrong kind, wrong
/// group, missing or non-numeric percent, wrong-case kind, or non-objects.
fn non_session_limit() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        3 => (-50.0f64..=250.0).prop_map(|p| serde_json::json!({"kind":"weekly_all","group":"weekly","percent":p})),
        2 => (-50.0f64..=250.0).prop_map(|p| serde_json::json!({"kind":"weekly_scoped","group":"weekly","percent":p,"scope":{"model":{"id":"fable","display_name":"Fable"}}})),
        2 => (-50.0f64..=250.0).prop_map(|p| serde_json::json!({"kind":"session","group":"weekly","percent":p})),
        1 => Just(serde_json::json!({"kind":"session","group":"session","percent":null})),
        1 => Just(serde_json::json!({"kind":"session","group":"session"})),
        1 => Just(serde_json::json!({"kind":"session","percent":null})),
        1 => (-50.0f64..=250.0).prop_map(|p| serde_json::json!({"kind":"Session","group":"session","percent":p})),
        2 => any::<u8>().prop_map(|n| serde_json::json!(n)),
        1 => any::<bool>().prop_map(|b| serde_json::json!(b)),
        1 => prop::string::string_regex("[a-z]{0,8}").expect("limit string regex").prop_map(|s| serde_json::json!(s)),
        1 => Just(serde_json::Value::Null),
        1 => prop::collection::vec(any::<u8>(), 0..=3).prop_map(|v| serde_json::json!(v)),
    ]
}

/// A `limits[]` session entry `session_window` accepts.
fn session_limit_entry() -> impl Strategy<Value = serde_json::Value> {
    (
        -50.0f64..=250.0,
        prop_oneof![4 => Just(None), 3 => Just(Some("session".to_string()))],
        reset_text(),
    )
        .prop_map(|(percent, group, resets_at)| {
            let mut entry = serde_json::json!({
                "kind": "session",
                "percent": percent,
                "resets_at": resets_at,
            });
            if let Some(group) = group {
                entry["group"] = serde_json::Value::String(group);
            }
            entry
        })
}

/// The wire alias keys `UsageResponse` accepts for each aliased field, in the
/// priority order `take` consults them.
const DESIGN_ALIASES: &[&str] = &[
    "seven_day_design",
    "seven_day_claude_design",
    "claude_design",
    "design",
    "seven_day_omelette",
    "omelette",
    "omelette_promotional",
];
const ROUTINE_ALIASES: &[&str] = &[
    "seven_day_routines",
    "seven_day_claude_routines",
    "claude_routines",
    "routines",
    "routine",
    "seven_day_cowork",
    "cowork",
];
const OAUTH_ALIASES: &[&str] = &[
    "seven_day_oauth_apps",
    "seven_day_claude_oauth_apps",
    "oauth_apps",
    "oauth",
];

/// One generated value for an alias key: JSON null (skipped by the parser)
/// or a valid usage-window object.
#[derive(Debug, Clone)]
enum AliasValue {
    Null,
    Window {
        utilization: Option<f64>,
        resets_at: Option<String>,
    },
}

impl AliasValue {
    /// The wire JSON for this slot, or `None` when it is JSON null.
    fn wire(&self) -> Option<serde_json::Value> {
        match self {
            Self::Null => None,
            Self::Window {
                utilization,
                resets_at,
            } => Some(serde_json::json!({
                "utilization": utilization,
                "resets_at": resets_at,
            })),
        }
    }
}

fn alias_value() -> impl Strategy<Value = AliasValue> {
    prop_oneof![
        2 => Just(AliasValue::Null),
        5 => (
            prop_oneof![4 => Just(None), 3 => (-50.0f64..=250.0).prop_map(Some)],
            reset_opt(),
        )
            .prop_map(|(utilization, resets_at)| AliasValue::Window {
                utilization,
                resets_at,
            }),
    ]
}

/// Wire `(key, json)` pairs for the present slots of one aliased field.
fn alias_field(
    keys: &'static [&'static str],
) -> impl Strategy<Value = Vec<(String, serde_json::Value)>> {
    (
        prop::collection::vec(any::<bool>(), keys.len()),
        prop::collection::vec(alias_value(), keys.len()),
    )
        .prop_map(move |(present, values)| {
            let mut entries = Vec::new();
            for (index, key) in keys.iter().enumerate() {
                if !present[index] {
                    continue;
                }
                let json = values[index].wire().unwrap_or(serde_json::Value::Null);
                entries.push(((*key).to_string(), json));
            }
            entries
        })
}

/// The utilization the aliased field must parse to, read back from the raw
/// document: the first non-null alias in priority order, `None` when every
/// alias is absent or null. Independent of the `take` implementation under
/// test, and bit-identical to what it deserializes.
fn alias_expected(document: &serde_json::Value, keys: &[&str]) -> Option<Option<f64>> {
    for key in keys {
        match document.get(*key) {
            None | Some(serde_json::Value::Null) => continue,
            Some(window) => {
                return Some(
                    window
                        .get("utilization")
                        .and_then(serde_json::Value::as_f64),
                );
            }
        }
    }
    None
}

fn capability_pool() -> Vec<String> {
    ["chat", "Chat", "CHAT", "api", "API", "raven", "claude_max"]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn uuid_suffix_pool() -> Vec<String> {
    ["", "-a", "-x9", "-team", "-free"]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

#[derive(Debug)]
struct OrgSpec {
    uuid: String,
    capabilities: Vec<String>,
    has_windows: bool,
    percent: f64,
}

#[derive(Debug)]
struct OrgCase {
    specs: Vec<OrgSpec>,
    list_json: String,
    usage_bodies: Vec<String>,
    cookie: String,
}

fn org_case() -> impl Strategy<Value = OrgCase> {
    (
        prop::collection::vec(
            (
                prop::sample::select(uuid_suffix_pool()),
                prop::collection::vec(prop::sample::select(capability_pool()), 0..=3),
                any::<bool>(),
                0.0f64..=100.0,
            ),
            1..=5,
        ),
        any::<bool>(),
        any::<usize>(),
    )
        .prop_map(|(shapes, has_last_active, last_active_index)| {
            let specs: Vec<OrgSpec> = shapes
                .into_iter()
                .enumerate()
                .map(
                    |(index, (suffix, capabilities, has_windows, percent))| OrgSpec {
                        uuid: format!("org-{index}{suffix}"),
                        capabilities,
                        has_windows,
                        percent,
                    },
                )
                .collect();
            let orgs_json: Vec<serde_json::Value> = specs
                .iter()
                .map(|spec| {
                    serde_json::json!({
                        "uuid": spec.uuid.as_str(),
                        "capabilities": spec.capabilities.as_slice(),
                    })
                })
                .collect();
            let list_json = serde_json::Value::Array(orgs_json).to_string();
            let usage_bodies = specs
                .iter()
                .map(|spec| {
                    if spec.has_windows {
                        serde_json::json!({
                            "five_hour": {"utilization": spec.percent, "resets_at": null},
                            "seven_day": null,
                        })
                        .to_string()
                    } else {
                        serde_json::json!({"five_hour": null, "seven_day": null}).to_string()
                    }
                })
                .collect::<Vec<String>>();
            let cookie = if has_last_active {
                format!(
                    "sessionKey=sk-ant-synthetic; lastActiveOrg={}",
                    specs[last_active_index % specs.len()].uuid
                )
            } else {
                "sessionKey=sk-ant-synthetic".to_string()
            };
            OrgCase {
                specs,
                list_json,
                usage_bodies,
                cookie,
            }
        })
}

enum OrgOutcome {
    /// Parsed `five_hour.utilization` of the organization the fetch must read.
    Windowed(f64),
    /// No organization reports a window: the informational placeholder.
    Empty,
}

/// `UsageResponse::has_windows` re-expressed through fields and helpers that
/// predate the fallback fix, so a revert of that fix still compiles.
fn response_has_windows(usage: &UsageResponse) -> bool {
    usage.five_hour.is_some()
        || usage.seven_day.is_some()
        || usage.seven_day_opus.is_some()
        || usage.seven_day_sonnet.is_some()
        || usage.seven_day_oauth_apps.is_some()
        || usage.seven_day_routines.is_some()
        || super::super::scoped_weekly::session_window(&usage.limits).is_some()
        || super::super::scoped_weekly::weekly_all_window(&usage.limits).is_some()
        || !super::super::scoped_weekly::scoped_weekly_windows(&usage.limits).is_empty()
}

/// `fallback_organization_ids` re-expressed inline: chat-capable
/// organizations first, then the rest that are not API-only, each group in
/// list order, repeats and the chosen organization dropped.
fn fallback_candidates<'a>(orgs: &'a [Organization], chosen: &str) -> Vec<&'a Organization> {
    let chat = orgs.iter().filter(|o| o.has_capability("chat"));
    let other = orgs
        .iter()
        .filter(|o| !o.has_capability("chat") && !o.is_api_only());
    let mut seen = std::collections::HashSet::new();
    chat.chain(other)
        .filter(|o| o.uuid != chosen && seen.insert(o.uuid.as_str()))
        .collect()
}

/// The organization and window the fixed fetch must read, recomputed with the
/// same pure helpers production uses.
fn expected_org_outcome(case: &OrgCase) -> OrgOutcome {
    let responses: Vec<UsageResponse> = case
        .usage_bodies
        .iter()
        .map(|body| serde_json::from_str(body).expect("generated usage parses"))
        .collect();
    let chosen_uuid = match cookie_value(&case.cookie, "lastActiveOrg") {
        Some(uuid) => uuid,
        None => {
            let orgs: Vec<Organization> =
                serde_json::from_str(&case.list_json).expect("generated org list parses");
            select_organization(orgs).expect("non-empty org list")
        }
    };
    let chosen = case
        .specs
        .iter()
        .position(|spec| spec.uuid == chosen_uuid)
        .expect("chosen org is listed");
    let chosen_has_windows = response_has_windows(&responses[chosen]);

    let winner = if cookie_value(&case.cookie, "lastActiveOrg").is_none() && !chosen_has_windows {
        let orgs: Vec<Organization> =
            serde_json::from_str(&case.list_json).expect("generated org list parses");
        fallback_candidates(&orgs, &chosen_uuid)
            .into_iter()
            .take(4)
            .filter_map(|org| case.specs.iter().position(|spec| spec.uuid == org.uuid))
            .find(|&index| response_has_windows(&responses[index]))
    } else {
        None
    };

    match winner.or(chosen_has_windows.then_some(chosen)) {
        Some(index) => OrgOutcome::Windowed(
            responses[index]
                .five_hour
                .as_ref()
                .and_then(|window| window.utilization)
                .unwrap_or(0.0),
        ),
        None => OrgOutcome::Empty,
    }
}

/// The fetch result's primary window for a generated multi-organization case.
fn fetch_primary(case: &OrgCase) -> (f64, bool, Option<u32>) {
    ORG_SERVER.with(|cell| {
        let mut server = cell.borrow_mut();
        server.reset();
        mock_get(&mut server, "/organizations", &case.list_json);
        for (spec, body) in case.specs.iter().zip(case.usage_bodies.iter()) {
            mock_get(
                &mut server,
                &format!("/organizations/{}/usage", spec.uuid),
                body,
            );
        }
    });
    ORG_FETCHER.with(|fetcher| {
        let result = block_on(fetcher.fetch_with_cookie_header(&case.cookie))
            .expect("fetch_with_cookie_header");
        let primary = &result.usage.primary;
        (
            primary.used_percent,
            primary.is_informational,
            primary.window_minutes,
        )
    })
}

/// The fetch result's primary window for a single chat organization whose
/// usage body is the generated payload under test.
fn fetch_single_org_primary(usage_body: &str) -> (f64, bool, Option<u32>) {
    ORG_SERVER.with(|cell| {
        let mut server = cell.borrow_mut();
        server.reset();
        mock_get(
            &mut server,
            "/organizations",
            r#"[{"uuid":"org-0","capabilities":["chat"]}]"#,
        );
        mock_get(&mut server, "/organizations/org-0/usage", usage_body);
    });
    ORG_FETCHER.with(|fetcher| {
        let result = block_on(fetcher.fetch_with_cookie_header("sessionKey=sk-ant-synthetic"))
            .expect("fetch_with_cookie_header");
        let primary = &result.usage.primary;
        (
            primary.used_percent,
            primary.is_informational,
            primary.window_minutes,
        )
    })
}

proptest! {
    /// B031 (0.85.0, upstream #5444): when the chosen organization reports no
    /// usage window, the first other organization that reports one is read
    /// instead — chat-capable candidates first, at most four probes — while a
    /// `lastActiveOrg` cookie still wins and an all-empty list stays on the
    /// informational placeholder.
    #[test]
    fn empty_chosen_organization_falls_back_to_one_with_windows(case in org_case()) {
        let expected = expected_org_outcome(&case);
        let (used_percent, is_informational, window_minutes) = fetch_primary(&case);
        match expected {
            OrgOutcome::Windowed(percent) => {
                prop_assert!(
                    !is_informational,
                    "expected the {percent}% organization window, got an informational primary"
                );
                prop_assert!(
                    (used_percent - percent).abs() < f64::EPSILON,
                    "primary used_percent {used_percent}, expected {percent}"
                );
                prop_assert_eq!(window_minutes, Some(300));
            }
            OrgOutcome::Empty => {
                prop_assert!(
                    is_informational && used_percent.abs() < f64::EPSILON,
                    "expected the limits-unavailable placeholder, got {used_percent}%"
                );
            }
        }
    }

    /// B212 (0.53.0, upstream #279): the primary window prefers a `limits[]`
    /// session entry over the legacy `five_hour` field, falls back to
    /// `five_hour` when no session entry qualifies, and stays the
    /// informational placeholder when neither reports a window. The oracle is
    /// the same preference chain `build_rate_windows` runs, so only the
    /// fetch wiring is under test.
    #[test]
    fn primary_window_prefers_limits_session_over_legacy_five_hour(
        json in (
            optional_window(),
            optional_window(),
            prop::collection::vec(non_session_limit(), 0..=4),
            prop_oneof![
                2 => Just(None),
                3 => session_limit_entry().prop_map(Some),
            ],
        )
            .prop_map(|(five_hour, seven_day, mut noise, session)| {
                let mut limits = Vec::new();
                if let Some(entry) = session {
                    limits.push(entry);
                }
                limits.append(&mut noise);
                usage_json(five_hour, seven_day, limits)
            }),
    ) {
        let usage: UsageResponse = serde_json::from_str(&json).expect("generated usage parses");
        let oracle = FETCHER.with(|fetcher| {
            super::super::scoped_weekly::session_window(&usage.limits)
                .or_else(|| {
                    usage
                        .five_hour
                        .as_ref()
                        .map(|window| fetcher.to_rate_window(window, Some(300)))
                })
                .unwrap_or_else(RateWindow::no_active_session)
        });
        let (used_percent, is_informational, window_minutes) =
            fetch_single_org_primary(&json);
        prop_assert_eq!(used_percent, oracle.used_percent);
        prop_assert_eq!(is_informational, oracle.is_informational);
        if !oracle.is_informational {
            prop_assert_eq!(window_minutes, oracle.window_minutes);
        }
    }
}

proptest! {
    /// B213 (0.53.0): Claude utilization is already in percent units — `1.0`
    /// means 1%, not 100% — so `to_rate_window` reports it as-is instead of
    /// rescaling values in (0, 1] by 100.
    #[test]
    fn utilization_is_percent_not_a_fraction(
        utilization in prop_oneof![3 => 0.0f64..=1.0, 2 => -50.0f64..=150.0],
        resets_at in reset_opt(),
        window_minutes in prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(300)),
            Just(Some(10080)),
        ],
    ) {
        let window = UsageWindow {
            utilization: Some(utilization),
            resets_at,
        };
        let (used_percent, minutes, is_informational) = FETCHER.with(|fetcher| {
            let rate = fetcher.to_rate_window(&window, window_minutes);
            (
                rate.used_percent,
                rate.window_minutes,
                rate.is_informational,
            )
        });
        prop_assert_eq!(minutes, window_minutes);
        prop_assert!(
            (used_percent - utilization.clamp(0.0, 100.0)).abs() < f64::EPSILON,
            "utilization {utilization} reported as {used_percent}%"
        );
        prop_assert!(!is_informational);
    }

    /// B334 (0.23.11): overlapping design/routines/oauth alias keys in one
    /// payload must not raise a serde duplicate-field error, and the first
    /// non-null alias in priority order supplies the window.
    #[test]
    fn overlapping_usage_aliases_parse_without_a_duplicate_field_error(
        json in (
            alias_field(DESIGN_ALIASES),
            alias_field(ROUTINE_ALIASES),
            alias_field(OAUTH_ALIASES),
            optional_window(),
            optional_window(),
            prop::collection::vec(non_session_limit(), 0..=2),
            (
                prop::sample::select(vec!["unrelated_a", "unrelated_b", "x-2026"]),
                any::<u8>(),
            ),
        )
            .prop_map(
                |(design, routines, oauth, five_hour, seven_day, limits, (extra_key, extra_val))| {
                    let mut map = serde_json::Map::new();
                    if let Some(value) = five_hour {
                        map.insert("five_hour".to_string(), value);
                    }
                    if let Some(value) = seven_day {
                        map.insert("seven_day".to_string(), value);
                    }
                    map.insert("limits".to_string(), serde_json::Value::Array(limits));
                    for (key, value) in design.into_iter().chain(routines).chain(oauth) {
                        map.insert(key, value);
                    }
                    map.insert(extra_key.to_string(), serde_json::json!(extra_val));
                    serde_json::Value::Object(map).to_string()
                },
            ),
    ) {
        let usage: UsageResponse = serde_json::from_str(&json)
            .expect("overlapping alias keys must not raise a duplicate-field error");
        let document: serde_json::Value =
            serde_json::from_str(&json).expect("generated usage is a JSON value");
        prop_assert_eq!(
            usage.seven_day_design.as_ref().map(|window| window.utilization),
            alias_expected(&document, DESIGN_ALIASES)
        );
        prop_assert_eq!(
            usage.seven_day_routines.as_ref().map(|window| window.utilization),
            alias_expected(&document, ROUTINE_ALIASES)
        );
        prop_assert_eq!(
            usage.seven_day_oauth_apps.as_ref().map(|window| window.utilization),
            alias_expected(&document, OAUTH_ALIASES)
        );
    }
}
