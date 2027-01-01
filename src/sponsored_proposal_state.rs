//! Sponsored proposal block patching.
//! Ported from `cli/src/utils/sponsored-proposal-state.ts`.

use serde_json::{Map, Value};

fn matches_block(block: &Value, target: &str, proposal_id: Option<&str>) -> bool {
    if block.get("type").and_then(Value::as_str) != Some("sponsored-proposal") {
        return false;
    }
    if block.get("target").and_then(Value::as_str) != Some(target) {
        return false;
    }
    match proposal_id {
        None => true,
        Some(id) => block
            .get("proposal")
            .and_then(|proposal| proposal.get("_id"))
            .and_then(Value::as_str)
            == Some(id),
    }
}

fn apply_patch(block: &Value, patch: &Map<String, Value>) -> Value {
    let mut updated = block.clone();
    if let Some(object) = updated.as_object_mut() {
        for (key, value) in patch {
            object.insert(key.clone(), value.clone());
        }
    }
    updated
}

pub fn patch_sponsored_proposal_block(
    messages: &[Value],
    target: &str,
    patch: &Map<String, Value>,
    proposal_id: Option<&str>,
) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let blocks = message.get("blocks").and_then(Value::as_array);
            let Some(blocks) = blocks else {
                return message.clone();
            };
            if !blocks.iter().any(|block| matches_block(block, target, proposal_id)) {
                return message.clone();
            }
            let patched: Vec<Value> = blocks
                .iter()
                .map(|block| {
                    if matches_block(block, target, proposal_id) {
                        apply_patch(block, patch)
                    } else {
                        block.clone()
                    }
                })
                .collect();
            let mut updated = message.clone();
            if let Some(object) = updated.as_object_mut() {
                object.insert("blocks".to_string(), Value::Array(patched));
            }
            updated
        })
        .collect()
}

/// Check if a block is a sponsored proposal block.
pub fn is_sponsored_proposal_block(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("sponsored-proposal")
}
