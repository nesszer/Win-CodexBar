//! Personal Info Redaction
//!
//! Redacts email addresses and other personal information for privacy,
//! useful when streaming or sharing screen.

use regex_lite::Regex;
use std::ops::Range;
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

/// A sensitive JSON key and its colon, without requiring a quoted value.
/// Group 1 is the backslash run before the key's opening quote.
fn plain_json_secret_key_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\\*)"(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)"[ \t]*:[ \t]*"#,
        )
        .expect("Invalid plain JSON secret key regex")
    })
}

fn secret_field_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b\s*[:=]\s*)(?:\[REDACTED\]|"(?:[^"\\]|\\.)*"[^\s,;}\]]*|'[^']*'[^\s,;}\]]*|[^\s,;}\]]+|\][^\s,;}]*)"#,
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

/// A sensitive key in JSON escaped inside another string, before any value.
/// Group 1 is the backslash run before the key's closing quote.
fn escaped_json_secret_key_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)\\+"(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)(\\+)"[ \t]*:[ \t]*"#,
        )
        .expect("Invalid escaped JSON secret key regex")
    })
}

/// Any secret key and its separator, quoted in any way or bare. Groups: 1 the
/// opening quote with its backslashes, 2 the name, 3 the backslashes before the
/// closing quote, 4 the closing quote.
fn any_secret_key_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\\*["'])?(api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)(?:(\\*)(["']))?[ \t]*[:=][ \t]*"#,
        )
        .expect("Invalid secret key regex")
    })
}

const MAX_UNICODE_KEY_ESCAPE_DEPTH: usize = 8;

/// True when `text` contains a `\uXXXX` escape with four hex digits.
fn contains_unicode_escape(text: &str) -> bool {
    let bytes = text.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] == b'\\'
            && bytes.get(index + 1) == Some(&b'u')
            && bytes
                .get(index + 2..index + 6)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return true;
        }
    }
    false
}

/// Convert one quoted escaping layer (`\\`, `\"`, `\'`) while keeping
/// other escapes such as `\uXXXX` verbatim.
fn unescape_quoted_layer(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, '\\' | '"' | '\'')
        {
            chars.next();
            out.push(next);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Decode `\uXXXX` and quoted-layer escapes in a candidate key name.
fn decode_escaped_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\'
            && let Some(&next) = chars.get(index + 1)
        {
            if matches!(next, '\\' | '"' | '\'') {
                out.push(next);
                index += 2;
                continue;
            }
            if next == 'u'
                && index + 6 <= chars.len()
                && chars[index + 2..index + 6]
                    .iter()
                    .all(|ch| ch.is_ascii_hexdigit())
            {
                let hex: String = chars[index + 2..index + 6].iter().collect();
                let code = u32::from_str_radix(&hex, 16).unwrap_or(0xFFFD);
                out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                index += 6;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// Whether a decoded key name ends in a sensitive field name.
fn is_sensitive_decoded_key(decoded: &str) -> bool {
    let trimmed = decoded.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    let lower = lower.trim_end_matches('\\');
    [
        "api_key",
        "apikey",
        "x-api-key",
        "x-goog-api-key",
        "token",
        "access_token",
        "refresh_token",
        "id_token",
        "oauth_token",
        "device_code",
        "verification_code",
        "authorization_code",
        "client_secret",
        "secret",
        "password",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|key| lower.ends_with(key))
}

/// The start of the last quoted key in `text` whose decoded name holds a
/// `\uXXXX` escape and is sensitive.
fn last_unicode_escaped_key_start(text: &str) -> Option<usize> {
    unicode_escaped_key_start_at_depth(text, 0)
}

fn unicode_escaped_key_start_at_depth(text: &str, depth: usize) -> Option<usize> {
    if !contains_unicode_escape(text) {
        return None;
    }
    if depth >= MAX_UNICODE_KEY_ESCAPE_DEPTH {
        return Some(0);
    }
    let mut last_start: Option<usize> = None;
    let bytes = text.as_bytes();
    for &quote in b"\"'" {
        let mut last_quote: Option<usize> = None;
        let mut backslashes = 0usize;
        for (index, &byte) in bytes.iter().enumerate() {
            if matches!(byte, b'\r' | b'\n') {
                last_quote = None;
                backslashes = 0;
                continue;
            }
            if byte == quote {
                if backslashes % 2 == 1 {
                    backslashes = 0;
                    continue;
                }
                if let Some(open) = last_quote {
                    let content = &text[open + 1..index];
                    let mut next = index + 1;
                    while next < bytes.len() && matches!(bytes[next], b' ' | b'\t') {
                        next += 1;
                    }
                    let direct = next < bytes.len()
                        && matches!(bytes[next], b':' | b'=')
                        && contains_unicode_escape(content)
                        && is_sensitive_decoded_key(&decode_escaped_key(content));
                    let nested = !direct
                        && depth == 0
                        && contains_unicode_escape(content)
                        && content.contains(['"', '\''])
                        && {
                            let unescaped = unescape_quoted_layer(content);
                            unescaped != content
                                && unicode_escaped_key_start_at_depth(&unescaped, depth + 1)
                                    .is_some()
                        };
                    if direct || nested {
                        if depth > 0 {
                            return Some(open);
                        }
                        last_start = Some(last_start.map_or(open, |prev| prev.max(open)));
                    }
                }
                last_quote = Some(index);
                backslashes = 0;
            } else if byte == b'\\' {
                backslashes += 1;
            } else {
                backslashes = 0;
            }
        }
    }
    if depth > 0 && text.contains(['"', '\'']) {
        let unescaped = unescape_quoted_layer(text);
        if unescaped != text && unicode_escaped_key_start_at_depth(&unescaped, depth + 1).is_some()
        {
            return Some(0);
        }
    }
    last_start
}

/// A secret key whose value starts with an auth header label. Captures what
/// the key=value rule leaves behind.
fn header_value_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b\s*[:=]\s*)(?:(?:x-api-key|x-goog-api-key):([ \t]+[^\s,;"'{}\[\]&?#]+)|authorization:(?:([ \t]+basic[ \t]+[^\s,;"'{}\[\]&?#]+)|basic([ \t]+[^\s,;"'{}\[\]&?#]+)))"#,
        )
        .expect("Invalid header value secret regex")
    })
}

/// A secret key whose value starts with a quoted `Authorization: Basic`
/// value. Group 2 is the `Basic` word (with its leading whitespace) and group
/// 3 is the opening quote.
fn quoted_basic_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b\s*[:=]\s*)authorization[ \t]*:([ \t]*basic)[ \t]*(["'])"#,
        )
        .expect("Invalid quoted basic secret regex")
    })
}

fn quoted_value_end(text: &str, quote: u8) -> usize {
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'\r' | b'\n' => return index,
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            byte if byte == quote => return index,
            _ => {}
        }
    }
    text.len()
}

/// A quoted secret pair, plain or escaped. Group 1 is the backslash run
/// before the value's opening quote.
fn quoted_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)\\*"(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\\*"\s*:\s*(\\*)""#,
        )
        .expect("Invalid quoted secret regex")
    })
}

/// A secret key with a quoted value, without JSON quotes around the key
/// (`password="..."`, `token="..."` after an unclosed quote). Group 1 is the
/// backslash run before the value's opening quote, as in
/// `quoted_secret_regex`.
fn quoted_key_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)\b(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b[ \t]*[:=][ \t]*(\\*)""#,
        )
        .expect("Invalid quoted key value regex")
    })
}

/// An `Authorization` value in escaped JSON that starts with `Basic`. Group 1
/// is the backslash run before the value's opening quote.
fn escaped_basic_auth_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r#"(?i)\bauthorization(?:\\*")?\s*[:=]\s*(\\+)"\s*Basic\s+"#)
            .expect("Invalid escaped basic auth regex")
    })
}

/// Length of an escaped JSON value whose opening quote has `depth`
/// backslashes. A quote inside the value has a longer backslash run; a shorter
/// one ends the string around the JSON. A value without a closing quote ends
/// with its line.
fn escaped_value_len(text: &str, depth: usize) -> usize {
    const MARKER: &[u8] = b"[REDACTED]";
    let mut backslashes = 0;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'\\' => backslashes += 1,
            b'\r' | b'\n' => return index,
            // A header rule ate the backslashes of a quote inside an escaped
            // value (`depth > 0`). A marker that is the whole value was closed
            // by the outer string. A plain quoted value (`depth == 0`) always
            // closes at its unescaped closing quote and cannot run into
            // following fields.
            b'"' if depth > 0
                && backslashes == 0
                && index > MARKER.len()
                && text.as_bytes()[..index].ends_with(MARKER) => {}
            b'"' if backslashes < depth => return index - backslashes,
            b'"' if backslashes % (2 * (depth + 1)) == depth => return index - depth,
            _ => backslashes = 0,
        }
    }
    text.len()
}

const MARKER: &str = "[REDACTED]";

/// Length of a JSON object or array starting at the beginning of `text`,
/// respecting strings and escapes. Stops at a newline or EOF if unclosed.
fn json_container_end(text: &str) -> usize {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\r' || byte == b'\n' {
            return index;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// Value range of a sensitive JSON key's value when it is not a closed quoted
/// string (numeric, bare, container, single-quoted, unterminated or a marker
/// with a glued suffix).
fn plain_json_secret_value_range(text: &str, val_start: usize) -> Option<Range<usize>> {
    let first = *text.as_bytes().get(val_start)?;
    if matches!(first, b'\r' | b'\n' | b',' | b';' | b'}' | b']' | b'\\') {
        return None;
    }
    match first {
        b'"' => {
            let start = val_start + 1;
            let end = start + escaped_value_len(&text[start..], 0);
            if text.as_bytes().get(end) == Some(&b'"')
                || start == end
                || &text[start..end] == MARKER
            {
                return None;
            }
            Some(start..end)
        }
        b'[' if text[val_start..].starts_with(MARKER) => {
            let after = val_start + MARKER.len();
            let tail_len = text[after..]
                .char_indices()
                .find(|(_, c)| c.is_ascii_whitespace() || matches!(c, ',' | ';' | '}' | ']'))
                .map_or(text.len() - after, |(index, _)| index);
            (tail_len > 0).then_some(val_start..after + tail_len)
        }
        b'[' | b'{' => {
            let end = val_start + json_container_end(&text[val_start..]);
            Some(val_start..end)
        }
        b'\'' => {
            let content_start = val_start + 1;
            let mut end = content_start + quoted_value_end(&text[content_start..], b'\'');
            if text.as_bytes().get(end) == Some(&b'\'') {
                end += 1;
            }
            while let Some(c) = text[end..].chars().next() {
                if c.is_ascii_whitespace() || matches!(c, ',' | ';' | '}' | ']') {
                    break;
                }
                end += c.len_utf8();
            }
            Some(val_start..end)
        }
        _ => {
            let end = text[val_start..]
                .char_indices()
                .find(|(_, c)| c.is_ascii_whitespace() || matches!(c, ',' | ';' | '}' | ']'))
                .map_or(text.len(), |(index, _)| val_start + index);
            (end > val_start).then_some(val_start..end)
        }
    }
}

/// Text being redacted, with the original position of every byte. Marker bytes
/// have none, so a later pass can tell apart equal words by position.
struct Masked {
    text: String,
    origin: Vec<Option<usize>>,
}

/// Plain-quoted secret values that contain an existing marker. The range is
/// the value without its quotes; the bool says whether it is a JSON pair.
fn marked_plain_quoted_ranges(text: &str) -> Vec<(Range<usize>, bool)> {
    let mut ranges = Vec::new();
    for (regex, json_pair) in [
        (quoted_secret_regex(), true),
        (quoted_key_value_regex(), false),
    ] {
        for captures in regex.captures_iter(text) {
            let (Some(pair), Some(quote)) = (captures.get(0), captures.get(1)) else {
                continue;
            };
            if !quote.as_str().is_empty() {
                continue;
            }
            let start = pair.end();
            let end = start + escaped_value_len(&text[start..], 0);
            if text.as_bytes().get(end) == Some(&b'"') && text[start..end].contains(MARKER) {
                ranges.push((start..end, json_pair));
            }
        }
    }
    ranges.sort_unstable_by_key(|(range, _)| range.start);
    ranges
}

/// True when everything left is redacted query parameters and punctuation.
fn is_all_query_secrets(mut rest: &str) -> bool {
    if !rest.starts_with('&') {
        return false;
    }
    while let Some(found) = query_secret_regex().find(rest) {
        if found.start() != 0 {
            break;
        }
        rest = &rest[found.end()..];
    }
    rest.is_empty() || !rest.chars().any(char::is_alphanumeric)
}

/// Whether the text after a marked quoted value's closing quote is only
/// punctuation, redacted query pairs, or the next field, up to a boundary
/// that holds no unmasked secret.
fn is_safe_tail_after_quote(rest: &str, match_len: usize, json_pair: bool) -> bool {
    let tail_end = |len| {
        if json_pair {
            json_tail_end(rest, len)
        } else {
            plain_field_tail_end(rest, len)
        }
    };
    let after_quote = &rest[..match_len];
    if !after_quote.chars().any(char::is_alphanumeric) || is_all_query_secrets(after_quote) {
        // The bearer rule stops at a comma, so the next field is not in its match.
        if !rest[match_len..].starts_with([',', ';']) {
            return true;
        }
        let len = rest
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '&' | '#'))
            .unwrap_or(rest.len());
        return !has_unmasked_secret(&rest[..tail_end(len).unwrap_or(len)]);
    }
    tail_end(match_len).is_some_and(|end| !has_unmasked_secret(&rest[..end]))
}

/// Whether `name` is one of the keys matched by `query_secret_regex`.
fn is_query_secret_key(name: &str) -> bool {
    [
        "token",
        "code",
        "device_code",
        "verification_code",
        "authorization_code",
        "client_secret",
        "api_key",
        "access_token",
        "refresh_token",
    ]
    .iter()
    .any(|key| name.eq_ignore_ascii_case(key))
}

/// Whether `tail` holds a secret key whose value no rule masks completely. Such
/// a tail is hidden whole. Callers already verified the full suffix has no
/// Unicode-escaped sensitive key.
fn has_unmasked_secret(tail: &str) -> bool {
    let mut from = 0;
    let mut query_end = 0usize;
    for key in any_secret_key_regex().captures_iter(tail) {
        let (Some(pair), Some(name)) = (key.get(0), key.get(2)) else {
            continue;
        };
        if pair.start() < from {
            continue;
        }
        // The query rule masks this value and checks its own tail.
        if tail[..name.start()].ends_with(['?', '&'])
            && is_query_secret_key(name.as_str())
            && &tail[name.end()..pair.end()] == "="
        {
            let q_start = name.start() - 1;
            let matched_end = if q_start < query_end {
                (pair.end() < query_end).then_some(query_end)
            } else {
                query_secret_regex()
                    .find(&tail[q_start..])
                    .filter(|found| found.start() == 0)
                    .map(|found| {
                        let end = q_start + found.end();
                        query_end = end;
                        end
                    })
            };
            if let Some(end) = matched_end {
                let value = &tail[pair.end()..end];
                if is_auth_scheme(value)
                    || (value.starts_with(['\'', '"', '\\', '[', '{'])
                        && !value.starts_with(MARKER))
                {
                    return true;
                }
                continue;
            }
        }
        match masked_value_end(tail, &key) {
            Some(end) if ends_cleanly(&tail[end..]) && !is_auth_scheme(&tail[pair.end()..end]) => {
                from = end;
            }
            _ => return true,
        }
    }
    false
}

/// Whether a masked value is only the scheme word of an auth header, so the
/// secret is the next word, which no rule masks.
fn is_auth_scheme(value: &str) -> bool {
    value.eq_ignore_ascii_case("basic") || value.eq_ignore_ascii_case("bearer")
}

/// Whether only closing quotes and brackets stand between a masked value and
/// the next separator, so that no part of the secret is glued to it.
fn ends_cleanly(rest: &str) -> bool {
    rest.trim_start_matches(['"', '\'', '\\', '}', ']', ')'])
        .chars()
        .next()
        .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, ',' | ';' | '&' | '#'))
}

/// Where the part of a secret value that the rules mask ends, or `None` when no
/// rule masks it. `key` is a match of `any_secret_key_regex` in `tail`.
fn masked_value_end(tail: &str, key: &regex_lite::Captures<'_>) -> Option<usize> {
    let start = key.get(0)?.end();
    let name = key.get(2)?;
    let value = &tail[start..];
    let key_depth = key.get(3).map_or(0, |slashes| slashes.as_str().len());
    let bare_key = match key.get(4).map(|quote| quote.as_str()) {
        Some("'") => return None,
        quote => quote.is_none(),
    };
    // `accessToken` or `my_password`: only a closed quoted value is masked.
    let whole_name = if bare_key {
        !tail[..name.start()].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    } else {
        key.get(1).is_some_and(|open| {
            open.as_str().len() == key_depth + 1 && open.as_str().ends_with('"')
        })
    };
    let lower = name.as_str().to_ascii_lowercase();
    let field_rule =
        whole_name && !matches!(lower.as_str(), "token" | "apikey") && !lower.starts_with("x-");
    let colon = tail[key.get(4).map_or(name.end(), |quote| quote.end())..start].contains(':');
    if value.starts_with(MARKER) {
        return Some(start + MARKER.len());
    }

    let unescaped = value.trim_start_matches('\\');
    let depth = value.len() - unescaped.len();
    if let Some(inner) = unescaped.strip_prefix('"') {
        let value_len = escaped_value_len(inner, depth);
        let after = inner[value_len..].trim_start_matches('\\');
        if let Some(rest) = after.strip_prefix('"') {
            let inner_value = &inner[..value_len];
            let covered_by_primary_rule = (key_depth == 0 && depth == 0)
                || (!bare_key && whole_name && colon && key_depth > 0 && depth > 0);
            let covered_by_leftovers = whole_name
                && (bare_key || colon)
                && (inner_value.is_empty()
                    || inner_value == MARKER
                    || inner_value
                        .split(MARKER)
                        .any(|part| part.chars().any(char::is_alphanumeric)));
            if covered_by_primary_rule || covered_by_leftovers {
                return Some(tail.len() - rest.len());
            }
            return None;
        }
        let masked_to_line_end = !bare_key && whole_name && colon && (depth > 0) == (key_depth > 0);
        return masked_to_line_end.then_some(tail.len());
    }
    if !whole_name {
        return None;
    }

    if bare_key {
        let header = lower.starts_with("x-");
        if (!header && !field_rule) || value.starts_with(['[', '{', '\'']) {
            return None;
        }
        let len = value
            .find(|c: char| {
                c.is_ascii_whitespace()
                    || matches!(c, ',' | ';')
                    || if header {
                        c == '"'
                    } else {
                        matches!(c, '}' | ']')
                    }
            })
            .unwrap_or(value.len());
        return Some(start + len);
    }
    if !colon {
        return None;
    }
    let len = if key_depth > 0 {
        escaped_non_string_len(value, key_depth)
    } else if value.starts_with(['[', '{']) {
        json_container_end(value)
    } else {
        plain_json_secret_value_range(tail, start).map_or(0, |range| range.end - start)
    };
    Some(start + len)
}

/// Length of a value in JSON escaped with `depth` backslashes that is not a
/// string. A container or single-quoted value runs to the end of the string
/// around the JSON, or of its line.
fn escaped_non_string_len(value: &str, depth: usize) -> usize {
    let marker_len = if value.starts_with(MARKER) {
        MARKER.len()
    } else {
        0
    };
    if marker_len == 0 && value.starts_with(['[', '{', '\'']) {
        return outer_string_len(value, depth);
    }
    marker_len
        + value[marker_len..]
            .find(|c: char| {
                c.is_ascii_whitespace() || matches!(c, ',' | ';' | '}' | ']' | '"' | '\\')
            })
            .unwrap_or(value.len() - marker_len)
}

/// Value ranges of sensitive keys in escaped JSON whose value is not a string.
/// A bare value ends at its delimiter. A container or single-quoted value is
/// hidden up to the end of the string around the JSON, or of its line.
fn escaped_non_string_secret_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for captures in escaped_json_secret_key_regex().captures_iter(text) {
        let (Some(key), Some(quote)) = (captures.get(0), captures.get(1)) else {
            continue;
        };
        let start = key.end();
        if ranges.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let value = &text[start..];
        let len = escaped_non_string_len(value, quote.as_str().len());
        if len > 0 && &value[..len] != MARKER {
            ranges.push(start..start + len);
        }
    }
    ranges
}

/// Length of `text` up to the quote that closes the string around JSON escaped
/// with `depth` backslashes, or up to the end of the line.
fn outer_string_len(text: &str, depth: usize) -> usize {
    let mut backslashes = 0;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'\\' => backslashes += 1,
            b'\r' | b'\n' => return index,
            b'"' if backslashes < depth => return index - backslashes,
            _ => backslashes = 0,
        }
    }
    text.len()
}

/// The marked range around `start`. Ranges are sorted and disjoint and callers
/// ask in text order, so `next` only moves forward.
fn enclosing_range<'a>(
    quoted: &'a [(Range<usize>, bool)],
    next: &mut usize,
    start: usize,
) -> Option<&'a (Range<usize>, bool)> {
    while quoted
        .get(*next)
        .is_some_and(|(range, _)| range.end < start)
    {
        *next += 1;
    }
    quoted.get(*next).filter(|(range, _)| range.start <= start)
}

fn is_field_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The next JSON field: a comma, a quoted name and a colon, also after closing
/// brackets and before opening ones.
fn starts_with_next_json_field(after_quote: &str) -> bool {
    after_quote
        .trim_start_matches(['}', ']'])
        .strip_prefix(',')
        .and_then(|rest| rest.trim_start_matches(['{', '[']).strip_prefix('"'))
        .and_then(|rest| rest.split_once('"'))
        .is_some_and(|(name, tail)| is_field_name(name) && tail.starts_with(':'))
}

fn skip_json_string(bytes: &[u8], i: &mut usize) -> bool {
    let mut escaped = false;
    while *i < bytes.len() {
        let byte = bytes[*i];
        if byte == b'\r' || byte == b'\n' {
            return false;
        }
        *i += 1;
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            return true;
        }
    }
    false
}

/// How far past its first bytes a kept tail may run inside an open container.
/// A longer one is hidden, so that nested marked pairs take linear time.
const MAX_OPEN_TAIL: usize = 1024;

/// The end of a valid JSON continuation after a field, stopping at the first
/// comma at or past `min_len` outside every container the tail opens.
/// Truncated strings at EOF are valid;
/// raw newlines inside strings, glued text and bare non-key tokens after a
/// comma outside an array are rejected.
fn json_tail_end(rest: &str, min_len: usize) -> Option<usize> {
    if !starts_with_next_json_field(&rest[..min_len]) {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b'}' | b']') {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b',' {
        return None;
    }
    i += 1;
    let mut stack: Vec<u8> = Vec::new();
    let mut expect_value = false;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Some(i);
        }
        if expect_value {
            match bytes[i] {
                b'"' => {
                    i += 1;
                    if !skip_json_string(bytes, &mut i) {
                        return (i >= bytes.len() && i >= min_len).then_some(i);
                    }
                    expect_value = false;
                }
                b'{' => {
                    stack.push(b'{');
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Some(i);
                    }
                    if bytes[i] == b'}' {
                        stack.pop();
                        i += 1;
                        expect_value = false;
                    } else {
                        expect_value = false;
                        continue;
                    }
                }
                b'[' => {
                    stack.push(b'[');
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Some(i);
                    }
                    if bytes[i] == b']' {
                        stack.pop();
                        i += 1;
                        expect_value = false;
                    } else {
                        expect_value = true;
                        continue;
                    }
                }
                _ => {
                    let start = i;
                    while i < bytes.len()
                        && !bytes[i].is_ascii_whitespace()
                        && !matches!(bytes[i], b',' | b'}' | b']')
                    {
                        if matches!(bytes[i], b'"' | b'{' | b'[') {
                            return None;
                        }
                        i += 1;
                    }
                    if i == start {
                        return None;
                    }
                    expect_value = false;
                }
            }
        } else {
            let top = stack.last().copied();
            let key_or_value = match top {
                Some(b'{') => bytes[i] == b'"',
                Some(b'[') => false,
                None => bytes[i] == b'"' || matches!(bytes[i], b'{' | b'['),
                Some(_) => return None,
            };
            if !key_or_value {
                if top == Some(b'[') || (top.is_none() && matches!(bytes[i], b'{' | b'[')) {
                    expect_value = true;
                    continue;
                }
                return None;
            }
            if bytes[i] != b'"' {
                expect_value = true;
                continue;
            }
            i += 1;
            if !skip_json_string(bytes, &mut i) {
                return (i >= bytes.len() && i >= min_len).then_some(i);
            }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                return Some(i);
            }
            if bytes[i] != b':' {
                return None;
            }
            i += 1;
            expect_value = true;
            continue;
        }
        loop {
            let before_ws = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                return Some(i);
            }
            match bytes[i] {
                b',' => {
                    if before_ws >= min_len && stack.is_empty() {
                        return Some(before_ws);
                    }
                    if before_ws >= min_len + MAX_OPEN_TAIL {
                        return None;
                    }
                    i += 1;
                    if stack.last() == Some(&b'[') {
                        expect_value = true;
                    }
                    break;
                }
                b'}' | b']' => {
                    let expected = if bytes[i] == b'}' { b'{' } else { b'[' };
                    if let Some(open) = stack.pop()
                        && open != expected
                    {
                        return None;
                    }
                    i += 1;
                }
                _ => {
                    return (stack.is_empty() && before_ws >= min_len && i > before_ws)
                        .then_some(before_ws);
                }
            }
        }
    }
}

/// The end of a valid plain `,`/`;`-separated field continuation after a
/// marked value, covering at least `min_len` bytes. Each field is a
/// `name=value` pair with nothing glued to its value.
fn plain_field_tail_end(rest: &str, min_len: usize) -> Option<usize> {
    let bytes = rest.as_bytes();
    if !matches!(bytes.first(), Some(b',' | b';')) {
        return None;
    }
    let mut i = 0usize;
    let mut count = 0usize;
    while i < min_len {
        while i < min_len && matches!(bytes.get(i), Some(b',' | b';')) {
            i += 1;
        }
        if i >= min_len {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
        {
            i += 1;
        }
        if i == name_start || bytes.get(i) != Some(&b'=') {
            return None;
        }
        i += 1;
        if i >= bytes.len() {
            return None;
        }
        let value_start = i;
        match bytes[i] {
            quote @ (b'"' | b'\'') => {
                i += 1;
                i += quoted_value_end(&rest[i..], quote);
                if bytes.get(i) == Some(&quote) {
                    i += 1;
                    while matches!(bytes.get(i), Some(b'}' | b']' | b')')) {
                        i += 1;
                    }
                } else if i < bytes.len() {
                    return None;
                }
            }
            _ if rest[i..].starts_with(MARKER) => {
                i += MARKER.len();
                while matches!(bytes.get(i), Some(b'}' | b']' | b')')) {
                    i += 1;
                }
            }
            _ => {
                while i < bytes.len()
                    && !matches!(bytes[i], b',' | b';')
                    && !bytes[i].is_ascii_whitespace()
                {
                    i += 1;
                }
                let trimmed = rest[value_start..i].trim_end_matches(['}', ']', ')']);
                if trimmed != MARKER.trim_end_matches(']')
                    && trimmed.contains(['"', '\'', '{', '}', '[', ']'])
                {
                    return None;
                }
            }
        }
        if !matches!(bytes.get(i), None | Some(b',' | b';'))
            && !bytes.get(i).is_some_and(u8::is_ascii_whitespace)
        {
            return None;
        }
        count += 1;
        if i >= min_len {
            break;
        }
        if matches!(bytes.get(i), Some(b',' | b';')) {
            i += 1;
        }
    }
    (count > 0 && i >= min_len).then_some(i)
}

/// Whether the rest of a value after a closing quote is only `&name=marker`
/// pairs and punctuation.
fn is_redacted_query_tail(mut rest: &str) -> bool {
    if !rest.starts_with('&') {
        return false;
    }
    while let Some(after_amp) = rest.strip_prefix('&') {
        let Some((name, value)) = after_amp.split_once('=') else {
            return false;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        // `secret_field_regex` stops before a marker's closing `]`.
        let Some(tail) = value
            .strip_prefix(MARKER)
            .or_else(|| value.strip_prefix("[REDACTED"))
        else {
            return false;
        };
        rest = tail;
    }
    !rest.chars().any(char::is_alphanumeric)
}

/// How much of a `secret_field_regex` value to mask. A marked quoted value
/// followed only by safe text keeps its closing quote and the fields after it.
fn secret_field_value_end(value: &str) -> usize {
    if let Some(rest) = value.strip_prefix("\"[REDACTED]\"")
        && (is_redacted_query_tail(rest)
            || (!rest.chars().any(char::is_alphanumeric) && !rest.contains('"')))
    {
        return MARKER.len() + 2;
    }
    value.len()
}

impl Masked {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            origin: (0..text.len()).map(Some).collect(),
        }
    }

    /// Swaps the given ranges, in order and not overlapping, for markers.
    fn mask(&mut self, ranges: &[Range<usize>]) {
        if ranges.is_empty() {
            return;
        }
        let mut text = String::with_capacity(self.text.len());
        let mut origin = Vec::with_capacity(self.origin.len());
        let mut from = 0;
        for range in ranges {
            text.push_str(&self.text[from..range.start]);
            origin.extend_from_slice(&self.origin[from..range.start]);
            text.push_str(MARKER);
            origin.extend([None; MARKER.len()]);
            from = range.end;
        }
        text.push_str(&self.text[from..]);
        origin.extend_from_slice(&self.origin[from..]);
        *self = Self { text, origin };
    }

    /// Masks every match of a rule, except its group 1 and its last
    /// `keep_end` bytes.
    fn mask_matches(&mut self, regex: &Regex, keep_end: usize) {
        self.mask_values(regex, |value| value.len() - keep_end);
    }

    /// Like `mask_matches` for a rule whose match can take a closing quote,
    /// but stops before a plain quoted value's closing quote when the value
    /// already holds a marker and the rest of the match is safe to keep.
    fn mask_matches_preserving_marked_quotes(&mut self, regex: &Regex) {
        let quoted = marked_plain_quoted_ranges(&self.text);
        let mut quoted_idx = 0usize;
        let mut unicode_key_start: Option<Option<usize>> = None;
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for captures in regex.captures_iter(&self.text) {
            let Some(whole) = captures.get(0) else {
                continue;
            };
            let start = captures.get(1).map_or(whole.start(), |key| key.end());
            let mut end = whole.end();
            if let Some((range, json_pair)) = enclosing_range(&quoted, &mut quoted_idx, start)
                && end > range.end
            {
                let rest = &self.text[range.end + 1..];
                let last_unicode_key = *unicode_key_start
                    .get_or_insert_with(|| last_unicode_escaped_key_start(&self.text));
                if last_unicode_key.is_some_and(|open| open > range.end) {
                    end = self.text.len();
                } else if is_safe_tail_after_quote(rest, end - (range.end + 1), *json_pair) {
                    end = range.end;
                }
            }
            if start < end {
                if let Some(last) = ranges.last_mut()
                    && start < last.end
                {
                    last.end = last.end.max(end);
                } else {
                    ranges.push(start..end);
                }
                if end == self.text.len() {
                    break;
                }
            }
        }
        self.mask(&ranges);
    }

    /// Masks sensitive JSON values that `json_secret_regex` cannot match:
    /// numeric, bare, container, single-quoted, unterminated quoted values and
    /// markers with a glued suffix.
    fn mask_non_closed_json_secrets(&mut self) {
        let mut ranges = Vec::new();
        let mut last_end = 0usize;
        for captures in plain_json_secret_key_regex().captures_iter(&self.text) {
            let (Some(pair), Some(leading_bs)) = (captures.get(0), captures.get(1)) else {
                continue;
            };
            if pair.start() < last_end || leading_bs.as_str().len() % 2 == 1 {
                continue;
            }
            let val_start = pair.end();
            if self.text.as_bytes().get(val_start) == Some(&b'"') {
                let start = val_start + 1;
                let end = start + escaped_value_len(&self.text[start..], 0);
                if self.text.as_bytes().get(end) == Some(&b'"') {
                    let after = end + 1;
                    if &self.text[start..end] == MARKER {
                        let tail_len = self.text[after..]
                            .char_indices()
                            .find(|(_, c)| {
                                c.is_ascii_whitespace() || matches!(c, ',' | ';' | '}' | ']' | '&')
                            })
                            .map_or(self.text.len() - after, |(index, _)| index);
                        if tail_len > 0 {
                            let range = start..after + tail_len;
                            ranges.push(range.clone());
                            last_end = range.end;
                            continue;
                        }
                    }
                    last_end = after;
                    continue;
                }
            }
            if let Some(range) = plain_json_secret_value_range(&self.text, val_start) {
                ranges.push(range.clone());
                last_end = range.end;
            }
        }
        self.mask(&ranges);
    }

    /// Masks the first `len(value)` bytes of every match after its group 1.
    fn mask_values(&mut self, regex: &Regex, len: impl Fn(&str) -> usize) {
        let ranges: Vec<_> = regex
            .captures_iter(&self.text)
            .filter_map(|captures| {
                let whole = captures.get(0)?;
                let start = captures.get(1).map_or(whole.start(), |key| key.end());
                Some(start..start + len(&self.text[start..whole.end()]))
            })
            .collect();
        self.mask(&ranges);
    }
}

/// Value ranges of the secret pairs `regex` finds. Its group 1 is the
/// backslash run before the value's opening quote.
fn quoted_value_ranges(regex: &Regex, text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(captures) = regex.captures(&text[from..]) {
        let (Some(pair), Some(quote)) = (captures.get(0), captures.get(1)) else {
            break;
        };
        let start = from + pair.end();
        let end = start + escaped_value_len(&text[start..], quote.as_str().len());
        if start < end {
            ranges.push(start..end);
        }
        from = end;
    }
    ranges
}

/// A secret whose value starts with another secret's key or header name
/// (`password=x-api-key: ...`, `x-api-key: x-api-key: ...`). The first rule
/// to run eats the chained key as its value and leaves the real secret behind;
/// the capture group is that secret (inside its quotes, when quoted).
/// A scheme word (`Bearer`, `Authorization: Basic`) only chains to a
/// secret key, so ordinary text like `Bearer Authorization: Basic plan`
/// is left alone.
fn chained_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:(?:\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b[ \t]*[:=][ \t]*|\b(?:x-api-key|x-goog-api-key)[ \t]*[:=][ \t]*|[?&](?:token|code|device_code|verification_code|authorization_code|client_secret|api_key|access_token|refresh_token)=)(?:[&\\]*[ \t]*["\']?(?:(?:x-api-key|x-goog-api-key)[ \t]*[:=][ \t]*|authorization(?:\\*")?[ \t]*[:=][ \t]*(?:\\*")?[ \t]*Basic[ \t]+|Bearer[ \t]+|(?:api_?key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password|token|code)\b[ \t]*[:=][ \t]*))+(?:"([^"\r\n]*)"|\'([^\'\r\n]*)\'|([^\s,;}\]"\'&|]+))|(?:\bBearer[ \t]+|\bauthorization(?:\\*")?[ \t]*[:=][ \t]*(?:\\*")?[ \t]*Basic[ \t]+)(?:[&\\]*[ \t]*["\']?(?:(?:x-api-key|x-goog-api-key)[ \t]*[:=][ \t]*|(?:api_?key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password|token|code)\b[ \t]*[:=][ \t]*))+(?:"([^"\r\n]*)"|\'([^\'\r\n]*)\'|([^\s,;}\]"\'&|]+)))"#,
        )
        .expect("Invalid chained secret regex")
    })
}

/// Like `quoted_value_ranges`, but a secret key inside a quoted value can
/// start a value that runs past that value's closing quote
/// (`password="foo secret="...\"b SECRET"`), so the next search starts at the
/// value's opening quote, not at its end. Ranges may overlap; only used to
/// mark secret positions. A value ends at the next quote with as many or fewer
/// backslashes, so few values can overlap and the cost stays bounded.
fn quoted_ranges_for_leftovers(regex: &Regex, text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(captures) = regex.captures(&text[from..]) {
        let (Some(pair), Some(quote)) = (captures.get(0), captures.get(1)) else {
            break;
        };
        let start = from + pair.end();
        let end = start + escaped_value_len(&text[start..], quote.as_str().len());
        if start < end {
            ranges.push(start..end);
        }
        from += quote.start();
    }
    ranges
}

/// The rules can stop in the middle of a secret. This hides what they left of
/// the secrets found in the original text, by position, so equal words
/// elsewhere are kept. Returns whether it hid anything.
fn hide_leftovers(original: &str, masked: &mut Masked) -> bool {
    let mut secret = vec![false; original.len()];
    for captures in header_value_secret_regex().captures_iter(original) {
        if let Some(tail) = (2..=4).find_map(|group| captures.get(group)) {
            secret[tail.range()].fill(true);
        }
    }
    for captures in quoted_basic_secret_regex().captures_iter(original) {
        if let Some(basic) = captures.get(2) {
            secret[basic.range()].fill(true);
        }
        if let Some(quote) = captures.get(3) {
            let start = quote.end();
            let quote_byte = quote.as_str().as_bytes()[0];
            let end = start + quoted_value_end(&original[start..], quote_byte);
            if start < end {
                secret[start..end].fill(true);
            }
        }
    }
    let mut quoted = vec![false; original.len()];
    for range in quoted_value_ranges(quoted_secret_regex(), original) {
        let value = &original[range.clone()];
        // A value that runs to the end of its line has no closing quote.
        let closed = original[range.end..]
            .trim_start_matches('\\')
            .starts_with('"');
        if closed && !value.contains(MARKER) && value.chars().any(char::is_alphanumeric) {
            secret[range.clone()].fill(true);
            quoted[range].fill(true);
        }
    }

    hide_positions(masked, &secret, &quoted)
}

/// Hides what the rules and [`hide_leftovers`] never look for: chained keys,
/// quoted values after a bare key, and escaped `Authorization: Basic` values.
/// `masked` is `original` after those rules. This only hides more of it.
fn hide_missed_secrets(original: &str, masked: &mut Masked) {
    let mut secret = vec![false; original.len()];
    for captures in chained_secret_regex().captures_iter(original) {
        if let Some(tail) = (1..=6).find_map(|group| captures.get(group)) {
            // An unquoted value stops at the marker's closing bracket, so
            // only what precedes a cut-off marker is left to hide.
            let mut end = tail.end();
            if let Some(at) = tail.as_str().find("[REDACTED") {
                let at = tail.start() + at;
                if at + MARKER.len() > end && original[at..].starts_with(MARKER) {
                    end = at;
                }
            }
            let value = &original[tail.start()..end];
            // A bare scheme word is not the secret (`Bearer Authorization:
            // Basic Basic` is prose, as in the ordinary-text property).
            if (end == tail.end() || value.chars().any(char::is_alphanumeric))
                && !value.starts_with(MARKER)
                && !value.eq_ignore_ascii_case("basic")
                && !value.eq_ignore_ascii_case("bearer")
            {
                secret[tail.start()..end].fill(true);
            }
        }
    }
    for range in quoted_value_ranges(escaped_basic_auth_regex(), original) {
        if &original[range.clone()] != MARKER {
            secret[range].fill(true);
        }
    }
    let mut quoted = vec![false; original.len()];
    for range in quoted_ranges_for_leftovers(quoted_secret_regex(), original)
        .into_iter()
        .chain(quoted_ranges_for_leftovers(
            quoted_key_value_regex(),
            original,
        ))
    {
        let value = &original[range.clone()];
        let closed = original[range.end..]
            .trim_start_matches('\\')
            .starts_with('"');
        // Both escaped and plain quoted values containing a marker plus
        // alphanumeric text are covered. The range stops at the closing quote,
        // so it does not run past it into following fields.
        let has_text = value
            .split(MARKER)
            .any(|part| part.chars().any(char::is_alphanumeric));
        if closed && has_text {
            secret[range.clone()].fill(true);
            quoted[range].fill(true);
        }
    }
    hide_positions(masked, &secret, &quoted);
}

/// Swaps the bytes of `masked` that come from a `secret` position for markers.
/// Returns whether it hid anything.
fn hide_positions(masked: &mut Masked, secret: &[bool], quoted: &[bool]) -> bool {
    let mut text = String::with_capacity(masked.text.len());
    let mut origin = Vec::with_capacity(masked.origin.len());
    let mut hid = false;
    let mut in_secret = false;
    for (index, c) in masked.text.char_indices() {
        let kept = &masked.origin[index..index + c.len_utf8()];
        let place = masked.origin[index].filter(|place| secret[*place]);
        let Some(place) = place else {
            in_secret = false;
            text.push(c);
            origin.extend_from_slice(kept);
            continue;
        };
        hid = true;
        if in_secret {
            continue;
        }
        in_secret = true;
        if !text.ends_with(MARKER) {
            text.push_str(MARKER);
            origin.extend([None; MARKER.len()]);
        } else if quoted[place] && (c.is_ascii_whitespace() || c == '&' || c == '#') {
            // Keeps the query rule from taking the closing quote next time.
            text.push(c);
            origin.extend_from_slice(kept);
        }
    }
    if hid {
        *masked = Masked { text, origin };
    }
    hid
}

/// Redacts local secrets before they enter logs or frontend-visible errors.
pub struct SecretRedactor;

/// Each pass only swaps text for markers, so extra passes can redact more, never reveal.
const MAX_REDACT_PASSES: usize = 4;

impl SecretRedactor {
    /// The first pass runs [`Self::redact_known`] on the untouched text, and
    /// everything after it only hides more, so no shape added to
    /// [`hide_missed_secrets`] can show a secret the rules already hide.
    pub fn redact(text: &str) -> String {
        let mut redacted = text.to_string();
        for _ in 0..MAX_REDACT_PASSES {
            let mut masked = Self::redact_known(&redacted);
            hide_missed_secrets(&redacted, &mut masked);
            if masked.text == redacted {
                break;
            }
            redacted = masked.text;
        }
        redacted
    }

    /// The rules and their leftovers, repeated until the text settles. The
    /// result keeps the position each byte had in `text`.
    fn redact_known(text: &str) -> Masked {
        let mut redacted = Masked::new(text);
        for _ in 0..MAX_REDACT_PASSES {
            let mut masked = Masked::new(&redacted.text);
            Self::redact_rules(&redacted.text, &mut masked);
            if hide_leftovers(&redacted.text, &mut masked) {
                Self::redact_rules(&redacted.text, &mut masked);
            }
            if masked.text == redacted.text {
                break;
            }
            for place in &mut masked.origin {
                *place = place.and_then(|place| redacted.origin[place]);
            }
            redacted = masked;
        }
        redacted
    }

    /// Escaped JSON goes last and only replaces text the other rules have
    /// finished with, so it can't hide a key they need to find a secret.
    fn redact_rules(original: &str, masked: &mut Masked) {
        let original_escaped_quoted = quoted_value_ranges(escaped_json_secret_regex(), original);
        let original_escaped_non_string = escaped_non_string_secret_ranges(original);
        for _ in 0..MAX_REDACT_PASSES {
            let before = masked.text.clone();
            Self::redact_once(masked);
            if masked.text == before {
                break;
            }
        }
        let ranges = quoted_value_ranges(escaped_json_secret_regex(), &masked.text);
        masked.mask(&ranges);
        let ranges = escaped_non_string_secret_ranges(&masked.text);
        masked.mask(&ranges);
        if !original_escaped_quoted.is_empty() || !original_escaped_non_string.is_empty() {
            let mut secret = vec![false; original.len()];
            let mut quoted = vec![false; original.len()];
            for range in original_escaped_quoted {
                secret[range.clone()].fill(true);
                quoted[range].fill(true);
            }
            for range in original_escaped_non_string {
                secret[range].fill(true);
            }
            hide_positions(masked, &secret, &quoted);
        }
    }

    fn redact_once(masked: &mut Masked) {
        masked.mask_matches_preserving_marked_quotes(bearer_regex());
        masked.mask_matches(cookie_header_regex(), 0);
        masked.mask_matches_preserving_marked_quotes(query_secret_regex());
        // The JSON rule's match ends with the closing quote.
        masked.mask_matches(json_secret_regex(), 1);
        masked.mask_values(secret_field_regex(), secret_field_value_end);
        masked.mask_matches(basic_auth_regex(), 0);
        masked.mask_matches(api_key_header_regex(), 0);
        masked.mask_matches(api_key_regex(), 0);
        // Runs last so a key inside an unclosed quoted value cannot stop an
        // earlier rule from hiding the value it would have consumed.
        masked.mask_non_closed_json_secrets();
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

    #[test]
    fn an_unclosed_quoted_value_ends_at_its_line_even_after_a_backslash() {
        assert_eq!(quoted_value_end("ab\\\nnext\"", b'"'), 3);
        assert_eq!(quoted_value_end("ab\\\r\nnext\"", b'"'), 3);
        assert_eq!(quoted_value_end(r#"a\"b" rest"#, b'"'), 4);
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

    /// Bug #1300: a JSON secret escaped inside another string.
    #[test]
    fn redacts_escaped_json_values() {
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
                "{\\\"token\\\":\\\"Bearer abc\\\"}\nHTTP 401",
                "{\\\"token\\\":\\\"[REDACTED]\nHTTP 401",
            ),
            (
                "{\\\"token\\\":\\\"abc\nHTTP 500 from server",
                "{\\\"token\\\":\\\"[REDACTED]\nHTTP 500 from server",
            ),
            (
                r#"body: "{\"token\":\"abc" status 500"#,
                r#"body: "{\"token\":\"[REDACTED]" status 500"#,
            ),
            (
                r#"{\"token\":\"cut off password="SECRET" status 500"#,
                r#"{\"token\":\"[REDACTED]"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\\\"TAIL\",\"code\":1}"#,
                r#"{\"token\":\"[REDACTED]\",\"code\":1}"#,
            ),
            (
                r#"{\"password\":\"Authorization: Basic abc\\\"TAIL\"}"#,
                r#"{\"password\":\"[REDACTED]\"}"#,
            ),
            (
                r#"client_secret: "{\"token\":\"Bearer abc" failed, token=SECRET""#,
                "client_secret: [REDACTED]",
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

    #[test]
    fn hides_what_the_key_value_rules_leave_behind() {
        for (input, expected) in [
            (r#"password=x-api-key: abc"#, r#"password=[REDACTED]"#),
            (
                r#"password: x-goog-api-key: abc"#,
                r#"password: [REDACTED]"#,
            ),
            (r#"secret=Authorization: Basic abc"#, r#"secret=[REDACTED]"#),
            (r#"secret=Authorization:Basic abc"#, r#"secret=[REDACTED]"#),
            (
                r#"secret=Authorization: Basic dXNlcjpwYXNz=="#,
                r#"secret=[REDACTED]"#,
            ),
            (
                r#"api_key=x-api-key: abc, status 401"#,
                r#"api_key=[REDACTED], status 401"#,
            ),
            (
                r#"password=x-api-key: abc secret=Authorization: Basic abc"#,
                r#"password=[REDACTED] secret=[REDACTED]"#,
            ),
            (
                r#"{"password":"x-api-key: abc"}"#,
                r#"{"password":"[REDACTED]"}"#,
            ),
            (
                r#"password=x-api-key: abc.def-ghi_jkl+mno/pqr="#,
                r#"password=[REDACTED]"#,
            ),
            (
                r#"error: "secret=Authorization: Basic abc""#,
                r#"error: "secret=[REDACTED]""#,
            ),
            (
                r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"}"#,
                r#"{\"url\":\"u?token=[REDACTED] \"}"#,
            ),
            (
                r#"{\"url\":\"u?a=1&code=abc\",\"client_secret\":\"two words\"}"#,
                r#"{\"url\":\"u?a=1&code=[REDACTED] \"}"#,
            ),
            (
                r#"{"url":"u?token=abc","password":"two words"}"#,
                r#"{"url":"u?token=[REDACTED] "}"#,
            ),
            (
                r#"{\"url\":\"u?token=abc\",\"password\":\"a&b c#d\"}"#,
                r#"{\"url\":\"u?token=[REDACTED]&\"}"#,
            ),
            (
                r#"{\"url\":\"u?token=abc\",\"password\":\"one two three\",\"code\":\"x y\"}"#,
                r#"{\"url\":\"u?token=[REDACTED] \",\"code\":\"x y\"}"#,
            ),
            (
                r#"{\\\"url\\\":\\\"u?token=abc\\\",\\\"password\\\":\\\"two words\\\"}"#,
                r#"{\\\"url\\\":\\\"u?token=[REDACTED] \\\"}"#,
            ),
            (
                r#"{\"url\":\"u?token=abc\",\"password\": \"two words\"}"#,
                r#"{\"url\":\"u?token=[REDACTED] \"[REDACTED]\"}"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\\\"password\\\":\"SECRET\"}"#,
                r#"{\"token\":\"[REDACTED]\"[REDACTED]\"}"#,
            ),
            (
                "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\\\\\"password\\\\\\\":\n\\\\\\\"SECRET\\\\\\\"}",
                "{\\\"token\\\":\\\"[REDACTED]\n\\\\\\\"[REDACTED]\\\\\\\"}",
            ),
            (
                "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\\\\\"password\\\":\n\\\\\\\"SECRET\\\"}",
                "{\\\"token\\\":\\\"[REDACTED]\\\":\n\\\\\\\"[REDACTED]\\\"}",
            ),
            (
                r#"{\"token\":\"Authorization: Basic abc\",\\\"password\\\":\"SECRET\"}"#,
                r#"{\"token\":\"[REDACTED]\"[REDACTED]\"}"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\\\"password\\\":\"SEC RET\"}"#,
                r#"{\"token\":\"[REDACTED]\"[REDACTED]\"}"#,
            ),
            (r#"password=x-api-key:abc"#, r#"password=[REDACTED]"#),
            (
                "password=x-api-key:\nHTTP 500",
                "password=[REDACTED]\nHTTP 500",
            ),
            (
                r#"password=hunter2 Basic plan"#,
                r#"password=[REDACTED] Basic plan"#,
            ),
            (r#"password=hunter2 abc"#, r#"password=[REDACTED] abc"#),
            (r#"Basic plan, 5 seats"#, r#"Basic plan, 5 seats"#),
            (
                r#"secret=Authorization: Bearer abc"#,
                r#"secret=[REDACTED] Bearer [REDACTED]"#,
            ),
            (
                r#"Invalid api-key: please check settings"#,
                r#"Invalid api-key: please check settings"#,
            ),
            (
                r#"Authorization: Basic abc"#,
                r#"Authorization: Basic [REDACTED]"#,
            ),
            (r#"x-api-key: abc"#, r#"x-api-key: [REDACTED]"#),
            (
                r#"{\"code\":\"rate_limited\"}"#,
                r#"{\"code\":\"rate_limited\"}"#,
            ),
            (
                r#"password=x-api-key: "abc""#,
                r#"password=[REDACTED] "[REDACTED]""#,
            ),
            (
                r#"secret=Authorization: Basic "abc""#,
                r#"secret=[REDACTED] "[REDACTED]""#,
            ),
            (
                r#"secret=Authorization: Basic 'abc'"#,
                r#"secret=[REDACTED] '[REDACTED]'"#,
            ),
            (
                r#"secret=Authorization:Basic "abc""#,
                r#"secret=[REDACTED] "[REDACTED]""#,
            ),
            (
                r#"secret=Authorization:Basic 'abc'"#,
                r#"secret=[REDACTED] '[REDACTED]'"#,
            ),
            (
                r#"{\"url\":\"u?token=abc\", \"password\": \"two words\"}"#,
                r#"{\"url\":\"u?token=[REDACTED] \"password\": \"[REDACTED]\"}"#,
            ),
            (r#"Bearer SYNTHETIC123"#, r#"Bearer [REDACTED]"#),
            (r#"Cookie: session=SYNTHETIC123"#, r#"Cookie: [REDACTED]"#),
            (r#"Cookie: a=abc; b=def"#, r#"Cookie: [REDACTED]"#),
            (
                r#"https://api.example.com/cb?token=SYNTHETIC123&x=1"#,
                r#"https://api.example.com/cb?token=[REDACTED]&x=1"#,
            ),
            (
                r#"{"access_token":"SYNTHETIC123"}"#,
                r#"{"access_token":"[REDACTED]"}"#,
            ),
            (r#"api_key=SYNTHETIC123"#, r#"api_key=[REDACTED]"#),
            (r#"sk-SYNTHETIC123"#, r#"[REDACTED]"#),
            (
                r#"https://api.example.com/v1?api_key=SYNTHETIC123&v=1, status 401"#,
                r#"https://api.example.com/v1?api_key=[REDACTED]&v=1, status 401"#,
            ),
            (
                r#"?api_key=SYNTHETIC123&password = SYNTHETIC123"#,
                r#"?api_key=[REDACTED]&password = [REDACTED]"#,
            ),
            (
                r#"{"password":"SYNTHETIC123"}"#,
                r#"{"password":"[REDACTED]"}"#,
            ),
            (r#"x-api-key: SYNTHETIC123"#, r#"x-api-key: [REDACTED]"#),
            (
                r#"Authorization: Basic SYNTHETIC123"#,
                r#"Authorization: Basic [REDACTED]"#,
            ),
            (
                r#"password = "two SYNTHETIC123""#,
                r#"password = [REDACTED]"#,
            ),
            (r#"secret='a SYNTHETIC123'"#, r#"secret=[REDACTED]"#),
            (r#"password=]SYNTHETIC123"#, r#"password=[REDACTED]"#),
            (
                r#"{\"access_token\":\"SYNTHETIC123\"}"#,
                r#"{\"access_token\":\"[REDACTED]\"}"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\"password\":\"two words\",\"secret\":\"SECRET\"}"#,
                r#"{\"token\":\"[REDACTED]\"password\":\"[REDACTED]\",\"secret\":\"[REDACTED]\"}"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\\\"password\\\":\\\"SECRET\\\",\\\"secret\\\":\\\"HIDDEN\\\"}"#,
                r#"{\"token\":\"[REDACTED]"#,
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\"password\":\\\"two words\",\"secret\":\"SECRET\"}"#,
                r#"{\"token\":\"[REDACTED]\"password\":\\\"[REDACTED]\",\"secret\":\"[REDACTED]\"}"#,
            ),
            (
                r#"Reset your password in Settings"#,
                r#"Reset your password in Settings"#,
            ),
            (r#"u?page=2"#, r#"u?page=2"#),
            (
                r#"{"password":"user"} {"name":"user"}"#,
                r#"{"password":"[REDACTED]"} {"name":"user"}"#,
            ),
            (r#"{"password":"password"}"#, r#"{"password":"[REDACTED]"}"#),
            (
                r#"{"token":"error","error":"bad request"}"#,
                r#"{"token":"[REDACTED]","error":"bad request"}"#,
            ),
            (
                r#"{\"token\":\"user\",\"kind\":\"user\"}"#,
                r#"{\"token\":\"[REDACTED]\",\"kind\":\"user\"}"#,
            ),
            (
                r#"password=x-api-key: a secret=q and more"#,
                r#"password=[REDACTED] secret=[REDACTED] and more"#,
            ),
            (
                r#"Bearer zzz abc; password=x-api-key: abc"#,
                r#"Bearer [REDACTED] abc; password=[REDACTED]"#,
            ),
            (
                r#"Authorization: Basic zzz abc | secret=x-api-key: abc"#,
                r#"Authorization: Basic [REDACTED] abc | secret=[REDACTED]"#,
            ),
            (
                r#"?token=q1 abc password=x-api-key: abc"#,
                r#"?token=[REDACTED] abc password=[REDACTED]"#,
            ),
            (
                r#"{"password":"two words"} Bearer abc words""#,
                r#"{"password":"[REDACTED]"} Bearer [REDACTED] words""#,
            ),
            (
                r#"password=x-api-key: a, password=hunter2 and more"#,
                r#"password=[REDACTED], password=[REDACTED] and more"#,
            ),
            (
                r#"password=x-api-key: the; password=hunter2 the server rejected it"#,
                r#"password=[REDACTED]; password=[REDACTED] the server rejected it"#,
            ),
            (
                r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"} Bearer zzz words\""#,
                r#"{\"url\":\"u?token=[REDACTED] \"} Bearer [REDACTED] words\""#,
            ),
        ] {
            let once = SecretRedactor::redact(input);
            assert_eq!(once, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    /// Bug #1300: chained key shapes where one rule's value starts with
    /// another secret's key or header name (including repeated headers).
    #[test]
    fn redacts_chained_secret_key_shapes() {
        for (input, leaked) in [
            ("password=x-api-key: SECRET", "SECRET"),
            ("secret=Authorization: Basic SECRET", "SECRET"),
            ("password=x-goog-api-key: SECRET", "SECRET"),
            ("password=x-api-key:\nrefresh_token: SECRET", "SECRET"),
            ("password=x-api-key: x-api-key: SECRET", "SECRET"),
            ("password=x-api-key: secret: SECRET", "SECRET"),
            ("password=authorization: password = SECRET", "SECRET"),
            ("password=x-api-key= password= SECRET", "SECRET"),
            ("password=x-api-key: &x-api-key: SECRET", "SECRET"),
            ("password=authorization: Basic x-api-key: SECRET", "SECRET"),
            ("password=x-api-key: abcSECRET", "SECRET"),
            ("password=x-api-key: token=SECRET", "SECRET"),
            ("secret=password: SECRET", "SECRET"),
            ("password=api_key= SECRET", "SECRET"),
            ("Authorization: Basic x-api-key: SECRET", "SECRET"),
            ("x-api-key: x-api-key: SECRET", "SECRET"),
            ("x-api-key: &x-api-key: SECRET", "SECRET"),
            ("Bearer x-api-key: SECRET", "SECRET"),
            ("Bearer password: SECRET", "SECRET"),
            ("password=apiKey: SECRET", "SECRET"),
            ("x-api-key: apiKey: SECRET", "SECRET"),
            ("Bearer apiKey: SECRET", "SECRET"),
            // A non-breaking space inside a value does not end the secret.
            ("password=abc\u{00a0}SECRET", "SECRET"),
            ("Bearer abc\u{00a0}SECRET", "SECRET"),
            ("Authorization: Basic abc\u{00a0}SECRET", "SECRET"),
            ("x-api-key: abc\u{00a0}SECRET", "SECRET"),
            ("https://h/x?token=abc\u{00a0}SECRET", "SECRET"),
            ("password=x-api-key: abc\u{00a0}SECRET", "SECRET"),
            ("Bearer password: abc\u{00a0}SECRET", "SECRET"),
        ] {
            let once = SecretRedactor::redact(input);
            assert!(!once.contains(leaked), "{input:?} -> {once:?}");
            assert!(once.contains("[REDACTED]"), "{input:?} -> {once:?}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input:?}");
        }
        assert_eq!(
            SecretRedactor::redact("password=x-goog-api-key:abc next"),
            "password=[REDACTED] next"
        );
    }

    /// Bug #1300 review: a marker at the end of a plain quoted value once hid
    /// the fields after it.
    #[test]
    fn keeps_the_fields_after_a_value_that_ends_with_a_marker() {
        assert_eq!(
            SecretRedactor::redact(
                r#"password="abc [REDACTED]" status=timeout detail="retry later""#
            ),
            r#"password=[REDACTED] status=timeout detail="retry later""#
        );
    }

    /// Bug #1300 review: shapes where a rule for chained or escaped keys once
    /// stopped the older rules from hiding the secret, or where a marker did.
    #[test]
    fn new_shapes_do_not_undo_the_older_rules() {
        for input in [
            r#"{\"Authorization\":\"Basic user&x-api-key: SECRET\"}"#,
            r#"{\"Authorization\":\"Basic [x-api-key: SECRET]\"}"#,
            r#"{\"Authorization\":\"Basic realm=x-api-key: SECRET\"}"#,
            r#"{\"Authorization\":\"Basic x-api-key: |SECRET\"}"#,
            r#"{\"Authorization\":\"Basic Authorization: Basic SECRET\"}"#,
            "Bearer token: ?api_key=x-api-key: ab;SECRET",
            "Authorization: Basic apiKey: ?api_key=x-api-key: ab;SECRET",
            "x-api-key: token: ?api_key=x-api-key: ab]SECRET",
            r#"password=\"[REDACTED] SECRET\""#,
            r#"password="[REDACTED] SECRET""#,
            r#"{\"token\":\"ab [REDACTED] SECRET\"}"#,
            r#""password":"x-api-key:\"password\":\"SECRET\",\"token\":\"x-goog-api-key: abc x-goog-api-key: "#,
        ] {
            let once = SecretRedactor::redact(input);
            assert!(!once.contains("SECRET"), "{input} -> {once}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input}");
        }
    }

    #[test]
    fn leaves_ordinary_token_and_code_prose_unchanged() {
        for input in [
            "token: code=invalid_grant",
            "token=code: 401",
            "status code: token: missing",
            "exit code=token: 3 files",
            "token: token: SECRET",
        ] {
            assert_eq!(SecretRedactor::redact(input), input);
        }
    }

    #[test]
    fn does_not_remask_existing_marker_in_chained_shapes() {
        assert_eq!(
            SecretRedactor::redact("password=x-api-key: [REDACTED]"),
            "password=[REDACTED] [REDACTED]"
        );
        assert_eq!(
            SecretRedactor::redact("password: token: [REDACTED]"),
            "password: [REDACTED] [REDACTED]"
        );
        for (input, expected) in [
            (
                "password=x-api-key: ([REDACTED])",
                "password=[REDACTED][REDACTED])",
            ),
            (
                "password: client_secret: <[REDACTED]>",
                "password: [REDACTED] <[REDACTED]>",
            ),
            (
                "password=x-api-key: {[REDACTED]",
                "password=[REDACTED] {[REDACTED]",
            ),
        ] {
            assert_eq!(SecretRedactor::redact(input), expected, "{input}");
        }
    }

    /// Bug #1300: remaining escaped-JSON edge cases after PR #1318 - URL query
    /// secrets before a JSON/escaped-JSON field, a second escaped secret on the
    /// same line after a header-bearing value with a newline or uneven
    /// escaping, escaped Authorization Basic, and unclosed quotes before a key.
    #[test]
    fn redacts_remaining_escaped_json_and_url_json_shapes() {
        for (input, leaked) in [
            (
                r#"{\"url\":\"u?token=abc\",\"password\":\"two SECRET\"}"#,
                "SECRET",
            ),
            (r#"{"url":"u?token=abc","password":"two SECRET"}"#, "SECRET"),
            (
                r#"{\"url\":\"u?code=abc\",\"access_token\":\"two SECRET\"}"#,
                "SECRET",
            ),
            (
                "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\\\\\"password\\\\\\\":\n\\\\\\\"SECRET\\\\\\\"}",
                "SECRET",
            ),
            (
                "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\"password\\\":\n\\\"SECRET\\\"}",
                "SECRET",
            ),
            (
                "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\\\"password\\\\\":\n\\\\\"SECRET\\\\\"}",
                "SECRET",
            ),
            (
                "{\\\"token\\\":\\\"Authorization: Basic abc\\\",\\\\\\\"password\\\\\\\":\n\\\\\\\"SECRET\\\\\\\"}",
                "SECRET",
            ),
            (
                "{\\\"token\\\":\\\"Bearer abc\\\",\\\\\\\"password\\\\\\\":\n\\\\\\\"SECRET\\\\\\\"}",
                "SECRET",
            ),
            (
                r#"{\"token\":\"x-api-key: abc\",\\\"password\\\":\\\"SECRET\\\"}"#,
                "SECRET",
            ),
            (
                r#"{\"Authorization\":\"Basic dXNlcjpwYXNz\"}"#,
                "dXNlcjpwYXNz",
            ),
            (
                r#"{\\\"Authorization\\\":\\\"Basic dXNlcjpwYXNz\\\"}"#,
                "dXNlcjpwYXNz",
            ),
            (r#"{"password":"cut off token="SECRET""#, "SECRET"),
        ] {
            let once = SecretRedactor::redact(input);
            assert!(!once.contains(leaked), "{input:?} -> {once:?}");
            assert!(!once.contains("abc"), "{input:?} -> {once:?}");
            assert!(once.contains("[REDACTED]"), "{input:?} -> {once:?}");
            assert_eq!(SecretRedactor::redact(&once), once, "{input:?}");
        }

        // Non-secret Authorization values in escaped JSON stay visible, and
        // non-secret query parameters after a secret query parameter stay intact.
        for unchanged in [
            r#"{\"Authorization\":\"required\"}"#,
            r#"{"Authorization":"required"}"#,
        ] {
            assert_eq!(SecretRedactor::redact(unchanged), unchanged);
        }
        assert_eq!(
            SecretRedactor::redact("GET https://api.example.com/v1?api_key=abc&v=1, status 401"),
            "GET https://api.example.com/v1?api_key=[REDACTED]&v=1, status 401"
        );
    }

    #[test]
    fn redacts_repeated_chained_keys_without_quadratic_slowdown() {
        let cases = [
            format!("{} SECRET", "password=".repeat(2_000)),
            format!("{} SECRET", "x-api-key:".repeat(2_000)),
            format!("password=\"{}\"two SECRET\"", "password=".repeat(2_000)),
            format!("password=\"{}\" two SECRET'", "password='".repeat(2_001)),
            format!("password=\"foo secret=\"{}\\\"b SECRET\"", "a".repeat(40)),
            format!("{}SECRET", "{\\\"token\\\":\\\"".repeat(1_000)),
            format!("password=\"a token{}=\"b SECRET\"", " ".repeat(59)),
            format!("password=\"a token={}\"b SECRET\"", " ".repeat(5_000)),
            "password=\u{65e5}\u{672c}\u{8a9e} x-api-key: SECRET".to_string(),
        ];
        for (idx, input) in cases.iter().enumerate() {
            let once = SecretRedactor::redact(input);
            assert!(
                !once.contains("SECRET"),
                "leaked in long/unicode case {idx}"
            );
            assert!(once.contains("[REDACTED]"), "no marker in case {idx}");
            assert_eq!(
                SecretRedactor::redact(&once),
                once,
                "not idempotent case {idx}"
            );
        }
    }

    #[test]
    fn redacts_text_before_marker_in_plain_quoted_value_and_keeps_following_fields() {
        let input = r#"token="example-value [REDACTED]"&code=1234"#;
        let output = SecretRedactor::redact(input);
        assert!(!output.contains("example-value"), "{output}");
        assert!(!output.contains("1234"), "{output}");
        assert!(output.contains("&code="), "{output}");
        assert_eq!(SecretRedactor::redact(&output), output);

        for input in [
            r#"token="example-value?token=[REDACTED]"&code=1234"#,
            r#"token="example-value ?code=[REDACTED]"&code=1234"#,
            r#"token="example-value&token=[REDACTED]"&code=1234"#,
            r#"password="one two ?token=[REDACTED]"&code=1234"#,
            r#"token="example-value Bearer [REDACTED]" status=ok"#,
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("example-value"), "{input} -> {output}");
            assert!(!output.contains("one"), "{input} -> {output}");
            assert!(!output.contains("two"), "{input} -> {output}");
            assert!(!output.contains("1234"), "{input} -> {output}");
            assert!(
                output.contains("&code=[REDACTED]") || output.contains("status=ok"),
                "{input} -> {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }

        for (input, kept) in [
            (
                r#"token="example-value [REDACTED]" status=timeout detail="retry later""#,
                r#"status=timeout detail="retry later""#,
            ),
            (
                r#"token="example-value [REDACTED]"&status=ok"#,
                r#"&status=ok"#,
            ),
            (
                r#"password="abc [REDACTED]" status=timeout detail="retry later""#,
                r#"status=timeout detail="retry later""#,
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("example-value"), "{input} -> {output}");
            assert!(!output.contains("abc"), "{input} -> {output}");
            assert!(output.contains(kept), "{input} -> {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// Bug #1468: a rule that stops at an existing marker must not take the
    /// closing quote after it, or the next pass hides the fields that follow.
    #[test]
    fn keeps_the_closing_quote_and_fields_after_an_existing_marker() {
        for value in [
            "example-value [REDACTED]",
            "example-value Bearer [REDACTED]",
            "example-value?token=[REDACTED]",
            "example-value&code=[REDACTED]",
        ] {
            for fields in [
                "&code=1234",
                "&status=ok",
                ", status=ok",
                r#" status=timeout detail="retry later""#,
            ] {
                for (open, redacted) in [
                    ("token=", r#"token="[REDACTED]""#),
                    ("password=", "password=[REDACTED]"),
                    (r#"{"token":"#, r#"{"token":"[REDACTED]""#),
                ] {
                    let input = format!(r#"{open}"{value}"{fields}"#);
                    let output = SecretRedactor::redact(&input);
                    assert!(!output.contains("example-value"), "{input} -> {output}");
                    assert!(!output.contains("1234"), "{input} -> {output}");
                    assert_eq!(SecretRedactor::redact(&output), output, "{input}");
                    match fields {
                        "&code=1234" => {
                            assert!(output.contains("&code=[REDACTED]"), "{input} -> {output}");
                        }
                        ", status=ok" | r#" status=timeout detail="retry later""# => {
                            assert!(output.contains(fields), "{input} -> {output}");
                        }
                        // An unspaced non-secret query field is kept after a
                        // token= or JSON token value, but not after a password
                        // or a Bearer value, where the marker itself was the end
                        // of the secret.
                        "&status=ok"
                            if (open == "token=" || open == r#"{"token":"#)
                                && !value.contains("Bearer") =>
                        {
                            assert_eq!(output, format!("{redacted}{fields}"), "{input}");
                        }
                        _ => {}
                    }
                }
            }
        }

        // Text glued to the closing quote can still be part of the secret, and
        // a cookie header still hides the rest of its line.
        for input in [
            r#"password="example-value [REDACTED]"SECRET"#,
            r#"Bearer [REDACTED]"SECRET"#,
            r#"Cookie: [REDACTED]"; session=SECRET"#,
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("SECRET"), "{input} -> {output}");
        }
    }

    /// Round-3 finding 1: standalone markers followed by quotes must keep
    /// hiding trailing secrets, as the baseline rules did.
    #[test]
    fn standalone_marker_followed_by_quotes_still_hides_trailing_secrets() {
        for (input, expected) in [
            (r#"Bearer [REDACTED]"}ZQSECRET99"#, "Bearer [REDACTED]"),
            (r#"?token=[REDACTED]",SECRET"#, "?token=[REDACTED]"),
            (r#"Bearer [REDACTED]"&next=SECRET"#, "Bearer [REDACTED]"),
            (
                r#"password="[REDACTED]"&abc=ZQSECRET99"#,
                "password=[REDACTED]",
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert_eq!(output, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// Round-3 finding 2: marked plain quoted values hide the text before the
    /// marker and keep the fields that follow, including later quoted fields.
    #[test]
    fn marked_plain_quoted_values_preserve_following_fields() {
        for (input, expected) in [
            (
                r#"token="example-value [REDACTED] Bearer abc" status=timeout detail="retry later""#,
                r#"token="[REDACTED]" status=timeout detail="retry later""#,
            ),
            (
                r#"token="[REDACTED] example-value?token=abc" status=timeout detail="retry later""#,
                r#"token="[REDACTED]" status=timeout detail="retry later""#,
            ),
            (
                r#"{"token":"example-value [REDACTED] Bearer abc","status":"timeout","detail":"retry later"}"#,
                r#"{"token":"[REDACTED]","status":"timeout","detail":"retry later"}"#,
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","status":"timeout","detail":"retry later"}"#,
                r#"{"token":"[REDACTED]","status":"timeout","detail":"retry later"}"#,
            ),
            (
                r#"token="example-value?token=[REDACTED]") status=ok detail="x""#,
                r#"token="[REDACTED]") status=ok detail="x""#,
            ),
            (
                r#"token="example-value?token=[REDACTED]". Retry status=ok detail="x""#,
                r#"token="[REDACTED]". Retry status=ok detail="x""#,
            ),
            (
                r#"password="example-value?token=[REDACTED]") status=ok detail="x""#,
                r#"password=[REDACTED]) status=ok detail="x""#,
            ),
            (
                r#"password="example-value?token=[REDACTED]". Retry status=ok detail="x""#,
                r#"password=[REDACTED]. Retry status=ok detail="x""#,
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert_eq!(output, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn marked_plain_quoted_values_preserve_compact_following_fields() {
        for (input, expected) in [
            (
                r#"{"error":{"token":"example-value?token=[REDACTED]"},"status":"timeout","detail":"retry later"}"#,
                r#"{"error":{"token":"[REDACTED]"},"status":"timeout","detail":"retry later"}"#,
            ),
            (
                r#"[{"token":"example-value&code=[REDACTED]"},{"status":"timeout","detail":"retry later"}]"#,
                r#"[{"token":"[REDACTED]"},{"status":"timeout","detail":"retry later"}]"#,
            ),
            (
                r#"token="example-value?token=[REDACTED]",status=timeout detail="retry later""#,
                r#"token="[REDACTED]",status=timeout detail="retry later""#,
            ),
            (
                r#"password="example-value?token=[REDACTED]";status=timeout detail="retry later""#,
                r#"password=[REDACTED];status=timeout detail="retry later""#,
            ),
            (
                r#"{"error":{"token":"example-value?token=[REDACTED]"},"password":"ZQSECRET99 x"}"#,
                r#"{"error":{"token":"[REDACTED]"},"password":"[REDACTED]"}"#,
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert_eq!(output, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }

        for input in [
            r#"token="example-value?token=[REDACTED]",ZQSECRET99"#,
            r#"{"token":"example-value?token=[REDACTED]"},ZQSECRET99"#,
            r#"?token=[REDACTED]",abc=ZQSECRET99"#,
            r#"?token=[REDACTED]"},{"abc":"ZQSECRET99"}"#,
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("ZQSECRET99"), "{input} -> {output}");
        }
    }

    #[test]
    fn numeric_sensitive_json_fields_in_preserved_tails_are_masked() {
        let cases: [(&str, &[&str], &[&str]); 5] = [
            (
                r#"{"token":"example-value?token=[REDACTED]","verification_code":987654321}"#,
                &["987654321", "example-value"],
                &[],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","verification_code":987654321,"status":"timeout","detail":"retry later"}"#,
                &["987654321", "example-value"],
                &[r#""status":"timeout""#, r#""detail":"retry later""#],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","status":"timeout","verification_code":987654321}"#,
                &["987654321", "example-value"],
                &[r#""status":"timeout""#],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","error":{"verification_code":987654321},"status":"timeout"}"#,
                &["987654321", "example-value"],
                &[r#""status":"timeout""#],
            ),
            (
                r#"{"token":"example-value [REDACTED] Bearer abc","verification_code":987654321,"status":"timeout"}"#,
                &["987654321", "example-value", "abc"],
                &[r#""status":"timeout""#],
            ),
        ];
        for (input, hidden, kept) in cases {
            let output = SecretRedactor::redact(input);
            for text in hidden {
                assert!(!output.contains(text), "{input} leaked {text} in {output}");
            }
            for text in kept {
                assert!(output.contains(text), "{input} lost {text} in {output}");
            }
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn unterminated_quoted_sensitive_json_fields_in_preserved_tails_are_masked() {
        let cases: [(&str, &[&str], &[&str]); 5] = [
            (
                r#"{"token":"example-value?token=[REDACTED]","password":"ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
                &[],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","status":"timeout","password":"ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
                &[r#""status":"timeout""#],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","password":"abc\"ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
                &[],
            ),
            (
                "{\"token\":\"example-value?token=[REDACTED]\",\"password\":\"ZQSECRET99\nstatus=ok",
                &["ZQSECRET99", "example-value"],
                &["\nstatus=ok"],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","api_key":"ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
                &[],
            ),
        ];
        for (input, hidden, kept) in cases {
            let output = SecretRedactor::redact(input);
            for text in hidden {
                assert!(!output.contains(text), "{input} leaked {text} in {output}");
            }
            for text in kept {
                assert!(output.contains(text), "{input} lost {text} in {output}");
            }
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn container_glued_and_plain_sensitive_tail_values_are_masked() {
        let cases: [(&str, &[&str]); 7] = [
            (
                r#"{"token":"example-value?token=[REDACTED]","verification_code":[987654321],"status":"timeout"}"#,
                &["987654321", "example-value"],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","password":{"nested":"ZQSECRET99"},"status":"timeout"}"#,
                &["ZQSECRET99", "example-value"],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","password":"[REDACTED]"ZQSECRET99"#,
                &["ZQSECRET99"],
            ),
            (
                r#"{"token":"example-value?token=[REDACTED]","status":"ok"}ZQSECRET99"#,
                &["ZQSECRET99"],
            ),
            (
                r#"token="example-value?token=[REDACTED]",token=ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
            ),
            (
                r#"token="example-value?token=[REDACTED]",apiKey=ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
            ),
            (
                r#"token="example-value?token=[REDACTED]",token="ZQSECRET99"#,
                &["ZQSECRET99", "example-value"],
            ),
        ];
        for (input, hidden) in cases {
            let output = SecretRedactor::redact(input);
            for text in hidden {
                assert!(!output.contains(text), "{input} leaked {text} in {output}");
            }
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn non_sensitive_diagnostic_fields_in_preserved_tails_stay_intact() {
        let cases: [(&str, &[&str]); 4] = [
            (
                r#"{"token":"example-value?token=[REDACTED]","status":"timeout","detail":"retry later"}"#,
                &[r#""status":"timeout""#, r#""detail":"retry later""#],
            ),
            (
                r#"{"error":{"token":"example-value?token=[REDACTED]"},"code":429,"status":"rate_limited"}"#,
                &[r#""code":429"#, r#""status":"rate_limited""#],
            ),
            (
                r#"token="example-value?token=[REDACTED]",status=timeout"#,
                &["status=timeout"],
            ),
            (
                r#"token="example-value?token=[REDACTED]",code=429,detail=retry"#,
                &["code=429", "detail=retry"],
            ),
        ];
        for (input, kept) in cases {
            let output = SecretRedactor::redact(input);
            assert!(
                !output.contains("example-value"),
                "{input} leaked in {output}"
            );
            for text in kept {
                assert!(output.contains(text), "{input} lost {text} in {output}");
            }
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn interleaved_marked_plain_and_json_ranges_stay_linear_and_preserve_diagnostics() {
        const PAIRS: usize = 3_000;
        let mut input = String::new();
        for _ in 0..PAIRS / 2 {
            input.push_str(r#"token="a?token=[REDACTED]",status=ok "#);
            input.push_str(r#"{"token":"b?token=[REDACTED]","detail":"retry"} "#);
        }
        let output = SecretRedactor::redact(&input);
        assert!(!output.contains("a?token="), "plain secret prefix leaked");
        assert!(!output.contains("b?token="), "JSON secret prefix leaked");
        assert_eq!(output.matches("status=ok").count(), PAIRS / 2);
        assert_eq!(output.matches(r#""detail":"retry""#).count(), PAIRS / 2);
        assert_eq!(SecretRedactor::redact(&output), output);
    }

    #[test]
    fn secrets_nested_in_preserved_tail_values_are_masked() {
        for (input, kept) in [
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"verification_code\":987654321,\"status\":\"timeout\"}","detail":"retry"}"#,
                &[r#"\"status\":\"timeout\""#, r#""detail":"retry""#][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"password\":[\"987654321\"]}","detail":"retry"}"#,
                &[r#""detail":"retry""#][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"password\":{\"pin\":987654321}}","detail":"retry"}"#,
                &[r#""detail":"retry""#][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","message":"token=987654321"}"#,
                &[][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","message":"apiKey:987654321"}"#,
                &[][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","data":["token=987654321"]}"#,
                &[][..],
            ),
            (
                r#"token="x?token=[REDACTED]",detail="token=987654321""#,
                &[][..],
            ),
            (
                r#"token="x?token=[REDACTED]",status=token=987654321"#,
                &[][..],
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            for text in kept {
                assert!(output.contains(text), "{input} lost {text} in {output}");
            }
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn preserved_tail_keeps_diagnostics_that_only_mention_a_token() {
        for tail in [
            r#""message":"token expired","status":"ok"}"#,
            r#""message":"token=[REDACTED]","status":"ok"}"#,
            r#""body":"{\"verification_code\":[REDACTED],\"status\":\"timeout\"}"}"#,
        ] {
            let input = format!(r#"{{"token":"x?token=[REDACTED]",{tail}"#);
            assert_eq!(
                SecretRedactor::redact(&input),
                format!(r#"{{"token":"[REDACTED]",{tail}"#)
            );
        }
    }

    /// A value that a rule masks only in part, or not at all, must hide the
    /// tail. Each tail leaked before the guard checked where the value ends.
    #[test]
    fn preserved_tails_with_a_partly_masked_secret_are_hidden() {
        for tail in [
            r#"status="ok"987654321"#,
            r#"status=ok}987654321"#,
            r#"password=[REDACTED]987654321"#,
            r#"password=a}987654321"#,
            r#"password=a]987654321,status=ok"#,
            r#"token="a""987654321""#,
            r#"x-api-key="987654321"#,
            r#"detail="token=\"a\"987654321""#,
            r#"detail="password=[REDACTED]987654321""#,
            r#"detail="{\"password\":\"a\"987654321}""#,
            r#"detail={"password":a}987654321}"#,
            r#"detail={'password':987654321}"#,
        ] {
            let input = format!(r#"token="x?token=[REDACTED]",{tail}"#);
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
        for tail in [
            r#""accessToken":987654321}"#,
            r#""message":"password=[REDACTED]987654321"}"#,
            r#""message":"password:a}987654321"}"#,
            r#""url":"u?apiKey=987654321"}"#,
            r#""body":"{'password':'987654321'}"}"#,
            r#""body":"{'verification_code':987654321}"}"#,
            r#""body":"{\"password\":\"[REDACTED]\"987654321}"}"#,
            r#""body":"{\"password\":\"a\":987654321,\"status\":1}"}"#,
            r#""body":"{\"password\":a]987654321}"}"#,
        ] {
            let input = format!(r#"{{"token":"x?token=[REDACTED]",{tail}"#);
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// Round-4 finding 0 and 1: secret values after a space, and sensitive
    /// values no rule masks completely, must be hidden in kept tails.
    #[test]
    fn finding_0_and_1_tails_hide_secrets_after_spaces_and_unmasked_values() {
        for input in [
            r#"{"token":"x?token=[REDACTED]","message":"invalid token=987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"bad apiKey: 987654321","code":4}"#,
            r#"{"token":"x?token=[REDACTED]","error":"failed password=[REDACTED]987654321"}"#,
            r#"token="x?token=[REDACTED]",detail="bad token=987654321""#,
            r#"token="x?token=[REDACTED]",detail="x-api-key: 'a,987654321'""#,
            r#"{"token":"x?token=[REDACTED]","body":"{\"accessToken\":\"987654321\"}"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"password=[1,987654321]"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"\"password\"=987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"a&apiKey=987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"a#token=987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"\"password\"=\"987654321\""}"#,
            r#"{"token":"x?token=[REDACTED]","message":"password={a:987654321}"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"password=\"a 987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","status":"ok", "accessToken":987654321}"#,
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// The masked word is not the whole secret: an auth scheme word, or a
    /// quoted query value that has a space.
    #[test]
    fn preserved_tails_with_a_secret_after_a_masked_word_are_hidden() {
        for tail in [
            r#""message":"password: Basic 987654321"}"#,
            r#""message":"x-api-key=Basic 987654321","code":4}"#,
            r#""body":"{\"apiKey\":Basic 987654321}"}"#,
            r#""url":"u?access_token=Basic 987654321"}"#,
            r#""url":"u?access_token='a 987654321'"}"#,
            r#""url":"u?a=1&token=\"a 987654321\""}"#,
        ] {
            let input = format!(r#"{{"token":"x?token=[REDACTED]",{tail}"#);
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
        for tail in [
            r#"detail="secret=Basic 987654321""#,
            r#"detail="u?token='a 987654321'""#,
        ] {
            let input = format!(r#"token="x?token=[REDACTED]",{tail}"#);
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// A long open container is not scanned to its end for every marked pair
    /// in it, which took quadratic time. Its tail is hidden instead.
    #[test]
    fn json_tail_end_gives_up_in_a_long_open_container() {
        let pair = r#"{"token":"x?token=[REDACTED]","a":[ "#;
        let rest = format!(r#","a":[ {}"#, pair.repeat(50));
        assert_eq!(json_tail_end(&rest, r#","a":["#.len()), None);
        assert_eq!(
            json_tail_end(r#","a":[1, 2],"b":3}"#, r#","a":[1,"#.len()),
            Some(r#","a":[1, 2]"#.len())
        );
        let output = SecretRedactor::redact(&pair.repeat(1_000));
        assert!(!output.contains("x?token="));
        assert_eq!(SecretRedactor::redact(&output), output);
    }

    /// Repeated overlapping query values reuse the scanned extent instead of
    /// rescanning every suffix, so they redact in linear time.
    #[test]
    fn repeated_overlapping_query_tokens_scale_linearly() {
        use std::time::{Duration, Instant};

        let _ = SecretRedactor::redact(r#"{"token":"x?token=[REDACTED]","message":"?token=a"}"#);
        for pattern in ["?token=a", "?token=[REDACTED]"] {
            let small = format!(
                r#"{{"token":"x?token=[REDACTED]","message":"{}"}}"#,
                pattern.repeat(250)
            );
            let large = format!(
                r#"{{"token":"x?token=[REDACTED]","message":"{}"}}"#,
                pattern.repeat(4_000)
            );

            let output = SecretRedactor::redact(&large);
            assert!(
                !output.contains("x?token="),
                "{pattern:?} leaked in {output:?}"
            );
            if pattern == "?token=a" {
                assert!(
                    !output.contains("?token=a"),
                    "{pattern:?} leaked in {output:?}"
                );
            }
            assert!(output.contains("[REDACTED]"), "{pattern:?} lost the marker");
            assert_eq!(SecretRedactor::redact(&output), output, "{pattern:?}");

            let start = Instant::now();
            for _ in 0..16 {
                let _ = SecretRedactor::redact(&small);
            }
            let small_16x = start.elapsed();
            let start = Instant::now();
            let _ = SecretRedactor::redact(&large);
            let large_time = start.elapsed();
            assert!(
                large_time <= small_16x.saturating_mul(4) + Duration::from_millis(25),
                "{pattern:?}: large run took {large_time:?}, 16 small runs took {small_16x:?}"
            );
        }
    }

    /// Overlapping query extents still check inner query values and later
    /// sensitive fields inside the same extent.
    #[test]
    fn overlapping_query_extents_still_hide_other_sensitive_fields() {
        for input in [
            r#"{"token":"x?token=[REDACTED]","message":"?token=a?token=Basic 987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"?token=a?token='b 987654321'"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"?token=a?token= 987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"?token=a?apiKey=987654321"}"#,
            r#"{"token":"x?token=[REDACTED]","message":"?token=a","accessToken": 987654321}"#,
            r#"{"token":"x?token=[REDACTED]","message":"?token=a","detail":"bad token=987654321"}"#,
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("987654321"), "{input} leaked in {output}");
            assert!(output.contains("[REDACTED]"), "{input} lost the marker");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    /// The secret is past the end of the rule's match: behind a later comma in
    /// an open container, or in the field after the comma that ends a bearer
    /// match.
    #[test]
    fn preserved_tails_with_a_secret_past_the_match_are_hidden() {
        for input in [
            r#"{"token":"x?token=[REDACTED]","a":[1, {"x":1,"message":"token=987654321"}]}"#,
            r#"{"token":"x?token=[REDACTED]","a":[1, {"x":1,"accessToken":987654321}]}"#,
            r#"{"token":"x?token=[REDACTED]","a":{"b":1, "c":2,"message":"bad token=987654321"}}"#,
            r#"password="a Bearer [REDACTED]",detail="token=987654321""#,
            r#"password="a Bearer [REDACTED]";detail="apiKey=987654321",code=1"#,
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert!(!output.contains("987654321"), "{input} leaked in {output}");
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
    }

    #[test]
    fn preserved_tails_with_spaces_in_containers_keep_their_diagnostics() {
        for (head, kept_head) in [
            (
                r#"{"token":"x?token=[REDACTED]""#,
                r#"{"token":"[REDACTED]""#,
            ),
            (
                r#"{"token":"a Bearer [REDACTED]""#,
                r#"{"token":"[REDACTED]""#,
            ),
        ] {
            for tail in [
                r#","a":[1, 2, 3],"status":"timeout","detail":"retry later"}"#,
                r#","a":{"b":1, "c":2},"status":"timeout"}"#,
                r#","a":[1, {"x":1,"message":"token expired"}],"status":"timeout"}"#,
            ] {
                let output = SecretRedactor::redact(&format!("{head}{tail}"));
                assert_eq!(output, format!("{kept_head}{tail}"));
                assert_eq!(SecretRedactor::redact(&output), output);
            }
        }
        let tail = r#",status="timeout",detail="retry later""#;
        assert_eq!(
            SecretRedactor::redact(&format!(r#"password="a Bearer [REDACTED]"{tail}"#)),
            format!("password=[REDACTED]{tail}")
        );
    }

    #[test]
    fn preserved_tails_with_fully_masked_secrets_keep_their_diagnostics() {
        for (input, expected) in [
            (
                r#"token="x?token=[REDACTED]",password=abc,status="timeout",code=429"#,
                r#"token="[REDACTED]",password=[REDACTED],status="timeout",code=429"#,
            ),
            (
                r#"(token="x?token=[REDACTED]",status=timeout) retry"#,
                r#"(token="[REDACTED]",status=timeout) retry"#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","accessToken":"abc","status":"timeout"}"#,
                r#"{"token":"[REDACTED]","accessToken":"[REDACTED]","status":"timeout"}"#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","data":{"password":[1,2],"secret":{"a":3}},"code":429}"#,
                r#"{"token":"[REDACTED]","data":{"password":[REDACTED],"secret":[REDACTED]},"code":429}"#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"password\":\"abc\",\"status\":\"timeout\"}","code":429}"#,
                r#"{"token":"[REDACTED]","body":"{\"password\":\"[REDACTED]\",\"status\":\"timeout\"}","code":429}"#,
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert_eq!(output, expected, "{input}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn punctuation_only_secret_containers_are_masked_in_plain_and_escaped_json() {
        for (input, expected, kept) in [
            (
                r#"{"token":"x?token=[REDACTED]","data":{"password":["!!!"],"secret":{"!":"?"}},"code":429}"#,
                r#"{"token":"[REDACTED]","data":{"password":[REDACTED],"secret":[REDACTED]},"code":429}"#,
                &["\"code\":429"][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"password\":[\"!!!\"]}","detail":"retry"}"#,
                r#"{"token":"[REDACTED]","body":"{\"password\":[REDACTED]","detail":"retry"}"#,
                &[r#""detail":"retry""#][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"secret\":{\"!\":\"?\"}}","detail":"retry"}"#,
                r#"{"token":"[REDACTED]","body":"{\"secret\":[REDACTED]","detail":"retry"}"#,
                &[r#""detail":"retry""#][..],
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"verification_code\":!!!,\"status\":\"timeout\"}","detail":"retry"}"#,
                r#"{"token":"[REDACTED]","body":"{\"verification_code\":[REDACTED],\"status\":\"timeout\"}","detail":"retry"}"#,
                &[r#"\"status\":\"timeout\""#, r#""detail":"retry""#][..],
            ),
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert_eq!(output, expected, "{input}");
                assert!(!output.contains("\"!!!\""), "{input} leaked in {output}");
                assert!(
                    !output.contains(r#"\"!\":\"?\""#),
                    "{input} leaked in {output}"
                );
                for text in kept {
                    assert!(output.contains(text), "{input} lost {text} in {output}");
                }
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
        let non_sensitive =
            r#"{"token":"x?token=[REDACTED]","data":{"note":["!!!"],"meta":{"!":"?"}},"code":429}"#;
        let output = SecretRedactor::redact(non_sensitive);
        assert_eq!(
            output,
            r#"{"token":"[REDACTED]","data":{"note":["!!!"],"meta":{"!":"?"}},"code":429}"#
        );
        assert_eq!(SecretRedactor::redact(&output), output);
    }

    #[test]
    fn unicode_escaped_json_keys_in_preserved_tails_are_hidden() {
        for input in [
            r#"{"token":"x?token=[REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
            r#"{"token":"x Bearer [REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
            r#"{"token":"x?token=[REDACTED]","body":"{\\"\\\\u0070assword\\":\\"ZQSECRET99\\"}"}"#,
            r#"{"token":"x?token=[REDACTED]","data":{"\u0070assword\\":"ZQSECRET99"}}"#,
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 \": later","data":{"\u0070assword":"ZQSECRET99"}}"#,
            r#"{"token":"x?token=[REDACTED]","data":{"\u0061pi_key":"ZQSECRET99"}}"#,
            r#"{"token":"x?token=[REDACTED]","data":{"\u0041uthorization":"ZQSECRET99"}}"#,
            r#"token="x?token=[REDACTED]",detail='{"\u0070assword":"ZQSECRET99"}'"#,
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert!(!output.contains("ZQSECRET99"), "{input} leaked in {output}");
                assert!(
                    output.contains("[REDACTED]"),
                    "{input} lost marker in {output}"
                );
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
        for (input, kept) in [
            (
                r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
                r#""status":"timeout","detail":"retry \u2014 \": later""#,
            ),
            (
                r#"{"token":"x Bearer [REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
                r#""status":"timeout","detail":"retry \u2014 \": later""#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 \\\": later"}"#,
                r#""status":"timeout","detail":"retry \u2014 \\\": later""#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"say \"hi\" \u2014 \": later"}"#,
                r#""status":"timeout","detail":"say \"hi\" \u2014 \": later""#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"detail\":\"retry \\u2014 \\\": later\"}"}"#,
                r#""body":"{\"detail\":\"retry \\u2014 \\\": later\"}"#,
            ),
            (
                r#"token="x?token=[REDACTED]",status=timeout,detail='retry \u2014 \': later'"#,
                r#"status=timeout,detail='retry \u2014 \': later'"#,
            ),
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert!(output.contains(kept), "{input} lost {kept} in {output}");
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
        let kept =
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 later"}"#;
        let output = SecretRedactor::redact(kept);
        assert!(output.contains(r#""status":"timeout""#), "{output}");
        assert!(
            output.contains(r#""detail":"retry \u2014 later""#),
            "{output}"
        );
        assert_eq!(SecretRedactor::redact(&output), output);
    }

    #[test]
    fn extended_unicode_tail_mask_merges_covered_matches() {
        for input in [
            r#"token="x?token=[REDACTED]"&code=1 detail='{"\u0070assword":"sample"}'"#,
            r#"token="x?token=[REDACTED]"&code=1&code=2 token="x?token=[REDACTED]"&code=3 detail='{"\u0070assword":"sample"}'"#,
            r#"password="a Bearer [REDACTED]",detail="a Bearer [REDACTED]" token='{"\u0070assword":"sample"}'"#,
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert!(!output.contains("sample"), "{input} leaked in {output}");
                assert!(!output.contains("x?token="), "{input} leaked in {output}");
                assert!(
                    output.contains("[REDACTED]"),
                    "{input} lost marker in {output}"
                );
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
        let before = r#"{"\u0070assword":"first"} token="x?token=[REDACTED]",status=ok"#;
        for output in [
            SecretRedactor::redact(before),
            crate::logging::safe_error_message(before),
        ] {
            assert!(!output.contains("x?token="), "{before} leaked in {output}");
            assert!(
                output.contains(",status=ok"),
                "{before} lost trailing diagnostic in {output}"
            );
            assert!(
                output.contains("[REDACTED]"),
                "{before} lost marker in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{before}");
        }
    }

    #[test]
    fn repeated_marked_value_diagnostics_scale_linearly() {
        use std::time::{Duration, Instant};

        let fragment = r#"token="x?token=[REDACTED]",status=ok"#;
        let _ = SecretRedactor::redact(fragment);
        for suffix in ["", " retry \\u2014 later"] {
            let small = format!("{}{}", vec![fragment; 250].join(" "), suffix.repeat(250));
            let large = format!(
                "{}{}",
                vec![fragment; 4_000].join(" "),
                suffix.repeat(4_000)
            );
            let output = SecretRedactor::redact(&large);
            assert!(!output.contains("x?token="), "leaked in {output:?}");
            assert_eq!(output.matches("status=ok").count(), 4_000);
            if !suffix.is_empty() {
                assert!(output.contains(suffix), "lost suffix in {output:?}");
            }
            assert!(output.contains("[REDACTED]"));
            assert_eq!(SecretRedactor::redact(&output), output);

            let start = Instant::now();
            for _ in 0..16 {
                let _ = SecretRedactor::redact(&small);
            }
            let small_16x = start.elapsed();
            let start = Instant::now();
            let _ = SecretRedactor::redact(&large);
            let large_time = start.elapsed();
            assert!(
                large_time <= small_16x.saturating_mul(4) + Duration::from_millis(25),
                "{suffix:?}: large run took {large_time:?}, 16 small runs took {small_16x:?}"
            );
        }
    }

    #[test]
    fn punctuation_only_quoted_values_after_escaped_keys_are_hidden() {
        for input in [
            r#"token="x?token=[REDACTED]",detail='{\"password\":"!!!"}'"#,
            r#"token="x?token=[REDACTED]",detail='{"password":\"!!!\"}'"#,
            r#"token="x?token=[REDACTED]",detail='token=\"!!!\"'"#,
            r#"token="x?token=[REDACTED]",detail='{\"password\":"[REDACTED]!!!"}'"#,
        ] {
            for output in [
                SecretRedactor::redact(input),
                crate::logging::safe_error_message(input),
            ] {
                assert!(!output.contains("!!!"), "{input} leaked in {output}");
                assert!(
                    output.contains("[REDACTED]"),
                    "{input} lost marker in {output}"
                );
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
        let alphanumeric = r#"token="x?token=[REDACTED]",detail='{\"password\":"abc"}'"#;
        assert_eq!(
            SecretRedactor::redact(alphanumeric),
            r#"token="[REDACTED]",detail='{\"password\":"[REDACTED]"}'"#
        );
        for (input, kept) in [
            (
                r#"{"token":"x?token=[REDACTED]","data":{"password":"!!!"},"status":"timeout"}"#,
                r#""status":"timeout""#,
            ),
            (
                r#"{"token":"x?token=[REDACTED]","body":"{\"password\":\"!!!\"}","status":"timeout"}"#,
                r#""status":"timeout""#,
            ),
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("!!!"), "{input} leaked in {output}");
            assert!(
                output.contains("[REDACTED]"),
                "{input} lost marker in {output}"
            );
            assert!(output.contains(kept), "{input} lost {kept} in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn ends_cleanly_rejects_non_ascii_whitespace() {
        assert!(!ends_cleanly("\u{00a0}MORE"));
        assert!(!ends_cleanly("\u{3000}MORE"));
        assert!(ends_cleanly(" MORE"));
        assert!(ends_cleanly(",\"status\":\"ok\"}"));
    }

    #[test]
    fn non_ascii_whitespace_does_not_truncate_bare_json_secrets() {
        let ws = [
            "\u{00a0}", "\u{1680}", "\u{2003}", "\u{202f}", "\u{2028}", "\u{3000}",
        ];
        for space in ws {
            // Marked quoted value followed by a bare JSON secret with non-ASCII whitespace.
            let input = format!(
                "{{\"token\":\"[REDACTED]\",\"password\":SECRET{space}MORE,\"status\":\"ok\"}}"
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\"status\":\"ok\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Query-marked value followed by a bare JSON secret.
            let input = format!(
                "{{\"token\":\"x?token=[REDACTED]\",\"password\":SECRET{space}MORE,\"status\":\"ok\"}}"
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\"status\":\"ok\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Bearer-marked value followed by a bare JSON secret.
            let input = format!(
                "{{\"token\":\"x Bearer [REDACTED]\",\"password\":SECRET{space}MORE,\"status\":\"ok\"}}"
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\"status\":\"ok\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Standalone bare JSON secret.
            let input = format!("{{\"verification_code\":SECRET{space}MORE,\"status\":\"ok\"}}");
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\"status\":\"ok\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Leading non-ASCII whitespace right after the colon.
            let input = format!("{{\"verification_code\":{space}SECRET,\"status\":\"ok\"}}");
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(
                output.contains("\"status\":\"ok\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Escaped JSON bare secret after a marked quoted value.
            let input = format!(
                "{{\"token\":\"x?token=[REDACTED]\",\"body\":\"{{\\\"password\\\":SECRET{space}MORE,\\\"status\\\":\\\"timeout\\\"}}\",\"detail\":\"retry\"}}"
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\\\"status\\\":\\\"timeout\\\""),
                "{input} lost status in {output}"
            );
            assert!(
                output.contains("\"detail\":\"retry\""),
                "{input} lost detail in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Escaped JSON bare secret standalone.
            let input = format!(
                "body: \"{{\\\"verification_code\\\":SECRET{space}MORE,\\\"status\\\":\\\"timeout\\\"}}\""
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET"), "{input} leaked in {output}");
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(
                output.contains("\\\"status\\\":\\\"timeout\\\""),
                "{input} lost status in {output}"
            );
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
    }

    #[test]
    fn glued_markers_and_non_ascii_whitespace_are_masked() {
        for input in [
            "{\"password\":[REDACTED]\u{00a0}MORE,\"status\":\"ok\"}",
            "{\"password\":\"[REDACTED]\"\u{00a0}MORE,\"status\":\"ok\"}",
            "{\"token\":\"x?token=[REDACTED]\",\"password\":'abc'\u{00a0}MORE,\"status\":\"ok\"}",
            "{\"token\":\"x Bearer [REDACTED]\",\"verification_code\":SECRET\u{00a0}MORE}TAILSECRET",
        ] {
            let output = SecretRedactor::redact(input);
            assert!(!output.contains("MORE"), "{input} leaked in {output}");
            assert!(!output.contains("abc"), "{input} leaked in {output}");
            assert!(!output.contains("TAILSECRET"), "{input} leaked in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");
        }
        let input = "{\"token\":\"x?token=[REDACTED]\",\"data\":{\"n\":123\x0c},\"status\":\"ok\"}";
        let output = SecretRedactor::redact(input);
        assert!(
            output.contains("\"data\":{\"n\":123\x0c}"),
            "{input} lost data in {output}"
        );
        assert!(
            output.contains("\"status\":\"ok\""),
            "{input} lost status in {output}"
        );
        assert_eq!(SecretRedactor::redact(&output), output, "{input}");
    }

    #[test]
    fn non_sensitive_json_fields_stay_intact() {
        for input in [
            "{\"code\":\"rate_limited\",\"detail\":\"retry\u{00a0}later\"}",
            "{\"detail\":\"retry\u{00a0}later\",\"code\":\"rate_limited\"}",
        ] {
            assert_eq!(SecretRedactor::redact(input), input);
        }
    }

    #[test]
    fn escaped_secret_ranges_survive_widened_bare_value() {
        for space in ["\u{00a0}", "\u{2003}", "\u{3000}"] {
            // Unclosed escaped token values whose key is swallowed by a bare
            // value across non-ASCII whitespace.
            for input in [
                format!(
                    "{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"[REDACTED],[REDACTED]"
                ),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"SECRET2,SECRET3"),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"[REDACTED],SECRET3"),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"SECRET2 SECRET3"),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":[REDACTED]SECRET2"),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"[REDACTED]SECRET2"),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":'SECRET2'"),
            ] {
                let output = SecretRedactor::redact(&input);
                assert!(!output.contains("SECRET"), "{input} leaked in {output}");
                assert!(
                    output.contains("[REDACTED]"),
                    "{input} lost marker in {output}"
                );
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }

            // Unclosed escaped value ended by a newline keeps the next line.
            let input = format!(
                "{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"SECRET2\n\\\"status\\\":\\\"ok\\\""
            );
            let output = SecretRedactor::redact(&input);
            assert!(!output.contains("SECRET2"), "{input} leaked in {output}");
            assert!(output.contains("ok"), "{input} lost next line in {output}");
            assert_eq!(SecretRedactor::redact(&output), output, "{input}");

            // Closed escaped value control, with and without a benign field.
            for (input, keeps_status) in [
                (
                    format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"SECRET2\\\"}}"),
                    false,
                ),
                (
                    format!(
                        "{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":\\\"SECRET2\\\",\\\"status\\\":\\\"ok\\\"}}"
                    ),
                    true,
                ),
            ] {
                let output = SecretRedactor::redact(&input);
                assert!(!output.contains("SECRET"), "{input} leaked in {output}");
                if keeps_status {
                    assert!(output.contains("ok"), "{input} lost status in {output}");
                }
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }

            // Escaped non-string container and single-quoted values swallowed
            // across non-ASCII whitespace.
            for input in [
                format!(
                    "{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":{{\\\"a\\\":\\\"SECRET2\\\"}}"
                ),
                format!("{{\"[REDACTED]\":[REDACTED]{space}\\\"token\\\":'SECRET2'"),
            ] {
                let output = SecretRedactor::redact(&input);
                assert!(!output.contains("SECRET"), "{input} leaked in {output}");
                assert_eq!(SecretRedactor::redact(&output), output, "{input}");
            }
        }
    }

    #[test]
    fn ascii_whitespace_still_ends_bare_values() {
        let ascii = "{\"password\":SECRET2 \"status\":\"ok\"}";
        let output = SecretRedactor::redact(ascii);
        assert!(!output.contains("SECRET2"), "{ascii} leaked in {output}");
        assert!(
            output.contains("\"status\":\"ok\""),
            "{ascii} lost status in {output}"
        );
        assert_eq!(SecretRedactor::redact(&output), output, "{ascii}");

        let nbsp = "{\"password\":SECRET2\u{00a0}\"status\":\"ok\"}";
        let output = SecretRedactor::redact(nbsp);
        assert!(!output.contains("SECRET2"), "{nbsp} leaked in {output}");
        assert!(
            !output.contains("\"status\":\"ok\""),
            "{nbsp} kept status across non-ASCII whitespace in {output}"
        );
        assert_eq!(SecretRedactor::redact(&output), output, "{nbsp}");
    }

    #[test]
    fn enclosing_range_only_moves_forward() {
        let quoted: Vec<_> = (0..5).map(|i| (i * 10..i * 10 + 5, i % 2 == 0)).collect();
        let mut next = 0;
        for (index, range) in quoted.iter().enumerate() {
            assert_eq!(
                enclosing_range(&quoted, &mut next, range.0.start + 2),
                Some(range)
            );
            assert_eq!(next, index);
            // The gap after a range belongs to no range.
            assert_eq!(enclosing_range(&quoted, &mut next, range.0.end + 2), None);
            assert_eq!(next, index + 1);
        }
        // A search that restarted at the first range would find this one.
        assert_eq!(enclosing_range(&quoted, &mut next, 12), None);
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;

    /// One secret-bearing template per `SecretRedactor::redact` rule, in the
    /// order the rules run. `{s}` is replaced by the generated secret.
    const SECRET_FORMS: [&str; 21] = [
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
        "x-api-key: x-api-key: {s}",
        "{\\\"url\\\":\\\"u?token=abc\\\",\\\"password\\\":\\\"two {s}\\\"}",
        "{\\\"token\\\":\\\"x-api-key: abc\\\",\\\\\\\"password\\\\\\\":\n\\\\\\\"{s}\\\\\\\"}",
        "{\\\"Authorization\\\":\\\"Basic {s}\\\"}",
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
        "\n",
        "\u{00a0}",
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
        "x-goog-api-key",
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

    /// Frozen copy of `redact` from before the leftover pass was added.
    fn rules_alone(text: &str) -> String {
        fn once(text: &str) -> String {
            let redacted = bearer_regex().replace_all(text, "${1}[REDACTED]");
            let redacted = cookie_header_regex().replace_all(&redacted, "${1}[REDACTED]");
            let redacted = query_secret_regex().replace_all(&redacted, "${1}[REDACTED]");
            let redacted = json_secret_regex().replace_all(&redacted, "${1}[REDACTED]\"");
            let redacted = secret_field_regex().replace_all(&redacted, "${1}[REDACTED]");
            let redacted = basic_auth_regex().replace_all(&redacted, "${1}[REDACTED]");
            let redacted = api_key_header_regex().replace_all(&redacted, "${1}[REDACTED]");
            api_key_regex()
                .replace_all(&redacted, "[REDACTED]")
                .to_string()
        }

        let mut redacted = text.to_string();
        for _ in 0..MAX_REDACT_PASSES {
            let next = once(&redacted);
            if next == redacted {
                break;
            }
            redacted = next;
        }
        let mut out = String::new();
        let mut rest = redacted.as_str();
        while let Some(captures) = escaped_json_secret_regex().captures(rest) {
            let (before, value) = rest.split_at(captures.get(0).unwrap().end());
            let depth = captures.get(1).unwrap().as_str().len();
            let (secret, after) = value.split_at(escaped_value_len(value, depth));
            out.push_str(before);
            if !secret.is_empty() {
                out.push_str("[REDACTED]");
            }
            rest = after;
        }
        out + rest
    }

    /// Chained and escaped shapes added to `VOCAB` for the comparison below.
    const CHAINED: &[&str] = &[
        "{a}",
        "{b}",
        "x-api-key: ",
        "\\\"",
        "\n",
        "password=",
        "secret=Authorization: Basic ",
        "\\\"password\\\":\\\"",
        "\\\"token\\\":\\\"",
        "\"password\":\"",
    ];

    /// Ordinary text: no piece or join of pieces forms a secret key.
    const ORDINARY: &[&str] = &[
        "Basic ",
        "Authorization: ",
        "plan",
        "seats",
        "Reset your ",
        "u?page=2",
        "HTTP 500",
        "\"",
        "\\",
        ":",
        " ",
        ",",
        "{",
        "}",
        "\n",
        "Cookie: ",
        "Bearer ",
        "sk-abcdefgh12",
        "=",
        "&",
    ];

    proptest! {
        /// Bug #1300: any sentinel hidden by the pre-fix sequential pipeline
        /// (`rules_alone`) must stay hidden after the leftover pass.
        #[test]
        fn redact_never_weakens_sequential_baseline(
            prefix in prop::collection::vec(prop::sample::select(VOCAB), 0..10),
            suffix in prop::collection::vec(prop::sample::select(VOCAB), 0..10),
        ) {
            const SENTINEL: &str = "ZQSECRET99";
            let input = format!("{}{SENTINEL}{}", prefix.concat(), suffix.concat());
            let old = rules_alone(&input);
            let new = SecretRedactor::redact(&input);
            if !old.contains(SENTINEL) {
                prop_assert!(
                    !new.contains(SENTINEL),
                    "weakened redaction on {input:?}: old={old:?}, new={new:?}"
                );
            }
            prop_assert_eq!(
                SecretRedactor::redact(&new),
                new,
                "not idempotent on {:?}",
                input
            );
        }

        #[test]
        fn leftover_pass_hides_at_least_what_the_rules_hide(
            tokens in prop::collection::vec(
                prop_oneof![prop::sample::select(VOCAB), prop::sample::select(CHAINED)],
                0..24,
            ),
            a in secret_strategy(),
            b in secret_strategy(),
        ) {
            let text = tokens.concat().replace("{a}", &a).replace("{b}", &b);
            let before = rules_alone(&text);
            let after = SecretRedactor::redact(&text);
            for secret in [&a, &b] {
                prop_assert!(
                    before.contains(secret.as_str()) || !after.contains(secret.as_str()),
                    "{text:?} -> {after:?}"
                );
            }
        }

        #[test]
        fn leftover_pass_leaves_text_without_a_secret_key_alone(
            tokens in prop::collection::vec(prop::sample::select(ORDINARY), 0..24),
        ) {
            let text = tokens.concat();
            // These words can spell an escaped Basic credential, which is one.
            prop_assume!(!escaped_basic_auth_regex().is_match(&text));
            prop_assert_eq!(SecretRedactor::redact(&text), rules_alone(&text));
        }

        /// Bug #1300 review: hiding one secret's leftovers must not delete
        /// equal words that belong to another part of the text.
        #[test]
        fn each_fragment_is_redacted_as_if_it_stood_alone(
            fragments in prop::collection::vec(prop::sample::select(FRAGMENTS), 1..6),
            separator in prop::sample::select(&["\n", ", ", " ", "; "][..]),
        ) {
            let join = |parts: Vec<&str>| parts.join(separator);
            let text = join(fragments.iter().map(|fragment| fragment.0).collect());
            let expected = join(fragments.iter().map(|fragment| fragment.1).collect());
            prop_assert_eq!(SecretRedactor::redact(&text), expected, "{}", text);
        }

        #[test]
        fn redact_is_idempotent_for_chained_secrets(
            tokens in prop::collection::vec(
                prop_oneof![prop::sample::select(VOCAB), prop::sample::select(CHAINED)],
                0..24,
            ),
        ) {
            let text = tokens.concat();
            let once = SecretRedactor::redact(&text);
            prop_assert_eq!(SecretRedactor::redact(&once), once.as_str(), "{}", text);
        }
    }

    /// Input and output of fragments that share short words.
    const FRAGMENTS: &[(&str, &str)] = &[
        ("password=x-api-key: a", "password=[REDACTED]"),
        ("password=x-api-key: the", "password=[REDACTED]"),
        ("secret=Authorization: Basic a", "secret=[REDACTED]"),
        ("password=hunter2 and more", "password=[REDACTED] and more"),
        (
            "secret=q the server words",
            "secret=[REDACTED] the server words",
        ),
        (
            r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"}"#,
            r#"{\"url\":\"u?token=[REDACTED] \"}"#,
        ),
        (
            r#"{"url":"u?token=abc","password":"two words"}"#,
            r#"{"url":"u?token=[REDACTED] "}"#,
        ),
        (
            r#"{"password":"two words"}"#,
            r#"{"password":"[REDACTED]"}"#,
        ),
        (r#"Bearer zzz words\""#, r#"Bearer [REDACTED] words\""#),
        ("the words and a", "the words and a"),
        ("x-api-key: abc abc", "x-api-key: [REDACTED] abc"),
        ("Basic plan", "Basic plan"),
    ];
}
