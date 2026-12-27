//! The words a pasted "Copy as cURL" capture gives: the first command only, with
//! its quotes, escapes and line continuations resolved as a shell does.

use codexbar_base::core::curl_arguments;

fn assert_words(cases: &[(&str, &[&str])]) {
    for (raw, expected) in cases {
        assert_eq!(curl_arguments(raw), *expected, "{raw}");
    }
}

#[test]
fn quotes_and_escapes_are_resolved() {
    assert_words(&[
        (r"curl 'a \x b'", &["curl", r"a \x b"]),
        (
            r#"curl "say \"hi\" \\ \x 'q'""#,
            &["curl", r#"say "hi" \ \x 'q'"#],
        ),
        (r"curl $'it\'s \u0021\n\x41'", &["curl", "it's !\nA"]),
        (r"curl a\ b c", &["curl", "a b", "c"]),
        (r#"curl x'y'"z""#, &["curl", "xyz"]),
        ("curl '' b", &["curl", "", "b"]),
        (
            "curl -H'accept: x' --header='accept: y'",
            &["curl", "-Haccept: x", "--header=accept: y"],
        ),
        (
            r#"curl --data-raw "text -H 'Cookie: x=y'" -b 'a=b'"#,
            &["curl", "--data-raw", "text -H 'Cookie: x=y'", "-b", "a=b"],
        ),
    ]);
}

#[test]
fn a_backslash_before_a_line_end_continues_the_command() {
    let words: &[&str] = &[
        "curl",
        "https://t3.chat/api",
        "-H",
        "accept: x",
        "-b",
        "a=b",
    ];
    // The last one lost its line ends in a one-line text field.
    for line_end in ["\\\n", "\\\r\n", "\\"] {
        let raw =
            format!("curl 'https://t3.chat/api' {line_end}  -H 'accept: x' {line_end}  -b 'a=b'");
        assert_words(&[(&raw, words)]);
    }
}

#[test]
fn the_first_command_ends_as_in_a_shell() {
    for end in ["\n", "\r\n", " ; ", ";", " | ", "|", " & ", "&", " && "] {
        let raw = format!("curl 'https://t3.chat' -H 'accept: x'{end}curl -b 'a=b'");
        assert_words(&[(&raw, &["curl", "https://t3.chat", "-H", "accept: x"])]);
    }
    assert_words(&[
        ("curl 'a;b|c&d\ne' f", &["curl", "a;b|c&d\ne", "f"]),
        ("curl \"a;b|c&d\ne\" f", &["curl", "a;b|c&d\ne", "f"]),
        ("curl $'a;b|c&d' f", &["curl", "a;b|c&d", "f"]),
    ]);
}

#[test]
fn a_comment_starts_only_at_a_word_start() {
    assert_words(&[
        ("curl x -b 'a=b' # -b 'c=d'", &["curl", "x", "-b", "a=b"]),
        ("curl x # it's\n -b 'a=b'", &["curl", "x"]),
        ("curl x \\\n# -b 'c=d'\n -b 'a=b'", &["curl", "x"]),
        ("curl x -b # -b 'c=d'", &["curl", "x", "-b"]),
        (
            "curl https://t3.chat/#x -b c=d#e -H '# y'",
            &["curl", "https://t3.chat/#x", "-b", "c=d#e", "-H", "# y"],
        ),
    ]);
}

#[test]
fn a_windows_capture_gives_the_plain_words() {
    let capture = concat!(
        "curl ^\"https://t3.chat/api?x=1^&y=2^\" ^\n",
        "  -H ^\"accept: x^\" ^\n",
        "  -b ^\"a=^%^7Bd^%^7D; e=^\\^\"f^\\^\"; g=h^^i^\" ^\n",
        "  --compressed",
    );
    let words: &[&str] = &[
        "curl",
        "https://t3.chat/api?x=1&y=2",
        "-H",
        "accept: x",
        "-b",
        "a=%7Bd%7D; e=\"f\"; g=h^i",
        "--compressed",
    ];
    assert_words(&[(capture, words), (&capture.replace('\n', "\r\n"), words)]);
}

#[test]
fn carets_in_other_captures_are_kept() {
    assert_words(&[
        (
            "curl 'https://t3.chat' -b 'a=^\"b^\"' c^d",
            &["curl", "https://t3.chat", "-b", "a=^\"b^\"", "c^d"],
        ),
        (
            "curl https://t3.chat -b 'a=^\"b^\"'",
            &["curl", "https://t3.chat", "-b", "a=^\"b^\""],
        ),
    ]);
}

#[test]
fn header_lines_without_a_curl_are_all_read() {
    assert_words(&[(
        "-H 'accept: x'\n-H 'Cookie: a=b'",
        &["-H", "accept: x", "-H", "Cookie: a=b"],
    )]);
}

#[test]
fn an_unterminated_quote_drops_only_the_unfinished_word() {
    for quote in ["'", "\"", "$'"] {
        for (rest, expected) in [
            // At the end, in the middle, and directly after an option.
            (format!("-b {quote}"), &["curl", "x", "-b"][..]),
            (format!("-b {quote}a=b"), &["curl", "x", "-b"][..]),
            (format!("-b {quote}a=b -H y\nz"), &["curl", "x", "-b"][..]),
            (format!("-b{quote}a=b"), &["curl", "x"][..]),
        ] {
            assert_words(&[(&format!("curl x {rest}"), expected)]);
        }
    }
    for cut_escape in [
        r#"curl x "a\"#,
        r"curl x $'a\",
        r"curl x $'a\u00",
        r"curl x $'a\x",
    ] {
        assert_words(&[(cut_escape, &["curl", "x"])]);
    }
}
