//! Providers that opt in to the sign-in window, and the session cookie names
//! their fetchers recognize. To opt in another provider, add its spec here and
//! `.cookie_sign_in(&...)` to its row in `core/provider/spec.rs`. Only do that
//! for a cookie name the provider is known to use: a guess can save a
//! signed-out session.

use crate::core::CookieSignInSpec;

/// Ollama's session cookies: AuthKit (WorkOS) and NextAuth.
pub const OLLAMA_SESSION_COOKIE_NAMES: &[&str] = &[
    "session",
    "__Secure-session",
    "ollama_session",
    "__Host-ollama_session",
    "wos-session",
    "__Secure-next-auth.session-token",
    "next-auth.session-token",
];

/// Perplexity's session cookies, in upstream's preference order.
pub const PERPLEXITY_SESSION_COOKIE_NAMES: &[&str] = &[
    "__Secure-authjs.session-token",
    "authjs.session-token",
    "__Secure-next-auth.session-token",
    "next-auth.session-token",
];

pub const OLLAMA_COOKIE_SIGN_IN: CookieSignInSpec = CookieSignInSpec {
    login_url: "https://ollama.com/signin",
    cookie_url: "https://ollama.com/settings",
    session_cookies: OLLAMA_SESSION_COOKIE_NAMES,
    chunked_session_cookies: &[
        "__Secure-next-auth.session-token",
        "next-auth.session-token",
    ],
    signed_out_paths: &["/signin", "/login"],
};

/// The home page offers sign-in itself, so no path is signed-out only.
pub const PERPLEXITY_COOKIE_SIGN_IN: CookieSignInSpec = CookieSignInSpec {
    login_url: "https://www.perplexity.ai/",
    cookie_url: "https://www.perplexity.ai/",
    session_cookies: PERPLEXITY_SESSION_COOKIE_NAMES,
    chunked_session_cookies: PERPLEXITY_SESSION_COOKIE_NAMES,
    signed_out_paths: &[],
};
