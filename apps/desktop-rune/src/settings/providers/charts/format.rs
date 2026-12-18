//! Number, cost and colour formatting for the provider charts. Pure functions, unit tested.

pub const CREDITS_RGB: u32 = 0x49a3b0;
pub const SERVICE_CLI_RGB: u32 = 0x428cf5;
pub const SERVICE_REVIEW_RGB: u32 = 0xf0872e;
pub const SERVICE_API_RGB: u32 = 0x75bf5c;
pub const SERVICE_SLOTS: [u32; 5] = [0xcc73eb, 0x42c7db, 0xf0bc42, 0xeb5757, 0x9c9c9c];

/// Series colour for a provider key (upstream chart palette).
pub fn chart_rgb(key: &str) -> u32 {
    match key {
        "claude" => 0xcc7c5e,
        "codex" => 0x49a3b0,
        _ => 0x0a84ff,
    }
}

/// Colour of one usage service, by name first, then by position.
pub fn service_colour(service: &str, index: usize) -> u32 {
    let lower = service.to_ascii_lowercase();
    if lower == "cli" {
        SERVICE_CLI_RGB
    } else if lower.contains("github") && lower.contains("review") {
        SERVICE_REVIEW_RGB
    } else if lower.contains("api") {
        SERVICE_API_RGB
    } else {
        SERVICE_SLOTS[index % SERVICE_SLOTS.len()]
    }
}

/// Thousands separators: 1234567 becomes "1,234,567".
pub fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn approx_prefix(complete: bool, estimated: bool) -> &'static str {
    if complete && !estimated { "" } else { "~" }
}

/// Token count; "~" marks an incomplete or estimated value, a missing value shows a dash.
pub fn format_tokens(total: Option<u64>, complete: bool, estimated: bool) -> String {
    match total {
        None => "—".to_string(),
        Some(total) => format!(
            "{}{}",
            approx_prefix(complete, estimated),
            group_digits(total)
        ),
    }
}

/// Cost in US dollars with two decimals; "~" marks an incomplete or estimated value.
pub fn format_cost(total: Option<f64>, complete: bool, estimated: bool) -> String {
    match total {
        None => "—".to_string(),
        Some(total) => format!("{}${:.2}", approx_prefix(complete, estimated), total),
    }
}

/// Keeps the last `n` items in their original order.
pub fn last_n<T>(mut items: Vec<T>, n: usize) -> Vec<T> {
    let start = items.len().saturating_sub(n);
    items.split_off(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_digits_adds_separators() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1_234_567), "1,234,567");
    }

    #[test]
    fn format_tokens_marks_approximate_values() {
        assert_eq!(format_tokens(None, true, false), "—");
        assert_eq!(format_tokens(Some(1234), true, false), "1,234");
        assert_eq!(format_tokens(Some(1234), false, false), "~1,234");
        assert_eq!(format_tokens(Some(1234), true, true), "~1,234");
    }

    #[test]
    fn format_cost_marks_approximate_values() {
        assert_eq!(format_cost(None, true, false), "—");
        assert_eq!(format_cost(Some(1.5), true, false), "$1.50");
        assert_eq!(format_cost(Some(1.5), false, false), "~$1.50");
    }

    #[test]
    fn last_n_keeps_the_tail_in_order() {
        assert_eq!(last_n(vec![1, 2, 3, 4], 2), vec![3, 4]);
        assert_eq!(last_n(vec![1], 5), vec![1]);
    }

    #[test]
    fn service_colour_follows_tauri_rules() {
        assert_eq!(service_colour("CLI", 3), SERVICE_CLI_RGB);
        assert_eq!(service_colour("GitHub Review", 0), SERVICE_REVIEW_RGB);
        assert_eq!(service_colour("API usage", 0), SERVICE_API_RGB);
        assert_eq!(service_colour("other", 6), SERVICE_SLOTS[1]);
    }
}
