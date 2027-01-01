//! Round-8 regression tests for redaction: matches covered by an extended
//! Unicode-tail mask must not panic, Unicode-escaped sensitive keys in other
//! positions must preserve diagnostics, and repeated marked-value diagnostics
//! must scale linearly.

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

fn assert_both_hidden(input: &str, hidden: &[&str]) {
    let outputs = [SecretRedactor::redact(input), safe_error_message(input)];
    for output in outputs {
        for text in hidden {
            assert!(
                !output.contains(text),
                "{input:?} leaked {text:?} in {output:?}"
            );
        }
        assert!(
            output.contains("[REDACTED]"),
            "{input:?} lost the marker in {output:?}"
        );
        assert_idempotent(&output);
    }
}

#[test]
fn extended_unicode_tail_mask_does_not_panic_on_later_matches() {
    let cases: [&str; 3] = [
        // Exact Finding 1 input from redactor-coderabbit4.md.
        r#"token="x?token=[REDACTED]"&code=1 detail='{"\u0070assword":"sample"}'"#,
        r#"token="x?token=[REDACTED]"&code=1&code=2 token="x?token=[REDACTED]"&code=3 detail='{"\u0070assword":"sample"}'"#,
        r#"token="x Bearer [REDACTED]" Bearer secret2 detail='{"\u0070assword":"sample"}'"#,
    ];

    for input in cases {
        let hidden: &[&str] = if input.contains("secret2") {
            &["sample", "secret2"]
        } else {
            &["sample"]
        };
        assert_both_hidden(input, hidden);
    }
}

#[test]
fn unicode_escaped_key_position_preserves_earlier_and_benign_diagnostics() {
    // (a) A Unicode-escaped sensitive key only before a marked value keeps
    // diagnostic fields after the marked value.
    let before = r#"{"\u0070assword":"first"} token="x?token=[REDACTED]",status=ok"#;
    for output in [SecretRedactor::redact(before), safe_error_message(before)] {
        assert!(
            !output.contains("x?token="),
            "{before:?} leaked the marked token in {output:?}"
        );
        assert!(
            output.contains(",status=ok"),
            "{before:?} lost its trailing diagnostic in {output:?}"
        );
        assert!(output.contains("[REDACTED]"), "{before:?} -> {output:?}");
        assert_idempotent(&output);
    }

    // (b) A benign Unicode escape after a marked value keeps exact diagnostics.
    let benign =
        r#"{"token":"x?token=[REDACTED]","status":"timeout","detail":"retry \u2014 later"}"#;
    let expected = r#"{"token":"[REDACTED]","status":"timeout","detail":"retry \u2014 later"}"#;
    for output in [SecretRedactor::redact(benign), safe_error_message(benign)] {
        assert_eq!(output, expected, "{benign:?}");
        assert_idempotent(&output);
    }

    // (c) A Unicode-escaped sensitive key after a benign \u2014 and a later
    // &code=1 still hides the secret without panicking.
    let after_benign =
        r#"token="x?token=[REDACTED]"&code=1 detail='retry \u2014 {"\u0070assword":"sample"}'"#;
    assert_both_hidden(after_benign, &["sample"]);
}

#[test]
fn repeated_marked_value_diagnostics_scale_linearly() {
    // Finding 2 diagnostic fragment from redactor-coderabbit4.md.
    let fragment = r#"token="x?token=[REDACTED]",status=ok"#;
    let _ = SecretRedactor::redact(fragment);

    let families: [(&str, &str); 2] = [
        ("trailing_benign_unicode_escape", " retry \\u2014 later"),
        ("no_unicode_escape", ""),
    ];

    for (name, suffix) in families {
        // Scale a benign suffix (no regex special characters) with the fragment
        // count so the quadratic suffix scan in has_unicode_escaped_key dominates
        // the linear regex pass.
        let small = format!("{}{}", vec![fragment; 250].join(" "), suffix.repeat(250));
        let large = format!(
            "{}{}",
            vec![fragment; 4_000].join(" "),
            suffix.repeat(4_000)
        );

        let start = Instant::now();
        let large_output = SecretRedactor::redact(&large);
        let t_large = start.elapsed();
        assert!(
            !large_output.contains("x?token="),
            "{name}: large output leaked the marked secret in {large_output:?}"
        );
        assert_eq!(
            large_output.matches("status=ok").count(),
            4_000,
            "{name}: large output lost diagnostics"
        );
        if !suffix.is_empty() {
            assert!(
                large_output.contains(suffix),
                "{name}: large output lost the benign Unicode detail in {large_output:?}"
            );
        }
        assert!(
            large_output.contains("[REDACTED]"),
            "{name}: large output lost the marker"
        );
        assert_idempotent(&large_output);

        let start = Instant::now();
        for _ in 0..16 {
            let _ = SecretRedactor::redact(&small);
        }
        let t_small_16x = start.elapsed();

        assert!(
            t_large <= t_small_16x + t_small_16x / 2 + Duration::from_millis(25),
            "{name}: large run took {t_large:?}, 16 small runs took {t_small_16x:?}"
        );
    }
}
