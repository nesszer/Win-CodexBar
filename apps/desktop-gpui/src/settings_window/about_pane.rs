//! About pane (apps/desktop-tauri/src/surfaces/settings/tabs/AboutTab.tsx).
//!
//! Ported: the app icon; the hero (app name, "Version X (build)" with the build
//! number unless it is "dev", tagline, and the build date when CODEXBAR_BUILD_DATE
//! is set at compile time); the Updates group
//! (auto-download switch, channel select, check button, and the status rows); the
//! check once after start, 2 s after the first paint as App.tsx does, with
//! auto-download when the setting is on (once per app process, not per settings
//! open); the Links group (GitHub, Website, Original project, Submit an Issue, each
//! opened with cx.open_url); the Acknowledgements page, parsed from the bundled
//! third-party notices JSON; and the copyright line, whose app name opens the
//! original project. The update state machine is in about_pane/updater.rs.
//!
//! Not ported: a periodic update check. The reference has no interval (App.tsx runs
//! one check after the first paint), so none is added. The link open failures are
//! not reported, because cx.open_url returns no result. The Acknowledgements parse is
//! synchronous, so there is no loading state. The version is the codexbar crate
//! version. The app does not exit after the installer starts.

pub(crate) mod updater;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::KeyboardFocus;
use codexbar::settings::UpdateChannel;
use codexbar::updater::UpdateState;
use serde::Deserialize;
use tokio::sync::watch;

use super::switcher_dialog::SwitcherState;
use super::*;
use updater::{Status, UpdateStore, auto_download_due};

const REPO_URL: &str = "https://github.com/nesszer/Win-CodexBar";
const WEBSITE_URL: &str = "https://codexbar.app";
const ORIGINAL_URL: &str = "https://github.com/steipete/CodexBar";
const ISSUE_URL: &str =
    "https://github.com/nesszer/Win-CodexBar/issues/new?labels=bug&template=bug_report.yml";
const BUILD_DATE: Option<&str> = option_env!("CODEXBAR_BUILD_DATE");
const BUILD_NUMBER: &str = match option_env!("BUILD_NUMBER") {
    Some(number) => number,
    None => "dev",
};
/// Process-wide, like the reference's once-per-app-load mount check.
static AUTO_CHECK_STARTED: AtomicBool = AtomicBool::new(false);
const AUTO_CHECK_DELAY: Duration = Duration::from_secs(2);
const THIRD_PARTY_NOTICES: &str =
    include_str!("../../../desktop-tauri/src/generated/third-party-notices.json");

pub(crate) struct AboutState {
    pub(crate) updates: UpdateStore,
    pub(crate) ack_open: bool,
    /// Indexes of the acknowledgement rows that are expanded.
    pub(crate) ack_expanded: BTreeSet<usize>,
    /// Lives here because settings_window.rs has no field for the switcher dialog.
    pub(crate) switcher: SwitcherState,
}

impl AboutState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            updates: UpdateStore::default(),
            ack_open: false,
            ack_expanded: BTreeSet::new(),
            switcher: SwitcherState::new(cx),
        }
    }
}

/// The hero's version text: the build number follows the version unless it is "dev".
fn version_label(version: &str, build: &str) -> String {
    if build == "dev" {
        version.to_string()
    } else {
        format!("{version} ({build})")
    }
}

/// The codexbar crate version, read from rust/Cargo.toml at build time.
pub(crate) fn app_version() -> &'static str {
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
    pub(crate) fn about_ensure(&mut self, cx: &mut Context<Self>) {
        if AUTO_CHECK_STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_CHECK_DELAY).await;
            this.update(cx, |this, cx| this.about_run_check(true, cx))
                .ok();
        })
        .detach();
    }

    pub(crate) fn about_pane(&self, cx: &mut Context<Self>) -> Div {
        if self.about.ack_open {
            return self.acknowledgements_page(cx);
        }
        let store = &self.about.updates;
        let busy = matches!(store.status, Status::Checking | Status::Downloading(_));
        let version_line = format!(
            "{} {}",
            self.t(K::Version),
            version_label(app_version(), BUILD_NUMBER)
        );
        let channel = match self.settings.update_channel {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Beta => "beta",
        };

        let icon = img("icons/app.png").w(px(48.0)).h(px(48.0)).flex_none();
        let mut hero = div()
            .py(px(14.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .child(icon)
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight(650.0))
                    .child(self.t(K::AppName)),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(version_line.clone()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::AboutTagline)),
            );
        if let Some(date) = BUILD_DATE {
            hero = hero.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::AboutBuilt).to_string().replace("{}", date)),
            );
        }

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
                    self.t(K::AutoDownloadUpdates),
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
                    update_rows.push(status_row(
                        self.t(K::AboutUpToDate),
                        crate::theme::current().text_2,
                        None,
                    ));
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
                let action = Some(self.about_dismiss_action(action, cx));
                update_rows.push(status_row(
                    message.into(),
                    crate::theme::current().text,
                    action,
                ));
            }
            Status::Downloading(progress) => {
                let message = format!("{} {:.0}%", self.t(K::UpdateDownloading), *progress * 100.0);
                update_rows.push(status_row(
                    message.into(),
                    crate::theme::current().text,
                    None,
                ));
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
                let action = Some(self.about_dismiss_action(action, cx));
                update_rows.push(status_row(
                    self.t(K::UpdateReady),
                    crate::theme::current().text,
                    action,
                ));
            }
            Status::Error(message) => {
                let text = format!("{} {}", self.t(K::ErrorPrefix), message);
                let action = Some(self.about_dismiss_action(None, cx));
                update_rows.push(status_row(
                    text.into(),
                    crate::theme::current().error_row,
                    action,
                ));
            }
        }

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
                .focus_ring(crate::theme::current().accent)
                .role(Role::Button)
                .aria_label(self.t(K::AboutLinkAcknowledgements))
                .py(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.about.ack_open = true;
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
                        .text_color(rgb(crate::theme::current().text_2))
                        .child("›"),
                )
                .into_any_element(),
        ];
        let copyright = div()
            .py(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .text_size(px(12.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(self.t(K::AboutCopyrightBefore))
            .child(
                div()
                    .id("about-copyright-link")
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::Link)
                    .aria_label(self.t(K::AppName))
                    .text_color(rgb(crate::theme::current().accent))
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
            .child(Self::group(Some(self.t(K::SectionLinks)), link_rows, None))
            .child(copyright)
    }

    fn acknowledgements_page(&self, cx: &mut Context<Self>) -> Div {
        let back = Self::button(
            "about-ack-back",
            format!("‹ {}", self.t(K::TabAbout)).into(),
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.about.ack_open = false;
            cx.notify();
        }));
        let body: Vec<AnyElement> = match acknowledgements() {
            Ok(acks) => acks
                .iter()
                .enumerate()
                .map(|(index, ack)| self.ack_row(index, ack, cx))
                .collect(),
            Err(error) => vec![
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().error_row))
                    .child(format!("{} {}", self.t(K::ErrorPrefix), error))
                    .into_any_element(),
            ],
        };
        let footer = div()
            .text_size(px(12.0))
            .line_height(px(16.8))
            .text_color(rgb(crate::theme::current().text_2))
            .child(self.t(K::AcknowledgementsFooter))
            .into_any_element();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(back)
            .child(Self::group(
                Some(self.t(K::AboutLinkAcknowledgements)),
                body,
                Some(footer),
            ))
    }

    fn ack_row(&self, index: usize, ack: &Ack, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.about.ack_expanded.contains(&index);
        let header = div()
            .id(("about-ack-row", index))
            .role(Role::Button)
            .aria_label(ack.name.clone())
            .aria_expanded(expanded)
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.about.ack_expanded.remove(&index) {
                    this.about.ack_expanded.insert(index);
                }
                cx.notify();
            }))
            .child(div().text_size(px(13.0)).child(ack.name.clone()))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(if expanded { "⌄" } else { "›" }),
            );
        let mut row = div().flex().flex_col().child(header);
        if expanded {
            row = row.child(self.ack_details(index, ack, cx));
        }
        row.into_any_element()
    }

    fn ack_details(&self, index: usize, ack: &Ack, cx: &mut Context<Self>) -> Div {
        let others = self
            .t(K::AcknowledgementsOthers)
            .to_string()
            .replace("{}", &ack.authors.len().saturating_sub(2).to_string());
        let author_key = if ack.authors.len() > 1 {
            K::AcknowledgementsAuthors
        } else {
            K::AcknowledgementsAuthor
        };
        let mut details = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .pb(px(8.0))
            .text_size(px(12.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(format!(
                "{}: {}",
                self.t(author_key),
                author_summary(&ack.authors, &others)
            ));
        if !ack.url.is_empty() {
            details = details.child(self.ack_link(
                ("about-ack-url", index),
                ack.url.clone(),
                ack.url.clone(),
                cx,
            ));
        }
        details = details.child(format!(
            "{}: {}",
            self.t(K::AcknowledgementsLicense),
            ack.license
        ));
        if ack.notices.is_empty() {
            for (j, id) in spdx_ids(&ack.license).into_iter().enumerate() {
                let url = spdx_url(&id);
                details =
                    details.child(self.ack_link(("about-ack-spdx", index * 100 + j), id, url, cx));
            }
        } else {
            for notice in &ack.notices {
                details = details.child(notice.text.clone());
            }
        }
        details
    }

    fn ack_link(
        &self,
        id: (&'static str, usize),
        label: String,
        url: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .role(Role::Link)
            .aria_label(label.clone())
            .text_size(px(12.0))
            .text_color(rgb(crate::theme::current().accent))
            .child(label)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.open_url(&url);
                cx.notify();
            }))
            .into_any_element()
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
            .focus_ring(crate::theme::current().accent)
            .role(Role::Link)
            .aria_label(label.clone())
            .py(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.open_url(url);
                cx.notify();
            }))
            .child(div().text_size(px(13.0)).child(label))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child("↗"),
            )
            .into_any_element()
    }

    fn about_check(&mut self, cx: &mut Context<Self>) {
        self.about_run_check(false, cx);
    }

    /// The button and the start check share this path. `on_start` also runs the
    /// reference's auto-download step after a check that finds an update.
    fn about_run_check(&mut self, on_start: bool, cx: &mut Context<Self>) {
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
                if on_start
                    && auto_download_due(
                        this.settings.auto_download_updates,
                        &this.about.updates.status,
                        this.about.updates.info.as_ref(),
                    )
                {
                    this.about_download(cx);
                }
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
                if let Ok((path, sha)) = this.about.updates.ready_install() {
                    updater::remember_ready_installer(path, sha);
                }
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
                        if downloading && let Some(p) = progress {
                            this.about.updates.set_progress(p);
                            cx.notify();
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

    /// Dismiss button on the update notice: back to Idle, and no install on quit.
    fn about_dismiss_action(
        &self,
        action: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(action)
            .child(
                Self::button("about-update-dismiss", self.t(K::BannerDismiss), false)
                    .on_click(cx.listener(|this, _, _, cx| this.about_dismiss_update(cx))),
            )
            .into_any_element()
    }

    fn about_dismiss_update(&mut self, cx: &mut Context<Self>) {
        self.about.updates.dismiss();
        cx.notify();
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

    #[test]
    fn version_label_shows_the_build_number_unless_dev() {
        assert_eq!(version_label("1.4.2", "dev"), "1.4.2");
        assert_eq!(version_label("1.4.2", "42"), "1.4.2 (42)");
    }
}

struct Ack {
    name: String,
    authors: Vec<String>,
    url: String,
    license: String,
    notices: Vec<Notice>,
}

struct Notice {
    text: String,
}

#[derive(Deserialize)]
struct RawNoticesFile {
    texts: BTreeMap<String, String>,
    components: Vec<RawComponent>,
}

#[derive(Deserialize)]
struct RawComponent {
    name: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    notices: Vec<RawNotice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNotice {
    text_id: String,
}

/// Same rule as the reference: schema version 1 only; notices whose text is missing
/// are dropped.
fn parse_notices(raw: &str) -> Result<Vec<Ack>, String> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
    if value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        != Some(1)
    {
        return Ok(Vec::new());
    }
    let file: RawNoticesFile = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let RawNoticesFile { texts, components } = file;
    Ok(components
        .into_iter()
        .map(|component| Ack {
            name: component.name,
            authors: component.authors,
            url: component.url,
            license: component.license,
            notices: component
                .notices
                .into_iter()
                .filter_map(|notice| {
                    texts
                        .get(&notice.text_id)
                        .map(|text| Notice { text: text.clone() })
                })
                .collect(),
        })
        .collect())
}

fn acknowledgements() -> &'static Result<Vec<Ack>, String> {
    static ACKS: OnceLock<Result<Vec<Ack>, String>> = OnceLock::new();
    ACKS.get_or_init(|| parse_notices(THIRD_PARTY_NOTICES))
}

/// Up to three authors in full; otherwise the first two, then the `others` label.
fn author_summary(authors: &[String], others: &str) -> String {
    if authors.len() <= 3 {
        return authors.join(", ");
    }
    format!("{}, {}, {}", authors[0], authors[1], others)
}

/// SPDX identifiers from a license expression, in order, without duplicates.
fn spdx_ids(license: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for part in license.split(|c: char| "/()".contains(c) || c.is_whitespace()) {
        let part = part.trim();
        if part.is_empty() || matches!(part, "OR" | "AND" | "WITH") {
            continue;
        }
        let id = part.trim_end_matches('+');
        if SPDX_IDS.contains(&id) && !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

fn spdx_url(id: &str) -> String {
    format!(
        "https://spdx.org/licenses/{}.html",
        id.trim_end_matches('+')
    )
}

const SPDX_IDS: &[&str] = &[
    "0BSD",
    "AGPL-3.0",
    "AGPL-3.0-only",
    "AGPL-3.0-or-later",
    "Apache-2.0",
    "Artistic-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "BlueOak-1.0.0",
    "CC-BY-4.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "GPL-2.0",
    "GPL-2.0-only",
    "GPL-2.0-or-later",
    "GPL-3.0",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "ISC",
    "LGPL-2.0",
    "LGPL-2.1",
    "LGPL-2.1-only",
    "LGPL-2.1-or-later",
    "LGPL-3.0",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "OFL-1.1",
    "OpenSSL",
    "PSF-2.0",
    "Python-2.0",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "WTFPL",
    "Zlib",
];

#[cfg(test)]
mod ack_tests {
    use super::*;

    #[test]
    fn author_summary_joins_short_lists() {
        let authors = vec!["A".to_string(), "B".to_string()];
        assert_eq!(author_summary(&authors, "and 0 others"), "A, B");
    }

    #[test]
    fn author_summary_collapses_long_lists() {
        let authors: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            author_summary(&authors, "and 2 others"),
            "A, B, and 2 others"
        );
    }

    #[test]
    fn spdx_ids_reads_expressions() {
        assert_eq!(spdx_ids("MIT OR Apache-2.0"), vec!["MIT", "Apache-2.0"]);
        assert_eq!(spdx_ids("MIT/MIT"), vec!["MIT"]);
        assert!(spdx_ids("Proprietary").is_empty());
    }

    #[test]
    fn spdx_url_strips_plus() {
        assert_eq!(
            spdx_url("GPL-3.0+"),
            "https://spdx.org/licenses/GPL-3.0.html"
        );
    }

    #[test]
    fn bundled_notices_parse() {
        let acks = acknowledgements().as_ref().expect("bundled notices parse");
        assert!(!acks.is_empty());
    }

    #[test]
    fn notices_with_missing_text_are_dropped() {
        let raw = r#"{"schemaVersion":1,"texts":{},"components":[{"name":"x","notices":[{"file":"LICENSE","textId":"missing"}]}]}"#;
        let acks = parse_notices(raw).expect("parses");
        assert_eq!(acks.len(), 1);
        assert!(acks[0].notices.is_empty());
    }

    #[test]
    fn other_schema_versions_yield_nothing() {
        let raw = r#"{"schemaVersion":2,"texts":{},"components":[]}"#;
        assert!(parse_notices(raw).expect("parses").is_empty());
    }
}
