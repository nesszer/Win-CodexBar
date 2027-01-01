//! Round-4 regression tests for redaction: secrets after a space, `&` or `#`
//! in kept tails, and sensitive values in bare, quoted and container forms must
//! be hidden, while safe diagnostic tails stay intact.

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
fn secrets_after_a_space_in_kept_tails_are_hidden() {
    let cases: [&str; 7] = [
        r#"{"token":"x?token=[REDACTED]","message":"invalid token=987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"bad apiKey: 987654321","code":4}"#,
        r#"{"token":"x?token=[REDACTED]","error":"failed password=[REDACTED]987654321"}"#,
        r#"token="x?token=[REDACTED]",detail="bad token=987654321""#,
        r#"token="x?token=[REDACTED]",detail="x-api-key: 'a,987654321'""#,
        r#"{"token":"x?token=[REDACTED]","message":"a&apiKey=987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"a#token=987654321"}"#,
    ];

    for input in cases {
        assert_hidden_and_kept(input, &["987654321"], &[]);
    }
}

#[test]
fn sensitive_values_in_bare_quoted_and_container_forms_are_hidden() {
    let cases: [&str; 6] = [
        r#"{"token":"x?token=[REDACTED]","body":"{\"accessToken\":\"987654321\"}"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"password=[1,987654321]"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"\"password\"=987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"\"password\"=\"987654321\""}"#,
        r#"{"token":"x?token=[REDACTED]","message":"password={a:987654321}"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"password=\"a 987654321"}"#,
    ];

    for input in cases {
        assert_hidden_and_kept(input, &["987654321"], &[]);
    }
}

#[test]
fn finding_1_access_token_after_marked_json_is_hidden() {
    let input = r#"{"token":"x?token=[REDACTED]","status":"ok", "accessToken":987654321}"#;
    assert_hidden_and_kept(input, &["987654321"], &[]);
}

#[test]
fn safe_diagnostic_tails_with_spaces_stay_intact() {
    let cases: [(&str, &[&str], &[&str]); 4] = [
        (
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry later"}"#,
            &["x?token="],
            &[r#""status":"timeout""#, r#""detail":"retry later""#],
        ),
        (
            r#"token="x?token=[REDACTED]",detail="retry later" status=timeout"#,
            &["x?token="],
            &[r#"detail="retry later" status=timeout"#],
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"password\":\"987654321\",\"status\":\"timeout\"}","code":429}"#,
            &["987654321"],
            &[r#"\"status\":\"timeout\""#, r#""code":429"#],
        ),
        (
            r#"token="x?token=[REDACTED]",password=987654321,status="timeout",code=429"#,
            &["987654321"],
            &[r#"status="timeout",code=429"#],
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
        assert!(output.contains("[REDACTED]"), "{input:?} -> {output:?}");
        assert_idempotent(&output);
    }
}

#[test]
fn standalone_markers_followed_by_quotes_still_hide_trailing_secrets() {
    let cases: [(&str, &[&str]); 2] = [
        (r#"Bearer [REDACTED]"}ZQSECRET99"#, &["ZQSECRET99"]),
        (r#"?token=[REDACTED]",SECRET"#, &["SECRET"]),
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
