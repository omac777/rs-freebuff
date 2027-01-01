//! Content block grouping and processing.
//!
//! Port of `cli/src/utils/block-processor.ts`.

use serde_json::Value;

use crate::implementor_helpers::{
    group_consecutive_implementors, group_consecutive_non_implementor_agents,
    group_consecutive_tool_blocks, is_implementor_agent,
};
use crate::message_block_helpers::should_collapse_by_default;

/// Type guard for reasoning text blocks.
pub fn is_reasoning_text_block(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("text")
        && block.get("textType").and_then(Value::as_str) == Some("reasoning")
}

fn is_image_block(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("image")
}

/// Split items into sub-groups based on agent size.
pub fn split_by_agent_size<T, F>(items: Vec<T>, get_agent_type: F) -> Vec<Vec<T>>
where
    F: Fn(&T) -> String,
{
    if items.len() <= 1 {
        return vec![items];
    }
    let mut sub_groups: Vec<Vec<T>> = Vec::new();
    let mut current_small_group: Vec<T> = Vec::new();
    for item in items {
        if should_collapse_by_default(&get_agent_type(&item)) {
            current_small_group.push(item);
        } else {
            if !current_small_group.is_empty() {
                sub_groups.push(std::mem::take(&mut current_small_group));
            }
            sub_groups.push(vec![item]);
        }
    }
    if !current_small_group.is_empty() {
        sub_groups.push(current_small_group);
    }
    sub_groups
}

/// Split agent blocks by size.
pub fn split_agents_by_size(agents: Vec<Value>) -> Vec<Vec<Value>> {
    split_by_agent_size(agents, |agent| {
        agent
            .get("agentType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    })
}

/// Callback handlers for processing block groups.
pub trait BlockProcessorHandlers<T> {
    fn on_reasoning_group(&mut self, blocks: &[Value], start_index: usize) -> Option<T>;

    fn on_image_block(&mut self, _block: &Value, _index: usize) -> Option<T> {
        None
    }

    fn on_tool_group(
        &mut self,
        blocks: &[Value],
        start_index: usize,
        next_index: usize,
    ) -> Option<T>;

    fn on_implementor_group(
        &mut self,
        blocks: &[Value],
        start_index: usize,
        next_index: usize,
    ) -> Option<T>;

    fn on_agent_group(
        &mut self,
        blocks: &[Value],
        start_index: usize,
        next_index: usize,
    ) -> Option<T>;

    fn on_single_block(&mut self, block: &Value, index: usize) -> Option<T>;
}

/// Group consecutive blocks of the same kind and call the matching handler.
pub fn process_blocks<T, H: BlockProcessorHandlers<T>>(
    blocks: &[Value],
    handlers: &mut H,
) -> Vec<T> {
    let mut nodes = Vec::new();
    let mut index = 0usize;
    while index < blocks.len() {
        let block = &blocks[index];
        if is_reasoning_text_block(block) {
            let start = index;
            let mut group = Vec::new();
            while index < blocks.len() && is_reasoning_text_block(&blocks[index]) {
                group.push(blocks[index].clone());
                index += 1;
            }
            if let Some(node) = handlers.on_reasoning_group(&group, start) {
                nodes.push(node);
            }
            continue;
        }
        if is_image_block(block) {
            if let Some(node) = handlers.on_image_block(block, index) {
                nodes.push(node);
            }
            index += 1;
            continue;
        }
        if block.get("type").and_then(Value::as_str) == Some("tool") {
            let start = index;
            let (group, next_index) = group_consecutive_tool_blocks(blocks, index);
            index = next_index;
            if let Some(node) = handlers.on_tool_group(&group, start, next_index) {
                nodes.push(node);
            }
            continue;
        }
        if block.get("type").and_then(Value::as_str) == Some("agent") {
            if is_implementor_agent(block) {
                let start = index;
                let (group, next_index) = group_consecutive_implementors(blocks, index);
                index = next_index;
                if let Some(node) = handlers.on_implementor_group(&group, start, next_index) {
                    nodes.push(node);
                }
            } else {
                let start = index;
                let (group, next_index) =
                    group_consecutive_non_implementor_agents(blocks, index);
                index = next_index;
                if let Some(node) = handlers.on_agent_group(&group, start, next_index) {
                    nodes.push(node);
                }
            }
            continue;
        }
        if let Some(node) = handlers.on_single_block(block, index) {
            nodes.push(node);
        }
        index += 1;
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct CountingHandlers {
        reasoning: usize,
        tools: usize,
        agents: usize,
        single: usize,
    }

    impl BlockProcessorHandlers<usize> for CountingHandlers {
        fn on_reasoning_group(&mut self, blocks: &[Value], _start: usize) -> Option<usize> {
            self.reasoning += blocks.len();
            Some(blocks.len())
        }

        fn on_tool_group(
            &mut self,
            blocks: &[Value],
            _start: usize,
            _next: usize,
        ) -> Option<usize> {
            self.tools += blocks.len();
            Some(blocks.len())
        }

        fn on_implementor_group(
            &mut self,
            _blocks: &[Value],
            _start: usize,
            _next: usize,
        ) -> Option<usize> {
            None
        }

        fn on_agent_group(
            &mut self,
            blocks: &[Value],
            _start: usize,
            _next: usize,
        ) -> Option<usize> {
            self.agents += blocks.len();
            Some(blocks.len())
        }

        fn on_single_block(&mut self, _block: &Value, _index: usize) -> Option<usize> {
            self.single += 1;
            Some(1)
        }
    }

    #[test]
    fn processes_groups_and_splits() {
        let blocks = vec![
            json!({ "type": "text", "textType": "reasoning" }),
            json!({ "type": "text", "content": "hi" }),
            json!({ "type": "tool" }),
            json!({ "type": "tool" }),
        ];
        let mut handlers = CountingHandlers {
            reasoning: 0,
            tools: 0,
            agents: 0,
            single: 0,
        };
        let nodes = process_blocks(&blocks, &mut handlers);
        assert_eq!(nodes, vec![1, 1, 2]);
        let split = split_agents_by_size(vec![
            json!({ "agentType": "file-picker" }),
            json!({ "agentType": "editor" }),
        ]);
        assert_eq!(split.len(), 2);
    }
}
