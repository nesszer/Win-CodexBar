//! Round-6 regression tests for redaction: unicode-escaped JSON key names and
//! punctuation-only quoted values in preserved tails must not leak secrets,
//! while non-sensitive escaped diagnostic values stay intact.

use codexbar_base::core::SecretRedactor;
use codexbar_base::logging::safe_error_message;

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

fn assert_hidden_and_kept(input: &str, hidden: &[&str], kept: &[&str]) {
    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];

    for output in outputs {
        for text in hidden {
            assert!(
                !output.contains(text),
                "{input:?} leaked {text:?} in {output:?}"
            );
        }
        for text in kept {
            assert!(
                output.contains(text),
                "{input:?} lost {text:?} in {output:?}"
            );
        }
        assert!(output.contains("[REDACTED]"), "{input:?} -> {output:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn unicode_escaped_json_keys_after_marked_values_do_not_leak() {
    let cases: [&str; 4] = [
        r#"{"token":"x?token=[REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
        r#"{"token":"x Bearer [REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
        r#"{"token":"x?token=[REDACTED]","body":"{\"\\u0070assword\":\"ZQSECRET99\"}"}"#,
        r#"token="x?token=[REDACTED]",detail='{"\u0070assword":"ZQSECRET99"}'"#,
    ];

    for input in cases {
        assert_hidden_and_kept(input, &["ZQSECRET99", "x?token=", "x Bearer "], &[]);
    }
}

#[test]
fn unicode_escapes_in_diagnostic_values_stay_intact() {
    let input =
        r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 later"}"#;
    let expected = r#"{"token":"[REDACTED]","status":"timeout","detail":"retry \u2014 later"}"#;

    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        assert_eq!(output, expected, "{input:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn punctuation_only_mixed_depth_and_bare_escaped_secrets_are_hidden() {
    let cases: [&str; 4] = [
        r#"token="x?token=[REDACTED]",detail='{\"password\":"!!!"}'"#,
        r#"token="x?token=[REDACTED]",detail='{"password":\"!!!"}'"#,
        r#"token="x?token=[REDACTED]",detail='token=\"!!!\"'"#,
        r#"token="x?token=[REDACTED]",detail='{\"password\":"[REDACTED]!!!"}'"#,
    ];

    for input in cases {
        assert_hidden_and_kept(input, &["!!!", "x?token="], &[]);
    }
}

#[test]
fn alphanumeric_mixed_depth_and_same_depth_punctuation_stay_covered() {
    let cases: [(&str, &str); 4] = [
        (
            r#"token="x?token=[REDACTED]",detail='{\"password\":"abc"}'"#,
            r#"token="[REDACTED]",detail='{\"password\":"[REDACTED]"}'"#,
        ),
        (
            r#"token="x?token=[REDACTED]",detail='{\"password\":"[REDACTED]"}'"#,
            r#"token="[REDACTED]",detail='{\"password\":"[REDACTED]"}'"#,
        ),
        (
            r#"{"token":"x?token=[REDACTED]","password":"!!!","status":"timeout"}"#,
            r#"{"token":"[REDACTED]","password":"[REDACTED]","status":"timeout"}"#,
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"password\":\"!!!\",\"status\":\"timeout\"}","detail":"retry"}"#,
            r#"{"token":"[REDACTED]","body":"{\"password\":\"[REDACTED]\",\"status\":\"timeout\"}","detail":"retry"}"#,
        ),
    ];

    for (input, expected) in cases {
        let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
        for output in outputs {
            assert_eq!(output, expected, "{input:?}");
            assert_idempotent(&output);
        }
    }

    for truncated in [
        r#"body: "{\"token\":", detail=retry"#,
        r#"body: "{\"token\":\"", detail: "retry""#,
    ] {
        let outputs = [
            SecretRedactor::redact(truncated),
            safe_error_message(truncated),
        ];
        for output in outputs {
            assert_eq!(output, truncated, "{truncated:?}");
            assert_idempotent(&output);
        }
    }
}
