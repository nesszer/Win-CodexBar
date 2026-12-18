//! Providers pane JetBrains credentials: detected IDE config folders, the custom IDE base path and the refresh action. Owned by piece C3. Ported from the GPUI providers pane (credentials_dispatcher/jetbrains.rs); Tauri: credentials/JetBrainsCreds.tsx.

use super::gemini_cli::reveal;
use super::*;

pub(super) fn section(s: &SettingsWin, id: ProviderId, k: &Kit) -> El {
    let saved = s.settings.jetbrains_ide_base_path().to_string();
    let found = credentials(s)
        .jetbrains_found
        .get(id)
        .cloned()
        .unwrap_or_else(codexbar::host::session::jetbrains_detected_ide_paths);
    let entries = ide_entries(&saved, &found);
    let live = current_text(s, id);
    let live = live.trim();
    let detected = entries.iter().any(|(_, _, found)| *found) || !live.is_empty();
    let status = if detected {
        s.t(K::CredsStatusDetected)
    } else {
        s.t(K::CredsStatusNotDetected)
    };
    let helper = if let Some((_, path, _)) = entries.iter().find(|(_, _, found)| *found) {
        format!(
            "{} {}.",
            s.t(K::CredsJetBrainsHelperDetectedPrefix),
            path.display()
        )
    } else if !live.is_empty() {
        format!("{} {live}.", s.t(K::CredsJetBrainsHelperCustomPrefix))
    } else {
        s.t(K::CredsJetBrainsHelperMissing)
    };

    let mut detection = col().w(320.0).gap(8.0).child(status_text(&status));
    for (index, (name, path, found)) in entries.iter().enumerate() {
        let caption = if *found {
            s.t(K::CredsStatusDetected)
        } else {
            s.t(K::CredsStatusNotDetected)
        };
        let details = col()
            .gap(2.0)
            .child(
                text(name)
                    .font(TextStyle::new(12.5, 600.0))
                    .color(ui::pal().text),
            )
            .child(status_text(&path.display().to_string()).wrap_anywhere())
            .child(status_text(&caption).wrap_anywhere())
            .child(open_button(index, path, &s.t(K::CredsOpenFolderAction)));
        detection = detection.child(details);
    }
    let detection =
        detection
            .child(status_text(&helper).wrap_anywhere())
            .child(row().gap(8.0).child(ui::button(
                "jetbrains-refresh",
                &s.t(K::CredsRefreshDetectionAction),
                false,
                refresh_jetbrains,
            )));
    let detection_field = ui::field(
        "provider-jetbrains-field",
        &s.t(K::CredsJetBrainsLabel),
        None,
        detection,
    );
    let path_field = path_field(s, id, k);
    ui::group(
        "provider-jetbrains-group",
        Some(&s.t(K::CredentialsSectionTitle)),
        vec![detection_field, path_field],
        None,
    )
}

fn path_field(s: &SettingsWin, id: ProviderId, k: &Kit) -> El {
    let blank = TextEdit::new(s.settings.jetbrains_ide_base_path().to_string());
    let draft = credentials(s).jetbrains_path.get(id).unwrap_or(&blank);
    let input = TextInput::new(draft)
        .placeholder(&s.t(K::CredsJetBrainsCustomPathPlaceholder))
        .on_edit(jetbrains_text)
        .on_submit(save_jetbrains_path)
        .build(k)
        .key("jetbrains-path-input");
    let valid = is_valid_ide_base(&current_text(s, id));
    let save = ui::button(
        "jetbrains-path-save",
        &s.t(K::CredsSavePathAction),
        true,
        save_jetbrains_path,
    )
    .disabled(!valid);
    let control = col()
        .gap(8.0)
        .child(input)
        .child(row().gap(8.0).child(save));
    ui::field(
        "provider-jetbrains-path-field",
        &s.t(K::CredsJetBrainsCustomPathLabel),
        None,
        control,
    )
}

fn open_button(index: usize, path: &Path, label: &str) -> El {
    let owned = path.to_path_buf();
    el().key(format!("jetbrains-open-{index}"))
        .role("button")
        .label(label)
        .focusable(true)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(ui::tint(0.08))
        .hover(ui::tint(0.14))
        .on_press(move |_s: &mut SettingsWin, _tx: &mut Tx| open_path(&owned))
        .child(
            text(label)
                .key("label")
                .font(TextStyle::new(12.5, 600.0))
                .color(ui::pal().text)
                .a11y_hidden(),
        )
}

fn open_path(path: &Path) {
    if let Err(error) = reveal(path) {
        eprintln!("could not open {}: {error}", path.display());
    }
}

fn ide_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Detected IDE folders, then the saved base path when the scan did not find it.
fn ide_entries(saved: &str, found: &[PathBuf]) -> Vec<(String, PathBuf, bool)> {
    let mut entries: Vec<(String, PathBuf, bool)> = found
        .iter()
        .map(|path| (ide_name(path), path.clone(), true))
        .collect();
    let saved = saved.trim();
    if !saved.is_empty() && !found.iter().any(|path| path.as_path() == Path::new(saved)) {
        let path = PathBuf::from(saved);
        entries.push((ide_name(&path), path, false));
    }
    entries
}

fn is_valid_ide_base(value: &str) -> bool {
    let trimmed = value.trim();
    let path = Path::new(trimmed);
    !trimmed.is_empty() && path.is_absolute() && path.is_dir()
}

fn current_text(s: &SettingsWin, id: ProviderId) -> String {
    credentials(s)
        .jetbrains_path
        .get(id)
        .map(|draft| draft.text.clone())
        .unwrap_or_else(|| s.settings.jetbrains_ide_base_path().to_string())
}

fn jetbrains_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    let saved = s.settings.jetbrains_ide_base_path().to_string();
    credentials_mut(s)
        .jetbrains_path
        .get_mut_with(id, || TextEdit::new(saved))
}

fn save_jetbrains_path(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let value = current_text(s, id).trim().to_string();
    if !is_valid_ide_base(&value) {
        return;
    }
    credentials_mut(s).jetbrains_path.set(id, None);
    s.update(|settings| {
        settings.set_jetbrains_ide_base_path(value);
    });
}

fn refresh_jetbrains(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    credentials_mut(s).jetbrains_found.set(
        id,
        Some(codexbar::host::session::jetbrains_detected_ide_paths()),
    );
}
