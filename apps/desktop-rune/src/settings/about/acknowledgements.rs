use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

const THIRD_PARTY_NOTICES: &str =
    include_str!("../../../../desktop-tauri/src/generated/third-party-notices.json");

pub struct Ack {
    pub name: String,
    pub authors: Vec<String>,
    pub url: String,
    pub license: String,
    pub notices: Vec<Notice>,
}

pub struct Notice {
    pub text: String,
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

/// Schema version 1 only; notices whose text is missing are dropped.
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

pub fn load() -> &'static Result<Vec<Ack>, String> {
    static ACKS: OnceLock<Result<Vec<Ack>, String>> = OnceLock::new();
    ACKS.get_or_init(|| parse_notices(THIRD_PARTY_NOTICES))
}

/// Up to three authors in full; otherwise the first two, then the `others` label.
pub fn author_summary(authors: &[String], others: &str) -> String {
    if authors.len() <= 3 {
        return authors.join(", ");
    }
    format!("{}, {}, {}", authors[0], authors[1], others)
}

/// SPDX identifiers from a license expression, in order, without duplicates.
pub fn spdx_ids(license: &str) -> Vec<String> {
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

pub fn spdx_url(id: &str) -> String {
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
mod tests {
    use super::*;

    #[test]
    fn author_summary_joins_short_lists() {
        let authors = vec!["A".to_string(), "B".to_string()];
        assert_eq!(author_summary(&authors, "and 0 others"), "A, B");
    }

    #[test]
    fn author_summary_collapses_long_lists() {
        let authors: Vec<String> = ["A", "B", "C", "D"].iter().map(|a| a.to_string()).collect();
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
        let acks = load().as_ref().expect("bundled notices parse");
        assert!(!acks.is_empty());
    }

    #[test]
    fn notices_with_missing_text_are_dropped() {
        let raw = r#"{"schemaVersion":1,"texts":{},"components":[{"name":"x","notices":[{"file":"LICENSE","textId":"missing"}]}]}"#;
        let acks = parse_notices(raw).expect("valid schema");
        assert_eq!(acks.len(), 1);
        assert!(acks[0].notices.is_empty());
    }

    #[test]
    fn other_schema_versions_yield_nothing() {
        let raw = r#"{"schemaVersion":2,"texts":{},"components":[{"name":"x"}]}"#;
        assert!(parse_notices(raw).expect("valid json").is_empty());
    }
}
