//! Round-3 regression tests for redaction: standalone markers followed by
//! quotes must keep hiding trailing secrets, and marked quoted values must
//! preserve the fields that follow them.

use codexbar_base::core::SecretRedactor;

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

#[test]
fn standalone_marker_followed_by_quotes_does_not_leak_trailing_secrets() {
    let cases: [(&str, &[&str]); 4] = [
        (r#"Bearer [REDACTED]"}ZQSECRET99"#, &["ZQSECRET99"]),
        (r#"?token=[REDACTED]",SECRET"#, &["SECRET"]),
        (r#"Bearer [REDACTED]"&next=SECRET"#, &["SECRET"]),
        (r#"password="[REDACTED]"&abc=ZQSECRET99"#, &["ZQSECRET99"]),
    ];

    for (input, hidden) in cases {
        let output = SecretRedactor::redact(input);
        for text in hidden {
            assert!(
                !output.contains(text),
                "{input:?} leaked {text:?} in {output:?}"
            );
        }
        assert_idempotent(&output);
    }
}

#[test]
fn marked_quoted_values_preserve_following_fields() {
    let cases: [(&str, &[&str], &str); 6] = [
        (
            r#"token="example-value [REDACTED] Bearer abc" status=timeout detail="retry later""#,
            &["example-value", "abc"],
            r#"status=timeout detail="retry later""#,
        ),
        (
            r#"token="[REDACTED] example-value?token=abc" status=timeout detail="retry later""#,
            &["example-value", "abc"],
            r#"status=timeout detail="retry later""#,
        ),
        (
            r#"{"token":"example-value [REDACTED] Bearer abc","status":"timeout","detail":"retry later"}"#,
            &["example-value", "abc"],
            r#","status":"timeout","detail":"retry later"}"#,
        ),
        (
            r#"token="example-value?token=[REDACTED]") status=ok detail="x""#,
            &["example-value"],
            r#") status=ok detail="x""#,
        ),
        (
            r#"token="example-value?token=[REDACTED]". Retry status=ok detail="x""#,
            &["example-value"],
            r#". Retry status=ok detail="x""#,
        ),
        (
            r#"password="example-value?token=[REDACTED]") status=ok detail="x""#,
            &["example-value"],
            r#"status=ok detail="x""#,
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
        assert!(
            output.contains(kept),
            "{input:?} lost {kept:?} in {output:?}"
        );
        assert_idempotent(&output);
    }
}
