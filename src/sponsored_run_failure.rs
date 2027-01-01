//! Failure explanations for sponsored runs.
//! Ported from `common/src/ads/sponsored-run-failure.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::sponsored_run_evidence::{
    SponsoredBlockerCategory, SponsoredRunEnding, parse_sponsored_run_evidence,
};
use crate::sponsored_run_funnel_builder::scrub_sponsored_diagnostic;

/// The user-facing label for a blocker category.
pub fn sponsored_blocker_label(category: SponsoredBlockerCategory) -> &'static str {
    match category {
        SponsoredBlockerCategory::ScopeCheck => {
            "Changes outside the allowed scope failed verification"
        }
        SponsoredBlockerCategory::NeedsApiKey => "An API key is still required",
        SponsoredBlockerCategory::NeedsLogin => {
            "Account connection or approval is still required"
        }
        SponsoredBlockerCategory::CommandFailed => "A verification command failed",
        SponsoredBlockerCategory::VerificationFailed => "A verification check failed",
    }
}

pub struct SponsoredFailureFriction {
    pub blocking: bool,
    pub category: String,
    pub detail: Option<String>,
    pub step: Option<i64>,
}

static SCOPE_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)scope check|scope-check|file-scope|in-scope.files|out-of-scope")
        .expect("scope marker pattern is valid")
});
static NETWORK_ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"enotfound|econnreset|econnrefused|network request failed|fetch failed|connection timed out|no data was received",
    )
    .expect("network pattern is valid")
});

/// Historical scope reports have no check id. Interpret the category only.
pub fn sponsored_friction_blocker(
    report: &SponsoredFailureFriction,
) -> Option<SponsoredBlockerCategory> {
    if !report.blocking {
        return None;
    }
    if SCOPE_MARKER.is_match(report.detail.as_deref().unwrap_or("")) {
        return Some(SponsoredBlockerCategory::ScopeCheck);
    }
    match report.category.as_str() {
        "needs_api_key" => Some(SponsoredBlockerCategory::NeedsApiKey),
        "needs_login" | "needs_human_action" => Some(SponsoredBlockerCategory::NeedsLogin),
        "command_failed" => Some(SponsoredBlockerCategory::CommandFailed),
        _ => None,
    }
}

pub struct SponsoredFailureExplanation {
    pub label: String,
    pub detail: String,
}

fn slice_utf16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_units {
        text.to_string()
    } else {
        String::from_utf16_lossy(&units[..max_units])
    }
}

/// Explain a sponsored run failure from row metadata and optional friction.
pub fn sponsored_failure_explanation(
    metadata: Option<&Value>,
    friction: Option<&[SponsoredFailureFriction]>,
    assessed_cause: Option<&str>,
) -> SponsoredFailureExplanation {
    let empty = Map::new();
    let m = metadata.and_then(Value::as_object).unwrap_or(&empty);
    let evidence = parse_sponsored_run_evidence(m.get("run_evidence"));
    let diagnostic = m
        .get("diagnostic_reason")
        .and_then(Value::as_str)
        .unwrap_or("");
    let code = m
        .get("failure_code")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text = diagnostic.to_lowercase();
    let ending = evidence.as_ref().map(|evidence| evidence.ending);
    let ended: String = if ending == Some(SponsoredRunEnding::RunnerRestarted)
        || text.contains("cloud runner restarted")
    {
        "The Cloud runner restarted.".to_string()
    } else if text.contains("app-quit") || code.contains("app_quit") {
        "The app quit.".to_string()
    } else if text.contains("provider failed") {
        "The model provider failed.".to_string()
    } else if NETWORK_ERROR.is_match(&text) {
        "The run encountered a network error.".to_string()
    } else if ending == Some(SponsoredRunEnding::GrantExpired)
        || code == "grant_expired"
        || text.starts_with("turn grant-expired")
    {
        "The compute grant expired.".to_string()
    } else if code == "timed_out" {
        "The run stopped reporting and was marked timed out.".to_string()
    } else if ending == Some(SponsoredRunEnding::Closed) || text.starts_with("turn closed") {
        "The session closed.".to_string()
    } else if ending == Some(SponsoredRunEnding::Stopped) || text.starts_with("turn stopped") {
        "The run was stopped.".to_string()
    } else if ending == Some(SponsoredRunEnding::Interrupted)
        || text.starts_with("turn interrupted")
    {
        "The run was interrupted; the initiator was not recorded.".to_string()
    } else if ending == Some(SponsoredRunEnding::Completed) || text.starts_with("turn completed") {
        match code {
            "no_edits" => "The agent turn completed without recorded file edits.".to_string(),
            "partial_edits" => {
                "The agent turn completed, but verification did not pass.".to_string()
            }
            _ => "The agent turn completed, but delivery could not be verified.".to_string(),
        }
    } else {
        let legacy = m
            .get("failure_reason")
            .filter(|value| !value.is_null())
            .or_else(|| m.get("reason").filter(|value| !value.is_null()));
        let legacy = legacy.and_then(Value::as_str).unwrap_or("");
        let reason = if diagnostic.is_empty() {
            legacy
        } else {
            diagnostic
        };
        scrub_sponsored_diagnostic(Some(reason))
            .unwrap_or_else(|| "The run failed; no specific reason was recorded.".to_string())
    };
    if evidence
        .as_ref()
        .is_some_and(|evidence| evidence.verification_pending)
    {
        let suffix = if ending == Some(SponsoredRunEnding::Completed) {
            String::new()
        } else {
            format!(" {ended}")
        };
        return SponsoredFailureExplanation {
            label: "Verification incomplete".to_string(),
            detail: format!(
                "Implementation finished, but user verification is incomplete.{suffix}"
            ),
        };
    }
    let mut blockers: Vec<String> = Vec::new();
    let mut categories: Vec<SponsoredBlockerCategory> = Vec::new();
    for check in evidence
        .as_ref()
        .map(|evidence| evidence.checks.as_slice())
        .unwrap_or(&[])
    {
        if !categories.contains(&check.category) {
            categories.push(check.category);
        }
        let step = if check.step == 0 {
            "Preflight".to_string()
        } else {
            format!("Step {}", check.step)
        };
        blockers.push(format!(
            "{step} ({}): {}.",
            check.check_id,
            sponsored_blocker_label(check.category)
        ));
    }
    let checks_recorded = evidence
        .as_ref()
        .is_some_and(|evidence| evidence.checks_recorded);
    if !checks_recorded {
        for report in friction.unwrap_or(&[]) {
            let Some(category) = sponsored_friction_blocker(report) else {
                continue;
            };
            if categories.contains(&category) {
                continue;
            }
            categories.push(category);
            blockers.push(format!(
                "Agent reported: {}.",
                sponsored_blocker_label(category)
            ));
        }
    }
    if !checks_recorded
        && categories.is_empty()
        && matches!(
            assessed_cause,
            Some("needs_api_key" | "needs_login" | "needs_human_action")
        )
    {
        let category = if assessed_cause == Some("needs_api_key") {
            SponsoredBlockerCategory::NeedsApiKey
        } else {
            SponsoredBlockerCategory::NeedsLogin
        };
        blockers.push(format!(
            "Run assessment: {}.",
            sponsored_blocker_label(category)
        ));
    }
    let label = if categories.contains(&SponsoredBlockerCategory::ScopeCheck)
        || (code == "partial_edits"
            && (ending == Some(SponsoredRunEnding::Completed)
                || text.starts_with("turn completed")))
    {
        "Verification failed"
    } else {
        "Run failed"
    };
    let mut parts: Vec<String> = vec![ended];
    parts.extend(blockers);
    if evidence.as_ref().is_some_and(|evidence| evidence.truncated) {
        parts.push("Additional failed checks were omitted.".to_string());
    }
    let detail = slice_utf16(&parts.join("\n"), 2_000);
    SponsoredFailureExplanation {
        label: label.to_string(),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explains_network_error_and_verification_pending() {
        let metadata = json!({"diagnostic_reason": "fetch failed while downloading"});
        let explanation = sponsored_failure_explanation(Some(&metadata), None, None);
        assert_eq!(explanation.label, "Run failed");
        assert_eq!(explanation.detail, "The run encountered a network error.");

        let metadata = json!({
            "run_evidence": {
                "version": 1,
                "ending": "completed",
                "checks": [],
                "verificationPending": true
            }
        });
        let explanation = sponsored_failure_explanation(Some(&metadata), None, None);
        assert_eq!(explanation.label, "Verification incomplete");
    }

    #[test]
    fn legacy_scope_friction_becomes_scope_check() {
        let report = SponsoredFailureFriction {
            blocking: true,
            category: "command_failed".to_string(),
            detail: Some("file-scope check failed".to_string()),
            step: Some(2),
        };
        assert_eq!(
            sponsored_friction_blocker(&report),
            Some(SponsoredBlockerCategory::ScopeCheck)
        );
        let explanation = sponsored_failure_explanation(None, Some(&[report]), None);
        assert_eq!(explanation.label, "Verification failed");
        assert!(explanation.detail.contains("Agent reported:"));
    }
}
