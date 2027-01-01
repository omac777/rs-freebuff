//! Message-level helpers for send-message logic.
//!
//! Port of `cli/src/utils/send-message-helpers.ts`.

use serde_json::{Map, Value, json};

use crate::block_operations::mark_running_agents_as_cancelled;
use crate::helpers::format_timestamp;
use crate::message_block_helpers::{
    append_interruption_notice, auto_collapse_blocks, strip_hidden_agent_blocks,
};
use crate::quick_status::AI_MESSAGE_ID_PREFIX;

pub fn create_ai_message_shell(message_id: &str) -> Value {
    json!({
        "id": message_id,
        "variant": "ai",
        "content": "",
        "blocks": [],
        "timestamp": format_timestamp(),
        "metadata": { "allowInlineAds": true },
    })
}

pub fn create_error_message(content: &str) -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    json!({
        "id": format!("error-{now}"),
        "variant": "error",
        "content": content,
        "timestamp": format_timestamp(),
    })
}

fn sanitize_restored_message(message: &Value) -> Value {
    let mut restored = message.clone();
    if let Some(metadata) = message.get("metadata").and_then(Value::as_object)
        && (metadata.contains_key("allowInlineAds") || metadata.contains_key("runState"))
    {
        let cleaned: Map<String, Value> = metadata
            .iter()
            .filter(|(key, _)| key.as_str() != "allowInlineAds" && key.as_str() != "runState")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if let Some(object) = restored.as_object_mut() {
            object.insert("metadata".to_string(), Value::Object(cleaned));
        }
    }
    if let Some(blocks) = restored.get("blocks").and_then(Value::as_array) {
        let stripped = strip_hidden_agent_blocks(blocks);
        if stripped != *blocks
            && let Some(object) = restored.as_object_mut()
        {
            object.insert("blocks".to_string(), Value::Array(stripped));
        }
    }
    let is_streamed_ai = restored.get("variant").and_then(Value::as_str) == Some("ai")
        && restored
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with(AI_MESSAGE_ID_PREFIX));
    let is_complete = restored
        .get("isComplete")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_streamed_ai || is_complete {
        return restored;
    }
    let blocks = restored
        .get("blocks")
        .and_then(Value::as_array)
        .map(|blocks| {
            append_interruption_notice(&mark_running_agents_as_cancelled(blocks))
        });
    if let Some(object) = restored.as_object_mut() {
        object.insert("isComplete".to_string(), Value::Bool(true));
        if let Some(blocks) = blocks {
            object.insert("blocks".to_string(), Value::Array(blocks));
        }
    }
    restored
}

/// Mark in-flight streamed AI messages as complete and drop hidden blocks.
pub fn sanitize_restored_messages(messages: &[Value]) -> Vec<Value> {
    messages.iter().map(sanitize_restored_message).collect()
}

/// Collapse previous messages and agent blocks before a new send.
pub fn auto_collapse_previous_messages(
    messages: &[Value],
    current_ai_message_id: &str,
) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            if message.get("id").and_then(Value::as_str) == Some(current_ai_message_id) {
                return message.clone();
            }
            if message.get("variant").and_then(Value::as_str) == Some("agent") {
                let user_opened = message
                    .get("metadata")
                    .and_then(|metadata| metadata.get("userOpened"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if user_opened {
                    return message.clone();
                }
                let mut updated = message.clone();
                let mut metadata = message
                    .get("metadata")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                metadata.insert("isCollapsed".to_string(), Value::Bool(true));
                if let Some(object) = updated.as_object_mut() {
                    object.insert("metadata".to_string(), Value::Object(metadata));
                }
                return updated;
            }
            let Some(blocks) = message.get("blocks").and_then(Value::as_array) else {
                return message.clone();
            };
            let mut updated = message.clone();
            if let Some(object) = updated.as_object_mut() {
                object.insert(
                    "blocks".to_string(),
                    Value::Array(auto_collapse_blocks(blocks)),
                );
            }
            updated
        })
        .collect()
}

pub fn is_spawn_agents_result(output_value: &Value) -> bool {
    output_value.as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item.as_object().is_some_and(|object| {
                object.contains_key("agentName") || object.contains_key("agentType")
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_sanitizes_messages() {
        let shell = create_ai_message_shell("ai-1");
        assert_eq!(shell.get("variant").and_then(Value::as_str), Some("ai"));
        assert_eq!(
            shell.pointer("/metadata/allowInlineAds").and_then(Value::as_bool),
            Some(true)
        );
        let restored = sanitize_restored_messages(&[json!({
            "id": "ai-1",
            "variant": "ai",
            "metadata": { "allowInlineAds": true, "runState": { "x": 1 } },
            "blocks": [{ "type": "agent", "agentType": "context-pruner" }]
        })]);
        assert_eq!(restored[0].get("isComplete").and_then(Value::as_bool), Some(true));
        assert!(restored[0].pointer("/metadata/runState").is_none());
        assert_eq!(
            restored[0].get("blocks").and_then(Value::as_array).map(Vec::len),
            Some(1)
        );
        let messages = vec![json!({
            "id": "old",
            "variant": "agent",
            "metadata": { "isCollapsed": false }
        })];
        let collapsed = auto_collapse_previous_messages(&messages, "ai-new");
        assert_eq!(
            collapsed[0].pointer("/metadata/isCollapsed").and_then(Value::as_bool),
            Some(true)
        );
        assert!(is_spawn_agents_result(&json!([{ "agentName": "x" }])));
        assert!(!is_spawn_agents_result(&json!([{ "other": 1 }])));
    }
}
