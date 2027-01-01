//! Shared log payload serialization, redaction and size fit.
//! Ported from `common/src/util/log-data.ts`.

use std::collections::BTreeMap;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::log_redaction::redact_error_field_for_log;
use crate::model_catalog::is_freebuff_model_handle;

pub const MAX_LOG_DATA_BYTES: usize = 64_000;
const MAX_ERROR_STACK_CHARS: usize = 2_000;
const MAX_ERROR_MESSAGE_CHARS: usize = 2_000;
const MAX_ERROR_QUERY_CHARS: usize = 500;

pub const LOG_LEVEL_ORDER: &[(&str, i64)] = &[
    ("debug", 10),
    ("info", 20),
    ("warn", 30),
    ("error", 40),
    ("fatal", 50),
];

pub fn log_level_order(level: &str) -> Option<i64> {
    LOG_LEVEL_ORDER
        .iter()
        .find(|(name, _)| *name == level)
        .map(|(_, order)| *order)
}

fn clip(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}… [{} chars omitted]", count - max)
}

fn model_selector_for_log(value: Option<&str>) -> Value {
    match value {
        Some(value) if is_freebuff_model_handle(Some(value)) => json!("catalog"),
        Some(value) => json!(value),
        None => Value::Null,
    }
}

fn redact_model_selector(key: &str, value: &Value) -> Value {
    match value {
        Value::String(text)
            if matches!(key, "model" | "requestedModel" | "compaction_root_model") =>
        {
            model_selector_for_log(Some(text))
        }
        Value::String(text) if key == "requestBodyValues" => {
            let pattern = Regex::new(r###"("model"\s*:\s*")fbm1\.[\w-]*"###).ok();
            match pattern {
                Some(re) => Value::String(re.replace_all(text, "${1}catalog").to_string()),
                None => value.clone(),
            }
        }
        _ => value.clone(),
    }
}

fn redact_value(key: &str, value: &Value) -> Value {
    let value = redact_model_selector(key, value);
    match &value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (child_key, child) in map {
                let child = if child_key == "error" || child_key == "err" {
                    redact_error_object(child)
                } else {
                    redact_value(child_key, child)
                };
                out.insert(child_key.clone(), child);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| match item {
                    Value::Object(map) => Value::Object(
                        map.iter()
                            .map(|(k, v)| {
                                let redacted = if k == "error" || k == "err" {
                                    redact_error_object(v)
                                } else {
                                    redact_value(k, v)
                                };
                                (k.clone(), redacted)
                            })
                            .collect(),
                    ),
                    other => redact_value("", other),
                })
                .collect(),
        ),
        Value::String(text) if key == "message" => Value::String(clip(text, MAX_ERROR_MESSAGE_CHARS)),
        _ => value,
    }
}

fn redact_error_object(value: &Value) -> Value {
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    let mut fields = Map::new();
    for (key, child) in map {
        let mut child = child.clone();
        if key == "query"
            && let Some(text) = child.as_str()
        {
            child = Value::String(clip(text, MAX_ERROR_QUERY_CHARS));
        }
        fields.insert(
            key.clone(),
            redact_error_field_for_log(key, redact_value(key, &child)),
        );
    }
    if let Some(message) = fields.get("message").and_then(Value::as_str) {
        let clipped = clip(message, MAX_ERROR_MESSAGE_CHARS);
        fields.insert("message".into(), Value::String(clipped));
    }
    if let Some(stack) = fields.get("stack").and_then(Value::as_str) {
        let clipped: String = stack.chars().take(MAX_ERROR_STACK_CHARS).collect();
        fields.insert("stack".into(), Value::String(clipped));
    }
    if let Some(cause) = fields.get("cause").cloned() {
        fields.insert("cause".into(), redact_error_object(&cause));
    }
    Value::Object(fields)
}

pub fn stringify_log_data(data: &Value) -> Option<String> {
    serde_json::to_string(&redact_value("", data)).ok()
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn whole_payload_preview(serialized: &str, original_bytes: usize) -> String {
    let preview: String = serialized.chars().take(MAX_LOG_DATA_BYTES).collect();
    json!({
        "_truncated": true,
        "original_bytes": original_bytes,
        "preview": preview,
    })
    .to_string()
}

fn fit_log_data_to_cap(data: &Value, original_bytes: usize) -> String {
    let Some(map) = data.as_object() else {
        return whole_payload_preview(&stringify_log_data(data).unwrap_or_default(), original_bytes);
    };
    let mut sized: Vec<(String, Value, usize)> = Vec::new();
    for (key, value) in map {
        if let Some(serialized) = stringify_log_data(&redact_model_selector(key, value)) {
            let bytes = char_len(&serialized) + key.chars().count() + 4;
            sized.push((key.clone(), value.clone(), bytes));
        }
    }
    sized.sort_by_key(|(_, _, bytes)| *bytes);
    let mut kept = Map::new();
    let mut omitted = BTreeMap::new();
    let mut budget = MAX_LOG_DATA_BYTES.saturating_sub(256);
    for (key, value, bytes) in sized {
        if bytes <= budget {
            budget -= bytes;
            let redacted = redact_value(&key, &value);
            kept.insert(key, redacted);
        } else {
            omitted.insert(key.clone(), bytes);
            budget = budget.saturating_sub(key.chars().count() + 12);
        }
    }
    if kept.is_empty() {
        return whole_payload_preview(&stringify_log_data(data).unwrap_or_default(), original_bytes);
    }
    kept.insert("_truncated".into(), Value::Bool(true));
    kept.insert("original_bytes".into(), json!(original_bytes));
    kept.insert(
        "_omitted".into(),
        Value::Object(
            omitted
                .into_iter()
                .map(|(k, v)| (k, json!(v)))
                .collect(),
        ),
    );
    let fitted = stringify_log_data(&Value::Object(kept));
    match fitted {
        Some(text) if char_len(&text) <= MAX_LOG_DATA_BYTES => text,
        _ => whole_payload_preview(&stringify_log_data(data).unwrap_or_default(), original_bytes),
    }
}

pub fn serialize_log_data(data: Option<&Value>) -> Option<String> {
    let data = data?;
    if data.is_null() {
        return None;
    }
    let serialized = match data {
        Value::String(text) => text.clone(),
        other => stringify_log_data(other)?,
    };
    if char_len(&serialized) > MAX_LOG_DATA_BYTES {
        if data.is_string() {
            return Some(whole_payload_preview(&serialized, char_len(&serialized)));
        }
        return Some(fit_log_data_to_cap(data, char_len(&serialized)));
    }
    Some(serialized)
}

pub fn to_json_safe_log_data(data: Option<&Value>) -> Value {
    let Some(data) = data else {
        return Value::Null;
    };
    match data {
        Value::Object(_) | Value::Array(_) => match stringify_log_data(data) {
            Some(serialized) => serde_json::from_str(&serialized).unwrap_or_else(|_| data.clone()),
            None => data.clone(),
        },
        _ => data.clone(),
    }
}

pub fn model_selector_for_log_value(value: Option<&str>) -> Value {
    model_selector_for_log(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_handles_become_catalog() {
        let data = json!({"model": "fbm1.abc-123", "other": "x"});
        let text = serialize_log_data(Some(&data)).expect("serialized");
        assert!(text.contains("\"catalog\""));
        assert!(!text.contains("fbm1.abc"));
    }

    #[test]
    fn oversized_string_truncates_to_preview() {
        let big = "x".repeat(MAX_LOG_DATA_BYTES + 10);
        let text = serialize_log_data(Some(&Value::String(big))).expect("serialized");
        let parsed: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(parsed.get("_truncated"), Some(&json!(true)));
    }

    #[test]
    fn oversized_object_keeps_small_fields() {
        let mut map = Map::new();
        map.insert("id".into(), json!("abc"));
        map.insert("big".into(), json!("z".repeat(MAX_LOG_DATA_BYTES + 100)));
        let text = serialize_log_data(Some(&Value::Object(map))).expect("serialized");
        let parsed: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(parsed.get("id"), Some(&json!("abc")));
        assert!(parsed.get("_omitted").is_some());
    }
}
