//! Regression tests for #1579: non-ASCII whitespace inside a bare JSON secret
//! value must not truncate masking of the secret or leak its suffix.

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

#[test]
fn bare_json_secret_with_non_ascii_whitespace_after_marked_value() {
    for ws in [
        '\u{00a0}', '\u{1680}', '\u{2003}', '\u{202f}', '\u{2028}', '\u{3000}',
    ] {
        // (a) query token followed by bare JSON secret containing non-ASCII whitespace.
        let input = format!(
            "{{\"token\":\"x?token=[REDACTED]\",\"verification_code\":SECRET{ws}MORE,\"status\":\"ok\"}}"
        );
        let expected =
            "{\"token\":\"[REDACTED]\",\"verification_code\":[REDACTED],\"status\":\"ok\"}";
        assert_eq!(SecretRedactor::redact(&input), expected, "redact {ws:?}");
        assert_eq!(
            safe_error_message(&input),
            expected,
            "safe_error_message {ws:?}"
        );
        assert_eq!(scrub_text(&input), expected, "scrub_text {ws:?}");
        assert_idempotent(expected);

        // (b) Bearer marker followed by bare JSON secret containing non-ASCII whitespace.
        let input = format!(
            "{{\"token\":\"x Bearer [REDACTED]\",\"password\":SECRET{ws}MORE,\"status\":\"ok\"}}"
        );
        let output = SecretRedactor::redact(&input);
        for hidden in ["SECRET", "MORE", "x Bearer "] {
            assert!(
                !output.contains(hidden),
                "{input:?} leaked {hidden:?} in {output:?}"
            );
        }
        assert!(output.contains("\"status\":\"ok\""), "{output:?}");
        assert_idempotent(&output);
        let output = safe_error_message(&input);
        for hidden in ["SECRET", "MORE", "x Bearer "] {
            assert!(
                !output.contains(hidden),
                "{input:?} leaked {hidden:?} in {output:?}"
            );
        }
        assert!(output.contains("\"status\":\"ok\""), "{output:?}");
        assert_idempotent(&output);

        // (c) Existing marker followed by bare JSON secret containing non-ASCII whitespace.
        let input =
            format!("{{\"token\":\"[REDACTED]\",\"password\":SECRET{ws}MORE,\"status\":\"ok\"}}");
        let expected = "{\"token\":\"[REDACTED]\",\"password\":[REDACTED],\"status\":\"ok\"}";
        assert_eq!(SecretRedactor::redact(&input), expected, "redact {ws:?}");
        assert_eq!(
            safe_error_message(&input),
            expected,
            "safe_error_message {ws:?}"
        );
        assert_idempotent(expected);

        // (d) Leading non-ASCII whitespace before the bare secret.
        let input = format!(
            "{{\"token\":\"x?token=[REDACTED]\",\"password\":{ws}SECRET,\"status\":\"ok\"}}"
        );
        let output = SecretRedactor::redact(&input);
        assert!(!output.contains("SECRET"), "{input:?} leaked in {output:?}");
        assert!(output.contains("\"status\":\"ok\""), "{output:?}");
        assert_idempotent(&output);
        let output = safe_error_message(&input);
        assert!(!output.contains("SECRET"), "{input:?} leaked in {output:?}");
        assert!(output.contains("\"status\":\"ok\""), "{output:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn escaped_json_bare_secret_with_non_ascii_whitespace() {
    for ws in ['\u{00a0}', '\u{2003}', '\u{3000}'] {
        // (a) Escaped JSON bare secret after a marked quoted value.
        let input = format!(
            "{{\"token\":\"x?token=[REDACTED]\",\"body\":\"{{\\\"password\\\":SECRET{ws}MORE,\\\"status\\\":\\\"timeout\\\"}}\",\"detail\":\"retry\"}}"
        );
        let expected = "{\"token\":\"[REDACTED]\",\"body\":\"{\\\"password\\\":[REDACTED],\\\"status\\\":\\\"timeout\\\"}\",\"detail\":\"retry\"}";
        assert_eq!(SecretRedactor::redact(&input), expected, "redact {ws:?}");
        assert_eq!(
            safe_error_message(&input),
            expected,
            "safe_error_message {ws:?}"
        );
        assert_idempotent(expected);

        // (b) Standalone escaped JSON bare secret.
        let input = format!(
            "body: \"{{\\\"verification_code\\\":SECRET{ws}MORE,\\\"status\\\":\\\"timeout\\\"}}\""
        );
        let expected =
            "body: \"{\\\"verification_code\\\":[REDACTED],\\\"status\\\":\\\"timeout\\\"}\"";
        assert_eq!(SecretRedactor::redact(&input), expected, "redact {ws:?}");
        assert_eq!(
            safe_error_message(&input),
            expected,
            "safe_error_message {ws:?}"
        );
        assert_idempotent(expected);

        // (c) Leading non-ASCII whitespace inside the escaped bare secret.
        let input = format!(
            "{{\"token\":\"x?token=[REDACTED]\",\"body\":\"{{\\\"password\\\":{ws}SECRET,\\\"status\\\":\\\"timeout\\\"}}\",\"detail\":\"retry\"}}"
        );
        let output = SecretRedactor::redact(&input);
        assert!(!output.contains("SECRET"), "{input:?} leaked in {output:?}");
        assert!(
            output.contains("\\\"status\\\":\\\"timeout\\\""),
            "{output:?}"
        );
        assert!(output.contains("\"detail\":\"retry\""), "{output:?}");
        assert_idempotent(&output);
        let output = safe_error_message(&input);
        assert!(!output.contains("SECRET"), "{input:?} leaked in {output:?}");
        assert!(
            output.contains("\\\"status\\\":\\\"timeout\\\""),
            "{output:?}"
        );
        assert!(output.contains("\"detail\":\"retry\""), "{output:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn glued_marker_single_quoted_and_bearer_tail_with_nbsp() {
    // (a) Marker glued to a non-ASCII whitespace suffix.
    let input =
        "{\"token\":\"x?token=[REDACTED]\",\"password\":[REDACTED]\u{00a0}MORE,\"status\":\"ok\"}";
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("MORE"), "{input:?} leaked in {output:?}");
    assert!(
        !output.contains("x?token="),
        "{input:?} leaked in {output:?}"
    );
    assert_idempotent(&output);
    let output = safe_error_message(input);
    assert!(!output.contains("MORE"), "{input:?} leaked in {output:?}");
    assert!(
        !output.contains("x?token="),
        "{input:?} leaked in {output:?}"
    );
    assert_idempotent(&output);

    // (b) Standalone markers glued to a non-ASCII whitespace suffix.
    let bare_marker = "{\"password\":[REDACTED]\u{00a0}MORE,\"status\":\"ok\"}";
    for output in [
        SecretRedactor::redact(bare_marker),
        safe_error_message(bare_marker),
    ] {
        assert!(
            !output.contains("MORE"),
            "{bare_marker:?} leaked in {output:?}"
        );
        assert!(output.contains("\"status\":\"ok\""), "{output:?}");
        assert_idempotent(&output);
    }
    let quoted_marker = "{\"password\":\"[REDACTED]\"\u{00a0}MORE,\"status\":\"ok\"}";
    for output in [
        SecretRedactor::redact(quoted_marker),
        safe_error_message(quoted_marker),
    ] {
        assert!(
            !output.contains("MORE"),
            "{quoted_marker:?} leaked in {output:?}"
        );
        assert_idempotent(&output);
    }

    // (c) Single-quoted JSON secret glued to a non-ASCII whitespace suffix.
    let input =
        "{\"token\":\"x?token=[REDACTED]\",\"password\":'abc'\u{00a0}MORE,\"status\":\"ok\"}";
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("abc"), "{input:?} leaked in {output:?}");
    assert!(!output.contains("MORE"), "{input:?} leaked in {output:?}");
    assert!(output.contains("\"status\":\"ok\""), "{output:?}");
    assert_idempotent(&output);
    let output = safe_error_message(input);
    assert!(!output.contains("abc"), "{input:?} leaked in {output:?}");
    assert!(!output.contains("MORE"), "{input:?} leaked in {output:?}");
    assert!(output.contains("\"status\":\"ok\""), "{output:?}");
    assert_idempotent(&output);

    // (d) Bearer marker followed by NBSP bare JSON secret and malformed trailing text.
    let input =
        "{\"token\":\"x Bearer [REDACTED]\",\"verification_code\":SECRET\u{00a0}MORE}TAILSECRET";
    let output = SecretRedactor::redact(input);
    for hidden in ["SECRET", "MORE", "TAILSECRET"] {
        assert!(
            !output.contains(hidden),
            "{input:?} leaked {hidden:?} in {output:?}"
        );
    }
    assert_idempotent(&output);
    let output = safe_error_message(input);
    for hidden in ["SECRET", "MORE", "TAILSECRET"] {
        assert!(
            !output.contains(hidden),
            "{input:?} leaked {hidden:?} in {output:?}"
        );
    }
    assert_idempotent(&output);
}

#[test]
fn baseline_ascii_whitespace_and_non_sensitive_json_fields_stay_intact() {
    // (a) ASCII whitespace baseline.
    assert_eq!(
        SecretRedactor::redact(
            "{\"token\":\"x?token=[REDACTED]\",\"verification_code\":987654321,\"status\":\"ok\"}"
        ),
        "{\"token\":\"[REDACTED]\",\"verification_code\":[REDACTED],\"status\":\"ok\"}"
    );

    // (b) Non-sensitive JSON field stays intact.
    assert_eq!(
        SecretRedactor::redact(
            "{\"token\":\"x?token=[REDACTED]\",\"code\":\"rate_limited\",\"status\":\"ok\"}"
        ),
        "{\"token\":\"[REDACTED]\",\"code\":\"rate_limited\",\"status\":\"ok\"}"
    );

    // (c) Non-sensitive value containing NBSP stays unchanged.
    let input = "{\"token\":\"[REDACTED]\",\"code\":\"hello\u{00a0}world\",\"status\":\"ok\"}";
    assert_eq!(SecretRedactor::redact(input), input);

    // (d) Diagnostic fields containing NBSP stay intact.
    assert_eq!(
        SecretRedactor::redact(
            "{\"token\":\"x?token=[REDACTED]\",\"status\":\"timeout\",\"detail\":\"retry\u{00a0}later\"}"
        ),
        "{\"token\":\"[REDACTED]\",\"status\":\"timeout\",\"detail\":\"retry\u{00a0}later\"}"
    );

    // (e) ASCII space after bare secret still hides it and keeps the following field.
    let input = "{\"token\":\"x?token=[REDACTED]\",\"password\":SECRET MORE,\"status\":\"ok\"}";
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("SECRET"), "{input:?} leaked in {output:?}");
    assert!(output.contains("\"status\":\"ok\""), "{output:?}");
    assert_idempotent(&output);
}
