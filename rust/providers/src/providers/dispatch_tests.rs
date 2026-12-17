//! Dispatch tests that need real provider instances. They live beside the
//! providers so `core` never has to name `crate::providers`.

use crate::core::ProviderId;
use crate::providers::instantiate_provider;

#[test]
fn named_extra_metrics_are_the_provider_declarations_on_every_call() {
    for id in ProviderId::all() {
        let first = id.named_extra_metrics();
        let second = id.named_extra_metrics();
        assert!(std::ptr::eq(first, second), "{id:?}");
        assert_eq!(
            first,
            instantiate_provider(*id).named_extra_metrics(),
            "{id:?}"
        );
    }
    assert_eq!(
        ProviderId::Perplexity
            .named_extra_metric("org-credits")
            .map(|metric| metric.label),
        Some("Organization")
    );
}

#[test]
fn only_workbuddy_accepts_a_manual_user_agent() {
    for id in ProviderId::all() {
        assert_eq!(
            instantiate_provider(*id).accepts_manual_user_agent(),
            *id == ProviderId::WorkBuddy,
            "{id:?}"
        );
    }
}

#[test]
fn instantiated_provider_metadata_matches_the_registry() {
    for &id in ProviderId::all() {
        let provider = instantiate_provider(id);
        assert_eq!(provider.id(), id);
        assert_eq!(
            format!("{:?}", provider.metadata()),
            format!("{:?}", id.metadata()),
            "{id:?}"
        );
    }
}
