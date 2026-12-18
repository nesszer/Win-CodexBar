//! `codexbar serve` arguments, shared with the app-managed HTTP server
//! configuration (`http_server.json`) which builds the same in-process server.

use clap::Args;

#[derive(Args, Debug, Clone)]
pub struct ServeArgs {
    /// Local HTTP port
    #[arg(long, default_value = "8080")]
    pub port: u16,

    /// IPv4 bind address or localhost (default: 127.0.0.1)
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,

    /// Response cache TTL in seconds
    #[arg(long = "refresh-interval", default_value = "60")]
    pub refresh_interval: u64,

    /// Seconds a /usage or /cost request may take. A provider still running
    /// at 0.8 of it becomes a "timed out" row (its fetch carries on for the
    /// next request); past the whole timeout the route answers 504. 0, the
    /// default, waits for every provider. Capped at 86400.
    #[arg(
        long = "request-timeout",
        default_value = "0",
        value_name = "SECONDS",
        allow_negative_numbers = true
    )]
    pub request_timeout: f64,

    /// Bearer token for data, dashboard snapshot, and enabled metrics routes
    /// (prefer CODEXBAR_DASHBOARD_TOKEN)
    #[arg(long = "dashboard-token", env = "CODEXBAR_DASHBOARD_TOKEN")]
    pub dashboard_token: Option<String>,

    /// Enable the Prometheus text endpoint at /metrics
    #[arg(long = "metrics", default_value_t = false)]
    pub metrics: bool,

    /// Accept sending the dashboard token over cleartext HTTP on a non-loopback host
    #[arg(long = "allow-plain-http", default_value_t = false)]
    pub allow_plain_http: bool,

    /// Dashboard snapshot identity detail: redacted or full. When omitted,
    /// the identity follows the app's "hide personal info" setting per
    /// request (upstream 0.50.1 #2960).
    #[arg(long, value_parser = ["redacted", "full"])]
    pub identity: Option<String>,

    /// Include all local accounts in dashboard snapshots: every configured
    /// token account, with neutral labels and no identity unless --identity
    /// is set. /usage expands the same accounts per request with
    /// `?allAccounts=true`; without it /usage keeps one row per provider.
    #[arg(long = "all-accounts", default_value_t = false)]
    pub all_accounts: bool,
}
