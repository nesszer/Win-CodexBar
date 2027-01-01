//! Round-7 regression tests for redaction: escaped quotes inside benign
//! diagnostic values must not be mistaken for key boundaries, escaped
//! sensitive keys must stay hidden, and repeated overlapping query extents
//! must be redacted in linear time.

use codexbar_base::core::SecretRedactor;
use codexbar_base::logging::safe_error_message;
use std::time::{Duration, Instant};

fn assert_idempotent(output: &str) {
    assert_eq!(
        SecretRedactor::redact(output),
        output,
        "redaction must be idempotent"
    );
}

fn assert_both_expected(input: &str, expected: &str) {
    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        assert_eq!(output, expected, "{input:?}");
        assert_idempotent(&output);
    }
}

fn assert_both_hidden(input: &str, hidden: &str) {
    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        assert!(
            !output.contains(hidden),
            "{input:?} leaked {hidden:?} in {output:?}"
        );
        assert!(
            output.contains("[REDACTED]"),
            "{input:?} lost the marker in {output:?}"
        );
        assert_idempotent(&output);
    }
}

#[test]
fn diagnostic_values_with_unicode_and_escaped_quotes_stay_intact() {
    let cases: [(&str, &str); 6] = [
        (
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
            r#"{"token":"[REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
        ),
        (
            r#"{"token":"x Bearer [REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
            r#"{"token":"[REDACTED]","status":"timeout","detail":"retry \u2014 \": later"}"#,
        ),
        (
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 \\\": later"}"#,
            r#"{"token":"[REDACTED]","status":"timeout","detail":"retry \u2014 \\\": later"}"#,
        ),
        (
            r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"say \"hi\" \u2014 \": later"}"#,
            r#"{"token":"[REDACTED]","status":"timeout","detail":"say \"hi\" \u2014 \": later"}"#,
        ),
        (
            r#"{"token":"x?token=[REDACTED]","body":"{\"detail\":\"retry \\u2014 \\\": later\"}"}"#,
            r#"{"token":"[REDACTED]","body":"{\"detail\":\"retry \\u2014 \\\": later\"}"}"#,
        ),
        (
            r#"token="x?token=[REDACTED]",status=timeout,detail='retry \u2014 \': later'"#,
            r#"token="[REDACTED]",status=timeout,detail='retry \u2014 \': later'"#,
        ),
    ];

    for (input, expected) in cases {
        assert_both_expected(input, expected);
    }
}

#[test]
fn unicode_escaped_sensitive_keys_remain_hidden_after_escaped_quote_fix() {
    let cases: [&str; 9] = [
        r#"{"token":"x?token=[REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
        r#"{"token":"x Bearer [REDACTED]","data":{"\u0070assword":"ZQSECRET99"}}"#,
        r#"{"token":"x?token=[REDACTED]","body":"{\"\\u0070assword\":\"ZQSECRET99\"}"}"#,
        r#"{"token":"x?token=[REDACTED]","body":"{\\\"\\\\u0070assword\\\":\\\"ZQSECRET99\\\"}"}"#,
        r#"{"token":"x?token=[REDACTED]","data":{"\u0070assword\\":"ZQSECRET99"}}"#,
        r#"token="x?token=[REDACTED]",detail='{"\u0070assword":"ZQSECRET99"}'"#,
        r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry-\u2014-\":later","data":{"\u0070assword":"ZQSECRET99"}}"#,
        r#"{"token":"x?token=[REDACTED]","data":{"\u0061pi_key":"ZQSECRET99"}}"#,
        r#"{"token":"x?token=[REDACTED]","headers":{"\u0041uthorization":"Basic ZQSECRET99"}}"#,
    ];

    for input in cases {
        assert_both_hidden(input, "ZQSECRET99");
    }
}

#[test]
fn overlapping_query_extents_still_hide_other_sensitive_fields() {
    let cases: [&str; 6] = [
        r#"{"token":"x?token=[REDACTED]","message":"?token=a?token=Basic 987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"?token=a?token='b 987654321'"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"?token=a?token= 987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"?token=a?apiKey=987654321"}"#,
        r#"{"token":"x?token=[REDACTED]","message":"?token=a","accessToken": 987654321}"#,
        r#"{"token":"x?token=[REDACTED]","message":"?token=a","detail":"bad token=987654321"}"#,
    ];

    for input in cases {
        assert_both_hidden(input, "987654321");
    }
}

#[test]
fn repeated_overlapping_query_tokens_scale_linearly() {
    let warmup = r#"{"token":"x?token=[REDACTED]","message":"?token=a"}"#;
    let _ = SecretRedactor::redact(warmup);

    for pattern in ["?token=a", "?token=[REDACTED]"] {
        let small = format!(
            r#"{{"token":"x?token=[REDACTED]","message":"{}"}}"#,
            pattern.repeat(250)
        );
        let large = format!(
            r#"{{"token":"x?token=[REDACTED]","message":"{}"}}"#,
            pattern.repeat(4_000)
        );

        let large_output = SecretRedactor::redact(&large);
        assert!(
            !large_output.contains("x?token="),
            "{pattern:?} leaked the marked token in {large_output:?}"
        );
        if pattern == "?token=a" {
            assert!(
                !large_output.contains("?token=a"),
                "{pattern:?} leaked a repeated query token in {large_output:?}"
            );
        }
        assert!(
            large_output.contains("[REDACTED]"),
            "{pattern:?} lost the marker in {large_output:?}"
        );
        assert_idempotent(&large_output);

        let start = Instant::now();
        for _ in 0..16 {
            let _ = SecretRedactor::redact(&small);
        }
        let t_small_16x = start.elapsed();

        let start = Instant::now();
        let _ = SecretRedactor::redact(&large);
        let t_large = start.elapsed();

        assert!(
            t_large <= t_small_16x.saturating_mul(4) + Duration::from_millis(25),
            "{pattern:?}: large run took {t_large:?}, 16 small runs took {t_small_16x:?}"
        );
    }
}
