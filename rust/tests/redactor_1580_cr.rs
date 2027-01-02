//! Regression tests for the #1580 review finding: widening a bare JSON secret
//! value across non-ASCII whitespace must still hide an unclosed escaped secret
//! value whose key the widened range removes.

use codexbar_base::core::SecretRedactor;
use codexbar_base::error_reporting::scrub_text;
use codexbar_base::logging::safe_error_message;

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

fn assert_no_secret(label: &str, input: &str, output: &str, secrets: &[&str]) {
    for secret in secrets {
        assert!(
            !output.contains(secret),
            "{label}: {input:?} leaked {secret:?} in {output:?}"
        );
    }
    assert!(
        output.contains("[REDACTED]"),
        "{label}: {input:?} produced no marker in {output:?}"
    );
    assert_idempotent(output);
}

#[test]
fn unclosed_escaped_token_after_nbsp_bare_value_is_fully_redacted() {
    let secrets = ["SECRET1", "SECRET2", "SECRET3"];
    for ws in ['\u{00a0}', '\u{2003}', '\u{3000}'] {
        for key in ["token", "password"] {
            let cases = [
                (
                    format!(r#"{{"{key}":SECRET1{ws}\"token\":\"SECRET2,SECRET3"#),
                    None,
                ),
                (
                    format!(r#"{{"{key}":SECRET1{ws}\"token\":\"[REDACTED],SECRET3"#),
                    None,
                ),
                (
                    format!(r#"{{"{key}":SECRET1{ws}\"token\":\"SECRET2 SECRET3"#),
                    None,
                ),
                (
                    format!(r#"{{"{key}":SECRET1{ws}\"token\":\"SECRET2,SECRET3"#) + "\nstatus=ok",
                    Some("\nstatus=ok"),
                ),
            ];
            for (input, expected_tail) in cases {
                for (label, output) in [
                    ("redact", SecretRedactor::redact(&input)),
                    ("safe_error_message", safe_error_message(&input)),
                    ("scrub_text", scrub_text(&input)),
                ] {
                    assert_no_secret(label, &input, &output, &secrets);
                    if let Some(tail) = expected_tail {
                        assert!(
                            output.contains(tail),
                            "{label}: {input:?} lost {tail:?} in {output:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn unclosed_escaped_token_after_glued_marker_or_single_quoted_value_is_redacted() {
    let secrets = ["SECRET1", "SECRET2", "SECRET3"];
    let ws = '\u{00a0}';
    let cases = [
        format!(r#"{{"token":[REDACTED]{ws}\"token\":\"SECRET2,SECRET3"#),
        format!(r#"{{"token":"[REDACTED]"{ws}\"token\":\"SECRET2,SECRET3"#),
        format!(r#"{{"token":'SECRET1'{ws}\"token\":\"SECRET2,SECRET3"#),
        format!(r#"{{"token":SECRET1{ws}\"token\":'SECRET2,SECRET3'"#),
        format!(r#"{{"token":SECRET1{ws}\"token\":[\"SECRET2\",\"SECRET3\"]}}"#),
    ];
    for input in cases {
        for (label, output) in [
            ("redact", SecretRedactor::redact(&input)),
            ("safe_error_message", safe_error_message(&input)),
        ] {
            assert_no_secret(label, &input, &output, &secrets);
        }
    }
}

#[test]
fn closed_escaped_token_control_after_nbsp_bare_value_is_redacted() {
    let secrets = ["SECRET1", "SECRET2", "SECRET3"];
    let ws = '\u{00a0}';
    let cases = [
        (
            format!(r#"{{"token":SECRET1{ws}\"token\":\"SECRET2,SECRET3\"}}"#),
            false,
        ),
        (
            format!(r#"{{"token":SECRET1{ws}\"token\":\"SECRET2,SECRET3\",\"status\":\"ok\"}}"#),
            true,
        ),
        (
            format!(
                r#"{{"password":SECRET1{ws}\"token\":\"[REDACTED],SECRET3\",\"status\":\"ok\"}}"#
            ),
            true,
        ),
    ];
    for (input, has_status) in cases {
        for (label, output) in [
            ("redact", SecretRedactor::redact(&input)),
            ("safe_error_message", safe_error_message(&input)),
            ("scrub_text", scrub_text(&input)),
        ] {
            assert_no_secret(label, &input, &output, &secrets);
            if has_status {
                assert!(
                    output.contains(r#"\"status\":\"ok\""#),
                    "{label}: {input:?} lost escaped status in {output:?}"
                );
            }
        }
    }
}

#[test]
fn ascii_whitespace_boundaries_and_existing_escaped_behaviors_stay_unchanged() {
    // Unicode whitespace must not be restored as a bare-value boundary.
    let input = "{\"token\":\"[REDACTED]\",\"password\":SECRET1\u{00a0}SECRET2,\"status\":\"ok\"}";
    for (label, output) in [
        ("redact", SecretRedactor::redact(input)),
        ("safe_error_message", safe_error_message(input)),
        ("scrub_text", scrub_text(input)),
    ] {
        assert!(
            !output.contains("SECRET1") && !output.contains("SECRET2"),
            "{label}: {input:?} leaked in {output:?}"
        );
        assert!(
            output.contains("\"status\":\"ok\""),
            "{label}: {input:?} lost status in {output:?}"
        );
        assert_idempotent(&output);
    }

    // ASCII space still terminates a bare value.
    let input = "{\"token\":SECRET1 ok,\"status\":\"ok\"}";
    for (label, output) in [
        ("redact", SecretRedactor::redact(input)),
        ("safe_error_message", safe_error_message(input)),
        ("scrub_text", scrub_text(input)),
    ] {
        assert!(
            !output.contains("SECRET1"),
            "{label}: {input:?} leaked in {output:?}"
        );
        assert!(
            output.contains("ok"),
            "{label}: {input:?} lost ok in {output:?}"
        );
        assert!(
            output.contains("\"status\":\"ok\""),
            "{label}: {input:?} lost status in {output:?}"
        );
        assert_idempotent(&output);
    }

    // Existing query-then-escaped-password behavior stays identical.
    assert_eq!(
        SecretRedactor::redact(r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"}"#),
        r#"{\"url\":\"u?token=[REDACTED] \"}"#
    );
    assert_eq!(
        safe_error_message(r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"}"#),
        r#"{\"url\":\"u?token=[REDACTED] \"}"#
    );
    assert_eq!(
        scrub_text(r#"{\"url\":\"u?token=abc\",\"password\":\"two words\"}"#),
        r#"{\"url\":\"u?token=[REDACTED] \"}"#
    );
    assert_eq!(
        SecretRedactor::redact(
            r#"{\"url\":\"u?token=abc\",\"password\":\"one two three\",\"code\":\"x y\"}"#
        ),
        r#"{\"url\":\"u?token=[REDACTED] \",\"code\":\"x y\"}"#
    );
    assert_eq!(
        safe_error_message(
            r#"{\"url\":\"u?token=abc\",\"password\":\"one two three\",\"code\":\"x y\"}"#
        ),
        r#"{\"url\":\"u?token=[REDACTED] \",\"code\":\"x y\"}"#
    );
    assert_eq!(
        scrub_text(r#"{\"url\":\"u?token=abc\",\"password\":\"one two three\",\"code\":\"x y\"}"#),
        r#"{\"url\":\"u?token=[REDACTED] \",\"code\":\"x y\"}"#
    );

    // Non-sensitive NBSP JSON fields stay unchanged.
    let input = "{\"code\":\"rate_limited\",\"detail\":\"retry\u{00a0}later\"}";
    assert_eq!(SecretRedactor::redact(input), input);
    assert_idempotent(input);
}
