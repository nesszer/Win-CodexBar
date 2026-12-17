use std::str::FromStr;
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use regex_lite::Regex;

use crate::core::{NamedRateWindow, RateWindow};

fn regex(cell: &'static OnceLock<Regex>, pattern: &'static str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid Claude CLI regex"))
}

/// Every "N% used/left/..." in order, as used percent clamped to 0..=100.
pub(super) fn percent_matches(text: &str) -> impl Iterator<Item = f64> + '_ {
    static PERCENT: OnceLock<Regex> = OnceLock::new();
    regex(
        &PERCENT,
        r"(?i)(\d{1,3}(?:\.\d+)?)\s*%\s*(used|spent|consumed|left|remaining|available)",
    )
    .captures_iter(text)
    .filter_map(|captures| {
        let value: f64 = captures.get(1)?.as_str().parse().ok()?;
        match captures.get(2)?.as_str().to_ascii_lowercase().as_str() {
            "left" | "remaining" | "available" => Some((100.0 - value).max(0.0)),
            _ => Some(value.min(100.0)),
        }
    })
}

pub(super) fn parse_percent_line(line: &str) -> Option<f64> {
    percent_matches(line).next()
}

pub(super) fn normalized_for_label_search(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(super) fn starts_next_usage_section(line: &str, current_label: &str) -> bool {
    let normalized = normalized_for_label_search(line);
    normalized.starts_with("current") && !normalized.contains(current_label)
}

/// Up to `max_lines` lines from the label line at `idx`, ending before the
/// next "Current ..." heading that is not `label_normalized`.
pub(super) fn label_section<'a>(
    lines: &'a [&'a str],
    idx: usize,
    label_normalized: &'a str,
    max_lines: usize,
) -> impl Iterator<Item = &'a str> {
    lines
        .iter()
        .skip(idx)
        .take(max_lines)
        .enumerate()
        .take_while(move |(offset, line)| {
            *offset == 0 || !starts_next_usage_section(line, label_normalized)
        })
        .map(|(_, line)| *line)
}

pub(super) fn extract_cli_scoped_weekly_limits(
    text: &str,
    now: DateTime<Utc>,
) -> Vec<NamedRateWindow> {
    static LABEL: OnceLock<Regex> = OnceLock::new();
    static RESET: OnceLock<Regex> = OnceLock::new();
    let label_re = regex(&LABEL, r"(?i)current\s*week\s*\(([^)]+)\)");
    let reset_re = regex(&RESET, r"(?i)resets.*$");
    let lines: Vec<&str> = text.lines().collect();
    let mut limits = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let Some(label_match) = label_re.captures(line).and_then(|captures| captures.get(1)) else {
            continue;
        };
        let title = normalize_scoped_weekly_title(label_match.as_str());
        if title.is_empty() || normalized_for_label_search(&title) == "allmodels" {
            continue;
        }
        let id = format!(
            "{}{}",
            super::scoped_weekly::SCOPED_WEEKLY_ID_PREFIX,
            slug_claude_model(title.trim_end_matches(" only").trim())
        );
        if id == super::scoped_weekly::SCOPED_WEEKLY_ID_PREFIX
            || limits.iter().any(|limit: &NamedRateWindow| limit.id == id)
        {
            continue;
        }

        let mut used_percent = None;
        let mut reset_description = None;
        let current_label = normalized_for_label_search(line);
        for section_line in label_section(&lines, idx, &current_label, 14) {
            used_percent = used_percent.or_else(|| parse_percent_line(section_line));
            reset_description = reset_description.or_else(|| {
                reset_re
                    .find(section_line)
                    .map(|value| value.as_str().trim().to_string())
            });
        }
        let Some(used_percent) = used_percent else {
            continue;
        };
        let resets_at = reset_description
            .as_deref()
            .and_then(|reset| parse_claude_reset_date(reset, now, Some(10080)));
        limits.push(NamedRateWindow::new(
            id,
            title,
            RateWindow::with_details(used_percent, Some(10080), resets_at, reset_description),
        ));
    }

    limits
}

pub(super) fn slug_claude_model(label: &str) -> String {
    let mut slug = String::new();
    let mut previous_dash = false;
    for character in label.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            previous_dash = false;
        } else if !slug.is_empty() && !previous_dash {
            slug.push('-');
            previous_dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

fn normalize_scoped_weekly_title(label: &str) -> String {
    static ONLY_SUFFIX: OnceLock<Regex> = OnceLock::new();
    let label = label.trim();
    if let Some(suffix) = regex(&ONLY_SUFFIX, r"(?i)only$").find(label) {
        let model = label[..suffix.start()].trim_end();
        if !model.is_empty() {
            return format!("{model} only");
        }
    }
    label.to_string()
}

pub(super) fn parse_claude_reset_date(
    text: &str,
    now: DateTime<Utc>,
    expected_window_minutes: Option<u32>,
) -> Option<DateTime<Utc>> {
    let system_timezone =
        Tz::from_str(&crate::core::local_timezone_name()).unwrap_or(chrono_tz::UTC);
    parse_claude_reset_date_in_system_zone(text, now, expected_window_minutes, system_timezone)
}

pub(super) fn parse_claude_reset_date_in_system_zone(
    text: &str,
    now: DateTime<Utc>,
    expected_window_minutes: Option<u32>,
    system_timezone: Tz,
) -> Option<DateTime<Utc>> {
    let (raw, timezone) = normalize_claude_reset_text(text, system_timezone)?;
    let components = parse_claude_reset_components(&raw)?;
    let now_local = now.with_timezone(&timezone);
    // Without a year, try nearby years; without a date, yesterday to tomorrow.
    let dates: Vec<(i32, u32, u32)> = match (components.year, components.month, components.day) {
        (Some(year), Some(month), Some(day)) => vec![(year, month, day)],
        (None, Some(month), Some(day)) => (now_local.year() - 8..=now_local.year() + 8)
            .map(|year| (year, month, day))
            .collect(),
        (None, None, None) => (-1..=1)
            .map(|offset| {
                let date = now_local.date_naive() + Duration::days(offset);
                (date.year(), date.month(), date.day())
            })
            .collect(),
        _ => return None,
    };
    let candidates = dates
        .into_iter()
        .flat_map(|(year, month, day)| {
            local_reset_occurrences(
                timezone,
                year,
                month,
                day,
                components.hour,
                components.minute,
            )
        })
        .collect();

    resolve_claude_reset_occurrence(candidates, now, expected_window_minutes)
}

fn normalize_claude_reset_text(text: &str, system_timezone: Tz) -> Option<(String, Tz)> {
    static MONTH_BOUNDARY: OnceLock<Regex> = OnceLock::new();
    static COMPACT_AT: OnceLock<Regex> = OnceLock::new();
    let mut raw = text
        .trim()
        .strip_prefix("Resets")
        .or_else(|| text.trim().strip_prefix("resets"))
        .unwrap_or(text)
        .trim()
        .to_string();
    // Newer CLIs append window progress after the reset ("· day 2 of 7", "· 1h 15m of 5h").
    if let Some(separator) = raw.find('·') {
        raw.truncate(separator);
        raw = raw.trim_end().to_string();
    }
    let timezone = raw
        .rfind('(')
        .filter(|_| raw.ends_with(')'))
        .and_then(|start| {
            let timezone = Tz::from_str(raw[start + 1..raw.len() - 1].trim()).ok();
            raw.truncate(start);
            timezone
        })
        .unwrap_or(system_timezone);
    raw = raw.replace(" at ", " ");
    raw = regex(&MONTH_BOUNDARY, r"(?i)([a-z]{3})(\d)")
        .replace(&raw, "$1 $2")
        .into_owned();
    raw = regex(&COMPACT_AT, r"(?i)(\d)at(\d)")
        .replace(&raw, "$1 $2")
        .into_owned();
    (!raw.trim().is_empty()).then(|| (raw.trim().to_string(), timezone))
}

struct ClaudeResetComponents {
    year: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    hour: u32,
    minute: u32,
}

fn parse_claude_reset_components(raw: &str) -> Option<ClaudeResetComponents> {
    static DATE_TIME: OnceLock<Regex> = OnceLock::new();
    static TIME: OnceLock<Regex> = OnceLock::new();
    let date_time = regex(
        &DATE_TIME,
        r"(?i)^([a-z]{3})\s+(\d{1,2})(?:,\s*|\s+)(?:(\d{4})(?:,\s*|\s+))?(\d{1,2})(?::(\d{2}))?\s*(am|pm)?$",
    );
    if let Some(captures) = date_time.captures(raw) {
        let month = claude_month(captures.get(1)?.as_str())?;
        let day = captures.get(2)?.as_str().parse().ok()?;
        let year = captures
            .get(3)
            .and_then(|value| value.as_str().parse().ok());
        let (hour, minute) = parse_claude_hour(
            captures.get(4)?.as_str(),
            captures.get(5).map(|value| value.as_str()),
            captures.get(6).map(|value| value.as_str()),
        )?;
        return Some(ClaudeResetComponents {
            year,
            month: Some(month),
            day: Some(day),
            hour,
            minute,
        });
    }

    let captures = regex(&TIME, r"(?i)^(\d{1,2})(?::(\d{2}))?\s*(am|pm)?$").captures(raw)?;
    let (hour, minute) = parse_claude_hour(
        captures.get(1)?.as_str(),
        captures.get(2).map(|value| value.as_str()),
        captures.get(3).map(|value| value.as_str()),
    )?;
    Some(ClaudeResetComponents {
        year: None,
        month: None,
        day: None,
        hour,
        minute,
    })
}

fn parse_claude_hour(
    hour: &str,
    minute: Option<&str>,
    meridiem: Option<&str>,
) -> Option<(u32, u32)> {
    let mut hour = hour.parse::<u32>().ok()?;
    let minute = minute.unwrap_or("0").parse::<u32>().ok()?;
    if minute > 59 {
        return None;
    }
    match meridiem.map(str::to_ascii_lowercase).as_deref() {
        Some("am") if (1..=12).contains(&hour) => {
            if hour == 12 {
                hour = 0;
            }
        }
        Some("pm") if (1..=12).contains(&hour) => {
            if hour != 12 {
                hour += 12;
            }
        }
        Some(_) => return None,
        None if hour > 23 => return None,
        None => {}
    }
    Some((hour, minute))
}

fn claude_month(month: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let month = month.to_ascii_lowercase();
    (1..)
        .zip(MONTHS)
        .find(|(_, name)| *name == month)
        .map(|(number, _)| number)
}

fn local_reset_occurrences(
    timezone: Tz,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> Vec<DateTime<Utc>> {
    let Some(naive) = NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
    else {
        return Vec::new();
    };
    match timezone.from_local_datetime(&naive) {
        LocalResult::Single(value) => vec![value.with_timezone(&Utc)],
        LocalResult::Ambiguous(first, second) => {
            vec![first.with_timezone(&Utc), second.with_timezone(&Utc)]
        }
        LocalResult::None => Vec::new(),
    }
}

fn resolve_claude_reset_occurrence(
    mut candidates: Vec<DateTime<Utc>>,
    now: DateTime<Utc>,
    expected_window_minutes: Option<u32>,
) -> Option<DateTime<Utc>> {
    candidates.sort_unstable();
    candidates.dedup();
    let future = candidates
        .iter()
        .copied()
        .find(|candidate| *candidate >= now);
    let fallback = candidates.last().copied();
    let future = future.or(fallback)?;
    let Some(expected_window) =
        expected_window_minutes.map(|minutes| Duration::minutes(minutes.into()))
    else {
        return Some(future);
    };
    let past = candidates
        .iter()
        .copied()
        .rev()
        .find(|candidate| *candidate < now);
    let past_is_plausible = past.is_some_and(|candidate| now - candidate <= expected_window);
    let future_is_plausible = future - now <= expected_window;
    if past_is_plausible && !future_is_plausible {
        past
    } else {
        Some(future)
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;

    /// IANA zones for the "(Zone)" suffix; the name doubles as the text the
    /// parser reads back through `Tz::from_str`.
    const ZONES: &[(&str, Tz)] = &[
        ("UTC", chrono_tz::UTC),
        ("Europe/Paris", chrono_tz::Europe::Paris),
        ("America/New_York", chrono_tz::America::New_York),
        ("Asia/Tokyo", chrono_tz::Asia::Tokyo),
        ("Europe/London", chrono_tz::Europe::London),
        ("Australia/Sydney", chrono_tz::Australia::Sydney),
    ];

    fn zone_index() -> impl Strategy<Value = usize> {
        0usize..ZONES.len()
    }

    /// A word-ish fragment of a `/usage` reset line.
    fn fragment() -> impl Strategy<Value = String> {
        string_regex("[A-Za-z0-9():.,%/+·-]{1,24}").expect("valid fragment regex")
    }

    /// Reset text with an optional "Resets" prefix, fragments joined by the
    /// " · " progress separator newer CLIs append, an optional "(Zone)"
    /// suffix and an optional " · " progress tail such as "1h 15m of 5h".
    fn reset_text() -> impl Strategy<Value = String> {
        (
            prop_oneof![
                3 => Just(String::new()),
                1 => Just("Resets ".to_string()),
                1 => Just("resets ".to_string()),
            ],
            prop::collection::vec(fragment(), 1usize..=6),
            any::<bool>(),
            prop_oneof![
                1 => Just(String::new()),
                3 => zone_index().prop_map(|index| format!(" ({})", ZONES[index].0)),
            ],
            any::<bool>(),
            string_regex("[A-Za-z0-9 %.:/_-]{0,30}").expect("valid progress regex"),
        )
            .prop_map(
                |(prefix, fragments, separated, zone, has_progress, progress)| {
                    let body = if separated {
                        fragments.join(" · ")
                    } else {
                        fragments.concat()
                    };
                    let progress = if has_progress {
                        format!(" · {progress}")
                    } else {
                        String::new()
                    };
                    format!("{prefix}{body}{zone}{progress}")
                },
            )
    }

    proptest! {
        /// B004 (0.87.0, upstream #5447/#1271): reset text such as "Resets
        /// 1:30pm (Europe/Paris) · 1h 15m of 5h" is parsed only up to the
        /// " · " separator, so the normalized result keeps nothing from the
        /// separator onward and carries no surrounding whitespace.
        #[test]
        fn normalized_reset_text_drops_separator_and_suffix(
            text in reset_text(),
            zone_index in zone_index(),
        ) {
            let zone = ZONES[zone_index].1;
            if let Some((normalized, _)) = normalize_claude_reset_text(&text, zone) {
                prop_assert!(
                    !normalized.contains('·'),
                    "separator survived normalization: {:?} -> {:?}",
                    text,
                    normalized
                );
                prop_assert_eq!(
                    normalized.trim(),
                    normalized.as_str(),
                    "normalized text has surrounding whitespace: {:?} -> {:?}",
                    text,
                    normalized
                );
            }
        }

        /// B004 (0.87.0, upstream #5447/#1271): a "Resets <time> (<Zone>) ·
        /// <progress>" line still yields a reset time; before the separator
        /// fix the trailing progress text broke the parse and the reset was
        /// dropped.
        #[test]
        fn reset_line_with_progress_suffix_still_parses(
            hour in 1u8..=12,
            minute in 0u8..=59,
            pm in any::<bool>(),
            zone_index in zone_index(),
            progress in string_regex("[A-Za-z0-9 %.:/_·-]{0,40}")
                .expect("valid progress regex"),
            now_secs in 0i64..2_000_000_000i64,
        ) {
            let (zone_name, _) = ZONES[zone_index];
            let meridiem = if pm { "pm" } else { "am" };
            let text =
                format!("Resets {hour}:{minute:02}{meridiem} ({zone_name}) · {progress}");
            let now = Utc
                .timestamp_opt(now_secs, 0)
                .single()
                .expect("generated timestamp is valid");
            prop_assert!(
                parse_claude_reset_date_in_system_zone(&text, now, None, chrono_tz::UTC)
                    .is_some(),
                "reset line did not parse: {:?}",
                text
            );
        }
    }
}
