//! Cookie extraction for Windows browsers
//!
//! Chromium browsers store cookies in an SQLite database encrypted with DPAPI.
//! Firefox stores cookies in an unencrypted SQLite database.

use std::path::Path;
use std::time::Instant;

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use base64::Engine;
use rusqlite::Connection;
use thiserror::Error;

use super::cookie_host_index;
use super::detection::{BrowserProfile, BrowserType, DetectedBrowser};
use super::session_scan::BrowserCookieScan;

/// A cookie row as read from Chromium's table, before decryption.
type ChromiumRow = (String, Vec<u8>, String, String, i64, bool, bool);

/// Errors that can occur during cookie extraction
#[derive(Debug, Error)]
pub enum CookieError {
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Decryption error: {0}")]
    Decryption(String),

    #[error("No encryption key found")]
    NoEncryptionKey,

    #[error("Cookie not found for domain: {0}")]
    NotFound(String),

    #[error("Browser not installed")]
    BrowserNotInstalled,

    #[error("DPAPI error: {0}")]
    Dpapi(String),

    /// Chromium App-Bound Encryption (ABE) is protecting cookie values.
    /// The user-level DPAPI key in Local State can no longer decrypt cookies encrypted
    /// after the ABE migration. Modern Chromium-based browsers can write these cookies
    /// with a `v20` prefix; older migrated profiles can also fail every AES-GCM decrypt
    /// while exposing `app_bound_encrypted_key` in Local State.
    ///
    /// `browsers` names the browsers ABE blocked, in scan order without repeats.
    /// A single browser read reports its own browser; a scan that finds nothing
    /// merges every blocked browser it saw. An empty list means the browser was
    /// not attributed (only the raw per-cookie decrypt reports that).
    #[error("{}", app_bound_encryption_message(.browsers))]
    AppBoundEncryption { browsers: Vec<BrowserType> },
}

/// Display text for [`CookieError::AppBoundEncryption`]. Names the blocked
/// browsers so a multi-browser failure says which imports to work around.
fn app_bound_encryption_message(browsers: &[BrowserType]) -> String {
    if browsers.is_empty() {
        return "Chromium App-Bound Encryption is blocking automatic browser import. \
                Paste the Cookie header manually, or use Firefox if that browser has the same login."
            .to_string();
    }
    let names: Vec<&str> = browsers
        .iter()
        .map(|browser| browser.display_name())
        .collect();
    let list = join_names(&names);
    if browsers.len() == 1 {
        format!(
            "Chromium App-Bound Encryption blocked automatic import from {list}. \
             Paste the Cookie header manually, or use Firefox if that browser has the same login."
        )
    } else {
        format!(
            "Chromium App-Bound Encryption blocked automatic import from {list}. \
             Paste the Cookie header manually, or sign in with Firefox instead."
        )
    }
}

/// Join display names as "A", "A and B", or "A, B and C".
fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Only the app that wrote App-Bound (`v20`) cookies can decrypt them, so a
/// browser session or a pasted header is the only way to reuse that sign-in.
pub const CLAUDE_DESKTOP_APP_BOUND_MESSAGE: &str = "The Claude desktop app protects its cookies with App-Bound Encryption, so CodexBar can't read its sign-in. \
     Import cookies from a browser signed in to claude.ai, or paste the Cookie header manually.";

impl CookieError {
    /// Format a browser-specific message for UI surfaces that know which browser
    /// the user selected. ABE is a Chromium capability boundary, so name the
    /// concrete browser instead of implying the problem only affects Chrome/Edge.
    pub fn user_message_for_browser(&self, browser_type: BrowserType) -> String {
        match self {
            Self::AppBoundEncryption { .. } if browser_type == BrowserType::ClaudeDesktop => {
                CLAUDE_DESKTOP_APP_BOUND_MESSAGE.to_string()
            }
            Self::AppBoundEncryption { .. } => format!(
                "{} is using Chromium App-Bound Encryption, which is blocking automatic cookie import for this profile. \
                 Paste the Cookie header manually, or use Firefox if that browser has the same login.",
                browser_type.display_name()
            ),
            _ => self.to_string(),
        }
    }
}

/// A browser cookie
#[derive(Debug, Clone)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub expires: Option<i64>,
    pub is_secure: bool,
    pub is_http_only: bool,
}

impl Cookie {
    /// Format as a cookie header value
    pub fn to_header_value(&self) -> String {
        format!("{}={}", self.name, self.value)
    }
}

/// The cookies a browser sends with a request to `host`, for sites whose
/// session cookies live on a parent domain shared with unrelated sites.
///
/// A plain domain read returns the domain and every subdomain, so reading the
/// parent (`google.com`) would also pick up cookies for unrelated sibling
/// hosts. The scope reads `scan_domain` and keeps only cookies stored for
/// `host` itself or for one of its parent domains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CookieRequestScope {
    /// Domain whose cookie rows are read (the host or one of its parents).
    pub scan_domain: &'static str,
    /// Host the request goes to.
    pub host: &'static str,
}

impl CookieRequestScope {
    /// Whether a cookie stored under `host_key` is sent to the scope's host.
    ///
    /// A leading dot marks a domain cookie, which a browser sends to the
    /// domain and its subdomains. Without the dot the cookie is host-only and
    /// is sent only on an exact host match, so a cookie stored as
    /// `google.com` must not leak to `gemini.google.com`.
    pub fn applies_to(&self, host_key: &str) -> bool {
        let host = self.host.to_ascii_lowercase();
        let trimmed = host_key.trim();
        if let Some(dotted) = trimmed.strip_prefix('.') {
            let domain = dotted.trim_end_matches('.').to_ascii_lowercase();
            !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
        } else {
            let stored = trimmed.trim_end_matches('.').to_ascii_lowercase();
            !stored.is_empty() && host == stored
        }
    }

    /// Keep only the cookies sent to the scope's host.
    pub fn retain(&self, cookies: &mut Vec<Cookie>) {
        cookies.retain(|cookie| self.applies_to(&cookie.domain));
    }
}

/// Cookie extractor for browsers
pub struct CookieExtractor;

impl CookieExtractor {
    /// Extract cookies for a domain from a browser
    pub fn extract_for_domain(
        browser: &DetectedBrowser,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError> {
        let mut all_cookies = Vec::new();
        // Preserve the first ABE error seen so it can be surfaced when no cookies
        // were recovered from any profile of this browser.
        let mut abe_error: Option<CookieError> = None;

        for profile in &browser.profiles {
            match Self::extract_profile_cookies(browser, profile, domain) {
                Ok(cookies) => all_cookies.extend(cookies),
                Err(CookieError::AppBoundEncryption { .. }) => {
                    tracing::debug!(
                        "App-Bound Encryption blocked profile {}: {}",
                        profile.name,
                        browser.browser_type.display_name()
                    );
                    if abe_error.is_none() {
                        abe_error = Some(CookieError::AppBoundEncryption {
                            browsers: vec![browser.browser_type],
                        });
                    }
                }
                Err(e) => {
                    tracing::debug!(
                        "Failed to extract cookies from profile {}: {}",
                        profile.name,
                        e
                    );
                }
            }
        }

        // If we obtained no cookies at all and every failure was ABE, surface that
        // specific error so callers can try alternative browsers or manual import.
        if all_cookies.is_empty()
            && let Some(abe_err) = abe_error
        {
            return Err(abe_err);
        }

        Ok(all_cookies)
    }

    /// Extract cookies from a specific profile
    pub(super) fn extract_profile_cookies(
        browser: &DetectedBrowser,
        profile: &BrowserProfile,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError> {
        if browser.browser_type.is_chromium_based() {
            Self::extract_chromium_cookies(browser, profile, domain)
        } else {
            Self::extract_firefox_cookies(profile, domain)
        }
    }

    /// Detect whether Chromium App-Bound Encryption (ABE) is active for
    /// this browser profile by checking for the `app_bound_encrypted_key` field in
    /// the Local State JSON. Chromium browsers write this field when migrating the
    /// cookie-encryption key to the ABE system; its presence means the user-level
    /// DPAPI key stored in `encrypted_key` will no longer decrypt newly written
    /// cookies.
    fn detect_app_bound_encryption(local_state_path: &Path) -> bool {
        let Ok(content) = Self::read_file_shared(local_state_path) else {
            return false;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&content) else {
            return false;
        };
        let present = json
            .get("os_crypt")
            .and_then(|v| v.get("app_bound_encrypted_key"))
            .is_some();
        if present {
            tracing::debug!("Chromium App-Bound Encryption detected in Local State");
        }
        present
    }

    /// Extract cookies from a Chromium-based browser
    fn extract_chromium_cookies(
        browser: &DetectedBrowser,
        profile: &BrowserProfile,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError> {
        let cookies_db = profile.cookies_db_path();
        tracing::debug!(
            "Reading Chromium cookies for {} profile {}",
            browser.browser_type.display_name(),
            profile.name
        );

        if !cookies_db.exists() {
            return Err(CookieError::NotFound(format!(
                "Cookies database not found for {} profile {}",
                browser.browser_type.display_name(),
                profile.name
            )));
        }

        // Get the encryption key from Local State
        let local_state_path = profile.local_state_path(&browser.user_data_dir);
        let encryption_key = Self::get_chromium_encryption_key(&local_state_path).map_err(|e| {
            tracing::debug!("Failed to get encryption key: {}", e);
            e
        })?;
        tracing::debug!("Got encryption key ({} bytes)", encryption_key.len());

        // The index answers whether this database can hold cookies for the
        // domain. Only a possible match is decrypted.
        let rows = cookie_host_index::read_rows(
            &cookies_db,
            domain,
            "SELECT DISTINCT host_key FROM cookies",
            Instant::now,
            |temp| Self::query_chromium_rows(temp, domain),
        )
        .map_err(|e| {
            tracing::debug!("Failed to read cookies DB: {}", e);
            e
        })?;
        let Some(rows) = rows else {
            return Ok(Vec::new());
        };

        let mut cookies = Vec::new();
        let mut decrypt_failures: u32 = 0;
        let mut abe_decrypt_failures: u32 = 0;

        for (name, encrypted_value, host_key, path, expires_utc, is_secure, is_http_only) in rows {
            // Decrypt the cookie value
            let value = match Self::decrypt_chromium_cookie(&encrypted_value, &encryption_key) {
                Ok(v) => v,
                Err(CookieError::AppBoundEncryption { .. }) => {
                    tracing::debug!("Candidate cookie uses Chromium App-Bound Encryption");
                    decrypt_failures += 1;
                    abe_decrypt_failures += 1;
                    continue;
                }
                Err(e) => {
                    tracing::debug!("Failed to decrypt a candidate cookie: {}", e);
                    decrypt_failures += 1;
                    continue;
                }
            };

            cookies.push(Cookie {
                name,
                value,
                domain: host_key,
                path,
                expires: if expires_utc > 0 {
                    Some(expires_utc)
                } else {
                    None
                },
                is_secure,
                is_http_only,
            });
        }

        tracing::debug!(
            "Found {} cookies for {} ({} failed to decrypt)",
            cookies.len(),
            domain,
            decrypt_failures
        );

        // If every candidate cookie failed to decrypt and no cookies were recovered,
        // check whether Chromium App-Bound Encryption is the culprit.
        // ABE replaces the user-level DPAPI cookie key with a system-level key that
        // cannot be read by third-party tools, causing systematic AES-GCM auth failures.
        if cookies.is_empty()
            && (abe_decrypt_failures > 0
                || (decrypt_failures > 0 && Self::detect_app_bound_encryption(&local_state_path)))
        {
            tracing::warn!(
                browser = %browser.browser_type.display_name(),
                decrypt_failures,
                abe_decrypt_failures,
                "Chromium App-Bound Encryption (ABE) detected: all {} cookies failed to decrypt",
                decrypt_failures
            );
            return Err(CookieError::AppBoundEncryption {
                browsers: vec![browser.browser_type],
            });
        }

        Ok(cookies)
    }

    /// Reads the cookie rows whose host matches `domain`. Values stay encrypted.
    fn query_chromium_rows(db: &Path, domain: &str) -> Result<Vec<ChromiumRow>, CookieError> {
        let conn = Connection::open(db)?;
        let domain_pattern = format!("%{}", domain);
        let dot_domain_pattern = format!(".{}", domain);

        let mut stmt = conn.prepare(
            "SELECT name, encrypted_value, host_key, path, expires_utc, is_secure, is_httponly
             FROM cookies
             WHERE host_key LIKE ?1 OR host_key LIKE ?2",
        )?;
        let rows = stmt.query_map([&domain_pattern, &dot_domain_pattern], |row| {
            Ok((
                row.get::<_, String>(0)?,   // name
                row.get::<_, Vec<u8>>(1)?,  // encrypted_value
                row.get::<_, String>(2)?,   // host_key
                row.get::<_, String>(3)?,   // path
                row.get::<_, i64>(4)?,      // expires_utc
                row.get::<_, i32>(5)? != 0, // is_secure
                row.get::<_, i32>(6)? != 0, // is_httponly
            ))
        })?;

        // The LIKE patterns also match hosts like `notexample.com`, so keep only real
        // matches as they are read.
        let mut matching = Vec::new();
        for row in rows {
            let row: ChromiumRow = row?;
            if domain_matches(&row.2, domain) {
                matching.push(row);
            }
        }
        Ok(matching)
    }

    /// Get the Chromium encryption key from Local State
    ///
    /// `pub` for provider-local Chromium-desktop session readers
    /// (e.g. Kimi Desktop) — never logs key material.
    pub fn get_chromium_encryption_key(local_state_path: &Path) -> Result<Vec<u8>, CookieError> {
        let content = Self::read_file_shared(local_state_path)?;
        let json: serde_json::Value =
            serde_json::from_str(&content).map_err(|e| CookieError::Decryption(e.to_string()))?;

        let encrypted_key_b64 = json
            .get("os_crypt")
            .and_then(|v| v.get("encrypted_key"))
            .and_then(|v| v.as_str())
            .ok_or(CookieError::NoEncryptionKey)?;

        // Decode base64
        let encrypted_key = base64::engine::general_purpose::STANDARD
            .decode(encrypted_key_b64)
            .map_err(|e| CookieError::Decryption(e.to_string()))?;

        // Remove "DPAPI" prefix (first 5 bytes)
        if encrypted_key.len() < 5 || &encrypted_key[0..5] != b"DPAPI" {
            return Err(CookieError::Decryption(
                "Invalid encrypted key format".to_string(),
            ));
        }

        let encrypted_key = &encrypted_key[5..];

        // Decrypt with DPAPI
        Self::dpapi_decrypt(encrypted_key)
    }

    /// Decrypt data using Windows DPAPI
    #[cfg(windows)]
    fn dpapi_decrypt(encrypted_data: &[u8]) -> Result<Vec<u8>, CookieError> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

        // DPAPI blob sizes come from in-memory slices, far below u32::MAX.
        #[allow(
            clippy::cast_possible_truncation,
            reason = "encrypted cookie blobs are small in-memory buffers; a length near u32::MAX is unreachable"
        )]
        let cb_input_len = encrypted_data.len() as u32;
        // SAFETY: CryptUnprotectData only reads `input_blob` (which borrows the
        // caller-owned `encrypted_data` slice) and allocates `output_blob`, whose
        // buffer we copy and release with LocalFree below; all pointers passed
        // are valid for the duration of the single call.
        unsafe {
            let input_blob = CRYPT_INTEGER_BLOB {
                cbData: cb_input_len,
                pbData: encrypted_data.as_ptr() as *mut u8,
            };

            let mut output_blob = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };

            let result =
                CryptUnprotectData(&input_blob, None, None, None, None, 0, &mut output_blob);

            if result.is_err() {
                crate::cli_usage_cache::note_dpapi_decrypt_failure();
                return Err(CookieError::Dpapi(format!(
                    "CryptUnprotectData failed: {:?}",
                    result
                )));
            }

            if output_blob.pbData.is_null() {
                return Err(CookieError::Dpapi("Output is null".to_string()));
            }

            let decrypted =
                std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize)
                    .to_vec();

            // Free the DPAPI-allocated buffer to prevent memory leaks
            let _ = LocalFree(HLOCAL(output_blob.pbData as *mut _));

            Ok(decrypted)
        }
    }

    /// DPAPI-protect `plain` for the current user, as Chromium does for the
    /// `os_crypt.encrypted_key` in Local State. Test fixtures only.
    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn dpapi_protect_for_tests(plain: &[u8]) -> Vec<u8> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData};

        #[allow(clippy::cast_possible_truncation, reason = "test keys are 32 bytes")]
        let input_blob = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: input_blob borrows `plain` for the call; the API-allocated
        // output buffer is copied before LocalFree releases it.
        unsafe {
            CryptProtectData(&input_blob, None, None, None, None, 0, &mut output_blob)
                .expect("CryptProtectData");
            let protected =
                std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize)
                    .to_vec();
            let _ = LocalFree(HLOCAL(output_blob.pbData as *mut _));
            protected
        }
    }

    #[cfg(not(windows))]
    fn dpapi_decrypt(_encrypted_data: &[u8]) -> Result<Vec<u8>, CookieError> {
        if crate::wsl::is_wsl() {
            Err(CookieError::Dpapi(
                "DPAPI is not available in WSL. Chromium cookies cannot be automatically \
                 extracted. Use manual cookies (Settings → Cookies) or CLI-based authentication \
                 instead. Run CodexBar natively on Windows for automatic cookie extraction."
                    .to_string(),
            ))
        } else {
            Err(CookieError::Dpapi(
                "DPAPI is only available on Windows".to_string(),
            ))
        }
    }

    /// Decrypt a Chromium cookie value
    ///
    /// `pub` for provider-local Chromium-desktop session readers.
    pub fn decrypt_chromium_cookie(
        encrypted_value: &[u8],
        key: &[u8],
    ) -> Result<String, CookieError> {
        if encrypted_value.is_empty() {
            return Ok(String::new());
        }

        // Check for v10/v11 prefix (AES-256-GCM)
        // Need at least: 3 (prefix) + 12 (nonce) + 16 (tag) = 31 bytes minimum
        let has_v10_prefix = encrypted_value.len() >= 31 && &encrypted_value[0..3] == b"v10";
        let has_v11_prefix = encrypted_value.len() >= 31 && &encrypted_value[0..3] == b"v11";
        let has_v20_prefix = encrypted_value.len() >= 3 && &encrypted_value[0..3] == b"v20";

        if has_v20_prefix {
            // Modern Chromium-based browsers on Windows use App-Bound Encryption for these
            // cookies. Treating the blob as old DPAPI data produces a misleading
            // DPAPI or "no cookies found" error even though the user is signed in.
            // The browser is not known here. extract_chromium_cookies skips the
            // cookie and attributes the browser when it reports the failure.
            return Err(CookieError::AppBoundEncryption {
                browsers: Vec::new(),
            });
        }

        if has_v10_prefix || has_v11_prefix {
            let prefix = &encrypted_value[0..3];
            tracing::debug!(
                "Decrypting cookie with {} prefix, {} bytes total",
                String::from_utf8_lossy(prefix),
                encrypted_value.len(),
            );

            // v10/v11: 3 byte prefix + 12 byte nonce + ciphertext + 16 byte tag
            let nonce = &encrypted_value[3..15];
            let ciphertext = &encrypted_value[15..];

            let cipher = Aes256Gcm::new_from_slice(key)
                .map_err(|e| CookieError::Decryption(format!("cipher init: {}", e)))?;

            let nonce_obj = Nonce::from_slice(nonce);

            let plaintext = cipher.decrypt(nonce_obj, ciphertext).map_err(|e| {
                tracing::debug!("AES-GCM decrypt failed: {}", e);
                CookieError::Decryption(format!("decrypt: {}", e))
            })?;

            tracing::debug!("Decrypted {} bytes successfully", plaintext.len(),);

            // Some Chromium versions prepend metadata bytes before the actual
            // cookie value in the AES-GCM plaintext.  If the leading bytes look
            // non-ASCII, skip up to a 32-byte internal header to find the start
            // of the cookie string.  This is distinct from App-Bound Encryption
            // (ABE): ABE failures are caught upstream as AES-GCM authentication
            // errors and never reach this point.
            let value_bytes = if plaintext.len() > 32 {
                // Check if first 32 bytes are garbage (non-ASCII)
                let has_garbage_prefix = plaintext[..32].iter().any(|&b| !(32..=127).contains(&b));
                if has_garbage_prefix {
                    // Find where ASCII text starts (skip prefix)
                    let start = plaintext
                        .iter()
                        .position(|&b| {
                            // Look for common cookie value start chars
                            b.is_ascii_alphanumeric() || b == b'"' || b == b'{'
                        })
                        .unwrap_or(0);

                    // But use a minimum of 32 bytes prefix for App-Bound Encryption
                    let actual_start = if start < 32 && plaintext.len() > 32 {
                        32
                    } else {
                        start
                    };

                    tracing::debug!(
                        "Skipping {} byte prefix (App-Bound Encryption)",
                        actual_start
                    );
                    &plaintext[actual_start..]
                } else {
                    &plaintext[..]
                }
            } else {
                &plaintext[..]
            };

            String::from_utf8(value_bytes.to_vec()).map_err(|e| {
                tracing::debug!("UTF-8 conversion failed after prefix strip: {}", e);
                CookieError::Decryption(e.to_string())
            })
        } else {
            tracing::debug!(
                "Cookie not v10/v11 format, total {} bytes",
                encrypted_value.len()
            );
            // Old format: DPAPI encrypted directly
            let decrypted = Self::dpapi_decrypt(encrypted_value)?;
            String::from_utf8(decrypted).map_err(|e| CookieError::Decryption(e.to_string()))
        }
    }

    /// Extract cookies from Firefox
    fn extract_firefox_cookies(
        profile: &BrowserProfile,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError> {
        let cookies_db = profile.path.join("cookies.sqlite");

        if !cookies_db.exists() {
            return Err(CookieError::NotFound(format!(
                "Cookies database not found for Firefox profile {}",
                profile.name
            )));
        }

        let rows = cookie_host_index::read_rows(
            &cookies_db,
            domain,
            "SELECT DISTINCT host FROM moz_cookies",
            Instant::now,
            |temp| Self::query_firefox_cookies(temp, domain),
        )?;
        Ok(rows.unwrap_or_default())
    }

    /// Reads the cookies whose host matches `domain`.
    fn query_firefox_cookies(db: &Path, domain: &str) -> Result<Vec<Cookie>, CookieError> {
        let conn = Connection::open(db)?;
        let domain_pattern = format!("%{}", domain);
        let dot_domain_pattern = format!(".{}", domain);

        let mut stmt = conn.prepare(
            "SELECT name, value, host, path, expiry, isSecure, isHttpOnly
             FROM moz_cookies
             WHERE host LIKE ?1 OR host LIKE ?2",
        )?;

        let rows = stmt.query_map([&domain_pattern, &dot_domain_pattern], |row| {
            Ok(Cookie {
                name: row.get(0)?,
                value: row.get(1)?,
                domain: row.get(2)?,
                path: row.get(3)?,
                expires: row.get(4).ok(),
                is_secure: row.get::<_, i32>(5)? != 0,
                is_http_only: row.get::<_, i32>(6)? != 0,
            })
        })?;

        let mut cookies = Vec::new();
        for row in rows {
            let cookie = row?;
            if domain_matches(&cookie.domain, domain) {
                cookies.push(cookie);
            }
        }
        Ok(cookies)
    }

    /// Read a file using shared mode to handle locked files
    #[cfg(windows)]
    fn read_file_shared(path: &Path) -> Result<String, CookieError> {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x00000001;
        const FILE_SHARE_WRITE: u32 = 0x00000002;
        const FILE_SHARE_DELETE: u32 = 0x00000004;

        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)?;

        let mut content = String::new();
        file.read_to_string(&mut content)?;
        Ok(content)
    }

    #[cfg(not(windows))]
    fn read_file_shared(path: &Path) -> Result<String, CookieError> {
        Ok(std::fs::read_to_string(path)?)
    }

    /// Opens a browser database for reading while the browser may still hold it.
    /// Windows sharing flags let it read files that are locked by other processes.
    pub(super) fn open_shared(path: &Path) -> std::io::Result<std::fs::File> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            const FILE_SHARE_READ: u32 = 0x00000001;
            const FILE_SHARE_WRITE: u32 = 0x00000002;
            const FILE_SHARE_DELETE: u32 = 0x00000004;

            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(path)
        }

        #[cfg(not(windows))]
        {
            std::fs::File::open(path)
        }
    }

    /// Copy a file to a temp location
    /// Uses Windows-specific file sharing to handle locked files
    pub(super) fn copy_to_temp(path: &Path) -> Result<TempCopy, CookieError> {
        let temp_dir = std::env::temp_dir();
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // The guard exists before the copy starts, so a failed or partial copy
        // is deleted too.
        let temp_path =
            TempCopy(temp_dir.join(format!("codexbar_{}_{}", uuid::Uuid::new_v4(), file_name)));
        #[cfg(test)]
        super::cookie_host_index::record_copy(path);

        #[cfg(windows)]
        {
            use std::fs::File;
            use std::io::{Read, Write};

            let mut contents = Vec::new();
            Self::open_shared(path)?.read_to_end(&mut contents)?;

            let mut dst = File::create(&temp_path.0)?;
            dst.write_all(&contents)?;
        }

        #[cfg(not(windows))]
        {
            std::fs::copy(path, &temp_path.0)?;
        }

        Ok(temp_path)
    }

    /// Build a cookie header string for HTTP requests
    pub fn build_cookie_header(cookies: &[Cookie]) -> String {
        cookies
            .iter()
            .map(|c| c.to_header_value())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Temp copy of a browser cookie database. Dropping it deletes the file, so
/// an early return never leaves cookie values in the temp folder (Firefox
/// stores them in plain text). Drop SQLite handles first: Windows can't
/// delete a file that is still open.
pub(super) struct TempCopy(std::path::PathBuf);

impl AsRef<Path> for TempCopy {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        let _cleanup = std::fs::remove_file(&self.0);
    }
}

pub(super) fn domain_matches(host_key: &str, domain: &str) -> bool {
    let host = host_key.trim().trim_end_matches('.').to_ascii_lowercase();
    let domain = domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    host == domain || host == format!(".{domain}") || host.ends_with(&format!(".{domain}"))
}

/// Helper to get cookies for a specific domain from any available browser.
///
/// Stops at the first browser with any matching cookie and reads no further
/// browser. Providers that validate the session and must move on after an
/// auth failure iterate a [`BrowserCookieScan`] instead.
pub fn get_cookies_for_domain(domain: &str) -> Result<Vec<Cookie>, CookieError> {
    in_saved_choice(domain, || {
        let mut scan = BrowserCookieScan::new(&[domain]);
        match scan.next() {
            Some(candidate) => Ok(candidate.cookies),
            None => Err(scan.exhaustion_error()),
        }
    })
}

/// Run `f` under the provider's saved browser choice for `domain` when no
/// choice is already scoped on this thread.
fn in_saved_choice<T>(domain: &str, f: impl FnOnce() -> T) -> T {
    // Callers on spawn_blocking threads lose the task-local, so recover the
    // provider's saved choice from its cookie domain.
    if super::choice::current().is_none() {
        let browser_id = super::choice::for_domain(&crate::settings::Settings::load(), domain);
        super::choice::sync_scoped(browser_id, f)
    } else {
        f()
    }
}

/// Get cookie-header candidates from every detected browser that has readable
/// cookies for a domain.
///
/// Reads every browser up front; prefer iterating a [`BrowserCookieScan`] so
/// later browsers are read only when an earlier session is rejected.
pub fn get_cookie_headers_for_domain(
    domain: &str,
) -> Result<Vec<(BrowserType, String)>, CookieError> {
    in_saved_choice(domain, || get_cookie_headers_for_domain_in_scope(domain))
}

fn get_cookie_headers_for_domain_in_scope(
    domain: &str,
) -> Result<Vec<(BrowserType, String)>, CookieError> {
    let mut scan = BrowserCookieScan::new(&[domain]);
    let headers = scan
        .by_ref()
        .map(|candidate| (candidate.browser, candidate.header()))
        .collect::<Vec<_>>();
    if headers.is_empty() {
        return Err(scan.exhaustion_error());
    }
    Ok(headers)
}

/// Get cookie candidates from every detected browser that has readable cookies
/// for a domain, preserving browser order and cookie metadata for provider-side
/// host filtering. Reports App-Bound Encryption when it is the only blocker.
pub fn get_cookies_by_browser_for_domain(
    domain: &str,
) -> Result<Vec<(BrowserType, Vec<Cookie>)>, CookieError> {
    in_saved_choice(domain, || {
        let mut scan = BrowserCookieScan::new(&[domain]);
        let candidates = scan
            .by_ref()
            .map(|candidate| (candidate.browser, candidate.cookies))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err(scan.exhaustion_error());
        }
        Ok(candidates)
    })
}

/// Get a cookie header string for a domain
pub fn get_cookie_header(domain: &str) -> Result<String, CookieError> {
    let cookies = get_cookies_for_domain(domain)?;
    Ok(CookieExtractor::build_cookie_header(&cookies))
}

/// Get a cookie header string from the first domain that has readable cookies.
pub fn get_cookie_header_for_domains(domains: &[&str]) -> Result<String, CookieError> {
    let mut scan = BrowserCookieScan::new(domains);
    match scan.next() {
        Some(candidate) => Ok(candidate.header()),
        None => Err(scan.exhaustion_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_copy_is_deleted_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cookies.sqlite");
        std::fs::write(&source, b"not a database").unwrap();

        let copy = CookieExtractor::copy_to_temp(&source).unwrap();
        let copied = copy.0.clone();
        assert!(copied.exists());

        // An early return (here: the copy isn't a database) still drops the guard.
        let early: Result<(), CookieError> = (|| {
            let copy = copy;
            let conn = Connection::open(&copy)?;
            conn.prepare("SELECT name FROM moz_cookies")?;
            Ok(())
        })();
        assert!(early.is_err());
        assert!(!copied.exists());
    }

    #[test]
    fn request_scope_keeps_host_and_dotted_parent_cookies_only() {
        let scope = CookieRequestScope {
            scan_domain: "example.com",
            host: "app.example.com",
        };
        assert!(scope.applies_to("app.example.com"));
        assert!(scope.applies_to(".app.example.com"));
        assert!(scope.applies_to(".example.com"));
        assert!(!scope.applies_to("example.com"));
        assert!(!scope.applies_to("EXAMPLE.COM."));
        assert!(!scope.applies_to("mail.example.com"));
        assert!(!scope.applies_to("deep.app.example.com"));
        assert!(!scope.applies_to("badexample.com"));
        assert!(!scope.applies_to(""));
    }

    #[test]
    fn host_only_cookie_is_not_sent_to_subdomains() {
        let subdomain = CookieRequestScope {
            scan_domain: "example.com",
            host: "app.example.com",
        };
        // A host-only cookie (stored without a leading dot) is sent to the
        // exact host only; a browser would not send it to a subdomain.
        assert!(!subdomain.applies_to("example.com"));
        assert!(subdomain.applies_to(".example.com"));

        let exact = CookieRequestScope {
            scan_domain: "example.com",
            host: "example.com",
        };
        assert!(exact.applies_to("example.com"));
        assert!(exact.applies_to(".example.com"));
    }

    #[test]
    fn domain_matching_requires_boundary() {
        assert!(domain_matches("chatgpt.com", "chatgpt.com"));
        assert!(domain_matches(".chatgpt.com", "chatgpt.com"));
        assert!(domain_matches("auth.chatgpt.com", "chatgpt.com"));
        assert!(domain_matches("AUTH.CHATGPT.COM.", "chatgpt.com"));
        assert!(!domain_matches("evilchatgpt.com", "chatgpt.com"));
        assert!(!domain_matches("chatgpt.com.evil.test", "chatgpt.com"));
    }

    /// One blocked browser keeps the singular remedy; three or more join with
    /// commas and a final "and".
    #[test]
    fn test_abe_error_wording_for_one_and_three_browsers() {
        assert_eq!(
            CookieError::AppBoundEncryption {
                browsers: vec![BrowserType::Chrome],
            }
            .to_string(),
            "Chromium App-Bound Encryption blocked automatic import from Google Chrome. \
             Paste the Cookie header manually, or use Firefox if that browser has the same login."
        );
        assert_eq!(
            CookieError::AppBoundEncryption {
                browsers: vec![BrowserType::Chrome, BrowserType::Edge, BrowserType::Arc,],
            }
            .to_string(),
            "Chromium App-Bound Encryption blocked automatic import from Google Chrome, \
             Microsoft Edge and Arc. Paste the Cookie header manually, or sign in with Firefox instead."
        );
    }

    /// An unattributed ABE error keeps the generic wording rather than naming nobody.
    #[test]
    fn test_abe_error_without_browser_uses_generic_message() {
        let msg = CookieError::AppBoundEncryption {
            browsers: Vec::new(),
        }
        .to_string();
        assert!(
            msg.starts_with("Chromium App-Bound Encryption is blocking automatic browser import.")
        );
        assert!(msg.contains("Paste the Cookie header manually"));
    }

    #[test]
    fn test_abe_error_names_selected_brave_browser() {
        let msg = CookieError::AppBoundEncryption {
            browsers: vec![BrowserType::Brave],
        }
        .user_message_for_browser(BrowserType::Brave);
        assert!(msg.contains("Brave"), "ABE error should name Brave");
        assert!(
            msg.contains("Chromium App-Bound Encryption"),
            "ABE error should explain the Chromium mechanism"
        );
        assert!(
            msg.contains("Paste") || msg.contains("manual"),
            "ABE error should preserve an actionable fallback"
        );
    }

    /// Verify that modern Chromium `v20` cookies are recognized as App-Bound
    /// Encryption instead of being misrouted through legacy DPAPI decryption.
    #[test]
    fn test_v20_cookie_reports_app_bound_encryption() {
        let mut encrypted_value = b"v20".to_vec();
        encrypted_value.extend_from_slice(&[0x42; 48]);
        let key = [0_u8; 32];

        let err = CookieExtractor::decrypt_chromium_cookie(&encrypted_value, &key)
            .expect_err("v20 cookies should report App-Bound Encryption");

        assert!(
            matches!(err, CookieError::AppBoundEncryption { .. }),
            "expected AppBoundEncryption, got {err:?}"
        );
    }

    /// Verify that ABE detection returns false for a Local State JSON without the field.
    #[test]
    fn test_detect_abe_absent() {
        use std::io::Write;

        let dir = std::env::temp_dir();
        let path = dir.join("codexbar_test_local_state_no_abe.json");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            write!(f, r#"{{"os_crypt":{{"encrypted_key":"QUJDREVGR0g="}}}}"#).unwrap();
        }
        let detected = CookieExtractor::detect_app_bound_encryption(&path);
        let _cleanup = std::fs::remove_file(&path);
        assert!(!detected, "ABE should not be detected when field is absent");
    }

    /// Verify that ABE detection returns true for a Local State JSON with the ABE field.
    #[test]
    fn test_detect_abe_present() {
        use std::io::Write;

        let dir = std::env::temp_dir();
        let path = dir.join("codexbar_test_local_state_abe.json");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            write!(
                f,
                r#"{{"os_crypt":{{"encrypted_key":"QUJDREVGR0g=","app_bound_encrypted_key":"c29tZWtleQ=="}}}}"#
            )
            .unwrap();
        }
        let detected = CookieExtractor::detect_app_bound_encryption(&path);
        let _cleanup = std::fs::remove_file(&path);
        assert!(detected, "ABE should be detected when field is present");
    }
}
