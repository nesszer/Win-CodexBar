//! About pane (apps/desktop-tauri/src/surfaces/settings/tabs/AboutTab.tsx).
//!
//! Ported: the hero (app name and "Version X"); the Updates group (auto-download
//! switch, channel select, check button, and the status rows: checking, available,
//! downloading with percent, ready, error, up to date); the Links group (GitHub,
//! Website, Original project, Submit an Issue, each opened with cx.open_url); the
//! Acknowledgements row, which shows a caption instead of its page; the copyright
//! line, whose app name opens the original project. The update state machine is in
//! about_pane/updater.rs.
//!
//! Not ported: the app icon, the tagline, the build date, the link-error footer,
//! the Acknowledgements page, and the periodic background update check (checks run
//! only on click). The version is the codexbar crate version. The app does not exit
//! after the installer starts.

mod updater;

use std::time::Duration;

use codexbar::settings::UpdateChannel;
use codexbar::updater::UpdateState;
use tokio::sync::watch;

use super::switcher_dialog::SwitcherState;
use super::*;
use updater::{Status, UpdateStore};

const REPO_URL: &str = "https://github.com/nesszer/Win-CodexBar";
const WEBSITE_URL: &str = "https://codexbar.app";
const ORIGINAL_URL: &str = "https://github.com/steipete/CodexBar";
const ISSUE_URL: &str =
    "https://github.com/nesszer/Win-CodexBar/issues/new?labels=bug&template=bug_report.yml";
const ACK_CAPTION: &str = "Acknowledgements are not ported to GPUI yet.";

pub(crate) struct AboutState {
    pub(crate) updates: UpdateStore,
    pub(crate) ack_open: bool,
    /// Lives here because settings_window.rs has no field for the switcher dialog.
    pub(crate) switcher: SwitcherState,
}

impl AboutState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            updates: UpdateStore::default(),
            ack_open: false,
            switcher: SwitcherState::new(cx),
        }
    }
}

/// The codexbar crate version, read from rust/Cargo.toml at build time.
fn app_version() -> &'static str {
    include_str!("../../../../rust/Cargo.toml")
        .lines()
        .find_map(|line| {
            line.strip_prefix("version = \"")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .unwrap_or("unknown")
}

/// One label/value row of the status block (no field layout, no border).
fn status_row(message: SharedString, color: u32, action: Option<AnyElement>) -> AnyElement {
    div()
        .py(px(10.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .line_height(px(18.2))
                .text_color(rgb(color))
                .child(message),
        )
        .children(action)
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn about_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn about_pane(&self, cx: &mut Context<Self>) -> Div {
        let store = &self.about.updates;
        let busy = matches!(store.status, Status::Checking | Status::Downloading(_));
        let version_line = format!("{} {}", self.t(K::Version), app_version());
        let channel = match self.settings.update_channel {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Beta => "beta",
        };

        let hero = div()
            .py(px(14.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight(650.0))
                    .child(self.t(K::AppName)),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(version_line.clone()),
            );

        let check_label = if matches!(store.status, Status::Checking) {
            self.t(K::AboutChecking)
        } else {
            self.t(K::AboutCheckForUpdates)
        };
        let mut check = Self::button("about-check", check_label, false);
        if !busy {
            check = check.on_click(cx.listener(|this, _, _, cx| this.about_check(cx)));
        }

        let mut update_rows: Vec<AnyElement> = vec![
            Self::field(
                self.t(K::AutoDownloadUpdates),
                Some(self.t(K::AutoDownloadUpdatesHelper)),
                self.toggle(
                    "about-auto-download",
                    self.settings.auto_download_updates,
                    |this, on, cx| this.update(cx, |s| s.auto_download_updates = on),
                    cx,
                ),
            ),
            Self::field(
                self.t(K::UpdateChannelChoice),
                Some(self.t(K::UpdateChannelChoiceHelper)),
                self.select(
                    "about-channel",
                    vec![
                        ("stable".to_string(), self.t(K::UpdateChannelStableOption)),
                        ("beta".to_string(), self.t(K::UpdateChannelBetaOption)),
                    ],
                    channel,
                    |this, v, cx| {
                        let next = if v == "beta" {
                            UpdateChannel::Beta
                        } else {
                            UpdateChannel::Stable
                        };
                        this.update(cx, |s| s.update_channel = next)
                    },
                    cx,
                ),
            ),
            Self::field(version_line.into(), None, check.into_any_element()),
        ];

        let info = store.info.as_ref();
        match &store.status {
            Status::Idle => {
                if store.has_checked {
                    update_rows.push(status_row(self.t(K::AboutUpToDate), TEXT_2, None));
                }
            }
            Status::Checking => {}
            Status::Available(version) => {
                let message =
                    format_locale(self.lang(), K::UpdateAvailableMessage, &[version.as_str()]);
                let action = match info {
                    Some(info) if info.supports_auto_download() => Some(
                        Self::button("about-download", self.t(K::BannerDownloadButton), true)
                            .on_click(cx.listener(|this, _, _, cx| this.about_download(cx)))
                            .into_any_element(),
                    ),
                    Some(info) => Some(self.open_release_button(info.release_url.clone(), cx)),
                    None => None,
                };
                update_rows.push(status_row(message.into(), TEXT, action));
            }
            Status::Downloading(progress) => {
                let message = format!("{} {:.0}%", self.t(K::UpdateDownloading), *progress * 100.0);
                update_rows.push(status_row(message.into(), TEXT, None));
            }
            Status::Ready(_) => {
                let action = match info {
                    Some(info) if info.supports_auto_apply() => Some(
                        Self::button("about-install", self.t(K::BannerInstallRestart), true)
                            .on_click(cx.listener(|this, _, _, cx| this.about_install(cx)))
                            .into_any_element(),
                    ),
                    Some(info) => Some(self.open_release_button(info.release_url.clone(), cx)),
                    None => None,
                };
                update_rows.push(status_row(self.t(K::UpdateReady), TEXT, action));
            }
            Status::Error(message) => {
                let text = format!("{} {}", self.t(K::ErrorPrefix), message);
                update_rows.push(status_row(text.into(), ERROR, None));
            }
        }

        let ack_open = self.about.ack_open;
        let link_rows: Vec<AnyElement> = vec![
            Self::link_row("about-github", self.t(K::AboutLinkGitHub), REPO_URL, cx),
            Self::link_row(
                "about-website",
                self.t(K::AboutLinkWebsite),
                WEBSITE_URL,
                cx,
            ),
            Self::link_row(
                "about-original",
                self.t(K::AboutLinkOriginalProject),
                ORIGINAL_URL,
                cx,
            ),
            Self::link_row("about-issue", self.t(K::SubmitIssue), ISSUE_URL, cx),
            div()
                .id("about-ack")
                .py(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.about.ack_open = !this.about.ack_open;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(13.0))
                        .child(self.t(K::AboutLinkAcknowledgements)),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(TEXT_2))
                        .child(if ack_open { "⌄" } else { "›" }),
                )
                .into_any_element(),
        ];
        let links_footer = ack_open.then(|| {
            div()
                .text_size(px(12.0))
                .line_height(px(16.8))
                .text_color(rgb(TEXT_2))
                .child(ACK_CAPTION)
                .into_any_element()
        });

        let copyright = div()
            .py(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .text_size(px(12.0))
            .text_color(rgb(TEXT_2))
            .child(self.t(K::AboutCopyrightBefore))
            .child(
                div()
                    .id("about-copyright-link")
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(ORIGINAL_URL)))
                    .child(self.t(K::AppName)),
            )
            .child(self.t(K::AboutCopyrightAfter));

        div()
            .flex()
            .flex_col()
            .child(hero)
            .child(Self::group(
                Some(self.t(K::UpdatesTitle)),
                update_rows,
                None,
            ))
            .child(Self::group(
                Some(self.t(K::SectionLinks)),
                link_rows,
                links_footer,
            ))
            .child(copyright)
    }

    fn open_release_button(&self, url: String, cx: &mut Context<Self>) -> AnyElement {
        Self::button("about-release", self.t(K::BannerViewRelease), false)
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
            .into_any_element()
    }

    fn link_row(
        id: &'static str,
        label: SharedString,
        url: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .py(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
            .child(div().text_size(px(13.0)).child(label))
            .child(div().text_size(px(13.0)).text_color(rgb(TEXT_2)).child("↗"))
            .into_any_element()
    }

    fn about_check(&mut self, cx: &mut Context<Self>) {
        if !self.about.updates.begin_check() {
            return;
        }
        let channel = self.settings.update_channel;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { updater::check_blocking(channel) })
                .await;
            this.update(cx, |this, cx| {
                this.about.updates.finish_check(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn about_download(&mut self, cx: &mut Context<Self>) {
        let info = match self.about.updates.begin_download() {
            Ok(Some(info)) => info,
            Ok(None) => {
                cx.notify();
                return;
            }
            Err(message) => {
                self.about.updates.fail(message);
                cx.notify();
                return;
            }
        };
        let (tx, rx) = watch::channel(UpdateState::Idle);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { updater::download_blocking(info, tx) })
                .await;
            this.update(cx, |this, cx| {
                this.about.updates.finish_download(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Progress poll: runs until the status leaves Downloading.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let progress = match &*rx.borrow() {
                    UpdateState::Downloading(p) => Some(*p),
                    _ => None,
                };
                let keep_going = this
                    .update(cx, |this, cx| {
                        let downloading =
                            matches!(this.about.updates.status, Status::Downloading(_));
                        if downloading {
                            if let Some(p) = progress {
                                this.about.updates.set_progress(p);
                                cx.notify();
                            }
                        }
                        downloading
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn about_install(&mut self, cx: &mut Context<Self>) {
        let (path, sha) = match self.about.updates.ready_install() {
            Ok(pair) => pair,
            Err(message) => {
                self.about.updates.fail(message);
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { updater::apply_blocking(&path, &sha) })
                .await;
            this.update(cx, |this, cx| {
                if let Err(message) = result {
                    this.about.updates.fail(message);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_version_is_read_from_the_crate_manifest() {
        let version = app_version();
        assert_ne!(version, "unknown");
        assert!(version.split('.').count() >= 2, "{version}");
    }
}
