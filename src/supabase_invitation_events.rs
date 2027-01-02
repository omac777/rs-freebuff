//! Non-billable, privacy-bounded lifecycle facts for a setup invitation.
//! Ported from `common/src/ads/supabase-invitation-events.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

pub const SUPABASE_INVITATION_EVENTS: [&str; 12] = [
    "returned",
    "displayed",
    "clicked",
    "compatibility_ready",
    "compatibility_blocked",
    "setup_inspected",
    "setup_approved",
    "setup_declined",
    "setup_started",
    "setup_completed",
    "setup_failed",
    "proposal_linked",
];

/// Never carries local paths, command output, or arbitrary error strings.
pub const SUPABASE_INVITATION_EVENT_REASONS: [&str; 12] = [
    "git_root",
    "enclosing_repository",
    "no_repository",
    "git_unavailable",
    "unborn_repository",
    "broken_repository",
    "permission_denied",
    "timed_out",
    "unsafe_path",
    "other_incompatibility",
    "inspection_failed",
    "too_many_files",
];

static UUID_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
        .expect("uuid pattern valid")
});

fn is_uuid(value: &str) -> bool {
    UUID_PATTERN.is_match(value)
}

fn is_event(value: &str) -> bool {
    SUPABASE_INVITATION_EVENTS.contains(&value)
}

fn is_reason(value: &str) -> bool {
    SUPABASE_INVITATION_EVENT_REASONS.contains(&value)
}

/// Validate a request body against the strict schema. Returns the first issue
/// as a `key: message` string; unknown keys are refused.
pub fn validate_supabase_invitation_event_request(body: &Value) -> Result<Map<String, Value>, String> {
    let Some(object) = body.as_object() else {
        return Err(": expected an object".to_string());
    };
    let known = [
        "eventId",
        "invitationId",
        "attributionToken",
        "event",
        "clientVersion",
        "attemptId",
        "proposalId",
        "reason",
        "occurredAt",
    ];
    for key in object.keys() {
        if !known.contains(&key.as_str()) {
            return Err(format!("{key}: unrecognized key"));
        }
    }
    let required_string = |key: &str, min: usize, max: usize| -> Result<String, String> {
        let value = object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{key}: expected a string"))?;
        let length = value.encode_utf16().count();
        if length < min || length > max {
            return Err(format!("{key}: string length out of bounds"));
        }
        Ok(value.to_string())
    };
    for key in ["eventId", "invitationId"] {
        let value = required_string(key, 0, usize::MAX)?;
        if !is_uuid(&value) {
            return Err(format!("{key}: invalid uuid"));
        }
    }
    required_string("attributionToken", 1, 1024)?;
    let event = object
        .get("event")
        .and_then(Value::as_str)
        .ok_or_else(|| "event: expected a string".to_string())?;
    if !is_event(event) {
        return Err("event: invalid value".to_string());
    }
    required_string("clientVersion", 1, 64)?;
    if let Some(value) = object.get("attemptId") {
        match value.as_str() {
            Some(text) if is_uuid(text) => {}
            _ => return Err("attemptId: invalid value".to_string()),
        }
    }
    if let Some(value) = object.get("proposalId") {
        let Some(text) = value.as_str() else {
            return Err("proposalId: expected a string".to_string());
        };
        let length = text.encode_utf16().count();
        if !(1..=256).contains(&length) {
            return Err("proposalId: string length out of bounds".to_string());
        }
    }
    if let Some(value) = object.get("reason") {
        match value.as_str() {
            Some(text) if is_reason(text) => {}
            _ => return Err("reason: invalid value".to_string()),
        }
    }
    let occurred = object
        .get("occurredAt")
        .and_then(Value::as_i64)
        .ok_or_else(|| "occurredAt: expected a number".to_string())?;
    if occurred <= 0 {
        return Err("occurredAt: number must be positive".to_string());
    }
    if let Some(value) = object.get("occurredAt").and_then(Value::as_f64)
        && (!value.is_finite() || value.fract() != 0.0)
    {
        return Err("occurredAt: expected an integer".to_string());
    }
    Ok(object.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "eventId": "123e4567-e89b-12d3-a456-426614174000",
            "invitationId": "223e4567-e89b-12d3-a456-426614174000",
            "attributionToken": "token",
            "event": "clicked",
            "clientVersion": "1.2.3",
            "occurredAt": 1_700_000_000
        })
    }

    #[test]
    fn accepts_valid_request_and_optional_fields() {
        assert!(validate_supabase_invitation_event_request(&valid()).is_ok());
        let with_optionals = json!({
            "eventId": "123e4567-e89b-12d3-a456-426614174000",
            "invitationId": "223e4567-e89b-12d3-a456-426614174000",
            "attributionToken": "token",
            "event": "setup_failed",
            "clientVersion": "1.2.3",
            "attemptId": "323e4567-e89b-12d3-a456-426614174000",
            "proposalId": "proposal-1",
            "reason": "git_unavailable",
            "occurredAt": 10
        });
        assert!(validate_supabase_invitation_event_request(&with_optionals).is_ok());
    }

    #[test]
    fn rejects_unknown_keys_and_bad_values() {
        let mut extra = valid();
        extra["unexpected"] = json!(true);
        assert!(validate_supabase_invitation_event_request(&extra).is_err());
        let mut bad_event = valid();
        bad_event["event"] = json!("unknown");
        assert!(validate_supabase_invitation_event_request(&bad_event).is_err());
        let mut bad_time = valid();
        bad_time["occurredAt"] = json!(0);
        assert!(validate_supabase_invitation_event_request(&bad_time).is_err());
        let mut bad_uuid = valid();
        bad_uuid["eventId"] = json!("not-a-uuid");
        assert!(validate_supabase_invitation_event_request(&bad_uuid).is_err());
    }
}
