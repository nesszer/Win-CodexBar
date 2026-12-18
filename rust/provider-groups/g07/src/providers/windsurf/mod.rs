//! Windsurf provider implementation.
//!
//! Reads Windsurf's cached plan information from its VS Code-style SQLite
//! state database. On Windows this defaults to
//! `%APPDATA%\Windsurf\User\globalStorage\state.vscdb`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, types::Value as SqlValue};
use serde::Deserialize;
use std::path::PathBuf;

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};

const STATE_KEY: &str = "windsurf.settings.cachedPlanInfo";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedPlanInfo {
    plan_name: Option<String>,
    end_timestamp: Option<i64>,
    usage: Option<WindsurfUsage>,
    quota_usage: Option<QuotaUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindsurfUsage {
    messages: Option<i64>,
    used_messages: Option<i64>,
    remaining_messages: Option<i64>,
    flow_actions: Option<i64>,
    used_flow_actions: Option<i64>,
    remaining_flow_actions: Option<i64>,
    flex_credits: Option<i64>,
    used_flex_credits: Option<i64>,
    remaining_flex_credits: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaUsage {
    daily_remaining_percent: Option<f64>,
    weekly_remaining_percent: Option<f64>,
    daily_reset_at_unix: Option<i64>,
    weekly_reset_at_unix: Option<i64>,
}

#[derive(Default)]
pub struct WindsurfProvider;

impl WindsurfProvider {
    pub fn new() -> Self {
        Self
    }

    fn default_db_path() -> Option<PathBuf> {
        if let Ok(path) = std::env::var("WINDSURF_STATE_DB")
            && !path.trim().is_empty()
        {
            return Some(PathBuf::from(path));
        }
        dirs::data_dir().map(|base| {
            base.join("Windsurf")
                .join("User")
                .join("globalStorage")
                .join("state.vscdb")
        })
    }

    fn read_cached_plan(db_path: PathBuf) -> Result<CachedPlanInfo, ProviderError> {
        if !db_path.exists() {
            return Err(ProviderError::NotInstalled(format!(
                "Windsurf database not found at {}. Open Windsurf and sign in first.",
                db_path.display()
            )));
        }

        let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| ProviderError::Other(format!("Failed to open Windsurf database: {e}")))?;
        conn.busy_timeout(std::time::Duration::from_millis(250))
            .map_err(|e| {
                ProviderError::Other(format!("Failed to configure SQLite timeout: {e}"))
            })?;

        let value: SqlValue = conn
            .query_row(
                "SELECT value FROM ItemTable WHERE key = ?1 LIMIT 1",
                [STATE_KEY],
                |row| row.get(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => ProviderError::AuthRequired,
                other => {
                    ProviderError::Other(format!("Failed to read Windsurf plan cache: {other}"))
                }
            })?;

        let json_text = decode_json_value(value).ok_or_else(|| {
            ProviderError::Parse("Windsurf plan cache is not valid UTF-8/UTF-16 JSON".to_string())
        })?;

        serde_json::from_str::<CachedPlanInfo>(&json_text)
            .map_err(|e| ProviderError::Parse(format!("Failed to parse Windsurf plan cache: {e}")))
    }

    fn snapshot_from_plan(plan: CachedPlanInfo) -> UsageSnapshot {
        let mut primary = None;
        let mut secondary = None;

        if let Some(quota) = plan.quota_usage {
            primary = quota_window(quota.daily_remaining_percent, quota.daily_reset_at_unix);
            secondary = quota_window(quota.weekly_remaining_percent, quota.weekly_reset_at_unix);
        }

        if let Some(usage) = plan.usage {
            if primary.is_none() {
                primary = usage_window(
                    usage.used_messages,
                    usage.remaining_messages,
                    usage.messages,
                    "messages",
                );
            }
            if secondary.is_none() {
                secondary = usage_window(
                    usage.used_flow_actions,
                    usage.remaining_flow_actions,
                    usage.flow_actions,
                    "flow actions",
                );
            }
            if let Some(flex) = usage_window(
                usage.used_flex_credits,
                usage.remaining_flex_credits,
                usage.flex_credits,
                "flex credits",
            ) {
                let had_primary = primary.is_some();
                let mut snapshot = UsageSnapshot::new(primary.unwrap_or_else(|| flex.clone()));
                if let Some(secondary) = secondary {
                    snapshot = snapshot.with_secondary(secondary);
                }
                if had_primary {
                    snapshot = snapshot.with_extra_rate_window("flex", "Flex Credits", flex);
                }
                return with_identity(snapshot, plan.plan_name, plan.end_timestamp);
            }
        }

        let mut snapshot = UsageSnapshot::new(primary.unwrap_or_else(|| {
            let mut window = RateWindow::new(0.0);
            window.reset_description = Some("No cached Windsurf quota details".to_string());
            window
        }));
        if let Some(secondary) = secondary {
            snapshot = snapshot.with_secondary(secondary);
        }
        with_identity(snapshot, plan.plan_name, plan.end_timestamp)
    }
}

#[async_trait]
impl Provider for WindsurfProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Windsurf
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Cli => {
                let path = Self::default_db_path().ok_or_else(|| {
                    ProviderError::NotInstalled(
                        "Could not resolve Windsurf application data path.".to_string(),
                    )
                })?;
                let plan = Self::read_cached_plan(path)?;
                Ok(ProviderFetchResult::new(
                    Self::snapshot_from_plan(plan),
                    "local cache",
                ))
            }
            SourceMode::OAuth | SourceMode::Web => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Cli]
    }
}

fn decode_json_value(value: SqlValue) -> Option<String> {
    match value {
        SqlValue::Text(text) => valid_json_text(&text),
        SqlValue::Blob(bytes) => decode_json_blob(&bytes),
        _ => None,
    }
}

fn decode_json_blob(value: &[u8]) -> Option<String> {
    if let Ok(text) = std::str::from_utf8(value)
        && let Some(json) = valid_json_text(text)
    {
        return Some(json);
    }

    if value.len().is_multiple_of(2) {
        let utf16: Vec<u16> = value
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        if let Ok(text) = String::from_utf16(&utf16)
            && let Some(json) = valid_json_text(&text)
        {
            return Some(json);
        }
    }

    None
}

fn valid_json_text(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(char::from(0)).trim();
    if serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
        return Some(trimmed.to_string());
    }
    None
}

/// Builds one quota window from its own remaining percent and positive reset timestamp.
/// A missing remaining percent counts as exhausted when the window's reset is known, so an
/// exhausted quota keeps its reset row. Neither field means the window is absent.
fn quota_window(remaining: Option<f64>, reset_unix: Option<i64>) -> Option<RateWindow> {
    let resets_at = reset_unix
        .filter(|ts| *ts > 0)
        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0));
    if remaining.is_none() && resets_at.is_none() {
        return None;
    }
    // Reset countdowns are localized at render time; keep cached snapshots language-neutral.
    Some(RateWindow::with_details(
        (100.0 - remaining.unwrap_or(0.0)).clamp(0.0, 100.0),
        None,
        resets_at,
        None,
    ))
}

fn usage_window(
    raw_used: Option<i64>,
    raw_remaining: Option<i64>,
    raw_total: Option<i64>,
    unit: &str,
) -> Option<RateWindow> {
    let total = raw_total?;
    if total <= 0 {
        return None;
    }
    let used = raw_used.or_else(|| raw_remaining.map(|remaining| total - remaining))?;
    let clamped_used = used.clamp(0, total);
    let percent = clamped_used as f64 / total as f64 * 100.0;
    let mut window = RateWindow::new(percent);
    window.reset_description = Some(format!("{clamped_used} / {total} {unit}"));
    Some(window)
}

fn with_identity(
    mut snapshot: UsageSnapshot,
    plan_name: Option<String>,
    end_timestamp: Option<i64>,
) -> UsageSnapshot {
    if let Some(plan) = plan_name.filter(|v| !v.trim().is_empty()) {
        snapshot = snapshot.with_login_method(plan);
    }
    if let Some(end) = end_timestamp.and_then(DateTime::<Utc>::from_timestamp_millis) {
        snapshot = snapshot.with_organization(format!("Expires {}", end.format("%Y-%m-%d")));
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_snapshot_from_quota_usage() {
        let snapshot = WindsurfProvider::snapshot_from_plan(CachedPlanInfo {
            plan_name: Some("Pro".into()),
            end_timestamp: Some(1_800_000_000_000),
            usage: None,
            quota_usage: Some(QuotaUsage {
                daily_remaining_percent: Some(80.0),
                weekly_remaining_percent: Some(25.0),
                daily_reset_at_unix: None,
                weekly_reset_at_unix: None,
            }),
        });

        assert_eq!(snapshot.primary.used_percent, 20.0);
        assert_eq!(
            snapshot.secondary.as_ref().map(|w| w.used_percent),
            Some(75.0)
        );
        assert_eq!(snapshot.login_method.as_deref(), Some("Pro"));
    }

    #[test]
    fn exhausted_quota_keeps_reset_when_percent_is_omitted() {
        let future = Utc::now() + chrono::Duration::hours(4);
        let snapshot = WindsurfProvider::snapshot_from_plan(CachedPlanInfo {
            plan_name: None,
            end_timestamp: None,
            usage: None,
            quota_usage: Some(QuotaUsage {
                daily_remaining_percent: None,
                weekly_remaining_percent: None,
                daily_reset_at_unix: Some(future.timestamp()),
                weekly_reset_at_unix: Some(future.timestamp() + 86_400),
            }),
        });

        assert_eq!(snapshot.primary.used_percent, 100.0);
        assert_eq!(
            snapshot.primary.resets_at.map(|t| t.timestamp()),
            Some(future.timestamp())
        );
        assert_eq!(
            snapshot.secondary.as_ref().map(|w| w.used_percent),
            Some(100.0)
        );
        assert!(
            snapshot
                .secondary
                .as_ref()
                .and_then(|w| w.resets_at)
                .is_some()
        );
    }

    #[test]
    fn quota_window_is_omitted_without_percent_or_positive_reset() {
        assert!(quota_window(None, None).is_none());
        assert!(quota_window(None, Some(0)).is_none());
    }

    #[test]
    fn decodes_utf16_state_value() {
        let json = r#"{"planName":"Free"}"#;
        let bytes: Vec<u8> = json.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();

        assert_eq!(decode_json_blob(&bytes).as_deref(), Some(json));
    }

    #[test]
    fn decodes_sql_text_state_value() {
        let json = r#"{"planName":"Teams"}"#;

        assert_eq!(
            decode_json_value(SqlValue::Text(json.to_string())).as_deref(),
            Some(json)
        );
    }

    #[test]
    fn quota_window_with_resets_at_has_no_pre_localized_description() {
        let future = Utc::now() + chrono::Duration::hours(4);
        let window = quota_window(Some(80.0), Some(future.timestamp())).unwrap();

        assert!(window.resets_at.is_some());
        assert!(
            window.reset_description.is_none(),
            "reset_description should be None when resets_at is present, got {:?}",
            window.reset_description
        );
    }

    #[test]
    fn usage_window_keeps_raw_unit_description() {
        let window = usage_window(Some(5), Some(5), Some(10), "messages").unwrap();

        assert_eq!(window.reset_description.as_deref(), Some("5 / 10 messages"));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::sample::select;

    /// Remaining-percent inputs: absent, boundary/special floats, ordinary
    /// percentages and arbitrary bit patterns (NaN, infinities, subnormals).
    fn remaining_percent() -> impl Strategy<Value = Option<f64>> {
        prop_oneof![
            1 => Just(None),
            2 => select(vec![
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::MAX,
                f64::MIN,
                f64::MIN_POSITIVE,
                -0.0,
                0.0,
                50.0,
                100.0,
                101.0,
                -1.0,
                1e300,
                -1e300,
            ])
            .prop_map(Some),
            4 => (-2_000_000i64..=2_000_000i64).prop_map(|v| Some(v as f64 / 16.0)),
            2 => any::<u64>().prop_map(|bits| Some(f64::from_bits(bits))),
        ]
    }

    /// Reset timestamps: absent, in-range unix seconds (the `resets_at` path),
    /// arbitrary i64 values and boundary probes around chrono's range.
    fn reset_unix() -> impl Strategy<Value = Option<i64>> {
        prop_oneof![
            1 => Just(None),
            5 => (1i64..=8_200_000_000_000i64).prop_map(Some),
            2 => any::<i64>().prop_map(Some),
            1 => select(vec![
                0i64,
                -1,
                -8_200_000_000_000,
                8_200_000_000_001,
                8_300_000_000_000,
                i64::MAX,
                i64::MIN,
                253_402_300_799,
                253_402_300_800,
            ])
            .prop_map(Some),
        ]
    }

    /// The snapshot-facing contract for `100 - remaining`, clamped to a
    /// finite percent: non-finite results collapse to 0.
    fn spec_used_percent(remaining: Option<f64>) -> f64 {
        let raw = (100.0 - remaining.unwrap_or(0.0)).clamp(0.0, 100.0);
        if raw.is_finite() { raw } else { 0.0 }
    }

    proptest! {
        /// B264 (0.41.1): cached provider snapshots stay language-neutral, so
        /// a quota window carries `resets_at` but never a pre-localized
        /// `reset_description`, and its used percent stays in 0..=100.
        #[test]
        fn quota_window_never_bakes_a_reset_description(
            remaining in remaining_percent(),
            reset_unix in reset_unix(),
        ) {
            let expected_resets_at = reset_unix
                .filter(|ts| *ts > 0)
                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0));
            let Some(window) = quota_window(remaining, reset_unix) else {
                prop_assert!(expected_resets_at.is_none() && remaining.is_none());
                return Ok(());
            };
            prop_assert_eq!(window.used_percent, spec_used_percent(remaining));
            prop_assert!(
                window.used_percent.is_finite()
                    && (0.0..=100.0).contains(&window.used_percent),
                "used_percent {} outside 0..=100",
                window.used_percent
            );
            prop_assert_eq!(window.resets_at, expected_resets_at);
            prop_assert!(
                window.reset_description.is_none(),
                "reset_description baked into snapshot: {:?}",
                window.reset_description
            );
        }
    }
}
