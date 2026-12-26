//! Auto-resume watcher checks: which providers are asked about their lane.

use super::*;
use std::cell::RefCell;

fn settings_with(enabled: &[ProviderId], resume: &[ProviderId]) -> Settings {
    let mut settings = Settings {
        enabled_providers: enabled.iter().map(|id| id.cli_name().to_string()).collect(),
        ..Default::default()
    };
    for id in resume {
        settings.set_auto_resume_after_quota_reset(*id, true);
    }
    settings
}

/// Every subset of {Codex, Claude}.
fn subsets() -> Vec<Vec<ProviderId>> {
    let both = [ProviderId::Codex, ProviderId::Claude];
    (0..4)
        .map(|mask| {
            both.iter()
                .enumerate()
                .filter(|(bit, _)| mask & (1 << bit) != 0)
                .map(|(_, id)| *id)
                .collect()
        })
        .collect()
}

#[test]
fn off_never_asks_for_a_lane() {
    let settings = settings_with(&[ProviderId::Codex, ProviderId::Claude], &[]);
    let asked = RefCell::new(Vec::new());
    let armed = watcher_is_armed(&settings, |id| {
        asked.borrow_mut().push(id);
        true
    });
    assert!(!armed);
    assert!(asked.borrow().is_empty());
    assert!(watcher_interval(&settings).is_none());
}

#[test]
fn only_the_provider_with_the_setting_on_is_asked() {
    let settings = settings_with(
        &[ProviderId::Codex, ProviderId::Claude],
        &[ProviderId::Codex],
    );
    let asked = RefCell::new(Vec::new());
    let armed = watcher_is_armed(&settings, |id| {
        asked.borrow_mut().push(id);
        false
    });
    assert!(!armed);
    assert_eq!(*asked.borrow(), vec![ProviderId::Codex]);
}

#[test]
fn armed_in_the_same_cases_as_before() {
    let providers = [ProviderId::Codex, ProviderId::Claude];
    for enabled in subsets() {
        for resume in subsets() {
            for lane in subsets() {
                let settings = settings_with(&enabled, &resume);
                let expected = providers
                    .iter()
                    .any(|id| enabled.contains(id) && resume.contains(id) && lane.contains(id));
                let armed = watcher_is_armed(&settings, |id| lane.contains(&id));
                assert_eq!(
                    armed, expected,
                    "enabled {enabled:?}, resume {resume:?}, lane {lane:?}"
                );
            }
        }
    }
}
