//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/CredentialStorageSection.tsx (62 lines).
//! Ported: the four storage rows. Each shows the protection state of its file ("missing", "plaintext",
//! "protected: <kind>", "unreadable") with the same mapping as Tauri's get_credential_storage_status.
//! Only status names are read, never file contents.
//! Not ported: "Revoke stored credentials". Tauri runs a revoke command across every provider, so the
//! button is drawn disabled and captioned instead of hidden.
use super::*;
use codexbar::core::TokenAccountStore;
use codexbar::secure_file::{self, SecureFileStatus};
use codexbar::settings::{ApiKeys, ManualCookies, Settings};
use std::path::PathBuf;

impl SettingsView {
    pub(crate) fn prov_credential_storage(&self, _id: ProviderId, _cx: &mut Context<Self>) -> Div {
        // Localized status text, matching storageLabel() in the Tauri section.
        let localize = |raw: &str| -> String {
            if let Some(kind) = raw.strip_prefix("protected:") {
                return format!("{} ({kind})", self.t(K::CredentialProtectedPrefix));
            }
            match raw {
                "missing" => self.t(K::CredentialStatusNotCreated).to_string(),
                "plaintext" => self.t(K::CredentialStatusPlaintext).to_string(),
                "unavailable" => self.t(K::CredentialStatusUnavailable).to_string(),
                "unreadable" => self.t(K::CredentialStatusUnreadable).to_string(),
                other => other.to_string(),
            }
        };
        // Raw protection state of one file, as credential_file_status_label() reports it.
        let file_status = |path: Option<PathBuf>| -> String {
            match path {
                None => localize("unavailable"),
                Some(path) => localize(&match secure_file::status(&path) {
                    SecureFileStatus::Missing => "missing".to_string(),
                    SecureFileStatus::Plaintext => "plaintext".to_string(),
                    SecureFileStatus::Protected(kind) => format!("protected:{kind}"),
                    SecureFileStatus::Unreadable(_) => "unreadable".to_string(),
                }),
            }
        };
        // Access tokens live in settings.json, so that file only counts while a token is stored.
        let access_tokens = if ProviderId::all()
            .iter()
            .any(|id| self.settings.management_api_token(*id).is_some())
        {
            file_status(Settings::settings_path())
        } else {
            localize("missing")
        };

        let rows: Vec<(SharedString, String)> = vec![
            (
                self.t(K::CredentialApiKeys),
                file_status(ApiKeys::keys_path()),
            ),
            (
                self.t(K::CredentialManualCookies),
                file_status(ManualCookies::cookies_path()),
            ),
            (
                self.t(K::CredentialTokenAccounts),
                file_status(Some(TokenAccountStore::default_path())),
            ),
            (self.t(K::CredentialAccessTokens), access_tokens),
        ];
        let fields: Vec<AnyElement> = rows
            .into_iter()
            .map(|(label, value)| {
                let value = div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT))
                    .child(SharedString::from(value));
                Self::field(label, None, value.into_any_element())
            })
            .collect();

        // Not ported: the revoke action. Drawn disabled with a caption, never hidden.
        let revoke = Self::button(
            "credential-revoke",
            self.t(K::CredentialRevokeStored),
            false,
        )
        .opacity(0.5);
        let footer = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(revoke)
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child("Not ported to GPUI yet."), // TODO locale
            )
            .into_any_element();

        Self::group(
            Some(self.t(K::CredentialStorageTitle)),
            fields,
            Some(footer),
        )
    }
}
