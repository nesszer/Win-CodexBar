//! Regression tests for #1468: text before an existing `[REDACTED]` marker in a
//! plain quoted value must be hidden without eating the fields that follow it.

use codexbar_base::core::SecretRedactor;

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

#[test]
fn issue_1468_example_hides_value_and_keeps_following_field() {
    let input = r#"token="example-value [REDACTED]"&code=1234"#;
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("example-value"), "{output}");
    assert!(!output.contains("1234"), "{output}");
    assert!(output.contains("&code="), "{output}");
    assert_idempotent(&output);
}

#[test]
fn plain_quoted_values_with_marker_whose_closing_quote_is_stripped() {
    let cases: [(&str, &[&str], &[&str]); 5] = [
        (
            r#"token="example-value?token=[REDACTED]"&code=1234"#,
            &["example-value", "1234"],
            &["&code=[REDACTED]"],
        ),
        (
            r#"token="example-value ?code=[REDACTED]"&code=1234"#,
            &["example-value", "1234"],
            &["&code=[REDACTED]"],
        ),
        (
            r#"token="example-value&token=[REDACTED]"&code=1234"#,
            &["example-value", "1234"],
            &["&code=[REDACTED]"],
        ),
        (
            r#"password="one two ?token=[REDACTED]"&code=1234"#,
            &["one", "two", "1234"],
            &["&code=[REDACTED]"],
        ),
        (
            r#"token="example-value Bearer [REDACTED]" status=ok"#,
            &["example-value"],
            &["status=ok"],
        ),
    ];

    for (input, hidden, kept) in cases {
        let output = SecretRedactor::redact(input);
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
        assert_idempotent(&output);
    }
}

#[test]
fn marker_at_end_of_plain_quoted_value_does_not_redact_following_fields() {
    assert_eq!(
        SecretRedactor::redact(r#"password="abc [REDACTED]" status=timeout detail="retry later""#),
        r#"password=[REDACTED] status=timeout detail="retry later""#
    );

    let input = r#"token="example-value [REDACTED]" status=timeout detail="retry later""#;
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("example-value"), "{output}");
    assert!(
        output.contains(r#"status=timeout detail="retry later""#),
        "{output}"
    );
    assert_idempotent(&output);

    let input = r#"token="example-value [REDACTED]"&status=ok"#;
    let output = SecretRedactor::redact(input);
    assert!(!output.contains("example-value"), "{output}");
    assert!(output.contains("&status=ok"), "{output}");
    assert_idempotent(&output);
}

#[test]
fn existing_escaped_json_and_baseline_behavior_is_unchanged() {
    assert_eq!(
        SecretRedactor::redact(r#"{\"token\":\"x-api-key: abc\\\"TAIL\",\"code\":1}"#),
        r#"{\"token\":\"[REDACTED]\",\"code\":1}"#
    );
    assert_eq!(
        SecretRedactor::redact(r#"{"url":"u?token=abc","password":"two words"}"#),
        r#"{"url":"u?token=[REDACTED] "}"#
    );
    assert_eq!(
        SecretRedactor::redact("Reset your password in Settings"),
        "Reset your password in Settings"
    );
}
