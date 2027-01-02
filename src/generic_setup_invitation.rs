//! Non-billable discovery invitation schema for a reviewed generic offer.
//! Ported from `common/src/ads/generic-setup-invitation.ts`.

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

pub const GENERIC_SETUP_INVITATION_MIN_DESKTOP_VERSION: [u32; 3] = [0, 0, 124];
pub const GENERIC_INVITATION_READY_DISCOVERY_VERSION: u64 = 1;

pub const GENERIC_SETUP_FRAMEWORKS: &[&str] = &[
    "nextjs",
    "react-vite",
    "nodejs",
    "unknown",
    "unsupported",
];

pub const GENERIC_SETUP_SURFACES: &[&str] =
    &["desktop_macos", "desktop_linux", "desktop_windows"];

pub const GENERIC_SETUP_REASONS: &[&str] = &[
    "no_git_repository",
    "no_committed_head",
    "compatibility_check_required",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenericSetupInvitation {
    pub schema_version: u64,
    pub kind: String,
    pub invitation_id: String,
    pub campaign_id: String,
    pub advertiser_name: String,
    pub headline: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cta: Option<String>,
    pub framework: String,
    pub surface: String,
    pub setup_reason: String,
    pub expires_at: i64,
    pub policy_version: String,
    pub decision_id: String,
}

const ALLOWED_KEYS: &[&str] = &[
    "schemaVersion",
    "kind",
    "invitationId",
    "campaignId",
    "advertiserName",
    "headline",
    "body",
    "cta",
    "framework",
    "surface",
    "setupReason",
    "expiresAt",
    "policyVersion",
    "decisionId",
];

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn require_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    issues: &mut Vec<String>,
) -> Option<String> {
    let Some(value) = object.get(key).and_then(Value::as_str) else {
        issues.push(format!("{key}: expected string"));
        return None;
    };
    let len = utf16_len(value);
    if len < min || len > max {
        issues.push(format!("{key}: wrong length"));
        return None;
    }
    Some(value.to_string())
}

fn require_enum(
    object: &serde_json::Map<String, Value>,
    key: &str,
    choices: &[&str],
    issues: &mut Vec<String>,
) -> Option<String> {
    let Some(value) = object.get(key).and_then(Value::as_str) else {
        issues.push(format!("{key}: expected string"));
        return None;
    };
    if !choices.contains(&value) {
        issues.push(format!("{key}: invalid option"));
        return None;
    }
    Some(value.to_string())
}

fn is_uuid(value: &str) -> bool {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
        .map(|pattern| pattern.is_match(value))
        .unwrap_or(false)
}

pub fn parse_generic_setup_invitation(
    value: &Value,
) -> Result<GenericSetupInvitation, Vec<String>> {
    let Some(object) = value.as_object() else {
        return Err(vec!["expected object".to_string()]);
    };
    let mut issues = Vec::new();
    let known: Vec<&str> = object.keys().map(String::as_str).collect();
    let unknown: Vec<&str> = known
        .iter()
        .filter(|key| !ALLOWED_KEYS.contains(*key))
        .copied()
        .collect();
    for key in unknown {
        issues.push(format!("Unrecognized key: \"{key}\""));
    }

    let schema_version = object.get("schemaVersion").and_then(Value::as_u64);
    if schema_version != Some(1) {
        issues.push("schemaVersion: expected 1".to_string());
    }
    let kind = object.get("kind").and_then(Value::as_str);
    if kind != Some("generic_setup") {
        issues.push("kind: expected generic_setup".to_string());
    }
    let invitation_id = match object.get("invitationId").and_then(Value::as_str) {
        Some(text) if is_uuid(text) => Some(text.to_string()),
        _ => {
            issues.push("invitationId: expected UUID".to_string());
            None
        }
    };
    let campaign_id =
        require_string(object, "campaignId", 1, 128, &mut issues);
    let advertiser_name =
        require_string(object, "advertiserName", 1, 200, &mut issues);
    let headline = require_string(object, "headline", 1, 200, &mut issues);
    let body = require_string(object, "body", 1, 2_000, &mut issues);
    let cta = match object.get("cta") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) if !text.is_empty() && utf16_len(text) <= 80 => {
                Some(text.to_string())
            }
            _ => {
                issues.push("cta: wrong length".to_string());
                None
            }
        },
    };
    let framework = require_enum(
        object,
        "framework",
        GENERIC_SETUP_FRAMEWORKS,
        &mut issues,
    );
    let surface =
        require_enum(object, "surface", GENERIC_SETUP_SURFACES, &mut issues);
    let setup_reason =
        require_enum(object, "setupReason", GENERIC_SETUP_REASONS, &mut issues);
    let expires_at = object
        .get("expiresAt")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0);
    if expires_at.is_none() {
        issues.push("expiresAt: expected positive integer".to_string());
    }
    let policy_version =
        require_string(object, "policyVersion", 1, 80, &mut issues);
    let decision_id = require_string(object, "decisionId", 1, 80, &mut issues);

    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(GenericSetupInvitation {
        schema_version: schema_version.unwrap_or(0),
        kind: kind.unwrap_or_default().to_string(),
        invitation_id: invitation_id.unwrap_or_default(),
        campaign_id: campaign_id.unwrap_or_default(),
        advertiser_name: advertiser_name.unwrap_or_default(),
        headline: headline.unwrap_or_default(),
        body: body.unwrap_or_default(),
        cta,
        framework: framework.unwrap_or_default(),
        surface: surface.unwrap_or_default(),
        setup_reason: setup_reason.unwrap_or_default(),
        expires_at: expires_at.unwrap_or(0),
        policy_version: policy_version.unwrap_or_default(),
        decision_id: decision_id.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "schemaVersion": 1,
            "kind": "generic_setup",
            "invitationId": "00000000-0000-4000-8000-000000000001",
            "campaignId": "c1",
            "advertiserName": "Acme",
            "headline": "Set up Acme",
            "body": "Install and try.",
            "framework": "nextjs",
            "surface": "desktop_macos",
            "setupReason": "no_git_repository",
            "expiresAt": 1700000000000_i64,
            "policyVersion": "1",
            "decisionId": "d1"
        })
    }

    #[test]
    fn parses_strict_invitation() {
        let invitation = parse_generic_setup_invitation(&valid()).expect("valid");
        assert_eq!(invitation.kind, "generic_setup");
        assert_eq!(invitation.cta, None);
        let mut extra = valid();
        extra["extra"] = json!(1);
        assert!(parse_generic_setup_invitation(&extra).is_err());
        let mut bad = valid();
        bad["framework"] = json!("django");
        bad["expiresAt"] = json!(0);
        let issues = parse_generic_setup_invitation(&bad).expect_err("invalid");
        assert_eq!(issues.len(), 2);
        let mut with_cta = valid();
        with_cta["cta"] = json!("Get started");
        let parsed = parse_generic_setup_invitation(&with_cta).expect("cta");
        assert_eq!(parsed.cta.as_deref(), Some("Get started"));
    }
}
