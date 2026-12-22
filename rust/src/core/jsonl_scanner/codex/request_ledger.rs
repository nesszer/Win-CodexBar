//! Owned Codex `token_usage_record` accounting (upstream #4195).
//!
//! A resumed rollout can restart the legacy cumulative `token_count`
//! counter below its high watermark, which the legacy path counts as zero.
//! Typed request records carry a response identity instead, so an owned
//! response the legacy counters miss still counts once at its own timestamp.
//! [`CodexRequestLedgerState`] states the counting rule. Legacy observations
//! still advance the cumulative counters, keeping legacy-only requests and
//! their replay protection unchanged.
//!
//! A retracted row an earlier pass counted is handed back to the caller, which
//! takes it out of the cached day totals, so an append pass counts what a
//! one-shot parse counts.

use super::helpers::{
    codex_turn_id, model_evidence, nonempty_json_string, parse_codex_timestamp, session_meta_field,
};
use super::{CodexTotals, CodexUsageRecord};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Request-ledger state of one rollout, persisted with its cache entry so an
/// append pass reconciles twins split across the cached boundary. Keys and
/// response ids are stored as stable SHA-256 prefixes.
///
/// The counting rule, under which each request counts exactly once:
/// 1. A legacy `token_count` row that counts tokens from a cumulative total
///    covers every request since the previous legacy row; the typed records
///    it covers add nothing.
/// 2. A typed record and a legacy row that share a pairing key (the same
///    request size with the same timestamp or the same cumulative total) are
///    one request. A counted legacy row stands: a typed twin after it adds
///    nothing and retracts nothing. A legacy row without a cumulative total
///    after its typed twin counts nothing.
/// 3. Any other typed record adds its own usage: one whose legacy twin a
///    counter reset zeroes, or one no legacy row covers.
/// 4. A legacy row keyed to an already-seen response id is a replay and
///    counts nothing. An exception to rule 2: a typed record replaying
///    a seen response id retracts the legacy row already counted for that id
///    (`replayed_identities_also_suppress_legacy_mirrors_with_changed_counters`).
///
/// Known limit: a legacy row followed by its typed twin with no shared key
/// counts both, since nothing says they are one request.
///
/// Known limit: after a counter reset, the request whose legacy row climbs
/// back over the old watermark counts only the part above it, as on main,
/// since that row covers its typed twin (rule 1). With the legacy row first,
/// the row covers the previous typed request instead, and its own typed twin
/// counts in full.
///
/// Known limit: the pending slot keeps every counted typed record since the
/// previous legacy row, so it grows in a rollout with typed records and no
/// legacy rows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexRequestLedgerState {
    /// A paginated opening total includes history owned by an earlier file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) pending_paginated_opening: bool,
    /// Thread identity from the first `session_meta` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    /// Execution-session identity, when `session_meta` names one apart from the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_session_id: Option<String>,
    /// Turn opened by the latest `task_started` or `turn_context` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_id: Option<String>,
    /// Owned responses already seen; a repeated identity is a replay.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    response_ids: BTreeSet<u64>,
    /// Observation keys an owned response accounts for.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    mirrored: BTreeSet<u64>,
    /// Counting legacy rows with no typed twin yet: snapshot key to the
    /// source end offset of the row.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    legacy_rows: BTreeMap<u64, i64>,
    /// The previous token observation, for adjacent twin matching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<PendingTwin>,
    /// Legacy counter high watermark at the end of the pass. Kept once the
    /// rollout has typed responses, so an append pass sees a counter reset
    /// exactly as a one-shot parse does and cannot count a post-reset legacy
    /// row next to its typed twin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    counter_watermark: Option<CodexTotals>,
    /// Whether the legacy counter had dropped below its watermark.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    counter_reset: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PendingTwin {
    /// The latest typed response, with no legacy twin yet, and the records of
    /// every typed response counted since the previous legacy row.
    Typed {
        adjacent: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        counted: Vec<CountedRow>,
        /// The latest typed response repeats an identity already seen.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replay: bool,
    },
    /// A legacy row that counts tokens, with no typed twin yet. Its record is
    /// kept while it is in range, so a replayed twin in a later pass can
    /// retract it.
    Legacy {
        snapshot: u64,
        adjacent: Vec<u64>,
        offset: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record: Option<CodexUsageRecord>,
    },
}

/// A counted typed record and the source end offset of its row, kept so the
/// legacy row covering it in a later pass can retract it from the cached day
/// totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CountedRow {
    pub(super) offset: i64,
    pub(super) record: CodexUsageRecord,
}

/// A counted legacy row a replayed typed twin retracts. Its record is known
/// when the twin is the adjacent row, so an append pass can retract it from
/// an earlier pass too.
pub(super) struct TwinRow {
    pub(super) offset: i64,
    pub(super) record: Option<CodexUsageRecord>,
}

/// A legacy `token_count` observation's mirror keys.
pub(super) struct LegacyObservation {
    snapshot: u64,
    adjacent: Vec<u64>,
}

/// How a legacy row relates to the typed records before it.
pub(super) enum LegacyStep {
    /// A typed response already counted this request: skip the row.
    Mirror,
    /// Count the row after retracting the typed records it covers. The
    /// observation lets a later typed twin pair with the row; it is `None`
    /// once the row has covered typed records, whose twin it already is.
    Count {
        observation: Option<LegacyObservation>,
        covered: Vec<CountedRow>,
    },
}

/// What a typed record contributes once ownership and replay are settled.
pub(super) enum TypedOutcome {
    /// Not owned, malformed, a replay, or the twin of a counted legacy row:
    /// nothing changes.
    Ignore,
    /// Count the request.
    Count(TypedRequest),
    /// A replay paired with a counted legacy row: retract that row.
    RetractOnly(TwinRow),
}

/// A validated `token_usage_record`.
pub(super) struct TypedRequest {
    pub(super) timestamp: String,
    pub(super) turn_id: Option<String>,
    pub(super) model: Option<String>,
    pub(super) usage: CodexTotals,
}

/// Whether `line` might be a row the ledger handles. A cheap prefilter; the
/// caller confirms the row type after decoding.
pub(super) fn is_ledger_candidate(state: &CodexRequestLedgerState, line: &str) -> bool {
    line.contains("\"token_usage_record\"")
        || (state.thread_id.is_none() && line.contains("\"session_meta\""))
}

impl CodexRequestLedgerState {
    /// Learn the owning identities from the first `session_meta` row.
    pub(super) fn observe_session_meta(&mut self, obj: &Value) {
        if self.thread_id.is_some() {
            return;
        }
        let payload = obj.get("payload").filter(|value| value.is_object());
        self.thread_id = session_meta_field(obj, payload, &["id", "session_id", "sessionId"]);
        self.execution_session_id = payload
            .and_then(|payload| nonempty_json_string(payload.get("session_id")))
            .filter(|session| Some(session) != self.thread_id.as_ref());
        self.pending = None;
    }

    pub(super) fn observe_turn(&mut self, turn_id: Option<&str>, opens_context: bool) {
        if let Some(turn_id) = turn_id.and_then(model_evidence) {
            self.turn_id = Some(turn_id.to_string());
        }
        if opens_context {
            self.pending = None;
        }
    }

    /// Record the legacy counter state at the end of a pass.
    ///
    /// Gap: the state is kept only once the rollout has typed responses. A
    /// counter reset before the first typed record, split from it by a cache
    /// boundary, is lost: the append pass counts post-reset legacy growth that
    /// a one-shot parse counts as zero, and each typed record then yields to
    /// its counted legacy twin. No request counts twice.
    pub(super) fn save_counters(&mut self, watermark: Option<&CodexTotals>, reset: bool) {
        if self.response_ids.is_empty() {
            return;
        }
        self.counter_watermark = watermark.cloned();
        self.counter_reset = reset;
    }

    /// Counter state an append pass continues from.
    pub(super) fn saved_counters(&self) -> Option<(CodexTotals, bool)> {
        self.counter_watermark
            .clone()
            .map(|watermark| (watermark, self.counter_reset))
    }

    pub(super) fn turn_id(&self) -> Option<&str> {
        self.turn_id.as_deref()
    }

    /// Settle a legacy observation keyed by `usage` against the typed records
    /// since the previous legacy row. `counts` says whether the row counts
    /// tokens. A row that counts from a cumulative `total` covers those
    /// records (rule 1); otherwise an adjacent typed response with a shared
    /// timestamp or cumulative total, or any replay it pairs with, claims it.
    pub(super) fn begin_legacy(
        &mut self,
        turn: Option<&str>,
        usage: &CodexTotals,
        total: Option<&CodexTotals>,
        timestamp: &str,
        counts: bool,
    ) -> LegacyStep {
        let observation = LegacyObservation {
            snapshot: mirror_key(turn, usage, total, Some(timestamp)),
            adjacent: adjacent_keys(turn, usage, total, timestamp),
        };
        // A seeded opening delta represents only the last request. Match its
        // twin normally, but never retract the whole preceding typed batch.
        let opening = total.is_some() && std::mem::take(&mut self.pending_paginated_opening);
        let covers = counts && total.is_some() && !opening;
        let exact = self.mirrored.contains(&observation.snapshot);
        match self.pending.take() {
            Some(PendingTwin::Typed {
                adjacent,
                counted,
                replay,
            }) => {
                let pairs = exact || shares_key(&adjacent, &observation.adjacent);
                if pairs && (replay || !covers) {
                    self.mirrored.insert(observation.snapshot);
                    return LegacyStep::Mirror;
                }
                if covers {
                    return LegacyStep::Count {
                        observation: None,
                        covered: counted,
                    };
                }
            }
            _ if exact => return LegacyStep::Mirror,
            _ => {}
        }
        LegacyStep::Count {
            observation: Some(observation),
            covered: Vec::new(),
        }
    }

    pub(super) fn end_legacy(&mut self) {
        self.pending = None;
    }

    /// Remember a legacy row that counts tokens, so a later typed twin adds
    /// nothing (rule 2). `record` is its counted record when it is in range.
    pub(super) fn note_legacy_row(
        &mut self,
        observation: LegacyObservation,
        offset: i64,
        record: Option<CodexUsageRecord>,
    ) {
        // Exact keys only matter once the rollout writes typed records;
        // legacy-only histories would otherwise grow the cache entry.
        if !self.response_ids.is_empty() {
            self.legacy_rows.insert(observation.snapshot, offset);
        }
        self.pending = Some(PendingTwin::Legacy {
            snapshot: observation.snapshot,
            adjacent: observation.adjacent,
            offset,
            record,
        });
    }

    /// Remember the latest typed response's counted record, so the legacy row
    /// covering it can retract it.
    pub(super) fn note_typed_row(&mut self, row: CountedRow) {
        if let Some(PendingTwin::Typed { counted, .. }) = &mut self.pending {
            counted.push(row);
        }
    }

    /// Conservative serialized size, for the cost cache byte budget.
    pub(crate) fn estimated_bytes(&self) -> usize {
        let text = |value: &Option<String>| value.as_ref().map_or(0, |value| value.len() + 32);
        // A u64 key or i64 offset serializes to at most 20 digits.
        128 + text(&self.thread_id)
            + text(&self.execution_session_id)
            + text(&self.turn_id)
            + (self.response_ids.len() + self.mirrored.len()) * 22
            + self.legacy_rows.len() * 44
            + self
                .pending
                .as_ref()
                .map_or(0, PendingTwin::estimated_bytes)
            + self.counter_watermark.as_ref().map_or(0, |_| 120)
    }

    /// Settle one `token_usage_record` row.
    pub(super) fn observe_typed(
        &mut self,
        obj: &Value,
        current_turn: Option<&str>,
    ) -> TypedOutcome {
        let Some(record) = TypedRecord::parse(obj) else {
            return TypedOutcome::Ignore;
        };
        let owned = self.thread_id.as_deref() == Some(record.thread_id.as_str())
            && record.session_id.as_deref().is_none_or(|session| {
                Some(session)
                    == self
                        .execution_session_id
                        .as_deref()
                        .or(self.thread_id.as_deref())
            });
        if !owned {
            return TypedOutcome::Ignore;
        }
        let turn = record
            .turn_id
            .clone()
            .or_else(|| current_turn.map(str::to_string))
            .or_else(|| self.turn_id.clone());
        let turn = turn.as_deref();
        let timestamp = record.timestamp.as_str();
        let usage = &record.usage;
        let mut keys = vec![
            mirror_key(turn, usage, Some(&record.thread_total), Some(timestamp)),
            mirror_key(turn, usage, None, Some(timestamp)),
        ];
        if let Some(turn_total) = &record.turn_total {
            keys.push(mirror_key(turn, usage, Some(turn_total), Some(timestamp)));
        }
        let adjacent = adjacent_keys(turn, usage, Some(&record.thread_total), timestamp);
        let exact = keys
            .iter()
            .find_map(|key| self.legacy_rows.get(key).map(|offset| (*key, *offset)));
        let (pending, counted) = match self.pending.take() {
            Some(PendingTwin::Legacy {
                snapshot,
                adjacent: legacy,
                offset,
                record,
            }) => (Some((snapshot, legacy, offset, record)), Vec::new()),
            Some(PendingTwin::Typed { counted, .. }) => (None, counted),
            None => (None, Vec::new()),
        };
        let twin = exact.or_else(|| {
            pending
                .as_ref()
                .filter(|(_, legacy, _, _)| shares_key(legacy, &adjacent))
                .map(|(snapshot, _, offset, _)| (*snapshot, *offset))
        });
        let twin = twin.map(|(snapshot, offset)| {
            let record = pending
                .filter(|(_, _, row, _)| *row == offset)
                .and_then(|(_, _, _, record)| record);
            (snapshot, TwinRow { offset, record })
        });
        self.mirrored.extend(keys);
        let replay = !self
            .response_ids
            .insert(digest(&[&record.thread_id, &record.response_id]));
        if let Some((snapshot, twin)) = twin {
            // Rule 2: the counted legacy row stands. Only a replay takes it
            // back (rule 4).
            self.mirrored.insert(snapshot);
            self.legacy_rows.retain(|_, row| *row != twin.offset);
            if replay {
                return TypedOutcome::RetractOnly(twin);
            }
            return TypedOutcome::Ignore;
        }
        self.pending = Some(PendingTwin::Typed {
            adjacent,
            counted,
            replay,
        });
        if replay {
            return TypedOutcome::Ignore;
        }
        TypedOutcome::Count(record.into_request(turn.map(str::to_string)))
    }
}

struct TypedRecord {
    timestamp: String,
    thread_id: String,
    session_id: Option<String>,
    response_id: String,
    turn_id: Option<String>,
    model: Option<String>,
    usage: CodexTotals,
    thread_total: CodexTotals,
    turn_total: Option<CodexTotals>,
}

impl TypedRecord {
    /// Validate a record the way upstream does; anything malformed is
    /// ignored so legacy accounting stays in charge.
    fn parse(obj: &Value) -> Option<Self> {
        let payload = obj.get("payload")?;
        let thread_id = nonempty_json_string(payload.get("thread_id"))?;
        let response_id = nonempty_json_string(payload.get("response_id"))?;
        let timestamp = obj.get("timestamp")?.as_str()?.to_string();
        parse_codex_timestamp(&timestamp)?;
        let usage = request_usage(payload.get("usage")?)?;
        let thread_total = request_usage(payload.get("thread_token_usage")?)?;
        if !at_least(&thread_total, &usage) {
            return None;
        }
        let session_id = nonempty_json_string(payload.get("session_id"));
        if payload.get("session_id").is_some() && session_id.is_none() {
            return None;
        }
        let turn_total = payload
            .get("turn_token_usage")
            .and_then(request_usage)
            .filter(|total| at_least(total, &usage));
        Some(Self {
            timestamp,
            thread_id,
            session_id,
            response_id,
            turn_id: codex_turn_id(payload).map(str::to_string),
            model: nonempty_json_string(payload.get("model")),
            usage,
            thread_total,
            turn_total,
        })
    }

    /// The request, attributed to `turn_id`: the record's own turn, or the
    /// open turn it was matched under.
    fn into_request(self, turn_id: Option<String>) -> TypedRequest {
        TypedRequest {
            timestamp: self.timestamp,
            turn_id,
            model: self.model,
            usage: self.usage,
        }
    }
}

impl PendingTwin {
    fn estimated_bytes(&self) -> usize {
        let record_bytes = |record: &CodexUsageRecord| {
            256 + record.day_key.len()
                + record.model.len()
                + record.turn_id.as_ref().map_or(0, String::len)
        };
        160 + match self {
            Self::Typed { counted, .. } => {
                counted.iter().map(|row| record_bytes(&row.record)).sum()
            }
            Self::Legacy { record, .. } => record.as_ref().map_or(0, record_bytes),
        }
    }
}

/// Request usage: non-negative integers, cached within input and reasoning
/// within output. A present but malformed field rejects the record.
fn request_usage(usage: &Value) -> Option<CodexTotals> {
    let field = |key: &str| -> Option<Option<i64>> {
        match usage.get(key) {
            None => Some(None),
            Some(value) => value.as_i64().filter(|count| *count >= 0).map(Some),
        }
    };
    let input = field("input_tokens")??;
    let output = field("output_tokens")??;
    let cached = field("cached_input_tokens")?.unwrap_or(0);
    let reasoning = field("reasoning_output_tokens")?.unwrap_or(0);
    if cached > input || reasoning > output || input.checked_add(output).is_none() {
        return None;
    }
    Some(CodexTotals {
        input,
        cached,
        output,
        reasoning: Some(reasoning),
    })
}

fn at_least(total: &CodexTotals, usage: &CodexTotals) -> bool {
    total.input >= usage.input && total.cached >= usage.cached && total.output >= usage.output
}

/// Keys that pair neighbouring observations: the same request size with the
/// same timestamp, or with the same cumulative total. Request size alone
/// never pairs two observations.
fn adjacent_keys(
    turn: Option<&str>,
    usage: &CodexTotals,
    total: Option<&CodexTotals>,
    timestamp: &str,
) -> Vec<u64> {
    let mut keys = vec![mirror_key(turn, usage, None, Some(timestamp))];
    if let Some(total) = total {
        keys.push(mirror_key(turn, usage, Some(total), None));
    }
    keys
}

fn shares_key(left: &[u64], right: &[u64]) -> bool {
    left.iter().any(|key| right.contains(key))
}

fn mirror_key(
    turn: Option<&str>,
    usage: &CodexTotals,
    total: Option<&CodexTotals>,
    timestamp: Option<&str>,
) -> u64 {
    let count = |value: i64| value.to_string();
    let total_part = |pick: fn(&CodexTotals) -> i64| total.map(pick).map(count).unwrap_or_default();
    digest(&[
        turn.unwrap_or_default(),
        &count(usage.input),
        &count(usage.cached),
        &count(usage.output),
        &count(usage.reasoning.unwrap_or(0)),
        &total_part(|total| total.input),
        &total_part(|total| total.cached),
        &total_part(|total| total.output),
        timestamp.unwrap_or_default(),
    ])
}

/// A stable 64-bit digest of length-framed parts.
fn digest(parts: &[&str]) -> u64 {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    let bytes = hasher.finalize();
    u64::from_le_bytes(bytes[..8].try_into().expect("SHA-256 has 32 bytes"))
}
