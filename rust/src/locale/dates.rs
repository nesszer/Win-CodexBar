//! Short dates, clock times and grouped numbers per UI language, matching what
//! the Tauri app gets from the browser's Intl for the same locales.

use crate::settings::Language as L;
use chrono::Weekday;

/// "3:04 PM", "15:04", "下午3:04".
pub fn clock_time(lang: L, hour: u32, minute: u32) -> String {
    let (h12, pm) = ((hour + 11) % 12 + 1, hour >= 12);
    let pick = |am: &'static str, after: &'static str| if pm { after } else { am };
    match lang {
        L::English => format!("{h12}:{minute:02} {}", pick("AM", "PM")),
        L::Spanish => format!("{h12}:{minute:02} {}", pick("a.m.", "p.m.")),
        L::ChineseTraditional => format!("{}{h12}:{minute:02}", pick("上午", "下午")),
        L::Korean => format!("{} {h12}:{minute:02}", pick("오전", "오후")),
        _ => format!("{hour}:{minute:02}"),
    }
}

/// "Mon", "周一", "пн".
pub fn short_weekday(lang: L, day: Weekday) -> &'static str {
    let names = match lang {
        L::English => ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
        L::Chinese => ["周一", "周二", "周三", "周四", "周五", "周六", "周日"],
        L::ChineseTraditional => ["週一", "週二", "週三", "週四", "週五", "週六", "週日"],
        L::Japanese => ["月", "火", "水", "木", "金", "土", "日"],
        L::Korean => ["월", "화", "수", "목", "금", "토", "일"],
        L::Spanish => ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"],
        L::PortugueseBrazil => ["seg.", "ter.", "qua.", "qui.", "sex.", "sáb.", "dom."],
        L::Russian => ["пн", "вт", "ср", "чт", "пт", "сб", "вс"],
        L::Turkish => ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"],
        L::Ukrainian => ["пн", "вт", "ср", "чт", "пт", "сб", "нд"],
        L::Czech => ["po", "út", "st", "čt", "pá", "so", "ne"],
    };
    names[day.num_days_from_monday() as usize]
}

/// "Jan 5", "1月5日", "5 янв. 2027 г."; `month` is 1 to 12.
pub fn short_date(lang: L, month: u32, day: u32, year: Option<i32>) -> String {
    const EN: &str = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
    const ES: &str = "ene feb mar abr may jun jul ago sep oct nov dic";
    const PT: &str = "jan. fev. mar. abr. mai. jun. jul. ago. set. out. nov. dez.";
    const RU: &str = "янв. февр. мар. апр. мая июн. июл. авг. сент. окт. нояб. дек.";
    const TR: &str = "Oca Şub Mar Nis May Haz Tem Ağu Eyl Eki Kas Ara";
    const UK: &str = "січ. лют. бер. квіт. трав. черв. лип. серп. вер. жовт. лист. груд.";
    let name = |names: &'static str| {
        let index = month.saturating_sub(1) as usize;
        names.split(' ').nth(index).unwrap_or_default()
    };
    // The year with the text before and after it, or nothing.
    let year = |before: &str, after: &str| match year {
        Some(y) => format!("{before}{y}{after}"),
        None => String::new(),
    };
    match lang {
        L::English => format!("{} {day}{}", name(EN), year(", ", "")),
        L::Chinese | L::ChineseTraditional | L::Japanese => {
            format!("{}{month}月{day}日", year("", "年"))
        }
        L::Korean => format!("{}{month}월 {day}일", year("", "년 ")),
        L::Spanish => format!("{day} {}{}", name(ES), year(" ", "")),
        L::PortugueseBrazil => format!("{day} de {}{}", name(PT), year(" de ", "")),
        L::Russian => format!("{day} {}{}", name(RU), year(" ", " г.")),
        L::Turkish => format!("{day} {}{}", name(TR), year(" ", "")),
        L::Ukrainian => format!("{day} {}{}", name(UK), year(" ", " р.")),
        L::Czech => format!("{day}. {month}.{}", year(" ", "")),
    }
}

/// A date and a clock time joined the way the language writes them.
pub fn with_time(lang: L, date: &str, time: &str) -> String {
    match lang {
        L::English | L::Spanish | L::PortugueseBrazil | L::Russian | L::Ukrainian => {
            format!("{date}, {time}")
        }
        _ => format!("{date} {time}"),
    }
}

/// The thousands and decimal separators.
pub fn number_separators(lang: L) -> (char, char) {
    match lang {
        L::PortugueseBrazil | L::Turkish => ('.', ','),
        L::Russian | L::Ukrainian | L::Czech => ('\u{a0}', ','),
        _ => (',', '.'),
    }
}

/// CLDR plural category of a whole number, for the languages with their own
/// "one", "few" and "many" texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    One,
    Few,
    Many,
    Other,
}

pub fn plural(lang: L, n: i64) -> Plural {
    match lang {
        L::Chinese | L::ChineseTraditional | L::Japanese | L::Korean => Plural::Other,
        L::Russian | L::Ukrainian => match (n % 10, n % 100) {
            (_, 11..=14) => Plural::Many,
            (1, _) => Plural::One,
            (2..=4, _) => Plural::Few,
            _ => Plural::Many,
        },
        L::Czech if (2..=4).contains(&n) => Plural::Few,
        _ if n == 1 => Plural::One,
        _ => Plural::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times_match_the_browser_formats() {
        let full = |lang| {
            with_time(
                lang,
                &short_date(lang, 1, 5, Some(2026)),
                &clock_time(lang, 15, 4),
            )
        };
        let cases = [
            (L::English, "Jan 5, 2026, 3:04 PM"),
            (L::Chinese, "2026年1月5日 15:04"),
            (L::ChineseTraditional, "2026年1月5日 下午3:04"),
            (L::Japanese, "2026年1月5日 15:04"),
            (L::Korean, "2026년 1월 5일 오후 3:04"),
            (L::Spanish, "5 ene 2026, 3:04 p.m."),
            (L::PortugueseBrazil, "5 de jan. de 2026, 15:04"),
            (L::Russian, "5 янв. 2026 г., 15:04"),
            (L::Turkish, "5 Oca 2026 15:04"),
            (L::Ukrainian, "5 січ. 2026 р., 15:04"),
            (L::Czech, "5. 1. 2026 15:04"),
        ];
        for (lang, expected) in cases {
            assert_eq!(full(lang), expected);
        }
        assert_eq!(short_date(L::Russian, 12, 5, None), "5 дек.");
        assert_eq!(clock_time(L::English, 0, 4), "12:04 AM");
        assert_eq!(clock_time(L::Korean, 12, 4), "오후 12:04");
    }

    #[test]
    fn plural_categories() {
        for (n, expected) in [
            (1, Plural::One),
            (3, Plural::Few),
            (5, Plural::Many),
            (11, Plural::Many),
            (21, Plural::One),
        ] {
            assert_eq!(plural(L::Russian, n), expected, "{n}");
        }
        assert_eq!(plural(L::Czech, 5), Plural::Other);
        assert_eq!(plural(L::English, 1), Plural::One);
        assert_eq!(plural(L::Japanese, 1), Plural::Other);
    }
}
