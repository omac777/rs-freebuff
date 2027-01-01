//! JSON serialization for chat-state persistence.
//!
//! Port of `cli/src/utils/safe-json.ts`. Rust values cannot contain reference
//! cycles, so the cycle-breaking path is a defensive no-op; oversized leaf
//! strings are still truncated on the memory/fallback path.

use serde_json::Value;

pub const TRUNCATE_THRESHOLD_CHARS: usize = 1_000_000;
pub const TRUNCATE_KEEP_CHARS: usize = 50_000;
pub const MAX_REPORTED_CYCLE_PATHS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializeFallbackReport {
    pub reason: String,
    pub cycle_paths: Vec<String>,
    pub truncated_strings: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializeResult {
    pub json: String,
    pub fallback: Option<SerializeFallbackReport>,
}

/// Classify a JSON stringify error message.
pub fn classify_stringify_error(message: &str) -> Option<&'static str> {
    let lower = message.to_lowercase();
    if lower.contains("cyclic") || lower.contains("circular") {
        return Some("cyclic");
    }
    if lower.contains("out of memory") || lower.contains("invalid string length") {
        return Some("oom");
    }
    None
}

fn truncate_value(value: &Value, report: &mut SerializeFallbackReport) -> Value {
    match value {
        Value::String(text) => {
            let count = text.chars().count();
            if count > TRUNCATE_THRESHOLD_CHARS {
                report.truncated_strings += 1;
                let kept: String = text.chars().take(TRUNCATE_KEEP_CHARS).collect();
                let remaining = count.saturating_sub(TRUNCATE_KEEP_CHARS);
                Value::String(format!("{kept}…[truncated {remaining} chars]"))
            } else {
                value.clone()
            }
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| truncate_value(item, report))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                out.insert(key.clone(), truncate_value(item, report));
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

fn stringify_with_truncation(value: &Value, truncate: bool) -> Result<SerializeResult, String> {
    let mut report = SerializeFallbackReport {
        reason: if truncate { "oom".to_string() } else { "cyclic".to_string() },
        cycle_paths: Vec::new(),
        truncated_strings: 0,
    };
    let target = if truncate {
        truncate_value(value, &mut report)
    } else {
        value.clone()
    };
    let json = serde_json::to_string(&target).map_err(|error| error.to_string())?;
    Ok(SerializeResult {
        json,
        fallback: Some(report),
    })
}

/// Serialize a JSON value for persistence with a fallback pass.
pub fn serialize_for_persistence(value: &Value) -> Result<SerializeResult, String> {
    match serde_json::to_string(value) {
        Ok(json) => Ok(SerializeResult {
            json,
            fallback: None,
        }),
        Err(error) => {
            let message = error.to_string();
            let Some(reason) = classify_stringify_error(&message) else {
                return Err(message);
            };
            if reason == "oom" {
                return stringify_with_truncation(value, true);
            }
            match stringify_with_truncation(value, false) {
                Ok(result) => Ok(result),
                Err(fallback_message) => {
                    if classify_stringify_error(&fallback_message) == Some("oom") {
                        stringify_with_truncation(value, true)
                    } else {
                        Err(message)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_plain_json() {
        let value = json!({ "a": 1 });
        let result = serialize_for_persistence(&value).unwrap();
        assert_eq!(result.json, "{\"a\":1}");
        assert!(result.fallback.is_none());
        assert_eq!(classify_stringify_error("cyclic structures"), Some("cyclic"));
        assert_eq!(
            classify_stringify_error("Invalid string length"),
            Some("oom")
        );
    }
}
