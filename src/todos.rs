//! Todo-list parsing and latest-todos lookup.
//!
//! Port of `cli/src/utils/todos.ts`.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub task: String,
    pub completed: bool,
}

/// Parse a `write_todos` input object. Returns None when malformed.
pub fn parse_todos(input: &Value) -> Option<Vec<TodoItem>> {
    let todos = input.get("todos")?.as_array()?;
    let mut out = Vec::with_capacity(todos.len());
    for todo in todos {
        let task = todo.get("task")?.as_str()?.to_string();
        let completed = todo.get("completed")?.as_bool()?;
        out.push(TodoItem { task, completed });
    }
    Some(out)
}

/// Latest root `write_todos` list from the chat messages.
pub fn get_latest_todos(messages: &[Value]) -> Vec<TodoItem> {
    for message in messages.iter().rev() {
        if message.get("variant").and_then(Value::as_str) != Some("ai") {
            continue;
        }
        if message
            .get("parentId")
            .and_then(Value::as_str)
            .is_some_and(|parent| !parent.is_empty())
        {
            continue;
        }
        let Some(blocks) = message.get("blocks").and_then(Value::as_array) else {
            continue;
        };
        for block in blocks.iter().rev() {
            if block.get("type").and_then(Value::as_str) != Some("tool")
                || block.get("toolName").and_then(Value::as_str) != Some("write_todos")
            {
                continue;
            }
            let Some(input) = block.get("input") else {
                continue;
            };
            if let Some(todos) = parse_todos(input) {
                return todos;
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_finds_latest_todos() {
        let input = json!({
            "todos": [
                { "task": "a", "completed": true },
                { "task": "b", "completed": false }
            ]
        });
        let todos = parse_todos(&input).unwrap();
        assert_eq!(todos.len(), 2);
        assert!(parse_todos(&json!({ "todos": [{ "task": 1 }] })).is_none());
        let messages = vec![
            json!({
                "variant": "ai",
                "blocks": [{
                    "type": "tool",
                    "toolName": "write_todos",
                    "input": { "todos": [{ "task": "old", "completed": false }] }
                }]
            }),
            json!({
                "variant": "ai",
                "parentId": "parent",
                "blocks": [{
                    "type": "tool",
                    "toolName": "write_todos",
                    "input": { "todos": [{ "task": "child", "completed": false }] }
                }]
            }),
            json!({
                "variant": "ai",
                "blocks": [{
                    "type": "tool",
                    "toolName": "write_todos",
                    "input": { "todos": [{ "task": "new", "completed": true }] }
                }]
            })
        ];
        let latest = get_latest_todos(&messages);
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].task, "new");
        let updated = crate::message_block_helpers::with_field(json!({ "a": 1 }), "a", json!(2));
        assert_eq!(updated.get("a").and_then(Value::as_i64), Some(2));
    }
}
