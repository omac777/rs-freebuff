//! Message tree helpers.
//!
//! Port of `cli/src/utils/message-tree-utils.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageTree {
    pub tree: BTreeMap<String, Vec<Value>>,
    pub top_level_messages: Vec<Value>,
}

/// Group messages by parent id and collect top-level messages.
pub fn build_message_tree(messages: &[Value]) -> MessageTree {
    let mut tree: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut top_level_messages = Vec::new();
    for message in messages {
        let parent_id = message
            .get("parentId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        if let Some(parent_id) = parent_id {
            tree.entry(parent_id.to_string())
                .or_default()
                .push(message.clone());
        } else {
            top_level_messages.push(message.clone());
        }
    }
    MessageTree {
        tree,
        top_level_messages,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn groups_children_by_parent() {
        let messages = vec![
            json!({ "id": "a" }),
            json!({ "id": "b", "parentId": "a" }),
        ];
        let result = build_message_tree(&messages);
        assert_eq!(result.top_level_messages.len(), 1);
        assert_eq!(result.tree.get("a").map(Vec::len), Some(1));
    }
}
