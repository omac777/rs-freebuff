//! Outcome-row metadata for sponsored runs.
//! Ported from `common/src/ads/sponsored-run-funnel-builder.ts`.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;
use serde_json::Value;

use crate::sponsored_client_version::SPONSORED_CLIENT_VERSION_PATTERN;
use crate::sponsored_execution_surface::is_sponsored_run_execution_surface;
use crate::sponsored_in_place::SPONSORED_PARTIAL_EDITS_MARKER;
use crate::sponsored_run_evidence::{
    SponsoredRunEvidence, parse_sponsored_run_evidence, sponsored_evidence_from_report,
};

pub const SPONSORED_RUN_EXECUTION_MODES: &[&str] = &["cloud", "worktree", "in_place"];
pub const SPONSORED_RUN_OS: &[&str] = &["macos", "linux", "windows"];
pub const SPONSORED_RUN_CLIENTS: &[&str] = &["desktop", "cli", "web", "cloud", "chat"];
pub const SPONSORED_RUN_FROM_STATES: &[&str] = &["accepted", "running"];

pub const SPONSORED_RUN_FAILURE_CODES: &[&str] = &[
    "accept_failed",
    "accept_identity_changed",
    "containment_mismatch",
    "resume_declined",
    "app_quit",
    "interrupted",
    "grant_expired",
    "verdict_undecided",
    "commit_follow_up_failed",
    "no_edits",
    "no_commit",
    "turn_error",
    "unclassified",
    "never_started_dismissed",
    "never_started_queue_expired",
    "never_started_connect_dismissed",
    "never_started_app_quit",
    "never_started_inputs_dropped",
    "never_started_other",
    "verification_incomplete",
    "partial_edits",
    "funding_refused",
    "timed_out",
    "workspace_prepare_failed",
    "proposal_missing",
    "proposal_not_accepted",
    "no_thread_ref",
    "thread_missing",
    "not_sponsored",
    "thread_status_not_pending",
    "thread_busy",
    "project_missing",
    "no_sandbox",
    "isolation_unsupported",
    "workspace_not_ready",
    "no_access_tier",
    "user_missing",
    "gate_refused",
    "empty_procedure",
    "finished_no_changes",
    "run_missing",
    "run_error",
    "run_cancelled",
    "run_paused",
    "run_timed_out",
    "run_unknown",
    "unknown",
    "other",
];

pub const SPONSORED_NEVER_STARTED_PREFIX: &str = "never-started";
pub const SPONSORED_FUNDING_REFUSED_PREFIX: &str = "funding-refused";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredNeverStartedReasons {
    pub dismissed: &'static str,
    pub queue_expired: &'static str,
    pub connect_dismissed: &'static str,
    pub app_quit: &'static str,
    pub inputs_dropped: &'static str,
}

pub const SPONSORED_NEVER_STARTED_REASONS: SponsoredNeverStartedReasons =
    SponsoredNeverStartedReasons {
        dismissed: "dismissed_while_queued",
        queue_expired: "queue_wait_expired",
        connect_dismissed: "dismissed_during_connect",
        app_quit: "app_quit",
        inputs_dropped: "inputs_dropped",
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredNeverStartedReason {
    Dismissed,
    QueueExpired,
    ConnectDismissed,
    AppQuit,
    InputsDropped,
}

impl SponsoredNeverStartedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dismissed => SPONSORED_NEVER_STARTED_REASONS.dismissed,
            Self::QueueExpired => SPONSORED_NEVER_STARTED_REASONS.queue_expired,
            Self::ConnectDismissed => SPONSORED_NEVER_STARTED_REASONS.connect_dismissed,
            Self::AppQuit => SPONSORED_NEVER_STARTED_REASONS.app_quit,
            Self::InputsDropped => SPONSORED_NEVER_STARTED_REASONS.inputs_dropped,
        }
    }
}

pub fn sponsored_never_started_diagnostic(
    reason: SponsoredNeverStartedReason,
    detail: &str,
) -> String {
    format!(
        "{SPONSORED_NEVER_STARTED_PREFIX}: {}: {detail}",
        reason.as_str()
    )
}

pub fn sponsored_funding_refused_diagnostic(reason: &str) -> String {
    format!("{SPONSORED_FUNDING_REFUSED_PREFIX}: {reason}")
}

pub const SPONSORED_NEVER_STARTED_FAILURE_CODES: &[&str] = &[
    "never_started_dismissed",
    "never_started_queue_expired",
    "never_started_connect_dismissed",
    "never_started_app_quit",
    "never_started_inputs_dropped",
    "never_started_other",
];

pub fn is_sponsored_never_started_failure(code: Option<&str>) -> bool {
    code.is_some_and(|code| SPONSORED_NEVER_STARTED_FAILURE_CODES.contains(&code))
}

pub const SPONSORED_FUNNEL_DIAGNOSTIC_MAX: usize = 200;
pub const SPONSORED_RUN_OUTCOME_FUNNEL_EVENTS: &[&str] =
    &["run_failed", "run_committed", "run_delivered"];

pub fn is_sponsored_run_outcome_funnel_event(value: &str) -> bool {
    SPONSORED_RUN_OUTCOME_FUNNEL_EVENTS.contains(&value)
}

#[derive(Debug, Clone, Default)]
pub struct SponsoredRunAcceptanceFacts {
    pub surface: Option<String>,
    pub containment: Option<String>,
    pub client_version: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SponsoredRunFunnelRowFacts {
    pub project_id: Option<Value>,
    pub in_place_execution: Option<bool>,
    pub execution_surface: Option<String>,
    pub surface: Option<String>,
    pub acceptance: Option<SponsoredRunAcceptanceFacts>,
    pub run_evidence: Option<Value>,
    pub last_run_report_payload: Option<String>,
    pub diagnostic_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredRunFunnelMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_evidence: Option<SponsoredRunEvidence>,
    pub execution_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub containment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_called: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
}

fn os_by_surface(surface: &str) -> Option<&'static str> {
    match surface {
        "desktop_macos" | "cli_macos" => Some("macos"),
        "desktop_linux" | "cli_linux" | "cli_wsl" | "cloud_linux" => Some("linux"),
        "desktop_windows" => Some("windows"),
        _ => None,
    }
}

fn never_started_code(text: &str) -> &'static str {
    let rest = &text[SPONSORED_NEVER_STARTED_PREFIX.len()..];
    if !rest.starts_with(": ") {
        return "never_started_other";
    }
    let body = &rest[2..];
    if body.starts_with("the conversation was") {
        return "never_started_inputs_dropped";
    }
    let token = body
        .split(|c: char| c == ':' || c == ';' || c.is_whitespace())
        .next()
        .unwrap_or("");
    match token {
        "dismissed_while_queued" => "never_started_dismissed",
        "queue_wait_expired" => "never_started_queue_expired",
        "dismissed_during_connect" => "never_started_connect_dismissed",
        "app_quit" | "app-quit" => "never_started_app_quit",
        "inputs_dropped" => "never_started_inputs_dropped",
        _ => "never_started_other",
    }
}

/// The closed code for a failure.
pub fn sponsored_run_failure_code(
    refusal: Option<&str>,
    diagnostic_reason: Option<&str>,
) -> &'static str {
    if let Some(refusal) = refusal.map(str::trim).filter(|value| !value.is_empty()) {
        return SPONSORED_RUN_FAILURE_CODES
            .iter()
            .copied()
            .find(|code| *code == refusal)
            .unwrap_or("other");
    }
    let text = diagnostic_reason
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if text.is_empty() {
        return "unclassified";
    }
    if text.starts_with(SPONSORED_NEVER_STARTED_PREFIX) {
        return never_started_code(&text);
    }
    if text.starts_with(SPONSORED_FUNDING_REFUSED_PREFIX) {
        return "funding_refused";
    }
    if text.starts_with("accept-identity-changed") {
        return "accept_identity_changed";
    }
    if text.starts_with("accept-failed") {
        return "accept_failed";
    }
    if text.starts_with("containment-mismatch") {
        return "containment_mismatch";
    }
    if text.starts_with("resume-declined") {
        return "resume_declined";
    }
    if text.starts_with("stale-sweep") {
        return "timed_out";
    }
    if text.starts_with("app-quit") {
        return "app_quit";
    }
    if text.starts_with("interrupted") {
        return "interrupted";
    }
    if text.contains("the verdict could not be decided") {
        return "verdict_undecided";
    }
    if text.contains("commit follow-up") {
        return "commit_follow_up_failed";
    }
    if text.contains(SPONSORED_PARTIAL_EDITS_MARKER) {
        return "partial_edits";
    }
    if text.starts_with("turn grant-expired") {
        return "grant_expired";
    }
    if text.starts_with("turn interrupted")
        || text.starts_with("turn stopped")
        || text.starts_with("turn closed")
    {
        return "interrupted";
    }
    if text.starts_with("turn error") {
        return "turn_error";
    }
    if text.starts_with("turn completed") {
        return if text.contains("recorded no file edits") {
            "no_edits"
        } else {
            "no_commit"
        };
    }
    "unclassified"
}

const NO_TURN_CODES: &[&str] = &[
    "accept_failed",
    "accept_identity_changed",
    "containment_mismatch",
    "resume_declined",
    "workspace_prepare_failed",
    "proposal_missing",
    "proposal_not_accepted",
    "no_thread_ref",
    "thread_missing",
    "not_sponsored",
    "thread_status_not_pending",
    "thread_busy",
    "project_missing",
    "no_sandbox",
    "isolation_unsupported",
    "workspace_not_ready",
    "no_access_tier",
    "user_missing",
    "gate_refused",
    "empty_procedure",
    "never_started_dismissed",
    "never_started_queue_expired",
    "never_started_connect_dismissed",
    "never_started_app_quit",
    "never_started_inputs_dropped",
    "never_started_other",
    "funding_refused",
];

const TURN_RAN_CODES: &[&str] = &[
    "finished_no_changes",
    "no_edits",
    "no_commit",
    "commit_follow_up_failed",
    "verification_incomplete",
    "partial_edits",
];

static CONTROL_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x1f\x7f]").expect("control pattern is valid"));
static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-z][a-z0-9+.-]*://\S+").expect("url pattern is valid")
});
static EMAIL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9_.+-]+@[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)+")
        .expect("email pattern is valid")
});
static BACKTICK_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`[^`]*`").expect("backtick quoted pattern is valid"));
static DOUBLE_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[^"]*""#).expect("double quoted pattern is valid"));
static SINGLE_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(^|[\s(=:])'[^']*'").expect("single quoted pattern is valid"));
static WINDOWS_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-z]:[\\/][^\s;,)]*").expect("windows path pattern is valid")
});
static UNC_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\\\[^\s;,)]+").expect("unc path pattern is valid"));
static POSIX_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|[\s(=:])~?/[^\s;,)]+").expect("posix path pattern is valid")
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
static NUMBERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9]+").expect("number pattern is valid"));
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

fn redact_single_quoted(caps: &Captures<'_>) -> String {
    let prefix = caps.get(1).map_or("", |m| m.as_str());
    format!("{prefix}<quoted>")
}

fn slice_utf16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_units {
        text.to_string()
    } else {
        String::from_utf16_lossy(&units[..max_units])
    }
}

/// The scrubbed, capped copy of a diagnostic for the funnel.
pub fn scrub_sponsored_diagnostic(raw: Option<&str>) -> Option<String> {
    let raw = raw.filter(|text| !text.is_empty())?;
    let first = raw.split('\n').next().unwrap_or("");
    let mut text = CONTROL_CHARS.replace_all(first, " ").into_owned();
    text = URL_PATTERN.replace_all(&text, "<url>").into_owned();
    text = EMAIL_PATTERN.replace_all(&text, "<email>").into_owned();
    text = BACKTICK_QUOTED.replace_all(&text, "<quoted>").into_owned();
    text = DOUBLE_QUOTED.replace_all(&text, "<quoted>").into_owned();
    text = SINGLE_QUOTED
        .replace_all(&text, redact_single_quoted)
        .into_owned();
    text = WINDOWS_PATH.replace_all(&text, "<path>").into_owned();
    text = UNC_PATH.replace_all(&text, "<path>").into_owned();
    text = POSIX_PATH.replace_all(&text, redact_posix_path).into_owned();
    text = REPO_PATH.replace_all(&text, "<path>").into_owned();
    text = HEX_PATTERN.replace_all(&text, "<hex>").into_owned();
    text = TOKEN_PATTERN.replace_all(&text, "<token>").into_owned();
    text = NUMBERS.replace_all(&text, "N").into_owned();
    text = WHITESPACE.replace_all(&text, " ").trim().to_string();
    if text.is_empty() {
        return None;
    }
    if text.encode_utf16().count() > SPONSORED_FUNNEL_DIAGNOSTIC_MAX {
        let head = slice_utf16(&text, SPONSORED_FUNNEL_DIAGNOSTIC_MAX - 1);
        return Some(format!("{head}…"));
    }
    Some(text)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|value| value != 0.0 && !value.is_nan()),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The metadata for one outcome row, from the proposal row after the transition.
pub fn build_sponsored_run_funnel_metadata(
    event_type: &str,
    row: &SponsoredRunFunnelRowFacts,
    from_state: Option<&str>,
    refusal: Option<&str>,
) -> SponsoredRunFunnelMetadata {
    let client_raw = row
        .acceptance
        .as_ref()
        .and_then(|acceptance| acceptance.surface.as_deref())
        .or(row.surface.as_deref());
    let client = client_raw
        .and_then(|raw| SPONSORED_RUN_CLIENTS.iter().copied().find(|c| *c == raw))
        .map(str::to_string);
    let has_project = row.project_id.as_ref().is_some_and(is_truthy);
    let web_run = !has_project && client.as_deref() == Some("web");
    let execution_mode = if has_project || web_run {
        "cloud"
    } else if row.in_place_execution == Some(true) {
        "in_place"
    } else {
        "worktree"
    };
    let surface = row
        .execution_surface
        .as_deref()
        .filter(|surface| is_sponsored_run_execution_surface(Some(surface)));
    let execution_surface = surface.map(str::to_string).or_else(|| {
        (execution_mode == "cloud").then(|| "cloud".to_string())
    });
    let os = if let Some(surface) = surface {
        os_by_surface(surface).map(str::to_string)
    } else if web_run {
        Some("linux".to_string())
    } else {
        None
    };
    let valid_from_state = from_state
        .and_then(|state| SPONSORED_RUN_FROM_STATES.iter().copied().find(|s| *s == state));
    let evidence = parse_sponsored_run_evidence(row.run_evidence.as_ref())
        .or_else(|| sponsored_evidence_from_report(row.last_run_report_payload.as_deref()));
    let diagnostic = scrub_sponsored_diagnostic(row.diagnostic_reason.as_deref());
    let valid_client_version = row
        .acceptance
        .as_ref()
        .and_then(|acceptance| acceptance.client_version.as_deref())
        .filter(|version| SPONSORED_CLIENT_VERSION_PATTERN.is_match(version))
        .map(str::to_string);
    let verification_pending = evidence
        .as_ref()
        .is_some_and(|evidence| evidence.verification_pending);
    let mut failure_code: Option<String> = None;
    let mut llm_called: Option<bool> = None;
    if event_type == "run_failed" {
        let code = if verification_pending {
            "verification_incomplete"
        } else {
            sponsored_run_failure_code(refusal, row.diagnostic_reason.as_deref())
        };
        if NO_TURN_CODES.contains(&code) {
            llm_called = Some(false);
        } else if TURN_RAN_CODES.contains(&code) {
            llm_called = Some(true);
        } else if code == "timed_out"
            && execution_mode == "cloud"
            && valid_from_state == Some("accepted")
        {
            llm_called = Some(false);
        }
        failure_code = Some(code.to_string());
    } else {
        llm_called = Some(true);
    }
    SponsoredRunFunnelMetadata {
        run_evidence: evidence,
        execution_mode: execution_mode.to_string(),
        execution_surface,
        client,
        os,
        containment: row
            .acceptance
            .as_ref()
            .and_then(|acceptance| acceptance.containment.as_deref())
            .filter(|containment| *containment == "floor")
            .map(str::to_string),
        from_state: valid_from_state.map(str::to_string),
        failure_code,
        diagnostic_reason: diagnostic,
        llm_called,
        client_version: valid_client_version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_scrub_keeps_dev_null_and_masks_numbers() {
        assert_eq!(
            scrub_sponsored_diagnostic(Some("turn error: 95 minutes at /dev/null")).as_deref(),
            Some("turn error: N minutes at /dev/null")
        );
        assert_eq!(
            scrub_sponsored_diagnostic(Some("bad path /home/me/x.txt and 'a secret'")).as_deref(),
            Some("bad path <path> and <quoted>")
        );
    }

    #[test]
    fn failure_code_order_and_never_started() {
        assert_eq!(
            sponsored_run_failure_code(None, Some("turn completed; partial changes (1 file)")),
            "partial_edits"
        );
        assert_eq!(
            sponsored_run_failure_code(None, Some("never-started: queue_wait_expired: queued")),
            "never_started_queue_expired"
        );
        assert_eq!(
            sponsored_run_failure_code(Some("run_busy"), None),
            "other"
        );
    }
}
