//! Immutable, token-free handoff from the Lab to Desktop.
//! Ported from `common/src/ads/agentic-ad-lab-desktop.ts`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

static SKILL_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("skill id pattern")
});
static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$").expect("version pattern")
});
static SHA256_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^sha256:[a-f0-9]{64}$").expect("sha256 pattern"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabDesktopTestRef {
    pub skill_id: String,
    pub version: String,
    pub sha256: String,
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn valid_ref(reference: &LabDesktopTestRef) -> bool {
    SKILL_ID_RE.is_match(&reference.skill_id)
        && utf16_len(&reference.skill_id) <= 120
        && VERSION_RE.is_match(&reference.version)
        && utf16_len(&reference.version) <= 80
        && SHA256_RE.is_match(&reference.sha256)
}

/// Build the Desktop handoff URL for a validated test reference.
pub fn lab_desktop_test_url(reference: &LabDesktopTestRef) -> Option<String> {
    if !valid_ref(reference) {
        return None;
    }
    let mut url = Url::parse("freebuff://agentic-lab").ok()?;
    url.query_pairs_mut()
        .append_pair("skillId", &reference.skill_id)
        .append_pair("version", &reference.version)
        .append_pair("sha256", &reference.sha256);
    Some(url.to_string())
}

/// Parse a Desktop handoff URL, or `None` when it is not a valid reference.
pub fn parse_lab_desktop_test_url(value: &str) -> Option<LabDesktopTestRef> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "freebuff"
        || url.host_str() != Some("agentic-lab")
        || !matches!(url.path(), "" | "/")
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query_pairs().count() != 3
    {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (key, value) in url.query_pairs() {
        fields.insert(key.into_owned(), value.into_owned());
    }
    if fields.len() != 3 {
        return None;
    }
    let reference = LabDesktopTestRef {
        skill_id: fields.remove("skillId")?,
        version: fields.remove("version")?,
        sha256: fields.remove("sha256")?,
    };
    if !fields.is_empty() || !valid_ref(&reference) {
        return None;
    }
    Some(reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> LabDesktopTestRef {
        LabDesktopTestRef {
            skill_id: "my-skill".to_string(),
            version: "1.2.3-beta.1".to_string(),
            sha256: format!("sha256:{}", "a".repeat(64)),
        }
    }

    #[test]
    fn round_trips_a_valid_handoff_url() {
        let reference = reference();
        let url = lab_desktop_test_url(&reference).expect("url");
        assert!(url.starts_with("freebuff://agentic-lab?"));
        assert_eq!(parse_lab_desktop_test_url(&url), Some(reference));
    }

    #[test]
    fn rejects_foreign_or_extra_urls() {
        let reference = reference();
        let url = lab_desktop_test_url(&reference).expect("url");
        assert!(parse_lab_desktop_test_url(&format!("{url}&extra=1")).is_none());
        assert!(parse_lab_desktop_test_url("https://agentic-lab?skillId=a&version=1.0.0&sha256=x")
            .is_none());
        let bad = LabDesktopTestRef {
            sha256: "sha256:short".to_string(),
            ..reference
        };
        assert!(lab_desktop_test_url(&bad).is_none());
    }
}
