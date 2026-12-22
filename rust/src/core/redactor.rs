//! Personal Info Redaction
//!
//! Redacts email addresses and other personal information for privacy,
//! useful when streaming or sharing screen.

use regex_lite::{Captures, Regex};
use std::sync::OnceLock;

/// Placeholder for emails redacted out of logs, where a marker shows that
/// something was removed.
pub const EMAIL_PLACEHOLDER: &str = "Hidden";

/// Hide Personal Info removes emails from what the user sees, leaving no
/// placeholder (Mac `PersonalInfoRedactor.emailPlaceholder = ""`).
pub const UI_EMAIL_PLACEHOLDER: &str = "";

/// Get the compiled email regex
fn email_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        // Case-insensitive email pattern
        Regex::new(r"(?i)[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}").expect("Invalid email regex")
    })
}

/// Space before punctuation, left behind when an email is removed.
fn space_before_punctuation_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"\s+([:.,;])").expect("Invalid punctuation regex"))
}

fn repeated_space_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"\s{2,}").expect("Invalid space regex"))
}

fn bearer_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"(?i)(Bearer\s+)[^\s,;]+").expect("Invalid bearer regex"))
}

/// `Authorization: Basic <base64>`, plain or as a JSON pair. Only after an
/// authorization key, so the word "Basic" in prose (a plan name) is kept.
fn basic_auth_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r#"(?i)(\bauthorization"?\s*[:=]\s*"?\s*Basic\s+)[^\s",;]+"#)
            .expect("Invalid basic auth regex")
    })
}

/// API-key headers (`x-api-key: ...`, `x-goog-api-key: ...`). Runs after the
/// key=value rules so its value can't swallow the next secret's key.
fn api_key_header_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r#"(?i)(\b(?:x-api-key|x-goog-api-key)\s*[:=]\s*)[^\s,;"]+"#)
            .expect("Invalid API key header regex")
    })
}

fn cookie_header_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)((?:cookie|set-cookie)\s*:\s*)[^\r\n]+")
            .expect("Invalid cookie header regex")
    })
}

fn query_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)([?&](?:token|code|device_code|verification_code|authorization_code|client_secret|api_key|access_token|refresh_token)=)[^&#\s]+",
        )
        .expect("Invalid query secret regex")
    })
}

fn json_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)("?(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)"?\s*[:=]\s*")(?:(?:[^"\\]|\\.)+|[^"]+)""#,
        )
        .expect("Invalid JSON secret regex")
    })
}

/// The key and opening quote of a JSON secret pair escaped inside another
/// string (`{\"token\":\"abc\"}`), as when a provider error quotes a response
/// body. Group 1 is the backslash run before the value's opening quote.
fn escaped_json_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)\\+"(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\\+"\s*:\s*(\\+)""#,
        )
        .expect("Invalid escaped JSON secret regex")
    })
}

/// Length of an escaped JSON value whose opening quote has `depth`
/// backslashes, and whether a quote closed it. A quote inside the value has a
/// longer backslash run; a shorter one ends the string around the JSON. A
/// value without a closing quote ends with its line.
fn escaped_value_len(text: &str, depth: usize) -> (usize, bool) {
    let mut backslashes = 0;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'\\' => backslashes += 1,
            b'\r' | b'\n' => return (index, false),
            b'"' if backslashes < depth => return (index - backslashes, true),
            b'"' if backslashes % (2 * (depth + 1)) == depth => return (index - depth, true),
            _ => backslashes = 0,
        }
    }
    (text.len(), false)
}

/// The name of a secret inside a value, or a value ending where another secret
/// starts. Replacing such a value early would hide the name that the other rules
/// need to find the next secret (`{\"token\":\"cut off password="abc"`).
fn secret_name_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:api_key|apiKey|x-api-key|x-goog-api-key|token|code|secret|password|cookie|authorization)["'\\]*\s*(?:[:=]|$)|bearer\s+$"#,
        )
        .expect("Invalid secret name regex")
    })
}

/// Whether an escaped value is one bearer token that can be redacted before the
/// other rules run: it names no other secret, and only quotes and brackets come
/// between it and the next separator, as other text may belong to another secret.
fn is_lone_bearer(value: &str, after: &str) -> bool {
    let is_bearer = value
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("bearer "));
    is_bearer
        && after
            .trim_start_matches(['\\', '"', '\'', '}', ']'])
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || matches!(c, ',' | ';'))
        && !secret_name_regex().is_match(value)
}

/// Redacts escaped JSON secrets and keeps their quotes. The first run takes only
/// bearer tokens, the `last` run takes every value.
fn redact_escaped_json(text: &str, last: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(captures) = escaped_json_secret_regex().captures(rest) {
        let (Some(pair), Some(quote)) = (captures.get(0), captures.get(1)) else {
            break;
        };
        let (before, value) = rest.split_at(pair.end());
        let (len, closed) = escaped_value_len(value, quote.as_str().len());
        out.push_str(before);
        let (secret, after) = value.split_at(len);
        if len > 0 && (last || (closed && is_lone_bearer(secret, after))) {
            out.push_str("[REDACTED]");
            rest = after;
        } else {
            rest = value;
        }
    }
    out.push_str(rest);
    out
}

/// Group 2 is an auth header used as the value (`password=x-api-key: abc`).
/// It is kept when a plain value follows, for the header rules to redact.
fn secret_field_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b\s*[:=]\s*)(?:((?:x-api-key|x-goog-api-key)(?:\s+[:=]|[:=]\s)|authorization\s*[:=]\s*basic\s)|\[REDACTED\]|"(?:[^"\\]|\\.)*"[^\s,;}\]]*|'[^']*'[^\s,;}\]]*|[^\s,;}\]]+|\][^\s,;}]*)"#,
        )
        .expect("Invalid secret field regex")
    })
}

fn api_key_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:sk|ghp|gho|github_pat|zai|nanogpt|openrouter|fk)-[A-Za-z0-9_\-]{8,}\b",
        )
        .expect("Invalid API key regex")
    })
}

/// Redacts local secrets before they enter logs or frontend-visible errors.
pub struct SecretRedactor;

/// Each pass only swaps text for markers, so extra passes can redact more, never reveal.
const MAX_REDACT_PASSES: usize = 4;

impl SecretRedactor {
    pub fn redact(text: &str) -> String {
        let mut redacted = Self::redact_once(text);
        if redacted == text {
            return redacted;
        }
        for _ in 1..MAX_REDACT_PASSES {
            let next = Self::redact_once(&redacted);
            if next == redacted {
                break;
            }
            redacted = next;
        }
        redacted
    }

    fn redact_once(text: &str) -> String {
        // Before the bearer rule, whose value would take the closing `\"`.
        let redacted = redact_escaped_json(text, false);
        let redacted = bearer_regex().replace_all(&redacted, "${1}[REDACTED]");
        let redacted = cookie_header_regex().replace_all(&redacted, "${1}[REDACTED]");
        let redacted = query_secret_regex().replace_all(&redacted, "${1}[REDACTED]");
        let redacted = json_secret_regex().replace_all(&redacted, "${1}[REDACTED]\"");
        let fields = redacted;
        let redacted = secret_field_regex().replace_all(&fields, |captures: &Captures| {
            let header_value = captures
                .get(2)
                .and_then(|header| fields[header.end()..].split_whitespace().next());
            if header_value.is_some_and(|value| !secret_name_regex().is_match(value)) {
                captures[0].to_string()
            } else {
                // A value ends at its first space, so keep the header's from there.
                let rest = captures.get(2).map_or("", |header| {
                    let header = header.as_str();
                    header
                        .find(char::is_whitespace)
                        .map_or("", |at| &header[at..])
                });
                format!("{}[REDACTED]{rest}", &captures[1])
            }
        });
        let redacted = basic_auth_regex().replace_all(&redacted, "${1}[REDACTED]");
        let redacted = api_key_header_regex().replace_all(&redacted, "${1}[REDACTED]");
        let redacted = api_key_regex().replace_all(&redacted, "[REDACTED]");
        // The other rules have now redacted any secret named inside a value.
        redact_escaped_json(&redacted, true)
    }
}

/// Personal information redactor
pub struct PersonalInfoRedactor;

impl PersonalInfoRedactor {
    /// Redact a single email address if privacy mode is enabled
    ///
    /// # Arguments
    /// * `email` - The email address to potentially redact
    /// * `is_enabled` - Whether privacy/redaction mode is enabled
    ///
    /// # Returns
    /// The original email if disabled, or an empty string if enabled
    /// (Mac `PersonalInfoRedactor.redactEmail`)
    pub fn redact_email(email: Option<&str>, is_enabled: bool) -> String {
        match email {
            Some(e) if !e.trim().is_empty() => {
                if is_enabled {
                    UI_EMAIL_PLACEHOLDER.to_string()
                } else {
                    e.to_string()
                }
            }
            _ => String::new(),
        }
    }

    /// Redact all email addresses in a text string for a log line
    ///
    /// # Arguments
    /// * `text` - The text containing potential email addresses
    /// * `is_enabled` - Whether privacy/redaction mode is enabled
    ///
    /// # Returns
    /// The text with all emails replaced with "Hidden" if enabled
    pub fn redact_emails_in_text(text: Option<&str>, is_enabled: bool) -> Option<String> {
        let text = text?;
        if !is_enabled {
            return Some(text.to_string());
        }

        let regex = email_regex();
        Some(regex.replace_all(text, EMAIL_PLACEHOLDER).to_string())
    }

    /// Remove every email from user-visible text when Hide Personal Info is
    /// on, then tidy the gap it leaves (Mac `PersonalInfoRedactor.redactEmails`,
    /// `PersonalInfoRedactor.swift:41-55`): "Signed in as a@b.com." becomes
    /// "Signed in as.".
    pub fn hide_emails_in_text(text: Option<&str>, is_enabled: bool) -> Option<String> {
        let text = text?;
        if !is_enabled || !email_regex().is_match(text) {
            return Some(text.to_string());
        }
        let removed = email_regex().replace_all(text, UI_EMAIL_PLACEHOLDER);
        let removed = space_before_punctuation_regex().replace_all(&removed, "${1}");
        let removed = repeated_space_regex().replace_all(&removed, " ");
        Some(removed.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_email_disabled() {
        let email = "test@example.com";
        assert_eq!(
            PersonalInfoRedactor::redact_email(Some(email), false),
            email
        );
    }

    #[test]
    fn test_redact_email_enabled() {
        let email = "test@example.com";
        assert_eq!(PersonalInfoRedactor::redact_email(Some(email), true), "");
    }

    #[test]
    fn test_redact_email_none() {
        assert_eq!(PersonalInfoRedactor::redact_email(None, true), "");
        assert_eq!(PersonalInfoRedactor::redact_email(Some(""), true), "");
        assert_eq!(PersonalInfoRedactor::redact_email(Some("  "), true), "");
    }

    #[test]
    fn test_redact_emails_in_text() {
        let text = "Contact me at user@example.com or admin@test.org for help";
        let result = PersonalInfoRedactor::redact_emails_in_text(Some(text), true);
        assert_eq!(
            result,
            Some("Contact me at Hidden or Hidden for help".to_string())
        );
    }

    #[test]
    fn test_redact_emails_disabled() {
        let text = "Contact me at user@example.com";
        let result = PersonalInfoRedactor::redact_emails_in_text(Some(text), false);
        assert_eq!(result, Some(text.to_string()));
    }

    #[test]
    fn hide_emails_in_text_removes_emails_without_a_placeholder() {
        for (input, expected) in [
            ("proof@example.com", ""),
            ("Signed in as proof@example.com.", "Signed in as."),
            ("proof@example.com's Organization", "'s Organization"),
            (
                "Contact me at user@example.com or admin@test.org for help",
                "Contact me at or for help",
            ),
            ("Account: proof@example.com, Pro", "Account:, Pro"),
            ("No email here", "No email here"),
        ] {
            let hidden =
                PersonalInfoRedactor::hide_emails_in_text(Some(input), true).expect("text");
            assert_eq!(hidden, expected, "{input}");
            assert!(!hidden.contains('@'), "{input}");
            assert!(!hidden.contains("example.com"), "{input}");
        }
        assert_eq!(
            PersonalInfoRedactor::hide_emails_in_text(Some("proof@example.com"), false),
            Some("proof@example.com".to_string())
        );
        assert_eq!(PersonalInfoRedactor::hide_emails_in_text(None, true), None);
    }

    #[test]
    fn redacts_cookie_header_values() {
        let input = "cookie: session=abc123; cf_clearance=secret";
        let redacted = SecretRedactor::redact(input);
        assert!(!redacted.contains("abc123"));
        assert!(!redacted.contains("secret"));
        assert_eq!(redacted, "cookie: [REDACTED]");
    }

    #[test]
    fn redacts_bearer_tokens() {
        let input = "Authorization: Bearer sk-test-secret-token";
        assert_eq!(
            SecretRedactor::redact(input),
            "Authorization: Bearer [REDACTED]"
        );
    }

    #[test]
    fn redacts_url_query_tokens() {
        let input = "https://example.com/callback?token=abc&code=def";
        let redacted = SecretRedactor::redact(input);
        assert!(!redacted.contains("abc"));
        assert!(!redacted.contains("def"));
        assert!(redacted.contains("token=[REDACTED]"));
        assert!(redacted.contains("code=[REDACTED]"));
    }

    #[test]
    fn redacts_json_secret_fields() {
        let input = r#"{"api_key":"secret-value","client_secret":"other-secret"}"#;
        let redacted = SecretRedactor::redact(input);
        assert!(!redacted.contains("secret-value"));
        assert!(!redacted.contains("other-secret"));
        assert!(redacted.contains(r#""api_key":"[REDACTED]""#));
        assert!(redacted.contains(r#""client_secret":"[REDACTED]""#));
    }

    #[test]
    fn redacts_factory_api_keys() {
        let input = "Factory key fk-test-key-abcdef";
        let redacted = SecretRedactor::redact(input);
        assert!(!redacted.contains("fk-test-key"));
        assert_eq!(redacted, "Factory key [REDACTED]");
    }

    #[test]
    fn redacts_oauth_code_and_token_fields() {
        let input = "device_code=DEV-SECRET verification_code: VERIFY-SECRET id_token=ID-SECRET";
        let redacted = SecretRedactor::redact(input);
        assert!(!redacted.contains("DEV-SECRET"));
        assert!(!redacted.contains("VERIFY-SECRET"));
        assert!(!redacted.contains("ID-SECRET"));
        assert_eq!(
            redacted,
            "device_code=[REDACTED] verification_code: [REDACTED] id_token=[REDACTED]"
        );
    }

    /// Bug #1284: provider errors pass through two redacting layers, and a
    /// second `redact` used to append another `]` each time
    /// (`api_key=abc` -> `api_key=[REDACTED]` -> `api_key=[REDACTED]]`).
    #[test]
    fn redact_is_stable_when_it_runs_twice() {
        assert_eq!(SecretRedactor::redact("api_key=abc"), "api_key=[REDACTED]");
        assert_eq!(
            SecretRedactor::redact(&SecretRedactor::redact("api_key=abc")),
            "api_key=[REDACTED]"
        );
    }

    /// Bug #1284: a query marker must not let the key=value rule swallow the
    /// next pair, and a later pass must not eat the `,` after the marker.
    #[test]
    fn redact_keeps_pairs_after_a_query_marker() {
        let redacted = SecretRedactor::redact("?api_key=abc&password = hunter2");
        assert!(!redacted.contains("hunter2"), "{redacted}");
        let url = "GET https://api.example.com/v1?api_key=abc&v=1, status 401";
        let once = SecretRedactor::redact(url);
        assert_eq!(SecretRedactor::redact(&once), once);
    }

    /// Bug #1284: one pass can leave text a second pass still changes (here
    /// the query rule keeps the `,` and the key=value rule then eats it), so
    /// `redact` repeats passes until the text stops changing.
    #[test]
    fn redact_repeats_passes_until_the_text_is_stable() {
        for (input, expected) in [
            ("&api_key=#,", "&api_key=[REDACTED]"),
            ("&access_token=#abc,def", "&access_token=[REDACTED]"),
        ] {
            let once = SecretRedactor::redact(input);
            assert_eq!(once, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    /// Bug #1285: secret shapes the rules used to leave in clear.
    #[test]
    fn redacts_json_password_api_key_headers_and_basic_auth() {
        for (input, expected) in [
            (r#"{"password":"hunter2"}"#, r#"{"password":"[REDACTED]"}"#),
            (r#"{"secret": "s3cr3t"}"#, r#"{"secret": "[REDACTED]"}"#),
            (r#"{"password":"a\"b"}"#, r#"{"password":"[REDACTED]"}"#),
            ("x-api-key: abc123", "x-api-key: [REDACTED]"),
            (
                "X-Goog-Api-Key: abc123, status 403",
                "X-Goog-Api-Key: [REDACTED], status 403",
            ),
            (
                "Authorization: Basic dXNlcjpwYXNz",
                "Authorization: Basic [REDACTED]",
            ),
            (
                r#"{"Authorization":"Basic dXNlcjpwYXNz"}"#,
                r#"{"Authorization":"Basic [REDACTED]"}"#,
            ),
            (r#"password = "two words""#, "password = [REDACTED]"),
            ("secret='two words' next", "secret=[REDACTED] next"),
            ("password=]hunter2", "password=[REDACTED]"),
            ("Basic plan, 5 seats", "Basic plan, 5 seats"),
            (
                "Invalid api-key: please check settings",
                "Invalid api-key: please check settings",
            ),
        ] {
            let once = SecretRedactor::redact(input);
            assert_eq!(once, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    /// Bug #1285 review: the new rules must never redact less than the old
    /// ones (quotes inside a bare value, a trailing backslash in JSON) or
    /// take the next secret's key away from its rule.
    #[test]
    fn new_secret_rules_cover_everything_the_old_rules_did() {
        for (input, leaked) in [
            (r#"password=""hunter2"#, "hunter2"),
            ("password=''hunter2", "hunter2"),
            ("password='don't'", "t'"),
            (r#"secret="ab"cd"#, "cd"),
            (r#"{"token":"abc\"}"#, "abc"),
            (r#"{"apiKey":"abc\"}"#, "abc"),
            ("x-goog-api-key:password :abcZQSEC}", "ZQSEC"),
            ("x-goog-api-key:Cookie: a=ZQSEC", "ZQSEC"),
            ("password=]]hunter2", "hunter2"),
            ("password=]x]hunter2", "hunter2"),
        ] {
            let once = SecretRedactor::redact(input);
            assert!(!once.contains(leaked), "{input} -> {once}");
            assert!(once.contains("[REDACTED]"), "{input} -> {once}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    /// Bug #1300: a JSON secret escaped inside another string, and a secret
    /// field whose value is itself an auth header.
    #[test]
    fn redacts_escaped_json_and_header_shaped_values() {
        for (input, expected) in [
            (
                r#"{\"access_token\":\"eyJ123\"}"#,
                r#"{\"access_token\":\"[REDACTED]\"}"#,
            ),
            (
                r#"error: "{\"error\":{\"password\": \"hunter2\",\"code\":1}}""#,
                r#"error: "{\"error\":{\"password\": \"[REDACTED]\",\"code\":1}}""#,
            ),
            (
                r#"{\\\"token\\\":\\\"abc\\\"}"#,
                r#"{\\\"token\\\":\\\"[REDACTED]\\\"}"#,
            ),
            (
                r#"{\"code\":\"rate_limited\"}"#,
                r#"{\"code\":\"rate_limited\"}"#,
            ),
            (
                r#"{\"password\":\"ab\\\"cdSECRET\",\"code\":1}"#,
                r#"{\"password\":\"[REDACTED]\",\"code\":1}"#,
            ),
            (
                r#"{\"token\":\"Bearer abc123\",\"code\":1}"#,
                r#"{\"token\":\"[REDACTED]\",\"code\":1}"#,
            ),
            (
                "{\\\"token\\\":\\\"Bearer abc\\\"}\nHTTP 401\nretrying \"codex\"",
                "{\\\"token\\\":\\\"[REDACTED]\\\"}\nHTTP 401\nretrying \"codex\"",
            ),
            (
                "{\\\"token\\\":\\\"abc\nHTTP 500 from server",
                "{\\\"token\\\":\\\"[REDACTED]\nHTTP 500 from server",
            ),
            (
                r#"body: "{\"token\":\"abc" status 500"#,
                r#"body: "{\"token\":\"[REDACTED]" status 500"#,
            ),
            ("password=x-api-key: abc", "password=x-api-key: [REDACTED]"),
            (
                "secret=Authorization: Basic abc",
                "secret=Authorization: Basic [REDACTED]",
            ),
            (
                "password=x-goog-api-key:abc next",
                "password=[REDACTED] next",
            ),
            (
                "password=x-api-key:\nrefresh_token: SECRET",
                "password=[REDACTED]\nrefresh_token: [REDACTED]",
            ),
            (
                "password=x-api-key: x-api-key: SECRET",
                "password=[REDACTED] x-api-key: [REDACTED]",
            ),
            (
                "password=x-api-key: secret: SECRET",
                "password=[REDACTED] secret: [REDACTED]",
            ),
            (
                "password=authorization: password = SECRET",
                "password=[REDACTED] password = [REDACTED]",
            ),
            (
                "password=x-api-key= password= SECRET",
                "password=[REDACTED] password= [REDACTED]",
            ),
            (
                "password=x-api-key: &x-api-key: SECRET",
                "password=[REDACTED] &x-api-key: [REDACTED]",
            ),
            (
                "password=authorization: Basic x-api-key: SECRET",
                "password=[REDACTED] Basic x-api-key: [REDACTED]",
            ),
            (
                r#"{\"token\":\"cut off password="SECRET" status 500"#,
                r#"{\"token\":\"[REDACTED]"#,
            ),
            (
                r#"{\"token\":\"cut off password=\"SECRET\" status 500"#,
                r#"{\"token\":\"[REDACTED]"#,
            ),
        ] {
            let once = SecretRedactor::redact(input);
            assert_eq!(once, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    /// Bug #1285 review: API-key headers with a quoted value, plain or as a
    /// JSON header map.
    #[test]
    fn redacts_quoted_api_key_headers() {
        for (input, expected) in [
            (
                r#"X-Goog-Api-Key: "AIzaSyExample123""#,
                r#"X-Goog-Api-Key: "[REDACTED]""#,
            ),
            (
                r#"{"x-goog-api-key": "AIzaSyExample123"}"#,
                r#"{"x-goog-api-key": "[REDACTED]"}"#,
            ),
            (r#"x-api-key="abc123""#, r#"x-api-key="[REDACTED]""#),
        ] {
            let once = SecretRedactor::redact(input);
            assert_eq!(once, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;

    /// One secret-bearing template per `SecretRedactor::redact` rule, in the
    /// order the rules run. `{s}` is replaced by the generated secret.
    const SECRET_FORMS: [&str; 17] = [
        "Bearer {s}",
        "Cookie: session={s}",
        "https://api.example.com/cb?token={s}&x=1",
        "{\"access_token\":\"{s}\"}",
        "api_key={s}",
        "sk-{s}",
        "https://api.example.com/v1?api_key={s}&v=1, status 401",
        "?api_key={s}&password = {s}",
        "{\"password\":\"{s}\"}",
        "x-api-key: {s}",
        "Authorization: Basic {s}",
        "password = \"two {s}\"",
        "secret='a {s}'",
        "password=]{s}",
        "{\\\"access_token\\\":\\\"{s}\\\"}",
        "password=x-api-key: {s}",
        "secret=Authorization: Basic {s}",
    ];

    /// Tokens the redactor's rules key on, including an existing marker, so
    /// generated inputs can already look half-redacted.
    const VOCAB: &[&str] = &[
        "api_key",
        "password",
        "secret",
        "access_token",
        "token",
        "code",
        "=",
        ":",
        " ",
        "&",
        "?",
        "#",
        ",",
        ";",
        "}",
        "]",
        "[",
        "[REDACTED]",
        "\"",
        "{",
        "abc",
        "hunter2",
        "Bearer ",
        "Basic ",
        "Authorization: ",
        "x-api-key",
        "'",
        "\\",
        "Cookie: ",
        "sk-abcdefgh12",
        "https://h/x",
    ];

    fn secret_strategy() -> impl Strategy<Value = String> {
        string_regex("[A-Za-z0-9]{8,40}")
            .expect("valid secret regex")
            .prop_filter(
                "a secret inside the [REDACTED] marker can't be checked",
                |secret| !"[REDACTED]".contains(secret.as_str()),
            )
    }

    /// Filler carries no letters or digits, so it can never form a keyword or
    /// contain the secret.
    fn filler_strategy() -> impl Strategy<Value = String> {
        string_regex("[ .,:()]{0,20}").expect("valid filler regex")
    }

    /// `(prefix, form index, secret, suffix)`; the test renders the text.
    fn case_strategy() -> impl Strategy<Value = (String, usize, String, String)> {
        (
            filler_strategy(),
            0usize..SECRET_FORMS.len(),
            secret_strategy(),
            filler_strategy(),
        )
    }

    fn render_case(case: &(String, usize, String, String)) -> (String, String) {
        let (prefix, form, secret, suffix) = case;
        let text = format!(
            "{prefix} {} {suffix}",
            SECRET_FORMS[*form].replace("{s}", secret)
        );
        (text, secret.clone())
    }

    proptest! {
        /// Bug regression property (0.23.5, fix commit ac0de78f5 "fix: redact
        /// secrets from provider errors"): provider refresh errors could carry
        /// tokens, cookies and API keys to the frontend and logs, so every
        /// secret-bearing form must lose the secret and gain `[REDACTED]`.
        #[test]
        fn generated_secrets_are_redacted(case in case_strategy()) {
            let (text, secret) = render_case(&case);
            let redacted = SecretRedactor::redact(&text);
            prop_assert!(
                !redacted.contains(secret.as_str()),
                "secret survived redaction in {text:?} -> {redacted:?}"
            );
            prop_assert!(
                redacted.contains("[REDACTED]"),
                "no [REDACTED] marker in {text:?} -> {redacted:?}"
            );
        }

        /// Bug regression property (0.23.5, fix commit ac0de78f5 "fix: redact
        /// secrets from provider errors"): provider refresh errors could carry
        /// tokens, cookies and API keys to the frontend and logs, so `redact`
        /// must never panic and must leave no API-key-shaped token matching the
        /// API key rule's own pattern.
        #[test]
        fn redact_never_panics_and_leaves_no_api_key_shape(
            input in prop_oneof![any::<String>(), "\\PC{0,200}"]
        ) {
            let redacted = SecretRedactor::redact(&input);
            prop_assert!(
                !api_key_regex().is_match(&redacted),
                "API-key-shaped token survived in {input:?} -> {redacted:?}"
            );
        }

        /// Bug #1284: provider errors pass through two redacting layers
        /// (the provider factory, then the logging path), so running
        /// `redact` on its own output must be a no-op.
        #[test]
        fn redact_is_idempotent_for_generated_cases(case in case_strategy()) {
            let (text, _secret) = render_case(&case);
            let once = SecretRedactor::redact(&text);
            let twice = SecretRedactor::redact(&once);
            prop_assert!(
                twice == once,
                "redact not idempotent: {text:?} -> {once:?} -> {twice:?}"
            );
        }

        /// Bug #1284: `redact` repeats its pass until the text stops
        /// changing, so concatenations of the tokens its rules key on —
        /// including existing `[REDACTED]` markers — must be a no-op the
        /// second time.
        #[test]
        fn redact_is_idempotent_for_keyword_soup(
            words in prop::collection::vec(prop::sample::select(VOCAB), 0..16)
        ) {
            let input = words.concat();
            let once = SecretRedactor::redact(&input);
            let twice = SecretRedactor::redact(&once);
            prop_assert!(
                twice == once,
                "redact not idempotent: {input:?} -> {once:?} -> {twice:?}"
            );
        }
    }
}
