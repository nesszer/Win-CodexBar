//! Round-5 regression tests for redaction: punctuation-only credentials in
//! recognized sensitive JSON containers must be masked in plain and escaped
//! JSON, in preserved tails and sanitized error text, without disturbing
//! unrelated diagnostic fields.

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
fn punctuation_only_credentials_in_plain_json_containers_are_masked() {
    let cases: [(&str, &[&str], &[&str]); 4] = [
        (
            r#"{"token":"x?token=[REDACTED]","data":{"password":["!!!"],"secret":{"!":"?"}},"code":429}"#,
            &["!!!", r#""!""#, r#""?"#],
            &[r#""code":429"#],
        ),
        (
            r#"{"token":"example-value?token=[REDACTED]","verification_code":["---","***"],"status":"timeout","detail":"retry later"}"#,
            &["---", "***"],
            &[r#""status":"timeout""#, r#""detail":"retry later""#],
        ),
        (
            r##"{"token":"x?token=[REDACTED]","password":{"@":["#","$"]},"status":"ok"}"##,
            &[r##""@""##, r##""#""##, r##""$""##],
            &[r#""status":"ok""#],
        ),
        (
            r#"{"password":["!!!"],"status":"timeout"}"#,
            &["!!!"],
            &[r#""status":"timeout""#],
        ),
    ];

    for (input, hidden, kept) in cases {
        assert_hidden_and_kept(input, hidden, kept);
    }
}

#[test]
fn punctuation_only_credentials_in_escaped_json_are_masked() {
    let cases: [(&str, &[&str], &[&str]); 5] = [
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"password\":[\"!!!\"]}","detail":"retry"}"#,
            &["!!!"],
            &[r#""detail":"retry""#],
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"secret\":{\"!\":\"?\"}}","detail":"retry"}"#,
            &["!", "?"],
            &[r#""detail":"retry""#],
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"verification_code\":!!!,\"status\":\"timeout\"}","detail":"retry"}"#,
            &["!!!"],
            &[r#"\"status\":\"timeout\""#, r#""detail":"retry""#],
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"password\":'!!!'}","detail":"retry"}"#,
            &["!!!"],
            &[r#""detail":"retry""#],
        ),
        (
            r#"upstream error: "{\"password\":[\"!!!\"]}""#,
            &["!!!"],
            &["upstream error:"],
        ),
    ];

    for (input, hidden, kept) in cases {
        assert_hidden_and_kept(input, hidden, kept);
    }
}

#[test]
fn escaped_quoted_json_strings_keep_their_exact_output() {
    let cases: [(&str, &str); 2] = [
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"password\":\"abc\",\"status\":\"timeout\"}","code":429}"#,
            r#"{"token":"[REDACTED]","body":"{\"password\":\"[REDACTED]\",\"status\":\"timeout\"}","code":429}"#,
        ),
        (
            r#"{\"access_token\":\"eyJ123\"}"#,
            r#"{\"access_token\":\"[REDACTED]\"}"#,
        ),
    ];

    for (input, expected) in cases {
        let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
        for output in outputs {
            assert_eq!(output, expected, "{input:?}");
            assert_idempotent(&output);
        }
    }
}

#[test]
fn already_redacted_markers_stay_exact_and_idempotent() {
    let cases: [&str; 3] = [
        r#"{"token":"[REDACTED]","password":"[REDACTED]","status":"timeout"}"#,
        r#"{\"access_token\":\"[REDACTED]\"}"#,
        r#"{"token":"[REDACTED]","data":{"password":[REDACTED],"secret":[REDACTED]},"code":429}"#,
    ];

    for input in cases {
        let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
        for output in outputs {
            assert_eq!(output, input, "{input:?}");
            assert_idempotent(&output);
        }
    }
}

#[test]
fn non_sensitive_punctuation_containers_keep_their_exact_output() {
    let input = r#"{"token":"x?token=[REDACTED]","symbols":["!!!"],"meta":{"!":"?"},"code":429}"#;
    let expected = r#"{"token":"[REDACTED]","symbols":["!!!"],"meta":{"!":"?"},"code":429}"#;

    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        assert_eq!(output, expected, "{input:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn empty_sensitive_containers_keep_diagnostics_and_stay_idempotent() {
    let input = r#"{"token":"x?token=[REDACTED]","password":[],"secret":{},"status":"timeout"}"#;

    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        assert!(
            !output.contains("x?token="),
            "{input:?} leaked in {output:?}"
        );
        assert!(
            output.contains("[REDACTED]"),
            "{input:?} lost marker in {output:?}"
        );
        assert!(
            output.contains(r#""status":"timeout""#),
            "{input:?} lost diagnostic in {output:?}"
        );
        assert_idempotent(&output);
    }
}
