//! OpenCode Go local usage reader (SQLite).
//!
//! Mirrors upstream `OpenCodeGoLocalUsageReader`: sums `opencode-go` assistant
//! message / step-finish costs from the local OpenCode database and maps them
//! onto session ($12 / 5h), weekly ($30), and monthly ($60) windows.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone, Timelike, Utc};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::tokens::{RowTokens, TokenSums};
use crate::core::{ProviderError, ProviderFetchResult};
use crate::cost_scanner::CostSummary;
use scan_cache::ScanCache;

const FIVE_HOURS_MS: i64 = 5 * 60 * 60 * 1000;
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const SESSION_LIMIT_USD: f64 = 12.0;
const WEEKLY_LIMIT_USD: f64 = 30.0;
const MONTHLY_LIMIT_USD: f64 = 60.0;
const PROVIDER_ID: &str = "opencode-go";

/// Which OpenCode provider's rows a scan selects. Each source keeps its own
/// scan cache, so the two row sets never replace each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowSource {
    /// `opencode-go` usage for the OpenCode Go provider.
    OpenCodeGo,
    /// OpenAI-backed assistant turns for the opt-in Codex cost history (upstream #4786).
    OpenAi,
}

impl RowSource {
    fn provider_id(self) -> &'static str {
        match self {
            Self::OpenCodeGo => PROVIDER_ID,
            Self::OpenAi => "openai",
        }
    }

    /// v2 `session_message` types that carry a billed request. Upstream's
    /// OpenAI importer counts assistant turns only; OpenCode Go also counts
    /// compaction summaries, which carry the request cost.
    fn v2_types(self) -> &'static str {
        match self {
            Self::OpenCodeGo => "'assistant', 'compaction'",
            Self::OpenAi => "'assistant'",
        }
    }

    /// Fill the `{provider}` and `{v2_types}` placeholders of the usage SQL.
    /// Both values are fixed literals, never user input.
    fn usage_sql(self, template: &str) -> String {
        template
            .replace("{provider}", self.provider_id())
            .replace("{v2_types}", self.v2_types())
    }
}

/// Legacy `message` rows. Every legacy arm yields `(createdMs, cost, requestCount, modelID, tokens,
/// messageID)` so the v2 arm can anti-join against them by message id.
const MESSAGE_USAGE_SQL: &str = r#"
SELECT
  CAST(COALESCE(json_extract(data, '$.time.created'), time_created) AS INTEGER) AS createdMs,
  CAST(json_extract(data, '$.cost') AS REAL) AS cost,
  1 AS requestCount,
  COALESCE(json_extract(data, '$.modelID'), '') AS modelID,
  CASE WHEN json_type(data, '$.tokens') = 'object'
    THEN json_extract(data, '$.tokens') END AS tokens,
  id AS messageID
FROM message
WHERE json_valid(data)
  AND json_extract(data, '$.providerID') = '{provider}'
  AND json_extract(data, '$.role') = 'assistant'
  AND json_type(data, '$.cost') IN ('integer', 'real')
"#;

/// Legacy placeholder for databases that have no `message` table (v2-only installs).
const NO_LEGACY_USAGE_SQL: &str = r#"
SELECT NULL AS createdMs, NULL AS cost, NULL AS requestCount, NULL AS modelID, NULL AS tokens,
  NULL AS messageID
WHERE 0
"#;

const MESSAGE_AND_PART_USAGE_SQL: &str = r#"
WITH provider_messages AS (
  SELECT
    id AS messageID,
    CAST(COALESCE(json_extract(data, '$.time.created'), time_created) AS INTEGER) AS createdMs,
    CAST(json_extract(data, '$.cost') AS REAL) AS cost,
    json_type(data, '$.cost') IN ('integer', 'real') AS hasCost,
    COALESCE(json_extract(data, '$.modelID'), '') AS modelID,
    CASE WHEN json_type(data, '$.tokens') = 'object'
      THEN json_extract(data, '$.tokens') END AS tokens
  FROM message
  WHERE json_valid(data)
    AND json_extract(data, '$.providerID') = '{provider}'
    AND json_extract(data, '$.role') = 'assistant'
), provider_parts AS NOT MATERIALIZED (
  SELECT
    CAST(COALESCE(json_extract(p.data, '$.time.created'), p.time_created, m.createdMs) AS INTEGER)
      AS createdMs,
    CAST(json_extract(p.data, '$.cost') AS REAL) AS cost,
    1 AS requestCount,
    m.modelID AS modelID,
    CASE WHEN json_type(p.data, '$.tokens') = 'object'
      THEN json_extract(p.data, '$.tokens') END AS tokens,
    m.messageID AS messageID
  FROM part p
  JOIN provider_messages m ON m.messageID = p.message_id
  WHERE json_valid(p.data)
    AND json_extract(p.data, '$.type') = 'step-finish'
    AND json_type(p.data, '$.cost') IN ('integer', 'real')
)
SELECT createdMs, cost, requestCount, modelID, tokens, messageID FROM provider_parts
UNION ALL
SELECT createdMs, cost, 1 AS requestCount, modelID, tokens, messageID
FROM provider_messages m
WHERE hasCost
  AND NOT EXISTS (SELECT 1 FROM provider_parts p WHERE p.messageID = m.messageID)
"#;

/// OpenCode v2 writes new turns to `session_message` and copies older turns there under the same ids.
/// A v2 row is skipped only when a usable legacy copy exists (positive timestamp, finite non-negative
/// cost), so a malformed legacy copy cannot hide a valid v2 request. Compaction summaries carry the
/// request cost too, so they count as well.
const SESSION_MESSAGE_USAGE_SQL: &str = r#"
UNION ALL
SELECT
  CAST(COALESCE(json_extract(s.data, '$.time.created'), s.time_created) AS INTEGER) AS createdMs,
  CAST(json_extract(s.data, '$.cost') AS REAL) AS cost,
  1 AS requestCount,
  COALESCE(json_extract(s.data, '$.model.id'), '') AS modelID,
  CASE WHEN json_type(s.data, '$.tokens') = 'object'
    THEN json_extract(s.data, '$.tokens') END AS tokens,
  s.id AS messageID
FROM session_message s
WHERE s.type IN ({v2_types})
  AND json_valid(s.data)
  AND json_extract(s.data, '$.model.providerID') = '{provider}'
  AND json_type(s.data, '$.cost') IN ('integer', 'real')
  AND NOT EXISTS (
    SELECT 1 FROM legacy_usage m
    WHERE m.messageID = s.id
      AND m.createdMs > 0
      AND m.cost BETWEEN 0 AND 1.7976931348623157e308
  )
"#;

#[derive(Debug, Clone)]
pub(crate) struct UsageRow {
    created_ms: i64,
    cost: f64,
    /// One provider invocation per step-finish part; message-only databases fall back to one.
    request_count: u32,
    /// The underlying model behind the `opencode-go` Zen proxy; empty when unattributed.
    model: String,
    /// Recorded token counts; `None` when absent or unusable (never zero).
    tokens: Option<RowTokens>,
}

#[derive(Debug, Clone)]
pub struct LocalUsageSnapshot {
    pub rolling_usage_percent: f64,
    pub weekly_usage_percent: f64,
    pub monthly_usage_percent: f64,
    pub rolling_reset_in_sec: i64,
    pub weekly_reset_in_sec: i64,
    pub monthly_reset_in_sec: i64,
}

impl LocalUsageSnapshot {
    pub fn to_fetch_result(&self) -> ProviderFetchResult {
        let now = Utc::now();
        let at = |percent: f64, reset: i64| (percent, now + Duration::seconds(reset));
        let snap = super::go_snapshot(
            at(self.rolling_usage_percent, self.rolling_reset_in_sec),
            Some(at(self.weekly_usage_percent, self.weekly_reset_in_sec)),
            Some(at(self.monthly_usage_percent, self.monthly_reset_in_sec)),
        );
        // Upstream 0.51 (#2982): local SQLite quota reconstruction is useful
        // but it is not server-confirmed authority. Keep that distinction in
        // the data contract so CLI/React can present it without guessing.
        ProviderFetchResult::new(snap, super::LOCAL_ESTIMATE_SOURCE_LABEL)
            .with_non_authoritative_pace()
            .with_estimated_quota()
    }
}

/// Candidate (auth.json, opencode.db) pairs for local OpenCode installs.
pub fn candidate_paths() -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();

    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let base = PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("opencode");
        out.push((base.join("auth.json"), base.join("opencode.db")));
    }

    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local).join("opencode");
        out.push((base.join("auth.json"), base.join("opencode.db")));
    }

    if let Some(home) = dirs::home_dir() {
        let base = home.join(".local").join("share").join("opencode");
        let pair = (base.join("auth.json"), base.join("opencode.db"));
        if !out.iter().any(|existing| existing.1 == pair.1) {
            out.push(pair);
        }
    }

    out
}

pub fn fetch_local_usage(now: DateTime<Utc>) -> Result<LocalUsageSnapshot, ProviderError> {
    let mut last_err: Option<ProviderError> = None;
    for (auth, db) in candidate_paths() {
        match fetch_from_paths_with_cache(&auth, &db, now, ScanCache::shared()) {
            Ok(snap) => return Ok(snap),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(not_detected))
}

/// Explicit-path reads (tests, diagnostics) get a private cache so they never
/// observe or populate the process-wide scan cache.
pub fn fetch_from_paths(
    auth_path: &Path,
    db_path: &Path,
    now: DateTime<Utc>,
) -> Result<LocalUsageSnapshot, ProviderError> {
    fetch_from_paths_with_cache(auth_path, db_path, now, &ScanCache::new())
}

fn fetch_from_paths_with_cache(
    auth_path: &Path,
    db_path: &Path,
    now: DateTime<Utc>,
    cache: &ScanCache,
) -> Result<LocalUsageSnapshot, ProviderError> {
    let has_auth = has_auth_key(auth_path);
    if !db_path.exists() {
        return Err(if has_auth {
            ProviderError::Other(
                "OpenCode Go local usage history is unavailable: database not found".into(),
            )
        } else {
            not_detected()
        });
    }

    let rows = cache.read(db_path, || read_rows(db_path, RowSource::OpenCodeGo))?;
    if !has_auth && rows.is_empty() {
        return Err(not_detected());
    }
    if rows.is_empty() {
        return Err(ProviderError::Other(
            "OpenCode Go local usage history is unavailable: no local usage rows".into(),
        ));
    }

    Ok(snapshot_from_rows(&rows, now))
}

fn not_detected() -> ProviderError {
    ProviderError::NotInstalled(
        "OpenCode Go not detected. Log in with OpenCode Go or use it locally first.".into(),
    )
}

fn sqlite_err(e: rusqlite::Error) -> ProviderError {
    ProviderError::Other(format!("SQLite error reading OpenCode Go usage: {e}"))
}

fn has_auth_key(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    value
        .get(PROVIDER_ID)
        .and_then(|entry| entry.get("key"))
        .and_then(|key| key.as_str())
        .is_some_and(|key| !key.trim().is_empty())
}

fn read_rows(db_path: &Path, source: RowSource) -> Result<Vec<UsageRow>, ProviderError> {
    let conn = open_readonly_connection(db_path)?;
    conn.busy_timeout(std::time::Duration::from_millis(250))
        .map_err(sqlite_err)?;

    let has_messages = has_table(&conn, "message");
    let has_v2 = has_table(&conn, "session_message");
    if !has_messages && !has_v2 {
        return Err(ProviderError::Other(
            "SQLite error reading OpenCode Go usage: no message or session_message table".into(),
        ));
    }
    let legacy_sql = if !has_messages {
        NO_LEGACY_USAGE_SQL
    } else if has_table(&conn, "part") {
        MESSAGE_AND_PART_USAGE_SQL
    } else {
        MESSAGE_USAGE_SQL
    };
    // The legacy arm is a CTE shared by the v2 anti-join. NOT MATERIALIZED lets SQLite inline it
    // rather than keep a second copy of the legacy history.
    let sql = source.usage_sql(&if has_v2 {
        format!(
            "WITH legacy_usage AS NOT MATERIALIZED ({legacy_sql})\nSELECT * FROM legacy_usage{SESSION_MESSAGE_USAGE_SQL}"
        )
    } else {
        legacy_sql.to_owned()
    });

    let mut stmt = conn.prepare(&sql).map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(UsageRow {
                created_ms: row.get::<_, i64>(0)?,
                cost: row.get::<_, f64>(1)?,
                // Request counts from the DB are clamped to ≥1 and realistically
                // far below u32::MAX; try_from guards the pathological case.
                request_count: row
                    .get::<_, i64>(2)
                    .map(|n| u32::try_from(n.max(1)).unwrap_or(u32::MAX))
                    .unwrap_or(1),
                model: row.get::<_, String>(3).unwrap_or_default(),
                tokens: row
                    .get::<_, Option<String>>(4)
                    .ok()
                    .flatten()
                    .and_then(|json| RowTokens::parse(&json)),
            })
        })
        .map_err(sqlite_err)?;

    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(sqlite_err)?;
        if row.created_ms > 0 && row.cost.is_finite() && row.cost >= 0.0 {
            out.push(row);
        }
    }
    Ok(out)
}

/// Open a read-only connection without creating `-wal`/`-shm` sidecars for idle
/// WAL-mode databases (upstream #2544).
fn open_readonly_connection(db_path: &Path) -> Result<Connection, ProviderError> {
    crate::core::open_readonly_sqlite_connection(db_path, std::time::Duration::from_millis(250))
        .map_err(sqlite_err)
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

fn snapshot_from_rows(rows: &[UsageRow], now: DateTime<Utc>) -> LocalUsageSnapshot {
    let now_ms = now.timestamp_millis();
    let session_start = now_ms - FIVE_HOURS_MS;
    let week_start_ms = start_of_utc_iso_week_ms(now);
    let week_end_ms = week_start_ms + WEEK_MS;
    let earliest_ms = rows.iter().map(|r| r.created_ms).min();
    let (month_start_ms, month_end_ms) = month_bounds_ms(now, earliest_ms);

    let mut session_cost = 0.0;
    let mut weekly_cost = 0.0;
    let mut monthly_cost = 0.0;
    let mut oldest_session_ms: Option<i64> = None;

    for row in rows {
        if row.created_ms >= session_start && row.created_ms < now_ms {
            session_cost += row.cost;
            oldest_session_ms = Some(match oldest_session_ms {
                Some(prev) => prev.min(row.created_ms),
                None => row.created_ms,
            });
        }
        if row.created_ms >= week_start_ms && row.created_ms < week_end_ms {
            weekly_cost += row.cost;
        }
        if row.created_ms >= month_start_ms && row.created_ms < month_end_ms {
            monthly_cost += row.cost;
        }
    }

    let oldest = oldest_session_ms.unwrap_or(now_ms);
    let rolling_reset_in_sec = ((oldest + FIVE_HOURS_MS - now_ms) / 1000).max(0);

    LocalUsageSnapshot {
        rolling_usage_percent: percent(session_cost, SESSION_LIMIT_USD),
        weekly_usage_percent: percent(weekly_cost, WEEKLY_LIMIT_USD),
        monthly_usage_percent: percent(monthly_cost, MONTHLY_LIMIT_USD),
        rolling_reset_in_sec,
        weekly_reset_in_sec: ((week_end_ms - now_ms) / 1000).max(0),
        monthly_reset_in_sec: ((month_end_ms - now_ms) / 1000).max(0),
    }
}

fn percent(used: f64, limit: f64) -> f64 {
    if !used.is_finite() || limit <= 0.0 {
        return 0.0;
    }
    let value = (used / limit * 100.0).clamp(0.0, 100.0);
    (value * 10.0).round() / 10.0
}

/// Bucket label for rows whose local `modelID` is missing or blank (upstream #2649).
const UNKNOWN_MODEL_NAME: &str = "unknown";

/// One (day, model) cost bucket for the daily per-model breakdown (upstream #2649).
///
/// Mirrors `CostUsageDailyReport.ModelBreakdown` plus the day key, so the shared
/// cost-history chart can render OpenCode Go the same way it renders Codex/Claude
/// without a bespoke chart surface. Entries are sorted by `(day_key, model)`.
#[derive(Debug, Clone, PartialEq)]
pub struct DailyModelCost {
    /// `yyyy-MM-dd` local calendar day (matches Codex/Claude cost-history keying).
    pub day_key: String,
    /// Trimmed model id, or `UNKNOWN_MODEL_NAME` when the row had none.
    pub model: String,
    /// Cost in USD accumulated for this (day, model) bucket.
    pub cost: f64,
    /// Number of provider invocations (step-finish parts, or one per message).
    pub request_count: u32,
    /// Recorded token sums for this bucket; incomplete when any row lacked usable tokens.
    pub tokens: TokenSums,
}

/// Provider-local cost summary reusing the shared `CostSummary` fields the chart
/// already consumes (`total_cost_usd`, `by_model`, `period_start/end`). Built
/// from the same local rows as the daily breakdown so the two surfaces agree.
#[derive(Debug, Clone, Default)]
pub struct ModelCostSummary {
    pub total_cost_usd: f64,
    pub by_model: std::collections::HashMap<String, f64>,
    pub request_count: u32,
    /// Recorded token sums across the window (costs never derive from these).
    pub tokens: TokenSums,
    /// Recorded token sums per trimmed model id, keyed like `by_model`.
    pub by_model_tokens: std::collections::HashMap<String, TokenSums>,
    pub period_start: Option<NaiveDate>,
    pub period_end: Option<NaiveDate>,
}

impl ModelCostSummary {
    /// Shared `CostSummary` view. Token fields carry only what rows recorded and
    /// `unknown_token_rows` counts the rows that had no usable tokens, so the
    /// shared renderers can show those totals as unknown instead of zero.
    pub fn into_cost_summary(self) -> CostSummary {
        let totals = self.tokens.to_model_token_counts().unwrap_or_default();
        let by_model_tokens = self
            .by_model_tokens
            .iter()
            .filter_map(|(model, sums)| {
                sums.to_model_token_counts()
                    .map(|counts| (model.clone(), counts))
            })
            .collect();
        let unknown_token_rows_by_model = self
            .by_model_tokens
            .iter()
            .filter(|(_, sums)| sums.unknown_token_rows() > 0)
            .map(|(model, sums)| (model.clone(), sums.unknown_token_rows()))
            .collect();
        CostSummary {
            total_cost_usd: self.total_cost_usd,
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
            cached_tokens: totals.cached_tokens,
            reasoning_tokens: totals.reasoning_tokens,
            by_model: self.by_model,
            by_model_tokens,
            unknown_token_rows: self.tokens.unknown_token_rows(),
            unknown_token_rows_by_model,
            sessions_count: self.request_count,
            period_start: self.period_start,
            period_end: self.period_end,
            ..CostSummary::default()
        }
    }
}

/// Local calendar-day key (`yyyy-MM-dd`) for a UTC millisecond timestamp,
/// matching how Codex/Claude cost history is keyed.
fn day_key_local(ms: i64) -> Option<String> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.date_naive().format("%Y-%m-%d").to_string())
}

/// Local "today" derived from a UTC instant, so the day window is deterministic
/// under test rather than snapping to wall-clock `Local::now()`.
fn local_today_from_utc(now: DateTime<Utc>) -> NaiveDate {
    Local.from_utc_datetime(&now.naive_utc()).date_naive()
}

/// Local midnight that opens a `days`-long window ending today.
fn window_since_ms(now: DateTime<Utc>, days: u32) -> i64 {
    let clamped = crate::cost_reporting_period::clamp_window_days(days);
    let since = local_today_from_utc(now) - Duration::days(clamped as i64 - 1);
    Local
        .from_local_datetime(&since.and_hms_opt(0, 0, 0).unwrap_or_default())
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

/// Trimmed model id, with blanks bucketed as `UNKNOWN_MODEL_NAME`.
fn model_name(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        UNKNOWN_MODEL_NAME
    } else {
        trimmed
    }
}

/// Group rows into `(day, model)` cost buckets (upstream #2649).
///
/// Rows outside the `[since, now]` window are dropped; model ids are trimmed and
/// blanks collapse to `UNKNOWN_MODEL_NAME`. The result is sorted by
/// `(day_key, model)` for deterministic ordering.
pub fn daily_model_costs(
    rows: &[UsageRow],
    now: DateTime<Utc>,
    history_days: u32,
) -> Vec<DailyModelCost> {
    let since_ms = window_since_ms(now, history_days);
    let now_ms = now.timestamp_millis();

    let mut by_day_model: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, (f64, u32, TokenSums)>,
    > = std::collections::BTreeMap::new();
    for row in rows {
        if row.created_ms < since_ms || row.created_ms > now_ms {
            continue;
        }
        let Some(key) = day_key_local(row.created_ms) else {
            continue;
        };
        let model = model_name(&row.model);
        let entry = by_day_model.entry(key).or_default();
        let bucket = entry.entry(model.to_string()).or_default();
        bucket.0 += row.cost;
        bucket.1 = bucket.1.saturating_add(row.request_count);
        bucket.2.add(row.tokens.as_ref());
    }

    let mut out = Vec::new();
    for (day_key, models) in by_day_model {
        for (model, (cost, request_count, tokens)) in models {
            out.push(DailyModelCost {
                day_key: day_key.clone(),
                model,
                cost,
                request_count,
                tokens,
            });
        }
    }
    out
}

/// Build the provider-local cost summary for the last `days` days.
pub fn model_cost_summary_from_rows(
    rows: &[UsageRow],
    now: DateTime<Utc>,
    days: u32,
) -> ModelCostSummary {
    let since_ms = window_since_ms(now, days);
    let now_ms = now.timestamp_millis();

    let mut total = 0.0;
    let mut request_count = 0u32;
    let mut by_model: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let mut tokens = TokenSums::default();
    let mut by_model_tokens: std::collections::HashMap<String, TokenSums> =
        std::collections::HashMap::new();
    let mut earliest: Option<NaiveDate> = None;
    let mut latest: Option<NaiveDate> = None;
    for row in rows {
        if row.created_ms < since_ms || row.created_ms > now_ms {
            continue;
        }
        total += row.cost;
        request_count = request_count.saturating_add(row.request_count);
        let model = model_name(&row.model);
        *by_model.entry(model.to_string()).or_insert(0.0) += row.cost;
        tokens.add(row.tokens.as_ref());
        by_model_tokens
            .entry(model.to_string())
            .or_default()
            .add(row.tokens.as_ref());
        if let Some(day) = day_key_local(row.created_ms)
            .and_then(|k| NaiveDate::parse_from_str(&k, "%Y-%m-%d").ok())
        {
            earliest = Some(earliest.map(|e| e.min(day)).unwrap_or(day));
            latest = Some(latest.map(|l| l.max(day)).unwrap_or(day));
        }
    }
    ModelCostSummary {
        total_cost_usd: total,
        by_model,
        request_count,
        tokens,
        by_model_tokens,
        period_start: earliest,
        period_end: latest,
    }
}

/// Per-day cost series (`yyyy-MM-dd`, cost USD) for the shared cost-history chart,
/// summed across all models. Reads the first available local OpenCode install.
/// Empty when no install is detected.
pub fn daily_cost_series(now: DateTime<Utc>, history_days: u32) -> Vec<(String, f64)> {
    let Some(rows) = read_available_rows() else {
        return Vec::new();
    };
    let buckets = daily_model_costs(&rows, now, history_days);
    let mut by_day: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for b in &buckets {
        *by_day.entry(b.day_key.clone()).or_insert(0.0) += b.cost;
    }
    by_day.into_iter().collect()
}

/// Per-day token totals for the shared Tokens chart, with the same rule as
/// the window total (input + output + cache read/write). `None` when any row
/// lacked exact input/output counts, because a partial day sum would be
/// reported as exact.
pub fn daily_token_totals(buckets: &[DailyModelCost]) -> Option<Vec<(String, u64)>> {
    let mut by_day: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for b in buckets {
        if b.tokens.unknown_token_rows() > 0 {
            return None;
        }
        let total = b
            .tokens
            .to_model_token_counts()?
            .total_for_provider("opencodego");
        let slot = by_day.entry(b.day_key.clone()).or_insert(0);
        *slot = slot.saturating_add(total);
    }
    Some(by_day.into_iter().collect())
}

/// [`daily_token_totals`] over the first available local OpenCode install.
/// An install that isn't detected is a known empty series; an unreadable
/// database is unknown (`None`).
pub fn daily_token_series(now: DateTime<Utc>, history_days: u32) -> Option<Vec<(String, u64)>> {
    match scan_available_rows() {
        Ok(Some(rows)) => daily_token_totals(&daily_model_costs(&rows, now, history_days)),
        Ok(None) => Some(Vec::new()),
        Err(()) => None,
    }
}

/// Provider-local cost summary for the chart's local-usage panel. `None` when no
/// local OpenCode install is detected.
pub fn model_cost_summary_scan(now: DateTime<Utc>, days: u32) -> Option<ModelCostSummary> {
    let rows = read_available_rows()?;
    Some(model_cost_summary_from_rows(&rows, now, days))
}

/// Read usage rows from the first candidate install that yields any. Returns
/// `None` when no install is reachable (auth+db both absent) rather than
/// propagating `NotInstalled`, since the cost surfaces treat "no data" as empty.
fn read_available_rows() -> Option<Arc<Vec<UsageRow>>> {
    scan_available_rows().ok().flatten()
}

/// [`read_available_rows`] that keeps a failed read apart from an absent
/// install: `Err(())` when a database exists but every read of it failed and
/// no other candidate yielded rows.
fn scan_available_rows() -> Result<Option<Arc<Vec<UsageRow>>>, ()> {
    scan_rows_from(
        candidate_paths(),
        ScanCache::shared(),
        RowSource::OpenCodeGo,
    )
}

/// An OpenCode Go auth key marks an install as present even with no rows; the
/// OpenAI source has no such marker, so an install without OpenAI rows is skipped.
fn scan_rows_from(
    candidates: Vec<(PathBuf, PathBuf)>,
    cache: &ScanCache,
    source: RowSource,
) -> Result<Option<Arc<Vec<UsageRow>>>, ()> {
    let mut read_failed = false;
    for (auth, db) in candidates {
        if !db.exists() {
            continue;
        }
        match cache.read(&db, || read_rows(&db, source)) {
            Ok(rows)
                if !rows.is_empty() || (source == RowSource::OpenCodeGo && has_auth_key(&auth)) =>
            {
                return Ok(Some(rows));
            }
            Ok(_) => continue,
            Err(_) => read_failed = true,
        }
    }
    if read_failed { Err(()) } else { Ok(None) }
}

/// ISO week start (Monday 00:00 UTC), matching upstream calendar settings.
fn start_of_utc_iso_week_ms(now: DateTime<Utc>) -> i64 {
    let date = now.date_naive();
    let days_from_monday = date.weekday().num_days_from_monday() as i64;
    let monday = date - Duration::days(days_from_monday);
    Utc.from_utc_datetime(&monday.and_hms_opt(0, 0, 0).unwrap_or_default())
        .timestamp_millis()
}

fn month_bounds_ms(now: DateTime<Utc>, anchor_ms: Option<i64>) -> (i64, i64) {
    let Some(anchor_ms) = anchor_ms else {
        let start = NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
            .unwrap_or_else(|| now.date_naive())
            .and_hms_opt(0, 0, 0)
            .unwrap_or_default();
        let start_dt = Utc.from_utc_datetime(&start);
        let (end_year, end_month) = next_month(now.year(), now.month());
        let end_dt = Utc
            .with_ymd_and_hms(end_year, end_month, 1, 0, 0, 0)
            .single()
            .unwrap_or(start_dt);
        return (start_dt.timestamp_millis(), end_dt.timestamp_millis());
    };

    let anchor = DateTime::<Utc>::from_timestamp_millis(anchor_ms).unwrap_or(now);
    let mut year = now.year();
    let mut month = now.month();
    let mut start = anchored_month(year, month, &anchor);
    if start > now {
        if month == 1 {
            year -= 1;
            month = 12;
        } else {
            month -= 1;
        }
        start = anchored_month(year, month, &anchor);
    }
    let (end_year, end_month) = next_month(year, month);
    let end = anchored_month(end_year, end_month, &anchor);
    (start.timestamp_millis(), end.timestamp_millis())
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn anchored_month(year: i32, month: u32, anchor: &DateTime<Utc>) -> DateTime<Utc> {
    let day = anchor.day();
    let (hour, min, sec, nano) = (
        anchor.hour(),
        anchor.minute(),
        anchor.second(),
        anchor.nanosecond(),
    );
    if let Some(date) = NaiveDate::from_ymd_opt(year, month, day)
        && let Some(ndt) = date.and_hms_nano_opt(hour, min, sec, nano)
    {
        return Utc.from_utc_datetime(&ndt);
    }
    // Clamp to last day of month when anchor day overflows (e.g. 31 → Feb).
    let last_day = NaiveDate::from_ymd_opt(year, month, 1)
        .map(|d| {
            let (following_year, following_month) = next_month(year, month);
            NaiveDate::from_ymd_opt(following_year, following_month, 1).unwrap_or(d)
                - Duration::days(1)
        })
        .map(|d| d.day())
        .unwrap_or(28);
    let date = NaiveDate::from_ymd_opt(year, month, last_day).unwrap_or_else(|| {
        NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_else(|| Utc::now().date_naive())
    });
    let ndt = date
        .and_hms_nano_opt(hour, min, sec, nano)
        .or_else(|| date.and_hms_opt(0, 0, 0))
        .unwrap_or_default();
    Utc.from_utc_datetime(&ndt)
}

pub(crate) mod codex_history;
mod scan_cache;

#[cfg(test)]
mod codex_history_tests;
#[cfg(test)]
mod test_db;
#[cfg(test)]
mod tokens_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod properties {
    use super::test_db::create_session_message_table;
    use super::*;
    use proptest::prelude::*;

    /// Upper bound of the SQL `BETWEEN 0 AND 1.7976931348623157e308` guard a
    /// legacy copy must satisfy before it hides a same-id v2 row.
    const LEGACY_BLOCK_MAX_COST: f64 = 1.7976931348623157e308;

    /// One generated legacy `message` row. `cost: None` omits the cost field,
    /// which keeps the row out of `legacy_usage` entirely.
    #[derive(Debug, Clone)]
    struct LegacySpec {
        created_ms: i64,
        cost: Option<f64>,
        model: Option<String>,
        /// Raw JSON spliced into `$.tokens`; invalid fragments invalidate the
        /// whole `data` document, matching `json_valid(data)` in the SQL.
        tokens: Option<String>,
        role: String,
        provider: String,
    }

    /// One generated v2 `session_message` row.
    #[derive(Debug, Clone)]
    struct V2Spec {
        ty: String,
        created_ms: i64,
        cost: Option<f64>,
        /// `$.model.providerID`; `None` omits the whole `model` object.
        model_provider: Option<String>,
        /// `$.model.id`; only written when `model_provider` is present.
        model_id: Option<String>,
        tokens: Option<String>,
    }

    /// One entity index `i` may write a legacy row, a v2 row, both (a migrated
    /// turn sharing id `p{i}`) or neither.
    type Entity = (Option<LegacySpec>, Option<V2Spec>);

    #[derive(Debug, Clone)]
    struct Case {
        entities: Vec<Entity>,
        has_message: bool,
        has_session: bool,
    }

    fn created_ms_strategy() -> impl Strategy<Value = i64> {
        prop_oneof![
            3 => 1_700_000_000_000i64..=1_800_000_000_000,
            1 => -100i64..=100,
            1 => prop::sample::select(vec![0i64, -1, i64::MAX, i64::MIN]),
        ]
    }

    fn cost_strategy() -> impl Strategy<Value = f64> {
        prop_oneof![
            3 => 0.0f64..=100.0,
            1 => -5.0f64..=5.0,
            1 => prop::sample::select(vec![0.0, 1e-9, 0.5, 1e9, 1e300, 1e-300]),
        ]
    }

    fn opt_model_strategy() -> impl Strategy<Value = Option<String>> {
        prop::option::of(prop::sample::select(vec![
            "gpt-5.1-codex".to_string(),
            "claude-sonnet-4-5".to_string(),
            String::new(),
            "  ".to_string(),
            "model/x_y.z".to_string(),
        ]))
    }

    fn role_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "assistant".to_string(),
            "assistant".to_string(),
            "assistant".to_string(),
            "user".to_string(),
            "system".to_string(),
        ])
    }

    fn provider_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "opencode-go".to_string(),
            "opencode-go".to_string(),
            "opencode-go".to_string(),
            "openai".to_string(),
            "openrouter".to_string(),
        ])
    }

    fn v2_type_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "assistant".to_string(),
            "assistant".to_string(),
            "assistant".to_string(),
            "compaction".to_string(),
            "user".to_string(),
        ])
    }

    /// Render a `$.tokens` object fragment from optional class counts. Values
    /// stay small and mostly non-negative so generated rows are usable; a few
    /// negatives exercise the unusable path.
    fn tokens_object_strategy() -> impl Strategy<Value = String> {
        (
            prop::option::of(0i64..=500),
            prop::option::of(0i64..=500),
            prop::option::of(0i64..=500),
            prop::option::of(-3i64..=3),
            prop::option::of(0i64..=500),
            prop::option::of(0i64..=500),
        )
            .prop_map(
                |(total, input, output, reasoning, cache_read, cache_write)| {
                    render_tokens_object(total, input, output, reasoning, cache_read, cache_write)
                },
            )
    }

    fn render_tokens_object(
        total: Option<i64>,
        input: Option<i64>,
        output: Option<i64>,
        reasoning: Option<i64>,
        cache_read: Option<i64>,
        cache_write: Option<i64>,
    ) -> String {
        let mut parts = Vec::new();
        for (key, value) in [
            ("total", total),
            ("input", input),
            ("output", output),
            ("reasoning", reasoning),
        ] {
            if let Some(value) = value {
                parts.push(format!("\"{key}\":{value}"));
            }
        }
        if cache_read.is_some() || cache_write.is_some() {
            let mut cache = Vec::new();
            if let Some(value) = cache_read {
                cache.push(format!("\"read\":{value}"));
            }
            if let Some(value) = cache_write {
                cache.push(format!("\"write\":{value}"));
            }
            parts.push(format!("\"cache\":{{{}}}", cache.join(",")));
        }
        format!("{{{}}}", parts.join(","))
    }

    /// A `$.tokens` fragment: a token object, a valid non-object JSON value,
    /// or text that is not JSON at all (which invalidates the whole `data`
    /// document, exactly like a corrupt row in a real database).
    fn tokens_strategy() -> impl Strategy<Value = Option<String>> {
        prop::option::of(prop_oneof![
            3 => tokens_object_strategy(),
            1 => prop::sample::select(vec![
                "5".to_string(),
                "\"tok\"".to_string(),
                "null".to_string(),
                "[]".to_string(),
                "true".to_string(),
            ]),
            1 => prop::sample::select(vec![
                "{".to_string(),
                "not json".to_string(),
                String::new(),
                "[1,".to_string(),
            ]),
        ])
    }

    fn legacy_spec_strategy() -> impl Strategy<Value = LegacySpec> {
        (
            created_ms_strategy(),
            prop::option::of(cost_strategy()),
            opt_model_strategy(),
            tokens_strategy(),
            role_strategy(),
            provider_strategy(),
        )
            .prop_map(
                |(created_ms, cost, model, tokens, role, provider)| LegacySpec {
                    created_ms,
                    cost,
                    model,
                    tokens,
                    role,
                    provider,
                },
            )
    }

    fn v2_spec_strategy() -> impl Strategy<Value = V2Spec> {
        (
            v2_type_strategy(),
            created_ms_strategy(),
            prop::option::of(cost_strategy()),
            prop::option::of(provider_strategy()),
            opt_model_strategy(),
            tokens_strategy(),
        )
            .prop_map(
                |(ty, created_ms, cost, model_provider, model_id, tokens)| V2Spec {
                    ty,
                    created_ms,
                    cost,
                    model_provider,
                    model_id,
                    tokens,
                },
            )
    }

    /// `(has_legacy, has_v2, legacy, v2)` biased toward populated slots so
    /// migrated pairs (same id in both tables) are common.
    fn entity_strategy() -> impl Strategy<Value = Entity> {
        (0u8..4, 0u8..4, legacy_spec_strategy(), v2_spec_strategy()).prop_map(
            |(has_l, has_v, legacy, v2)| ((has_l < 3).then_some(legacy), (has_v < 3).then_some(v2)),
        )
    }

    fn case_strategy() -> impl Strategy<Value = Case> {
        (
            prop::collection::vec(entity_strategy(), 0..=3),
            0u8..3,
            0u8..3,
        )
            .prop_map(|(entities, has_message, has_session)| Case {
                entities,
                has_message: has_message < 2,
                has_session: has_session < 2,
            })
    }

    /// Writable fixture connections reused across every generated case: one
    /// database per schema variant (`message` only, `session_message` only,
    /// both). A fresh database file per case costs file create/delete, DDL
    /// and extra opens on every iteration; clearing a few rows is far
    /// cheaper. `read_rows` still opens its own read-only connection per
    /// case — that path is the code under test.
    struct Fixture {
        _dir: tempfile::TempDir,
        legacy: (PathBuf, Connection),
        v2: (PathBuf, Connection),
        both: (PathBuf, Connection),
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let open = |name: &str, with_message: bool, with_session: bool| {
                let path = dir.path().join(name);
                let conn = Connection::open(&path).expect("open fixture db");
                // Throwaway fixtures: keep the rollback journal in memory
                // and skip fsyncs so each case's row writes stay cheap.
                conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")
                    .unwrap();
                if with_message {
                    conn.execute_batch(
                        "CREATE TABLE message (id TEXT PRIMARY KEY, data TEXT, time_created INTEGER);",
                    )
                    .unwrap();
                }
                if with_session {
                    create_session_message_table(&conn);
                }
                (path, conn)
            };
            Self {
                legacy: open("legacy.db", true, false),
                v2: open("v2.db", false, true),
                both: open("both.db", true, true),
                _dir: dir,
            }
        }

        /// The fixture matching the case's schema, emptied of rows left by
        /// earlier cases so generated ids (`p{index}`) never collide.
        fn slot<'a>(&'a self, case: &Case) -> (&'a Path, &'a Connection) {
            let slot = match (case.has_message, case.has_session) {
                (true, true) => &self.both,
                (true, false) => &self.legacy,
                (false, true) => &self.v2,
                (false, false) => unreachable!("prop_assume requires a table"),
            };
            if case.has_message {
                slot.1.execute("DELETE FROM message", []).unwrap();
            }
            if case.has_session {
                slot.1.execute("DELETE FROM session_message", []).unwrap();
            }
            (&slot.0, &slot.1)
        }
    }

    thread_local! {
        /// One fixture per schema variant for the whole run.
        static FIXTURE: Fixture = Fixture::new();
    }

    /// Insert one legacy `message` row. Mirrors `test_db::insert_message_for`
    /// with an extra `role` field so non-assistant decoys can be written.
    fn insert_legacy(conn: &Connection, id: &str, spec: &LegacySpec) {
        let cost_json = spec
            .cost
            .map_or_else(String::new, |c| format!(r#","cost":{c}"#));
        let model_json = spec
            .model
            .as_ref()
            .map_or_else(String::new, |m| format!(r#","modelID":"{m}""#));
        let tokens_json = spec
            .tokens
            .as_ref()
            .map_or_else(String::new, |t| format!(r#","tokens":{t}"#));
        let data = format!(
            r#"{{"providerID":"{}","role":"{}"{cost_json}{model_json}{tokens_json},"time":{{"created":{}}}}}"#,
            spec.provider, spec.role, spec.created_ms
        );
        conn.execute(
            "INSERT INTO message (id, data, time_created) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, data, spec.created_ms],
        )
        .unwrap();
    }

    /// Insert one v2 `session_message` row with optional cost/model/tokens.
    /// Fields are joined so the document is always valid JSON; a malformed
    /// `tokens` fragment still invalidates the whole document, matching a
    /// corrupt row in a real database.
    fn insert_v2(conn: &Connection, id: &str, spec: &V2Spec) {
        let mut parts = Vec::new();
        if let Some(provider) = &spec.model_provider {
            let id_json = spec
                .model_id
                .as_ref()
                .map_or_else(String::new, |m| format!(r#","id":"{m}""#));
            parts.push(format!(r#""model":{{"providerID":"{provider}"{id_json}}}"#));
        }
        if let Some(cost) = spec.cost {
            parts.push(format!(r#""cost":{cost}"#));
        }
        if let Some(tokens) = &spec.tokens {
            parts.push(format!(r#""tokens":{tokens}"#));
        }
        parts.push(format!(r#""time":{{"created":{}}}"#, spec.created_ms));
        let data = format!("{{{}}}", parts.join(","));
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data)
             VALUES (?1, 'session-1', ?2, 0, ?3, ?3, ?4)",
            rusqlite::params![id, spec.ty, spec.created_ms, data],
        )
        .unwrap();
    }

    /// The `data` document stays valid JSON only when every spliced fragment
    /// is itself a JSON value; generated scalar fields are always safe.
    fn fragments_valid(tokens: Option<&str>) -> bool {
        tokens.is_none_or(|t| serde_json::from_str::<serde_json::Value>(t).is_ok())
    }

    /// Tokens the row contributes: only a `$.tokens` JSON *object* reaches
    /// `RowTokens::parse`; scalars, nulls and arrays map to SQL NULL.
    fn expected_tokens(fragment: Option<&str>) -> Option<RowTokens> {
        fragment.and_then(|t| match serde_json::from_str::<serde_json::Value>(t) {
            Ok(serde_json::Value::Object(_)) => RowTokens::parse(t),
            _ => None,
        })
    }

    /// One output row as (fingerprint without the cost, cost). Costs compare
    /// with [`costs_match`], not by bits.
    type RowKey = (String, f64);

    fn row_key(created_ms: i64, cost: f64, model: &str, tokens: &Option<RowTokens>) -> RowKey {
        (format!("{created_ms}|{model}|{tokens:?}"), cost)
    }

    /// SQLite's JSON number parsing can land one ULP away from Rust's on
    /// Windows (MSVC has no 80-bit `long double`; seen with 1e-300), so costs
    /// match within a relative 1e-12.
    fn costs_match(a: f64, b: f64) -> bool {
        a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs())
    }

    fn sort_row_keys(keys: &mut [RowKey]) {
        keys.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    }

    /// Reference model of `read_rows`: the legacy arm (with its
    /// `legacy_usage` CTE) unioned with the v2 `session_message` arm that is
    /// anti-joined against usable same-id legacy copies, then the shared
    /// `created_ms > 0 && finite && >= 0` row filter.
    fn expected_row_keys(case: &Case) -> Vec<RowKey> {
        struct CteRow {
            id: String,
            created_ms: i64,
            cost: f64,
            model: String,
            tokens: Option<RowTokens>,
        }

        let mut cte: Vec<CteRow> = Vec::new();
        if case.has_message {
            for (index, entity) in case.entities.iter().enumerate() {
                let Some(legacy) = &entity.0 else {
                    continue;
                };
                if legacy.provider != "opencode-go" || legacy.role != "assistant" {
                    continue;
                }
                let Some(cost) = legacy.cost else {
                    continue;
                };
                if !fragments_valid(legacy.tokens.as_deref()) {
                    continue;
                }
                cte.push(CteRow {
                    id: format!("p{index}"),
                    created_ms: legacy.created_ms,
                    cost,
                    model: legacy.model.clone().unwrap_or_default(),
                    tokens: expected_tokens(legacy.tokens.as_deref()),
                });
            }
        }

        let mut expected: Vec<(i64, f64, String, Option<RowTokens>)> = Vec::new();
        for row in &cte {
            if row.created_ms > 0 && row.cost.is_finite() && row.cost >= 0.0 {
                expected.push((row.created_ms, row.cost, row.model.clone(), row.tokens));
            }
        }

        if case.has_session {
            for (index, entity) in case.entities.iter().enumerate() {
                let Some(v2) = &entity.1 else {
                    continue;
                };
                if v2.ty != "assistant" && v2.ty != "compaction" {
                    continue;
                }
                let Some(provider) = &v2.model_provider else {
                    continue;
                };
                if provider != "opencode-go" {
                    continue;
                }
                let Some(cost) = v2.cost else {
                    continue;
                };
                if !fragments_valid(v2.tokens.as_deref()) {
                    continue;
                }
                let id = format!("p{index}");
                let blocked = cte.iter().any(|row| {
                    row.id == id
                        && row.created_ms > 0
                        && row.cost >= 0.0
                        && row.cost <= LEGACY_BLOCK_MAX_COST
                });
                if blocked {
                    continue;
                }
                if v2.created_ms > 0 && cost.is_finite() && cost >= 0.0 {
                    expected.push((
                        v2.created_ms,
                        cost,
                        v2.model_id.clone().unwrap_or_default(),
                        expected_tokens(v2.tokens.as_deref()),
                    ));
                }
            }
        }

        let mut keys: Vec<RowKey> = expected
            .iter()
            .map(|(created_ms, cost, model, tokens)| row_key(*created_ms, *cost, model, tokens))
            .collect();
        sort_row_keys(&mut keys);
        keys
    }

    proptest! {
        /// B127 (0.85.0, fix commit 76bbe618f "Read OpenCode v2 session
        /// history for OpenCode Go cost"): an assistant turn present in both
        /// the legacy `message` table and the v2 `session_message` table is
        /// counted once, v2-only turns are added, and unusable legacy copies
        /// never hide a valid v2 request — so the read must equal the
        /// legacy-plus-non-migrated-v2 union for every generated database.
        #[test]
        fn read_rows_unions_v2_history_without_double_counting(
            case in case_strategy(),
        ) {
            prop_assume!(case.has_message || case.has_session);
            FIXTURE.with(
                |fixture| -> Result<(), proptest::test_runner::TestCaseError> {
                    let (db, conn) = fixture.slot(&case);
                    for (index, (legacy, v2)) in case.entities.iter().enumerate() {
                        let id = format!("p{index}");
                        if case.has_message
                            && let Some(legacy) = legacy.as_ref()
                        {
                            insert_legacy(conn, &id, legacy);
                        }
                        if case.has_session
                            && let Some(v2) = v2.as_ref()
                        {
                            insert_v2(conn, &id, v2);
                        }
                    }

                    let rows = read_rows(db, RowSource::OpenCodeGo).expect("read_rows");
                    prop_assert!(rows.iter().all(|row| row.request_count == 1));
                    let mut actual: Vec<RowKey> = rows
                        .iter()
                        .map(|row| row_key(row.created_ms, row.cost, &row.model, &row.tokens))
                        .collect();
                    sort_row_keys(&mut actual);
                    let expected = expected_row_keys(&case);
                    prop_assert!(
                        actual.len() == expected.len()
                            && actual
                                .iter()
                                .zip(&expected)
                                .all(|(a, e)| a.0 == e.0 && costs_match(a.1, e.1)),
                        "rows {actual:?} != expected {expected:?}"
                    );
                    Ok(())
                },
            )?;
        }
    }
}
