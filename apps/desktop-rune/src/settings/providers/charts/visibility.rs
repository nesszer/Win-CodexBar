//! Usage item visibility: which of the provider's windows show up in the menu and the tray.

use codexbar::core::ProviderId;
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{El, col, row, text};

use super::labels::PROVIDER_LABEL_KEYS;
use crate::panel::model::{Lane, providers_from_values};
use crate::settings::SettingsWin;
use crate::settings::ui;

/// Visibility group for the provider's windows, or None when it has none.
pub fn group(s: &SettingsWin, id: ProviderId) -> Option<El> {
    let provider = providers_from_values(&s.providers)
        .into_iter()
        .find(|p| p.id == id.cli_name())?;
    let mut items: Vec<(String, String)> = Vec::new();
    for window in &provider.windows {
        let key = match window.lane {
            Lane::Primary => "primary",
            Lane::Secondary => "secondary",
            Lane::Tertiary if window.label == "Model-specific" => "model-specific",
            Lane::Tertiary => "tertiary",
        };
        if items.iter().any(|(existing, _)| existing == key) {
            continue;
        }
        items.push((key.to_string(), localize(s, &window.label)));
    }
    if items.is_empty() {
        return None;
    }
    let hidden = s.settings.hidden_usage_item_ids(id);
    let mut lines: Vec<El> = items
        .into_iter()
        .map(|(key, label)| {
            let visible = !hidden.contains(&key);
            let toggle_key = key.clone();
            row()
                .gap(8.0)
                .py(4.0)
                .focusable(true)
                .role("checkbox")
                .checked(visible)
                .children(vec![
                    check_box(visible),
                    text(label)
                        .font(TextStyle::new(12.5, 400.0))
                        .color(ui::pal().text),
                ])
                .on_press(move |s: &mut SettingsWin| toggle(s, id, toggle_key.clone()))
        })
        .collect();
    lines.push(restore_row(s, id, !hidden.is_empty()));
    let title = s.t(K::ProviderVisibleUsageItems);
    let footer = ui::note(&s.t(K::ProviderVisibleUsageItemsFooter));
    Some(ui::group(
        "visibility",
        Some(title.as_str()),
        vec![col().gap(8.0).children(lines)],
        Some(footer),
    ))
}

fn check_box(on: bool) -> El {
    let pal = ui::pal();
    let outline = if on { pal.accent } else { pal.text_2 };
    let boxed = row().size(14.0, 14.0).radius(3.0).border(1.0, outline);
    if on {
        boxed
            .fill(pal.accent)
            .child(row().size(6.0, 6.0).radius(3.0).fill(pal.bg))
    } else {
        boxed
    }
}

fn restore_row(s: &SettingsWin, id: ProviderId, any_hidden: bool) -> El {
    let button = text(s.t(K::ProviderRestoreDefaults))
        .font(TextStyle::new(12.0, 500.0))
        .color(ui::pal().text)
        .px(10.0)
        .py(4.0)
        .radius(6.0)
        .fill(ui::tint(0.1))
        .opacity(if any_hidden { 1.0 } else { 0.5 })
        .focusable(true)
        .role("button")
        .on_press(move |s: &mut SettingsWin| {
            s.update(move |cfg| cfg.set_hidden_usage_item_ids(id, Vec::new()));
        });
    row().children(vec![row().grow(1.0), button])
}

/// Flips one item key in the hidden list and saves the sorted list.
fn toggle(s: &mut SettingsWin, id: ProviderId, key: String) {
    let mut ids = s.settings.hidden_usage_item_ids(id);
    match ids.iter().position(|existing| *existing == key) {
        Some(index) => {
            ids.remove(index);
        }
        None => ids.push(key),
    }
    ids.sort();
    s.update(move |cfg| cfg.set_hidden_usage_item_ids(id, ids));
}

fn localize(s: &SettingsWin, label: &str) -> String {
    let lower = label.to_lowercase();
    PROVIDER_LABEL_KEYS
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(_, key)| s.t(*key))
        .unwrap_or_else(|| label.to_string())
}
