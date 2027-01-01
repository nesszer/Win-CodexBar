use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::FakeCookieStore;

#[test]
fn missing_bailian_cli_is_local_runtime_offline() {
    let provider = AlibabaTokenPlanProvider::new();
    let error = ProviderError::NotInstalled(
        "Bailian CLI 'bl' is not installed or not on PATH.".to_string(),
    );
    assert_eq!(
        provider.error_state_kind(&error),
        crate::core::ProviderStateKind::LocalRuntimeOffline
    );
}
#[test]
fn parses_token_plan_instance_payload() {
    let payload = serde_json::json!({
        "data": {
            "tokenPlanInstanceInfo": {
                "commodityName": "Token Plan Pro",
                "quotaInfo": {
                    "usedQuota": "1250",
                    "totalQuota": "5000"
                },
                "nextRefreshTime": 1780763009000_i64
            }
        }
    });
    let snapshot =
        AlibabaTokenPlanProvider::parse_usage_snapshot(payload.to_string().as_bytes()).unwrap();
    assert_eq!(snapshot.plan_name.as_deref(), Some("Token Plan Pro"));
    assert_eq!(snapshot.used_quota, Some(1250.0));
    assert_eq!(snapshot.total_quota, Some(5000.0));

    let usage = AlibabaTokenPlanProvider::snapshot_to_usage(snapshot).unwrap();
    assert_eq!(usage.primary.used_percent, 25.0);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("1,250 / 5,000 credits used")
    );
    assert_eq!(usage.login_method.as_deref(), Some("Token Plan Pro"));
}

#[test]
fn expands_nested_string_payloads_and_uses_remaining_quota() {
    let nested = serde_json::json!({
        "successResponse": serde_json::json!({
            "instances": [
                {"status": "EXPIRED", "quota": 1000, "remaining": 1000},
                {"status": "ACTIVE", "packageName": "Team", "quota": 1000, "remaining": 250}
            ]
        }).to_string()
    });
    let snapshot =
        AlibabaTokenPlanProvider::parse_usage_snapshot(nested.to_string().as_bytes()).unwrap();
    assert_eq!(snapshot.plan_name.as_deref(), Some("Team"));
    assert_eq!(
        used_percent(
            snapshot.used_quota,
            snapshot.total_quota,
            snapshot.remaining_quota
        ),
        Some(75.0)
    );
}

#[test]
fn parses_new_subscription_summary_payload() {
    let payload = serde_json::json!({
        "success": true,
        "Data": {
            "ProductName": "Token Plan Team",
            "TotalValue": "1000000",
            "TotalSurplusValue": "250000",
            "NearestExpireDate": "2026-06-30"
        }
    });
    let snapshot =
        AlibabaTokenPlanProvider::parse_usage_snapshot(payload.to_string().as_bytes()).unwrap();
    assert_eq!(snapshot.plan_name.as_deref(), Some("Token Plan Team"));
    assert_eq!(snapshot.total_quota, Some(1_000_000.0));
    assert_eq!(snapshot.remaining_quota, Some(250_000.0));
    assert_eq!(
        used_percent(
            snapshot.used_quota,
            snapshot.total_quota,
            snapshot.remaining_quota
        ),
        Some(75.0)
    );
    assert!(snapshot.resets_at.is_some());
}

#[test]
fn extracts_sec_token_from_html_or_cookie() {
    assert_eq!(
        extract_sec_token(r#"<script>{"secToken":"abc123"}</script>"#).as_deref(),
        Some("abc123")
    );
    assert_eq!(
        extract_sec_token(
            r#"<script>window.ALIYUN_CONSOLE_CONFIG = { SEC_TOKEN: "upper123" };</script>"#
        )
        .as_deref(),
        Some("upper123")
    );
    assert_eq!(
        cookie_value("sec_token", "foo=bar; sec_token=xyz"),
        Some("xyz".to_string())
    );
}

#[test]
fn sec_token_shell_referer_uses_same_origin_root() {
    assert_eq!(
        dashboard_referer(Region::CnPersonal),
        "https://bailian.console.aliyun.com/"
    );
    assert_eq!(
        dashboard_referer(Region::IntlPersonal),
        "https://modelstudio.console.alibabacloud.com/"
    );
}

#[test]
fn default_region_cn_team_urls_match_legacy() {
    let region = Region::Cn;
    assert_eq!(
        AlibabaTokenPlanProvider::team_quota_url(region),
        "https://bailian.console.aliyun.com/data/api.json?action=GetSubscriptionSummary&product=BssOpenAPI-V3&_tag="
    );
    assert_eq!(
        AlibabaTokenPlanProvider::team_request_params(region),
        serde_json::json!({"ProductCode": "sfm_tokenplanteams_dp_cn"}).to_string()
    );
    assert_eq!(region.current_region_id(), "cn-beijing");
}

fn resolve_session(
    store: &FakeCookieStore,
    region: Region,
) -> Result<SessionHeaders, ProviderError> {
    browser_cookie_headers_for_region(store, region)
}

#[test]
fn owns_browser_cookie_resolution_is_true() {
    assert!(AlibabaTokenPlanProvider::new().owns_browser_cookie_resolution());
}

#[test]
fn china_session_accepts_only_the_aliyun_family() {
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "aliyun.com",
        &[
            (".aliyun.com", "login_aliyunid_ticket", "synthetic-ticket"),
            (".aliyun.com", "login_current_pk", "synthetic-pk"),
            (
                ".alibabacloud.com",
                "login_aliyunid_ticket",
                "foreign-ticket",
            ),
        ],
    );
    for region in [Region::Cn, Region::CnPersonal] {
        let (api, dashboard) = resolve_session(&store, region).expect("china session");
        assert!(
            api.contains("login_aliyunid_ticket=synthetic-ticket"),
            "{region:?}"
        );
        assert!(api.contains("login_current_pk=synthetic-pk"), "{region:?}");
        assert!(!api.contains("foreign-ticket"), "{region:?}");
        assert!(
            dashboard.contains("login_aliyunid_ticket=synthetic-ticket"),
            "{region:?}"
        );
    }
}

#[test]
fn international_session_accepts_only_the_alibabacloud_family() {
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "alibabacloud.com",
        &[
            (".alibabacloud.com", "login_aliyunid_ticket", "intl-ticket"),
            (".alibabacloud.com", "login_aliyunid", "intl-id"),
            (".aliyun.com", "login_current_pk", "cn-pk"),
        ],
    );
    for region in [Region::Intl, Region::IntlPersonal] {
        let (api, dashboard) = resolve_session(&store, region).expect("intl session");
        assert!(
            api.contains("login_aliyunid_ticket=intl-ticket"),
            "{region:?}"
        );
        assert!(!api.contains("cn-pk"), "{region:?}");
        assert!(
            dashboard.contains("login_aliyunid_ticket=intl-ticket"),
            "{region:?}"
        );
    }
}

#[test]
fn lookalike_domains_yield_no_session() {
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "aliyun.com",
        &[
            (
                ".evilaliyun.com",
                "login_aliyunid_ticket",
                "lookalike-ticket",
            ),
            (".evilaliyun.com", "login_current_pk", "lookalike-pk"),
        ],
    );
    assert!(resolve_session(&store, Region::Cn).is_err());
    assert!(resolve_session(&store, Region::CnPersonal).is_err());
}

#[test]
fn profile_without_gateway_session_is_skipped_for_the_next_profile() {
    let store = FakeCookieStore::default()
        .host_cookies(
            BrowserType::Chrome,
            "aliyun.com",
            &[(
                ".alibabacloud.com",
                "login_aliyunid_ticket",
                "wrong-gateway-ticket",
            )],
        )
        .host_cookies(
            BrowserType::Edge,
            "aliyun.com",
            &[
                (".aliyun.com", "login_aliyunid_ticket", "synthetic-ticket"),
                (".aliyun.com", "login_current_pk", "synthetic-pk"),
            ],
        );
    let (api, _) = resolve_session(&store, Region::Cn).expect("second profile");
    assert!(api.contains("login_aliyunid_ticket=synthetic-ticket"));
    assert!(!api.contains("wrong-gateway-ticket"));
}

#[test]
fn requires_login_matches_string_markers_under_login_keys() {
    let keys = [
        "errorCode",
        "Code",
        "code",
        "status",
        "statusCode",
        "errorMsg",
        "Message",
        "message",
        "msg",
        "statusMessage",
        "status_msg",
    ];
    for key in keys {
        let body = serde_json::json!({ key: "ConsoleNeedLogin" }).to_string();
        let err = AlibabaTokenPlanProvider::parse_usage_snapshot(body.as_bytes()).unwrap_err();
        assert!(
            matches!(err, ProviderError::AuthRequired),
            "key {key} should require login"
        );
    }

    let markers = [
        "login",
        "log in",
        "tokenerror",
        "sessionexpired",
        "request has expired",
        "refresh page",
        "请求已经过期",
    ];
    for marker in markers {
        let body = serde_json::json!({ "message": marker }).to_string();
        let err = AlibabaTokenPlanProvider::parse_usage_snapshot(body.as_bytes()).unwrap_err();
        assert!(
            matches!(err, ProviderError::AuthRequired),
            "marker {marker} should require login"
        );
    }
}

#[test]
fn requires_login_finds_nested_gateway_error_code() {
    let err = AlibabaTokenPlanProvider::parse_usage_snapshot(
        br#"{"statusCode":500,"data":{"success":false,"errorCode":"BailianGateway.Login.NotLogined"}}"#,
    )
    .unwrap_err();
    assert!(matches!(err, ProviderError::AuthRequired));
}

#[test]
fn login_html_detection_requires_html_and_login_marker() {
    let err =
        AlibabaTokenPlanProvider::parse_usage_snapshot(b"<html>Bad gateway</html>").unwrap_err();
    assert!(matches!(err, ProviderError::Parse(_)));

    let err = AlibabaTokenPlanProvider::parse_usage_snapshot(
        b"<!DOCTYPE html><html><title>Alibaba Cloud Sign In</title></html>",
    )
    .unwrap_err();
    assert!(matches!(err, ProviderError::AuthRequired));
}

#[test]
fn every_message_key_tells_a_sign_out_from_a_login_outage() {
    for key in ["message", "errorMessage"] {
        for status in [
            serde_json::json!({ "statusCode": 500 }),
            serde_json::json!({ "success": false }),
        ] {
            let parse = |text: &str| {
                let mut body = status.clone();
                body[key] = text.into();
                AlibabaTokenPlanProvider::parse_usage_snapshot(body.to_string().as_bytes())
                    .unwrap_err()
            };
            let outage = parse("login backend unavailable");
            assert!(
                matches!(outage, ProviderError::Other(_)),
                "{key}: {outage:?}"
            );
            for text in ["login expired", "Please log in", "NeedLogin"] {
                let error = parse(text);
                assert!(
                    matches!(error, ProviderError::AuthRequired),
                    "{key} {text}: {error:?}"
                );
            }
        }
    }
}

#[test]
fn malformed_saved_cookie_fails_closed_instead_of_using_another_login() {
    let env = |_name: &str| Some("login=other".to_string());
    let region = Region::default();
    for raw in ["\"\"", "Cookie:", "junk"] {
        let ctx = FetchContext {
            manual_cookie_header: Some(raw.to_string()),
            ..Default::default()
        };
        assert!(
            matches!(
                AlibabaTokenPlanProvider::resolve_cookie_headers(&ctx, region, &env),
                Err(ProviderError::NoCookies)
            ),
            "{raw:?}"
        );
    }
    for ctx in [
        FetchContext::default(),
        FetchContext {
            manual_cookie_header: Some("   ".to_string()),
            ..Default::default()
        },
        FetchContext {
            manual_cookie_header: Some("\"\"".to_string()),
            automatic_cookie_source: true,
            ..Default::default()
        },
    ] {
        assert_eq!(
            AlibabaTokenPlanProvider::resolve_cookie_headers(&ctx, region, &env).unwrap(),
            ("login=other".to_string(), "login=other".to_string())
        );
    }
    let saved = FetchContext {
        manual_cookie_header: Some("a=b".to_string()),
        ..Default::default()
    };
    assert_eq!(
        AlibabaTokenPlanProvider::resolve_cookie_headers(&saved, region, &env).unwrap(),
        ("a=b".to_string(), "a=b".to_string())
    );
}
