//! Streaming block operations for root streams and agent blocks.
//!
//! Port of `cli/src/utils/block-operations.ts`.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

use crate::message_block_helpers::{
    set_field, update_blocks_recursively, with_field,
};
use crate::think_tag_parser::{
    THINK_CLOSE_TAG, THINK_OPEN_TAG, ThinkSegmentType, get_partial_tag_length,
    parse_think_tags,
};

static THINKING_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn generate_thinking_id() -> String {
    let value = THINKING_ID_COUNTER.fetch_add(1, Ordering::SeqCst) + 1;
    format!("thinking-{value}")
}

fn suffix_chars(text: &str, count: usize) -> String {
    let total = text.chars().count();
    if count >= total {
        return text.to_string();
    }
    text.chars().skip(total - count).collect()
}

fn drop_suffix_chars(text: &str, count: usize) -> String {
    let total = text.chars().count();
    if count >= total {
        return String::new();
    }
    text.chars().take(total - count).collect()
}

fn last_index(text: &str, pattern: &str) -> isize {
    match text.rfind(pattern) {
        Some(index) => index as isize,
        None => -1,
    }
}

fn block_type(block: &Value) -> Option<&str> {
    block.get("type").and_then(Value::as_str)
}

fn block_children(block: &Value) -> Vec<Value> {
    block
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn is_open_thinking_block(block: Option<&Value>) -> bool {
    let Some(block) = block else {
        return false;
    };
    block_type(block) == Some("text")
        && block.get("textType").and_then(Value::as_str) == Some("reasoning")
        && block.get("thinkingOpen").and_then(Value::as_bool) == Some(true)
}

fn create_reasoning_block(content: &str, thinking_open: bool, thinking_id: &str) -> Value {
    json!({
        "type": "text",
        "content": content,
        "textType": "reasoning",
        "thinkingCollapseState": "preview",
        "thinkingOpen": thinking_open,
        "thinkingId": thinking_id,
    })
}

fn create_text_block(content: &str) -> Value {
    json!({
        "type": "text",
        "content": content,
        "textType": "text",
    })
}

fn append_content_to_last(blocks: &mut [Value], text: &str) {
    if let Some(last) = blocks.last_mut() {
        let content = last.get("content").and_then(Value::as_str).unwrap_or("");
        let combined = format!("{content}{text}");
        set_field(last, "content", Value::String(combined));
    }
}

fn append_text_with_think_parsing(blocks: &[Value], text: &str) -> Vec<Value> {
    if text.is_empty() {
        return blocks.to_vec();
    }
    let mut next_blocks = blocks.to_vec();
    let last_block = next_blocks.last().cloned();
    let was_inside_thinking = is_open_thinking_block(last_block.as_ref());
    let mut text_to_parse = text.to_string();

    if was_inside_thinking
        && let Some(last) = last_block.as_ref()
        && block_type(last) == Some("text")
    {
        let last_content = last.get("content").and_then(Value::as_str).unwrap_or("");
        let partial_len = get_partial_tag_length(last_content);
        if partial_len > 0 {
            let partial = suffix_chars(last_content, partial_len);
            let potential_tag = format!("{partial}{text}");
            if potential_tag.starts_with(THINK_CLOSE_TAG) {
                let new_last_content = drop_suffix_chars(last_content, partial_len);
                text_to_parse = format!("{partial}{text}");
                if !new_last_content.is_empty()
                    && let Some(entry) = next_blocks.last_mut()
                {
                    set_field(entry, "content", Value::String(new_last_content));
                } else {
                    next_blocks.pop();
                }
            }
        }
    } else if !was_inside_thinking
        && let Some(last) = last_block.as_ref()
        && block_type(last) == Some("text")
        && last.get("textType").and_then(Value::as_str) == Some("text")
    {
        let last_content = last.get("content").and_then(Value::as_str).unwrap_or("");
        let seam = format!(
            "{}{}",
            suffix_chars(last_content, THINK_CLOSE_TAG.len() - 1),
            text
        );
        if seam.contains(THINK_OPEN_TAG) || seam.contains(THINK_CLOSE_TAG) {
            text_to_parse = format!("{last_content}{text}");
            next_blocks.pop();
        }
    }

    let current_last_block = next_blocks.last().cloned();
    let inside_thinking = is_open_thinking_block(current_last_block.as_ref());

    if inside_thinking
        && !text_to_parse.contains('<')
        && let Some(last) = current_last_block.as_ref()
        && block_type(last) == Some("text")
    {
        append_content_to_last(&mut next_blocks, &text_to_parse);
        return next_blocks;
    }

    if !inside_thinking && !text_to_parse.contains('<') {
        if let Some(last) = current_last_block.as_ref()
            && block_type(last) == Some("text")
            && last.get("textType").and_then(Value::as_str) == Some("text")
        {
            append_content_to_last(&mut next_blocks, &text_to_parse);
            return next_blocks;
        }
        next_blocks.push(create_text_block(&text_to_parse));
        return next_blocks;
    }

    let full_text = if inside_thinking {
        format!("{THINK_OPEN_TAG}{text_to_parse}")
    } else {
        text_to_parse.clone()
    };
    let segments = parse_think_tags(&full_text);
    let mut segment_start_idx = 0usize;

    if inside_thinking
        && !segments.is_empty()
        && segments[0].kind == ThinkSegmentType::Thinking
    {
        let first_segment = &segments[0];
        if let Some(last) = current_last_block.as_ref()
            && block_type(last) == Some("text")
        {
            let has_more_segments = segments.len() > 1;
            let thinking_open =
                !has_more_segments && !text_to_parse.contains(THINK_CLOSE_TAG);
            let existing = last.get("content").and_then(Value::as_str).unwrap_or("");
            if let Some(entry) = next_blocks.last_mut() {
                set_field(
                    entry,
                    "content",
                    Value::String(format!("{existing}{}", first_segment.content)),
                );
                set_field(entry, "thinkingOpen", Value::Bool(thinking_open));
            }
        }
        segment_start_idx = 1;
    } else if inside_thinking
        && text_to_parse.contains(THINK_CLOSE_TAG)
        && let Some(last) = current_last_block.as_ref()
        && block_type(last) == Some("text")
    {
        let has_content = last
            .get("content")
            .and_then(Value::as_str)
            .map(|content| !content.is_empty())
            .unwrap_or(false);
        if has_content {
            if let Some(entry) = next_blocks.last_mut() {
                set_field(entry, "thinkingOpen", Value::Bool(false));
            }
        } else {
            next_blocks.pop();
        }
    }

    for (index, segment) in segments.iter().enumerate().skip(segment_start_idx) {
        let is_last_segment = index == segments.len() - 1;
        if segment.kind == ThinkSegmentType::Thinking {
            let thinking_open =
                is_last_segment && !text_to_parse.ends_with(THINK_CLOSE_TAG);
            let thinking_id = generate_thinking_id();
            next_blocks.push(create_reasoning_block(
                &segment.content,
                thinking_open,
                &thinking_id,
            ));
        } else {
            let prev_block = next_blocks.last().cloned();
            if let Some(prev) = prev_block.as_ref()
                && block_type(prev) == Some("text")
                && prev.get("textType").and_then(Value::as_str) == Some("text")
                && prev.get("thinkingOpen").and_then(Value::as_bool) != Some(true)
            {
                append_content_to_last(&mut next_blocks, &segment.content);
            } else {
                next_blocks.push(create_text_block(&segment.content));
            }
        }
    }

    let last_segment = segments.last();
    if last_index(&full_text, THINK_OPEN_TAG) > last_index(&full_text, THINK_CLOSE_TAG)
        && last_segment.map(|segment| &segment.kind) != Some(&ThinkSegmentType::Thinking)
    {
        let thinking_id = generate_thinking_id();
        next_blocks.push(create_reasoning_block("", true, &thinking_id));
    }

    next_blocks
}

pub fn is_native_reasoning_block(block: Option<&Value>) -> bool {
    let Some(block) = block else {
        return false;
    };
    block_type(block) == Some("text")
        && block.get("textType").and_then(Value::as_str) == Some("reasoning")
        && block.get("thinkingOpen").is_none()
}

fn append_native_reasoning_to_blocks(blocks: &[Value], text: &str) -> Vec<Value> {
    if text.is_empty() {
        return blocks.to_vec();
    }
    let mut next_blocks = blocks.to_vec();
    let last_block = next_blocks.last().cloned();
    if is_native_reasoning_block(last_block.as_ref())
        && let Some(last) = last_block.as_ref()
        && block_type(last) == Some("text")
    {
        append_content_to_last(&mut next_blocks, text);
        return next_blocks;
    }
    let thinking_id = generate_thinking_id();
    let mut object = Map::new();
    object.insert("type".into(), json!("text"));
    object.insert("content".into(), json!(text));
    object.insert("textType".into(), json!("reasoning"));
    object.insert("thinkingCollapseState".into(), json!("preview"));
    object.insert("thinkingId".into(), json!(thinking_id));
    next_blocks.push(Value::Object(object));
    next_blocks
}

/// Marks the last native reasoning block as closed.
pub fn close_native_reasoning_block(blocks: &[Value]) -> Vec<Value> {
    let mut last_reasoning_index = None;
    for (index, block) in blocks.iter().enumerate().rev() {
        if is_native_reasoning_block(Some(block)) {
            last_reasoning_index = Some(index);
            break;
        }
    }
    let Some(index) = last_reasoning_index else {
        return blocks.to_vec();
    };
    if block_type(&blocks[index]) != Some("text") {
        return blocks.to_vec();
    }
    let mut next_blocks = blocks.to_vec();
    set_field(&mut next_blocks[index], "thinkingOpen", Value::Bool(false));
    next_blocks
}

/// Closes native reasoning blocks within a specific agent's blocks.
pub fn close_native_reasoning_in_agent(blocks: &[Value], agent_id: &str) -> Vec<Value> {
    update_blocks_recursively(blocks, agent_id, &mut |block| {
        if block_type(block) != Some("agent") {
            return block.clone();
        }
        let Some(children) = block.get("blocks").and_then(Value::as_array) else {
            return block.clone();
        };
        let closed = close_native_reasoning_block(children);
        if closed != *children {
            with_field(block.clone(), "blocks", Value::Array(closed))
        } else {
            block.clone()
        }
    })
}

pub fn append_text_to_root_stream(blocks: &[Value], delta_type: &str, text: &str) -> Vec<Value> {
    if text.is_empty() {
        return blocks.to_vec();
    }
    if delta_type == "reasoning" {
        return append_native_reasoning_to_blocks(blocks, text);
    }
    let blocks_with_closed_reasoning = close_native_reasoning_block(blocks);
    append_text_with_think_parsing(&blocks_with_closed_reasoning, text)
}

fn update_agent_text(
    blocks: &[Value],
    agent_id: &str,
    mode: &str,
    content: &str,
    text_type: &str,
) -> Vec<Value> {
    update_blocks_recursively(blocks, agent_id, &mut |block| {
        if block_type(block) != Some("agent") {
            return block.clone();
        }
        let agent_blocks = block_children(block);
        let text = content;
        if mode == "replace" {
            let mut updated_blocks = agent_blocks;
            let mut replaced = false;
            for entry in updated_blocks.iter_mut().rev() {
                if block_type(entry) == Some("text") {
                    let entry_content =
                        entry.get("content").and_then(Value::as_str).unwrap_or("");
                    let block_content =
                        block.get("content").and_then(Value::as_str).unwrap_or("");
                    if entry_content == text && block_content == text {
                        return block.clone();
                    }
                    set_field(entry, "content", Value::String(text.to_string()));
                    replaced = true;
                    break;
                }
            }
            if !replaced {
                updated_blocks.push(create_text_block(text));
            }
            let mut updated = with_field(
                block.clone(),
                "content",
                Value::String(text.to_string()),
            );
            set_field(&mut updated, "blocks", Value::Array(updated_blocks));
            return updated;
        }

        if text.is_empty() {
            return block.clone();
        }

        if text_type == "reasoning" {
            let updated_agent_blocks =
                append_native_reasoning_to_blocks(&agent_blocks, text);
            let updated_content = format!(
                "{}{}",
                block.get("content").and_then(Value::as_str).unwrap_or(""),
                text
            );
            let mut updated = with_field(
                block.clone(),
                "content",
                Value::String(updated_content),
            );
            set_field(
                &mut updated,
                "blocks",
                Value::Array(updated_agent_blocks),
            );
            return updated;
        }

        let blocks_with_closed_reasoning = close_native_reasoning_block(&agent_blocks);
        let updated_agent_blocks =
            append_text_with_think_parsing(&blocks_with_closed_reasoning, text);
        let updated_content = format!(
            "{}{}",
            block.get("content").and_then(Value::as_str).unwrap_or(""),
            text
        );
        let mut updated = with_field(
            block.clone(),
            "content",
            Value::String(updated_content),
        );
        set_field(
            &mut updated,
            "blocks",
            Value::Array(updated_agent_blocks),
        );
        updated
    })
}

pub fn append_text_to_agent_block(
    blocks: &[Value],
    agent_id: &str,
    text: &str,
    text_type: &str,
) -> Vec<Value> {
    update_agent_text(blocks, agent_id, "append", text, text_type)
}

pub fn append_tool_to_agent_block(
    blocks: &[Value],
    agent_id: &str,
    tool_block: &Value,
) -> Vec<Value> {
    update_blocks_recursively(blocks, agent_id, &mut |block| {
        if block_type(block) != Some("agent") {
            return block.clone();
        }
        let mut agent_blocks = close_native_reasoning_block(&block_children(block));
        agent_blocks.push(tool_block.clone());
        with_field(block.clone(), "blocks", Value::Array(agent_blocks))
    })
}

pub fn mark_agent_complete(blocks: &[Value], agent_id: &str) -> Vec<Value> {
    update_blocks_recursively(blocks, agent_id, &mut |block| {
        if block_type(block) != Some("agent") {
            return block.clone();
        }
        let closed = block
            .get("blocks")
            .and_then(Value::as_array)
            .map(|children| Value::Array(close_native_reasoning_block(children)));
        let mut updated = with_field(block.clone(), "status", json!("complete"));
        if let Some(closed) = closed {
            set_field(&mut updated, "blocks", closed);
        }
        updated
    })
}

/// Remove previews of calls still being written.
pub fn remove_tool_input_previews(blocks: &[Value], input_id: Option<&str>) -> Vec<Value> {
    let mut changed = false;
    let mut next = Vec::new();
    for block in blocks {
        if block_type(block) == Some("tool-input")
            && (input_id.is_none()
                || block.get("inputId").and_then(Value::as_str) == input_id)
        {
            changed = true;
            continue;
        }
        if block_type(block) == Some("agent")
            && let Some(children) = block.get("blocks").and_then(Value::as_array)
        {
            let inner = remove_tool_input_previews(children, input_id);
            if inner != *children {
                changed = true;
                next.push(with_field(block.clone(), "blocks", Value::Array(inner)));
                continue;
            }
        }
        next.push(block.clone());
    }
    if changed { next } else { blocks.to_vec() }
}

/// Mark running agent blocks as cancelled and close reasoning blocks.
pub fn mark_running_agents_as_cancelled(blocks: &[Value]) -> Vec<Value> {
    remove_tool_input_previews(blocks, None)
        .into_iter()
        .map(|block| {
            if block_type(&block) != Some("agent") {
                return block;
            }
            let mut updated_blocks = block
                .get("blocks")
                .and_then(Value::as_array)
                .map(|children| mark_running_agents_as_cancelled(children));
            if let Some(children) = updated_blocks.as_mut() {
                *children = close_native_reasoning_block(children);
            }
            if block.get("status").and_then(Value::as_str) == Some("running") {
                let mut updated =
                    with_field(block.clone(), "status", json!("cancelled"));
                if let Some(children) = updated_blocks {
                    set_field(
                        &mut updated,
                        "blocks",
                        Value::Array(children),
                    );
                }
                return updated;
            }
            if let Some(children) = updated_blocks
                && block.get("blocks").and_then(Value::as_array) != Some(&children)
            {
                return with_field(block, "blocks", Value::Array(children));
            }
            block
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_think_tags_across_deltas() {
        let blocks = append_text_to_root_stream(&[], "text", "hi ");
        let blocks = append_text_to_root_stream(&blocks, "text", "there");
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].get("content").and_then(Value::as_str),
            Some("hi there")
        );
    }

    #[test]
    fn agent_text_and_completion() {
        let agents = vec![json!({
            "type": "agent",
            "agentId": "a1",
            "blocks": [],
            "content": "",
            "status": "running"
        })];
        let updated = append_text_to_agent_block(&agents, "a1", "hello", "text");
        let completed = mark_agent_complete(&updated, "a1");
        assert_eq!(
            completed[0].get("status").and_then(Value::as_str),
            Some("complete")
        );
    }
}
