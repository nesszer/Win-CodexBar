//! Named extra metric declarations: the extra rate windows a provider offers
//! as menu-bar metrics (upstream 0.73.0 #4269, `menuBarMetrics.namedExtras`).
//! [`ProviderId::named_extra_metrics`](crate::core::ProviderId::named_extra_metrics)
//! dispatches on these statics, and each provider's
//! `Provider::named_extra_metrics` returns the same slice so the two cannot
//! drift.

use crate::core::{NamedExtraMetric, ProviderId};

/// Cursor Grok Bot extra-window id.
pub const CURSOR_GROK_BOT_WINDOW_ID: &str = "cursor-grok-bot";
/// Cursor Grok Bot window title.
pub const CURSOR_GROK_BOT_TITLE: &str = "Grok Bot";
/// Cursor primary label once the shared weekly pool drives the main meter.
pub const CURSOR_SHARED_WEEKLY_POOL_LABEL: &str = "Weekly";

/// Grok Bot is Cursor's named extra allowance (upstream 0.73.0 #4269). A
/// unified weekly pool replaces the Grok Bot extra, and a saved Grok Bot
/// choice reads that pool (upstream `CursorProviderDescriptor.menuBarExtras`).
pub static CURSOR_NAMED_EXTRA_METRICS: &[NamedExtraMetric] = &[NamedExtraMetric {
    id: CURSOR_GROK_BOT_WINDOW_ID,
    label: CURSOR_GROK_BOT_TITLE,
    promoted_primary_label: Some(CURSOR_SHARED_WEEKLY_POOL_LABEL),
}];

/// Perplexity organization credit pool extra-window id (upstream 0.83.0,
/// upstream #4828).
pub const PERPLEXITY_ORG_CREDITS_WINDOW_ID: &str = "org-credits";
/// Perplexity organization pool window title.
pub const PERPLEXITY_ORG_CREDITS_TITLE: &str = "Organization";

/// The organization pool can be chosen as the menu bar metric.
pub static PERPLEXITY_NAMED_EXTRA_METRICS: &[NamedExtraMetric] = &[NamedExtraMetric {
    id: PERPLEXITY_ORG_CREDITS_WINDOW_ID,
    label: PERPLEXITY_ORG_CREDITS_TITLE,
    promoted_primary_label: None,
}];

/// Named extra metric declarations for `id`; empty for providers that declare
/// none.
pub fn named_extra_metrics(id: ProviderId) -> &'static [NamedExtraMetric] {
    match id {
        ProviderId::Cursor => CURSOR_NAMED_EXTRA_METRICS,
        ProviderId::Perplexity => PERPLEXITY_NAMED_EXTRA_METRICS,
        _ => &[],
    }
}
