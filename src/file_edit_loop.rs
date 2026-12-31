//! Loop detection for repeated rejected file edits. Ported from
//! `packages/agent-runtime/src/util/file-edit-loop.ts`.

use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

pub const FILE_EDIT_LOOP_RECOVERY_TAG: &str = "FILE_EDIT_LOOP_RECOVERY";
pub const FILE_EDIT_LOOP_RECOVERY_THRESHOLD: usize = 3;
pub const FILE_EDIT_LOOP_STOP_THRESHOLD: usize = 6;
pub const FILE_EDIT_LOOP_VARIED_STOP_THRESHOLD: usize = 12;

pub const FILE_EDIT_LOOP_RECOVERY_MESSAGE: &str = "You have repeatedly sent the same file edit, and every attempt was rejected with the same result. Sending it again will not change anything. Read the file to see its current content, make a different edit, or explain the blocker to the user and end your turn.";

pub const FILE_EDIT_LOOP_VARIED_RECOVERY_MESSAGE: &str = "Your last several edits to this file were all rejected, and none of them changed it. Read the file to see its current content before editing it again. If an edit was rejected because the old and new text are identical, the file already has that text. Otherwise explain the blocker to the user and end your turn.";

pub const FILE_EDIT_LOOP_STOP_MESSAGE: &str = "The model kept sending file edits that were all rejected (“No changes to existing files”) without making progress. This turn was stopped to avoid wasting more of your session. Try a different model or reasoning level, then continue.";

const FILE_EDIT_LOOP_TOOL_NAMES: [&str; 4] = [
    "write_file",
    "str_replace",
    "create_plan",
    "propose_str_replace",
];

pub fn is_file_edit_loop_tool(tool_name: &str) -> bool {
    FILE_EDIT_LOOP_TOOL_NAMES.contains(&tool_name)
}

/// A loop detector stop. The message is `FILE_EDIT_LOOP_STOP_MESSAGE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEditLoopError;

impl std::fmt::Display for FileEditLoopError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(FILE_EDIT_LOOP_STOP_MESSAGE)
    }
}

impl std::error::Error for FileEditLoopError {}

/// A tool result is a rejection when the handler answered with `errorMessage`.
pub fn is_rejected_edit(message: &Value) -> bool {
    if message.get("role").and_then(Value::as_str) != Some("tool") {
        return false;
    }
    let Some(parts) = message.get("content").and_then(Value::as_array) else {
        return false;
    };
    parts.iter().any(|part| {
        part.get("type").and_then(Value::as_str) == Some("json")
            && part
                .get("value")
                .and_then(Value::as_object)
                .and_then(|value| value.get("errorMessage"))
                .is_some_and(Value::is_string)
    })
}

/// The same edit sent with a different `instructions` note is still the same
/// edit: only the path and the content decide what the handler answers.
fn edit_key(tool_name: &str, input: &Value) -> String {
    let mut rest = input.as_object().cloned().unwrap_or_default();
    rest.remove("instructions");
    serde_json::to_string(&(tool_name, Value::Object(rest))).unwrap_or_default()
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

fn tool_call_parts(message: &Value) -> Option<Vec<&Value>> {
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let parts = message.get("content")?.as_array()?;
    Some(
        parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("tool-call"))
            .collect(),
    )
}

/// Count trailing steps of this user turn whose file edits were all the same
/// calls as the step before, and all rejected.
pub fn trailing_identical_rejected_edits(messages: &[Value]) -> usize {
    let mut count = 0usize;
    let mut latest_step: Option<String> = None;
    let mut rejected: HashSet<String> = HashSet::new();

    for message in messages.iter().rev() {
        match message.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                if tags_include(message, "STEP_PROMPT")
                    || tags_include(message, FILE_EDIT_LOOP_RECOVERY_TAG)
                {
                    continue;
                }
                break;
            }
            "tool" => {
                let tool_name = message
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !is_file_edit_loop_tool(tool_name) || !is_rejected_edit(message) {
                    break;
                }
                if let Some(id) = message.get("toolCallId").and_then(Value::as_str) {
                    rejected.insert(id.to_string());
                }
                continue;
            }
            _ => {}
        }
        let Some(parts) = tool_call_parts(message) else {
            continue;
        };
        let mut keys: Vec<String> = Vec::new();
        for part in parts {
            let tool_name = part.get("toolName").and_then(Value::as_str).unwrap_or("");
            let id = part.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            if !is_file_edit_loop_tool(tool_name) || !rejected.remove(id) {
                return count;
            }
            let input = part.get("input").cloned().unwrap_or(Value::Null);
            keys.push(edit_key(tool_name, &input));
        }
        if keys.is_empty() {
            continue;
        }
        keys.sort();
        let step = serde_json::to_string(&keys).unwrap_or_default();
        if latest_step.as_deref().is_some_and(|latest| latest != step) {
            return count;
        }
        latest_step = Some(step);
        count += 1;
    }
    count
}

/// What a near-miss of the guard above looked like. Counts and flags only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEditLoopNearMiss {
    pub consecutive: usize,
    pub varied: bool,
    pub interleaved: bool,
    pub mixed_step: bool,
    pub tool_name: String,
}

const NEAR_MISS_MAX_INTERLEAVED_STEPS: usize = 2;

fn edit_path(input: &Value) -> String {
    input
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Count trailing steps that kept sending rejected edits to the same file set,
/// tolerating varied arguments, interleaved reads and mixed steps.
pub fn trailing_rejected_edits_to_same_files(
    messages: &[Value],
    limit: usize,
) -> Option<FileEditLoopNearMiss> {
    let mut count = 0usize;
    let mut latest_paths: Option<String> = None;
    let mut latest_keys: Option<String> = None;
    let mut varied = false;
    let mut interleaved = false;
    let mut mixed_step = false;
    let mut tool_name = String::new();
    let mut interleaved_run = 0usize;
    let mut rejected: HashSet<String> = HashSet::new();

    for message in messages.iter().rev() {
        match message.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                if tags_include(message, "STEP_PROMPT")
                    || tags_include(message, FILE_EDIT_LOOP_RECOVERY_TAG)
                {
                    continue;
                }
                break;
            }
            "tool" => {
                let name = message
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if is_file_edit_loop_tool(name) {
                    if !is_rejected_edit(message) {
                        break;
                    }
                    if let Some(id) = message.get("toolCallId").and_then(Value::as_str) {
                        rejected.insert(id.to_string());
                    }
                }
                continue;
            }
            _ => {}
        }
        let Some(parts) = tool_call_parts(message) else {
            continue;
        };
        let mut paths: Vec<String> = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        let mut others = 0usize;
        let mut unmatched = false;
        for part in parts {
            let name = part.get("toolName").and_then(Value::as_str).unwrap_or("");
            if !is_file_edit_loop_tool(name) {
                others += 1;
                continue;
            }
            let id = part.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            if !rejected.remove(id) {
                unmatched = true;
                continue;
            }
            let input = part.get("input").cloned().unwrap_or(Value::Null);
            paths.push(edit_path(&input));
            keys.push(edit_key(name, &input));
            tool_name = name.to_string();
        }
        if unmatched {
            break;
        }
        if keys.is_empty() {
            if count == 0 {
                return None;
            }
            if others > 0 {
                interleaved = true;
            }
            interleaved_run += 1;
            if interleaved_run > NEAR_MISS_MAX_INTERLEAVED_STEPS {
                break;
            }
            continue;
        }
        interleaved_run = 0;
        if others > 0 {
            mixed_step = true;
        }
        paths.sort();
        let step_paths = serde_json::to_string(&paths).unwrap_or_default();
        if latest_paths.as_deref().is_some_and(|latest| latest != step_paths) {
            break;
        }
        keys.sort();
        let step_keys = serde_json::to_string(&keys).unwrap_or_default();
        if latest_keys.as_deref().is_some_and(|latest| latest != step_keys) {
            varied = true;
        }
        latest_paths = Some(step_paths);
        latest_keys = Some(step_keys);
        count += 1;
        if count >= limit {
            break;
        }
    }

    if count == 0 {
        return None;
    }
    Some(FileEditLoopNearMiss {
        consecutive: count,
        varied,
        interleaved,
        mixed_step,
        tool_name,
    })
}

#[allow(dead_code)]
fn _sorted_set_marker() -> BTreeSet<usize> {
    BTreeSet::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rejected(tool_call_id: &str) -> Value {
        json!({"role": "tool", "toolName": "str_replace", "toolCallId": tool_call_id,
               "content": [{"type": "json", "value": {"errorMessage": "not found"}}]})
    }

    #[test]
    fn identical_rejected_edits_are_counted() {
        let mut messages = vec![json!({"role": "user", "content": "go"})];
        for id in ["a", "b", "c"] {
            messages.push(json!({"role": "assistant", "content": [
                {"type": "tool-call", "toolName": "str_replace", "toolCallId": id,
                 "input": {"path": "x.rs", "old_string": "a", "new_string": "b"}}
            ]}));
            messages.push(rejected(id));
        }
        messages.push(json!({"role": "user", "content": "step", "tags": ["STEP_PROMPT"]}));
        assert_eq!(trailing_identical_rejected_edits(&messages), 3);
    }

    #[test]
    fn varied_rejections_to_one_file_are_near_misses() {
        let mut messages = vec![json!({"role": "user", "content": "go"})];
        for (id, old) in [("a", "a"), ("b", "a2"), ("c", "a3")] {
            messages.push(json!({"role": "assistant", "content": [
                {"type": "tool-call", "toolName": "str_replace", "toolCallId": id,
                 "input": {"path": "x.rs", "old_string": old, "new_string": "z"}}
            ]}));
            messages.push(rejected(id));
        }
        let near = trailing_rejected_edits_to_same_files(&messages, 6).expect("near miss");
        assert_eq!(near.consecutive, 3);
        assert!(near.varied);
        assert_eq!(trailing_identical_rejected_edits(&messages), 1);
    }
}
