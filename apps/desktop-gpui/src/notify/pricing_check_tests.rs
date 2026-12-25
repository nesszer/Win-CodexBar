//! DeepSeek pricing checks: when settings are reloaded and when toasts come.

use super::*;
use std::path::Path;
use std::time::SystemTime;

fn load_counted(loads: &Cell<u32>) -> Settings {
    loads.set(loads.get() + 1);
    Settings::default()
}

fn settings_with_deepseek(on: bool) -> Settings {
    Settings {
        enabled_providers: on.then(|| "deepseek".to_string()).into_iter().collect(),
        ..Default::default()
    }
}

/// The toast rule of notify_pricing_transition, applied to one loaded settings value.
fn apply_model(
    stored: &mut Option<&'static str>,
    toasts: &mut Vec<usize>,
    check: usize,
    settings: &Settings,
    period: &'static str,
) {
    if !settings.enabled_providers.contains("deepseek") {
        return;
    }
    if stored.is_some_and(|previous| previous != period) {
        toasts.push(check);
    }
    *stored = Some(period);
}

#[test]
fn unchanged_inputs_load_once() {
    let last = Cell::new(None);
    let loads = Cell::new(0);
    let base = PricingInputs {
        period: "peak",
        settings_changed: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000),
        settings_len: 40,
    };
    assert!(settings_if_changed(&last, Some(base), || load_counted(&loads)).is_some());
    assert_eq!(loads.get(), 1);
    assert!(settings_if_changed(&last, Some(base), || load_counted(&loads)).is_none());
    assert_eq!(loads.get(), 1);

    let new_period = PricingInputs {
        period: "standard",
        ..base
    };
    assert!(settings_if_changed(&last, Some(new_period), || load_counted(&loads)).is_some());
    assert_eq!(loads.get(), 2);

    let new_time = PricingInputs {
        settings_changed: new_period.settings_changed + Duration::from_secs(10),
        ..new_period
    };
    assert!(settings_if_changed(&last, Some(new_time), || load_counted(&loads)).is_some());
    assert_eq!(loads.get(), 3);

    let new_len = PricingInputs {
        settings_len: 41,
        ..new_time
    };
    assert!(settings_if_changed(&last, Some(new_len), || load_counted(&loads)).is_some());
    assert_eq!(loads.get(), 4);
}

#[test]
fn unknown_or_unreadable_settings_load_every_time() {
    let name = "unknown_or_unreadable_settings_load_every_time";
    let last = Cell::new(None);
    let loads = Cell::new(0);
    assert!(settings_if_changed(&last, None, || load_counted(&loads)).is_some());
    assert!(settings_if_changed(&last, None, || load_counted(&loads)).is_some());
    assert_eq!(loads.get(), 2);

    let path = std::env::temp_dir().join(format!("wcb-pricing-{}-{name}.json", std::process::id()));
    std::fs::write(&path, "not json").expect("write settings");
    let unreadable = Settings::load_from_path(Some(&path));
    assert!(unreadable.load_state.is_unreadable_file());
    let inputs = PricingInputs {
        period: "peak",
        settings_changed: SystemTime::UNIX_EPOCH,
        settings_len: 8,
    };
    assert!(settings_if_changed(&last, Some(inputs), || unreadable.clone()).is_some());
    assert!(settings_if_changed(&last, Some(inputs), || unreadable.clone()).is_some());
    std::fs::remove_file(&path).expect("remove settings");
}

#[test]
fn inputs_follow_the_settings_file() {
    let name = "inputs_follow_the_settings_file";
    assert!(pricing_inputs("peak", None).is_none());
    let path = std::env::temp_dir().join(format!("wcb-pricing-{}-{name}.json", std::process::id()));
    let missing: &Path = &path;
    assert!(pricing_inputs("peak", Some(missing)).is_none());

    std::fs::write(&path, "{}").expect("write settings");
    let first = pricing_inputs("peak", Some(&path)).expect("stamp of an existing file");
    assert_eq!(pricing_inputs("peak", Some(&path)), Some(first));

    std::fs::write(&path, r#"{"longer":true}"#).expect("write settings");
    let longer = pricing_inputs("peak", Some(&path)).expect("stamp");
    assert_ne!(longer, first);

    let modified = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .expect("modified time");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open settings")
        .set_modified(modified - Duration::from_secs(10))
        .expect("set modified time");
    let earlier = pricing_inputs("peak", Some(&path)).expect("stamp");
    assert_eq!(earlier.settings_len, longer.settings_len);
    assert_ne!(earlier, longer);
    std::fs::remove_file(&path).expect("remove settings");
}

#[test]
fn toasts_come_at_the_same_checks_as_before() {
    let name = "toasts_come_at_the_same_checks_as_before";
    let path = std::env::temp_dir().join(format!("wcb-pricing-{}-{name}.json", std::process::id()));
    std::fs::write(&path, "not json").expect("write settings");
    let unreadable = Settings::load_from_path(Some(&path));
    assert!(unreadable.load_state.is_unreadable_file());
    let on = settings_with_deepseek(true);
    let off = settings_with_deepseek(false);

    let mut total_toasts = 0;
    for sequence in 0..4096usize {
        let last = Cell::new(None);
        let mut old_stored = None;
        let mut new_stored = None;
        let mut old_toasts = Vec::new();
        let mut new_toasts = Vec::new();
        let mut file_on = None;
        let mut stamp = 0u64;
        for check in 0..4usize {
            let case = (sequence >> (3 * check)) & 7;
            let period = if case & 1 == 0 { "peak" } else { "standard" };
            let file_has_deepseek = case & 2 != 0;
            let load_works = case & 4 != 0;
            if file_on != Some(file_has_deepseek) {
                stamp += 10;
                file_on = Some(file_has_deepseek);
            }
            let inputs = PricingInputs {
                period,
                settings_changed: SystemTime::UNIX_EPOCH + Duration::from_secs(stamp),
                settings_len: if file_has_deepseek { 40 } else { 20 },
            };
            let load = || match (load_works, file_has_deepseek) {
                (false, _) => unreadable.clone(),
                (true, true) => on.clone(),
                (true, false) => off.clone(),
            };

            let old_settings = load();
            apply_model(
                &mut old_stored,
                &mut old_toasts,
                check,
                &old_settings,
                period,
            );
            if let Some(settings) = settings_if_changed(&last, Some(inputs), load) {
                apply_model(&mut new_stored, &mut new_toasts, check, &settings, period);
            }
        }
        assert_eq!(new_toasts, old_toasts, "sequence {sequence}");
        total_toasts += old_toasts.len();
    }
    assert!(total_toasts > 0, "the sequences must toast at least once");
    std::fs::remove_file(&path).expect("remove settings");
}
