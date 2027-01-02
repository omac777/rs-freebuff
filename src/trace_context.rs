//! Optional ad request trace context.
//! Ported from `common/src/ads/trace-context.ts`.

use regex::Regex;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdTraceContext {
    pub trace_session_id: String,
    pub previous_run_id: Option<String>,
}

fn uuid_or_null(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(text)) = value else {
        return None;
    };
    let pattern = Regex::new(
        r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    )
    .ok()?;
    if pattern.is_match(text) {
        Some(text.to_lowercase())
    } else {
        None
    }
}

/// The trace context carried by a request body's `traceContext`.
pub fn parse_ad_trace_context(value: &Value) -> Option<AdTraceContext> {
    let record = value.as_object()?;
    let trace_session_id = uuid_or_null(record.get("traceSessionId"))?;
    let previous_run_id = uuid_or_null(record.get("previousRunId"));
    Some(AdTraceContext {
        trace_session_id,
        previous_run_id,
    })
}

/// The client side: the context for a conversation whose SDK state is
/// `run_state`.
pub fn ad_trace_context_from_run_state(
    run_state: &Value,
    fallback_trace_session_id: Option<&str>,
) -> Option<AdTraceContext> {
    let state = run_state.as_object();
    let trace_value: Value;
    let trace_session_id = match state.and_then(|object| object.get("traceSessionId")) {
        Some(value) => value,
        None => match fallback_trace_session_id {
            Some(text) => {
                trace_value = Value::String(text.to_string());
                &trace_value
            }
            None => &Value::Null,
        },
    };
    let previous_run_id = state
        .and_then(|object| object.get("sessionState"))
        .and_then(Value::as_object)
        .and_then(|object| object.get("mainAgentState"))
        .and_then(Value::as_object)
        .and_then(|object| object.get("runId"));
    let mut object = serde_json::Map::new();
    object.insert("traceSessionId".to_string(), trace_session_id.clone());
    if let Some(run_id) = previous_run_id {
        object.insert("previousRunId".to_string(), run_id.clone());
    }
    parse_ad_trace_context(&Value::Object(object))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "00000000-0000-4000-8000-000000000001";
    const RUN: &str = "00000000-0000-4000-8000-000000000002";

    #[test]
    fn parses_and_normalises_trace_context() {
        let parsed = parse_ad_trace_context(&json!({
            "traceSessionId": SESSION.to_uppercase(),
            "previousRunId": RUN
        }))
        .expect("context");
        assert_eq!(parsed.trace_session_id, SESSION);
        assert_eq!(parsed.previous_run_id.as_deref(), Some(RUN));
        let parsed = parse_ad_trace_context(&json!({
            "traceSessionId": SESSION,
            "previousRunId": "bad"
        }))
        .expect("context");
        assert_eq!(parsed.previous_run_id, None);
        assert!(parse_ad_trace_context(&json!({ "previousRunId": RUN })).is_none());
        assert!(parse_ad_trace_context(&json!(null)).is_none());
    }

    #[test]
    fn run_state_prefers_state_values() {
        let state = json!({
            "traceSessionId": SESSION,
            "sessionState": { "mainAgentState": { "runId": RUN } }
        });
        let parsed = ad_trace_context_from_run_state(&state, None).expect("context");
        assert_eq!(parsed.trace_session_id, SESSION);
        assert_eq!(parsed.previous_run_id.as_deref(), Some(RUN));
        let fallback = ad_trace_context_from_run_state(&json!({}), Some(SESSION))
            .expect("context");
        assert_eq!(fallback.trace_session_id, SESSION);
        assert_eq!(fallback.previous_run_id, None);
        assert!(ad_trace_context_from_run_state(&json!("bad"), None).is_none());
    }
}
