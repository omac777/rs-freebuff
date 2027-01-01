//! Tool-input preview blocks for partially streamed tool calls.
//!
//! Port of `cli/src/utils/tool-input-blocks.ts`.

use serde_json::{Map, Value, json};

use crate::block_operations::{
    append_tool_to_agent_block, close_native_reasoning_block, remove_tool_input_previews,
};
use crate::message_block_helpers::with_field;

fn grow_preview(blocks: &[Value], input_id: &str, delta: &str) -> Vec<Value> {
    let mut changed = false;
    let next: Vec<Value> = blocks
        .iter()
        .map(|block| {
            let block_type = block.get("type").and_then(Value::as_str);
            if block_type == Some("tool-input")
                && block.get("inputId").and_then(Value::as_str) == Some(input_id)
            {
                changed = true;
                let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                return with_field(
                    block.clone(),
                    "text",
                    Value::String(format!("{text}{delta}")),
                );
            }
            if block_type == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
            {
                let inner = grow_preview(children, input_id, delta);
                if inner != *children {
                    changed = true;
                    return with_field(block.clone(), "blocks", Value::Array(inner));
                }
            }
            block.clone()
        })
        .collect();
    if changed { next } else { blocks.to_vec() }
}

/// Apply one `tool_input` event: start or grow the preview, or drop it.
pub fn apply_tool_input(blocks: &[Value], event: &Value) -> Vec<Value> {
    let input_id = event
        .get("inputId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
    if event.get("done").and_then(Value::as_bool) == Some(true) {
        return remove_tool_input_previews(blocks, Some(input_id));
    }
    let grown = grow_preview(blocks, input_id, delta);
    if grown != blocks {
        return grown;
    }
    let mut preview = Map::new();
    preview.insert("type".into(), json!("tool-input"));
    preview.insert("inputId".into(), json!(input_id));
    if let Some(tool_name) = event.get("toolName") {
        preview.insert("toolName".into(), tool_name.clone());
    }
    preview.insert("text".into(), json!(delta));
    if let Some(agent_id) = event.get("agentId") {
        preview.insert("agentId".into(), agent_id.clone());
    }
    let preview = Value::Object(preview);
    let parent_present = event
        .get("parentAgentId")
        .map(|value| !value.is_null() && value.as_str() != Some(""))
        .unwrap_or(false);
    let agent_present = event
        .get("agentId")
        .map(|value| !value.is_null() && value.as_str() != Some(""))
        .unwrap_or(false);
    if parent_present
        && agent_present
        && let Some(agent_id) = event.get("agentId").and_then(Value::as_str)
    {
        let nested = append_tool_to_agent_block(blocks, agent_id, &preview);
        if nested != blocks {
            return nested;
        }
    }
    let mut closed = close_native_reasoning_block(blocks);
    closed.push(preview);
    closed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_and_removes_preview() {
        let event = json!({
            "inputId": "call-1",
            "toolName": "write_file",
            "delta": "{\"path\":",
            "done": false
        });
        let blocks = apply_tool_input(&[], &event);
        assert_eq!(blocks.len(), 1);
        let grown = apply_tool_input(
            &blocks,
            &json!({
                "inputId": "call-1",
                "toolName": "write_file",
                "delta": "\"a\"}",
                "done": false
            }),
        );
        assert_eq!(
            grown[0].get("text").and_then(Value::as_str),
            Some("{\"path\":\"a\"}")
        );
        let removed = apply_tool_input(
            &grown,
            &json!({ "inputId": "call-1", "done": true }),
        );
        assert!(removed.is_empty());
    }
}
