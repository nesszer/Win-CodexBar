//! Pi-compatible + OMP agent session cost scan (upstream #2269).
//!
//! Resolves Pi-family session roots and walks their JSONL files, attributing
//! openai-codex / anthropic assistant rows into cost summaries without
//! double-counting the same entry id across shared files.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::agent_sessions::pi_family::roots::{
    EnvMap, PiProfile, omp_all_profile_roots, omp_default_profile_root, omp_named_profile_root,
    omp_profile_selector, pi_settings_session_directory,
};
use crate::core::{CostUsagePricing, ModelsDevPricingSnapshot, pricing_snapshot};
use crate::cost_scanner::CostSummary;

mod breakdown;

use crate::agent_sessions::pi_family::parser::sanitized_title;
pub use breakdown::{PiBreakdowns, PiProjectBreakdown, PiSessionBreakdown, PiUsageTotals};
use breakdown::{PiFileMeta, normalize_project_path};

/// The Pi backend that owns a row's pricing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiMappedProvider {
    Codex,
    Claude,
    /// Standalone Pi history on `amazon-bedrock`. Native Codex/Claude scans
    /// never mirror these rows; they are priced from the models.dev
    /// `amazon-bedrock` entry with an exact regional model-ID match.
    Bedrock,
}

/// models.dev provider id that prices [`PiMappedProvider::Bedrock`] rows.
const BEDROCK_MODELS_DEV_PROVIDER_ID: &str = "amazon-bedrock";

#[derive(Debug, Default)]
pub struct PiDailyScan {
    pub costs: std::collections::HashMap<String, f64>,
    pub tokens: std::collections::HashMap<String, u64>,
    pub unpriced_days: HashSet<String>,
    pub history_coverage_established: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PiScanEvidence {
    pub complete: bool,
}

impl Default for PiScanEvidence {
    fn default() -> Self {
        Self { complete: true }
    }
}

/// The home directory every cost scan resolves roots against.
///
/// Tests set `CODEXBAR_TEST_HOME` (honoured only in test builds) because
/// `dirs::home_dir` ignores HOME/USERPROFILE on Windows.
pub(crate) fn scan_home() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(home) = std::env::var_os("CODEXBAR_TEST_HOME") {
        return Some(PathBuf::from(home));
    }
    dirs::home_dir()
}

/// Session roots to scan: `.pi` and `.omp` under the user home.
pub fn pi_compatible_session_roots(home: Option<PathBuf>) -> Vec<PathBuf> {
    let Some(home) = home else {
        return Vec::new();
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let environment: EnvMap = std::env::vars().collect();
    pi_compatible_session_roots_for(&home, &cwd, &environment)
}

fn pi_compatible_session_roots_for(home: &Path, cwd: &Path, environment: &EnvMap) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let pi_root = environment
        .get("PI_CODING_AGENT_SESSION_DIR")
        .and_then(|value| resolve_environment_path(value, cwd))
        .or_else(|| {
            environment
                .get("PI_CODING_AGENT_DIR")
                .and_then(|value| resolve_environment_path(value, cwd))
                .map(|root| root.join("sessions"))
        })
        .or_else(|| pi_settings_session_directory(cwd, home))
        .unwrap_or_else(|| home.join(".pi").join("agent").join("sessions"));
    roots.push(pi_root);

    match omp_profile_selector(environment) {
        PiProfile::Invalid => {}
        PiProfile::Named(profile) => {
            if let Some(root) = omp_named_profile_root(&profile, environment, cwd, home) {
                roots.push(root);
            }
        }
        PiProfile::Default => {
            if let Some(root) = omp_default_profile_root(environment, cwd, home) {
                roots.push(root);
            }
            roots.extend(omp_all_profile_roots(environment, home));
        }
    }

    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter(|root| {
            let key = std::fs::canonicalize(root)
                .unwrap_or_else(|_| root.clone())
                .to_string_lossy()
                .to_ascii_lowercase();
            seen.insert(key)
        })
        .collect()
}

fn resolve_environment_path(value: &str, cwd: &Path) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    Some(if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    })
}

pub fn scan_pi_compatible_into(
    summary: &mut CostSummary,
    target: PiMappedProvider,
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    seen_entries: &mut HashSet<String>,
) -> PiScanEvidence {
    scan_roots_into(
        summary,
        cutoff,
        cancel,
        seen_entries,
        pi_compatible_session_roots(scan_home()),
        Some(target),
        &pricing_snapshot(),
    )
}

/// [`scan_pi_compatible_into`] that also records per-session rows, so a
/// caller folding the merged usage into its own grouping can see how much
/// Pi/OMP history it absorbed (upstream #5026).
pub fn scan_pi_compatible_into_with_breakdowns(
    summary: &mut CostSummary,
    target: PiMappedProvider,
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    seen_entries: &mut HashSet<String>,
    breakdowns: &mut PiBreakdowns,
) -> PiScanEvidence {
    scan_roots_with_breakdowns(
        summary,
        cutoff,
        cancel,
        seen_entries,
        pi_compatible_session_roots(scan_home()),
        Some(target),
        &pricing_snapshot(),
        Some(breakdowns),
    )
}

/// Scan Pi and OMP history as one standalone provider-owned source.
///
/// The compatible Codex/Claude paths above intentionally project these rows
/// into their native summaries. This path keeps the same parser and pricing,
/// but accepts both mapped providers and shares one deduplication set across
/// both roots so standalone Pi history is not double-counted.
///
/// Also fills `breakdowns` with the per-session and per-project rows, built
/// from the same counted rows as the totals.
pub fn scan_pi_into(
    summary: &mut CostSummary,
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    seen_entries: &mut HashSet<String>,
    breakdowns: &mut PiBreakdowns,
) -> PiScanEvidence {
    scan_roots_with_breakdowns(
        summary,
        cutoff,
        cancel,
        seen_entries,
        pi_compatible_session_roots(scan_home()),
        None,
        &pricing_snapshot(),
        Some(breakdowns),
    )
}

/// Scan standalone Pi/OMP history into daily cost and token buckets.
pub fn scan_pi_daily(days: u32, cancel: Option<&AtomicBool>) -> PiDailyScan {
    let cutoff = Utc::now() - Duration::days(days as i64);
    scan_pi_daily_from_roots(
        cutoff,
        cancel,
        pi_compatible_session_roots(scan_home()),
        &pricing_snapshot(),
    )
}

fn scan_pi_daily_from_roots(
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    roots: Vec<PathBuf>,
    pricing: &ModelsDevPricingSnapshot,
) -> PiDailyScan {
    let mut result = PiDailyScan::default();
    let mut seen_entries = HashSet::new();
    let mut missing_timestamp = false;
    let mut evidence = PiScanEvidence::default();
    for root in roots {
        if cancelled(cancel) {
            break;
        }
        if !root.is_dir() {
            continue;
        }
        if !walk_jsonl(&root, cancel, &mut |path| {
            if cancelled(cancel) {
                return false;
            }
            let file = for_each_pi_entry(path, cutoff, None, &mut seen_entries, pricing, |entry| {
                let Some(timestamp) = entry.timestamp else {
                    missing_timestamp = true;
                    return;
                };
                let day = crate::cost_reporting_period::cost_bucket_zone()
                    .date(timestamp)
                    .format("%Y-%m-%d")
                    .to_string();
                if !entry.pricing_known {
                    result.unpriced_days.insert(day.clone());
                }
                *result.costs.entry(day.clone()).or_insert(0.0) += entry.cost;
                // Pi reports cache reads and writes outside `input`, so the day
                // total adds them (same rule as the standalone Pi window total).
                let tokens = entry
                    .input
                    .saturating_add(entry.output)
                    .saturating_add(entry.cache_read)
                    .saturating_add(entry.cache_create);
                let total = result.tokens.entry(day.clone()).or_insert(0);
                *total = total.saturating_add(tokens);
            });
            file.complete
        }) {
            evidence.complete = false;
        }
    }
    result.history_coverage_established =
        evidence.complete && !cancelled(cancel) && !missing_timestamp;
    result
}

fn scan_roots_into(
    summary: &mut CostSummary,
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    seen_entries: &mut HashSet<String>,
    roots: Vec<PathBuf>,
    target: Option<PiMappedProvider>,
    pricing: &ModelsDevPricingSnapshot,
) -> PiScanEvidence {
    scan_roots_with_breakdowns(
        summary,
        cutoff,
        cancel,
        seen_entries,
        roots,
        target,
        pricing,
        None,
    )
}

/// [`scan_roots_into`] that also records per-session rows when `breakdowns` is set.
#[allow(
    clippy::too_many_arguments,
    reason = "mirrors scan_roots_into; the optional breakdown sink is the eighth input"
)]
fn scan_roots_with_breakdowns(
    summary: &mut CostSummary,
    cutoff: DateTime<Utc>,
    cancel: Option<&AtomicBool>,
    seen_entries: &mut HashSet<String>,
    roots: Vec<PathBuf>,
    target: Option<PiMappedProvider>,
    pricing: &ModelsDevPricingSnapshot,
    mut breakdowns: Option<&mut PiBreakdowns>,
) -> PiScanEvidence {
    let mut sessions = 0u32;
    let mut evidence = PiScanEvidence::default();
    for root in roots {
        if cancelled(cancel) {
            break;
        }
        if !root.is_dir() {
            continue;
        }
        if !walk_jsonl(&root, cancel, &mut |path| {
            if cancelled(cancel) {
                return false;
            }
            let before = seen_entries.len();
            let mut totals = PiUsageTotals::default();
            let mut model_costs: HashMap<String, f64> = HashMap::new();
            let mut last_activity: Option<DateTime<Utc>> = None;
            let file = for_each_pi_entry(path, cutoff, target, seen_entries, pricing, |entry| {
                apply_entry(summary, &entry);
                if breakdowns.is_some() {
                    totals.add_entry(&entry);
                    *model_costs.entry(entry.model.clone()).or_insert(0.0) += entry.cost;
                    last_activity = last_activity.max(entry.timestamp);
                }
            });
            if let Some(breakdowns) = breakdowns.as_deref_mut() {
                // A file whose rows carry no timestamp dates the session by its mtime.
                let activity = last_activity.or_else(|| file_modified(path));
                breakdowns.record_file(path, &file.meta, totals, &model_costs, activity);
            }
            if file.counted > 0 || seen_entries.len() > before {
                sessions += 1;
            }
            file.complete
        }) {
            evidence.complete = false;
        }
    }
    summary.sessions_count = summary.sessions_count.saturating_add(sessions);
    evidence
}

struct PiEntry {
    timestamp: Option<DateTime<Utc>>,
    /// `None` for a backend without native pricing. Such a row is standalone
    /// Pi history only: native Codex/Claude scans skip it.
    provider: Option<PiMappedProvider>,
    /// The model, or `backend/model` for a backend without native pricing.
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_create: u64,
    cost: f64,
    pricing_known: bool,
}

fn apply_entry(summary: &mut CostSummary, entry: &PiEntry) {
    if !entry.pricing_known {
        summary.unknown_models.insert(entry.model.clone());
        summary
            .model_pricing_completeness
            .mark_unpriced(&entry.model);
    }
    summary.input_tokens += entry.input;
    summary.output_tokens += entry.output;
    summary.cached_tokens += entry.cache_read + entry.cache_create;
    summary.total_cost_usd += entry.cost;
    *summary.by_model.entry(entry.model.clone()).or_insert(0.0) += entry.cost;
    let tokens = summary
        .by_model_tokens
        .entry(entry.model.clone())
        .or_default();
    tokens.input_tokens += entry.input;
    tokens.output_tokens += entry.output;
    tokens.cached_tokens += entry.cache_read + entry.cache_create;
    tokens.cache_read_tokens += entry.cache_read;
    tokens.cache_creation_tokens += entry.cache_create;
}

fn file_modified(path: &Path) -> Option<DateTime<Utc>> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .map(DateTime::<Utc>::from)
}

fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed))
}

fn walk_jsonl(
    root: &Path,
    cancel: Option<&AtomicBool>,
    on_file: &mut dyn FnMut(&Path) -> bool,
) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    let mut complete = true;
    for entry in entries {
        if cancelled(cancel) {
            return false;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let path = entry.path();
        if path.is_dir() {
            complete = walk_jsonl(&path, cancel, on_file) && complete;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
        {
            complete = on_file(&path) && complete;
        }
    }
    complete
}

#[derive(Debug)]
struct PiFileScanResult {
    counted: u32,
    complete: bool,
    meta: PiFileMeta,
}

fn for_each_pi_entry(
    path: &Path,
    cutoff: DateTime<Utc>,
    target: Option<PiMappedProvider>,
    seen: &mut HashSet<String>,
    pricing: &ModelsDevPricingSnapshot,
    mut on_entry: impl FnMut(PiEntry),
) -> PiFileScanResult {
    let Ok(file) = File::open(path) else {
        return PiFileScanResult {
            counted: 0,
            complete: false,
            meta: PiFileMeta::default(),
        };
    };
    let mut counted = 0u32;
    let mut complete = true;
    let mut meta = PiFileMeta::default();
    let reader = BufReader::new(file);
    for (ordinal, line_result) in reader.lines().enumerate() {
        let Ok(line) = line_result else {
            complete = false;
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            complete = false;
            continue;
        };
        meta.apply(&value);
        let Some(entry) = parse_pi_assistant_entry_any(&value, pricing) else {
            // Malformed rows from unsupported backends affect only standalone
            // history, so a native scan keeps its completeness.
            let unsupported_backend = assistant_backend_text(&value)
                .is_some_and(|backend| map_provider(backend).is_none());
            if looks_like_usage_candidate(&value) && !(target.is_some() && unsupported_backend) {
                complete = false;
            }
            continue;
        };
        // Unsupported backends affect only standalone history, so a native scan
        // skips them without losing its completeness.
        if target.is_some() && entry.provider.is_none() {
            continue;
        }
        if entry.timestamp.is_none() {
            complete = false;
        }
        if let Some(ts) = entry_timestamp(&value)
            && ts < cutoff
        {
            continue;
        }
        if target.is_some_and(|target| entry.provider != Some(target)) {
            continue;
        }
        let entry_id = entry_dedup_key(&value, path, ordinal, meta.session_id.as_deref());
        if !seen.insert(entry_id) {
            continue;
        }
        on_entry(entry);
        counted += 1;
    }
    PiFileScanResult {
        counted,
        complete,
        meta,
    }
}

impl PiFileMeta {
    /// Applies one metadata record. Usage rows carry no metadata, so they fall through.
    fn apply(&mut self, value: &Value) {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        // Titles are shown in the terminal, so control characters and newlines go.
        let title = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .and_then(sanitized_title)
        };
        match value.get("type").and_then(Value::as_str) {
            Some("session") => {
                if self.session_id.is_none() {
                    self.session_id = value.get("id").and_then(Value::as_str).map(str::to_string);
                }
                if self.cwd.is_none() {
                    self.cwd = text("cwd").map(|cwd| normalize_project_path(&cwd));
                }
                // A header title counts only until a title record takes the slot.
                if !self.title_recorded && self.title.is_none() {
                    self.title = title("title");
                }
            }
            Some("title") => {
                self.title_recorded = true;
                self.title = title("title");
            }
            Some("session_info") => {
                if let Some(name) = value.get("name").and_then(Value::as_str) {
                    self.title_recorded = true;
                    self.title = sanitized_title(name.trim());
                }
            }
            _ => {}
        }
    }
}

fn looks_like_usage_candidate(value: &Value) -> bool {
    let message = value.get("message").unwrap_or(value);
    let role = message
        .get("role")
        .or_else(|| value.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    let assistant_shape = role.eq_ignore_ascii_case("assistant")
        || typ.eq_ignore_ascii_case("assistant")
        || typ.eq_ignore_ascii_case("message");
    assistant_shape
        && message
            .get("usage")
            .or_else(|| value.get("usage"))
            .is_some()
}

fn entry_dedup_key(value: &Value, path: &Path, ordinal: usize, session_id: Option<&str>) -> String {
    // Pi/OMP migrations can mirror the same event into both roots, so a
    // stable event id wins within the logical session. Scope it with the
    // session header when available: message IDs can be reused by separate
    // sessions. The file stem and physical line ordinal cover legacy rows
    // without a session header or stable message id.
    if let Some(id) = value
        .get("id")
        .or_else(|| value.get("messageId"))
        .or_else(|| value.pointer("/message/id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let scope = session_id
            .map(str::to_string)
            .or_else(|| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| path.display().to_string());
        return format!("{scope}#{id}");
    }
    format!("{}#{ordinal}", path.display())
}

fn entry_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    let raw = value
        .get("timestamp")
        .or_else(|| value.get("createdAt"))
        .or_else(|| value.pointer("/message/timestamp"))
        .and_then(|v| v.as_str())?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| d.with_timezone(&Utc))
        .or_else(|| {
            // epoch ms
            value
                .get("timestamp")
                .and_then(|v| v.as_i64())
                .and_then(DateTime::from_timestamp_millis)
        })
}

fn map_provider(raw: &str) -> Option<PiMappedProvider> {
    let n = raw.trim().to_ascii_lowercase();
    if n.contains("openai-codex") || n == "codex" || n == "openai" {
        return Some(PiMappedProvider::Codex);
    }
    if n.contains("anthropic") || n.contains("claude") {
        return Some(PiMappedProvider::Claude);
    }
    if n == BEDROCK_MODELS_DEV_PROVIDER_ID {
        return Some(PiMappedProvider::Bedrock);
    }
    None
}

/// The trimmed backend name of an assistant row, or `None` when it is absent or blank.
fn assistant_backend_text(value: &Value) -> Option<&str> {
    let message = value.get("message").unwrap_or(value);
    message
        .get("provider")
        .or_else(|| value.get("provider"))
        .or_else(|| message.get("api"))
        .or_else(|| value.get("api"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_pi_assistant_entry_any(
    value: &Value,
    pricing: &ModelsDevPricingSnapshot,
) -> Option<PiEntry> {
    // Accept either flat or nested { message: {...} } pi-compatible rows.
    let message = value.get("message").unwrap_or(value);
    let role = message
        .get("role")
        .or_else(|| value.get("role"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !role.eq_ignore_ascii_case("assistant") {
        // Some pi rows use type=message with role nested differently.
        let typ = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if typ != "assistant" && typ != "message" {
            return None;
        }
        if !role.is_empty() && !role.eq_ignore_ascii_case("assistant") {
            return None;
        }
    }

    let backend = assistant_backend_text(value)?;
    // A backend without native pricing keeps its usage as standalone history.
    let mapped = map_provider(backend);
    let model = message
        .get("model")
        .or_else(|| message.get("modelId"))
        .or_else(|| value.get("model"))
        .or_else(|| value.get("modelId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let usage = message
        .get("usage")
        .or_else(|| value.get("usage"))
        .cloned()
        .unwrap_or(Value::Null);

    let input = num(
        &usage,
        &["input", "inputTokens", "input_tokens", "promptTokens"],
    );
    let output = num(
        &usage,
        &[
            "output",
            "outputTokens",
            "output_tokens",
            "completionTokens",
        ],
    );
    let cache_read = num(
        &usage,
        &[
            "cacheRead",
            "cache_read",
            "cache_read_input_tokens",
            "cached",
        ],
    );
    let cache_create = num(
        &usage,
        &[
            "cacheWrite",
            "cache_write",
            "cache_creation_input_tokens",
            "cacheCreate",
        ],
    );
    if input == 0 && output == 0 && cache_read == 0 && cache_create == 0 {
        return None;
    }
    // The one-hour share of cache writes is priced at the one-hour rate on the
    // Bedrock and Anthropic branches. Other rows ignore it.
    let cache_write_1h = cache_write_1h_tokens(&usage).min(cache_create);

    let timestamp = entry_timestamp(value);
    let (cost, pricing_known) = match mapped {
        // Unpriced backends never borrow another provider's rates.
        None => (0.0, false),
        // Provider-specific by design: Bedrock rows stay in Pi history and must
        // match the full regional catalog ID. Unknown IDs stay unpriced.
        Some(PiMappedProvider::Bedrock) => {
            match pricing.lookup_exact(BEDROCK_MODELS_DEV_PROVIDER_ID, &model) {
                Some(rates) => (
                    CostUsagePricing::claude_models_dev_cost_usd_with_one_hour_writes(
                        rates,
                        input,
                        cache_read,
                        cache_create,
                        cache_write_1h,
                        output,
                    ),
                    true,
                ),
                None => (0.0, false),
            }
        }
        // Upstream prices each row at its timestamp, so usage from before a
        // model's repricing keeps the rates it was billed at.
        Some(PiMappedProvider::Codex) => match timestamp.map_or_else(
            || {
                CostUsagePricing::codex_cost_usd_with_cache_write(
                    &model,
                    input,
                    cache_read,
                    cache_create,
                    output,
                )
            },
            |ts| {
                CostUsagePricing::codex_cost_usd_at_date_with_cache_write_and_pricing_snapshot(
                    &model,
                    input,
                    cache_read,
                    cache_create,
                    output,
                    ts.date_naive(),
                    None,
                )
            },
        ) {
            Some(cost) => (cost, true),
            None => (0.0, false),
        },
        Some(PiMappedProvider::Claude) => {
            // Same resolution and one-hour arithmetic as the Claude scanner.
            if let Some(cost) = CostUsagePricing::claude_cost_usd_with_cache_ttl(
                &model,
                pricing,
                timestamp,
                input,
                cache_read,
                cache_create,
                cache_write_1h,
                output,
            ) {
                (cost, true)
            } else {
                // Preserve the legacy fallback amount for continuity, while
                // marking the model unknown so callers do not present it as
                // canonical pricing.
                let fallback = CostUsagePricing::claude_cost_usd_with_cache_ttl(
                    "claude-sonnet-4-6",
                    pricing,
                    timestamp,
                    input,
                    cache_read,
                    cache_create,
                    cache_write_1h,
                    output,
                )
                .unwrap_or(0.0);
                (fallback, false)
            }
        }
    };

    let (provider, model) = match mapped {
        Some(provider) => (Some(provider), model),
        None => (None, format!("{backend}/{model}")),
    };
    Some(PiEntry {
        timestamp,
        provider,
        model,
        input,
        output,
        cache_read,
        cache_create,
        cost,
        pricing_known,
    })
}

/// One-hour cache-write tokens. The first present flat spelling wins; the
/// nested `cttl.ephemeral1h` form is read only when no flat key exists.
fn cache_write_1h_tokens(usage: &Value) -> u64 {
    let flat = ["cacheWrite1h", "cache_write_1h"];
    if flat.iter().any(|key| usage.get(*key).is_some()) {
        return num(usage, &flat);
    }
    usage
        .get("cttl")
        .map_or(0, |cttl| num(cttl, &["ephemeral1h", "ephemeral_1h"]))
}

fn num(usage: &Value, keys: &[&str]) -> u64 {
    for key in keys {
        if let Some(v) = usage.get(*key) {
            if let Some(n) = v.as_u64() {
                return n;
            }
            if let Some(n) = v.as_i64() {
                return n.max(0) as u64;
            }
            if let Some(n) = v.as_f64() {
                // Usage counts are whole tokens; dropping any fractional part
                // matches the previous cast behavior exactly.
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "token counts are whole numbers; fractional part is rounding noise"
                )]
                return n.max(0.0) as u64;
            }
            if let Some(s) = v.as_str()
                && let Ok(n) = s.parse::<u64>()
            {
                return n;
            }
        }
    }
    0
}

#[cfg(test)]
mod tests;
