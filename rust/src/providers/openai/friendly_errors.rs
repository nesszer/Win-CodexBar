//! OpenAI Web Friendly Errors
//!
//! Convert raw HTML/text responses from OpenAI web dashboard
//! into human-readable error messages with actionable guidance.

/// Indicators that suggest the page is a public landing page
const LANDING_PAGE_INDICATORS: &[&str] =
    &["skip to content", "about openai", "learn about chatgpt"];

/// Indicators that suggest the user is logged out
const LOGGED_OUT_INDICATORS: &[&str] = &[
    "sign in",
    "log in",
    "create account",
    "continue with google",
    "continue with apple",
    "continue with microsoft",
    "continue with email",
    "create free account",
    "get started",
];

/// Cloudflare challenge indicators
const CLOUDFLARE_INDICATORS: &[&str] = &[
    "just a moment",
    "checking your browser",
    "verify you are human",
    "cloudflare",
    "please wait",
    "ray id",
];

/// Rate limit indicators
const RATE_LIMIT_INDICATORS: &[&str] = &["rate limit", "too many requests", "429", "slow down"];

/// Server error indicators
const SERVER_ERROR_INDICATORS: &[&str] = &[
    "500 internal server error",
    "502 bad gateway",
    "503 service unavailable",
    "504 gateway timeout",
    "something went wrong",
    "we're having trouble",
    "please try again later",
];

/// Error type detected from HTML response
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenAIWebErrorKind {
    /// User is not logged in
    NotLoggedIn,
    /// Page appears to be a public landing page
    PublicLanding,
    /// Cloudflare challenge/interstitial
    CloudflareChallenge,
    /// Rate limited
    RateLimited,
    /// Server error
    ServerError,
    /// Empty response
    EmptyResponse,
    /// Cookie mismatch with expected account
    CookieMismatch {
        expected: String,
        got: Option<String>,
    },
    /// Unknown error (page doesn't match known patterns)
    Unknown,
}

impl OpenAIWebErrorKind {
    /// Detect the error kind from HTML body content
    pub fn detect(body: &str) -> Option<Self> {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return Some(OpenAIWebErrorKind::EmptyResponse);
        }

        let lower = trimmed.to_lowercase();

        // Check for Cloudflare challenge first (takes priority)
        for indicator in CLOUDFLARE_INDICATORS {
            if lower.contains(indicator) {
                return Some(OpenAIWebErrorKind::CloudflareChallenge);
            }
        }

        // Check for rate limiting
        for indicator in RATE_LIMIT_INDICATORS {
            if lower.contains(indicator) {
                return Some(OpenAIWebErrorKind::RateLimited);
            }
        }

        // Check for server errors
        for indicator in SERVER_ERROR_INDICATORS {
            if lower.contains(indicator) {
                return Some(OpenAIWebErrorKind::ServerError);
            }
        }

        // Check if it looks like a public landing page
        let looks_like_landing = LANDING_PAGE_INDICATORS
            .iter()
            .any(|ind| lower.contains(ind))
            && (lower.contains("about") || lower.contains("openai") || lower.contains("chatgpt"));

        // Check if it looks logged out
        let looks_logged_out = LOGGED_OUT_INDICATORS.iter().any(|ind| lower.contains(ind));

        if looks_logged_out {
            return Some(OpenAIWebErrorKind::NotLoggedIn);
        }

        if looks_like_landing {
            return Some(OpenAIWebErrorKind::PublicLanding);
        }

        None
    }

    /// Get a short label for the error kind
    pub fn label(&self) -> &'static str {
        match self {
            OpenAIWebErrorKind::NotLoggedIn => "Not Logged In",
            OpenAIWebErrorKind::PublicLanding => "Public Page",
            OpenAIWebErrorKind::CloudflareChallenge => "Cloudflare Challenge",
            OpenAIWebErrorKind::RateLimited => "Rate Limited",
            OpenAIWebErrorKind::ServerError => "Server Error",
            OpenAIWebErrorKind::EmptyResponse => "Empty Response",
            OpenAIWebErrorKind::CookieMismatch { .. } => "Cookie Mismatch",
            OpenAIWebErrorKind::Unknown => "Unknown Error",
        }
    }
}

/// Generate a friendly error message from OpenAI web dashboard response
pub fn friendly_error(
    body: &str,
    target_email: Option<&str>,
    cookie_import_status: Option<&str>,
) -> Option<String> {
    let trimmed = body.trim();
    let status = cookie_import_status.map(|s| s.trim());

    // Empty page
    if trimmed.is_empty() {
        return Some(
            "OpenAI web dashboard returned an empty page. \
             Sign in to chatgpt.com and update OpenAI cookies in Providers → Codex."
                .to_string(),
        );
    }

    // Detect error kind
    let error_kind = OpenAIWebErrorKind::detect(trimmed)?;

    // Build target label
    let target_label = target_email
        .filter(|e| !e.trim().is_empty())
        .map(|e| e.trim())
        .unwrap_or("your OpenAI account");

    // Handle specific error kinds
    match error_kind {
        OpenAIWebErrorKind::EmptyResponse => Some(
            "OpenAI web dashboard returned an empty page. \
             Sign in to chatgpt.com and update OpenAI cookies in Providers → Codex."
                .to_string(),
        ),

        OpenAIWebErrorKind::CloudflareChallenge => Some(
            "OpenAI is showing a Cloudflare challenge. \
             Please visit chatgpt.com in your browser to complete the challenge, \
             then update cookies in Providers → Codex."
                .to_string(),
        ),

        OpenAIWebErrorKind::RateLimited => {
            Some("OpenAI rate limit reached. Please wait a few minutes and try again.".to_string())
        }

        OpenAIWebErrorKind::ServerError => {
            Some("OpenAI is experiencing server issues. Please try again later.".to_string())
        }

        OpenAIWebErrorKind::NotLoggedIn | OpenAIWebErrorKind::PublicLanding => {
            // Check for cookie import status
            if let Some(status) = status
                && (status.contains("cookies do not match Codex account")
                    || status.to_lowercase().contains("cookie import failed"))
            {
                return Some(format!(
                    "{} Sign in to chatgpt.com as {}, then update OpenAI cookies in Providers → Codex.",
                    status, target_label
                ));
            }

            Some(format!(
                "OpenAI web dashboard returned a public page (not signed in). \
                 Sign in to chatgpt.com as {}, then update OpenAI cookies in Providers → Codex.",
                target_label
            ))
        }

        OpenAIWebErrorKind::CookieMismatch {
            ref expected,
            ref got,
        } => {
            let got_label = got.as_deref().unwrap_or("a different account");
            Some(format!(
                "Cookie mismatch: expected {} but got {}. \
                 Sign in to chatgpt.com as {} and update cookies.",
                expected, got_label, expected
            ))
        }

        OpenAIWebErrorKind::Unknown => None,
    }
}

/// Extract signed-in email from client-bootstrap JSON in HTML
pub fn extract_signed_in_email(html: &str) -> Option<String> {
    // Look for client-bootstrap script tag
    let script_start = html.find("id=\"client-bootstrap\"")?;
    let script_content_start = html[script_start..].find('>')?;
    let content_start = script_start + script_content_start + 1;
    let content_end = html[content_start..].find("</script>")?;
    let script_content = &html[content_start..content_start + content_end];

    // Parse as JSON and extract email
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(script_content) {
        // Try various paths where email might be stored
        let email = json
            .get("user")
            .and_then(|u| u.get("email"))
            .and_then(|e| e.as_str())
            .or_else(|| {
                json.get("session")
                    .and_then(|s| s.get("user"))
                    .and_then(|u| u.get("email"))
                    .and_then(|e| e.as_str())
            });

        return email.map(|s| s.to_string());
    }

    None
}

/// Extract auth status from client-bootstrap JSON
pub fn extract_auth_status(html: &str) -> Option<String> {
    // Look for client-bootstrap script tag
    let script_start = html.find("id=\"client-bootstrap\"")?;
    let script_content_start = html[script_start..].find('>')?;
    let content_start = script_start + script_content_start + 1;
    let content_end = html[content_start..].find("</script>")?;
    let script_content = &html[content_start..content_start + content_end];

    // Parse as JSON and extract authStatus
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(script_content) {
        return json
            .get("authStatus")
            .and_then(|a| a.as_str())
            .map(|s| s.to_string());
    }

    None
}

/// Check if the page appears to be logged out based on auth status
pub fn is_logged_out(html: &str) -> bool {
    if let Some(status) = extract_auth_status(html) {
        return status == "logged_out";
    }

    // Fall back to content detection
    OpenAIWebErrorKind::detect(html)
        .map(|k| {
            matches!(
                k,
                OpenAIWebErrorKind::NotLoggedIn | OpenAIWebErrorKind::PublicLanding
            )
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_empty_response() {
        assert_eq!(
            OpenAIWebErrorKind::detect(""),
            Some(OpenAIWebErrorKind::EmptyResponse)
        );
        assert_eq!(
            OpenAIWebErrorKind::detect("   "),
            Some(OpenAIWebErrorKind::EmptyResponse)
        );
    }

    #[test]
    fn test_detect_cloudflare() {
        let html = "<html><title>Just a moment...</title></html>";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::CloudflareChallenge)
        );

        let html = "Please wait while we're checking your browser";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::CloudflareChallenge)
        );
    }

    #[test]
    fn test_detect_logged_out() {
        let html = "<html><button>Sign in</button></html>";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::NotLoggedIn)
        );

        let html = "Continue with Google | Continue with Apple | Create account";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::NotLoggedIn)
        );
    }

    #[test]
    fn test_blocking_states_win_over_public_route_detection() {
        let logged_out_landing =
            "Skip to content About OpenAI Learn about ChatGPT Sign in Continue with Google";
        assert_eq!(
            OpenAIWebErrorKind::detect(logged_out_landing),
            Some(OpenAIWebErrorKind::NotLoggedIn)
        );

        let cloudflare_landing = "Skip to content About OpenAI Just a moment... Ray ID";
        assert_eq!(
            OpenAIWebErrorKind::detect(cloudflare_landing),
            Some(OpenAIWebErrorKind::CloudflareChallenge)
        );
    }

    #[test]
    fn test_detect_rate_limited() {
        let html = "429 Too Many Requests";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::RateLimited)
        );
    }

    #[test]
    fn test_detect_server_error() {
        let html = "500 Internal Server Error";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::ServerError)
        );

        let html = "Something went wrong. Please try again later.";
        assert_eq!(
            OpenAIWebErrorKind::detect(html),
            Some(OpenAIWebErrorKind::ServerError)
        );
    }

    #[test]
    fn test_friendly_error_empty() {
        let msg = friendly_error("", None, None);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("empty page"));
    }

    #[test]
    fn test_friendly_error_with_email() {
        let msg = friendly_error("Sign in to continue", Some("user@example.com"), None);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("user@example.com"));
    }

    #[test]
    fn test_friendly_error_cloudflare() {
        let msg = friendly_error("Just a moment...", None, None);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("Cloudflare"));
    }

    #[test]
    fn test_normal_page_no_error() {
        let html = "<html><head></head><body>Welcome to your dashboard</body></html>";
        assert_eq!(OpenAIWebErrorKind::detect(html), None);
        assert!(friendly_error(html, None, None).is_none());
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// Filler words that can never complete an indicator: every multi-word
    /// marker needs a space and segments join with '\n', the only
    /// single-word markers ("cloudflare", "429") are absent, and there are
    /// no digits for "429" to hide in.
    const FILLER_WORDS: &[&str] = &[
        "lorem",
        "ipsum",
        "dolor",
        "sit",
        "amet",
        "dashboard",
        "widget",
        "panel",
        "metric",
        "chart",
        "usage",
        "token",
        "quota",
        "profile",
        "settings",
        "billing",
        "workspace",
        "team",
        "project",
        "report",
        "history",
        "overview",
        "summary",
        "status",
        "region",
        "plan",
        "invoice",
        "notification",
        "alert",
        "message",
        "guide",
        "help",
        "support",
        "docs",
        "library",
        "platform",
        "service",
        "system",
        "network",
        "security",
        "privacy",
        "terms",
        "policy",
        "faq",
        "blog",
        "news",
        "community",
        "changelog",
        "roadmap",
    ];

    /// One body segment: filler, or an indicator phrase from the real lists.
    #[derive(Debug, Clone, Copy)]
    enum Part {
        Filler(usize),
        Landing(usize),
        LoggedOut(usize),
        Cloudflare(usize),
    }

    fn part() -> impl Strategy<Value = Part> {
        prop_oneof![
            6 => (0..FILLER_WORDS.len()).prop_map(Part::Filler),
            1 => (0..LANDING_PAGE_INDICATORS.len()).prop_map(Part::Landing),
            1 => (0..LOGGED_OUT_INDICATORS.len()).prop_map(Part::LoggedOut),
            1 => (0..CLOUDFLARE_INDICATORS.len()).prop_map(Part::Cloudflare),
        ]
    }

    fn part_text(part: &Part) -> &'static str {
        match part {
            Part::Filler(index) => FILLER_WORDS[*index],
            Part::Landing(index) => LANDING_PAGE_INDICATORS[*index],
            Part::LoggedOut(index) => LOGGED_OUT_INDICATORS[*index],
            Part::Cloudflare(index) => CLOUDFLARE_INDICATORS[*index],
        }
    }

    /// A body of indicator phrases and filler in random order. It always
    /// carries a landing marker, a logged-out marker and the word "openai"
    /// (which completes the landing check for "skip to content"), plus any
    /// number of Cloudflare phrases.
    fn body_text() -> impl Strategy<Value = String> {
        (prop::collection::vec(part(), 2..11), any::<bool>()).prop_map(|(parts, upper)| {
            let mut segments: Vec<&str> = parts.iter().map(part_text).collect();
            if !parts.iter().any(|part| matches!(part, Part::Landing(_))) {
                segments.push(LANDING_PAGE_INDICATORS[0]);
            }
            if !parts.iter().any(|part| matches!(part, Part::LoggedOut(_))) {
                segments.push(LOGGED_OUT_INDICATORS[0]);
            }
            segments.push("openai");
            let body = segments.join("\n");
            if upper { body.to_uppercase() } else { body }
        })
    }

    proptest! {
        /// B304 (0.32.5): OpenAI Web login and Cloudflare blocking states
        /// outrank public-route detection, so a body with a logged-out
        /// marker and a landing marker (and no rate-limit or server-error
        /// marker) is NotLoggedIn, never PublicLanding; any Cloudflare
        /// marker makes it CloudflareChallenge whatever else it contains.
        #[test]
        fn blocking_states_outrank_public_landing(body in body_text()) {
            let lower = body.to_lowercase();
            if CLOUDFLARE_INDICATORS.iter().any(|mark| lower.contains(mark)) {
                prop_assert_eq!(
                    OpenAIWebErrorKind::detect(&body),
                    Some(OpenAIWebErrorKind::CloudflareChallenge),
                    "a Cloudflare marker must win over every other state in {:?}",
                    body
                );
            } else {
                prop_assume!(
                    RATE_LIMIT_INDICATORS.iter().all(|mark| !lower.contains(mark))
                        && SERVER_ERROR_INDICATORS
                            .iter()
                            .all(|mark| !lower.contains(mark)),
                    "filler produced an unrelated blocking marker in {:?}",
                    body
                );
                prop_assert!(
                    LOGGED_OUT_INDICATORS.iter().any(|mark| lower.contains(mark))
                        && LANDING_PAGE_INDICATORS
                            .iter()
                            .any(|mark| lower.contains(mark)),
                    "generated body lost its markers in {:?}",
                    body
                );
                prop_assert_eq!(
                    OpenAIWebErrorKind::detect(&body),
                    Some(OpenAIWebErrorKind::NotLoggedIn),
                    "logged-out + landing must be NotLoggedIn, never PublicLanding: {:?}",
                    body
                );
            }
        }
    }
}
