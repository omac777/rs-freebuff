//! Analytics sampling and full-telemetry gates.
//! Ported from `common/src/util/analytics-sampling.ts`.

use serde_json::{Map, Value, json};

use crate::error_log_redaction::summarize_analytics_value as summarize_value;

const DEFAULT_SAMPLED_RATE: f64 = 0.01;

const SAMPLED_EVENT_RATES: &[(&str, f64)] = &[
    ("cli.feedback_button_hovered", DEFAULT_SAMPLED_RATE),
    ("cli.followup_clicked", DEFAULT_SAMPLED_RATE),
    ("cli.inline_ad_slot_eligible", DEFAULT_SAMPLED_RATE),
    ("cli.slash_command_used", DEFAULT_SAMPLED_RATE),
    ("cli.slash_menu_activated", DEFAULT_SAMPLED_RATE),
];

const ALWAYS_TRACK_EVENTS: &[&str] = &[
    "message_sent",
    "freebuff.product_funnel_step",
    "project_event",
    "product_active_minute",
    "mobile.app_opened",
    "mobile.review_prompt",
    "mobile.push_tapped",
    "mobile.feature_used",
    "mobile.crash_report",
    "cli.app_launched",
    "cli.change_directory",
    "cli.fingerprint_generated",
    "cli.invalid_command",
    "cli.knowledge_file_updated",
    "cli.login",
    "cli.login_started",
    "cli.login_failed",
    "cli.login_timeout",
    "cli.login_aborted",
    "desktop.app_launched",
    "desktop.login_started",
    "desktop.login",
    "desktop.login_failed",
    "desktop.logout",
    "desktop.thread_created",
    "desktop.project_opened",
    "desktop.project_created",
    "desktop.turn_completed",
    "desktop.funnel_step",
    "desktop.acquisition_step",
    "freebuff.auth_step",
    "desktop.failed_turn_recovery",
    "desktop.turn_stalled",
    "desktop.turn_background_wait",
    "desktop.feature_used",
    "desktop.ad_density",
    "desktop.harness_changed",
    "desktop.model_changed",
    "desktop.skill_run",
    "desktop.codex_resolution",
    "cli.terminal_broker_spawn_failed",
    "cli.terminal_watchdog_failed",
    "cli.terminal_command_completed",
    "cli.helper_process_flood",
    "cli.helper_outlived_parent",
    "desktop.helper_process_flood",
    "cli.update_codebuff_failed",
    "cli.fatal_crash",
];

fn string_property<'a>(properties: Option<&'a Value>, key: &str) -> Option<&'a str> {
    properties?
        .get(key)?
        .as_str()
        .filter(|value| !value.trim().is_empty())
}

fn property_user_id(properties: Option<&Value>) -> Option<&str> {
    let direct = string_property(properties, "userId")
        .or_else(|| string_property(properties, "user_id"))
        .or_else(|| string_property(properties, "distinct_id"));
    if direct.is_some() {
        return direct;
    }
    properties?
        .get("user")?
        .get("id")?
        .as_str()
        .filter(|value| !value.trim().is_empty())
}

fn split_env_list(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or("")
        .split(',')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn is_truthy_env(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "yes"))
}

pub fn is_full_telemetry_enabled(distinct_id: Option<&str>, properties: Option<&Value>) -> bool {
    let full = std::env::var("CODEBUFF_FULL_TELEMETRY").ok();
    if is_truthy_env(full.as_deref()) {
        return true;
    }
    let raw = std::env::var("CODEBUFF_FULL_TELEMETRY_IDS")
        .ok()
        .or_else(|| std::env::var("CODEBUFF_FULL_TELEMETRY_USER_IDS").ok());
    let ids = split_env_list(raw.as_deref());
    if ids.is_empty() {
        return false;
    }
    let candidates = [
        distinct_id,
        property_user_id(properties),
        string_property(properties, "userEmail"),
        string_property(properties, "email"),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter(|value| !value.is_empty())
        .any(|candidate| ids.iter().any(|id| id == candidate))
}

fn hash_string_utf16(input: &str) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for unit in input.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

pub fn should_sample_by_key(key: &str, rate: f64) -> bool {
    if rate >= 1.0 {
        return true;
    }
    if rate <= 0.0 {
        return false;
    }
    hash_string_utf16(key) as f64 / f64::from(u32::MAX) < rate
}

fn get_event_sample_rate(event: &str) -> f64 {
    if ALWAYS_TRACK_EVENTS.contains(&event) {
        return 1.0;
    }
    SAMPLED_EVENT_RATES
        .iter()
        .find(|(name, _)| *name == event)
        .map_or(1.0, |(_, rate)| *rate)
}

fn get_sampling_key(event: &str, distinct_id: Option<&str>, properties: Option<&Value>) -> String {
    distinct_id
        .or_else(|| property_user_id(properties))
        .or_else(|| string_property(properties, "clientSessionId"))
        .or_else(|| string_property(properties, "userInputId"))
        .unwrap_or(event)
        .to_string()
}

pub fn should_track_analytics_event(
    event: &str,
    distinct_id: Option<&str>,
    properties: Option<&Value>,
) -> bool {
    if is_full_telemetry_enabled(distinct_id, properties) {
        return true;
    }
    let rate = get_event_sample_rate(event);
    if rate >= 1.0 {
        return true;
    }
    if rate <= 0.0 {
        return false;
    }
    let key = get_sampling_key(event, distinct_id, properties);
    let bucket = hash_string_utf16(&format!("{event}:{key}")) as f64 / f64::from(u32::MAX);
    bucket < rate
}

fn value_kind(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Array(_)) => "array",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Object(_)) => "object",
    }
}

pub fn summarize_analytics_value(value: Option<&Value>) -> Value {
    match value {
        None => json!({ "kind": "undefined" }),
        Some(Value::Null) => json!({ "kind": "null" }),
        Some(Value::String(text)) => json!({ "kind": "string", "length": text.chars().count() }),
        Some(Value::Array(items)) => json!({ "kind": "array", "length": items.len() }),
        Some(Value::Object(map)) => {
            let keys: Vec<&str> = map.keys().take(25).map(String::as_str).collect();
            json!({ "kind": "object", "keyCount": map.len(), "keys": keys })
        }
        Some(other) => {
            let _ = summarize_value(other);
            let mut out = Map::new();
            out.insert("kind".to_string(), Value::String(value_kind(value).to_string()));
            Value::Object(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_sent_is_never_sampled() {
        assert!(should_track_analytics_event("message_sent", Some("u1"), None));
    }

    #[test]
    fn sampling_is_stable_for_a_key() {
        assert_eq!(should_sample_by_key("user-1", 0.01), should_sample_by_key("user-1", 0.01));
    }

    #[test]
    fn summarized_string_reports_length_only() {
        let value = json!("secret text");
        assert_eq!(summarize_analytics_value(Some(&value)), json!({"kind": "string", "length": 11}));
    }
}
