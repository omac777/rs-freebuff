//! Caps on attached tool-result images and user images in the model history.
//! Ported from `packages/agent-runtime/src/util/tool-images.ts` and
//! `packages/agent-runtime/src/util/user-images.ts`.

use serde_json::{Value, json};

pub const MAX_ATTACHED_TOOL_IMAGES: usize = 16;
pub const KEPT_TOOL_IMAGES: usize = 8;
pub const MAX_ATTACHED_TOOL_IMAGE_CHARS: usize = 16_000_000;
pub const KEPT_TOOL_IMAGE_CHARS: usize = 8_000_000;

const ATTACHED_IMAGE_TEXT: &str = "The image is attached after this result.";

pub const DETACHED_IMAGE_TEXT: &str = "No longer attached: only the most recent images stay in the conversation. Read the file again to look at it.";

pub const DETACHED_IMAGE_NOTE: &str = "The image(s) from this result are no longer attached: only the most recent images stay in the conversation. Open them again to look.";

const MAX_USER_IMAGE_CHARS: usize = 16_000_000;
const KEPT_USER_IMAGE_CHARS: usize = 8_000_000;

fn is_image_part(part: &Value) -> bool {
    part.get("type").and_then(Value::as_str) == Some("media")
        && part
            .get("mediaType")
            .and_then(Value::as_str)
            .is_some_and(|media_type| media_type.starts_with("image/"))
}

fn part_data_len(part: &Value) -> usize {
    part.get("data")
        .and_then(Value::as_str)
        .map(|data| data.chars().count())
        .unwrap_or(0)
}

/// Rewrite read_files entries to say their image is gone.
fn detach_read_files_entries(value: Value) -> Value {
    let Value::Array(entries) = value else {
        return value;
    };
    Value::Array(
        entries
            .into_iter()
            .map(|entry| {
                let Some(object) = entry.as_object() else {
                    return entry;
                };
                let Some(content) = object.get("content").and_then(Value::as_str) else {
                    return entry;
                };
                if !content.starts_with("[IMAGE]") || !content.contains(ATTACHED_IMAGE_TEXT) {
                    return entry;
                }
                let mut entry = entry.clone();
                let replaced = content.replacen(ATTACHED_IMAGE_TEXT, DETACHED_IMAGE_TEXT, 1);
                entry["content"] = Value::String(replaced);
                entry
            })
            .collect(),
    )
}

/// The tool message without its images, saying so.
fn detach_images(message: &Value) -> Value {
    let mut out = message.clone();
    let tool_name = message
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let parts = message
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut content: Vec<Value> = parts
        .into_iter()
        .filter(|part| !is_image_part(part))
        .map(|mut part| {
            if part.get("type").and_then(Value::as_str) == Some("json")
                && tool_name == "read_files"
                && let Some(value) = part.get("value").cloned()
            {
                part["value"] = detach_read_files_entries(value);
            }
            part
        })
        .collect();
    if !content
        .iter()
        .any(|part| part.get("type").and_then(Value::as_str) == Some("json"))
    {
        content.insert(0, json!({"type": "json", "value": DETACHED_IMAGE_NOTE}));
    }
    out["content"] = Value::Array(content);
    out
}

/// Keeps the attached tool-result images within the count and size limits.
/// Past either, only the newest kept images stay attached, counting whole tool
/// results from the end. User-attached images are untouched.
pub fn cap_tool_result_images(messages: &[Value]) -> Vec<Value> {
    let mut attached_images = 0usize;
    let mut attached_chars = 0usize;
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("tool") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if is_image_part(part) {
                attached_images += 1;
                attached_chars += part_data_len(part);
            }
        }
    }
    if attached_images <= MAX_ATTACHED_TOOL_IMAGES && attached_chars <= MAX_ATTACHED_TOOL_IMAGE_CHARS
    {
        return messages.to_vec();
    }

    let mut images = 0usize;
    let mut chars = 0usize;
    let mut full = false;
    let mut out: Option<Vec<Value>> = None;
    for index in (0..messages.len()).rev() {
        let message = &messages[index];
        if message.get("role").and_then(Value::as_str) != Some("tool") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        let image_parts: Vec<&Value> = parts.iter().filter(|part| is_image_part(part)).collect();
        if image_parts.is_empty() {
            continue;
        }
        let size: usize = image_parts.iter().map(|part| part_data_len(part)).sum();
        let fits = images == 0
            || (images + image_parts.len() <= KEPT_TOOL_IMAGES
                && chars + size <= KEPT_TOOL_IMAGE_CHARS);
        if !full && fits {
            images += image_parts.len();
            chars += size;
            continue;
        }
        full = true;
        let out_messages = out.get_or_insert_with(|| messages.to_vec());
        out_messages[index] = detach_images(message);
    }
    out.unwrap_or_else(|| messages.to_vec())
}

fn image_chars(part: &Value) -> usize {
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == "image" {
        match part.get("image") {
            Some(Value::String(data)) => {
                let lower = data.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    0
                } else {
                    data.chars().count()
                }
            }
            _ => 0,
        }
    } else if kind == "file"
        && part
            .get("mediaType")
            .and_then(Value::as_str)
            .is_some_and(|media_type| media_type.starts_with("image/"))
    {
        match part.get("data") {
            Some(Value::String(data)) => {
                let lower = data.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    0
                } else {
                    data.chars().count()
                }
            }
            _ => 0,
        }
    } else {
        0
    }
}

fn user_image_chars(message: &Value) -> usize {
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return 0;
    }
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| parts.iter().map(image_chars).sum())
        .unwrap_or(0)
}

/// Reserve space for the incoming prompt without editing it. Keep whole groups
/// of photos, newest first. Only the model history changes.
pub fn cap_user_image_history(history: &[Value], incoming: &[Value]) -> Vec<Value> {
    let mut chars: usize = incoming.iter().map(user_image_chars).sum();
    let mut first_kept = history.len();
    for index in (0..history.len()).rev() {
        let size = user_image_chars(&history[index]);
        if size == 0 {
            continue;
        }
        let newest = chars == 0;
        chars += size;
        if chars > MAX_USER_IMAGE_CHARS {
            break;
        }
        if newest || chars <= KEPT_USER_IMAGE_CHARS {
            first_kept = index;
        }
    }
    if chars <= MAX_USER_IMAGE_CHARS {
        return history.to_vec();
    }

    let mut out: Option<Vec<Value>> = None;
    for index in 0..first_kept {
        let message = &history[index];
        if message.get("role").and_then(Value::as_str) != Some("user")
            || user_image_chars(message) == 0
        {
            continue;
        }
        let out_messages = out.get_or_insert_with(|| history.to_vec());
        let mut updated = message.clone();
        if let Some(parts) = message.get("content").and_then(Value::as_array) {
            updated["content"] = Value::Array(
                parts
                    .iter()
                    .map(|part| {
                        if image_chars(part) > 0 {
                            json!({"type": "text", "text": "[Earlier image omitted from context]"})
                        } else {
                            part.clone()
                        }
                    })
                    .collect(),
            );
        }
        out_messages[index] = updated;
    }
    out.unwrap_or_else(|| history.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_with_images(count: usize, data_len: usize) -> Value {
        let parts: Vec<Value> = (0..count)
            .map(|_| json!({"type": "media", "data": "a".repeat(data_len), "mediaType": "image/png"}))
            .collect();
        json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": parts})
    }

    #[test]
    fn images_below_the_cap_stay_attached() {
        let messages = vec![tool_with_images(4, 10)];
        assert_eq!(cap_tool_result_images(&messages), messages);
    }

    #[test]
    fn image_count_cap_trims_older_results_and_adds_note() {
        let mut messages = vec![json!({"role": "user", "content": "hi"})];
        for _ in 0..8 {
            messages.push(tool_with_images(4, 10_000));
        }
        // 32 images > 16: newest two results (8 images) stay.
        let capped = cap_tool_result_images(&messages);
        let kept_with_images = capped
            .iter()
            .skip(1)
            .filter(|message| {
                message["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(is_image_part))
            })
            .count();
        assert_eq!(kept_with_images, 2);
        let first_detached = &capped[1]["content"][0]["value"];
        assert_eq!(first_detached, &Value::String(DETACHED_IMAGE_NOTE.to_string()));
    }

    #[test]
    fn user_images_are_capped_as_a_group() {
        let image = json!({"type": "image", "image": "a".repeat(10_000_000)});
        let history = vec![
            json!({"role": "user", "content": [image.clone()]}),
            json!({"role": "user", "content": [image.clone()]}),
        ];
        let incoming = vec![json!({"role": "user", "content": [image]})];
        let capped = cap_user_image_history(&history, &incoming);
        assert_eq!(capped[0]["content"][0]["type"], "text");
        assert_eq!(capped[1]["content"][0]["type"], "image");
    }
}
