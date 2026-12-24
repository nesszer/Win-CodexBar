use super::super::MiMoProvider;
use super::*;
use crate::core::Provider;
use serde_json::json;

fn issue_sample() -> Value {
    json!({
        "object": "token_plan",
        "plan_code": "lite",
        "period": { "start_at": "2026-11-11 21:05:27", "end_at": "2026-12-11 23:59:59" },
        "quota": { "total_credits": 4_100_000_000_i64, "used_credits": 1_400_000_000_i64, "remaining_credits": 2_700_000_000_i64 },
        "auto_renew": true,
        "claw_enabled": false
    })
}

#[test]
fn issue_sample_maps_to_the_token_plan_credits_meter() {
    let usage = snapshot_from_token_plan(&issue_sample()).unwrap();

    assert!((usage.primary.used_percent - 1.4 / 4.1 * 100.0).abs() < 1e-9);
    assert_eq!(usage.primary.quota_limit, Some(4_100_000_000.0));
    assert_eq!(usage.primary.quota_unit.as_deref(), Some("credits"));
    assert_eq!(
        usage.primary.resets_at,
        Some(Utc.with_ymd_and_hms(2026, 12, 11, 23, 59, 59).unwrap())
    );
    // The sample period is not a whole number of minutes, so no length is invented.
    assert_eq!(usage.primary.window_minutes, None);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("1,400,000,000 / 4,100,000,000 Credits")
    );
    assert!(usage.primary.description_is_detail);
    assert_eq!(usage.login_method.as_deref(), Some("Lite"));
}

#[test]
fn whole_minute_period_sets_the_window_length() {
    let mut body = issue_sample();
    body["period"] = json!({ "start_at": "2026-11-11 00:00:00", "end_at": "2026-12-11 00:00:00" });
    let usage = snapshot_from_token_plan(&body).unwrap();
    assert_eq!(usage.primary.window_minutes, Some(30 * 24 * 60));

    body["period"] = json!({});
    let usage = snapshot_from_token_plan(&body).unwrap();
    assert_eq!(usage.primary.window_minutes, None);
    assert_eq!(usage.primary.resets_at, None);
}

/// Upstream keeps an overage percentage; the shared meter caps it at 100%.
#[test]
fn overage_fills_the_meter() {
    let mut body = issue_sample();
    body["quota"] = json!({ "total_credits": 100, "used_credits": 150, "remaining_credits": 0 });
    let usage = snapshot_from_token_plan(&body).unwrap();
    assert_eq!(usage.primary.used_percent, 100.0);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("150 / 100 Credits")
    );
}

#[test]
fn zero_total_has_no_meter_and_no_quota() {
    let mut body = issue_sample();
    body["quota"] = json!({ "total_credits": 0, "used_credits": 0, "remaining_credits": 0 });
    let usage = snapshot_from_token_plan(&body).unwrap();
    assert!(usage.primary.is_informational);
    assert!(!usage.primary.usage_known);
    assert_eq!(usage.primary.quota_limit, None);
    assert_eq!(usage.login_method, None);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("No token-plan usage")
    );
}

#[test]
fn malformed_or_inconsistent_answers_are_rejected() {
    type Mutation = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Mutation)> = vec![
        ("object", Box::new(|b| b["object"] = json!("balance"))),
        (
            "remaining",
            Box::new(|b| b["quota"]["remaining_credits"] = json!(1)),
        ),
        (
            "string count",
            Box::new(|b| b["quota"]["used_credits"] = json!("1400000000")),
        ),
        (
            "negative",
            Box::new(|b| b["quota"]["used_credits"] = json!(-1)),
        ),
        (
            "fraction",
            Box::new(|b| b["quota"]["used_credits"] = json!(1.5)),
        ),
        (
            "bad date",
            Box::new(|b| b["period"]["end_at"] = json!("2026-02-30 00:00:00")),
        ),
        (
            "iso date",
            Box::new(|b| b["period"]["end_at"] = json!("2026-12-11T23:59:59Z")),
        ),
        (
            "end before start",
            Box::new(|b| b["period"]["end_at"] = json!("2026-11-01 00:00:00")),
        ),
        (
            "no period",
            Box::new(|b| {
                b.as_object_mut().unwrap().remove("period");
            }),
        ),
        (
            "no quota",
            Box::new(|b| {
                b.as_object_mut().unwrap().remove("quota");
            }),
        ),
    ];
    for (name, mutate) in cases {
        let mut body = issue_sample();
        mutate(&mut body);
        let err = snapshot_from_token_plan(&body).expect_err(name);
        assert!(
            err.to_string().contains("unrecognized response"),
            "{name}: {err}"
        );
    }
}

#[test]
fn period_dates_must_use_the_canonical_format() {
    // chrono accepts unpadded month and day fields, so the parse alone is not
    // enough: the date must format back to the exact documented text.
    for end in ["2026-1-01  00:00:00", "2026-01-01T00:00:00"] {
        let mut body = issue_sample();
        body["period"] = json!({ "start_at": "2025-01-01 00:00:00", "end_at": end });
        let err = snapshot_from_token_plan(&body).expect_err(end);
        assert!(
            err.to_string().contains("unrecognized response"),
            "{end}: {err}"
        );
    }
    let mut body = issue_sample();
    body["period"] = json!({ "start_at": "2025-01-01 00:00:00", "end_at": "2026-01-01 00:00:00" });
    let usage = snapshot_from_token_plan(&body).unwrap();
    assert_eq!(
        usage.primary.resets_at,
        Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap())
    );
}

static REGION_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Restores `MIMO_TOKEN_PLAN_REGION` to its value from before the test, on
/// success and on panic. Create it while `REGION_ENV_LOCK` is held.
struct RegionEnvGuard(Option<std::ffi::OsString>);

impl Drop for RegionEnvGuard {
    fn drop(&mut self) {
        // SAFETY: the caller holds REGION_ENV_LOCK for the guard's lifetime.
        unsafe {
            match self.0.take() {
                Some(value) => std::env::set_var(REGION_ENV, value),
                None => std::env::remove_var(REGION_ENV),
            }
        }
    }
}

#[test]
fn default_region_follows_the_env_or_cn() {
    let _guard = REGION_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = RegionEnvGuard(std::env::var_os(REGION_ENV));
    let cases = [
        (None, "cn"),
        (Some("sgp"), "sgp"),
        (Some(" sgp "), "sgp"),
        (Some(" \"SGP\" "), "sgp"),
        (Some(" CN "), "cn"),
        (Some("   "), "cn"),
        (Some("moon"), "cn"),
        (Some(""), "cn"),
    ];
    for (env, expected) in cases {
        // SAFETY: REGION_ENV_LOCK is held, and no other test sets MIMO_TOKEN_PLAN_REGION.
        unsafe {
            match env {
                Some(value) => std::env::set_var(REGION_ENV, value),
                None => std::env::remove_var(REGION_ENV),
            }
        }
        assert_eq!(default_region(), expected, "env {env:?}");
        assert_eq!(resolve_region(None).ok(), Some(expected), "env {env:?}");
        assert_eq!(
            MiMoProvider::new().default_api_region(),
            Some(expected),
            "env {env:?}"
        );
    }
}

#[test]
fn regions_and_statuses_follow_upstream() {
    assert_eq!(resolve_region(Some("sgp")).unwrap(), "sgp");
    assert_eq!(resolve_region(Some(" cn ")).unwrap(), "cn");
    assert!(resolve_region(Some("global")).is_err());
    assert_eq!(
        format!("{}{TOKEN_PLAN_PATH}", regional_origin("sgp")),
        "https://token-plan-sgp.xiaomimimo.com/v1/platform/token_plan"
    );

    assert_eq!(status_error(401).to_string(), KEY_REJECTED);
    assert_eq!(status_error(403).to_string(), KEY_REJECTED);
    assert!(status_error(429).to_string().contains("rate limiting"));
    assert!(status_error(503).to_string().contains("request failed"));
    assert!(status_error(404).to_string().contains("request failed"));
}
