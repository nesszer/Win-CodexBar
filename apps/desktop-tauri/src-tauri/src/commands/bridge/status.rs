use super::*;

/// Build a compact tray status label from a raw snapshot using the current language.
/// Localization is done at render time so cached snapshots stay language-neutral.
/// The percent follows the used/remaining display setting and names which one it is.
pub(crate) fn compact_tray_status_label(
    window: &RateWindowSnapshot,
    lang: codexbar::settings::Language,
    show_as_used: bool,
    reset_time_relative: bool,
) -> String {
    if window.is_informational {
        return window
            .reset_description
            .clone()
            .unwrap_or_else(|| locale::get_text(lang, locale::LocaleKey::ProviderTextUnavailable));
    }

    let suffix = locale::get_text(
        lang,
        if show_as_used {
            locale::LocaleKey::PanelUsedSuffix
        } else {
            locale::LocaleKey::PanelLeftSuffix
        },
    );
    let percent = crate::tray_presentation::display_metric_percent(window, show_as_used);
    let pct = format!("{percent:.0}% {suffix}");
    if let Some(reset) = compact_reset_description(window, lang, reset_time_relative) {
        format!("{pct} • {reset}")
    } else {
        pct
    }
}

fn compact_reset_description(
    window: &RateWindowSnapshot,
    lang: codexbar::settings::Language,
    reset_time_relative: bool,
) -> Option<String> {
    if let Some(ref resets_at) = window.resets_at {
        let dt = super::parse_utc(resets_at)?;
        return Some(if reset_time_relative {
            format_compact_reset_countdown(dt, lang)
        } else {
            format_compact_reset_clock(dt, lang)
        });
    }

    if window.description_is_detail {
        return None;
    }

    window
        .reset_description
        .as_deref()
        .map(|desc| normalize_reset_description(desc, lang))
        .filter(|desc| !desc.is_empty())
}

fn format_compact_reset_countdown(
    resets_at: chrono::DateTime<chrono::Utc>,
    lang: codexbar::settings::Language,
) -> String {
    let now = chrono::Utc::now();
    if resets_at <= now {
        return locale::get_text(lang, locale::LocaleKey::ResetInProgress);
    }

    let total_minutes = (resets_at - now).num_minutes().max(0);
    let days = total_minutes / 1440;
    let hours = (total_minutes % 1440) / 60;
    let minutes = total_minutes % 60;

    if days > 0 {
        locale::format_locale(
            lang,
            locale::LocaleKey::ResetsInDaysHours,
            &[&days.to_string(), &hours.to_string()],
        )
    } else {
        locale::format_locale(
            lang,
            locale::LocaleKey::ResetsInHoursMinutes,
            &[&hours.to_string(), &minutes.to_string()],
        )
    }
}

/// Absolute reset time for the tray when Settings shows clock times. Matches the
/// card: today shows the time, tomorrow says so, later days add the date.
fn format_compact_reset_clock(
    resets_at: chrono::DateTime<chrono::Utc>,
    lang: codexbar::settings::Language,
) -> String {
    format_compact_reset_clock_at(
        resets_at.with_timezone(&chrono::Local),
        chrono::Local::now(),
        lang,
    )
}

fn weekday_short_key(day: chrono::Weekday) -> locale::LocaleKey {
    use chrono::Weekday;
    match day {
        Weekday::Mon => locale::LocaleKey::WeekdayShortMon,
        Weekday::Tue => locale::LocaleKey::WeekdayShortTue,
        Weekday::Wed => locale::LocaleKey::WeekdayShortWed,
        Weekday::Thu => locale::LocaleKey::WeekdayShortThu,
        Weekday::Fri => locale::LocaleKey::WeekdayShortFri,
        Weekday::Sat => locale::LocaleKey::WeekdayShortSat,
        Weekday::Sun => locale::LocaleKey::WeekdayShortSun,
    }
}

fn format_compact_reset_clock_at(
    resets_at: chrono::DateTime<chrono::Local>,
    now: chrono::DateTime<chrono::Local>,
    lang: codexbar::settings::Language,
) -> String {
    // No shared Rust helper formats a local reset clock (the card formats it
    // with Intl in the webview), so English gets 12-hour time and the other
    // languages 24-hour time.
    use chrono::Datelike;
    let english = lang == codexbar::settings::Language::English;
    let day = resets_at.date_naive();
    if day == now.date_naive() {
        let time = resets_at
            .format(if english { "%-I:%M %p" } else { "%H:%M" })
            .to_string();
        return locale::format_locale(lang, locale::LocaleKey::ResetsAtLabel, &[&time]);
    }
    if now.date_naive().succ_opt() == Some(day) {
        let time = resets_at
            .format(if english { "%-I:%M %p" } else { "%H:%M" })
            .to_string();
        let tomorrow = locale::format_locale(lang, locale::LocaleKey::ResetTomorrowAt, &[&time]);
        return locale::format_locale(lang, locale::LocaleKey::ResetsAtLabel, &[&tomorrow]);
    }
    // Two to six calendar days ahead name the weekday; the next occurrence of
    // today's weekday (seven days out) keeps the date so it is unambiguous.
    if resets_at > now && day < now.date_naive() + chrono::Days::new(7) {
        let time = resets_at
            .format(if english { "%-I:%M %p" } else { "%H:%M" })
            .to_string();
        let weekday = locale::get_text(lang, weekday_short_key(day.weekday()));
        let when = format!("{weekday} {time}");
        return locale::format_locale(lang, locale::LocaleKey::ResetsAtLabel, &[&when]);
    }
    let when = resets_at
        .format(if english {
            "%b %-d, %-I:%M %p"
        } else {
            // Numeric month and day: chrono month names are English only.
            "%m-%d %H:%M"
        })
        .to_string();
    locale::format_locale(lang, locale::LocaleKey::ResetsAtLabel, &[&when])
}

fn normalize_reset_description(desc: &str, lang: codexbar::settings::Language) -> String {
    let trimmed = desc.trim();
    let lower = trimmed.to_ascii_lowercase();
    let prefix_len = ["resets in ", "reset in ", "in "]
        .iter()
        .find(|&&p| lower.starts_with(p))
        .map(|p| p.len())
        .unwrap_or(0);
    let body = trimmed[prefix_len..].trim_start();
    if let Some(countdown) = localized_countdown(body, lang) {
        return countdown;
    }
    if prefix_len == 0 {
        // "Resets Apr 3, 2pm" / "Resets at 23:30": a clock time, not a countdown.
        for prefix in ["resets ", "reset "] {
            if lower.starts_with(prefix) {
                let rest = trimmed[prefix.len()..].trim_start();
                return match rest.get(..3) {
                    Some(at) if at.eq_ignore_ascii_case("at ") => locale::format_locale(
                        lang,
                        locale::LocaleKey::ResetsAtTime,
                        &[rest[3..].trim_start()],
                    ),
                    _ => locale::format_locale(lang, locale::LocaleKey::ResetsAtLabel, &[rest]),
                };
            }
        }
    }
    format!(
        "{} {body}",
        locale::get_text(lang, locale::LocaleKey::ResetsInShort)
    )
}

/// Localize an English countdown body ("2h 10m", "12 hours", "30 seconds").
fn localized_countdown(body: &str, lang: codexbar::settings::Language) -> Option<String> {
    let (mut days, mut hours, mut minutes, mut seconds) = (0u64, 0u64, 0u64, 0u64);
    let mut tokens = body.split_whitespace().peekable();
    let mut any = false;
    let mut pad_minutes = false;
    while let Some(token) = tokens.next() {
        let lower = token.to_ascii_lowercase();
        let digits = lower.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let value: u64 = digits.parse().ok()?;
        let unit = if digits.len() < lower.len() {
            lower[digits.len()..].to_string()
        } else {
            tokens.next()?.to_ascii_lowercase()
        };
        match unit.as_str() {
            "d" | "day" | "days" => days += value,
            "h" | "hour" | "hours" => hours += value,
            "m" | "min" | "minute" | "minutes" => {
                pad_minutes = digits.len() == 2 && digits.starts_with('0');
                minutes += value
            }
            "s" | "second" | "seconds" => seconds += value,
            _ => return None,
        }
        any = true;
    }
    if !any {
        return None;
    }
    if seconds > 0 {
        minutes += seconds.div_ceil(60);
    }
    let fmt = |key, args: &[&str]| locale::format_locale(lang, key, args);
    let m = if pad_minutes && hours > 0 {
        format!("{minutes:02}")
    } else {
        minutes.to_string()
    };
    let (d, h) = (days.to_string(), hours.to_string());
    Some(match (days, hours, minutes) {
        (0, 0, _) => fmt(locale::LocaleKey::ResetsInMinutes, &[&m]),
        (0, _, 0) => fmt(locale::LocaleKey::ResetsInHoursOnly, &[&h]),
        (0, _, _) => fmt(locale::LocaleKey::ResetsInHoursMinutes, &[&h, &m]),
        (_, 0, _) => fmt(locale::LocaleKey::ResetsInDaysOnly, &[&d]),
        _ => fmt(locale::LocaleKey::ResetsInDaysHours, &[&d, &h]),
    })
}

pub(crate) fn friendly_provider_error(id: ProviderId, error: &str) -> String {
    if id != ProviderId::Claude {
        return error.to_string();
    }

    let trimmed = error.trim();
    let lower = trimmed.to_lowercase();

    if lower.contains("swift.cancellationerror")
        || lower.contains("the operation couldn't be completed")
        || lower.contains("the operation could not be completed")
    {
        return "Claude usage fetch was cancelled before usage data was returned. Refresh Claude, or re-authenticate with Claude Code and try again.".to_string();
    }

    if lower.contains("claude oauth credentials not found") {
        return "Claude sign-in was not found. Run `claude` once to authenticate, then refresh Claude in Win-CodexBar.".to_string();
    }

    if lower.contains("oauth token expired") || lower.contains("token invalid or expired") {
        return "Claude sign-in expired. Run `claude` to refresh your Claude Code login, then refresh Claude in Win-CodexBar.".to_string();
    }

    if trimmed == "Authentication required" {
        return "Claude needs sign-in before Win-CodexBar can read usage. Run `claude` once, or add Claude cookies in Provider settings.".to_string();
    }

    if lower.starts_with("claude usage failed from all configured sources.") {
        return trimmed
            .replace(
                "OAuth: OAuth error: Claude OAuth credentials not found. Run `claude` to authenticate.",
                "OAuth: sign-in not found",
            )
            .replace(
                "Web: No cookies available for web API",
                "Web: no Claude cookies available",
            )
            .replace(
                "CLI: Provider not installed:",
                "CLI: not installed:",
            );
    }

    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::core::RateWindow;
    use codexbar::settings::Language;

    #[test]
    fn detail_backed_description_is_never_a_tray_reset_label() {
        let window = RateWindowSnapshot::from_rate_window(
            &RateWindow::with_details(
                13.0,
                None,
                None,
                Some("34.07 EUR / 255.00 EUR · 220.93 EUR remaining".to_string()),
            )
            .with_description_as_detail(),
        );

        assert!(window.description_is_detail);
        assert_eq!(
            compact_tray_status_label(&window, Language::English, true, true),
            "13% used"
        );
    }

    #[test]
    fn detail_backed_window_keeps_its_countdown_when_reset_is_known() {
        let window = RateWindowSnapshot::from_rate_window(
            &RateWindow::with_details(
                13.0,
                None,
                Some(chrono::Utc::now() + chrono::Duration::minutes(125)),
                Some("34.07 EUR / 255.00 EUR · 220.93 EUR remaining".to_string()),
            )
            .with_description_as_detail(),
        );

        let label = compact_tray_status_label(&window, Language::English, true, true);

        assert!(label.starts_with("13% used • "), "{label}");
        assert!(!label.contains("EUR"), "{label}");
    }

    #[test]
    fn english_countdowns_follow_the_ui_language() {
        let ru = Language::Russian;
        assert_eq!(
            normalize_reset_description("Resets in 12 hours", ru),
            "Сброс через 12 ч"
        );
        assert_eq!(
            normalize_reset_description("Resets in 2h 10m", ru),
            "Сброс через 2 ч 10 мин"
        );
        assert_eq!(
            normalize_reset_description("Resets in 30 seconds", ru),
            "Сброс через 1 мин"
        );
        assert_eq!(
            normalize_reset_description("in 5 days", Language::English),
            "Resets in 5d"
        );
        assert_eq!(
            normalize_reset_description("Resets Apr 3, 2pm", Language::English),
            "Resets Apr 3, 2pm"
        );
        assert_eq!(
            normalize_reset_description("Resets at 23:30 (UTC)", ru),
            "Сброс в 23:30 (UTC)"
        );
    }

    #[test]
    fn clock_reset_mode_shows_the_local_time_for_today_tomorrow_and_later() {
        use chrono::TimeZone;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 10, 0, 0)
            .unwrap();
        let at = |day: u32, hour: u32, minute: u32| {
            chrono::Local
                .with_ymd_and_hms(2026, 6, day, hour, minute, 0)
                .unwrap()
        };

        assert_eq!(
            format_compact_reset_clock_at(at(15, 15, 30), now, Language::English),
            "Resets 3:30 PM"
        );
        assert_eq!(
            format_compact_reset_clock_at(at(16, 9, 5), now, Language::English),
            "Resets tomorrow, 9:05 AM"
        );
        // Five days out (Jun 20, a Saturday) now names the weekday.
        assert_eq!(
            format_compact_reset_clock_at(at(20, 18, 45), now, Language::English),
            "Resets Sat 6:45 PM"
        );
        assert_eq!(
            format_compact_reset_clock_at(at(22, 18, 45), now, Language::English),
            "Resets Jun 22, 6:45 PM"
        );
        let japanese = format_compact_reset_clock_at(at(15, 15, 30), now, Language::Japanese);
        assert!(
            japanese.contains("15:30") && !japanese.contains("PM"),
            "{japanese}"
        );
        let later = format_compact_reset_clock_at(at(20, 18, 45), now, Language::Japanese);
        assert!(
            later.contains("土 18:45") && !later.contains("06-20"),
            "{later}"
        );
        let date = format_compact_reset_clock_at(at(22, 18, 45), now, Language::Japanese);
        assert!(date.contains("06-22 18:45"), "{date}");
    }

    #[test]
    fn clock_reset_mode_uses_weekdays_two_to_six_days_ahead() {
        use chrono::{Datelike, Days, TimeZone, Weekday};
        let now = chrono::DateTime::from_timestamp(1_797_465_600, 0)
            .unwrap()
            .with_timezone(&chrono::Local);
        let today = now.date_naive();
        let at_date = |date: chrono::NaiveDate, hour: u32, minute: u32, second: u32| {
            chrono::Local
                .from_local_datetime(&date.and_hms_opt(hour, minute, second).unwrap())
                .earliest()
                .unwrap()
        };
        let weekday_english = |date: chrono::NaiveDate| match date.weekday() {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        };
        let weekday_japanese = |date: chrono::NaiveDate| match date.weekday() {
            Weekday::Mon => "月",
            Weekday::Tue => "火",
            Weekday::Wed => "水",
            Weekday::Thu => "木",
            Weekday::Fri => "金",
            Weekday::Sat => "土",
            Weekday::Sun => "日",
        };

        // Two days out names the weekday.
        let two_days_date = today + Days::new(2);
        let two_days = at_date(two_days_date, 9, 0, 0);
        assert_eq!(
            format_compact_reset_clock_at(two_days, now, Language::English),
            format!("Resets {} 9:00 AM", weekday_english(two_days_date))
        );
        assert_eq!(
            format_compact_reset_clock_at(two_days, now, Language::Japanese),
            format!("リセット {} 09:00", weekday_japanese(two_days_date))
        );

        // The last second before midnight seven days out names the weekday.
        let six_days_date = today + Days::new(6);
        let last_second = at_date(six_days_date, 23, 59, 59);
        assert_eq!(
            format_compact_reset_clock_at(last_second, now, Language::English),
            format!("Resets {} 11:59 PM", weekday_english(six_days_date))
        );

        // Yesterday and the seventh day keep the date.
        let yesterday = at_date(today - Days::new(1), 9, 0, 0);
        assert_eq!(
            format_compact_reset_clock_at(yesterday, now, Language::English),
            format!("Resets {}", yesterday.format("%b %-d, %-I:%M %p"))
        );
        let seven_days = at_date(today + Days::new(7), 9, 0, 0);
        assert_eq!(
            format_compact_reset_clock_at(seven_days, now, Language::English),
            format!("Resets {}", seven_days.format("%b %-d, %-I:%M %p"))
        );

        // Today and tomorrow keep their wording.
        assert_eq!(
            format_compact_reset_clock_at(now, now, Language::English),
            format!("Resets {}", now.format("%-I:%M %p"))
        );
        let tomorrow = at_date(today + Days::new(1), 9, 0, 0);
        assert_eq!(
            format_compact_reset_clock_at(tomorrow, now, Language::English),
            "Resets tomorrow, 9:00 AM"
        );
    }

    #[test]
    fn clock_reset_mode_replaces_the_countdown_in_the_tray_label() {
        let window = RateWindowSnapshot::from_rate_window(&RateWindow::with_details(
            13.0,
            None,
            Some(chrono::Utc::now() + chrono::Duration::minutes(125)),
            None,
        ));

        let countdown = compact_tray_status_label(&window, Language::English, true, true);
        let clock = compact_tray_status_label(&window, Language::English, true, false);

        assert!(countdown.starts_with("13% used • "), "{countdown}");
        assert!(clock.starts_with("13% used • "), "{clock}");
        assert_ne!(clock, countdown);
        assert!(!clock.contains("Resets in"), "{clock}");
    }
}
