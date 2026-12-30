use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

use super::claude_pricing::ClaudeScanPricingResolver;
use super::{ClaudeEvent, ClaudeUsageRecord, is_preliminary_claude_usage};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ClaudeUsageDedupKey {
    Request {
        message_id: Option<String>,
        request_id: String,
    },
    Session {
        session_id: String,
        message_id: String,
    },
}

pub(super) fn session_id_from_entries<'a, I>(entries: I) -> Option<&'a str>
where
    I: IntoIterator<Item = (&'a String, &'a Value)>,
{
    let mut metadata = None;
    for (key, value) in entries {
        if key == "sessionId" || key == "session_id" {
            if let Some(session_id) = value.as_str().map(str::trim).filter(|id| !id.is_empty()) {
                return Some(session_id);
            }
        } else if key == "metadata" {
            metadata = Some(value);
        }
    }
    metadata.and_then(session_id_from_value)
}

fn session_id_from_value(value: &Value) -> Option<&str> {
    let Value::Object(entries) = value else {
        return None;
    };
    session_id_from_entries(entries.iter())
}

/// Session key recovered from a transcript path when the line carries no
/// session id (upstream `claudeFallbackSessionKey`). Subagent transcripts
/// live under `<sessionId>/subagents/`; every other transcript is named
/// `<sessionId>.jsonl`, except Claude Desktop's per-task `audit.jsonl`,
/// which is keyed by its task folder so two tasks stay two sessions.
pub(super) fn session_key_from_path(path: &std::path::Path) -> Option<String> {
    if let Some(parent) = path.parent()
        && parent.file_name().is_some_and(|name| name == "subagents")
        && let Some(session_dir) = parent.parent()
        && let Some(session_id) = session_dir.file_name()
    {
        return Some(session_id.to_string_lossy().into_owned());
    }
    if path.file_name().is_some_and(|name| name == "audit.jsonl")
        && let Some(task) = path.parent().and_then(|parent| parent.file_name())
    {
        return Some(format!("{}/audit", task.to_string_lossy()));
    }
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
}

pub(super) fn claude_usage_dedup_key(
    message_id: Option<&str>,
    request_id: Option<&str>,
    session_id: Option<&str>,
) -> Option<ClaudeUsageDedupKey> {
    let message_id = message_id
        .map(str::trim)
        .filter(|message_id| !message_id.is_empty())
        .map(str::to_string);
    let request_id = request_id
        .map(str::trim)
        .filter(|request_id| !request_id.is_empty())
        .map(str::to_string);
    if let Some(request_id) = request_id {
        return Some(ClaudeUsageDedupKey::Request {
            message_id,
            request_id: request_id.to_string(),
        });
    }

    let session_id = session_id
        .map(str::trim)
        .filter(|session_id| !session_id.is_empty())
        .map(str::to_string)?;
    Some(ClaudeUsageDedupKey::Session {
        session_id,
        message_id: message_id?,
    })
}

pub(super) fn should_count_claude_record(
    record: &ClaudeUsageRecord,
    cutoff: &DateTime<Utc>,
    seen: &mut HashSet<ClaudeUsageDedupKey>,
) -> bool {
    if let Some(timestamp) = record.timestamp
        && timestamp < *cutoff
    {
        return false;
    }

    if let Some(key) = &record.dedup_key
        && !seen.insert(key.clone())
    {
        return false;
    }

    true
}

/// A billable usage line before pricing.
#[derive(Debug, Clone)]
pub(super) struct ClaudeUsageRow {
    pub(super) model: Arc<str>,
    pub(super) timestamp: Option<DateTime<Utc>>,
    pub(super) dedup_key: Option<ClaudeUsageDedupKey>,
    pub(super) input: u64,
    pub(super) output: u64,
    pub(super) cache_create: u64,
    pub(super) cache_create_1h: u64,
    pub(super) cache_read: u64,
    /// The line's own session id, without the transcript-path fallback.
    pub(super) session_id: Option<Arc<str>>,
    pub(super) cwd: Option<Arc<str>>,
}

impl ClaudeUsageRow {
    pub(super) fn from_event(event: &ClaudeEvent) -> Option<Self> {
        if event.event_type.as_deref() != Some("assistant") || is_preliminary_claude_usage(event) {
            return None;
        }

        let message = event.message.as_ref()?;
        let usage = message.usage.as_ref()?;
        let input = usage.input_tokens.unwrap_or(0);
        let output = usage.output_tokens.unwrap_or(0);
        let cache_create = usage.cache_creation_input_tokens.unwrap_or(0);
        let cache_read = usage.cache_read_input_tokens.unwrap_or(0);
        if input == 0 && output == 0 && cache_create == 0 && cache_read == 0 {
            return None;
        }

        Some(Self {
            model: event_model(event).into(),
            timestamp: event.parsed_timestamp(),
            dedup_key: event_dedup_key(event),
            input,
            output,
            cache_create,
            cache_create_1h: usage.one_hour_cache_creation_tokens(cache_create),
            cache_read,
            session_id: event.session_id().map(Arc::from),
            cwd: event.cwd().map(Arc::from),
        })
    }

    /// Price the row. `session_id` and `cwd` stay unset until it is counted.
    pub(super) fn to_record(&self, pricing: &mut ClaudeScanPricingResolver) -> ClaudeUsageRecord {
        let pricing_known = pricing.is_known(&self.model);
        let cost = pricing.cost_usd_with_cache_ttl(
            &self.model,
            self.timestamp,
            self.input,
            self.cache_create,
            self.cache_create_1h,
            self.cache_read,
            self.output,
        );
        ClaudeUsageRecord {
            model: self.model.to_string(),
            pricing_known,
            timestamp: self.timestamp,
            dedup_key: self.dedup_key.clone(),
            input: self.input,
            output: self.output,
            cache_create: self.cache_create,
            cache_read: self.cache_read,
            cost: cost.is_finite().then_some(cost),
            session_id: None,
            cwd: None,
        }
    }
}

pub(super) fn event_model(event: &ClaudeEvent) -> &str {
    event
        .message
        .as_ref()
        .and_then(|message| message.model.as_deref())
        .unwrap_or("claude-3-5-sonnet")
}

pub(super) fn event_dedup_key(event: &ClaudeEvent) -> Option<ClaudeUsageDedupKey> {
    claude_usage_dedup_key(
        event
            .message
            .as_ref()
            .and_then(|message| message.id.as_deref()),
        event.request_id.as_deref(),
        event.session_id(),
    )
}
