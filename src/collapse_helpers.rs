//! Collapse and expand helpers for chat messages and blocks.
//!
//! Port of `cli/src/utils/collapse-helpers.ts`.

use serde_json::{Map, Value, json};

use crate::message_block_helpers::{set_field, with_field};

fn is_thinking_text_block(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("text")
        && block
            .get("thinkingId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
}

fn is_collapsible_block(block: &Value) -> bool {
    if is_thinking_text_block(block) {
        return true;
    }
    matches!(
        block.get("type").and_then(Value::as_str),
        Some("agent" | "tool" | "agent-list")
    )
}

fn is_block_expanded(block: &Value) -> bool {
    if is_thinking_text_block(block) {
        return block.get("thinkingCollapseState").and_then(Value::as_str) == Some("expanded");
    }
    block.get("isCollapsed").and_then(Value::as_bool) == Some(false)
}

fn get_block_collapsed_state(block: &Value) -> bool {
    if is_thinking_text_block(block) {
        return block.get("thinkingCollapseState").and_then(Value::as_str) != Some("expanded");
    }
    block
        .get("isCollapsed")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn set_user_opened(block: &mut Value, collapsed: bool) {
    if !collapsed {
        set_field(block, "userOpened", Value::Bool(true));
    }
}

fn create_updated_block(block: &Value, collapsed: bool) -> Option<Value> {
    if is_thinking_text_block(block) {
        let target_state = if collapsed { "hidden" } else { "expanded" };
        if block.get("thinkingCollapseState").and_then(Value::as_str) == Some(target_state) {
            return None;
        }
        let mut updated = with_field(
            block.clone(),
            "thinkingCollapseState",
            Value::String(target_state.to_string()),
        );
        set_user_opened(&mut updated, collapsed);
        return Some(updated);
    }
    let current_collapsed = get_block_collapsed_state(block);
    if current_collapsed == collapsed {
        return None;
    }
    let mut updated = with_field(block.clone(), "isCollapsed", Value::Bool(collapsed));
    set_user_opened(&mut updated, collapsed);
    Some(updated)
}

fn has_any_expanded_blocks_recursive(blocks: &[Value]) -> bool {
    for block in blocks {
        if is_collapsible_block(block) {
            if is_block_expanded(block) {
                return true;
            }
            if block.get("type").and_then(Value::as_str) == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
                && has_any_expanded_blocks_recursive(children)
            {
                return true;
            }
        }
    }
    false
}

/// True if any collapsible block in the messages is expanded.
pub fn has_any_expanded_blocks(messages: &[Value]) -> bool {
    for message in messages {
        if message.get("variant").and_then(Value::as_str) == Some("agent")
            && message
                .get("metadata")
                .and_then(|metadata| metadata.get("isCollapsed"))
                .and_then(Value::as_bool)
                == Some(false)
        {
            return true;
        }
        if let Some(blocks) = message.get("blocks").and_then(Value::as_array)
            && has_any_expanded_blocks_recursive(blocks)
        {
            return true;
        }
    }
    false
}

fn update_blocks_recursively(blocks: &[Value], collapsed: bool) -> (Vec<Value>, bool) {
    let mut any_changed = false;
    let result: Vec<Value> = blocks
        .iter()
        .map(|block| {
            if !is_collapsible_block(block) {
                return block.clone();
            }
            if block.get("type").and_then(Value::as_str) == Some("agent") {
                let current_collapsed = get_block_collapsed_state(block);
                let mut updated_block = block.clone();
                let mut block_changed = false;
                if current_collapsed != collapsed {
                    block_changed = true;
                    updated_block = with_field(block.clone(), "isCollapsed", Value::Bool(collapsed));
                    set_user_opened(&mut updated_block, collapsed);
                }
                if let Some(children) = block.get("blocks").and_then(Value::as_array) {
                    let (nested_blocks, nested_changed) =
                        update_blocks_recursively(children, collapsed);
                    if nested_changed {
                        block_changed = true;
                        updated_block =
                            with_field(updated_block, "blocks", Value::Array(nested_blocks));
                    }
                }
                if block_changed {
                    any_changed = true;
                    return updated_block;
                }
                return block.clone();
            }
            match create_updated_block(block, collapsed) {
                Some(updated) => {
                    any_changed = true;
                    updated
                }
                None => block.clone(),
            }
        })
        .collect();
    if any_changed {
        (result, true)
    } else {
        (blocks.to_vec(), false)
    }
}

/// Set the collapsed state of all collapsible blocks in all messages.
pub fn set_all_blocks_collapsed_state(messages: &[Value], collapsed: bool) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let mut updated_message = message.clone();
            let mut message_changed = false;
            if message.get("variant").and_then(Value::as_str) == Some("agent") {
                let current_collapsed = message
                    .get("metadata")
                    .and_then(|metadata| metadata.get("isCollapsed"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if current_collapsed != collapsed {
                    message_changed = true;
                    let mut metadata: Map<String, Value> = message
                        .get("metadata")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    metadata.insert("isCollapsed".into(), json!(collapsed));
                    if !collapsed {
                        metadata.insert("userOpened".into(), json!(true));
                    }
                    set_field(&mut updated_message, "metadata", Value::Object(metadata));
                }
            }
            if let Some(blocks) = message.get("blocks").and_then(Value::as_array) {
                let (updated_blocks, changed) = update_blocks_recursively(blocks, collapsed);
                if changed {
                    message_changed = true;
                    set_field(
                        &mut updated_message,
                        "blocks",
                        Value::Array(updated_blocks),
                    );
                }
            }
            if message_changed {
                updated_message
            } else {
                message.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_and_expands_blocks() {
        let messages = vec![json!({
            "id": "m1",
            "blocks": [
                { "type": "tool", "isCollapsed": false, "userOpened": true },
                { "type": "text", "thinkingId": "t1", "thinkingCollapseState": "expanded" }
            ]
        })];
        assert!(has_any_expanded_blocks(&messages));
        let collapsed = set_all_blocks_collapsed_state(&messages, true);
        assert!(!has_any_expanded_blocks(&collapsed));
        let expanded = set_all_blocks_collapsed_state(&collapsed, false);
        assert!(has_any_expanded_blocks(&expanded));
    }
}
