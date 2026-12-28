//! What a pasted cURL gives as cookies: its `Cookie` headers, or else its
//! `-b` / `--cookie` values, read the way curl reads them.

use codexbar_provider_kit::providers::curl_cookie_headers;

/// The cookies of `command` after a request URL, as the pasted cURL gives them.
fn cookies(command: &str) -> Vec<String> {
    curl_cookie_headers(&format!("curl 'https://example.test/api' {command}"))
}

#[test]
fn an_empty_cookie_header_turns_b_and_cookie_off() {
    for command in [
        "-H 'Cookie:' -b 'a=b'",
        "-H 'Cookie;' -b 'a=b'",
        "-H 'cookie;' --cookie 'a=b'",
        "-H='Cookie;' -b 'a=b'",
        "--header='Cookie;' -b 'a=b'",
    ] {
        assert_eq!(cookies(command), Vec::<String>::new(), "{command}");
    }
}

#[test]
fn other_empty_headers_and_malformed_flags_keep_b() {
    for command in ["-H 'X-Empty;' -b 'a=b'", "-H 'Cookie' -b 'a=b'"] {
        assert_eq!(cookies(command), vec!["a=b"], "{command}");
    }
}

#[test]
fn a_later_cookie_header_is_used_after_an_empty_one() {
    assert_eq!(
        cookies("-H 'Cookie;' -H 'Cookie: h=1' -b 'a=b'"),
        vec!["h=1"]
    );
}

#[test]
fn b_and_cookie_values_are_read() {
    assert_eq!(cookies("-b 'a=b'"), vec!["a=b"]);
    assert_eq!(cookies("--cookie 'a=b'"), vec!["a=b"]);
    assert_eq!(cookies("-b 'a=b' -b 'c=d'"), vec!["a=b; c=d"]);
}

#[test]
fn a_cookie_file_name_is_not_a_cookie() {
    assert_eq!(cookies("-b cookies.txt -b 'a=b'"), vec!["a=b"]);
}

#[test]
fn a_cookie_header_takes_precedence_over_b() {
    assert_eq!(cookies("-H 'Cookie: h=1' -b 'a=b'"), vec!["h=1"]);
    assert_eq!(
        cookies("--header 'Cookie: h=1' --cookie 'a=b'"),
        vec!["h=1"]
    );
}

#[test]
fn cookies_in_a_body_a_comment_or_a_later_command_are_ignored() {
    assert_eq!(cookies("--data-raw 'Cookie: z=9' -b 'a=b'"), vec!["a=b"]);
    assert_eq!(cookies("--data-raw '-b z=9' -b 'a=b'"), vec!["a=b"]);
    assert_eq!(cookies("-b 'a=b' # -b 'z=9'"), vec!["a=b"]);
    assert_eq!(
        cookies("-b 'a=b'; curl 'https://other.test' -b 'c=d'"),
        vec!["a=b"]
    );
    assert_eq!(
        cookies("-b 'a=b' && curl 'https://other.test' -b 'c=d'"),
        vec!["a=b"]
    );
}
