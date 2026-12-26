use super::helpers::*;
use super::request_ledger::{
    CodexRequestLedgerState, CountedRow, LegacyObservation, LegacyStep, TypedOutcome,
    is_ledger_candidate,
};
use super::{
    CodexForkParseResume, CodexForkResumeState, CodexTotals, CodexUsageRecord, CostUsageDayRange,
};
use crate::core::CostUsagePricing;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;

pub(super) struct CodexParserState {
    pub(super) current_model: Option<String>,
    /// Turn opened by the latest `task_started` event; token rows inherit it.
    current_turn_id: Option<String>,
    pub(super) previous_totals: Option<CodexTotals>,
    /// High watermark of observed cumulative totals (never lowered). Used for
    /// Ultra interleaved-lineage containment (issue #2037 Phase 1).
    totals_watermark: Option<CodexTotals>,
    /// Latched once any cumulative component drops below the watermark.
    saw_interleaved_totals: bool,
    pub(super) records: Vec<(CodexUsageRecord, i64)>,
    /// Full request input of each counted row that carried `last_token_usage`,
    /// keyed by the source end offset of its line.
    pub(super) full_request_inputs: HashMap<i64, i64>,
    /// Records an earlier pass counted that this pass retracted, with the
    /// source end offsets of their rows.
    pub(super) retracted: Vec<(CodexUsageRecord, i64)>,
    pub(super) previous_token_timestamp: Option<String>,
    /// First token timestamp seen by this parse. A fork uses it to prove that
    /// its inherited origin is still the counter state at a descendant's
    /// cutoff. Resumed non-fork parses do not observe the whole prefix.
    pub(super) first_token_timestamp: Option<String>,
    previous_token_timestamp_parsed: Option<DateTime<chrono::FixedOffset>>,
    pub(super) token_timestamps_monotonic: Option<bool>,
    pub(super) token_timestamp_comparisons: u64,
    pub(super) fork_baseline: Option<CodexTotals>,
    fork_timestamp: Option<String>,
    pub(super) remaining_inherited_totals: Option<CodexTotals>,
    paginated_continuation: bool,
    paginated_baseline_checked: bool,
    replay_skipped: bool,
    replay_above_baseline: bool,
    pub(super) fork_baseline_ambiguous: bool,
    fork_baseline_inference: Option<ForkBaselineInference>,
    /// Parent baseline a parent-baseline fork parse started from.
    fork_parse_baseline: Option<CodexTotals>,
    /// Owned typed-request accounting; `None` keeps fork parses legacy-only.
    pub(super) request_ledger: Option<CodexRequestLedgerState>,
    /// Lowest and highest scan-window day keys tested against the narrow range.
    pub(super) scan_day_bounds: Option<(String, String)>,
    /// Latest day of any token row, typed or legacy, whatever the range.
    pub(super) last_row_day: Option<String>,
}

pub(crate) enum CodexParseMode {
    /// Resume from `start_offset` with the timestamp-order state of an already
    /// decoded prefix. A known prefix only pays for the append boundary and
    /// newly read token events; an unknown legacy prefix is intentionally
    /// rejected by the caller and should be parsed from zero.
    Standard {
        start_offset: i64,
        initial_model: Option<String>,
        initial_totals: Option<CodexTotals>,
        previous_token_timestamp: Option<String>,
        token_timestamps_monotonic: Option<bool>,
        /// Typed-request state of the decoded prefix (upstream #4195);
        /// `None` disables typed-request accounting.
        request_ledger: Option<CodexRequestLedgerState>,
    },
    /// Parse a forked child from byte zero with a parent cumulative baseline.
    /// Kept separate from append-resume parsing so non-fork semantics remain
    /// unchanged.
    ParentBaseline {
        baseline: CodexTotals,
        paginated_continuation: bool,
        remaining_inherited_totals: Option<CodexTotals>,
        fork_timestamp: Option<String>,
    },
    /// Continue an unfinished `ParentBaseline` parse at its saved cursor.
    /// Upstream 0.67.0 resumes a resolved fork the same way instead of
    /// rereading its prefix.
    ResumeParentBaseline(CodexForkParseResume),
    InferSubagent {
        start_ordinal: Option<i64>,
    },
}

impl CodexParseMode {
    pub(super) fn start_offset(&self) -> i64 {
        match self {
            Self::Standard { start_offset, .. } => *start_offset,
            Self::ResumeParentBaseline(resume) => resume.start_offset,
            Self::ParentBaseline { .. } | Self::InferSubagent { .. } => 0,
        }
    }
}

#[derive(Debug)]
struct ForkBaselineInference {
    explicit_start_ordinal: Option<i64>,
    baseline: Option<CodexTotals>,
    boundary_open: bool,
    inherited_opening: bool,
    missing_explicit_ordinal: bool,
    locally_confirmed: bool,
    resolved: bool,
}

enum ForkBaselineDecision {
    SkipCopiedPrefix,
    ProcessWithBaseline(CodexTotals),
}

impl ForkBaselineInference {
    fn new(explicit_start_ordinal: Option<i64>) -> Self {
        Self {
            explicit_start_ordinal,
            baseline: explicit_start_ordinal.map(|_| CodexTotals {
                input: 0,
                cached: 0,
                output: 0,
                reasoning: None,
            }),
            boundary_open: false,
            inherited_opening: false,
            missing_explicit_ordinal: false,
            locally_confirmed: false,
            resolved: false,
        }
    }

    fn confirm_local_resolution(&mut self) {
        if !self.missing_explicit_ordinal {
            self.locally_confirmed = true;
        }
    }

    fn mark_missing_explicit_ordinal(&mut self) {
        self.missing_explicit_ordinal = true;
        self.locally_confirmed = false;
    }

    fn observe_non_token(&mut self, obj: &Value) {
        if obj.get("type").and_then(Value::as_str) == Some("turn_context") && self.inherited_opening
        {
            self.boundary_open = true;
        }
    }

    fn observe_token(&mut self, obj: &Value) -> ForkBaselineDecision {
        let Some(payload) = token_count_payload(obj) else {
            return ForkBaselineDecision::SkipCopiedPrefix;
        };
        let Some(info) = payload.get("info") else {
            return ForkBaselineDecision::SkipCopiedPrefix;
        };
        let Some(total_usage) = info.get("total_token_usage") else {
            return ForkBaselineDecision::SkipCopiedPrefix;
        };
        let Some(last_usage) = info.get("last_token_usage") else {
            return ForkBaselineDecision::SkipCopiedPrefix;
        };
        let total = read_token_totals(total_usage);
        let last = read_token_totals(last_usage);
        let ordinal = obj.get("ordinal").and_then(Value::as_i64);

        if self.explicit_start_ordinal.is_some() && ordinal.is_none() {
            self.mark_missing_explicit_ordinal();
            if !self.boundary_open {
                self.baseline = Some(total);
            }
            return ForkBaselineDecision::SkipCopiedPrefix;
        }

        if let Some(start) = self.explicit_start_ordinal
            && !self.boundary_open
        {
            let ordinal = ordinal.expect("missing explicit ordinals return above");
            if ordinal < start {
                self.baseline = Some(total);
                return ForkBaselineDecision::SkipCopiedPrefix;
            }
            self.boundary_open = true;
        } else if self.baseline.is_none() {
            if totals_contain_usage(&total) && !totals_contain_usage(&last) {
                self.baseline = Some(total);
                self.inherited_opening = true;
                self.confirm_local_resolution();
            }
            return ForkBaselineDecision::SkipCopiedPrefix;
        } else if !self.boundary_open {
            let changed = self
                .baseline
                .as_ref()
                .is_some_and(|baseline| baseline != &total);
            if self.inherited_opening && changed && totals_contain_usage(&last) {
                self.boundary_open = true;
            } else {
                return ForkBaselineDecision::SkipCopiedPrefix;
            }
        }

        let baseline = self.baseline.clone().unwrap_or(CodexTotals {
            input: 0,
            cached: 0,
            output: 0,
            reasoning: None,
        });
        if total == baseline {
            return ForkBaselineDecision::SkipCopiedPrefix;
        }
        let copied_snapshot =
            totals_contain_usage(&baseline) && total == last && totals_at_least(&total, &baseline);
        if copied_snapshot {
            self.baseline = Some(total);
            self.confirm_local_resolution();
            return ForkBaselineDecision::SkipCopiedPrefix;
        }

        let owned_baseline = totals_delta(&last, &total);
        self.baseline = Some(owned_baseline.clone());
        self.confirm_local_resolution();
        self.resolved = true;
        ForkBaselineDecision::ProcessWithBaseline(owned_baseline)
    }
}

fn totals_contain_usage(totals: &CodexTotals) -> bool {
    totals.input > 0 || totals.cached > 0 || totals.output > 0
}

fn totals_at_least(total: &CodexTotals, baseline: &CodexTotals) -> bool {
    total.input >= baseline.input
        && total.cached >= baseline.cached
        && total.output >= baseline.output
}

fn totals_delta(last: &CodexTotals, total: &CodexTotals) -> CodexTotals {
    CodexTotals {
        input: total.input.saturating_sub(last.input).max(0),
        cached: total.cached.saturating_sub(last.cached).max(0),
        output: total.output.saturating_sub(last.output).max(0),
        reasoning: subtract_optional(total.reasoning, last.reasoning),
    }
}

impl CodexParserState {
    /// Track the day keys the narrow range would filter but the scan window keeps,
    /// so the caller can tell whether the narrow and wide parses can differ.
    fn note_scan_day(&mut self, range: &CostUsageDayRange, day_key: &str) {
        if day_key < range.scan_since_key.as_str() || day_key > range.scan_until_key.as_str() {
            return;
        }
        if let Some((low, high)) = self.scan_day_bounds.as_mut() {
            if day_key < low.as_str() {
                *low = day_key.to_string();
            }
            if day_key > high.as_str() {
                *high = day_key.to_string();
            }
        } else {
            self.scan_day_bounds = Some((day_key.to_string(), day_key.to_string()));
        }
    }

    /// Note the day of a token row before any range or ownership filter.
    fn note_row_day(&mut self, day_key: &str) {
        if self
            .last_row_day
            .as_deref()
            .is_none_or(|last| day_key > last)
        {
            self.last_row_day = Some(day_key.to_string());
        }
    }

    pub(super) fn from_mode(mut mode: CodexParseMode) -> Self {
        let fork_parse_baseline = match &mode {
            CodexParseMode::ParentBaseline { baseline, .. } => Some(baseline.clone()),
            _ => None,
        };
        let request_ledger = match &mut mode {
            CodexParseMode::Standard { request_ledger, .. } => request_ledger.take(),
            _ => None,
        };
        let (
            initial_model,
            initial_totals,
            previous_token_timestamp,
            token_timestamps_monotonic,
            fork_baseline,
            paginated_continuation,
            remaining_inherited_totals,
            fork_timestamp,
            fork_baseline_inference,
        ) = match mode {
            CodexParseMode::Standard {
                initial_model,
                initial_totals,
                previous_token_timestamp,
                token_timestamps_monotonic,
                ..
            } => (
                initial_model,
                initial_totals,
                previous_token_timestamp,
                token_timestamps_monotonic,
                None,
                false,
                None,
                None,
                None,
            ),
            CodexParseMode::ParentBaseline {
                baseline,
                paginated_continuation,
                remaining_inherited_totals,
                fork_timestamp,
            } => {
                let remaining_inherited_totals =
                    remaining_inherited_totals.or_else(|| Some(baseline.clone()));
                (
                    None,
                    Some(baseline.clone()),
                    None,
                    None,
                    Some(baseline),
                    paginated_continuation,
                    remaining_inherited_totals,
                    fork_timestamp,
                    None,
                )
            }
            CodexParseMode::ResumeParentBaseline(resume) => return Self::resume_fork(resume),
            CodexParseMode::InferSubagent { start_ordinal } => (
                None,
                None,
                None,
                None,
                None,
                false,
                None,
                None,
                Some(ForkBaselineInference::new(start_ordinal)),
            ),
        };
        let previous_token_timestamp_parsed = previous_token_timestamp
            .as_deref()
            .and_then(parse_rfc3339_timestamp);
        let saved_counters = request_ledger
            .as_ref()
            .and_then(CodexRequestLedgerState::saved_counters);
        let (totals_watermark, saw_interleaved_totals) = match saved_counters {
            Some((watermark, reset)) => (Some(watermark), reset),
            None => (initial_totals.clone(), false),
        };
        Self {
            current_model: initial_model,
            current_turn_id: None,
            previous_totals: initial_totals,
            totals_watermark,
            saw_interleaved_totals,
            records: Vec::new(),
            full_request_inputs: HashMap::new(),
            retracted: Vec::new(),
            previous_token_timestamp,
            first_token_timestamp: None,
            previous_token_timestamp_parsed,
            // A parser always validates a fresh prefix.  `None` is only an
            // input marker for the legacy-cache path, not an output state.
            token_timestamps_monotonic: Some(token_timestamps_monotonic.unwrap_or(true)),
            token_timestamp_comparisons: 0,
            fork_baseline,
            fork_timestamp,
            remaining_inherited_totals,
            paginated_continuation,
            paginated_baseline_checked: false,
            replay_skipped: false,
            replay_above_baseline: false,
            fork_baseline_ambiguous: false,
            fork_baseline_inference,
            fork_parse_baseline,
            request_ledger,
            scan_day_bounds: None,
            last_row_day: None,
        }
    }

    /// Restore an unfinished fork parse at its saved cursor. A resumable parse
    /// never latched an ambiguous baseline: that result is cached unresolved.
    fn resume_fork(resume: CodexForkParseResume) -> Self {
        let CodexForkParseResume {
            start_offset,
            paginated_continuation,
            inherited_totals,
            remaining_inherited_totals,
            fork_timestamp,
            last_model,
            last_totals,
            last_token_timestamp,
            first_token_timestamp,
            token_timestamps_monotonic,
            state,
        } = resume;
        let mut parser = Self::from_mode(CodexParseMode::Standard {
            start_offset,
            initial_model: last_model,
            initial_totals: Some(last_totals),
            previous_token_timestamp: last_token_timestamp,
            token_timestamps_monotonic,
            request_ledger: None,
        });
        parser.totals_watermark = state.totals_watermark;
        parser.saw_interleaved_totals = state.saw_interleaved_totals;
        parser.first_token_timestamp = first_token_timestamp;
        parser.fork_baseline = Some(inherited_totals);
        parser.fork_timestamp = fork_timestamp;
        // Kept verbatim: `None` means the inherited counters are used up.
        parser.remaining_inherited_totals = remaining_inherited_totals;
        parser.paginated_continuation = paginated_continuation;
        parser.paginated_baseline_checked = state.paginated_baseline_checked;
        parser.replay_skipped = state.replay_skipped.unwrap_or(false);
        parser.replay_above_baseline = state.replay_above_baseline.unwrap_or(false);
        parser.fork_parse_baseline = Some(state.parse_baseline);
        parser
    }

    /// State a later pass needs to continue this parent-baseline fork parse.
    pub(super) fn fork_resume_state(&self) -> Option<CodexForkResumeState> {
        Some(CodexForkResumeState {
            parse_baseline: self.fork_parse_baseline.clone()?,
            totals_watermark: self.totals_watermark.clone(),
            saw_interleaved_totals: self.saw_interleaved_totals,
            paginated_baseline_checked: self.paginated_baseline_checked,
            replay_skipped: Some(self.replay_skipped),
            replay_above_baseline: Some(self.replay_above_baseline),
        })
    }

    /// The typed-request state to persist after this pass.
    pub(super) fn finish_request_ledger(&mut self) -> Option<CodexRequestLedgerState> {
        let mut ledger = self.request_ledger.take()?;
        ledger.save_counters(self.totals_watermark.as_ref(), self.saw_interleaved_totals);
        Some(ledger)
    }

    pub(super) fn fork_baseline_locally_resolved(&self) -> bool {
        self.fork_baseline_inference
            .as_ref()
            .is_some_and(|inference| inference.locally_confirmed)
    }

    pub(super) fn process_line_with_source_offset(
        &mut self,
        line: &str,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) {
        if self
            .fork_baseline_inference
            .as_ref()
            .is_some_and(|inference| !inference.resolved)
        {
            let Ok(obj) = serde_json::from_str::<Value>(line) else {
                return;
            };
            if token_count_payload(&obj).is_some() {
                let decision = self
                    .fork_baseline_inference
                    .as_mut()
                    .expect("inference exists")
                    .observe_token(&obj);
                let ForkBaselineDecision::ProcessWithBaseline(baseline) = decision else {
                    return;
                };
                self.fork_baseline = Some(baseline.clone());
                self.remaining_inherited_totals = Some(baseline.clone());
                self.previous_totals = Some(baseline.clone());
                self.totals_watermark = Some(baseline);
            } else {
                self.fork_baseline_inference
                    .as_mut()
                    .expect("inference exists")
                    .observe_non_token(&obj);
                if obj.get("type").and_then(Value::as_str) == Some("turn_context") {
                    self.update_current_model(&obj);
                }
                return;
            }
        }

        if self.process_ledger_line(line, range, source_end_offset) {
            return;
        }

        let event_candidate = is_candidate_codex_line(line);
        if event_candidate
            && self
                .fork_baseline_inference
                .as_ref()
                .is_some_and(|inference| {
                    inference.resolved && inference.explicit_start_ordinal.is_some()
                })
        {
            let Ok(obj) = serde_json::from_str::<Value>(line) else {
                return;
            };
            if token_count_payload(&obj).is_some()
                && obj.get("ordinal").and_then(Value::as_i64).is_none()
            {
                self.fork_baseline_inference
                    .as_mut()
                    .expect("resolved inference exists")
                    .mark_missing_explicit_ordinal();
                return;
            }
        }
        // Event candidacy is only a fast-path hint. It must not suppress the
        // independent bare-usage record family when a model value happens to
        // contain an event marker such as "turn_context".
        let bare_candidate = line.contains("\"usage\"");
        if !event_candidate && !bare_candidate {
            return;
        }

        if event_candidate && let Some(event) = parse_codex_fast_event(line) {
            self.process_fast_event(event, range, source_end_offset);
            return;
        }

        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            return;
        };

        if bare_candidate {
            if obj.get("type").is_some() {
                return;
            }
            let parsed_timestamp = obj
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_codex_timestamp);
            if let Some(timestamp) = obj.get("timestamp").and_then(Value::as_str) {
                // Timestamp order is a property of the whole native file,
                // including usage records outside the requested day window.
                self.observe_token_timestamp(timestamp, parsed_timestamp.as_ref());
            }
            let raw_day_key = parsed_timestamp.as_ref().map(ParsedCodexTimestamp::day_key);
            if let Some(raw_day_key) = &raw_day_key {
                self.note_row_day(raw_day_key);
                self.note_scan_day(range, raw_day_key);
            }
            let day_key = raw_day_key
                .filter(|day_key| {
                    CostUsageDayRange::is_in_range(day_key, &range.since_key, &range.until_key)
                })
                .or_else(|| {
                    self.records
                        .last()
                        .map(|(record, _)| record.day_key.clone())
                });
            let Some(day_key) = day_key else {
                return;
            };
            if let Some((totals, model)) = bare_usage_totals(&obj) {
                let model = self
                    .current_model
                    .as_deref()
                    .and_then(model_evidence)
                    .or(model.as_deref().and_then(model_evidence))
                    .unwrap_or(CostUsagePricing::CODEX_UNATTRIBUTED_MODEL)
                    .to_string();
                self.record_usage(
                    range,
                    day_key,
                    parsed_timestamp.as_ref().and_then(|timestamp| {
                        timestamp.parsed.map(|value| value.with_timezone(&Utc))
                    }),
                    &model,
                    totals.input,
                    totals.cached,
                    totals.output,
                    totals.reasoning,
                    self.current_turn_id.clone(),
                    source_end_offset,
                );
            }
            return;
        }

        if event_payload_type(&obj) == Some("task_started") {
            // A turn boundary is not a usage row, so it applies regardless of
            // the requested day window.
            let payload = obj.get("payload").or_else(|| obj.get("event_msg"));
            self.current_turn_id = payload
                .and_then(|payload| {
                    codex_turn_id(payload).or_else(|| {
                        payload
                            .get("id")
                            .and_then(Value::as_str)
                            .and_then(model_evidence)
                    })
                })
                .map(str::to_string);
            if let Some(ledger) = self.request_ledger.as_mut() {
                ledger.observe_turn(self.current_turn_id.as_deref(), false);
            }
            return;
        }
        if obj.get("type").and_then(Value::as_str) == Some("turn_context")
            && let Some(ledger) = self.request_ledger.as_mut()
        {
            let turn_id = obj.get("payload").and_then(codex_turn_id);
            ledger.observe_turn(turn_id, true);
        }

        let is_token_count = token_count_payload(&obj).is_some();
        let parsed_timestamp = obj
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_codex_timestamp);
        if is_token_count && let Some(timestamp) = obj.get("timestamp").and_then(Value::as_str) {
            // Timestamp order is a property of the whole native file, not
            // only the requested display window. Validate it before the
            // range filter so a cached prefix remains safe to extend.
            self.observe_token_timestamp(timestamp, parsed_timestamp.as_ref());
        }
        let raw_day_key = parsed_timestamp.as_ref().map(ParsedCodexTimestamp::day_key);
        if let Some(raw_day_key) = &raw_day_key {
            if is_token_count {
                self.note_row_day(raw_day_key);
            }
            self.note_scan_day(range, raw_day_key);
        }
        let Some(day_key) = raw_day_key.filter(|day_key| {
            CostUsageDayRange::is_in_range(day_key, &range.since_key, &range.until_key)
        }) else {
            return;
        };
        if obj.get("type").and_then(|v| v.as_str()) == Some("turn_context") {
            self.update_current_model(&obj);
        }

        if is_token_count {
            self.record_token_count(
                &obj,
                day_key,
                parsed_timestamp
                    .as_ref()
                    .and_then(|timestamp| timestamp.parsed.map(|value| value.with_timezone(&Utc))),
                range,
                source_end_offset,
            );
        }
    }

    fn process_fast_event(
        &mut self,
        event: CodexFastEvent<'_>,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) {
        match event {
            CodexFastEvent::TurnContext { model, turn_id } => {
                // Explicit blank model evidence clears stale turn context.
                if let Some(raw) = model {
                    self.current_model = model_evidence(raw).map(str::to_string);
                }
                if let Some(ledger) = self.request_ledger.as_mut() {
                    ledger.observe_turn(turn_id, true);
                }
            }
            CodexFastEvent::TaskStarted { turn_id } => {
                self.current_turn_id = turn_id.map(str::to_string);
                if let Some(ledger) = self.request_ledger.as_mut() {
                    ledger.observe_turn(turn_id, false);
                }
            }
            CodexFastEvent::TokenCount {
                timestamp,
                payload,
                root_model,
            } => {
                let parsed_timestamp = parse_codex_timestamp(timestamp);
                self.observe_token_timestamp(timestamp, parsed_timestamp.as_ref());
                let Some(parsed_timestamp) = parsed_timestamp else {
                    return;
                };
                let day_key = parsed_timestamp.day_key();
                self.note_row_day(&day_key);
                self.note_scan_day(range, &day_key);
                if !CostUsageDayRange::is_in_range(&day_key, &range.since_key, &range.until_key) {
                    return;
                }
                self.record_fast_token_count(
                    payload,
                    root_model,
                    timestamp,
                    day_key,
                    parsed_timestamp
                        .parsed
                        .map(|value| value.with_timezone(&Utc)),
                    range,
                    source_end_offset,
                );
            }
        }
    }

    fn update_current_model(&mut self, obj: &Value) {
        let candidates = [
            obj.get("model").and_then(|v| v.as_str()),
            obj.get("payload")
                .and_then(|payload| payload.get("model"))
                .and_then(|v| v.as_str()),
            obj.get("payload")
                .and_then(|payload| payload.get("model_name"))
                .and_then(|v| v.as_str()),
            obj.get("payload")
                .and_then(|payload| payload.get("info"))
                .and_then(|info| info.get("model"))
                .and_then(|v| v.as_str()),
            obj.get("payload")
                .and_then(|payload| payload.get("info"))
                .and_then(|info| info.get("model_name"))
                .and_then(|v| v.as_str()),
        ];
        // Only rewrite current_model when the turn_context actually carries a
        // model field (including blank, which clears stale attribution).
        let has_key = candidates.iter().any(|c| c.is_some());
        if !has_key {
            return;
        }
        self.current_model = candidates
            .into_iter()
            .flatten()
            .find_map(model_evidence)
            .map(str::to_string);
    }

    fn record_token_count(
        &mut self,
        obj: &Value,
        day_key: String,
        timestamp: Option<DateTime<Utc>>,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) {
        let Some(payload) = token_count_payload(obj) else {
            return;
        };
        let Some((delta_input, delta_cached, delta_output, reasoning)) = self.token_deltas(payload)
        else {
            self.end_legacy_observation();
            return;
        };
        let info = payload.get("info");
        let observation = match self.legacy_verdict(
            codex_turn_id(payload),
            info.and_then(|info| info.get("last_token_usage"))
                .map(read_token_totals),
            info.and_then(|info| info.get("total_token_usage"))
                .map(read_token_totals),
            obj.get("timestamp")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            (delta_input, delta_cached, delta_output, reasoning),
        ) {
            LegacyVerdict::Mirror => return,
            LegacyVerdict::Count(observation) => observation,
        };
        if delta_input == 0 && delta_cached == 0 && delta_output == 0 {
            return;
        }

        let model = self.resolve_token_model(info, payload, obj);
        let turn_id = codex_turn_id(payload)
            .map(str::to_string)
            .or_else(|| self.current_turn_id.clone());
        let counted = self.record_usage(
            range,
            day_key,
            timestamp,
            &model,
            delta_input,
            delta_cached,
            delta_output,
            reasoning,
            turn_id,
            source_end_offset,
        );
        if counted {
            let last = info.and_then(|info| info.get("last_token_usage"));
            let full_input = last.and_then(|last| last.get("input_tokens")?.as_i64());
            self.note_full_request_input(full_input, source_end_offset);
        }
        self.note_legacy_row(counted, observation, source_end_offset);
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the fast path forwards the decoded event fields without re-parsing the line"
    )]
    fn record_fast_token_count(
        &mut self,
        payload: CodexFastPayload<'_>,
        root_model: Option<&str>,
        timestamp_text: &str,
        day_key: String,
        timestamp: Option<DateTime<Utc>>,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) {
        let Some((delta_input, delta_cached, delta_output, reasoning)) =
            self.fast_token_deltas(&payload)
        else {
            self.end_legacy_observation();
            return;
        };
        let info = payload.info.as_ref();
        let observation = match self.legacy_verdict(
            payload
                .turn_id
                .or_else(|| info.and_then(|info| info.turn_id))
                .and_then(model_evidence),
            info.and_then(|info| info.last_token_usage)
                .map(codex_totals_from_fast),
            info.and_then(|info| info.total_token_usage)
                .map(codex_totals_from_fast),
            timestamp_text,
            (delta_input, delta_cached, delta_output, reasoning),
        ) {
            LegacyVerdict::Mirror => return,
            LegacyVerdict::Count(observation) => observation,
        };
        if delta_input == 0 && delta_cached == 0 && delta_output == 0 {
            return;
        }

        let event_model = payload
            .info
            .as_ref()
            .and_then(|info| info.model.or(info.model_name))
            .or(payload.model)
            .or(root_model)
            .and_then(model_evidence);
        // Prefer current turn_context model over a conflicting event model,
        // matching upstream precedence. Fall back to unattributed (not gpt-5).
        let model = self
            .current_model
            .as_deref()
            .and_then(model_evidence)
            .or(event_model)
            .unwrap_or(CostUsagePricing::CODEX_UNATTRIBUTED_MODEL)
            .to_string();
        let turn_id = payload
            .turn_id
            .or_else(|| payload.info.as_ref().and_then(|info| info.turn_id))
            .and_then(model_evidence)
            .map(str::to_string)
            .or_else(|| self.current_turn_id.clone());
        let counted = self.record_usage(
            range,
            day_key,
            timestamp,
            &model,
            delta_input,
            delta_cached,
            delta_output,
            reasoning,
            turn_id,
            source_end_offset,
        );
        if counted {
            let last = info.and_then(|info| info.last_token_usage);
            let full_input = last.and_then(|last| last.input_tokens);
            self.note_full_request_input(full_input, source_end_offset);
        }
        self.note_legacy_row(counted, observation, source_end_offset);
    }

    /// Records the full input a counted row states for its request. A row without a
    /// usable count is left out, so its request keeps whole-total pricing.
    fn note_full_request_input(&mut self, full_input: Option<i64>, source_end_offset: i64) {
        if let Some(input) = full_input.filter(|input| *input >= 0) {
            self.full_request_inputs.insert(source_end_offset, input);
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "record construction mirrors the persisted token fields without changing parser state semantics"
    )]
    fn record_usage(
        &mut self,
        range: &CostUsageDayRange,
        day_key: String,
        timestamp: Option<DateTime<Utc>>,
        model: &str,
        input: i64,
        cached: i64,
        output: i64,
        reasoning: Option<i64>,
        turn_id: Option<String>,
        source_end_offset: i64,
    ) -> bool {
        self.note_scan_day(range, &day_key);
        if !CostUsageDayRange::is_in_range(&day_key, &range.since_key, &range.until_key) {
            return false;
        }
        self.records.push((
            CodexUsageRecord {
                day_key,
                timestamp,
                model: CostUsagePricing::normalize_codex_model(model),
                input,
                cached: cached.min(input),
                output,
                reasoning: clamp_reasoning(reasoning, output),
                turn_id,
            },
            source_end_offset,
        ));
        true
    }

    /// Handle a `token_usage_record` row, or the `session_meta` row that names
    /// the owning identities. Returns false for every other row.
    fn process_ledger_line(
        &mut self,
        line: &str,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) -> bool {
        if !self
            .request_ledger
            .as_ref()
            .is_some_and(|ledger| is_ledger_candidate(ledger, line))
        {
            return false;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        match obj.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                if let Some(ledger) = self.request_ledger.as_mut() {
                    ledger.observe_session_meta(&obj);
                    // A paginated file can start with a nonzero counter even
                    // without a billing parent. Seed only its first delta.
                    let payload = &obj["payload"];
                    let continuation = payload["history_mode"] == "paginated"
                        && payload["thread_source"] == "user"
                        && payload["history_base"]["thread_id"].is_string()
                        && payload.get("forked_from_id").is_none();
                    if self.previous_totals.is_none()
                        && (super::paginated_guardian(payload) || continuation)
                    {
                        ledger.pending_paginated_opening = true;
                    }
                }
                true
            }
            Some("token_usage_record") => {
                self.record_typed_request(&obj, range, source_end_offset);
                true
            }
            _ => false,
        }
    }

    /// Count an owned typed request once at its own timestamp, unless a
    /// counted legacy row already covers it.
    fn record_typed_request(
        &mut self,
        obj: &Value,
        range: &CostUsageDayRange,
        source_end_offset: i64,
    ) {
        if let Some(timestamp) = obj
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_codex_timestamp)
        {
            self.note_row_day(&timestamp.day_key());
        }
        let current_turn = self.current_turn_id.clone();
        let Some(ledger) = self.request_ledger.as_mut() else {
            return;
        };
        let request = match ledger.observe_typed(obj, current_turn.as_deref()) {
            TypedOutcome::Ignore => return,
            TypedOutcome::RetractOnly(twin) => {
                self.retract(twin.offset, twin.record);
                return;
            }
            TypedOutcome::Count(request) => request,
        };
        let Some(timestamp) = parse_codex_timestamp(&request.timestamp) else {
            return;
        };
        let day_key = timestamp.day_key();
        self.note_scan_day(range, &day_key);
        if !CostUsageDayRange::is_in_range(&day_key, &range.since_key, &range.until_key) {
            return;
        }
        let model = request
            .model
            .as_deref()
            .and_then(model_evidence)
            .or_else(|| self.current_model.as_deref().and_then(model_evidence))
            .unwrap_or(CostUsagePricing::CODEX_UNATTRIBUTED_MODEL)
            .to_string();
        let usage = request.usage;
        let counted = self.record_usage(
            range,
            day_key,
            timestamp.parsed.map(|value| value.with_timezone(&Utc)),
            &model,
            usage.input,
            usage.cached,
            usage.output,
            usage.reasoning,
            request.turn_id,
            source_end_offset,
        );
        if counted
            && let Some(ledger) = self.request_ledger.as_mut()
            && let Some((record, _)) = self.records.last()
        {
            ledger.note_typed_row(CountedRow {
                offset: source_end_offset,
                record: record.clone(),
            });
        }
    }

    /// Take back the counted record of the line ending at `offset`: from this
    /// pass, or from an earlier pass when its `record` is known.
    fn retract(&mut self, offset: i64, record: Option<CodexUsageRecord>) -> bool {
        if self.retract_record(offset) {
            return true;
        }
        let Some(record) = record else {
            return false;
        };
        self.retracted.push((record, offset));
        true
    }

    /// Remove the record produced by the line ending at `offset`, if this pass
    /// produced one. Records are pushed in line order, so offsets are sorted.
    fn retract_record(&mut self, offset: i64) -> bool {
        match self
            .records
            .binary_search_by_key(&offset, |(_, source_offset)| *source_offset)
        {
            Ok(index) => {
                self.records.remove(index);
                true
            }
            Err(_) => false,
        }
    }

    /// Settle a legacy observation against the typed records before it.
    /// Counters have already advanced, so a mirrored observation only skips
    /// its row. A row that counts from a cumulative total retracts the typed
    /// records it covers, in this pass or an earlier one, so the legacy
    /// counters alone account for them. Neither depends on the scanned range.
    fn legacy_verdict(
        &mut self,
        event_turn: Option<&str>,
        last: Option<CodexTotals>,
        total: Option<CodexTotals>,
        timestamp: &str,
        (input, cached, output, reasoning): (i64, i64, i64, Option<i64>),
    ) -> LegacyVerdict {
        let current_turn = self.current_turn_id.as_deref();
        let Some(ledger) = self.request_ledger.as_mut() else {
            return LegacyVerdict::Count(None);
        };
        let turn = event_turn
            .or(current_turn)
            .or(ledger.turn_id())
            .map(str::to_string);
        if total.is_some() && last.is_none() {
            ledger.pending_paginated_opening = false;
        }
        let usage = last.unwrap_or(CodexTotals {
            input,
            cached,
            output,
            reasoning,
        });
        let counts = input != 0 || cached != 0 || output != 0;
        match ledger.begin_legacy(turn.as_deref(), &usage, total.as_ref(), timestamp, counts) {
            LegacyStep::Mirror => LegacyVerdict::Mirror,
            LegacyStep::Count {
                observation,
                covered,
            } => {
                for row in covered {
                    self.retract(row.offset, Some(row.record));
                }
                LegacyVerdict::Count(observation)
            }
        }
    }

    fn end_legacy_observation(&mut self) {
        if let Some(ledger) = self.request_ledger.as_mut() {
            ledger.end_legacy();
        }
    }

    /// Remember a legacy row that counts tokens, in range or not, so the
    /// typed twin after it adds nothing.
    fn note_legacy_row(
        &mut self,
        counted: bool,
        observation: Option<LegacyObservation>,
        source_end_offset: i64,
    ) {
        let record = self
            .records
            .last()
            .filter(|_| counted)
            .map(|(record, _)| record.clone());
        if let (Some(ledger), Some(observation)) = (self.request_ledger.as_mut(), observation) {
            ledger.note_legacy_row(observation, source_end_offset, record);
        }
    }

    fn resolve_token_model(&self, info: Option<&Value>, payload: &Value, obj: &Value) -> String {
        let event_model = info
            .and_then(|i| i.get("model").or(i.get("model_name")))
            .or_else(|| payload.get("model"))
            .or_else(|| obj.get("model"))
            .and_then(|v| v.as_str())
            .and_then(model_evidence);
        self.current_model
            .as_deref()
            .and_then(model_evidence)
            .or(event_model)
            .unwrap_or(CostUsagePricing::CODEX_UNATTRIBUTED_MODEL)
            .to_string()
    }

    fn token_deltas(&mut self, payload: &Value) -> Option<(i64, i64, i64, Option<i64>)> {
        let info = payload.get("info");
        if let Some(total) = info.and_then(|i| i.get("total_token_usage")) {
            if let Some(last) = info.and_then(|i| i.get("last_token_usage")) {
                self.raise_inherited_baseline_if_continued_counter(
                    read_token_totals(total),
                    read_token_totals(last),
                );
            }
            return Some(self.total_usage_delta(total));
        }

        if let Some(last) = info.and_then(|i| i.get("last_token_usage")) {
            return Some(self.last_usage_delta(read_token_totals(last)));
        }

        let direct = read_token_totals(payload);
        (direct.input != 0 || direct.cached != 0 || direct.output != 0).then_some((
            direct.input.max(0),
            direct.cached.max(0),
            direct.output.max(0),
            direct.reasoning,
        ))
    }

    fn fast_token_deltas(
        &mut self,
        payload: &CodexFastPayload<'_>,
    ) -> Option<(i64, i64, i64, Option<i64>)> {
        if let Some(total) = payload
            .info
            .as_ref()
            .and_then(|info| info.total_token_usage)
        {
            if let Some(last) = payload.info.as_ref().and_then(|info| info.last_token_usage) {
                self.raise_inherited_baseline_if_continued_counter(
                    codex_totals_from_fast(total),
                    codex_totals_from_fast(last),
                );
            }
            return Some(self.fast_total_usage_delta(total));
        }

        if let Some(last) = payload.info.as_ref().and_then(|info| info.last_token_usage) {
            return Some(self.last_usage_delta(codex_totals_from_fast(last)));
        }

        let direct = fast_totals_from_payload(payload);
        (direct.input != 0 || direct.cached != 0 || direct.output != 0).then_some((
            direct.input.max(0),
            direct.cached.max(0),
            direct.output.max(0),
            direct.reasoning,
        ))
    }

    pub(super) fn total_usage_delta(&mut self, total: &Value) -> (i64, i64, i64, Option<i64>) {
        let totals = read_token_totals(total);
        self.apply_totals_delta(totals)
    }

    fn fast_total_usage_delta(&mut self, total: CodexFastTotals) -> (i64, i64, i64, Option<i64>) {
        let totals = codex_totals_from_fast(total);
        self.apply_totals_delta(totals)
    }

    pub(super) fn apply_totals_delta(
        &mut self,
        totals: CodexTotals,
    ) -> (i64, i64, i64, Option<i64>) {
        if !self.paginated_continuation
            && let Some(baseline) = self.fork_baseline.as_ref()
            && let Some(fork_timestamp) = self.fork_timestamp.as_deref()
            && let Some(previous_timestamp) = self.previous_token_timestamp.as_deref()
            && crate::core::JsonlScanner::codex_timestamp_cmp(previous_timestamp, fork_timestamp)
                .is_some_and(std::cmp::Ordering::is_le)
        {
            let above = totals.input > baseline.input
                || totals.cached > baseline.cached
                || totals.output > baseline.output;
            let below = totals.input < baseline.input
                || totals.cached < baseline.cached
                || totals.output < baseline.output;
            if above {
                self.replay_above_baseline = true;
                if self.replay_skipped {
                    self.fork_baseline_ambiguous = true;
                }
            } else if below && !self.replay_above_baseline {
                self.replay_skipped = true;
                return (0, 0, 0, None);
            }
        }
        self.latch_if_below_watermark(&totals);

        let delta = if self.saw_interleaved_totals {
            contained_total_delta(
                self.totals_watermark.as_ref(),
                self.previous_totals.as_ref(),
                &totals,
            )
        } else {
            let previous = self.previous_totals.as_ref();
            let input = (totals.input - previous.map_or(0, |t| t.input)).max(0);
            let cached = (totals.cached - previous.map_or(0, |t| t.cached)).max(0);
            let output = (totals.output - previous.map_or(0, |t| t.output)).max(0);
            CodexTotals {
                input,
                cached,
                output,
                reasoning: cumulative_reasoning_delta(previous, totals.reasoning, output),
            }
        };

        self.previous_totals = Some(totals.clone());
        self.raise_watermark(&totals);
        self.remaining_inherited_totals = None;
        (delta.input, delta.cached, delta.output, delta.reasoning)
    }

    fn last_usage_delta(&mut self, raw: CodexTotals) -> (i64, i64, i64, Option<i64>) {
        let adjusted = if let Some(mut remaining) = self.remaining_inherited_totals.take() {
            // A skipped replay row used up part of these counters, but not how
            // much of them this row still replays.
            if self.replay_skipped {
                self.fork_baseline_ambiguous = true;
            }
            let adjusted = CodexTotals {
                input: raw.input.saturating_sub(remaining.input).max(0),
                cached: raw.cached.saturating_sub(remaining.cached).max(0),
                output: raw.output.saturating_sub(remaining.output).max(0),
                reasoning: subtract_optional(raw.reasoning, remaining.reasoning),
            };
            remaining.input = remaining.input.saturating_sub(raw.input).max(0);
            remaining.cached = remaining.cached.saturating_sub(raw.cached).max(0);
            remaining.output = remaining.output.saturating_sub(raw.output).max(0);
            remaining.reasoning = subtract_optional(remaining.reasoning, raw.reasoning);
            if remaining.input > 0 || remaining.cached > 0 || remaining.output > 0 {
                self.remaining_inherited_totals = Some(remaining);
            }
            adjusted
        } else {
            raw
        };
        (
            adjusted.input,
            adjusted.cached,
            adjusted.output,
            adjusted.reasoning,
        )
    }

    fn raise_inherited_baseline_if_continued_counter(
        &mut self,
        total: CodexTotals,
        last: CodexTotals,
    ) {
        let pending_opening = self
            .request_ledger
            .as_ref()
            .is_some_and(|ledger| ledger.pending_paginated_opening);
        if !(self.paginated_continuation || pending_opening) || self.paginated_baseline_checked {
            return;
        }
        self.paginated_baseline_checked = true;
        if total.input < last.input || total.cached < last.cached || total.output < last.output {
            if let Some(ledger) = self.request_ledger.as_mut() {
                ledger.pending_paginated_opening = false;
            }
            return;
        }
        let local_inherited = CodexTotals {
            input: total.input.saturating_sub(last.input),
            cached: total.cached.saturating_sub(last.cached),
            output: total.output.saturating_sub(last.output),
            reasoning: subtract_optional(total.reasoning, last.reasoning),
        };
        let Some(current_inherited) = self.fork_baseline.clone() else {
            // Standard mode retains the typed request ledger. Never replace
            // a counter already observed on an earlier row or resumed scan.
            if self.previous_totals.is_none() {
                self.totals_watermark = Some(local_inherited.clone());
                self.previous_totals = Some(local_inherited);
            }
            return;
        };
        let has_positive_usage =
            local_inherited.input > 0 || local_inherited.cached > 0 || local_inherited.output > 0;
        let at_least_current = local_inherited.input >= current_inherited.input
            && local_inherited.cached >= current_inherited.cached
            && local_inherited.output >= current_inherited.output;
        if !has_positive_usage || !at_least_current || local_inherited == current_inherited {
            return;
        }
        self.fork_baseline = Some(local_inherited.clone());
        self.remaining_inherited_totals = Some(local_inherited.clone());
        self.previous_totals = Some(local_inherited.clone());
        self.totals_watermark = Some(local_inherited);
        self.saw_interleaved_totals = false;
    }

    fn observe_token_timestamp(
        &mut self,
        timestamp: &str,
        parsed_timestamp: Option<&ParsedCodexTimestamp>,
    ) {
        let current_parsed = parsed_timestamp
            .map(|parsed| parsed.parsed)
            .unwrap_or_else(|| parse_rfc3339_timestamp(timestamp));
        if let Some(previous) = self.previous_token_timestamp.as_deref()
            && self.token_timestamps_monotonic != Some(false)
        {
            self.token_timestamp_comparisons = self.token_timestamp_comparisons.saturating_add(1);
            let ordered = match (
                self.previous_token_timestamp_parsed.as_ref(),
                current_parsed.as_ref(),
            ) {
                (Some(previous), Some(current)) => previous <= current,
                // A malformed historical timestamp keeps the scanner's
                // existing lexical fallback semantics.  The current parsed
                // value is deliberately not reparsed here.
                _ => previous <= timestamp,
            };
            if !ordered {
                self.token_timestamps_monotonic = Some(false);
            }
        }
        if self.first_token_timestamp.is_none() {
            self.first_token_timestamp = Some(timestamp.to_string());
        }
        self.previous_token_timestamp = Some(timestamp.to_string());
        self.previous_token_timestamp_parsed = current_parsed;
    }

    fn latch_if_below_watermark(&mut self, totals: &CodexTotals) {
        if let Some(baseline) = self.fork_baseline.as_ref()
            && (totals.input < baseline.input
                || totals.cached < baseline.cached
                || totals.output < baseline.output)
        {
            self.fork_baseline_ambiguous = true;
        }
        let Some(water) = self.totals_watermark.as_ref() else {
            return;
        };
        if totals.input < water.input
            || totals.cached < water.cached
            || totals.output < water.output
        {
            self.saw_interleaved_totals = true;
        }
    }

    fn raise_watermark(&mut self, totals: &CodexTotals) {
        self.totals_watermark = Some(match self.totals_watermark.as_ref() {
            Some(water) => CodexTotals {
                input: water.input.max(totals.input),
                cached: water.cached.max(totals.cached),
                output: water.output.max(totals.output),
                reasoning: match (water.reasoning, totals.reasoning) {
                    (Some(water), Some(current)) => Some(water.max(current)),
                    (Some(water), None) => Some(water),
                    (None, Some(current)) => Some(current),
                    (None, None) => None,
                },
            },
            None => totals.clone(),
        });
    }
}

/// How a legacy `token_count` row relates to the typed records.
enum LegacyVerdict {
    /// Count the row; the observation lets a later typed twin pair with it.
    Count(Option<LegacyObservation>),
    /// A typed response already counted this request.
    Mirror,
}

fn subtract_optional(current: Option<i64>, inherited: Option<i64>) -> Option<i64> {
    current.map(|current| current.saturating_sub(inherited.unwrap_or(0)).max(0))
}

#[cfg(test)]
mod properties {
    use super::*;
    use crate::core::jsonl_scanner::JsonlScanner;
    use chrono::NaiveDate;
    use proptest::prelude::*;

    /// Per-event token increments `(input, cached, output)`; `cached` is
    /// clamped to `input` when the line is built so a recorded cached delta
    /// never exceeds its input delta.
    fn token_event() -> impl Strategy<Value = (i64, i64, i64)> {
        (0i64..=40, 0i64..=40, 0i64..=40)
    }

    fn token_count_line(total: &CodexTotals, last: &CodexTotals, second: u32) -> String {
        let usage = |totals: &CodexTotals| {
            serde_json::json!({
                "input_tokens": totals.input,
                "cached_input_tokens": totals.cached,
                "output_tokens": totals.output,
            })
        };
        serde_json::json!({
            "timestamp": format!("2026-06-15T10:00:{second:02}Z"),
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5",
                    "total_token_usage": usage(total),
                    "last_token_usage": usage(last),
                },
            },
        })
        .to_string()
    }

    /// The fork file, its per-line end offsets, and the child's own usage
    /// (the sum of increments above the inherited baseline).
    fn build_fork_file(
        baseline: &CodexTotals,
        leading_flat: usize,
        increments: &[(i64, i64, i64)],
    ) -> (String, Vec<i64>, CodexTotals) {
        let mut total = baseline.clone();
        let mut own = CodexTotals {
            input: 0,
            cached: 0,
            output: 0,
            reasoning: None,
        };
        let mut lines = Vec::with_capacity(increments.len());
        for (index, &(input, cached, output)) in increments.iter().enumerate() {
            let (input, cached, output) = if index < leading_flat {
                (0, 0, 0)
            } else {
                (input, cached.min(input), output)
            };
            total.input += input;
            total.cached += cached;
            total.output += output;
            own.input += input;
            own.cached += cached;
            own.output += output;
            let last = CodexTotals {
                input,
                cached,
                output,
                reasoning: None,
            };
            lines.push(token_count_line(
                &total,
                &last,
                u32::try_from(index).unwrap_or(u32::MAX),
            ));
        }
        let mut contents = String::new();
        let mut ends = Vec::with_capacity(lines.len());
        for line in &lines {
            contents.push_str(line);
            contents.push('\n');
            ends.push(i64::try_from(contents.len()).expect("fixture fits i64"));
        }
        (contents, ends, own)
    }

    fn parent_baseline_mode(baseline: &CodexTotals) -> CodexParseMode {
        CodexParseMode::ParentBaseline {
            baseline: baseline.clone(),
            paginated_continuation: false,
            remaining_inherited_totals: None,
            fork_timestamp: None,
        }
    }

    proptest! {
        /// B159 (0.70.0): tokens inherited from a forked parent are never
        /// counted again — every recorded delta is non-negative and the
        /// records sum to the child's own usage — and a bounded fork parse
        /// continued through its saved resume state accounts the remaining
        /// bytes exactly like one uninterrupted parse.
        #[test]
        fn resumed_fork_parse_matches_uninterrupted_parse(
            (baseline_in, baseline_cached, baseline_out, leading_flat, increments, split_pick) in (
                0i64..=300,
                0i64..=300,
                0i64..=300,
                0usize..=2,
                prop::collection::vec(token_event(), 3..=9),
                any::<usize>(),
            ),
        ) {
            let baseline = CodexTotals {
                input: baseline_in,
                cached: baseline_cached,
                output: baseline_out,
                reasoning: None,
            };
            let (contents, ends, own) =
                build_fork_file(&baseline, leading_flat, &increments);
            let split = split_pick % (ends.len() - 1);
            let limit = ends[split];

            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("fork.jsonl");
            std::fs::write(&path, &contents).expect("write fork fixture");
            let range = CostUsageDayRange::new(
                NaiveDate::from_ymd_opt(2026, 6, 13).expect("date"),
                NaiveDate::from_ymd_opt(2026, 6, 17).expect("date"),
            );

            let full = JsonlScanner::parse_codex(
                &path,
                &range,
                parent_baseline_mode(&baseline),
                None,
                None,
                None,
            )
            .expect("full parse");
            prop_assert!(full.is_complete);

            let first = JsonlScanner::parse_codex(
                &path,
                &range,
                parent_baseline_mode(&baseline),
                None,
                None,
                Some(limit),
            )
            .expect("bounded parse");
            prop_assert!(!first.is_complete);
            prop_assert_eq!(first.parsed_bytes, limit);
            let resume_state = first
                .fork_resume_state
                .clone()
                .expect("an unfinished fork parse must leave resume state");
            let resume = CodexForkParseResume {
                start_offset: first.parsed_bytes,
                paginated_continuation: false,
                inherited_totals: first
                    .fork_baseline
                    .clone()
                    .expect("fork baseline"),
                remaining_inherited_totals: first.remaining_inherited_totals.clone(),
                fork_timestamp: None,
                last_model: first.last_model.clone(),
                last_totals: first.last_totals.clone().expect("last totals"),
                last_token_timestamp: first.last_token_timestamp.clone(),
                first_token_timestamp: first.first_token_timestamp.clone(),
                token_timestamps_monotonic: first.token_timestamps_monotonic,
                state: resume_state,
            };
            let second = JsonlScanner::parse_codex(
                &path,
                &range,
                CodexParseMode::ResumeParentBaseline(resume),
                None,
                None,
                None,
            )
            .expect("resumed parse");
            prop_assert!(second.is_complete);

            let combined: Vec<_> = first
                .records
                .iter()
                .chain(second.records.iter())
                .cloned()
                .collect();
            prop_assert_eq!(&combined, &full.records);

            let mut own_check = CodexTotals {
                input: 0,
                cached: 0,
                output: 0,
                reasoning: None,
            };
            for (record, _) in &full.records {
                prop_assert!(record.input >= 0 && record.cached >= 0 && record.output >= 0);
                own_check.input += record.input;
                own_check.cached += record.cached;
                own_check.output += record.output;
            }
            prop_assert_eq!(own_check.input, own.input);
            prop_assert_eq!(own_check.cached, own.cached);
            prop_assert_eq!(own_check.output, own.output);
        }
    }
}
