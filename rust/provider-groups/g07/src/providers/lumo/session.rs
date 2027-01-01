//! Lumo Code file login and `LUMO_COOKIE` / saved AUTH cookie reader.
//!
//! Adapted from upstream `Providers/Lumo/LumoSession.swift`. Login files are
//! read-only and never written, and the refresh token is never used.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub(super) struct Session {
    pub(super) uid: String,
    pub(super) token: String,
    pub(super) client_id: Option<String>,
}

const MAX_COOKIE_BYTES: usize = 8500;
const MAX_UID_BYTES: usize = 256;
const MAX_TOKEN_BYTES: usize = 8192;
const MAX_FILE_BYTES: u64 = 65536;
const LUMO_API_URL: &str = "https://lumo.proton.me/api";
const ACCEPTED_CLIENT_IDS: [&str; 3] = ["linux-lumo-cli", "macos-lumo-cli", "windows-lumo-cli"];

pub(super) fn read(
    saved_cookie: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
    home_dir: Option<PathBuf>,
) -> Option<Session> {
    if let Some(saved) = non_blank(saved_cookie) {
        return strip_quotes(saved).and_then(|cookie| parse_cookie(&cookie));
    }
    let env_cookie = env("LUMO_COOKIE");
    if let Some(from_env) = non_blank(env_cookie.as_deref()) {
        return strip_quotes(from_env).and_then(|cookie| parse_cookie(&cookie));
    }

    let env_home = env("LUMO_HOME");
    let directory = match cleaned(env_home.as_deref()) {
        Some(path) => PathBuf::from(path),
        None => home_dir?.join(".lumo"),
    };
    if !directory.is_absolute() {
        return None;
    }

    let account: Account = load(&directory, "account.json")?;
    if account.store != "file"
        || account.api_url != LUMO_API_URL
        || !ACCEPTED_CLIENT_IDS.contains(&account.client_id.as_str())
    {
        return None;
    }
    let credentials: Credentials = load(&directory, "credentials.json")?;
    let tokens = credentials.tokens;
    if !valid(&tokens.uid, &tokens.access_token) {
        return None;
    }
    Some(Session {
        uid: tokens.uid,
        token: tokens.access_token,
        client_id: Some(account.client_id),
    })
}

pub(super) fn valid(uid: &str, token: &str) -> bool {
    let uid_ok = (1..=MAX_UID_BYTES).contains(&uid.len())
        && uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let token_ok = (1..=MAX_TOKEN_BYTES).contains(&token.len())
        && !token.starts_with('=')
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'/' | b'=' | b'~' | b'-')
        });
    uid_ok && token_ok
}

fn non_blank(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

fn strip_quotes(value: &str) -> Option<String> {
    let mut value = value;
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            value = &value[1..value.len() - 1];
        }
    }
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn cleaned(raw: Option<&str>) -> Option<String> {
    non_blank(raw).and_then(strip_quotes)
}

fn parse_cookie(cookie: &str) -> Option<Session> {
    if cookie.len() > MAX_COOKIE_BYTES {
        return None;
    }
    let mut rest = cookie;
    if rest
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"cookie:"))
    {
        rest = &rest[7..];
        rest = rest.trim_start_matches([' ', '\t']);
    }
    let rest = rest.strip_prefix("AUTH-")?;
    let (uid, token) = rest.split_once('=')?;
    if !valid(uid, token) {
        return None;
    }
    Some(Session {
        uid: uid.to_owned(),
        token: token.to_owned(),
        client_id: None,
    })
}

#[derive(Deserialize)]
struct Account {
    store: String,
    api_url: String,
    client_id: String,
}

#[derive(Deserialize)]
struct Credentials {
    tokens: Tokens,
}

#[derive(Deserialize)]
struct Tokens {
    uid: String,
    access_token: String,
}

fn load<T: for<'de> Deserialize<'de>>(directory: &Path, name: &str) -> Option<T> {
    let path = directory.join(name);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let file = fs::File::open(&path).ok()?;
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    serde_json::from_slice(&data).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    const ACCOUNT: &str =
        r#"{"store":"file","api_url":"https://lumo.proton.me/api","client_id":"linux-lumo-cli"}"#;
    const CREDENTIALS: &str = r#"{"tokens":{"uid":"secretUID","access_token":"access-secret","refresh_token":"refresh-secret"},"master_key":"master-secret","api_key":{"key":"inference-secret"}}"#;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    fn write_login(dir: &Path, account: &str, credentials: &str) {
        fs::write(dir.join("account.json"), account).unwrap();
        fs::write(dir.join("credentials.json"), credentials).unwrap();
    }

    fn file_session(account: &str, credentials: &str) -> Option<Session> {
        let dir = tempdir().unwrap();
        let lumo = dir.path().join(".lumo");
        fs::create_dir(&lumo).unwrap();
        write_login(&lumo, account, credentials);
        let home = dir.path().to_path_buf();
        read(None, &env(&[]), Some(home))
    }

    #[test]
    fn each_lumo_cli_client_id_is_accepted() {
        for client_id in ["linux-lumo-cli", "macos-lumo-cli", "windows-lumo-cli"] {
            let account = ACCOUNT.replace("linux-lumo-cli", client_id);
            let session = file_session(&account, CREDENTIALS).expect(client_id);
            assert_eq!(session.uid, "secretUID");
            assert_eq!(session.token, "access-secret");
            assert_eq!(session.client_id.as_deref(), Some(client_id));
        }
    }

    #[test]
    fn default_lumo_home_uses_home_directory() {
        let dir = tempdir().unwrap();
        let lumo = dir.path().join(".lumo");
        fs::create_dir(&lumo).unwrap();
        write_login(&lumo, ACCOUNT, CREDENTIALS);
        let session = read(None, &env(&[]), Some(dir.path().to_path_buf())).unwrap();
        assert_eq!(session.uid, "secretUID");
        assert_eq!(session.client_id.as_deref(), Some("linux-lumo-cli"));
    }

    #[test]
    fn lumo_home_override_is_used() {
        let dir = tempdir().unwrap();
        write_login(dir.path(), ACCOUNT, CREDENTIALS);
        let path = dir.path().to_str().unwrap();
        let session = read(None, &env(&[("LUMO_HOME", path)]), None).unwrap();
        assert_eq!(session.uid, "secretUID");
    }

    #[test]
    fn relative_lumo_home_is_rejected() {
        let session = read(
            None,
            &env(&[("LUMO_HOME", "relative/.lumo")]),
            Some(PathBuf::from("/tmp/unused")),
        );
        assert!(session.is_none());
    }

    #[test]
    fn invalid_account_and_credentials_are_rejected() {
        let keychain = ACCOUNT.replace("\"file\"", "\"keychain\"");
        assert!(file_session(&keychain, CREDENTIALS).is_none());

        let other_api = ACCOUNT.replace("https://lumo.proton.me/api", "https://other.test/api");
        assert!(file_session(&other_api, CREDENTIALS).is_none());

        let other_client = ACCOUNT.replace("linux-lumo-cli", "other-client");
        assert!(file_session(&other_client, CREDENTIALS).is_none());

        assert!(file_session("{broken", CREDENTIALS).is_none());
        assert!(file_session(ACCOUNT, "{broken").is_none());

        for bad_token in ["env:ACCESS", "", "bad value", "=leading"] {
            let credentials =
                format!(r#"{{"tokens":{{"uid":"secretUID","access_token":"{bad_token}"}}}}"#);
            assert!(file_session(ACCOUNT, &credentials).is_none(), "{bad_token}");
        }
    }

    #[test]
    fn missing_or_oversized_credentials_file_is_rejected() {
        let dir = tempdir().unwrap();
        let lumo = dir.path().join(".lumo");
        fs::create_dir(&lumo).unwrap();
        fs::write(lumo.join("account.json"), ACCOUNT).unwrap();
        assert!(read(None, &env(&[]), Some(dir.path().to_path_buf())).is_none());

        let mut oversized = CREDENTIALS.to_owned();
        while oversized.len() <= 65536 {
            oversized.push(' ');
        }
        assert_eq!(oversized.len(), 65537);
        fs::write(lumo.join("credentials.json"), &oversized).unwrap();
        assert!(read(None, &env(&[]), Some(dir.path().to_path_buf())).is_none());
    }

    #[test]
    fn lumo_cookie_header_is_parsed() {
        let session = read(
            Some("Cookie: AUTH-test-user=fake.cookie_value-+/=~"),
            &env(&[]),
            None,
        )
        .unwrap();
        assert_eq!(session.uid, "test-user");
        assert_eq!(session.token, "fake.cookie_value-+/=~");
        assert!(session.client_id.is_none());
    }

    #[test]
    fn saved_cookie_beats_lumo_cookie_env() {
        let session = read(
            Some("AUTH-saved-user=saved-token"),
            &env(&[("LUMO_COOKIE", "AUTH-env-user=env-token")]),
            None,
        )
        .unwrap();
        assert_eq!(session.uid, "saved-user");
        assert_eq!(session.token, "saved-token");
    }

    #[test]
    fn lumo_cookie_env_is_used_when_no_saved_cookie() {
        let session = read(
            None,
            &env(&[("LUMO_COOKIE", "  'AUTH-env-user=env-token'  ")]),
            None,
        )
        .unwrap();
        assert_eq!(session.uid, "env-user");
        assert_eq!(session.token, "env-token");
    }

    #[test]
    fn quoted_empty_cookies_fail_closed_instead_of_falling_back() {
        let dir = tempdir().unwrap();
        write_login(dir.path(), ACCOUNT, CREDENTIALS);
        let home = dir.path().to_str().unwrap();
        let fallback_env = [
            ("LUMO_COOKIE", "AUTH-env-user=env-token"),
            ("LUMO_HOME", home),
        ];
        for cookie in ["\"\"", "''", "\"  \"", "' '"] {
            let saved = read(
                Some(cookie),
                &env(&fallback_env),
                Some(dir.path().to_path_buf()),
            );
            assert!(saved.is_none(), "saved {cookie:?}");
            let from_env = read(
                None,
                &env(&[("LUMO_COOKIE", cookie), ("LUMO_HOME", home)]),
                Some(dir.path().to_path_buf()),
            );
            assert!(from_env.is_none(), "env {cookie:?}");
        }

        // An absent or whitespace-only saved cookie still falls back to the env
        // cookie, and with no env cookie to the file login.
        for absent in [None, Some("   ")] {
            let session = read(absent, &env(&fallback_env), None);
            assert_eq!(session.unwrap().uid, "env-user");
        }
        for absent in [None, Some("   ")] {
            let session = read(absent, &env(&[("LUMO_HOME", home)]), None);
            assert_eq!(session.unwrap().uid, "secretUID");
        }
    }

    #[test]
    fn bad_cookies_never_fall_back_to_the_file_login() {
        let dir = tempdir().unwrap();
        write_login(dir.path(), ACCOUNT, CREDENTIALS);
        let home = dir.path().to_str().unwrap();
        let bad = [
            "sk-example",
            "AUTH-=token",
            "AUTH-user=",
            "REFRESH-user=secret",
            "AUTH-user=bad value",
            "AUTH-user=token; other=value",
            "AUTH-user=token\r\nX-Bad: true",
            "AUTH-us er=token",
            "session=AUTH-user=token",
        ];
        for cookie in bad {
            let saved = read(
                Some(cookie),
                &env(&[("LUMO_HOME", home)]),
                Some(dir.path().to_path_buf()),
            );
            assert!(saved.is_none(), "saved {cookie:?}");
            let from_env = read(
                None,
                &env(&[("LUMO_COOKIE", cookie), ("LUMO_HOME", home)]),
                Some(dir.path().to_path_buf()),
            );
            assert!(from_env.is_none(), "env {cookie:?}");
        }
    }
}
