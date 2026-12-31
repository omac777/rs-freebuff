//! Message helpers ported from `common/src/util/messages.ts`.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

/// Text of a model message, joining text parts with newlines.
pub fn to_content_string(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Normalize assistant content to a list of content parts.
pub fn assistant_content(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(text)) => vec![json!({"type": "text", "text": text})],
        Some(Value::Array(parts)) => parts.clone(),
        Some(value @ Value::Object(_)) => vec![value.clone()],
        _ => Vec::new(),
    }
}

/// A JSON tool result part.
pub fn json_tool_result(value: Value) -> Vec<Value> {
    vec![json!({"type": "json", "value": value})]
}

/// A media tool result part.
pub fn media_tool_result(data: &str, media_type: &str) -> Vec<Value> {
    vec![json!({"type": "media", "data": data, "mediaType": media_type})]
}

/// Drop local tool calls that were not answered before the next user/system
/// boundary or the end of history. Provider-executed calls need no answer.
/// Tool messages themselves are preserved.
pub fn drop_unanswered_tool_calls(messages: &[Value]) -> Vec<Value> {
    let mut pending: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    let mut unanswered: HashSet<(usize, usize)> = HashSet::new();
    let flush_pending = |pending: &mut HashMap<String, Vec<(usize, usize)>>,
                         unanswered: &mut HashSet<(usize, usize)>| {
        for calls in pending.values() {
            for call in calls {
                unanswered.insert(*call);
            }
        }
        pending.clear();
    };

    for (message_index, message) in messages.iter().enumerate() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "assistant"
            && let Some(parts) = message.get("content").and_then(Value::as_array)
        {
            for (part_index, part) in parts.iter().enumerate() {
                if part.get("type").and_then(Value::as_str) != Some("tool-call") {
                    continue;
                }
                if part.get("providerExecuted").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let Some(id) = part.get("toolCallId").and_then(Value::as_str) else {
                    continue;
                };
                pending
                    .entry(id.to_string())
                    .or_default()
                    .push((message_index, part_index));
            }
        } else if role == "tool" {
            if let Some(id) = message.get("toolCallId").and_then(Value::as_str) {
                pending.remove(id);
            }
        } else if role == "user" || role == "system" {
            flush_pending(&mut pending, &mut unanswered);
        }
    }
    flush_pending(&mut pending, &mut unanswered);

    if unanswered.is_empty() {
        return messages.to_vec();
    }
    let mut out = Vec::with_capacity(messages.len());
    for (message_index, message) in messages.iter().enumerate() {
        if message.get("role").and_then(Value::as_str) != Some("assistant")
            || !message.get("content").is_some_and(Value::is_array)
        {
            out.push(message.clone());
            continue;
        }
        let mut filtered = Vec::new();
        if let Some(parts) = message.get("content").and_then(Value::as_array) {
            for (part_index, part) in parts.iter().enumerate() {
                let is_unanswered = part.get("type").and_then(Value::as_str) == Some("tool-call")
                    && unanswered.contains(&(message_index, part_index));
                if !is_unanswered {
                    filtered.push(part.clone());
                }
            }
        }
        if !filtered.is_empty() {
            let mut updated = message.clone();
            updated["content"] = Value::Array(filtered);
            out.push(updated);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_and_tool_result_helpers_match_the_shapes() {
        assert_eq!(
            to_content_string(&json!({"content": [{"type": "text", "text": "a"}, {"type": "image"}]})),
            "a\n"
        );
        assert_eq!(assistant_content(Some(&json!("hi"))), vec![json!({"type": "text", "text": "hi"})]);
        assert_eq!(assistant_content(Some(&json!([{"type": "text", "text": "x"}]))).len(), 1);
        assert_eq!(json_tool_result(json!({"ok": true}))[0]["type"], "json");
        assert_eq!(media_tool_result("abc", "image/png")[0]["mediaType"], "image/png");
    }

    #[test]
    fn answered_calls_are_kept_and_unanswered_calls_are_dropped() {
        let messages = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "hi"}]}),
            json!({"role": "assistant", "content": [
                {"type": "text", "text": "let me check"},
                {"type": "tool-call", "toolName": "read_files", "toolCallId": "c1", "input": {}},
                {"type": "tool-call", "toolName": "glob", "toolCallId": "c2", "input": {}}
            ]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": [{"type": "json", "value": {}}]}),
            json!({"role": "user", "content": [{"type": "text", "text": "next"}]}),
        ];
        let cleaned = drop_unanswered_tool_calls(&messages);
        let content = cleaned[1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[1]["toolCallId"], "c1");
        assert_eq!(cleaned.len(), 4);
    }

    #[test]
    fn assistant_turn_with_only_unanswered_call_is_removed() {
        let messages = vec![
            json!({"role": "assistant", "content": [{"type": "tool-call", "toolCallId": "c1"}]}),
            json!({"role": "user", "content": [{"type": "text", "text": "hi"}]}),
        ];
        let cleaned = drop_unanswered_tool_calls(&messages);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0]["role"], "user");
    }

    #[test]
    fn provider_executed_calls_need_no_answer() {
        let messages = vec![
            json!({"role": "assistant", "content": [{"type": "tool-call", "toolCallId": "c1", "providerExecuted": true}]}),
            json!({"role": "user", "content": [{"type": "text", "text": "hi"}]}),
        ];
        let cleaned = drop_unanswered_tool_calls(&messages);
        assert_eq!(cleaned.len(), 2);
    }
}
