//! Wire validation for sponsored run outcome-row metadata.
//! Ported from `common/src/ads/sponsored-run-funnel-metadata.ts`.

pub use crate::sponsored_run_funnel_builder::*;

use serde_json::Value;

use crate::sponsored_client_version::SPONSORED_CLIENT_VERSION_PATTERN;
use crate::sponsored_execution_surface::{
    SPONSORED_CLOUD_EXECUTION_SURFACE, is_sponsored_run_execution_surface,
};
use crate::sponsored_run_evidence::parse_sponsored_run_evidence;

const METADATA_KEYS: &[&str] = &[
    "run_evidence",
    "execution_mode",
    "execution_surface",
    "client",
    "os",
    "containment",
    "from_state",
    "failure_code",
    "diagnostic_reason",
    "llm_called",
    "client_version",
];

fn valid_execution_surface(value: &str) -> bool {
    value == "cloud"
        || value == SPONSORED_CLOUD_EXECUTION_SURFACE
        || is_sponsored_run_execution_surface(Some(value))
}

/// Validate the strict wire shape.
pub fn is_valid_sponsored_run_funnel_metadata(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if !object.keys().all(|key| METADATA_KEYS.contains(&key.as_str())) {
        return false;
    }
    let Some(mode) = object.get("execution_mode").and_then(Value::as_str) else {
        return false;
    };
    if !SPONSORED_RUN_EXECUTION_MODES.contains(&mode) {
        return false;
    }
    if let Some(evidence) = object.get("run_evidence")
        && parse_sponsored_run_evidence(Some(evidence)).is_none()
    {
        return false;
    }
    if let Some(surface) = object.get("execution_surface")
        && !surface
            .as_str()
            .is_some_and(valid_execution_surface)
    {
        return false;
    }
    if let Some(client) = object.get("client")
        && !client
            .as_str()
            .is_some_and(|client| SPONSORED_RUN_CLIENTS.contains(&client))
    {
        return false;
    }
    if let Some(os) = object.get("os")
        && !os.as_str().is_some_and(|os| SPONSORED_RUN_OS.contains(&os))
    {
        return false;
    }
    if let Some(containment) = object.get("containment")
        && containment.as_str() != Some("floor")
    {
        return false;
    }
    if let Some(from_state) = object.get("from_state")
        && !from_state
            .as_str()
            .is_some_and(|state| SPONSORED_RUN_FROM_STATES.contains(&state))
    {
        return false;
    }
    if let Some(failure_code) = object.get("failure_code")
        && !failure_code
            .as_str()
            .is_some_and(|code| SPONSORED_RUN_FAILURE_CODES.contains(&code))
    {
        return false;
    }
    if let Some(diagnostic) = object.get("diagnostic_reason") {
        let Some(diagnostic) = diagnostic.as_str() else {
            return false;
        };
        let len = diagnostic.encode_utf16().count();
        if !(1..=SPONSORED_FUNNEL_DIAGNOSTIC_MAX).contains(&len) {
            return false;
        }
    }
    if let Some(llm_called) = object.get("llm_called")
        && !llm_called.is_boolean()
    {
        return false;
    }
    if let Some(version) = object.get("client_version")
        && !version
            .as_str()
            .is_some_and(|version| SPONSORED_CLIENT_VERSION_PATTERN.is_match(version))
    {
        return false;
    }
    true
}

/// Validate the receiver shape: an unknown failure code becomes `other`.
pub fn parse_sponsored_run_funnel_metadata_receiver(value: &Value) -> Option<Value> {
    let mut normalized = value.clone();
    if let Value::Object(object) = &mut normalized {
        let unknown_code = object
            .get("failure_code")
            .and_then(Value::as_str)
            .is_some_and(|code| !SPONSORED_RUN_FAILURE_CODES.contains(&code));
        if unknown_code {
            object.insert(
                "failure_code".to_string(),
                Value::String("other".to_string()),
            );
        }
    }
    is_valid_sponsored_run_funnel_metadata(&normalized).then_some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_failure_code_is_receiver_normalized() {
        let row = json!({"execution_mode": "cloud", "failure_code": "future_code"});
        assert!(!is_valid_sponsored_run_funnel_metadata(&row));
        let normalized = parse_sponsored_run_funnel_metadata_receiver(&row).expect("valid");
        assert_eq!(normalized["failure_code"], "other");
    }
}
