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

const STEERING_TAG: &str = "user_message_sent_while_working";
const STEERING_NOTE: &str = "The user sent this while you were working. Continue the earlier request too, unless this message changes or cancels it.";

/// Frame a message the user sent mid-turn (steering). Idempotent.
pub fn frame_steering_text(text: &str) -> String {
    let open = format!("<{STEERING_TAG}>");
    let close = format!("</{STEERING_TAG}>");
    if text.starts_with(&open) {
        return text.to_string();
    }
    format!("{open}\n{text}\n{close}\n\n{STEERING_NOTE}")
}

/// The user's own words from a framed steering message; other text unchanged.
pub fn unwrap_steering_text(text: &str) -> String {
    let open = format!("<{STEERING_TAG}>");
    let close = format!("</{STEERING_TAG}>");
    if !text.starts_with(&open) {
        return text.to_string();
    }
    let Some(end) = text.rfind(&close) else {
        return text.to_string();
    };
    let mut inner = &text[open.len()..end];
    if let Some(stripped) = inner.strip_prefix('\n') {
        inner = stripped;
    }
    if let Some(stripped) = inner.strip_suffix('\n') {
        inner = stripped;
    }
    inner.to_string()
}

/// The text inside `<user_message>...</user_message>`, if present.
pub fn parse_user_message(text: &str) -> Option<String> {
    let open = text.find("<user_message>")?;
    let start = open + "<user_message>".len();
    let close = text[start..].find("</user_message>")?;
    Some(text[start..start + close].to_string())
}

pub fn with_system_instruction_tags(text: &str) -> String {
    format!("<system_instructions>{text}</system_instructions>")
}

pub fn with_system_tags(text: &str) -> String {
    format!("<system>{text}</system>")
}

/// JSON-escape a string without its surrounding quotes.
pub fn escape_string(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    quoted
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(text)
        .to_string()
}

/// Combine prompt, params, and content into user message content parts.
pub fn build_user_message_content(
    prompt: Option<&str>,
    params: Option<&Value>,
    content: Option<&[Value]>,
) -> Vec<Value> {
    let prompt = prompt.unwrap_or("");
    let prompt_has_text = !prompt.trim().is_empty();
    if let Some(content) = content.filter(|content| !content.is_empty()) {
        let has_non_empty_text = content.iter().any(|part| {
            part.get("type").and_then(Value::as_str) == Some("text")
                && part
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.trim().is_empty())
        });
        if !has_non_empty_text && prompt_has_text {
            let mut out = vec![json!({"type": "text", "text": prompt})];
            out.extend(
                content
                    .iter()
                    .filter(|part| part.get("type").and_then(Value::as_str) != Some("text"))
                    .cloned(),
            );
            return out;
        }
        return content.to_vec();
    }
    let mut parts = Vec::new();
    if prompt_has_text {
        parts.push(prompt.to_string());
    }
    if let Some(params) = params {
        parts.push(serde_json::to_string_pretty(params).unwrap_or_default());
    }
    vec![json!({"type": "text", "text": parts.join("\n\n")})]
}


/// Why a turn the user stopped (Esc) ended.
pub const USER_INTERRUPTED_MESSAGE: &str = "User interrupted the response. The assistant's previous work has been preserved.";

/// Drop messages whose time-to-live ended at `end_of`.
pub fn expire_messages(messages: &[Value], end_of: &str) -> Vec<Value> {
    messages
        .iter()
        .filter(|message| match message.get("timeToLive").and_then(Value::as_str) {
            None => true,
            Some("agentStep") => false,
            Some("userPrompt") => end_of != "userPrompt",
            Some(_) => true,
        })
        .cloned()
        .collect()
}

/// Frame the first text part of user content as a steering message.
pub fn frame_steering_content(content: &[Value]) -> Vec<Value> {
    let index = content
        .iter()
        .position(|part| part.get("type").and_then(Value::as_str) == Some("text"));
    let Some(index) = index else {
        let mut out = vec![json!({"type": "text", "text": frame_steering_text("")})];
        out.extend(content.iter().cloned());
        return out;
    };
    content
        .iter()
        .enumerate()
        .map(|(i, part)| {
            if i == index && part.get("type").and_then(Value::as_str) == Some("text") {
                let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                let mut updated = part.clone();
                updated["text"] = Value::String(frame_steering_text(text));
                updated
            } else {
                part.clone()
            }
        })
        .collect()
}

/// A runtime note with why and when it happened appended (RFC 3339 UTC).
pub fn note_with_cause(note: &str, cause: Option<&str>, at: Option<&str>) -> String {
    let now = time::OffsetDateTime::now_utc();
    let timestamp = at.map(str::to_string).unwrap_or_else(|| {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            now.year(),
            now.month() as u8,
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
            now.millisecond()
        )
    });
    match cause {
        Some(cause) => format!("{note} (cause: {cause}; at {timestamp})"),
        None => format!("{note} (at {timestamp})"),
    }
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
