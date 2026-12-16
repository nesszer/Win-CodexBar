use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::HashSet;

use crate::core::{NamedRateWindow, RateWindow};

use super::cli_reset::slug_claude_model;

/// Id prefix shared by every model-scoped weekly window (`claude-weekly-scoped-<model>`).
pub(super) const SCOPED_WEEKLY_ID_PREFIX: &str = "claude-weekly-scoped-";

/// One entry of the `limits` array. Entries are read field by field (see
/// [`ScopedWeeklyLimit::from_value`]), so a field of the wrong type reads as
/// missing and cannot drop the entry or its siblings.
#[derive(Debug, Default)]
pub(super) struct ScopedWeeklyLimit {
    kind: Option<String>,
    group: Option<String>,
    percent: Option<f64>,
    resets_at: Option<String>,
    scope: Option<ScopedWeeklyScope>,
}

#[derive(Debug)]
struct ScopedWeeklyScope {
    model: Option<ScopedWeeklyModel>,
}

#[derive(Debug)]
struct ScopedWeeklyModel {
    id: Option<String>,
    display_name: Option<String>,
}

impl ScopedWeeklyLimit {
    /// Upstream `ClaudeWebExtraRateWindowParser.scopedWeeklyLimits`: a JSON
    /// Boolean is never a percentage, and a non-object entry carries no limit
    /// (every field reads as missing, so no window is built from it).
    fn from_value(entry: &Value) -> Self {
        let text = |object: &serde_json::Map<String, Value>, key: &str| {
            object.get(key).and_then(Value::as_str).map(str::to_owned)
        };
        let Some(object) = entry.as_object() else {
            return Self::default();
        };
        let scope = object.get("scope").and_then(Value::as_object).map(|scope| {
            let model =
                scope
                    .get("model")
                    .and_then(Value::as_object)
                    .map(|model| ScopedWeeklyModel {
                        id: text(model, "id"),
                        display_name: text(model, "display_name")
                            .or_else(|| text(model, "displayName")),
                    });
            ScopedWeeklyScope { model }
        });
        Self {
            kind: text(object, "kind"),
            group: text(object, "group"),
            percent: object.get("percent").and_then(Value::as_f64),
            resets_at: text(object, "resets_at").or_else(|| text(object, "resetsAt")),
            scope,
        }
    }
}

impl<'de> Deserialize<'de> for ScopedWeeklyLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&Value::deserialize(deserializer)?))
    }
}

/// Reads a `limits` value entry by entry. A value that is not an array reads
/// as no limits; non-object entries are skipped.
pub(super) fn limits_from_value(value: Value) -> Vec<ScopedWeeklyLimit> {
    match value {
        Value::Array(entries) => entries
            .iter()
            .filter(|entry| entry.is_object())
            .map(ScopedWeeklyLimit::from_value)
            .collect(),
        _ => Vec::new(),
    }
}

/// Serde adapter for the `limits` field: lenient per entry and per field.
pub(super) fn deserialize_limits<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ScopedWeeklyLimit>, D::Error> {
    Ok(limits_from_value(Value::deserialize(deserializer)?))
}

pub(super) fn scoped_weekly_windows(limits: &[ScopedWeeklyLimit]) -> Vec<NamedRateWindow> {
    let mut seen = HashSet::new();
    limits
        .iter()
        .filter_map(|limit| {
            if limit.kind.as_deref() != Some("weekly_scoped")
                || limit.group.as_deref() != Some("weekly")
            {
                return None;
            }
            let percent = limit.percent.filter(|value| value.is_finite())?;
            let model = limit.scope.as_ref()?.model.as_ref()?;
            let title = model.display_name.as_deref()?.trim();
            if title.is_empty() {
                return None;
            }
            let identity = model
                .id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(title);
            let slug = slug_claude_model(identity);
            if slug.is_empty() || !seen.insert(slug.clone()) {
                return None;
            }
            let resets_at = limit_resets_at(limit);
            Some(NamedRateWindow::new(
                format!("{SCOPED_WEEKLY_ID_PREFIX}{slug}"),
                format!("{title} only"),
                RateWindow::with_details(percent, Some(7 * 24 * 60), resets_at, None),
            ))
        })
        .collect()
}

/// All-models weekly window from `limits[]` (`kind == "weekly_all"`).
///
/// Prefer this over legacy `seven_day.utilization` when Anthropic migrates
/// weekly totals into the limits array (avoids phantom 100% from stale fields).
pub(super) fn weekly_all_window(limits: &[ScopedWeeklyLimit]) -> Option<RateWindow> {
    limits.iter().find_map(|limit| {
        let kind = limit.kind.as_deref()?;
        if !matches!(kind, "weekly_all" | "all_models" | "weekly_models") {
            return None;
        }
        if limit.group.as_deref().is_some_and(|g| g != "weekly") {
            return None;
        }
        limit_window(limit, 7 * 24 * 60)
    })
}

/// 5-hour session window from `limits[]` (`kind == "session"`).
///
/// Prefer this over legacy `five_hour.utilization` when Anthropic migrates
/// the session total into the limits array (avoids phantom 100% from a stale
/// field right after a window rollover — same bug class as #210/#279).
pub(super) fn session_window(limits: &[ScopedWeeklyLimit]) -> Option<RateWindow> {
    limits.iter().find_map(|limit| {
        if limit.kind.as_deref()? != "session" {
            return None;
        }
        if limit.group.as_deref().is_some_and(|g| g != "session") {
            return None;
        }
        limit_window(limit, 5 * 60)
    })
}

/// A finite `percent`, clamped, as a window of `minutes`.
fn limit_window(limit: &ScopedWeeklyLimit, minutes: u32) -> Option<RateWindow> {
    let percent = limit.percent.filter(|value| value.is_finite())?;
    Some(RateWindow::with_details(
        percent.clamp(0.0, 100.0),
        Some(minutes),
        limit_resets_at(limit),
        None,
    ))
}

fn limit_resets_at(limit: &ScopedWeeklyLimit) -> Option<DateTime<Utc>> {
    limit
        .resets_at
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_valid_limits_and_deduplicates_stable_model_ids() {
        let limits: Vec<ScopedWeeklyLimit> = serde_json::from_str(
            r#"[
                {"kind":"weekly_scoped","group":"weekly","percent":7,"scope":{"model":{"id":"claude/fable.5:promo","display_name":"Fable"}}},
                {"kind":"weekly_scoped","group":"weekly","percent":8,"scope":{"model":{"id":"claude/fable.5:promo","display_name":"Renamed"}}}
            ]"#,
        )
        .unwrap();

        let windows = scoped_weekly_windows(&limits);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].id, "claude-weekly-scoped-claude-fable-5-promo");
        assert_eq!(windows[0].title, "Fable only");
    }

    #[test]
    fn ignores_unrelated_malformed_and_unnamed_limits() {
        let limits: Vec<ScopedWeeklyLimit> = serde_json::from_str(
            r#"[
                {"kind":"session","group":"weekly","percent":7,"scope":{"model":{"display_name":"Fable"}}},
                {"kind":"weekly_scoped","group":"monthly","percent":7,"scope":{"model":{"display_name":"Fable"}}},
                {"kind":"weekly_scoped","group":"weekly","percent":7,"scope":{"model":null}},
                {"kind":"weekly_scoped","group":"weekly","percent":7,"scope":{"model":{"display_name":" "}}}
            ]"#,
        )
        .unwrap();

        assert!(scoped_weekly_windows(&limits).is_empty());
    }

    #[test]
    fn weekly_all_prefers_limits_percent_over_stale_seven_day() {
        let limits: Vec<ScopedWeeklyLimit> = serde_json::from_str(
            r#"[
                {"kind":"weekly_all","group":"weekly","percent":1,"resets_at":"2026-07-26T22:59:59Z"},
                {"kind":"weekly_scoped","group":"weekly","percent":2,"scope":{"model":{"display_name":"Fable"}}}
            ]"#,
        )
        .unwrap();

        let weekly = weekly_all_window(&limits).expect("weekly_all");
        assert!((weekly.used_percent - 1.0).abs() < f64::EPSILON);
        assert_eq!(weekly.window_minutes, Some(7 * 24 * 60));
        assert!(weekly.resets_at.is_some());

        let scoped = scoped_weekly_windows(&limits);
        assert_eq!(scoped.len(), 1);
        assert!((scoped[0].window.used_percent - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn session_window_prefers_limits_percent_over_stale_five_hour() {
        // Mirrors issue #279: right after a 5h window rollover the legacy
        // five_hour.utilization can transiently report 1.0 (would normalize
        // to 100%), while the limits[] entry already carries the fresh 5%.
        let limits: Vec<ScopedWeeklyLimit> = serde_json::from_str(
            r#"[
                {"kind":"session","group":"session","percent":5,"resets_at":"2026-08-13T12:49:59Z"},
                {"kind":"weekly_all","group":"weekly","percent":1,"resets_at":"2026-07-26T22:59:59Z"}
            ]"#,
        )
        .unwrap();

        let session = session_window(&limits).expect("session window");
        assert!((session.used_percent - 5.0).abs() < f64::EPSILON);
        assert_eq!(session.window_minutes, Some(5 * 60));
        assert!(session.resets_at.is_some());

        // weekly_all is unaffected.
        let weekly = weekly_all_window(&limits).expect("weekly_all");
        assert!((weekly.used_percent - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn session_window_ignores_mismatched_group_and_null_percent() {
        let limits: Vec<ScopedWeeklyLimit> = serde_json::from_str(
            r#"[
                {"kind":"session","group":"weekly","percent":42},
                {"kind":"weekly_scoped","group":"session","percent":7,"scope":{"model":{"display_name":"Fable"}}},
                {"kind":"session","group":"session","percent":null}
            ]"#,
        )
        .unwrap();

        // No qualifying session/session entry with a finite percent -> None.
        assert!(session_window(&limits).is_none());

        // A valid session/session entry wins.
        let valid: Vec<ScopedWeeklyLimit> =
            serde_json::from_str(r#"[{"kind":"session","group":"session","percent":12}]"#).unwrap();
        let session = session_window(&valid).expect("session window");
        assert!((session.used_percent - 12.0).abs() < f64::EPSILON);
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use crate::providers::claude::cli_reset::slug_claude_model;
    use proptest::prelude::*;
    use proptest::string::string_regex;
    use serde_json::{Map, Value, json};

    /// RFC-3339 timestamp; `resets_at` never affects whether a window exists.
    fn resets_at_strategy() -> impl Strategy<Value = String> {
        any::<u32>().prop_map(|h| {
            format!(
                "2026-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                1 + h % 12,
                1 + h % 28,
                h % 24,
                h % 60,
                h % 60
            )
        })
    }

    /// A display name that always yields a non-empty slug and title.
    fn model_name() -> impl Strategy<Value = String> {
        string_regex("[A-Za-z0-9][A-Za-z0-9 ._-]{0,20}").expect("model name regex")
    }

    /// Scalar or small-array JSON that is never a limits object.
    fn leaf_value() -> impl Strategy<Value = Value> {
        prop_oneof![
            3 => any::<i64>().prop_map(|n| json!(n)),
            2 => (-1000.0f64..=1000.0).prop_map(|f| json!(f)),
            2 => any::<bool>().prop_map(Value::Bool),
            2 => string_regex("[A-Za-z0-9 .,]{0,12}")
                .expect("leaf string regex")
                .prop_map(|s| json!(s)),
            1 => Just(Value::Null),
        ]
    }

    fn small_array() -> impl Strategy<Value = Value> {
        proptest::collection::vec(leaf_value(), 0..=3).prop_map(Value::Array)
    }

    /// A `weekly_scoped`/`weekly` model entry that must survive, plus the slug
    /// its window carries and the percent it reports.
    fn valid_scoped_entry() -> impl Strategy<Value = (Value, String, f64)> {
        (
            any::<u64>(),
            any::<bool>(),
            model_name(),
            -1000.0f64..=1000.0,
            resets_at_strategy(),
            any::<u8>(),
        )
            .prop_map(|(seed, include_id, name, percent, resets_at, flags)| {
                let name_key = if flags & 1 != 0 {
                    "displayName"
                } else {
                    "display_name"
                };
                let identity = if include_id {
                    format!("model/{seed:x}")
                } else {
                    name.trim().to_string()
                };
                let mut model = Map::new();
                if include_id {
                    let _ = model.insert("id".to_string(), json!(identity.clone()));
                }
                let _ = model.insert(name_key.to_string(), json!(name));
                let mut scope = Map::new();
                let _ = scope.insert("model".to_string(), Value::Object(model));
                let mut entry = Map::new();
                let _ = entry.insert("kind".to_string(), json!("weekly_scoped"));
                let _ = entry.insert("group".to_string(), json!("weekly"));
                let _ = entry.insert("percent".to_string(), json!(percent));
                if flags & 2 != 0 {
                    let resets_key = if flags & 4 != 0 {
                        "resetsAt"
                    } else {
                        "resets_at"
                    };
                    let _ = entry.insert(resets_key.to_string(), json!(resets_at));
                }
                let _ = entry.insert("scope".to_string(), Value::Object(scope));
                (Value::Object(entry), slug_claude_model(&identity), percent)
            })
    }

    /// A valid-shaped entry with exactly one field replaced by an arbitrary
    /// leaf: the shapes that used to fail the whole `limits` array. The
    /// parser still accepts many of them (a numeric percent, a null reset, a
    /// string id or name), so it also returns every slug the entry could take.
    fn broken_field_entry() -> impl Strategy<Value = (Value, Vec<String>)> {
        (
            0usize..7,
            leaf_value(),
            any::<u64>(),
            model_name(),
            -1000.0f64..=1000.0,
            any::<u8>(),
        )
            .prop_map(|(which, bad, seed, name, percent, flags)| {
                let name_key = if flags & 1 != 0 {
                    "displayName"
                } else {
                    "display_name"
                };
                let mut model = Map::new();
                let _ = model.insert(
                    "id".to_string(),
                    if which == 4 {
                        bad.clone()
                    } else {
                        json!(format!("model/{seed:x}"))
                    },
                );
                let _ = model.insert(
                    name_key.to_string(),
                    if which == 5 { bad.clone() } else { json!(name) },
                );
                let mut scope = Map::new();
                let _ = scope.insert("model".to_string(), Value::Object(model));
                let mut entry = Map::new();
                let _ = entry.insert(
                    "kind".to_string(),
                    if which == 0 {
                        bad.clone()
                    } else {
                        json!("weekly_scoped")
                    },
                );
                let _ = entry.insert(
                    "group".to_string(),
                    if which == 1 {
                        bad.clone()
                    } else {
                        json!("weekly")
                    },
                );
                let _ = entry.insert(
                    "percent".to_string(),
                    if which == 2 {
                        bad.clone()
                    } else {
                        json!(percent)
                    },
                );
                let _ = entry.insert(
                    "resets_at".to_string(),
                    if which == 3 {
                        bad.clone()
                    } else {
                        json!("2026-01-01T00:00:00Z")
                    },
                );
                let mut slugs = vec![
                    slug_claude_model(&format!("model/{seed:x}")),
                    slug_claude_model(name.trim()),
                ];
                if let Some(text) = bad.as_str() {
                    slugs.push(slug_claude_model(text.trim()));
                }
                let _ = entry.insert(
                    "scope".to_string(),
                    if which == 6 {
                        bad
                    } else {
                        Value::Object(scope)
                    },
                );
                (Value::Object(entry), slugs)
            })
    }

    fn arbitrary_object() -> impl Strategy<Value = Value> {
        proptest::collection::vec(
            (
                string_regex("[A-Za-z]{1,8}").expect("object key regex"),
                leaf_value(),
            ),
            0..=5,
        )
        .prop_map(|pairs| {
            let mut map = Map::new();
            for (key, value) in pairs {
                let _ = map.insert(key, value);
            }
            Value::Object(map)
        })
    }

    /// Which window slug a `limits` element takes.
    #[derive(Debug, Clone)]
    enum Claim {
        /// A valid model-scoped weekly entry: its slug and reported percent.
        Valid(String, f64),
        /// A broken entry the parser may still accept under any of these slugs.
        Maybe(Vec<String>),
        /// Never a weekly-scoped window.
        Never,
    }

    fn limits_entry() -> impl Strategy<Value = (Value, Claim)> {
        prop_oneof![
            5 => valid_scoped_entry()
                .prop_map(|(entry, slug, percent)| (entry, Claim::Valid(slug, percent))),
            3 => broken_field_entry().prop_map(|(entry, slugs)| (entry, Claim::Maybe(slugs))),
            2 => leaf_value().prop_map(|entry| (entry, Claim::Never)),
            1 => small_array().prop_map(|entry| (entry, Claim::Never)),
            1 => arbitrary_object().prop_map(|entry| (entry, Claim::Never)),
        ]
    }

    /// A `limits` array plus the `(slug, percent)` pairs that must each yield
    /// a `claude-weekly-scoped-<slug>` window. The first entry per slug wins,
    /// matching `scoped_weekly_windows` dedup, so a valid entry is expected
    /// only when no earlier entry could have taken its slug.
    fn limits_array() -> impl Strategy<Value = (Value, Vec<(String, f64)>)> {
        proptest::collection::vec(limits_entry(), 0..=8).prop_map(|entries| {
            let mut expected: Vec<(String, f64)> = Vec::new();
            let mut claimed = std::collections::HashSet::new();
            let mut values = Vec::with_capacity(entries.len());
            for (value, claim) in entries {
                match claim {
                    Claim::Valid(slug, percent) => {
                        if claimed.insert(slug.clone()) {
                            // `RateWindow` clamps a finite percent into 0..=100.
                            expected.push((slug, percent.clamp(0.0, 100.0)));
                        }
                    }
                    Claim::Maybe(slugs) => claimed.extend(slugs),
                    Claim::Never => {}
                }
                values.push(value);
            }
            (Value::Array(values), expected)
        })
    }

    /// Any JSON value that is not an array.
    fn non_array_value() -> impl Strategy<Value = Value> {
        prop_oneof![
            3 => leaf_value(),
            2 => arbitrary_object(),
            1 => Just(Value::Null),
        ]
    }

    proptest! {
        /// B117 (0.85.0): one malformed `limits` entry must not hide the valid
        /// model-scoped weekly windows beside it (upstream #4614, refs #4126).
        #[test]
        fn malformed_limits_entries_do_not_hide_valid_weekly_scoped_windows(
            (array, expected) in limits_array(),
        ) {
            let limits = limits_from_value(array);
            let windows = scoped_weekly_windows(&limits);
            for (slug, percent) in expected {
                let window_id = format!("{SCOPED_WEEKLY_ID_PREFIX}{slug}");
                let window = windows.iter().find(|window| window.id == window_id);
                prop_assert!(
                    window.is_some(),
                    "valid weekly_scoped entry lost its window {}; windows: {:?}",
                    window_id,
                    windows.iter().map(|window| &window.id).collect::<Vec<_>>()
                );
                if let Some(window) = window {
                    prop_assert!(
                        (window.window.used_percent - percent).abs() < f64::EPSILON,
                        "window {} reports {} not {}",
                        window_id,
                        window.window.used_percent,
                        percent
                    );
                }
            }
        }

        /// B117 (0.85.0): a `limits` value that is not an array reads as no
        /// limits instead of failing the response.
        #[test]
        fn non_array_limits_value_reads_as_no_limits(value in non_array_value()) {
            prop_assert!(limits_from_value(value).is_empty());
        }
    }
}
