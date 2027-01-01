//! Message block helpers for chat transcripts.
//!
//! Port of `cli/src/utils/message-block-helpers.ts`, plus the tool output
//! formatting helpers from `cli/src/utils/codebuff-client.ts`.

use serde_json::{Map, Value, json};

use crate::terminal_safe_text::sanitize_terminal_output;

pub const HIDDEN_AGENT_IDS: [&str; 1] = ["context-pruner"];

pub const COLLAPSED_BY_DEFAULT_AGENT_IDS: [&str; 11] = [
    "file-picker",
    "code-reviewer-selector",
    "thinker-selector",
    "best-of-n-selector",
    "basher",
    "code-searcher",
    "directory-lister",
    "glob-matcher",
    "researcher-web",
    "researcher-docs",
    "fast-worker",
];

/// Check if an agent should be hidden from the transcript.
pub fn should_hide_agent(agent_id: &str) -> bool {
    HIDDEN_AGENT_IDS
        .iter()
        .any(|hidden| agent_id.contains(hidden))
}

pub fn should_collapse_by_default(agent_type: &str) -> bool {
    COLLAPSED_BY_DEFAULT_AGENT_IDS
        .iter()
        .any(|collapsed| agent_type.contains(collapsed))
}

pub fn should_collapse_for_parent(child_agent_type: &str, parent_agent_type: Option<&str>) -> bool {
    let Some(parent) = parent_agent_type else {
        return false;
    };
    if parent.contains("code-reviewer-multi-prompt") {
        return child_agent_type.contains("code-reviewer");
    }
    false
}

/// Get the base agent name from a scoped or versioned agent type.
pub fn get_agent_base_name(agent_type: &str) -> String {
    let segment = agent_type.rsplit('/').next().unwrap_or(agent_type);
    let name = segment.split('@').next().unwrap_or(segment);
    name.replace('_', "-")
}

/// Extract plan content from a buffer with `<PLAN>...</PLAN>` tags.
pub fn extract_plan_from_buffer(buffer: &str) -> Option<String> {
    let open = buffer.find("<PLAN>")?;
    let close = buffer.find("</PLAN>")?;
    if close > open {
        let start = open + "<PLAN>".len();
        return Some(buffer[start..close].trim().to_string());
    }
    None
}

pub fn scrub_plan_tags(text: &str) -> String {
    let closed = regex::Regex::new(r###"<PLAN>[\s\S]*?(?:</PLAN>|</cb_plan>)"###)
        .map(|regex| regex.replace_all(text, "").to_string())
        .unwrap_or_else(|_| text.to_string());
    match regex::Regex::new(r###"<PLAN>[\s\S]*$"###) {
        Ok(regex) => regex.replace_all(&closed, "").to_string(),
        Err(_) => closed,
    }
}

pub fn scrub_plan_tags_in_blocks(blocks: &[Value]) -> Vec<Value> {
    blocks
        .iter()
        .filter_map(|block| {
            if block.get("type").and_then(Value::as_str) != Some("text") {
                return Some(block.clone());
            }
            let content = block
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("");
            let new_content = scrub_plan_tags(content);
            let updated = with_field(block.clone(), "content", Value::String(new_content));
            let keep = updated
                .get("content")
                .and_then(Value::as_str)
                .map(|content| !content.trim().is_empty())
                .unwrap_or(false);
            keep.then_some(updated)
        })
        .collect()
}

pub fn insert_plan_block(blocks: &[Value], plan_content: &str) -> Vec<Value> {
    let mut cleaned = scrub_plan_tags_in_blocks(blocks);
    cleaned.push(json!({ "type": "plan", "content": plan_content }));
    cleaned
}

pub fn strip_hidden_agent_blocks(blocks: &[Value]) -> Vec<Value> {
    let mut changed = false;
    let mut result = Vec::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some("agent") {
            result.push(block.clone());
            continue;
        }
        let agent_type = block
            .get("agentType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if should_hide_agent(agent_type) {
            changed = true;
            continue;
        }
        if let Some(children) = block.get("blocks").and_then(Value::as_array) {
            let stripped = strip_hidden_agent_blocks(children);
            if stripped != *children {
                changed = true;
                let mut updated = block.clone();
                set_field(&mut updated, "blocks", Value::Array(stripped));
                result.push(updated);
                continue;
            }
        }
        result.push(block.clone());
    }
    if changed { result } else { blocks.to_vec() }
}

pub fn auto_collapse_blocks(blocks: &[Value]) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| {
            let block_type = block.get("type").and_then(Value::as_str);
            let user_opened = block
                .get("userOpened")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if block_type == Some("text") && block.get("thinkingId").is_some() {
                if user_opened {
                    return block.clone();
                }
                return with_field(
                    block.clone(),
                    "thinkingCollapseState",
                    Value::String("hidden".to_string()),
                );
            }
            if block_type == Some("agent") {
                let updated = if user_opened {
                    block.clone()
                } else {
                    with_field(block.clone(), "isCollapsed", Value::Bool(true))
                };
                if let Some(children) = updated.get("blocks").and_then(Value::as_array) {
                    let collapsed = auto_collapse_blocks(children);
                    return with_field(updated, "blocks", Value::Array(collapsed));
                }
                return updated;
            }
            if matches!(block_type, Some("tool" | "agent-list")) {
                if user_opened {
                    return block.clone();
                }
                return with_field(block.clone(), "isCollapsed", Value::Bool(true));
            }
            block.clone()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnAgentResultContent {
    pub content: String,
    pub has_error: bool,
}

fn extract_text_from_message_content(content: &Value) -> String {
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(items) => items
            .iter()
            .map(js_string)
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Extract displayable content from a spawn_agents result value.
pub fn extract_spawn_agent_result_content(result_value: &Value) -> SpawnAgentResultContent {
    if !is_truthy(result_value) {
        return SpawnAgentResultContent {
            content: String::new(),
            has_error: false,
        };
    }
    if let Some(text) = result_value.as_str() {
        return SpawnAgentResultContent {
            content: text.to_string(),
            has_error: false,
        };
    }
    let Some(obj) = result_value.as_object() else {
        return SpawnAgentResultContent {
            content: String::new(),
            has_error: false,
        };
    };
    if obj.is_empty() {
        return SpawnAgentResultContent {
            content: String::new(),
            has_error: false,
        };
    }
    if let Some(error_message) = obj.get("errorMessage").filter(|value| is_truthy(value)) {
        return SpawnAgentResultContent {
            content: js_string(error_message),
            has_error: true,
        };
    }
    if let Some(value) = obj.get("value")
        && let Some(error_message) = value
            .get("errorMessage")
            .filter(|value| is_truthy(value))
    {
        return SpawnAgentResultContent {
            content: js_string(error_message),
            has_error: true,
        };
    }
    if matches!(
        obj.get("type").and_then(Value::as_str),
        Some("lastMessage" | "allMessages")
    ) && let Some(messages) = obj.get("value").and_then(Value::as_array)
    {
        let text_content = messages
            .iter()
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .map(|message| {
                extract_text_from_message_content(
                    message.get("content").unwrap_or(&Value::Null),
                )
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return SpawnAgentResultContent {
            content: text_content,
            has_error: false,
        };
    }
    if obj.get("type").and_then(Value::as_str) == Some("structuredOutput") {
        let value = obj.get("value").cloned().unwrap_or(Value::Null);
        if let Some(value_obj) = value.as_object() {
            if let Some(message) = value_obj.get("message").and_then(Value::as_str) {
                return SpawnAgentResultContent {
                    content: message.to_string(),
                    has_error: false,
                };
            }
            if let Some(data_obj) = value_obj.get("data").and_then(Value::as_object)
                && let Some(message) = data_obj.get("message").and_then(Value::as_str)
            {
                return SpawnAgentResultContent {
                    content: message.to_string(),
                    has_error: false,
                };
            }
        }
        let parts = vec![json!({ "type": "json", "value": value })];
        return SpawnAgentResultContent {
            content: format_tool_output_parts(&parts),
            has_error: false,
        };
    }
    if let Some(text) = obj.get("value").and_then(Value::as_str) {
        return SpawnAgentResultContent {
            content: text.to_string(),
            has_error: false,
        };
    }
    if let Some(message) = obj.get("message").filter(|value| is_truthy(value)) {
        return SpawnAgentResultContent {
            content: js_string(message),
            has_error: false,
        };
    }
    if let Some(value) = obj.get("value")
        && let Some(message) = value.get("message").filter(|value| is_truthy(value))
    {
        return SpawnAgentResultContent {
            content: js_string(message),
            has_error: false,
        };
    }
    let parts = vec![json!({ "type": "json", "value": result_value })];
    SpawnAgentResultContent {
        content: format_tool_output_parts(&parts),
        has_error: false,
    }
}

pub fn append_interruption_notice(blocks: &[Value]) -> Vec<Value> {
    if let Some(last) = blocks.last()
        && last.get("type").and_then(Value::as_str) == Some("text")
    {
        let content = last.get("content").and_then(Value::as_str).unwrap_or("");
        let mut updated = last.clone();
        set_field(
            &mut updated,
            "content",
            Value::String(format!("{content}\n\n[response interrupted]")),
        );
        let mut result = blocks[..blocks.len() - 1].to_vec();
        result.push(updated);
        return result;
    }
    let mut result = blocks.to_vec();
    result.push(json!({ "type": "text", "content": "[response interrupted]" }));
    result
}

pub fn find_agent_type_by_id(blocks: &[Value], agent_id: &str) -> Option<String> {
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("agent") {
            if block.get("agentId").and_then(Value::as_str) == Some(agent_id) {
                return block
                    .get("agentType")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            if let Some(children) = block.get("blocks").and_then(Value::as_array)
                && let Some(found) = find_agent_type_by_id(children, agent_id)
            {
                return Some(found);
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct CreateAgentBlockOptions {
    pub agent_id: String,
    pub agent_type: String,
    pub prompt: Option<String>,
    pub params: Option<Value>,
    pub spawn_tool_call_id: Option<String>,
    pub spawn_index: Option<i64>,
    pub parent_agent_type: Option<String>,
}

pub fn create_agent_block(options: &CreateAgentBlockOptions) -> Value {
    let agent_type = options.agent_type.clone();
    let should_collapse = should_collapse_by_default(&agent_type)
        || should_collapse_for_parent(&agent_type, options.parent_agent_type.as_deref());
    let mut object = Map::new();
    object.insert("type".into(), json!("agent"));
    object.insert("agentId".into(), json!(options.agent_id));
    object.insert(
        "agentName".into(),
        json!(if agent_type.is_empty() {
            "Agent"
        } else {
            &agent_type
        }),
    );
    object.insert(
        "agentType".into(),
        json!(if agent_type.is_empty() {
            "unknown"
        } else {
            &agent_type
        }),
    );
    object.insert("content".into(), json!(""));
    object.insert("status".into(), json!("running"));
    object.insert("blocks".into(), json!([]));
    object.insert(
        "initialPrompt".into(),
        json!(options.prompt.clone().unwrap_or_default()),
    );
    if let Some(params) = &options.params {
        object.insert("params".into(), params.clone());
    }
    if let Some(spawn_tool_call_id) = &options.spawn_tool_call_id
        && !spawn_tool_call_id.is_empty()
    {
        object.insert("spawnToolCallId".into(), json!(spawn_tool_call_id));
    }
    if let Some(spawn_index) = options.spawn_index {
        object.insert("spawnIndex".into(), json!(spawn_index));
    }
    if should_collapse {
        object.insert("isCollapsed".into(), json!(true));
    }
    Value::Object(object)
}

pub fn set_field(block: &mut Value, key: &str, value: Value) {
    if let Some(object) = block.as_object_mut() {
        object.insert(key.to_string(), value);
    }
}

pub fn with_field(mut block: Value, key: &str, value: Value) -> Value {
    set_field(&mut block, key, value);
    block
}

pub fn update_blocks_recursively(
    blocks: &[Value],
    target_agent_id: &str,
    update_fn: &mut dyn FnMut(&Value) -> Value,
) -> Vec<Value> {
    let mut found_target = false;
    let result: Vec<Value> = blocks
        .iter()
        .map(|block| {
            let block_type = block.get("type").and_then(Value::as_str);
            if block_type == Some("agent")
                && block.get("agentId").and_then(Value::as_str) == Some(target_agent_id)
            {
                found_target = true;
                return update_fn(block);
            }
            if block_type == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
            {
                let updated = update_blocks_recursively(
                    children,
                    target_agent_id,
                    &mut *update_fn,
                );
                if updated.as_slice() != children.as_slice() {
                    found_target = true;
                    return with_field(block.clone(), "blocks", Value::Array(updated));
                }
            }
            block.clone()
        })
        .collect();
    if found_target { result } else { blocks.to_vec() }
}

pub fn nest_block_under_parent(
    blocks: &[Value],
    parent_agent_id: &str,
    block_to_nest: &Value,
) -> (Vec<Value>, bool) {
    let mut parent_found = false;
    let updated_blocks = update_blocks_recursively(blocks, parent_agent_id, &mut |parent| {
        if parent.get("type").and_then(Value::as_str) != Some("agent") {
            return parent.clone();
        }
        parent_found = true;
        let mut children = parent
            .get("blocks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        children.push(block_to_nest.clone());
        with_field(parent.clone(), "blocks", Value::Array(children))
    });
    (updated_blocks, parent_found)
}

fn find_block_in_children(blocks: &[Value], target_id: &str) -> bool {
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("agent") {
            if block.get("agentId").and_then(Value::as_str) == Some(target_id) {
                return true;
            }
            if let Some(children) = block.get("blocks").and_then(Value::as_array)
                && find_block_in_children(children, target_id)
            {
                return true;
            }
        }
    }
    false
}

fn check_block_is_under_parent(
    blocks: &[Value],
    target_agent_id: &str,
    parent_agent_id: &str,
) -> bool {
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("agent") {
            if block.get("agentId").and_then(Value::as_str) == Some(parent_agent_id) {
                let children = block
                    .get("blocks")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                return find_block_in_children(children, target_agent_id);
            }
            if let Some(children) = block.get("blocks").and_then(Value::as_array)
                && check_block_is_under_parent(children, target_agent_id, parent_agent_id)
            {
                return true;
            }
        }
    }
    false
}

pub fn extract_block_by_id(
    blocks: &[Value],
    target_agent_id: &str,
) -> (Vec<Value>, Option<Value>) {
    fn extract_recursively(
        blocks: &[Value],
        target_agent_id: &str,
        extracted: &mut Option<Value>,
    ) -> Vec<Value> {
        let mut result = Vec::new();
        for block in blocks {
            let block_type = block.get("type").and_then(Value::as_str);
            if block_type == Some("agent")
                && block.get("agentId").and_then(Value::as_str) == Some(target_agent_id)
            {
                *extracted = Some(block.clone());
                continue;
            }
            if block_type == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
            {
                let remaining = extract_recursively(children, target_agent_id, extracted);
                result.push(with_field(block.clone(), "blocks", Value::Array(remaining)));
                continue;
            }
            result.push(block.clone());
        }
        result
    }
    let mut extracted_block = None;
    let remaining_blocks = extract_recursively(blocks, target_agent_id, &mut extracted_block);
    (remaining_blocks, extracted_block)
}

pub fn move_spawn_agent_block(
    blocks: &[Value],
    temp_id: &str,
    real_id: &str,
    parent_id: Option<&str>,
    params: Option<&Value>,
    prompt: Option<&str>,
    real_agent_type: Option<&str>,
) -> Vec<Value> {
    let update_agent_block = |block: &Value| -> Value {
        if block.get("type").and_then(Value::as_str) != Some("agent") {
            return block.clone();
        }
        let mut updated = with_field(
            block.clone(),
            "agentId",
            Value::String(real_id.to_string()),
        );
        if let Some(params) = params {
            set_field(&mut updated, "params", params.clone());
        }
        if let Some(prompt) = prompt
            && block.get("initialPrompt").and_then(Value::as_str) == Some("")
        {
            set_field(&mut updated, "initialPrompt", json!(prompt));
        }
        if let Some(real_agent_type) = real_agent_type {
            set_field(&mut updated, "agentType", json!(real_agent_type));
            set_field(&mut updated, "agentName", json!(real_agent_type));
        }
        updated
    };

    if let Some(parent_id) = parent_id {
        if check_block_is_under_parent(blocks, temp_id, parent_id) {
            return update_blocks_recursively(blocks, temp_id, &mut |block| {
                update_agent_block(block)
            });
        }
        let (remaining_blocks, extracted_block) = extract_block_by_id(blocks, temp_id);
        if let Some(extracted) = extracted_block
            && extracted.get("type").and_then(Value::as_str) == Some("agent")
        {
            let block_to_move = update_agent_block(&extracted);
            let (nested_blocks, parent_found) =
                nest_block_under_parent(&remaining_blocks, parent_id, &block_to_move);
            if parent_found {
                return nested_blocks;
            }
            return update_blocks_recursively(blocks, temp_id, &mut |block| {
                update_agent_block(block)
            });
        }
    }

    update_blocks_recursively(blocks, temp_id, &mut |block| update_agent_block(block))
}

#[derive(Debug, Clone)]
pub struct TransformAskUserOptions {
    pub tool_call_id: String,
    pub result_value: Value,
}

pub fn transform_ask_user_blocks(
    blocks: &[Value],
    options: &TransformAskUserOptions,
) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| {
            let block_type = block.get("type").and_then(Value::as_str);
            if block_type == Some("tool")
                && block.get("toolCallId").and_then(Value::as_str)
                    == Some(options.tool_call_id.as_str())
                && block.get("toolName").and_then(Value::as_str) == Some("ask_user")
            {
                let skipped = options
                    .result_value
                    .get("skipped")
                    .filter(|value| is_truthy(value))
                    .cloned();
                let answers = options
                    .result_value
                    .get("answers")
                    .filter(|value| is_truthy(value))
                    .cloned();
                if answers.is_none() && skipped.is_none() {
                    return block.clone();
                }
                let questions = block
                    .get("input")
                    .and_then(|input| input.get("questions"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let mut object = Map::new();
                object.insert("type".into(), json!("ask-user"));
                object.insert("toolCallId".into(), json!(options.tool_call_id));
                object.insert("questions".into(), questions);
                if let Some(answers) = answers {
                    object.insert("answers".into(), answers);
                }
                if let Some(skipped) = skipped {
                    object.insert("skipped".into(), skipped);
                }
                return Value::Object(object);
            }
            if block_type == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
            {
                let updated = transform_ask_user_blocks(children, options);
                if updated != *children {
                    return with_field(block.clone(), "blocks", Value::Array(updated));
                }
            }
            block.clone()
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct UpdateToolBlockOptions {
    pub tool_call_id: String,
    pub tool_output: Vec<Value>,
}

pub fn update_tool_block_with_output(
    blocks: &[Value],
    options: &UpdateToolBlockOptions,
) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| {
            let block_type = block.get("type").and_then(Value::as_str);
            if block_type == Some("tool")
                && block.get("toolCallId").and_then(Value::as_str)
                    == Some(options.tool_call_id.as_str())
            {
                if block.get("toolName").and_then(Value::as_str)
                    != Some("run_terminal_command")
                {
                    let output =
                        sanitize_terminal_output(&format_tool_output_parts(&options.tool_output));
                    return with_field(block.clone(), "output", Value::String(output));
                }
                let parsed = options
                    .tool_output
                    .first()
                    .and_then(|part| part.get("value"));
                let stdout = parsed
                    .and_then(|value| value.get("stdout"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let stderr = parsed
                    .and_then(|value| value.get("stderr"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let output = if !stdout.is_empty() || !stderr.is_empty() {
                    format!("{stdout}{stderr}")
                } else {
                    format_tool_output_parts(&options.tool_output)
                };
                let output = sanitize_terminal_output(&output);
                return with_field(block.clone(), "output", Value::String(output));
            }
            if block_type == Some("agent")
                && let Some(children) = block.get("blocks").and_then(Value::as_array)
            {
                let updated = update_tool_block_with_output(children, options);
                if updated != *children {
                    return with_field(block.clone(), "blocks", Value::Array(updated));
                }
            }
            block.clone()
        })
        .collect()
}

/// YAML-style formatter used for tool output display.
pub fn to_yaml(obj: &Value, indent: usize) -> String {
    let spaces = "  ".repeat(indent);
    match obj {
        Value::Null => "null".to_string(),
        Value::String(text) => {
            if text.contains('\n') {
                let inner_indent = "  ".repeat(indent + 1);
                let lines = text
                    .split('\n')
                    .map(|line| format!("{inner_indent}{line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("|\n{lines}")
            } else if text.contains(':') || text.contains('#') {
                format!("\"{text}\"")
            } else {
                text.clone()
            }
        }
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(items) => {
            if items.is_empty() {
                return "[]".to_string();
            }
            let rendered = items
                .iter()
                .map(|item| {
                    format!("{spaces}- {}", to_yaml(item, indent + 1).trim_start())
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n{rendered}")
        }
        Value::Object(map) => {
            if map.is_empty() {
                return "{}".to_string();
            }
            map.iter()
                .map(|(key, value)| {
                    let yaml_value = to_yaml(value, indent + 1);
                    if let Value::Object(child) = value
                        && !child.is_empty()
                    {
                        return format!("{spaces}{key}:\n{yaml_value}");
                    }
                    format!("{spaces}{key}: {yaml_value}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

/// Format a tool output part list for display.
pub fn format_tool_output_parts(output: &[Value]) -> String {
    output
        .iter()
        .map(|item| {
            if !is_truthy(item) {
                return String::new();
            }
            let item_type = item.get("type").and_then(Value::as_str);
            if item_type == Some("json") {
                let value = item.get("value").cloned().unwrap_or(Value::Null);
                if let Some(object) = value.as_object()
                    && let Some(error_message) = object.get("errorMessage")
                {
                    return js_string(error_message);
                }
                return to_yaml(&value, 0);
            }
            if item_type == Some("text") {
                return item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
            js_string(item)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Format any tool output value for display.
pub fn format_tool_output(output: &Value) -> String {
    if !is_truthy(output) {
        return String::new();
    }
    if let Some(items) = output.as_array() {
        return format_tool_output_parts(items);
    }
    if let Some(text) = output.as_str() {
        return text.to_string();
    }
    to_yaml(output, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_plans_and_collapse_rules() {
        assert_eq!(get_agent_base_name("codebuff/file-picker@0.0.2"), "file-picker");
        assert_eq!(get_agent_base_name("file_picker"), "file-picker");
        assert_eq!(extract_plan_from_buffer("x <PLAN> do it </PLAN> y").as_deref(), Some("do it"));
        assert_eq!(scrub_plan_tags("a<PLAN>b</PLAN>c"), "ac");
        assert!(should_hide_agent("codebuff/context-pruner@1.0.0"));
        assert!(should_collapse_for_parent("code-reviewer", Some("code-reviewer-multi-prompt")));
    }

    #[test]
    fn formats_tool_output_and_agent_results() {
        let parts = vec![json!({ "type": "text", "text": "hello" })];
        assert_eq!(format_tool_output_parts(&parts), "hello");
        let value = json!({ "type": "structuredOutput", "value": { "message": "done" } });
        let result = extract_spawn_agent_result_content(&value);
        assert_eq!(result.content, "done");
        assert!(!result.has_error);
    }
}
