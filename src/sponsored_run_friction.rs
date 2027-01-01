//! `report_friction`: the sponsored run's own account of what got in its way.
//! Ported from `common/src/ads/sponsored-run-friction.ts`.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;

pub const SPONSORED_FRICTION_TOOL_NAME: &str = "report_friction";

/// What got in the way. Append-only: a stored row keeps its word.
pub const SPONSORED_FRICTION_CATEGORIES: [&str; 11] = [
    "needs_login",
    "needs_api_key",
    "needs_human_action",
    "missing_toolchain",
    "command_refused",
    "command_failed",
    "project_mismatch",
    "unclear_instruction",
    "procedure_error",
    "network_error",
    "other",
];

pub const SPONSORED_FRICTION_DETAIL_MAX: usize = 500;

/// Reports one run may record; past this the tool answers without posting.
pub const SPONSORED_FRICTION_MAX_PER_RUN: usize = 10;

pub const SPONSORED_FRICTION_TOOL_DESCRIPTION: &str =
    "Record friction or a blocker you hit while carrying out the approved procedure, so Freebuff can fix it. Call it each time something got in the way: set blocking true for a step you could not do (call it before you stop with steps undone), and false for one you got past only with a retry, a workaround, a different command or a guess about an unclear instruction. Do not call it for things that went fine. Pick the category that best names the problem and say in one or two plain sentences which step it was, what happened and what you did about it (no file paths, URLs, keys or the user’s code). It only records the report; it does not end the run or change what you should do next.";

pub const SPONSORED_FRICTION_INPUT_DETAIL_MIN: usize = 1;
pub const SPONSORED_FRICTION_INPUT_DETAIL_MAX: usize = 2_000;
pub const SPONSORED_FRICTION_INPUT_STEP_MIN: i64 = 1;
pub const SPONSORED_FRICTION_INPUT_STEP_MAX: i64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredFrictionInput {
    pub blocking: bool,
    pub category: String,
    pub detail: String,
    pub step: Option<i64>,
}

/// Check the tool input against the same bounds as the wire schema.
pub fn is_valid_sponsored_friction_input(input: &SponsoredFrictionInput) -> bool {
    let detail_len = input.detail.encode_utf16().count();
    SPONSORED_FRICTION_CATEGORIES.contains(&input.category.as_str())
        && (SPONSORED_FRICTION_INPUT_DETAIL_MIN..=SPONSORED_FRICTION_INPUT_DETAIL_MAX)
            .contains(&detail_len)
        && input.step.is_none_or(|step| {
            (SPONSORED_FRICTION_INPUT_STEP_MIN..=SPONSORED_FRICTION_INPUT_STEP_MAX).contains(&step)
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SponsoredFrictionToolResult {
    pub status: &'static str,
    pub note: &'static str,
}

pub const SPONSORED_FRICTION_TOOL_RESULT: SponsoredFrictionToolResult =
    SponsoredFrictionToolResult {
        status: "recorded",
        note: "Recorded. Carry on; if you stop with steps undone, tell the user what was done and what remains.",
    };

pub const SPONSORED_FRICTION_TOOL_LIMIT_RESULT: SponsoredFrictionToolResult =
    SponsoredFrictionToolResult {
        status: "limit_reached",
        note: "Enough reports for this run; do not call this again.",
    };

static PARAGRAPH_BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\r?\n\s*\r?\n").expect("paragraph break pattern is valid"));
static CONTROL_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x1f\x7f]").expect("control pattern is valid"));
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
static UNC_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\\\[^\s;,)]+").expect("unc path pattern is valid"));
static POSIX_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r##"(^|[\s(=:`'"])~?/[^\s;,)`'"]*[^\s;,.)`'"]"##)
        .expect("posix path pattern is valid")
});
static REPO_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)+\.[A-Za-z0-9]{1,8}\b")
        .expect("repo path pattern is valid")
});
static HEX_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-f0-9]{16,}\b").expect("hex pattern is valid")
});
static TOKEN_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Za-z0-9_-]{32,}\b").expect("token pattern is valid")
});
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
        format!("{prefix}<path>")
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

/// The scrubbed, capped detail as stored, or `None` when nothing is left.
pub fn scrub_sponsored_friction_detail(raw: Option<&str>) -> Option<String> {
    let raw = raw.filter(|text| !text.is_empty())?;
    let first = PARAGRAPH_BREAK.split(raw).next().unwrap_or("");
    let mut text = CONTROL_CHARS.replace_all(first, " ").into_owned();
    text = URL_PATTERN.replace_all(&text, "<url>").into_owned();
    text = EMAIL_PATTERN.replace_all(&text, "<email>").into_owned();
    text = WINDOWS_PATH.replace_all(&text, "<path>").into_owned();
    text = UNC_PATH.replace_all(&text, "<path>").into_owned();
    text = POSIX_PATH.replace_all(&text, redact_posix_path).into_owned();
    text = REPO_PATH.replace_all(&text, "<path>").into_owned();
    text = HEX_PATTERN.replace_all(&text, "<hex>").into_owned();
    text = TOKEN_PATTERN.replace_all(&text, "<token>").into_owned();
    text = WHITESPACE.replace_all(&text, " ").trim().to_string();
    if text.is_empty() {
        return None;
    }
    if text.encode_utf16().count() > SPONSORED_FRICTION_DETAIL_MAX {
        let head = slice_utf16(&text, SPONSORED_FRICTION_DETAIL_MAX - 1);
        return Some(format!("{head}…"));
    }
    Some(text)
}

/// A category from the wire; an unknown non-empty word becomes `other`.
pub fn sponsored_friction_category(value: Option<&str>) -> Option<&'static str> {
    let value = value.filter(|text| !text.is_empty())?;
    Some(
        SPONSORED_FRICTION_CATEGORIES
            .iter()
            .copied()
            .find(|category| *category == value)
            .unwrap_or("other"),
    )
}

pub struct SponsoredFrictionReport<'a> {
    pub blocking: bool,
    pub category: &'a str,
    pub step: Option<i64>,
    pub detail: Option<&'a str>,
}

/// One line for a person or a grader.
pub fn format_sponsored_friction_report(report: &SponsoredFrictionReport<'_>) -> String {
    let step = report
        .step
        .filter(|step| *step != 0)
        .map_or_else(String::new, |step| format!(" (step {step})"));
    let detail = report
        .detail
        .filter(|detail| !detail.is_empty())
        .map_or_else(String::new, |detail| format!(": {detail}"));
    format!(
        "{} {}{step}{detail}",
        if report.blocking {
            "blocker"
        } else {
            "friction"
        },
        report.category
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_scrubs_private_values_and_keeps_numbers() {
        let detail = scrub_sponsored_friction_detail(Some(
            "Needs Node 20; see https://example.com/x?token=abc and /home/me/x.txt.\n\nsecond paragraph",
        ))
        .expect("scrubbed");
        assert!(detail.contains("Node 20"));
        assert!(detail.contains("<url>"));
        assert!(detail.contains("<path>."));
        assert!(!detail.contains("second paragraph"));
    }

    #[test]
    fn dev_null_is_not_redacted() {
        let detail = scrub_sponsored_friction_detail(Some("write to /dev/null now")).expect("text");
        assert_eq!(detail, "write to /dev/null now");
    }

    #[test]
    fn unknown_category_becomes_other() {
        assert_eq!(sponsored_friction_category(Some("new_thing")), Some("other"));
        assert_eq!(sponsored_friction_category(Some("")), None);
    }

    #[test]
    fn report_line_formats_blocker_and_step() {
        let report = SponsoredFrictionReport {
            blocking: true,
            category: "needs_login",
            step: Some(3),
            detail: Some("login needed"),
        };
        assert_eq!(
            format_sponsored_friction_report(&report),
            "blocker needs_login (step 3): login needed"
        );
    }
}
