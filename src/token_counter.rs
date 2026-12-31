//! Token estimates and context-size guards, ported from
//! `packages/agent-runtime/src/util/token-counter.ts`,
//! `packages/agent-runtime/src/util/fit-tool-results.ts`, and
//! `packages/agent-runtime/src/util/context-size-guard.ts`.

use serde_json::{Value, json};

/// Only a fallback estimate for content the provider has not seen yet.
const CHARS_PER_TOKEN: usize = 3;
/// Flat per-image/file cost; Anthropic bills a large image at ~1600 tokens.
const IMAGE_TOKEN_ESTIMATE: usize = 1600;
/// Per-message structural overhead.
const PER_MESSAGE_TOKEN_OVERHEAD: usize = 8;
/// The most new user content may hold, in estimated tokens.
pub const MAX_USER_CONTENT_TOKENS: usize = 128_000;
/// The most one tool result may hold after fitting, before the model budget.
pub const MAX_BOUND_TOOL_RESULT_TOKENS: usize = 64_000;

const FIT_TOOL_RESULT_NOTICE: &str = "Tool result shortened to fit the context window. The tool already ran; do not repeat state-changing actions. Request a smaller output if needed.";

fn estimated_text_length(text: &str) -> usize {
    // JS string length is UTF-16 code units. UTF-8 expansion is charged at one
    // token per extra byte instead of being discounted.
    let length = text.encode_utf16().count();
    length + (text.len().saturating_sub(length)) * CHARS_PER_TOKEN
}

pub fn count_tokens(text: &str) -> usize {
    estimated_text_length(text).div_ceil(CHARS_PER_TOKEN)
}

fn count_json_length(value: &Value, remaining: &mut i64, depth: usize) -> i64 {
    const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
    *remaining -= 1;
    if *remaining < 0 || depth > 100 {
        return MAX_SAFE_INTEGER;
    }
    match value {
        Value::String(text) => (estimated_text_length(text) + 2) as i64,
        Value::Null => 4,
        Value::Number(number) => number.to_string().len() as i64,
        Value::Bool(flag) => flag.to_string().len() as i64,
        Value::Array(items) => {
            let mut total: i64 = 2;
            for item in items {
                total += 1 + count_json_length(item, remaining, depth + 1);
                if total >= MAX_SAFE_INTEGER {
                    return MAX_SAFE_INTEGER;
                }
            }
            total
        }
        Value::Object(map) => {
            let mut total: i64 = 2;
            for (key, item) in map {
                total += (estimated_text_length(key) + 4) as i64
                    + count_json_length(item, remaining, depth + 1);
                if total >= MAX_SAFE_INTEGER {
                    return MAX_SAFE_INTEGER;
                }
            }
            total
        }
    }
}

pub fn count_tokens_json(value: &Value) -> usize {
    let mut remaining = 100_000i64;
    let length = count_json_length(value, &mut remaining, 0);
    ((length as f64) / (CHARS_PER_TOKEN as f64)).ceil() as usize
}

/// Estimate tokens for a list of messages: the content the model tokenizes
/// (text, tool inputs, tool results, a flat cost per image) plus per-message
/// overhead, not the JSON envelope.
pub fn count_tokens_messages(messages: &[Value]) -> usize {
    let mut total = 0usize;
    for message in messages {
        total += PER_MESSAGE_TOKEN_OVERHEAD;
        let content = message.get("content");
        match content {
            Some(Value::String(text)) => {
                total += count_tokens(text);
            }
            Some(Value::Array(parts)) => {
                for part in parts {
                    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "text" | "reasoning" => {
                            if let Some(text) = part.get("text").and_then(Value::as_str) {
                                total += count_tokens(text);
                            }
                        }
                        "tool-call" => {
                            if let Some(name) = part.get("toolName").and_then(Value::as_str) {
                                total += count_tokens(name);
                            }
                            if let Some(input) = part.get("input") {
                                total += count_tokens_json(input);
                            }
                        }
                        "json" => {
                            if let Some(value) = part.get("value") {
                                total += count_tokens_json(value);
                            }
                        }
                        "image" | "file" | "media" => {
                            total += IMAGE_TOKEN_ESTIMATE;
                        }
                        _ => {
                            total += count_tokens_json(part);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    total
}

/// New input is not covered by the previous receipt. Refuse oversized user
/// content explicitly rather than silently changing a user's instructions.
#[derive(Debug, Clone, PartialEq)]
pub struct UserContentTooLarge {
    pub refused: Vec<Value>,
}

impl std::fmt::Display for UserContentTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "The new message is too large. Send a smaller excerpt or attach a file instead."
        )
    }
}

impl std::error::Error for UserContentTooLarge {}

pub fn assert_user_content_size(
    messages: &[Value],
    context_budget: usize,
) -> Result<(), UserContentTooLarge> {
    if count_tokens_messages(messages) > MAX_USER_CONTENT_TOKENS.min(context_budget) {
        return Err(UserContentTooLarge {
            refused: messages.to_vec(),
        });
    }
    Ok(())
}

/// Bound one tool result to `min(64_000, context_budget / 4)` tokens.
pub fn bound_tool_result(result: &Value, context_budget: usize) -> Result<Value, String> {
    let budget = MAX_BOUND_TOOL_RESULT_TOKENS.min(context_budget / 4);
    let mut fitted = fit_tool_results(std::slice::from_ref(result), budget)?;
    Ok(fitted.remove(0))
}

struct FileSlot {
    msg: usize,
    part: usize,
    file_idx: usize,
    original: Value,
    path: String,
    content: String,
    start_line: Option<usize>,
    length: usize,
}

struct OtherSlot {
    msg: usize,
    part: usize,
    original: Value,
    text: String,
    length: usize,
}

enum Slot {
    File(FileSlot),
    Other(OtherSlot),
}

fn part_content(fitted: &[Value], msg: usize, part: usize) -> Option<&Value> {
    fitted
        .get(msg)
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .and_then(|parts| parts.get(part))
}

fn set_part_value(fitted: &mut [Value], msg: usize, part: usize, value: Value) {
    if let Some(parts) = fitted
        .get_mut(msg)
        .and_then(|message| message.get_mut("content"))
        .and_then(Value::as_array_mut)
        && let Some(json_part) = parts.get_mut(part)
    {
        json_part["value"] = value;
    }
}

fn set_file_value(fitted: &mut [Value], msg: usize, part: usize, file_idx: usize, file: Value) {
    let Some(original) = part_content(fitted, msg, part)
        .and_then(|json_part| json_part.get("value"))
        .cloned()
    else {
        return;
    };
    let Value::Array(mut files) = original else {
        return;
    };
    if file_idx >= files.len() {
        return;
    }
    files[file_idx] = file;
    set_part_value(fitted, msg, part, Value::Array(files));
}

fn clip_file(fitted: &mut [Value], slot: &FileSlot, chars_limit: usize) {
    let chars: Vec<char> = slot.content.chars().collect();
    let take = chars_limit.min(chars.len());
    let prefix: String = match chars[..take].iter().rposition(|ch| *ch == '\n') {
        Some(end) => chars[..=end].iter().collect(),
        None => String::new(),
    };
    let next = match slot.start_line {
        Some(start_line) => {
            let lines_in_prefix = prefix.matches('\n').count();
            format!(
                " Read this file with offset={} and a smaller limit to continue; use code_search for oversized lines.",
                start_line + lines_in_prefix
            )
        }
        None => " Read a smaller explicit window of this file using offset and limit, or use code_search to locate the needed section.".to_string(),
    };
    let label = if prefix.is_empty() {
        "Contents"
    } else {
        "Remaining contents"
    };
    let content = format!(
        "{prefix}\n[read_files: {label} omitted to fit the context window.{next}]"
    );
    let file = json!({"path": slot.path, "content": content});
    set_file_value(fitted, slot.msg, slot.part, slot.file_idx, file);
}

fn clip_other(fitted: &mut [Value], slot: &OtherSlot, chars_limit: usize) {
    let preview: String = slot.text.chars().take(chars_limit).collect();
    let value = json!({
        "truncated": true,
        "notice": FIT_TOOL_RESULT_NOTICE,
        "preview": preview,
    });
    set_part_value(fitted, slot.msg, slot.part, value);
}

fn clip(fitted: &mut [Value], slot: &Slot, chars: usize) {
    match slot {
        Slot::File(slot) => clip_file(fitted, slot, chars),
        Slot::Other(slot) => clip_other(fitted, slot, chars),
    }
}

fn restore(fitted: &mut [Value], slot: &Slot) {
    match slot {
        Slot::File(slot) => {
            set_file_value(fitted, slot.msg, slot.part, slot.file_idx, slot.original.clone());
        }
        Slot::Other(slot) => {
            set_part_value(fitted, slot.msg, slot.part, slot.original.clone());
        }
    }
}

fn slot_length(slot: &Slot) -> usize {
    match slot {
        Slot::File(slot) => slot.length,
        Slot::Other(slot) => slot.length,
    }
}

fn collect_call_inputs(fitted: &[Value]) -> std::collections::HashMap<String, Value> {
    let mut calls = std::collections::HashMap::new();
    for message in fitted {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("tool-call") {
                continue;
            }
            let (Some(id), Some(input)) = (
                part.get("toolCallId").and_then(Value::as_str),
                part.get("input"),
            ) else {
                continue;
            };
            calls.insert(id.to_string(), input.clone());
        }
    }
    calls
}

fn read_files_start_line(
    content: &str,
    windows: &[Value],
) -> Option<usize> {
    let annotated = content.contains("[read_files:")
        || content.contains("[FILE_TOO_LARGE]")
        || content.starts_with("[TEMPLATE]");
    if annotated {
        return None;
    }
    if windows.len() != 1 {
        return None;
    }
    match &windows[0] {
        Value::String(_) => Some(1),
        Value::Object(window) => {
            let offset = window
                .get("offset")
                .and_then(Value::as_f64)
                .map(|value| value.floor() as i64)
                .unwrap_or(1);
            Some(offset.max(1) as usize)
        }
        _ => None,
    }
}

fn read_files_windows(call_input: Option<&Value>, path: &str) -> Vec<Value> {
    let Some(Value::Array(paths)) = call_input.and_then(|input| input.get("paths")) else {
        return Vec::new();
    };
    paths
        .iter()
        .filter(|entry| match entry {
            Value::String(entry_path) => entry_path == path,
            Value::Object(object) => object.get("path").and_then(Value::as_str) == Some(path),
            _ => false,
        })
        .cloned()
        .collect()
}

/// Fit tool results into a token budget by clipping older history first. The
/// latest results keep as much as they can; images are indivisible.
pub fn fit_tool_results(messages: &[Value], token_budget: usize) -> Result<Vec<Value>, String> {
    if count_tokens_messages(messages) <= token_budget {
        return Ok(messages.to_vec());
    }

    // Never mutate the full results already handed to the UI/trace writer.
    let mut fitted: Vec<Value> = messages
        .iter()
        .map(|message| {
            if message.get("role").and_then(Value::as_str) != Some("tool") {
                return message.clone();
            }
            let mut message = message.clone();
            if let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) {
                for part in parts {
                    if part.get("type").and_then(Value::as_str) == Some("json")
                        && let Some(value) = part.get_mut("value")
                    {
                        *value = value.clone();
                    }
                }
            }
            message
        })
        .collect();

    let calls = collect_call_inputs(&fitted);
    let mut slots: Vec<Slot> = Vec::new();

    for (msg_idx, message) in messages.iter().enumerate() {
        if message.get("role").and_then(Value::as_str) != Some("tool") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        let tool_name = message
            .get("toolName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let tool_call_id = message
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("");
        for (part_idx, part) in parts.iter().enumerate() {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue; // Images are indivisible.
            }
            let Some(original) = part.get("value").cloned() else {
                continue;
            };
            if tool_name == "read_files" && original.is_array() {
                let files = original.as_array().cloned().unwrap_or_default();
                for (file_idx, file) in files.iter().enumerate() {
                    let Some(object) = file.as_object() else {
                        continue;
                    };
                    let (Some(Value::String(path)), Some(Value::String(content))) =
                        (object.get("path"), object.get("content"))
                    else {
                        continue;
                    };
                    let windows =
                        read_files_windows(calls.get(tool_call_id), path);
                    let start_line = read_files_start_line(content, &windows);
                    let slot = Slot::File(FileSlot {
                        msg: msg_idx,
                        part: part_idx,
                        file_idx,
                        original: file.clone(),
                        path: path.clone(),
                        content: content.clone(),
                        start_line,
                        length: content.chars().count(),
                    });
                    clip(&mut fitted, &slot, 0);
                    slots.push(slot);
                }
            } else {
                let text = match &original {
                    Value::String(text) => text.clone(),
                    value => serde_json::to_string(value).unwrap_or_default(),
                };
                let slot = Slot::Other(OtherSlot {
                    msg: msg_idx,
                    part: part_idx,
                    original,
                    text: text.clone(),
                    length: text.chars().count(),
                });
                clip(&mut fitted, &slot, 0);
                slots.push(slot);
            }
        }
    }

    if count_tokens_messages(&fitted) > token_budget {
        return Err(
            "The latest tool calls and their result metadata exceed the configured context window. Use a larger supported context window or request fewer tools at once.".to_string(),
        );
    }

    // Requested order, with space already reserved for every later result's
    // omission notice. Count the whole message envelope, not just source text.
    for slot in &slots {
        restore(&mut fitted, slot);
        if count_tokens_messages(&fitted) <= token_budget {
            continue;
        }
        let length = slot_length(slot);
        let mut low = 0usize;
        let mut high = length;
        while low < high {
            let mid = (low + high).div_ceil(2);
            clip(&mut fitted, slot, mid);
            if count_tokens_messages(&fitted) <= token_budget {
                low = mid;
            } else {
                high = mid.saturating_sub(1);
            }
        }
        clip(&mut fitted, slot, low);
        // Tokenization isn't strictly monotonic at string boundaries. Never
        // return an oversized request even for that edge case.
        if count_tokens_messages(&fitted) > token_budget {
            clip(&mut fitted, slot, 0);
        }
    }
    Ok(fitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_use_the_three_chars_per_token_estimate() {
        assert_eq!(count_tokens("abc"), 1);
        assert_eq!(count_tokens("abcdef"), 2);
        assert_eq!(count_tokens(""), 0);
        assert_eq!(count_tokens("é"), 1);
    }

    #[test]
    fn message_tokens_charge_images_flat_and_tool_json_by_value() {
        let messages = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "hello"}]}),
            json!({"role": "assistant", "content": [{"type": "tool-call", "toolName": "read_files", "toolCallId": "c1", "input": {"paths": ["a.rs"]}}]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": [{"type": "json", "value": [{"path": "a.rs", "content": "abc"}]}]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": [{"type": "media", "data": "AAAA", "mediaType": "image/png"}]}),
        ];
        let total = count_tokens_messages(&messages);
        assert!(total > 1600);
        assert!(total < 1700);
    }

    #[test]
    fn fitting_clips_other_results_and_respects_budget() {
        let big = "x".repeat(60_000);
        let messages = vec![json!({
            "role": "tool",
            "toolName": "run_terminal_command",
            "toolCallId": "c1",
            "content": [{"type": "json", "value": {"stdout": big}}],
        })];
        let fitted = fit_tool_results(&messages, 1_000).unwrap();
        let value = &fitted[0]["content"][0]["value"];
        assert_eq!(value["truncated"], true);
        assert!(value["preview"].as_str().is_some());
        assert!(count_tokens_messages(&fitted) <= 1_000);
    }

    #[test]
    fn fitting_keeps_a_prefix_of_read_files_with_a_continuation_hint() {
        let content = (1..=200).map(|n| format!("line {n}\n")).collect::<String>();
        let messages = vec![
            json!({"role": "assistant", "content": [{"type": "tool-call", "toolName": "read_files", "toolCallId": "c1", "input": {"paths": [{"path": "a.rs", "offset": 10}]}}]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": [{"type": "json", "value": [{"path": "a.rs", "content": content}]}]}),
        ];
        let fitted = fit_tool_results(&messages, 50).unwrap();
        let text = fitted[1]["content"][0]["value"][0]["content"].as_str().unwrap();
        assert!(text.contains("[read_files: "));
        assert!(text.contains("offset="));
        assert!(count_tokens_messages(&fitted) <= 50);
    }

    #[test]
    fn oversized_user_content_is_refused() {
        let messages = vec![json!({"role": "user", "content": "a".repeat(300_000)})];
        assert!(assert_user_content_size(&messages, 200_000).is_err());
        assert!(assert_user_content_size(&messages[..0], 200_000).is_ok());
    }
}
