//! About pane: the Tauri About tab (surfaces/settings/tabs/AboutTab.tsx) and its acknowledgements
//! sub-view (AcknowledgementsView.tsx). Update state lives in about/updater.rs and the bundled
//! third-party notices in about/acknowledgements.rs.

mod acknowledgements;
mod updater;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use codexbar::locale::LocaleKey as K;
use codexbar::settings::{Settings, UpdateChannel};
use codexbar::updater::UpdateState;
use rune::tok::TextStyle;
use rune::{Cx, El, Tx, col, row, text};
use rune_kit::Kit;
use tokio::sync::watch;

use crate::settings::{SettingsWin, ui};
use updater::{Status, UpdateStore};

const APP_VERSION: &str = "0.87.0";
const BUILD_DATE: Option<&str> = option_env!("CODEXBAR_BUILD_DATE");
const REPO_URL: &str = "https://github.com/nesszer/Win-CodexBar";
const WEBSITE_URL: &str = "https://codexbar.app";
const ORIGINAL_URL: &str = "https://github.com/steipete/CodexBar";
const ISSUE_URL: &str =
    "https://github.com/nesszer/Win-CodexBar/issues/new?labels=bug&template=bug_report.yml";
const AUTO_CHECK_DELAY: Duration = Duration::from_secs(2);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
static AUTO_CHECK_STARTED: AtomicBool = AtomicBool::new(false);

/// This pane's own UI state (acknowledgements view, expanded rows, last link error, update store).
#[derive(Default)]
pub struct State {
    pub ack_open: bool,
    pub ack_expanded: BTreeSet<usize>,
    pub link_error: Option<String>,
    pub updates: UpdateStore,
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    ensure_auto_check();
    if s.panes.about.ack_open {
        return acknowledgements_page(s);
    }
    col()
        .key("about-pane")
        .gap(16.0)
        .child(hero(s))
        .child(updates_group(s, k, layer))
        .child(links_group(s))
        .child(copyright(s))
}

fn hero(s: &SettingsWin) -> El {
    let p = ui::pal();
    let mut hero = col()
        .key("about-hero")
        .gap(4.0)
        .center()
        .child(
            text(s.t(K::AppName))
                .font(TextStyle::new(20.0, 600.0))
                .color(p.text),
        )
        .child(
            text(format!("{} {APP_VERSION}", s.t(K::Version)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2),
        );
    if let Some(date) = BUILD_DATE {
        hero = hero.child(
            text(s.tf(K::AboutBuilt, &[date]))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2),
        );
    }
    hero
}

fn updates_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let p = ui::pal();
    let settings: &Settings = &s.settings;
    let store = &s.panes.about.updates;
    let auto_help = s.t(K::AutoDownloadUpdatesHelper);
    let auto_download = ui::field(
        "about-auto-download",
        &s.t(K::AutoDownloadUpdates),
        Some(&auto_help),
        ui::toggle(
            "about-auto-download-switch",
            settings.auto_download_updates,
            set_auto_download,
        ),
    );
    let channel_help = s.t(K::UpdateChannelChoiceHelper);
    let channel_options = vec![
        ("stable".to_owned(), s.t(K::UpdateChannelStableOption)),
        ("beta".to_owned(), s.t(K::UpdateChannelBetaOption)),
    ];
    let current = match settings.update_channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    };
    let channel = ui::field(
        "about-update-channel",
        &s.t(K::UpdateChannelChoice),
        Some(&channel_help),
        ui::select(
            k,
            layer,
            "about-update-channel-select",
            &channel_options,
            current,
            set_channel,
        ),
    );
    let check_label = if matches!(store.status, Status::Checking) {
        s.t(K::AboutChecking)
    } else {
        s.t(K::AboutCheckForUpdates)
    };
    let version = row()
        .key("about-version")
        .h(28.0)
        .center_y()
        .justify_between()
        .child(
            text(format!("{} {APP_VERSION}", s.t(K::Version)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text),
        )
        .child(ui::button(
            "about-check",
            &check_label,
            false,
            check_clicked,
        ));
    let mut fields = vec![auto_download, channel, version];
    fields.extend(update_status(s));
    ui::group("about-updates", Some(&s.t(K::UpdatesTitle)), fields, None)
}

/// The status line under the version row; None while idle and never checked, or while checking.
fn update_status(s: &SettingsWin) -> Option<El> {
    let p = ui::pal();
    let store = &s.panes.about.updates;
    let info = store.info.as_ref();
    let (message, action) = match &store.status {
        Status::Idle if store.has_checked => (s.t(K::AboutUpToDate), None),
        Status::Idle | Status::Checking => return None,
        Status::Available(version) => {
            let message = s.tf(K::UpdateAvailableMessage, &[version.as_str()]);
            let action = match info {
                Some(info) if info.supports_auto_download() => ui::button(
                    "about-download",
                    &s.t(K::BannerDownloadButton),
                    true,
                    download_clicked,
                ),
                _ => ui::button(
                    "about-view-release",
                    &s.t(K::BannerViewRelease),
                    false,
                    open_release,
                ),
            };
            (message, Some(action))
        }
        Status::Downloading(progress) => (
            format!("{} {:.0}%", s.t(K::UpdateDownloading), progress * 100.0),
            None,
        ),
        Status::Ready(_) => {
            let action = match info {
                Some(info) if info.supports_auto_apply() => ui::button(
                    "about-install",
                    &s.t(K::BannerInstallRestart),
                    true,
                    install_clicked,
                ),
                _ => ui::button(
                    "about-view-release",
                    &s.t(K::BannerViewRelease),
                    false,
                    open_release,
                ),
            };
            (s.t(K::UpdateReady), Some(action))
        }
        Status::Error(error) => (format!("{} {error}", s.t(K::ErrorPrefix)), None),
    };
    let mut status = col().key("about-status").gap(8.0).child(
        text(message)
            .font(TextStyle::new(12.0, 400.0))
            .color(p.text_2),
    );
    if let Some(action) = action {
        status = status.child(action);
    }
    Some(status)
}

fn links_group(s: &SettingsWin) -> El {
    let rows = vec![
        link_row("about-link-github", s.t(K::AboutLinkGitHub), REPO_URL),
        link_row("about-link-website", s.t(K::AboutLinkWebsite), WEBSITE_URL),
        link_row(
            "about-link-original",
            s.t(K::AboutLinkOriginalProject),
            ORIGINAL_URL,
        ),
        link_row("about-link-issue", s.t(K::SubmitIssue), ISSUE_URL),
        ack_row(s.t(K::AboutLinkAcknowledgements)),
    ];
    let footer = s
        .panes
        .about
        .link_error
        .as_deref()
        .map(|error| error_line(s, error));
    ui::group("about-links", Some(&s.t(K::SectionLinks)), rows, footer)
}

fn link_row(key: &str, label: String, url: &'static str) -> El {
    let p = ui::pal();
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center_y()
        .justify_between()
        .radius(6.0)
        .fill(ui::tint(0.06))
        .on_press(move |s: &mut SettingsWin, _tx: &mut Tx| open_link(s, url))
        .child(text(label).font(TextStyle::new(12.0, 400.0)).color(p.text))
        .child(text("↗").font(TextStyle::new(12.0, 400.0)).color(p.text_2))
}

fn ack_row(label: String) -> El {
    let p = ui::pal();
    row()
        .key("about-link-acknowledgements")
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center_y()
        .justify_between()
        .radius(6.0)
        .fill(ui::tint(0.06))
        .on_press(|s: &mut SettingsWin, _tx: &mut Tx| {
            s.panes.about.ack_open = true;
            s.panes.about.link_error = None;
        })
        .child(text(label).font(TextStyle::new(12.0, 400.0)).color(p.text))
        .child(text("›").font(TextStyle::new(12.0, 400.0)).color(p.text_2))
}

fn copyright(s: &SettingsWin) -> El {
    let p = ui::pal();
    row()
        .key("about-copyright")
        .center_y()
        .child(
            text(format!("{} ", s.t(K::AboutCopyrightBefore)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2),
        )
        .child(
            row()
                .key("about-copyright-link")
                .role("button")
                .focusable(true)
                .on_press(move |s: &mut SettingsWin, _tx: &mut Tx| open_link(s, ORIGINAL_URL))
                .child(
                    text(s.t(K::AppName))
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.accent),
                ),
        )
        .child(
            text(format!(" {}", s.t(K::AboutCopyrightAfter)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2),
        )
}

fn acknowledgements_page(s: &SettingsWin) -> El {
    let p = ui::pal();
    let back = row()
        .key("about-ack-back")
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(6.0)
        .fill(ui::tint(0.06))
        .on_press(|s: &mut SettingsWin, _tx: &mut Tx| s.panes.about.ack_open = false)
        .child(
            text(format!("‹ {}", s.t(K::TabAbout)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text),
        );
    let mut footer = col().key("about-ack-footer").gap(6.0).child(
        text(s.t(K::AcknowledgementsFooter))
            .font(TextStyle::new(12.0, 400.0))
            .color(p.text_2),
    );
    if let Some(error) = &s.panes.about.link_error {
        footer = footer.child(error_line(s, error));
    }
    let fields: Vec<El> = match acknowledgements::load() {
        Ok(acks) => acks
            .iter()
            .enumerate()
            .map(|(index, ack)| ack_entry(s, index, ack))
            .collect(),
        Err(error) => vec![error_line(s, error)],
    };
    let group = ui::group(
        "about-acknowledgements",
        Some(&s.t(K::AboutLinkAcknowledgements)),
        fields,
        Some(footer),
    );
    col()
        .key("about-acknowledgements")
        .gap(16.0)
        .child(back)
        .child(group)
}

fn ack_entry(s: &SettingsWin, index: usize, ack: &acknowledgements::Ack) -> El {
    let p = ui::pal();
    let summary = acknowledgements::author_summary(&ack.authors, &s.t(K::AcknowledgementsOthers));
    let header = row()
        .key(format!("about-ack-{index}"))
        .role("button")
        .focusable(true)
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(ui::tint(0.06))
        .on_press(move |s: &mut SettingsWin, _tx: &mut Tx| toggle_ack(s, index))
        .child(
            col()
                .gap(2.0)
                .child(
                    text(ack.name.clone())
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.text),
                )
                .child(
                    text(summary)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.text_2),
                )
                .child(
                    text(ack.license.clone())
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.text_2),
                ),
        );
    let mut entry = col()
        .key(format!("about-ack-entry-{index}"))
        .gap(4.0)
        .child(header);
    if s.panes.about.ack_expanded.contains(&index) {
        entry = entry.child(ack_details(s, index, ack));
    }
    entry
}

fn ack_details(s: &SettingsWin, index: usize, ack: &acknowledgements::Ack) -> El {
    let p = ui::pal();
    let heading = |label: String| {
        text(label)
            .font(TextStyle::new(11.0, 600.0))
            .color(p.text_2)
    };
    let authors_label = if ack.authors.len() == 1 {
        K::AcknowledgementsAuthor
    } else {
        K::AcknowledgementsAuthors
    };
    let mut details = col()
        .key(format!("about-ack-details-{index}"))
        .gap(6.0)
        .px(10.0)
        .py(6.0)
        .child(heading(s.t(authors_label)))
        .child(
            text(ack.authors.join(", "))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text),
        );
    if !ack.url.is_empty() {
        details = details
            .child(heading(s.t(K::AboutLinkWebsite)))
            .child(link_button(
                format!("about-ack-{index}-url"),
                ack.url.clone(),
            ));
    }
    details = details.child(heading(s.t(K::AcknowledgementsLicense)));
    if ack.notices.is_empty() {
        for id in acknowledgements::spdx_ids(&ack.license) {
            let url = acknowledgements::spdx_url(&id);
            details = details.child(link_button(format!("about-ack-{index}-{id}"), url));
        }
    } else {
        for notice in &ack.notices {
            details = details.child(
                text(notice.text.clone())
                    .font(TextStyle::new(10.0, 400.0))
                    .color(p.text_2),
            );
        }
    }
    details
}

fn link_button(key: String, url: String) -> El {
    let p = ui::pal();
    let label = url.clone();
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(6.0)
        .fill(ui::tint(0.06))
        .on_press(move |s: &mut SettingsWin, _tx: &mut Tx| open_link(s, &url))
        .child(
            text(label)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.accent),
        )
}

fn error_line(s: &SettingsWin, error: &str) -> El {
    let p = ui::pal();
    col().key("about-error").role("alert").child(
        text(format!("{} {error}", s.t(K::ErrorPrefix)))
            .font(TextStyle::new(12.0, 400.0))
            .color(p.error),
    )
}

fn toggle_ack(s: &mut SettingsWin, index: usize) {
    let expanded = &mut s.panes.about.ack_expanded;
    if !expanded.remove(&index) {
        expanded.insert(index);
    }
}

fn set_auto_download(s: &mut SettingsWin, on: bool) {
    s.update(move |settings: &mut Settings| settings.auto_download_updates = on);
}

fn set_channel(s: &mut SettingsWin, id: &str) {
    let channel = if id == "beta" {
        UpdateChannel::Beta
    } else {
        UpdateChannel::Stable
    };
    s.update(move |settings: &mut Settings| settings.update_channel = channel);
}

fn open_link(s: &mut SettingsWin, url: &str) {
    s.panes.about.link_error = open_url(url).err();
}

#[cfg(windows)]
fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(not(windows))]
fn open_url(url: &str) -> Result<(), String> {
    eprintln!("opening {url} is Windows-only in this build");
    Ok(())
}

fn ensure_auto_check() {
    let Some(h) = super::handle() else {
        return;
    };
    if AUTO_CHECK_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(AUTO_CHECK_DELAY);
        h.update(|s: &mut SettingsWin, _tx: &mut Tx| start_check(s));
    });
}

fn start_check(s: &mut SettingsWin) {
    let Some(h) = super::handle() else {
        return;
    };
    if !s.panes.about.updates.begin_check() {
        return;
    }
    let channel = s.settings.update_channel;
    std::thread::spawn(move || {
        let result = updater::check_blocking(channel);
        h.update(move |s: &mut SettingsWin, _tx: &mut Tx| {
            s.panes.about.updates.finish_check(result);
            if s.panes
                .about
                .updates
                .auto_download_due(s.settings.auto_download_updates)
            {
                start_download(s);
            }
        });
    });
}

fn start_download(s: &mut SettingsWin) {
    let Some(h) = super::handle() else {
        return;
    };
    let info = match s.panes.about.updates.begin_download() {
        Ok(info) => info,
        Err(error) => {
            s.panes.about.updates.fail(error);
            return;
        }
    };
    let (progress_tx, progress_rx) = watch::channel(UpdateState::Downloading(0.0));
    let poll = h.clone();
    std::thread::spawn(move || {
        while progress_rx.has_changed().is_ok() {
            std::thread::sleep(PROGRESS_INTERVAL);
            let progress = match &*progress_rx.borrow() {
                UpdateState::Downloading(value) => Some(*value),
                _ => None,
            };
            if let Some(value) = progress {
                poll.update(move |s: &mut SettingsWin, _tx: &mut Tx| {
                    s.panes.about.updates.set_progress(value);
                });
            }
        }
    });
    std::thread::spawn(move || {
        let result = updater::download_blocking(&info, progress_tx);
        h.update(move |s: &mut SettingsWin, _tx: &mut Tx| {
            s.panes.about.updates.finish_download(result);
        });
    });
}

fn install_update(s: &mut SettingsWin) {
    let (path, sha256) = match s.panes.about.updates.ready_install() {
        Ok(ready) => ready,
        Err(error) => {
            s.panes.about.updates.fail(error);
            return;
        }
    };
    let Some(h) = super::handle() else {
        return;
    };
    std::thread::spawn(move || {
        let result = updater::apply_blocking(&path, &sha256);
        h.update(move |s: &mut SettingsWin, tx: &mut Tx| match result {
            Ok(()) => tx.quit(),
            Err(error) => s.panes.about.updates.fail(error),
        });
    });
}

fn check_clicked(s: &mut SettingsWin, _tx: &mut Tx) {
    start_check(s);
}

fn download_clicked(s: &mut SettingsWin, _tx: &mut Tx) {
    start_download(s);
}

fn install_clicked(s: &mut SettingsWin, _tx: &mut Tx) {
    install_update(s);
}

fn open_release(s: &mut SettingsWin, _tx: &mut Tx) {
    let url = s
        .panes
        .about
        .updates
        .info
        .as_ref()
        .map(|info| info.release_url.clone());
    if let Some(url) = url {
        open_link(s, &url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_version_has_major_and_minor() {
        assert!(APP_VERSION.split('.').count() >= 2);
    }
}
