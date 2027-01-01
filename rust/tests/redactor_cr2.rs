//! CodeRabbit round-2 regression tests for redaction: sensitive fields in
//! preserved tails must be masked for numeric, unterminated, container and
//! plain forms, while diagnostic fields stay visible.

use codexbar_base::core::SecretRedactor;
use codexbar_base::logging::safe_error_message;

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

fn assert_hidden_and_kept(input: &str, hidden: &[&str], kept: &[&str], check_error_message: bool) {
    let outputs = if check_error_message {
        vec![SecretRedactor::redact(input), safe_error_message(input)]
    } else {
        vec![SecretRedactor::redact(input)]
    };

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
fn numeric_sensitive_json_fields_in_preserved_tails_are_masked() {
    let cases: [(&str, &[&str], &[&str]); 4] = [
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
            r#"{"token":"example-value [REDACTED] Bearer abc","verification_code":987654321,"status":"timeout"}"#,
            &["987654321", "example-value", "abc"],
            &[r#""status":"timeout""#],
        ),
    ];

    for (input, hidden, kept) in cases {
        assert_hidden_and_kept(input, hidden, kept, true);
    }
}

#[test]
fn unterminated_quoted_sensitive_json_fields_in_preserved_tails_are_masked() {
    let cases: [(&str, &[&str], &[&str]); 4] = [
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
    ];

    for (input, hidden, kept) in cases {
        assert_hidden_and_kept(input, hidden, kept, true);
    }
}

#[test]
fn container_glued_and_plain_sensitive_tail_values_are_masked() {
    let cases: [(&str, &[&str]); 6] = [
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
            r#"token="example-value?token=[REDACTED]",token="ZQSECRET99"#,
            &["ZQSECRET99", "example-value"],
        ),
    ];

    for (input, hidden) in cases {
        assert_hidden_and_kept(input, hidden, &[], false);
    }
}

#[test]
fn non_sensitive_diagnostic_fields_in_preserved_tails_stay_intact() {
    let cases: [(&str, &[&str]); 3] = [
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
    ];

    for (input, kept) in cases {
        let output = SecretRedactor::redact(input);
        assert!(
            !output.contains("example-value"),
            "{input:?} leaked in {output:?}"
        );
        for text in kept {
            assert!(
                output.contains(text),
                "{input:?} lost {text:?} in {output:?}"
            );
        }
        assert_idempotent(&output);
    }
}

#[test]
fn interleaved_marked_plain_and_json_ranges_preserve_diagnostics_at_scale() {
    const PAIRS: usize = 2_000;
    let mut input = String::new();
    for _ in 0..PAIRS / 2 {
        input.push_str(r#"token="a?token=[REDACTED]",status=ok "#);
        input.push_str(r#"{"token":"b?token=[REDACTED]","detail":"retry"} "#);
    }

    let output = SecretRedactor::redact(&input);
    assert!(!output.contains("a?token="), "plain secret prefix leaked");
    assert!(!output.contains("b?token="), "JSON secret prefix leaked");
    assert_eq!(
        output.matches("status=ok").count(),
        PAIRS / 2,
        "plain diagnostic field lost"
    );
    assert_eq!(
        output.matches(r#""detail":"retry""#).count(),
        PAIRS / 2,
        "JSON diagnostic field lost"
    );
    assert_idempotent(&output);
}
