//! Structured evidence for a sponsored run ending.
//! Ported from `common/src/ads/sponsored-run-evidence.ts`.

use serde::Serialize;
use serde_json::Value;

use crate::sponsored_in_place::SponsoredTurnEnding;
use crate::sponsored_run_summary::{SPONSORED_RUN_SUMMARY_MAX, scrub_sponsored_run_summary};

/// Step check fields this evidence builder reads from a step drive result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredStepCheckResult {
    pub id: String,
    pub kind: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredStepResult {
    pub number: i64,
    pub id: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub fixes: i64,
    pub checks: Vec<SponsoredStepCheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredStepDriveResult {
    pub skill: String,
    pub steps: Vec<SponsoredStepResult>,
    pub delivered: bool,
    pub fixes: i64,
    pub stopped_because: Option<String>,
    pub preflight: Vec<SponsoredStepCheckResult>,
}

/// Only final human steps remain; setup that precedes implementation is not verification.
pub fn sponsored_user_verification_pending(result: &SponsoredStepDriveResult) -> bool {
    let first_pending = result
        .steps
        .iter()
        .position(|step| step.status == "needs_user")
        .map_or(-1, |index| index as i64);
    result.delivered
        && result.stopped_because.is_none()
        && first_pending > 0
        && result.steps.iter().any(|step| step.kind == "agent")
        && result.steps.iter().enumerate().all(|(index, step)| {
            if (index as i64) < first_pending {
                step.status == "passed"
            } else {
                step.kind == "user" && (step.status == "passed" || step.status == "needs_user")
            }
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredBlockerCategory {
    ScopeCheck,
    NeedsApiKey,
    NeedsLogin,
    CommandFailed,
    VerificationFailed,
}

impl SponsoredBlockerCategory {
    pub const ALL: [Self; 5] = [
        Self::ScopeCheck,
        Self::NeedsApiKey,
        Self::NeedsLogin,
        Self::CommandFailed,
        Self::VerificationFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScopeCheck => "scope_check",
            Self::NeedsApiKey => "needs_api_key",
            Self::NeedsLogin => "needs_login",
            Self::CommandFailed => "command_failed",
            Self::VerificationFailed => "verification_failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredRunEnding {
    Completed,
    Stopped,
    Closed,
    Interrupted,
    Error,
    GrantExpired,
    RunnerRestarted,
}

impl SponsoredRunEnding {
    pub const ALL: [Self; 7] = [
        Self::Completed,
        Self::Stopped,
        Self::Closed,
        Self::Interrupted,
        Self::Error,
        Self::GrantExpired,
        Self::RunnerRestarted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Stopped => "stopped",
            Self::Closed => "closed",
            Self::Interrupted => "interrupted",
            Self::Error => "error",
            Self::GrantExpired => "grant_expired",
            Self::RunnerRestarted => "runner_restarted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|ending| ending.as_str() == value)
    }

    pub fn from_turn_ending(ending: SponsoredTurnEnding) -> Self {
        match ending {
            SponsoredTurnEnding::Completed => Self::Completed,
            SponsoredTurnEnding::Stopped => Self::Stopped,
            SponsoredTurnEnding::Closed => Self::Closed,
            SponsoredTurnEnding::Interrupted => Self::Interrupted,
            SponsoredTurnEnding::Error => Self::Error,
            SponsoredTurnEnding::GrantExpired => Self::GrantExpired,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredEvidenceCheck {
    pub step: i64,
    pub check_id: String,
    pub category: SponsoredBlockerCategory,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_summary: Option<String>,
    pub version: u64,
    pub ending: SponsoredRunEnding,
    pub checks: Vec<SponsoredEvidenceCheck>,
    #[serde(skip_serializing_if = "is_false")]
    pub checks_recorded: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub verification_pending: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub truncated: bool,
}

pub const SPONSORED_EVIDENCE_CHECK_LIMIT: usize = 20;

fn is_json_one(value: &Value) -> bool {
    let Value::Number(number) = value else {
        return false;
    };
    number.as_i64() == Some(1)
        || number.as_u64() == Some(1)
        || number.as_f64() == Some(1.0)
}

fn valid_check_id(value: &str) -> bool {
    let len = value.len();
    (1..=64).contains(&len)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn check_step_integer(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if !number.is_finite() || number.fract() != 0.0 || !(0.0..=100.0).contains(&number) {
        return None;
    }
    Some(number as i64)
}

fn keys_allowed(object: &serde_json::Map<String, Value>, allowed: &[&str]) -> bool {
    object.keys().all(|key| allowed.contains(&key.as_str()))
}

/// Parse and validate evidence from an untrusted JSON value.
pub fn parse_sponsored_run_evidence(value: Option<&Value>) -> Option<SponsoredRunEvidence> {
    let value = value?;
    let object = value.as_object()?;
    if !keys_allowed(
        object,
        &[
            "version",
            "agentSummary",
            "ending",
            "checks",
            "checksRecorded",
            "verificationPending",
            "truncated",
        ],
    ) {
        return None;
    }
    if let Some(summary) = object.get("agentSummary") {
        let summary = summary.as_str()?;
        if summary.trim().is_empty() || summary.encode_utf16().count() > SPONSORED_RUN_SUMMARY_MAX {
            return None;
        }
    }
    if !object.get("version").is_some_and(is_json_one) {
        return None;
    }
    let ending = SponsoredRunEnding::parse(object.get("ending")?.as_str()?)?;
    let verification_pending = match object.get("verificationPending") {
        None => false,
        Some(Value::Bool(true)) => {
            if !matches!(
                ending,
                SponsoredRunEnding::Completed
                    | SponsoredRunEnding::Closed
                    | SponsoredRunEnding::Stopped
                    | SponsoredRunEnding::Interrupted
            ) {
                return None;
            }
            true
        }
        Some(_) => return None,
    };
    let checks_recorded = match object.get("checksRecorded") {
        None => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return None,
    };
    let truncated = match object.get("truncated") {
        None => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return None,
    };
    let raw_checks = object.get("checks")?.as_array()?;
    if raw_checks.len() > SPONSORED_EVIDENCE_CHECK_LIMIT {
        return None;
    }
    let mut checks = Vec::with_capacity(raw_checks.len());
    for raw in raw_checks {
        let check = raw.as_object()?;
        if !keys_allowed(check, &["step", "checkId", "category"]) {
            return None;
        }
        let step = check_step_integer(check.get("step")?)?;
        let check_id = check.get("checkId")?.as_str()?;
        if !valid_check_id(check_id) {
            return None;
        }
        let category = SponsoredBlockerCategory::parse(check.get("category")?.as_str()?)?;
        checks.push(SponsoredEvidenceCheck {
            step,
            check_id: check_id.to_string(),
            category,
        });
    }
    let agent_summary = object
        .get("agentSummary")
        .and_then(Value::as_str)
        .and_then(|summary| scrub_sponsored_run_summary(Some(summary)))
        .filter(|summary| !summary.is_empty());
    Some(SponsoredRunEvidence {
        agent_summary,
        version: 1,
        ending,
        checks,
        checks_recorded,
        verification_pending,
        truncated,
    })
}

/// Recover evidence from the last run report payload.
pub fn sponsored_evidence_from_report(payload: Option<&str>) -> Option<SponsoredRunEvidence> {
    let payload = payload.filter(|value| !value.is_empty())?;
    let parsed: Value = serde_json::from_str(payload).ok()?;
    parse_sponsored_run_evidence(parsed.get("runEvidence"))
}

fn blocker_category_for_check_kind(kind: &str) -> SponsoredBlockerCategory {
    match kind {
        "changes_within" => SponsoredBlockerCategory::ScopeCheck,
        "credential_provided" => SponsoredBlockerCategory::NeedsApiKey,
        "user_confirmed" => SponsoredBlockerCategory::NeedsLogin,
        "command_succeeds" | "script_passes" => SponsoredBlockerCategory::CommandFailed,
        _ => SponsoredBlockerCategory::VerificationFailed,
    }
}

/// Build evidence from a turn ending and optional driven steps.
pub fn sponsored_run_evidence(
    ending: SponsoredTurnEnding,
    steps: Option<&SponsoredStepDriveResult>,
    error_text: Option<&str>,
) -> SponsoredRunEvidence {
    let mut checks: Vec<SponsoredEvidenceCheck> = Vec::new();
    let mut push_checks = |step_number: i64, checks_in: &[SponsoredStepCheckResult]| {
        for check in checks_in {
            if check.status != "fail" {
                continue;
            }
            checks.push(SponsoredEvidenceCheck {
                step: step_number,
                check_id: if valid_check_id(&check.id) {
                    check.id.clone()
                } else {
                    "unknown".to_string()
                },
                category: blocker_category_for_check_kind(&check.kind),
            });
        }
    };
    if let Some(steps) = steps {
        push_checks(0, &steps.preflight);
        for step in &steps.steps {
            push_checks(step.number, &step.checks);
        }
    }
    let cloud_restarted = error_text
        .unwrap_or("")
        .to_lowercase()
        .contains("cloud runner restarted");
    let resolved_ending = if cloud_restarted {
        SponsoredRunEnding::RunnerRestarted
    } else {
        SponsoredRunEnding::from_turn_ending(ending)
    };
    let verification_pending = steps.is_some_and(sponsored_user_verification_pending)
        && matches!(
            ending,
            SponsoredTurnEnding::Completed
                | SponsoredTurnEnding::Closed
                | SponsoredTurnEnding::Stopped
                | SponsoredTurnEnding::Interrupted
        )
        && !cloud_restarted;
    let checks_recorded = steps.is_some_and(|steps| {
        !steps.preflight.is_empty() || steps.steps.iter().any(|step| !step.checks.is_empty())
    });
    let truncated = checks.len() > SPONSORED_EVIDENCE_CHECK_LIMIT;
    checks.truncate(SPONSORED_EVIDENCE_CHECK_LIMIT);
    SponsoredRunEvidence {
        agent_summary: None,
        version: 1,
        ending: resolved_ending,
        checks,
        checks_recorded,
        verification_pending,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(id: &str, kind: &str, status: &str) -> SponsoredStepCheckResult {
        SponsoredStepCheckResult {
            id: id.to_string(),
            kind: kind.to_string(),
            status: status.to_string(),
        }
    }

    #[test]
    fn evidence_rejects_unknown_keys_and_too_many_checks() {
        assert!(parse_sponsored_run_evidence(Some(&json!({
            "version": 1,
            "ending": "completed",
            "checks": [],
            "extra": true
        })))
        .is_none());
        let mut checks = Vec::new();
        for i in 0..25 {
            checks.push(SponsoredEvidenceCheck {
                step: i,
                check_id: format!("c{i}"),
                category: SponsoredBlockerCategory::VerificationFailed,
            });
        }
        let evidence = SponsoredRunEvidence {
            agent_summary: None,
            version: 1,
            ending: SponsoredRunEnding::Completed,
            checks,
            checks_recorded: true,
            verification_pending: false,
            truncated: true,
        };
        let parsed = parse_sponsored_run_evidence(Some(&serde_json::to_value(evidence).unwrap()));
        assert!(parsed.is_none());
    }

    #[test]
    fn build_evidence_collects_failed_checks_and_restart() {
        let steps = SponsoredStepDriveResult {
            skill: "s".to_string(),
            steps: vec![SponsoredStepResult {
                number: 1,
                id: "step".to_string(),
                title: "Step".to_string(),
                kind: "agent".to_string(),
                status: "blocked".to_string(),
                fixes: 0,
                checks: vec![check("scope", "changes_within", "fail")],
            }],
            delivered: false,
            fixes: 0,
            stopped_because: None,
            preflight: vec![],
        };
        let evidence = sponsored_run_evidence(
            SponsoredTurnEnding::Error,
            Some(&steps),
            Some("Cloud Runner Restarted"),
        );
        assert_eq!(evidence.ending, SponsoredRunEnding::RunnerRestarted);
        assert_eq!(evidence.checks.len(), 1);
        assert_eq!(evidence.checks[0].category, SponsoredBlockerCategory::ScopeCheck);
        assert!(evidence.checks_recorded);
    }
}
