//! Message updaters for streaming AI messages.
//!
//! Port of `cli/src/utils/message-updater.ts`.

use serde_json::{Map, Value, json};

use crate::block_operations::append_text_to_root_stream;

pub const DEFAULT_FLUSH_INTERVAL_MS: u64 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootTextDelta {
    pub kind: String,
    pub text: String,
}

fn merge_object_fields(target: &mut Value, fields: &Map<String, Value>) {
    if let Some(object) = target.as_object_mut() {
        for (key, value) in fields {
            object.insert(key.clone(), value.clone());
        }
    }
}

fn close_reasoning_blocks(blocks: &[Value]) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| {
            let is_reasoning = block.get("type").and_then(Value::as_str) == Some("text")
                && block.get("textType").and_then(Value::as_str) == Some("reasoning")
                && block.get("thinkingOpen").and_then(Value::as_bool) != Some(false);
            if is_reasoning {
                let mut updated = block.clone();
                if let Some(object) = updated.as_object_mut() {
                    object.insert("thinkingOpen".into(), json!(false));
                }
                return updated;
            }
            block.clone()
        })
        .collect()
}

/// Mark a message complete, closing reasoning blocks and merging metadata.
pub fn mark_message_complete(message: &Value, metadata: Option<&Value>) -> Value {
    let mut rest: Map<String, Value> = metadata
        .and_then(Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter(|(key, _)| key.as_str() != "metadata")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let message_metadata = metadata
        .and_then(Value::as_object)
        .and_then(|object| object.get("metadata"))
        .cloned();
    let updated_blocks = message
        .get("blocks")
        .and_then(Value::as_array)
        .map(|blocks| close_reasoning_blocks(blocks));
    let mut next = message.clone();
    if let Some(object) = next.as_object_mut() {
        object.insert("isComplete".into(), json!(true));
        if let Some(blocks) = &updated_blocks {
            object.insert("blocks".into(), Value::Array(blocks.clone()));
        }
        let keys: Vec<String> = rest.keys().cloned().collect();
        for key in keys {
            if let Some(value) = rest.remove(&key) {
                object.insert(key, value);
            }
        }
    }
    if let Some(message_metadata) = message_metadata {
        let mut merged = message
            .get("metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(extra) = message_metadata.as_object() {
            for (key, value) in extra {
                merged.insert(key.clone(), value.clone());
            }
        }
        if let Some(object) = next.as_object_mut() {
            object.insert("metadata".into(), Value::Object(merged));
        }
    }
    next
}

fn set_user_error(message: &Value, error: &str) -> Value {
    let mut next = message.clone();
    if let Some(object) = next.as_object_mut() {
        object.insert("userError".into(), json!(error));
        object.insert("isComplete".into(), json!(true));
    }
    next
}

fn clear_user_error_field(message: &Value) -> Value {
    let has_error = message
        .get("userError")
        .map(|value| match value {
            Value::Null => false,
            Value::Bool(flag) => *flag,
            Value::String(text) => !text.is_empty(),
            _ => true,
        })
        .unwrap_or(false);
    if !has_error {
        return message.clone();
    }
    let mut next = message.clone();
    if let Some(object) = next.as_object_mut() {
        object.remove("userError");
    }
    next
}

fn update_ai_message_value(
    messages: &mut [Value],
    ai_message_id: &str,
    updater: &mut dyn FnMut(&Value) -> Value,
) {
    for message in messages.iter_mut() {
        if message.get("id").and_then(Value::as_str) == Some(ai_message_id) {
            let updated = updater(message);
            *message = updated;
        }
    }
}

fn update_blocks_of(message: &Value, block_updater: &mut dyn FnMut(&[Value]) -> Vec<Value>) -> Value {
    let blocks = message
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let updated = block_updater(&blocks);
    let mut next = message.clone();
    if let Some(object) = next.as_object_mut() {
        object.insert("blocks".into(), Value::Array(updated));
    }
    next
}

/// Callback that receives a message-list updater, like React's state setter.
pub type SetMessagesFn = Box<dyn FnMut(&mut dyn FnMut(&mut Vec<Value>))>;

/// Callback that transforms a message block list.
pub type BlockUpdaterFn = Box<dyn FnMut(&[Value]) -> Vec<Value> + 'static>;

fn apply_to_messages(
    set: &mut SetMessagesFn,
    mut updater: impl FnMut(&mut Vec<Value>),
) {
    set(&mut updater);
}

pub struct MessageUpdater {
    pub ai_message_id: String,
    pub flush_interval_ms: u64,
    set_messages: SetMessagesFn,
}

impl MessageUpdater {
    pub fn new(
        ai_message_id: impl Into<String>,
        set_messages: impl FnMut(&mut dyn FnMut(&mut Vec<Value>)) + 'static,
    ) -> Self {
        Self {
            ai_message_id: ai_message_id.into(),
            flush_interval_ms: DEFAULT_FLUSH_INTERVAL_MS,
            set_messages: Box::new(set_messages),
        }
    }

    pub fn update_ai_message(&mut self, updater: &mut dyn FnMut(&Value) -> Value) {
        let ai_id = self.ai_message_id.clone();
        apply_to_messages(&mut self.set_messages, |messages| {
            update_ai_message_value(messages, &ai_id, updater);
        });
    }

    pub fn update_ai_message_blocks(
        &mut self,
        block_updater: &mut dyn FnMut(&[Value]) -> Vec<Value>,
    ) {
        let mut updater = |message: &Value| update_blocks_of(message, block_updater);
        self.update_ai_message(&mut updater);
    }

    pub fn append_root_text(&mut self, delta: &RootTextDelta) {
        let mut block_updater = |blocks: &[Value]| {
            append_text_to_root_stream(blocks, &delta.kind, &delta.text)
        };
        self.update_ai_message_blocks(&mut block_updater);
    }

    pub fn add_block(&mut self, block: Value) {
        let mut updater = |message: &Value| {
            let mut blocks = message
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            blocks.push(block.clone());
            let mut next = message.clone();
            if let Some(object) = next.as_object_mut() {
                object.insert("blocks".into(), Value::Array(blocks));
            }
            next
        };
        self.update_ai_message(&mut updater);
    }

    pub fn mark_complete(&mut self, metadata: Option<&Value>) {
        let metadata = metadata.cloned();
        let mut updater = |message: &Value| {
            mark_message_complete(message, metadata.as_ref())
        };
        self.update_ai_message(&mut updater);
    }

    pub fn set_error(&mut self, message: &str) {
        let message = message.to_string();
        let mut updater = |current: &Value| set_user_error(current, &message);
        self.update_ai_message(&mut updater);
    }

    pub fn clear_user_error(&mut self) {
        let mut updater = |current: &Value| clear_user_error_field(current);
        self.update_ai_message(&mut updater);
    }
}

enum BatchEntry {
    Updater(Box<dyn FnMut(&Value) -> Value>),
    Delta { kind: String, text: String },
}

pub struct BatchedMessageUpdater {
    pub ai_message_id: String,
    pub flush_interval_ms: u64,
    set_messages: SetMessagesFn,
    pending_updaters: Vec<BatchEntry>,
    is_disposed: bool,
}

impl BatchedMessageUpdater {
    pub fn new(
        ai_message_id: impl Into<String>,
        set_messages: impl FnMut(&mut dyn FnMut(&mut Vec<Value>)) + 'static,
        flush_interval_ms: Option<u64>,
    ) -> Self {
        Self {
            ai_message_id: ai_message_id.into(),
            flush_interval_ms: flush_interval_ms.unwrap_or(DEFAULT_FLUSH_INTERVAL_MS),
            set_messages: Box::new(set_messages),
            pending_updaters: Vec::new(),
            is_disposed: false,
        }
    }

    pub fn flush(&mut self) {
        if self.pending_updaters.is_empty() {
            return;
        }
        let mut updaters = std::mem::take(&mut self.pending_updaters);
        let ai_id = self.ai_message_id.clone();
        apply_to_messages(&mut self.set_messages, |messages| {
            for message in messages.iter_mut() {
                if message.get("id").and_then(Value::as_str) != Some(ai_id.as_str()) {
                    continue;
                }
                let mut current = message.clone();
                for entry in updaters.iter_mut() {
                    match entry {
                        BatchEntry::Updater(updater) => {
                            current = updater(&current);
                        }
                        BatchEntry::Delta { kind, text } => {
                            let blocks = current
                                .get("blocks")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            let updated = append_text_to_root_stream(
                                &blocks,
                                kind.as_str(),
                                text.as_str(),
                            );
                            if let Some(object) = current.as_object_mut() {
                                object.insert("blocks".into(), Value::Array(updated));
                            }
                        }
                    }
                }
                *message = current;
            }
        });
    }

    pub fn dispose(&mut self) {
        if self.is_disposed {
            return;
        }
        self.flush();
        self.is_disposed = true;
    }

    fn update_ai_message(&mut self, updater: impl FnMut(&Value) -> Value + 'static) {
        if self.is_disposed {
            let ai_id = self.ai_message_id.clone();
            let mut updater = updater;
            apply_to_messages(&mut self.set_messages, |messages| {
                update_ai_message_value(messages, &ai_id, &mut updater);
            });
            return;
        }
        self.pending_updaters
            .push(BatchEntry::Updater(Box::new(updater)));
    }

    pub fn update_ai_message_blocks(&mut self, mut block_updater: BlockUpdaterFn) {
        self.update_ai_message(move |message: &Value| {
            update_blocks_of(message, &mut *block_updater)
        });
    }

    pub fn append_root_text(&mut self, delta: &RootTextDelta) {
        if delta.text.is_empty() {
            return;
        }
        if self.is_disposed {
            let kind = delta.kind.clone();
            let text = delta.text.clone();
            self.update_ai_message(move |message: &Value| {
                let blocks = message
                    .get("blocks")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let updated = append_text_to_root_stream(&blocks, &kind, &text);
                let mut next = message.clone();
                if let Some(object) = next.as_object_mut() {
                    object.insert("blocks".into(), Value::Array(updated));
                }
                next
            });
            return;
        }
        if let Some(BatchEntry::Delta { kind, text }) = self.pending_updaters.last_mut()
            && *kind == delta.kind
        {
            text.push_str(&delta.text);
            return;
        }
        self.pending_updaters.push(BatchEntry::Delta {
            kind: delta.kind.clone(),
            text: delta.text.clone(),
        });
    }

    pub fn add_block(&mut self, block: Value) {
        self.update_ai_message(move |message: &Value| {
            let mut blocks = message
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            blocks.push(block.clone());
            let mut next = message.clone();
            if let Some(object) = next.as_object_mut() {
                object.insert("blocks".into(), Value::Array(blocks));
            }
            next
        });
    }

    pub fn mark_complete(&mut self, metadata: Option<&Value>) {
        self.flush();
        self.dispose();
        let metadata = metadata.cloned();
        let ai_id = self.ai_message_id.clone();
        apply_to_messages(&mut self.set_messages, |messages| {
            for message in messages.iter_mut() {
                if message.get("id").and_then(Value::as_str) == Some(ai_id.as_str()) {
                    *message = mark_message_complete(message, metadata.as_ref());
                }
            }
        });
    }

    pub fn set_error(&mut self, message: &str) {
        self.flush();
        self.dispose();
        let message = message.to_string();
        let ai_id = self.ai_message_id.clone();
        apply_to_messages(&mut self.set_messages, |messages| {
            for current in messages.iter_mut() {
                if current.get("id").and_then(Value::as_str) == Some(ai_id.as_str()) {
                    *current = set_user_error(current, &message);
                }
            }
        });
    }

    pub fn clear_user_error(&mut self) {
        let ai_id = self.ai_message_id.clone();
        apply_to_messages(&mut self.set_messages, |messages| {
            for current in messages.iter_mut() {
                if current.get("id").and_then(Value::as_str) == Some(ai_id.as_str()) {
                    *current = clear_user_error_field(current);
                }
            }
        });
    }
}

/// Merge top-level metadata fields into a message object.
pub fn merge_message_fields(message: &Value, fields: &Map<String, Value>) -> Value {
    let mut next = message.clone();
    merge_object_fields(&mut next, fields);
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_complete_closes_reasoning() {
        let message = json!({
            "id": "m1",
            "blocks": [{ "type": "text", "textType": "reasoning", "thinkingOpen": true }]
        });
        let completed = mark_message_complete(&message, None);
        assert_eq!(completed.get("isComplete"), Some(&json!(true)));
        assert_eq!(
            completed.pointer("/blocks/0/thinkingOpen"),
            Some(&json!(false))
        );
    }

    #[test]
    fn batched_updater_merges_deltas() {
        let shared: std::rc::Rc<std::cell::RefCell<Vec<Value>>> = Default::default();
        *shared.borrow_mut() = vec![json!({ "id": "m1", "blocks": [] })];
        let target = shared.clone();
        let mut updater = BatchedMessageUpdater::new(
            "m1",
            move |apply: &mut dyn FnMut(&mut Vec<Value>)| {
                let mut items = target.borrow().clone();
                apply(&mut items);
                *target.borrow_mut() = items;
            },
            None,
        );
        updater.append_root_text(&RootTextDelta {
            kind: "text".to_string(),
            text: "a".to_string(),
        });
        updater.append_root_text(&RootTextDelta {
            kind: "text".to_string(),
            text: "b".to_string(),
        });
        updater.flush();
        let result = shared.borrow().clone();
        assert_eq!(
            result[0].pointer("/blocks/0/content"),
            Some(&json!("ab"))
        );
    }
}
