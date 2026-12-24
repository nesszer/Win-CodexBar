//! Per-provider limit-reset detector declarations (upstream CodexBar 0.74.1,
//! `UsageStore+LimitResetCelebration.swift`). Core dispatches on these through
//! `crate::core::provider::pace_dispatch::limit_reset_policy`; a provider
//! without a specific rule uses [`ProviderLimitResetPolicy::DEFAULT`].

use crate::core::{MissingIdentityRule, ProviderLimitResetPolicy, WeeklyResetRule};

/// Limit reset detection (upstream `UsageStore+LimitResetCelebration.swift`):
/// after a weekly reset, two above-threshold samples must confirm recovery
/// before the lane re-arms, and identity-less samples need a second low sample.
pub const CLAUDE_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy {
    supported: true,
    weekly: WeeklyResetRule::RecoveryObservations { count: 2 },
    missing_identity: MissingIdentityRule::Track {
        requires_low_confirmation: true,
    },
};

/// Limit reset detection (upstream `UsageStore+LimitResetCelebration.swift`):
/// a weekly reset needs a known boundary that advanced, and samples without an
/// owner key are not tracked.
pub const CODEX_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy {
    supported: true,
    weekly: WeeklyResetRule::AdvancedBoundary {
        reset_threshold_percent: 5.0,
        requires_previous_boundary: true,
    },
    missing_identity: MissingIdentityRule::Skip,
};

/// Usage history cannot back a limit reset detector (upstream excludes this
/// provider from plan-utilization history).
pub const TINYAPI_LIMIT_RESET_POLICY: ProviderLimitResetPolicy =
    ProviderLimitResetPolicy::UNSUPPORTED;

/// Usage history cannot back a limit reset detector (upstream excludes this
/// provider from plan-utilization history).
pub const XAPI_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy::UNSUPPORTED;

/// Usage history cannot back a limit reset detector (upstream excludes this
/// provider from plan-utilization history).
pub const LANGDOCK_LIMIT_RESET_POLICY: ProviderLimitResetPolicy =
    ProviderLimitResetPolicy::UNSUPPORTED;

/// Usage history cannot back a limit reset detector (upstream excludes this
/// provider from plan-utilization history).
pub const EXA_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy::UNSUPPORTED;

/// Limit reset detection (upstream `UsageStore+LimitResetCelebration.swift`,
/// #4923): a weekly reset counts only on a high-to-low crossing after the
/// previously observed boundary has elapsed, with a later boundary that was
/// not already announced; transient zero readings before rollover do not
/// count.
pub const GROK_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy {
    supported: true,
    weekly: WeeklyResetRule::ElapsedBoundary,
    missing_identity: MissingIdentityRule::Track {
        requires_low_confirmation: false,
    },
};

/// Limit reset detection (upstream `UsageStore+LimitResetCelebration.swift`):
/// a weekly reset counts on a high-to-low crossing once the previously observed
/// boundary has elapsed, and only for a later boundary that lies after the
/// observation and was not already announced. A lane with no boundary on either
/// side still counts the crossing.
pub const ANTIGRAVITY_LIMIT_RESET_POLICY: ProviderLimitResetPolicy = ProviderLimitResetPolicy {
    supported: true,
    weekly: WeeklyResetRule::ElapsedFutureBoundary,
    missing_identity: MissingIdentityRule::Track {
        requires_low_confirmation: false,
    },
};
