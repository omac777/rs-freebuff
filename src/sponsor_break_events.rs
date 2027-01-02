//! The three client events a sponsor break emits.
//! Ported from `common/src/ads/sponsor-break-events.ts`.

use serde::Serialize;
use serde_json::Value;

use crate::ad_event_hygiene::{
    AD_EVENT_SAMPLE_RATE, read_client_event_id,
};

pub const ADS_BREAK_SHOWN_EVENT: &str = "ads.break_shown";
pub const ADS_BREAK_CLOSED_EVENT: &str = "ads.break_closed";
pub const ADS_BREAK_CLICKED_EVENT: &str = "ads.break_clicked";

pub const SPONSOR_BREAK_EVENTS: &[&str] = &[
    ADS_BREAK_SHOWN_EVENT,
    ADS_BREAK_CLOSED_EVENT,
    ADS_BREAK_CLICKED_EVENT,
];

pub fn is_sponsor_break_event(value: &str) -> bool {
    SPONSOR_BREAK_EVENTS.contains(&value)
}

pub const SPONSOR_BREAK_CLOSE_METHODS: &[&str] =
    &["x", "continue", "escape", "click", "thread_switch"];

pub fn is_sponsor_break_close_method(value: &str) -> bool {
    SPONSOR_BREAK_CLOSE_METHODS.contains(&value)
}

pub const SPONSOR_BREAK_TRIGGERS: &[&str] = &["turn_completed"];

pub const SPONSOR_BREAK_DWELL_MAX_MS: i64 = 3_600_000;
pub const SPONSOR_BREAK_ACCIDENTAL_CLICK_MS: i64 = 300;

pub const FREEBUFF_DWELL_HEADER: &str = "X-Freebuff-Dwell-Ms";

fn parse_numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

/// Clamp a client-measured dwell to `[0, SPONSOR_BREAK_DWELL_MAX_MS]`.
pub fn clamp_dwell_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    let numeric = parse_numeric(value)?;
    if !numeric.is_finite() {
        return None;
    }
    let rounded = numeric.round().clamp(0.0, SPONSOR_BREAK_DWELL_MAX_MS as f64);
    Some(rounded as i64)
}

/// The first candidate that clamps to a number.
pub fn read_dwell_ms(candidates: &[Option<&Value>]) -> Option<i64> {
    for candidate in candidates {
        if let Some(clamped) = clamp_dwell_ms(*candidate) {
            return Some(clamped);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SponsorBreakEventPayload {
    pub placement_id: String,
    pub surface: String,
    pub format: String,
    pub sponsor_break_arm: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creative_version: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opportunity_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dwell_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismiss_lock_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_completed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_family: Option<String>,
    pub sample_rate: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SponsorBreakEventParams {
    pub placement_id: String,
    pub surface: String,
    pub format: String,
    pub arm: String,
    pub campaign_label: Option<String>,
    pub creative_version: Option<Value>,
    pub opportunity_id: Option<String>,
    pub trigger: Option<String>,
    pub method: Option<Value>,
    pub dwell_ms: Option<Value>,
    pub dismiss_lock_ms: Option<Value>,
    pub lock_completed: Option<Value>,
    pub client_event_id: Option<Value>,
    pub client_family: Option<String>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

fn value_string(value: &Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => non_empty(Some(text.clone())),
        _ => None,
    }
}

/// Build one break event payload from client-supplied values.
pub fn build_sponsor_break_event(
    params: SponsorBreakEventParams,
) -> SponsorBreakEventPayload {
    let dwell_ms = clamp_dwell_ms(params.dwell_ms.as_ref());
    let dismiss_lock_ms = clamp_dwell_ms(params.dismiss_lock_ms.as_ref());
    let client_event_id = value_string(&params.client_event_id)
        .and_then(|id| read_client_event_id(&[Some(id.as_str())]));
    let method = match &params.method {
        Some(Value::String(text)) if is_sponsor_break_close_method(text) => {
            Some(text.clone())
        }
        _ => None,
    };
    let creative_version = params
        .creative_version
        .filter(|value| value.is_number());
    let lock_completed = match params.lock_completed {
        Some(Value::Bool(flag)) => Some(flag),
        _ => None,
    };
    SponsorBreakEventPayload {
        placement_id: params.placement_id,
        surface: params.surface,
        format: params.format,
        sponsor_break_arm: params.arm,
        campaign_label: non_empty(params.campaign_label),
        creative_version,
        opportunity_id: non_empty(params.opportunity_id),
        trigger: non_empty(params.trigger),
        method,
        dwell_ms,
        dismiss_lock_ms,
        lock_completed,
        client_event_id,
        client_family: non_empty(params.client_family),
        sample_rate: AD_EVENT_SAMPLE_RATE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dwell_and_vocabularies() {
        assert_eq!(clamp_dwell_ms(Some(&json!(-5))), Some(0));
        assert_eq!(
            clamp_dwell_ms(Some(&json!(9e12_f64))),
            Some(SPONSOR_BREAK_DWELL_MAX_MS)
        );
        assert_eq!(clamp_dwell_ms(Some(&json!("12.6"))), Some(13));
        assert_eq!(clamp_dwell_ms(Some(&json!("nope"))), None);
        assert_eq!(read_dwell_ms(&[None, Some(&json!(7))]), Some(7));
        assert!(is_sponsor_break_event("ads.break_clicked"));
        assert!(!is_sponsor_break_event("ads.click"));
        assert!(is_sponsor_break_close_method("escape"));
        assert!(!is_sponsor_break_close_method("close"));
    }

    #[test]
    fn payload_degrades_unknown_fields_to_absent() {
        let payload = build_sponsor_break_event(SponsorBreakEventParams {
            placement_id: "Desktop-Showcase".to_string(),
            surface: "cli_chat".to_string(),
            format: "showcase".to_string(),
            arm: "control".to_string(),
            campaign_label: Some("label-1".to_string()),
            creative_version: Some(json!(2)),
            opportunity_id: Some(String::new()),
            trigger: Some("turn_completed".to_string()),
            method: Some(json!("escape")),
            dwell_ms: Some(json!(1200)),
            dismiss_lock_ms: Some(json!(3000)),
            lock_completed: Some(json!(true)),
            client_event_id: Some(json!("evt-1")),
            client_family: Some("cli".to_string()),
        });
        let value = serde_json::to_value(&payload).expect("serializes");
        assert_eq!(value["campaign_label"], "label-1");
        assert_eq!(value["creative_version"], 2);
        assert_eq!(value["method"], "escape");
        assert_eq!(value["dwell_ms"], 1200);
        assert_eq!(value["dismiss_lock_ms"], 3000);
        assert_eq!(value["lock_completed"], true);
        assert_eq!(value["client_event_id"], "evt-1");
        assert_eq!(value["sample_rate"], 1.0);
        assert!(value.get("opportunity_id").is_none());

        let sparse = build_sponsor_break_event(SponsorBreakEventParams {
            placement_id: "Desktop-Showcase".to_string(),
            surface: "cli_chat".to_string(),
            format: "showcase".to_string(),
            arm: "control".to_string(),
            method: Some(json!("unknown")),
            lock_completed: Some(json!("yes")),
            client_event_id: Some(json!("bad id")),
            ..SponsorBreakEventParams::default()
        });
        let value = serde_json::to_value(&sparse).expect("serializes");
        assert!(value.get("method").is_none());
        assert!(value.get("lock_completed").is_none());
        assert!(value.get("client_event_id").is_none());
        assert_eq!(value["sample_rate"], 1.0);
    }
}
