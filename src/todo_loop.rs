//! To-do loop detection and write_todos helpers. Ported from
//! `packages/agent-runtime/src/util/todo-loop.ts`.

use std::collections::HashSet;

use serde_json::Value;

use crate::tools::session::{todo_list_key, write_todos_unchanged_message};

pub const TODO_LOOP_RECOVERY_TAG: &str = "TODO_LOOP_RECOVERY";
pub const TODO_LOOP_RECOVERY_THRESHOLD: usize = 3;
pub const TODO_LOOP_STOP_THRESHOLD: usize = 6;

pub const TODO_LOOP_RECOVERY_MESSAGE: &str = "You have repeatedly called write_todos with the same unchanged list and no other tool use in between. The list is already recorded. Stop repeating it. Use an available tool to make progress on the task, or explain the blocker to the user and end your turn. Respect the current mode and tool permissions.";

pub const TODO_LOOP_STOP_MESSAGE: &str = "The model got stuck repeating the same to-do list without making progress. This turn was stopped to avoid wasting more of your session. Try a different model or reasoning level, then continue.";

const FILE_EDIT_TOOL_NAMES: [&str; 3] = ["write_file", "str_replace", "apply_patch"];

pub const FILE_EDIT_TOOLS_UNAVAILABLE_NOTE: &str = "File-editing tools (write_file, str_replace, apply_patch) are not available to you right now, so do not call write_todos in their place. If the next task needs a file edit, tell the user and end your turn.";

pub fn has_file_edit_tool(tool_names: &[String]) -> bool {
    tool_names
        .iter()
        .any(|name| FILE_EDIT_TOOL_NAMES.contains(&name.as_str()))
}

fn with_tool_availability(message: &str, tool_names: &[String]) -> String {
    if has_file_edit_tool(tool_names) {
        message.to_string()
    } else {
        format!("{message} {FILE_EDIT_TOOLS_UNAVAILABLE_NOTE}")
    }
}

pub fn todo_loop_recovery_message(tool_names: &[String]) -> String {
    with_tool_availability(TODO_LOOP_RECOVERY_MESSAGE, tool_names)
}

/// The `write_todos` message for the offered tool list. Re-exported so loop code
/// has one call for both notes.
pub fn unchanged_todos_message(tool_names: &[String]) -> String {
    write_todos_unchanged_message(tool_names)
}

/// A loop detector stop. The message is `TODO_LOOP_STOP_MESSAGE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoLoopError;

impl std::fmt::Display for TodoLoopError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(TODO_LOOP_STOP_MESSAGE)
    }
}

impl std::error::Error for TodoLoopError {}

/// Parse a `write_todos` input into `(task, completed)` pairs.
pub fn parse_todos(input: &Value) -> Option<Vec<(String, bool)>> {
    let todos = input.get("todos")?.as_array()?;
    let mut out = Vec::with_capacity(todos.len());
    for todo in todos {
        let object = todo.as_object()?;
        let task = object.get("task")?.as_str()?.to_string();
        let completed = object
            .get("completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push((task, completed));
    }
    Some(out)
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

/// Count identical completed to-do calls at the tail of this user turn.
pub fn trailing_identical_todo_calls(messages: &[Value]) -> usize {
    let mut count = 0usize;
    let mut latest_list: Option<String> = None;
    let mut completed: HashSet<String> = HashSet::new();

    for message in messages.iter().rev() {
        match message.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                if tags_include(message, "STEP_PROMPT")
                    || tags_include(message, TODO_LOOP_RECOVERY_TAG)
                {
                    continue;
                }
                break;
            }
            "tool" => {
                if message.get("toolName").and_then(Value::as_str) != Some("write_todos") {
                    break;
                }
                if let Some(id) = message.get("toolCallId").and_then(Value::as_str) {
                    completed.insert(id.to_string());
                }
                continue;
            }
            "assistant" => {}
            _ => continue,
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts.iter().rev() {
            if part.get("type").and_then(Value::as_str) != Some("tool-call") {
                continue;
            }
            let id = part.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            if part.get("toolName").and_then(Value::as_str) != Some("write_todos")
                || !completed.remove(id)
            {
                return count;
            }
            let input = part.get("input").cloned().unwrap_or(Value::Null);
            let Some(list) = todo_list_key(&input) else {
                return count;
            };
            if latest_list.as_deref().is_some_and(|latest| latest != list) {
                return count;
            }
            latest_list = Some(list);
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_todo_lists_are_counted() {
        let input = json!({"todos": [{"task": "a", "completed": false}]});
        let mut messages = vec![json!({"role": "user", "content": "go"})];
        for id in ["t1", "t2"] {
            messages.push(json!({"role": "assistant", "content": [
                {"type": "tool-call", "toolName": "write_todos", "toolCallId": id, "input": input}
            ]}));
            messages.push(json!({"role": "tool", "toolName": "write_todos", "toolCallId": id, "content": []}));
        }
        assert_eq!(trailing_identical_todo_calls(&messages), 2);
        assert!(todo_loop_recovery_message(&["read_files".into()]).ends_with(FILE_EDIT_TOOLS_UNAVAILABLE_NOTE));
        assert_eq!(
            todo_loop_recovery_message(&["write_file".into()]),
            TODO_LOOP_RECOVERY_MESSAGE
        );
        assert_eq!(parse_todos(&input), Some(vec![("a".to_string(), false)]));
    }
}
