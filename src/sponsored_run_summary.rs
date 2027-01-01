//! Advertiser-facing closing explanation, never a transcript.
//! Ported from `common/src/ads/sponsored-run-summary.ts`.

use std::sync::LazyLock;

use regex::{Captures, Regex};

pub const SPONSORED_RUN_SUMMARY_MAX: usize = 800;

pub const SPONSORED_RUN_SUMMARY_INSTRUCTION: &str =
    "Before ending a completed or blocked run, call report_sponsored_run_summary if available. Write two or three plain sentences for the advertiser explaining what actually completed, what failed or remains unverified, and why. Base it on the final checks and conversion observations. Do not claim success for unfinished work. No user identities, project details, code, file paths, URLs, account IDs, credentials or copied page/tool output. This summary explains the result; it does not determine success or count conversions.";

static CODE_FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"```[\s\S]*?(?:```|$)").expect("fence pattern is valid"));
static BEARER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:authorization\s*:\s*)?Bearer\s+\S+")
        .expect("bearer pattern is valid")
});
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:api[ _-]?key|token|secret|password)\s*[:=]\s*\S+")
        .expect("credential pattern is valid")
});
static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-z][a-z0-9+.-]*://\S+").expect("url pattern is valid")
});
static EMAIL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9_.+-]+@[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)+")
        .expect("email pattern is valid")
});
static WINDOWS_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-z]:[\\/][^\s;,)]*").expect("windows path pattern is valid")
});
static POSIX_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r##"(^|[\s(=:`'"])~?/[^\s;,)`'"]+"##).expect("posix path pattern is valid")
});
static REPO_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)+\.[A-Za-z0-9]{1,8}\b")
        .expect("repo path pattern is valid")
});
static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Za-z0-9_+=.-]{24,}\b").expect("identifier pattern is valid")
});
static CONTROL_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x1f\x7f]").expect("control pattern is valid"));
static WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace pattern is valid"));

fn is_dev_null_path(path: &str) -> bool {
    match path.strip_prefix("dev/null") {
        Some(rest) => rest
            .chars()
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_')),
        None => false,
    }
}

fn redact_posix_path(caps: &Captures<'_>) -> String {
    let whole = caps.get(0).map_or("", |m| m.as_str());
    let prefix = caps.get(1).map_or("", |m| m.as_str());
    let rest = &whole[prefix.len()..];
    let path = rest.strip_prefix('~').unwrap_or(rest);
    let path = path.strip_prefix('/').unwrap_or(path);
    if is_dev_null_path(path) {
        whole.to_string()
    } else {
        format!("{prefix}[path omitted]")
    }
}

fn slice_utf16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_units {
        text.to_string()
    } else {
        String::from_utf16_lossy(&units[..max_units])
    }
}

/// The scrubbed summary, capped at 800 UTF-16 units, or `None` when empty.
pub fn scrub_sponsored_run_summary(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let head = slice_utf16(raw, 4_000);
    let mut text = CODE_FENCE.replace_all(&head, "[code omitted]").into_owned();
    text = BEARER
        .replace_all(&text, "[credential omitted]")
        .into_owned();
    text = CREDENTIAL
        .replace_all(&text, "[credential omitted]")
        .into_owned();
    text = URL_PATTERN
        .replace_all(&text, "[url omitted]")
        .into_owned();
    text = EMAIL_PATTERN
        .replace_all(&text, "[email omitted]")
        .into_owned();
    text = WINDOWS_PATH
        .replace_all(&text, "[path omitted]")
        .into_owned();
    text = POSIX_PATH.replace_all(&text, redact_posix_path).into_owned();
    text = REPO_PATH
        .replace_all(&text, "[path omitted]")
        .into_owned();
    text = IDENTIFIER
        .replace_all(&text, "[identifier omitted]")
        .into_owned();
    text = CONTROL_CHARS.replace_all(&text, " ").into_owned();
    text = WHITESPACE.replace_all(&text, " ").trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(slice_utf16(&text, SPONSORED_RUN_SUMMARY_MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_scrubs_code_and_credentials() {
        let text = scrub_sponsored_run_summary(Some(
            "Done. Bearer abc123 key: value\n```rust\nfn main() {}\n```",
        ))
        .expect("summary");
        assert!(text.contains("[credential omitted]"));
        assert!(text.contains("[code omitted]"));
        assert!(!text.contains("abc123"));
        assert!(!text.contains("fn main"));
    }

    #[test]
    fn empty_summary_is_none() {
        assert_eq!(scrub_sponsored_run_summary(Some("   ")), None);
        assert_eq!(scrub_sponsored_run_summary(None), None);
    }
}
