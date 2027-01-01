//! Error log payload sanitization for logs and error tracking.
//!
//! Port of `cli/src/utils/error-log-redaction.ts`.

use serde_json::{Map, Value, json};

use crate::log_redaction::redact_error_field_for_log;

pub const MAX_ERROR_LOG_STRING_CHARS: usize = 2_000;
pub const MAX_ERROR_LOG_ARRAY_ITEMS: usize = 25;
const MAX_DEPTH: usize = 6;

const CONVERSATION_KEYS: [&str; 25] = [
    "messagehistory",
    "messages",
    "message_history",
    "systemprompt",
    "system",
    "prompt",
    "userprompt",
    "assistantprompt",
    "promptmessage",
    "content",
    "contents",
    "text",
    "filecontents",
    "filecontext",
    "knowledgefiles",
    "userknowledgefiles",
    "toolresults",
    "toolresult",
    "toolcalls",
    "input",
    "output",
    "agentstate",
    "sessionstate",
    "runstate",
    "requestbodyvalues",
];

pub fn clip_error_log_string(text: &str) -> String {
    let count = text.chars().count();
    if count > MAX_ERROR_LOG_STRING_CHARS {
        let clipped: String = text.chars().take(MAX_ERROR_LOG_STRING_CHARS).collect();
        format!(
            "{clipped}… [{} chars omitted]",
            count - MAX_ERROR_LOG_STRING_CHARS
        )
    } else {
        text.to_string()
    }
}

pub fn summarize_analytics_value(value: &Value) -> Value {
    match value {
        Value::Null => json!({ "kind": "null" }),
        Value::String(text) => {
            json!({ "kind": "string", "length": text.chars().count() })
        }
        Value::Array(items) => json!({ "kind": "array", "length": items.len() }),
        Value::Object(object) => {
            let keys: Vec<Value> = object
                .keys()
                .take(25)
                .map(|key| Value::String(key.clone()))
                .collect();
            json!({
                "kind": "object",
                "keyCount": object.len(),
                "keys": keys,
            })
        }
        Value::Bool(_) => json!({ "kind": "boolean" }),
        Value::Number(_) => json!({ "kind": "number" }),
    }
}

fn sanitize(value: Value, depth: usize) -> Value {
    match value {
        Value::String(text) => Value::String(clip_error_log_string(&text)),
        Value::Null | Value::Bool(_) | Value::Number(_) => value,
        Value::Array(items) => {
            if items.len() > MAX_ERROR_LOG_ARRAY_ITEMS {
                return summarize_analytics_value(&Value::Array(items));
            }
            Value::Array(items.into_iter().map(|item| sanitize(item, depth + 1)).collect())
        }
        Value::Object(object) => {
            if depth >= MAX_DEPTH {
                return summarize_analytics_value(&Value::Object(object));
            }
            let mut out = Map::new();
            for (key, field) in object {
                out.insert(key.clone(), sanitize_field(&key, field, depth));
            }
            Value::Object(out)
        }
    }
}

fn sanitize_field(key: &str, value: Value, depth: usize) -> Value {
    if CONVERSATION_KEYS.contains(&key.to_lowercase().as_str()) {
        return summarize_analytics_value(&value);
    }
    sanitize(redact_error_field_for_log(key, value), depth + 1)
}

/// Sanitize an error or fatal log payload so it is fit to leave the machine.
pub fn sanitize_error_log_data(data: Value) -> Value {
    sanitize(data, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_conversation_and_clips_strings() {
        let data = json!({
            "message": "x".repeat(2_100),
            "messages": [{ "role": "user", "content": "secret" }],
            "items": [1, 2, 3]
        });
        let sanitized = sanitize_error_log_data(data);
        let message = sanitized.get("message").and_then(Value::as_str).unwrap();
        assert!(message.ends_with("chars omitted]"));
        assert_eq!(
            sanitized.pointer("/messages/kind").and_then(Value::as_str),
            Some("array")
        );
        assert_eq!(
            sanitized.pointer("/messages/length").and_then(Value::as_u64),
            Some(1)
        );
        assert!(sanitized.pointer("/messages/0").is_none());
    }
}
