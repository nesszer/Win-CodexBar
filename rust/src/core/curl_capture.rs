//! Shared parsing for DevTools "Copy as cURL" captures pasted into manual-auth
//! provider settings. Ported from upstream `CurlCaptureParser` (v0.46.0).

use regex_lite::Regex;
use reqwest::Url;
use std::collections::HashMap;
use std::iter::Peekable;
use std::str::Chars;
use std::sync::OnceLock;

/// Extracts the request URL from the standard DevTools "Copy as cURL" shape,
/// where the URL is the first argument after `curl`.
///
/// Returns `None` for malformed captures or option-first forms
/// (e.g. `curl --location 'https://…'`).
pub fn request_url(raw: &str) -> Option<String> {
    // (?s)(?:^|\s)curl\s+(?:\$'…'|'…'|"…"|bare)
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r#"(?s)(?:^|\s)curl(?:\.exe)?\s+(?:\$'((?:\\.|[^'])*)'|'([^']*)'|"((?:\\.|[^"])*)"|([^\s\\]+))"#,
        )
        .expect("curl url regex")
    });
    let caps = re.captures(raw)?;
    let value = if let Some(m) = caps.get(1) {
        unescape_shell_segment(m.as_str(), true)
    } else if let Some(m) = caps.get(2) {
        m.as_str().to_string()
    } else if let Some(m) = caps.get(3) {
        unescape_shell_segment(m.as_str(), false)
    } else {
        let m = caps.get(4)?;
        unescape_shell_segment(m.as_str(), false)
    };
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    // Minimal URL sanity: scheme + host present.
    let parsed = Url::parse(value).ok()?;
    if parsed.scheme().is_empty() || parsed.host_str().is_none() {
        return None;
    }
    Some(value.to_string())
}

/// Splits a raw cURL capture into the raw `-H "Name: Value"` / `--header '…'`
/// header field strings it contains, unescaping shell quoting (including
/// ANSI-C `$'...'` strings).
pub fn header_fields(raw: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        // regex_lite has no lookaround; allow space, `=`, or glued quote (`-H'…'`).
        Regex::new(
            r#"(?s)(?:^|\s)(?:-H|--header)(?:\s*=\s*|\s+)?(?:\$'((?:\\.|[^'])*)'|'([^']*)'|"((?:\\.|[^"])*)"|(\S+))"#,
        )
        .expect("curl header regex")
    });
    let mut fields = Vec::new();
    for caps in re.captures_iter(raw) {
        if let Some(m) = caps.get(1) {
            fields.push(unescape_shell_segment(m.as_str(), true));
        } else if let Some(m) = caps.get(2) {
            fields.push(m.as_str().to_string());
        } else if let Some(m) = caps.get(3) {
            fields.push(unescape_shell_segment(m.as_str(), false));
        } else if let Some(m) = caps.get(4) {
            fields.push(unescape_shell_segment(m.as_str(), false));
        }
    }
    fields
}

/// Returns the value of the first header field whose name matches `name`
/// (case-insensitive).
pub fn header_value(name: &str, fields: &[String]) -> Option<String> {
    for field in fields {
        let (raw_name, value) = split_header_field(field)?;
        if raw_name.eq_ignore_ascii_case(name) && !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

/// Builds a `[canonicalHeaderName: value]` map from `fields`, keeping only
/// headers whose lowercased name appears in `allowlist` (mapping lowercase
/// name → canonical HTTP header name).
pub fn forwarded_headers(
    fields: &[String],
    allowlist: &HashMap<&str, &str>,
) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    for field in fields {
        let Some((raw_name, value)) = split_header_field(field) else {
            continue;
        };
        if raw_name.is_empty() || value.is_empty() {
            continue;
        }
        let key = raw_name.to_ascii_lowercase();
        if let Some(&canonical) = allowlist.get(key.as_str()) {
            headers.insert(canonical.to_string(), value.to_string());
        }
    }
    headers
}

/// Convenience: allowlist as a slice of `(lowercase, Canonical)` pairs.
pub fn forwarded_headers_from_pairs(
    fields: &[String],
    allowlist: &[(&str, &str)],
) -> HashMap<String, String> {
    let map: HashMap<&str, &str> = allowlist.iter().copied().collect();
    forwarded_headers(fields, &map)
}

fn split_header_field(field: &str) -> Option<(&str, &str)> {
    let colon = field.find(':')?;
    let name = field[..colon].trim();
    let value = field[colon + 1..].trim();
    Some((name, value))
}

/// Unescape a shell-quoted segment. When `ansi` is true (ANSI-C `$'…'`),
/// `\n`/`\r`/`\t` expand; otherwise only backslash-escapes of the next char
/// (and line-continuation `\\\n`) are handled.
pub fn unescape_shell_segment(raw: &str, ansi: bool) -> String {
    let mut output = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        let Some(next) = chars.next() else {
            break;
        };
        match next {
            'n' if ansi => output.push('\n'),
            'r' if ansi => output.push('\r'),
            't' if ansi => output.push('\t'),
            '\n' => {}
            other => output.push(other),
        }
    }
    output
}

/// True when `raw` looks like a DevTools cURL capture rather than a bare cookie header.
pub fn looks_like_curl_capture(raw: &str) -> bool {
    let Some((command, _)) = raw
        .trim_start()
        .split_once(|ch: char| ch.is_ascii_whitespace())
    else {
        return false;
    };
    command.eq_ignore_ascii_case("curl") || command.eq_ignore_ascii_case("curl.exe")
}

/// Long curl options that take a value.
const VALUE_OPTIONS: &[&str] = &[
    "abstract-unix-socket",
    "alt-svc",
    "aws-sigv4",
    "cacert",
    "capath",
    "cert",
    "cert-type",
    "ciphers",
    "config",
    "connect-timeout",
    "connect-to",
    "continue-at",
    "cookie",
    "cookie-jar",
    "create-file-mode",
    "crlfile",
    "curves",
    "data",
    "data-ascii",
    "data-binary",
    "data-raw",
    "data-urlencode",
    "delegation",
    "dns-interface",
    "dns-ipv4-addr",
    "dns-ipv6-addr",
    "dns-servers",
    "doh-url",
    "dump-header",
    "ech",
    "egd-file",
    "engine",
    "etag-compare",
    "etag-save",
    "expect100-timeout",
    "form",
    "form-string",
    "ftp-account",
    "ftp-alternative-to-user",
    "ftp-method",
    "ftp-port",
    "ftp-ssl-ccc-mode",
    "happy-eyeballs-timeout-ms",
    "haproxy-clientip",
    "header",
    "hostpubmd5",
    "hostpubsha256",
    "hsts",
    "httpsig-algo",
    "httpsig-headers",
    "httpsig-key",
    "httpsig-keyid",
    "interface",
    "ip-tos",
    "ipfs-gateway",
    "json",
    "keepalive-cnt",
    "keepalive-time",
    "key",
    "key-type",
    "knownhosts",
    "krb",
    "krb4",
    "libcurl",
    "limit-rate",
    "local-port",
    "login-options",
    "mail-auth",
    "mail-from",
    "mail-rcpt",
    "max-filesize",
    "max-redirs",
    "max-time",
    "netrc-file",
    "noproxy",
    "oauth2-bearer",
    "output",
    "output-dir",
    "parallel-max",
    "parallel-max-host",
    "pass",
    "pinnedpubkey",
    "preproxy",
    "proto",
    "proto-default",
    "proto-redir",
    "proxy",
    "proxy-cacert",
    "proxy-capath",
    "proxy-cert",
    "proxy-cert-type",
    "proxy-ciphers",
    "proxy-crlfile",
    "proxy-header",
    "proxy-key",
    "proxy-key-type",
    "proxy-pass",
    "proxy-pinnedpubkey",
    "proxy-service-name",
    "proxy-tls13-ciphers",
    "proxy-tlsauthtype",
    "proxy-tlspassword",
    "proxy-tlsuser",
    "proxy-user",
    "proxy1.0",
    "pubkey",
    "quote",
    "random-file",
    "range",
    "rate",
    "referer",
    "request",
    "request-target",
    "resolve",
    "retry",
    "retry-delay",
    "retry-max-time",
    "sasl-authzid",
    "service-name",
    "sigalgs",
    "socks4",
    "socks4a",
    "socks5",
    "socks5-gssapi-service",
    "socks5-hostname",
    "speed-limit",
    "speed-time",
    "ssl-sessions",
    "stderr",
    "telnet-option",
    "tftp-blksize",
    "time-cond",
    "tls-max",
    "tls13-ciphers",
    "tlsauthtype",
    "tlspassword",
    "tlsuser",
    "trace",
    "trace-ascii",
    "trace-config",
    "unix-socket",
    "upload-file",
    "upload-flags",
    "url",
    "url-query",
    "user",
    "user-agent",
    "variable",
    "vlan-priority",
    "write-out",
];

/// Short curl options that take a value.
const VALUE_LETTERS: &str = "AbcCdDeEFHKmoPQrtTuUwxXyYz";

/// Returns the shell words of the pasted cURL's first command, `curl` included.
///
/// Text that is not a cURL capture is header text without a command, so all of
/// it is read. This covers what DevTools writes, not a whole shell. A word whose
/// quote never closes is dropped, because the paste was cut off.
pub fn curl_arguments(raw: &str) -> Vec<String> {
    let is_capture = looks_like_curl_capture(raw);
    let mut text = raw.trim().replace("\r\n", "\n");
    let is_cmd = is_capture && is_cmd_capture(&text);
    if is_cmd {
        text = unescape_cmd_carets(&text);
    }

    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let quoted = match ch {
            '\'' => read_single_quoted(&mut chars),
            '"' => read_double_quoted(&mut chars, is_cmd),
            '$' if chars.next_if_eq(&'\'').is_some() => read_ansi_quoted(&mut chars),
            '\\' => {
                match chars.next() {
                    None | Some('\n') => {}
                    // The settings field takes one line, so a pasted line
                    // continuation can arrive as backslash and space.
                    Some(' ') if word.is_none() => {}
                    Some(escaped) => word.get_or_insert_default().push(escaped),
                }
                continue;
            }
            '#' if word.is_none() => {
                while chars.next_if(|next| *next != '\n').is_some() {}
                continue;
            }
            '\n' if is_capture => break,
            // In a Windows capture the caret pass has already ended the command.
            ';' | '|' | '&' if is_capture && !is_cmd => break,
            _ if ch.is_ascii_whitespace() => {
                words.extend(word.take());
                continue;
            }
            _ => {
                word.get_or_insert_default().push(ch);
                continue;
            }
        };
        let Some(quoted) = quoted else {
            return words;
        };
        word.get_or_insert_default().push_str(&quoted);
    }
    words.extend(word);
    words
}

/// Returns the values of one curl option in `args`, in order. The value of any
/// other option is never read as an option itself.
pub fn curl_option_values(args: &[String], short: char, long: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (is_wanted, value) = if let Some(option) = arg.strip_prefix("--") {
            if option.is_empty() {
                break;
            }
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (option, None),
            };
            if name != long && !VALUE_OPTIONS.contains(&name) {
                continue;
            }
            (name == long, value)
        } else if let Some(letters) = arg.strip_prefix('-') {
            let Some((index, letter)) = letters
                .char_indices()
                .find(|(_, letter)| VALUE_LETTERS.contains(*letter))
            else {
                continue;
            };
            let value = &letters[index + letter.len_utf8()..];
            (letter == short, (!value.is_empty()).then_some(value))
        } else {
            continue;
        };
        let value = value.or_else(|| args.next().map(String::as_str));
        if is_wanted {
            values.extend(value.map(str::to_string));
        }
    }
    values
}

/// Reads to the closing `'`; `None` when it is missing.
fn read_single_quoted(chars: &mut Peekable<Chars>) -> Option<String> {
    let mut output = String::new();
    loop {
        match chars.next()? {
            '\'' => return Some(output),
            ch => output.push(ch),
        }
    }
}

/// Reads to the closing `"`; `None` when it is missing. In a Windows
/// capture, `""` is one quote.
fn read_double_quoted(chars: &mut Peekable<Chars>, is_cmd: bool) -> Option<String> {
    let mut output = String::new();
    loop {
        match chars.next()? {
            '"' if is_cmd && chars.next_if_eq(&'"').is_some() => output.push('"'),
            '"' => return Some(output),
            '\\' => match chars.next()? {
                '\n' => {}
                escaped @ ('"' | '\\' | '$' | '`') => output.push(escaped),
                other => output.extend(['\\', other]),
            },
            ch => output.push(ch),
        }
    }
}

/// Reads the rest of a `$'...'` string; `None` when its end is missing.
fn read_ansi_quoted(chars: &mut Peekable<Chars>) -> Option<String> {
    // Bytes, because `\xc3\xa9` is one character.
    let mut output = Vec::new();
    loop {
        match chars.next()? {
            '\'' => return Some(String::from_utf8_lossy(&output).into_owned()),
            '\\' => read_ansi_escape(chars, &mut output)?,
            ch => push_char(&mut output, ch),
        }
    }
}

fn read_ansi_escape(chars: &mut Peekable<Chars>, output: &mut Vec<u8>) -> Option<()> {
    if let Some(value) = read_digits(chars, 8, 3) {
        output.extend(u8::try_from(value & 0xff));
        return Some(());
    }
    let escape = chars.next()?;
    let byte = match escape {
        'a' => 0x07,
        'b' => 0x08,
        'e' | 'E' => 0x1b,
        'f' => 0x0c,
        'n' => b'\n',
        'r' => b'\r',
        't' => b'\t',
        'v' => 0x0b,
        '\\' => b'\\',
        '\'' => b'\'',
        '"' => b'"',
        '?' => b'?',
        _ => {
            let max_digits = match escape {
                'x' => 2,
                'u' => 4,
                'U' => 8,
                _ => 0,
            };
            match read_digits(chars, 16, max_digits) {
                Some(value) if escape == 'x' => output.extend(u8::try_from(value)),
                Some(value) => push_char(
                    output,
                    char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER),
                ),
                None => {
                    output.push(b'\\');
                    push_char(output, escape);
                }
            }
            return Some(());
        }
    };
    output.push(byte);
    Some(())
}

/// Reads up to `max` digits; `None` when there is not even one.
fn read_digits(chars: &mut Peekable<Chars>, radix: u32, max: usize) -> Option<u32> {
    let mut value = None;
    for _ in 0..max {
        let Some(digit) = chars.peek().and_then(|ch| ch.to_digit(radix)) else {
            break;
        };
        chars.next();
        value = Some(value.unwrap_or(0) * radix + digit);
    }
    value
}

fn push_char(output: &mut Vec<u8>, ch: char) {
    output.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
}

/// Whether the capture was copied for the Windows Command Prompt. It quotes with
/// `^"`; older ones use plain quotes and end their lines with a caret.
fn is_cmd_capture(text: &str) -> bool {
    match text.find(['"', '\'']) {
        Some(quote) if text[quote..].starts_with('\'') => false,
        Some(quote) if text[..quote].ends_with('^') => true,
        _ => text.contains(" ^\n"),
    }
}

/// Resolves carets as cmd does and stops at an unescaped `&` or `|`, which end
/// its command. Inside plain quotes all of them are ordinary, and an escaped
/// quote doesn't open or close such a part. Older captures write a quote
/// inside a plain-quoted value as `^\^"`.
fn unescape_cmd_carets(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut in_quotes = false;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '^'
            && in_quotes
            && let Some(rest) = chars.as_str().strip_prefix("\\^\"")
        {
            output.push_str("\\\"");
            chars = rest.chars();
            continue;
        }
        if ch == '^' && !in_quotes {
            output.extend(chars.next().filter(|escaped| *escaped != '\n'));
            continue;
        }
        if matches!(ch, '&' | '|') && !in_quotes {
            break;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        }
        output.push(ch);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_request_url_from_standard_devtools_capture() {
        let curl = "curl 'https://example.com/api/usage' -H 'Authorization: Bearer fake-token'";
        assert_eq!(
            request_url(curl).as_deref(),
            Some("https://example.com/api/usage")
        );
    }

    #[test]
    fn extracts_request_url_from_double_quoted_and_bare_captures() {
        assert_eq!(
            request_url("curl \"https://example.com/double\"")
                .as_deref()
                .and_then(|u| Url::parse(u).ok())
                .map(|u| u.path().to_string())
                .as_deref(),
            Some("/double")
        );
        assert_eq!(
            request_url("curl https://example.com/bare")
                .as_deref()
                .and_then(|u| Url::parse(u).ok())
                .map(|u| u.path().to_string())
                .as_deref(),
            Some("/bare")
        );
    }

    #[test]
    fn request_url_returns_none_for_option_first_or_malformed() {
        assert_eq!(request_url("curl --location 'https://example.com'"), None);
        assert_eq!(request_url("not-curl 'https://example.com'"), None);
    }

    #[test]
    fn extracts_header_fields_from_double_quoted_headers() {
        let curl = r#"curl 'https://example.com' --header "Authorization: Bearer fake-token" --header "Cookie: session=abc""#;
        let fields = header_fields(curl);
        assert!(
            fields
                .iter()
                .any(|f| f == "Authorization: Bearer fake-token")
        );
        assert!(fields.iter().any(|f| f == "Cookie: session=abc"));
    }

    #[test]
    fn extracts_header_fields_from_single_quoted_h_flags() {
        let curl = "curl 'https://example.com' -H 'Authorization: Bearer fake-token'";
        assert_eq!(
            header_fields(curl),
            vec!["Authorization: Bearer fake-token"]
        );
    }

    #[test]
    fn header_value_lookup_is_case_insensitive() {
        let fields = vec!["AUTHORIZATION: Bearer fake-token".to_string()];
        assert_eq!(
            header_value("authorization", &fields).as_deref(),
            Some("Bearer fake-token")
        );
    }

    #[test]
    fn header_value_lookup_returns_none_for_missing() {
        let fields = vec!["Cookie: session=abc".to_string()];
        assert_eq!(header_value("Authorization", &fields), None);
    }

    #[test]
    fn forwarded_headers_respects_allowlist() {
        let fields = vec![
            "Authorization: Bearer fake-token".to_string(),
            "Cookie: session=abc".to_string(),
            "X-Not-Allowed: nope".to_string(),
        ];
        let headers = forwarded_headers_from_pairs(
            &fields,
            &[("authorization", "Authorization"), ("cookie", "Cookie")],
        );
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer fake-token")
        );
        assert_eq!(
            headers.get("Cookie").map(String::as_str),
            Some("session=abc")
        );
        assert!(!headers.contains_key("X-Not-Allowed"));
    }

    #[test]
    fn unescapes_ansi_c_quoted_segments() {
        assert_eq!(unescape_shell_segment(r"a\nb\tc", true), "a\nb\tc");
        assert_eq!(
            unescape_shell_segment(r#"say \"hi\""#, false),
            r#"say "hi""#
        );
    }

    fn assert_words(cases: &[(&str, &[&str])]) {
        for (raw, expected) in cases {
            assert_eq!(curl_arguments(raw), *expected, "{raw}");
        }
    }

    #[test]
    fn curl_arguments_resolve_quotes_and_escapes() {
        assert_words(&[
            (r"curl 'a \n b'", &["curl", r"a \n b"]),
            (
                r#"curl "\" \\ \$ \` \n 'q' # x""#,
                &["curl", r#"" \ $ ` \n 'q' # x"#],
            ),
            ("curl \"a\\\nb\"", &["curl", "ab"]),
            (
                r#"curl $'\a\b\e\E\f\n\r\t\v\\\'\"\?'"#,
                &["curl", "\x07\x08\x1b\x1b\x0c\n\r\t\x0b\\'\"?"],
            ),
            (
                r"curl $'\x41\x9z \101\60 \u0021\u21z \U0001F600 \xc3\xa9é'",
                &["curl", "A\tz A0 !!z \u{1F600} éé"],
            ),
            (r"curl $'\q \xg \ud800'", &["curl", "\\q \\xg \u{FFFD}"]),
            (r"curl a\ b\'\#\; $x c\", &["curl", "a b'#;", "$x", "c"]),
            (r#"curl a'b'"c"$'\x64'e"#, &["curl", "abcde"]),
            (r#"curl '' "" $'' a"#, &["curl", "", "", "", "a"]),
        ]);
    }

    #[test]
    fn curl_arguments_read_one_command() {
        let whole: &[&str] = &["curl", "x", "-b", "a=b"];
        let first: &[&str] = &["curl", "x"];
        assert_words(&[
            ("curl x \\\n  -b \\\n a=b", whole),
            ("curl x \\\r\n  -b \\\r\n a=b", whole),
            ("curl x \\  -b \\  a=b", whole),
            ("curl.exe x", &["curl.exe", "x"]),
            ("curl x -b a=b # -b 'c=d", whole),
            ("curl x # it's\n-b a=b", first),
            ("curl x \\\n# y\n-b a=b", first),
            ("curl x#y '#z'", &["curl", "x#y", "#z"]),
            ("curl x\n-b a=b", first),
            ("curl x\r\n-b a=b", first),
            ("curl x; curl -b a=b", first),
            ("curl x | curl -b a=b", first),
            ("curl x& curl -b a=b", first),
            (
                "curl ';|&\n' \";|&\n\" $';|&\n'",
                &["curl", ";|&\n", ";|&\n", ";|&\n"],
            ),
            (
                "-H 'accept: x'\r\n-H 'Cookie: a=b' a;b|c&d",
                &["-H", "accept: x", "-H", "Cookie: a=b", "a;b|c&d"],
            ),
            ("", &[]),
        ]);
    }

    #[test]
    fn curl_arguments_read_windows_captures() {
        let current = concat!(
            "curl ^\"https://example.com/?x=1^&y=2^\" ^\n",
            "  -b ^\"a=^%^7Bb^%^7D; c=^\\^\"d^\\^\"; e=f^^g^\" ^\n",
            "  --data-raw ^\"h^\n\ni^\"",
        );
        let older = concat!(
            "curl \"https://example.com/?x=1&y=2\" ^\n",
            "  -b \"a=^b; c=\\\"d\\\"\" ^\n",
            "  --compressed",
        );
        let current_inner_quotes = concat!(
            "curl --url ^\"https://example.com/^\" ^\n",
            "  -H ^\"x-client-context: {^\"^\"v^\"^\":1}^\" ^\n",
            "  -b ^\"a=^\"^\"b=^\"^\"; c=d^\" ^\n",
            "  --data-raw ^\"^\" ^\n",
            "  --compressed",
        );
        let older_inner_quotes = concat!(
            "curl \"https://example.com/?x=1\" ^\n",
            "  -H \"sec-ch-ua: ^\\^\"Chromium^\\^\";v=^\\^\"112^\\^\"\" ^\n",
            "  -H \"cookie: a=b; c=d\" ^\n",
            "  --compressed",
        );
        let cases: [(&str, &[&str]); 4] = [
            (
                current_inner_quotes,
                &[
                    "curl",
                    "--url",
                    "https://example.com/",
                    "-H",
                    "x-client-context: {\"v\":1}",
                    "-b",
                    "a=\"b=\"; c=d",
                    "--data-raw",
                    "",
                    "--compressed",
                ],
            ),
            (
                older_inner_quotes,
                &[
                    "curl",
                    "https://example.com/?x=1",
                    "-H",
                    "sec-ch-ua: \"Chromium\";v=\"112\"",
                    "-H",
                    "cookie: a=b; c=d",
                    "--compressed",
                ],
            ),
            (
                current,
                &[
                    "curl",
                    "https://example.com/?x=1&y=2",
                    "-b",
                    "a=%7Bb%7D; c=\"d\"; e=f^g",
                    "--data-raw",
                    "h\ni",
                ],
            ),
            (
                older,
                &[
                    "curl",
                    "https://example.com/?x=1&y=2",
                    "-b",
                    "a=^b; c=\"d\"",
                    "--compressed",
                ],
            ),
        ];
        for (capture, words) in cases {
            assert_words(&[(capture, words), (&capture.replace('\n', "\r\n"), words)]);
        }
        assert_words(&[
            (
                "curl 'x' -b 'a=^\"b^\"' c^d",
                &["curl", "x", "-b", "a=^\"b^\"", "c^d"],
            ),
            (
                "curl x -b \"a=^b\" c^d",
                &["curl", "x", "-b", "a=^b", "c^d"],
            ),
            ("curl x -b \"a=\"\"b\"", &["curl", "x", "-b", "a=b"]),
        ]);
    }

    #[test]
    fn a_windows_command_ends_only_at_an_unescaped_separator() {
        let url = "https://example.com/";
        for (rest, expected) in [
            ("-b a=b^&c=d^|e;f", &["-b", "a=b&c=d|e;f"][..]),
            ("-b \"a=b&c|d\"", &["-b", "a=b&c|d"]),
            ("-b a=b& curl -b c=d", &["-b", "a=b"]),
            ("-b a=b | curl -b c=d", &["-b", "a=b"]),
            ("-b a=b\ncurl -b c=d", &["-b", "a=b"]),
        ] {
            let raw = format!("curl ^\"{url}^\" {rest}");
            let words = [&["curl", url], expected].concat();
            assert_words(&[(&raw, &words)]);
        }
    }

    #[test]
    fn a_capture_may_have_any_whitespace_after_the_command() {
        for raw in ["curl\tx", " cURL x", "curl.exe\t x", "curl\nx"] {
            assert!(looks_like_curl_capture(raw), "{raw:?}");
        }
        for raw in ["curl", "curly x", "curl=a b", "Cookie: curl x", "é"] {
            assert!(!looks_like_curl_capture(raw), "{raw:?}");
        }
        assert_words(&[("curl\tx ; curl -b a=b", &["curl", "x"])]);
    }

    #[test]
    fn the_value_of_a_rare_option_is_not_an_option() {
        for option in ["proxy-pass", "dns-interface", "tlsuser", "mail-from"] {
            let args = curl_arguments(&format!("curl x --{option} -b 'a=b'"));
            assert!(
                curl_option_values(&args, 'b', "cookie").is_empty(),
                "{option}"
            );
        }
    }

    #[test]
    fn curl_arguments_drop_a_word_that_was_cut_off() {
        for quote in ["'", "\"", "$'"] {
            for (rest, expected) in [
                ("QUOTE", &["curl", "x"][..]),
                ("-b QUOTEa=b -H y\nz", &["curl", "x", "-b"]),
                ("-b'a'QUOTEb", &["curl", "x"]),
                ("QUOTEa\\", &["curl", "x"]),
            ] {
                let raw = format!("curl x {}", rest.replace("QUOTE", quote));
                assert_words(&[(&raw, expected)]);
            }
        }
        assert_words(&[(r"curl x $'\u00", &["curl", "x"])]);
    }

    #[test]
    fn curl_option_values_read_every_form() {
        let values = |raw: &str| {
            let args = curl_arguments(raw);
            (
                curl_option_values(&args, 'H', "header"),
                curl_option_values(&args, 'b', "cookie"),
            )
        };
        for (options, headers, cookies) in [
            ("-H v", &["v"][..], &[][..]),
            ("-Hv", &["v"], &[]),
            ("--header v", &["v"], &[]),
            ("--header=v", &["v"], &[]),
            ("-b v", &[], &["v"]),
            ("-bv", &[], &["v"]),
            ("--cookie v", &[], &["v"]),
            ("--cookie=v", &[], &["v"]),
            ("-sSb v --compressed -b w=x", &[], &["v", "w=x"]),
            ("-H -b -b -H", &["-b"], &["-H"]),
            ("--cookie= -b", &[], &[""]),
            ("- -- -b v", &[], &[]),
        ] {
            let (found_headers, found_cookies) = values(&format!("curl x {options}"));
            assert_eq!(found_headers, headers, "{options}");
            assert_eq!(found_cookies, cookies, "{options}");
        }
        for option in [
            "--data-raw",
            "-d",
            "--data",
            "--data-binary",
            "-X",
            "-A",
            "-o",
            "-c",
            "-u",
            "--cookie-jar",
        ] {
            for value in ["-b", "-ba=b", "--cookie=a=b", "-HCookie:a=b", "--"] {
                let raw = format!("curl x {option} {value} -H v -b w");
                let expected = (vec!["v".to_string()], vec!["w".to_string()]);
                assert_eq!(values(&raw), expected, "{raw}");
            }
        }
    }
}
