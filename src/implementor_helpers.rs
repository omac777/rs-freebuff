//! Implementor agent helpers, edit tool diff extraction, and multi-prompt
//! progress helpers.
//!
//! Port of `cli/src/utils/implementor-helpers.ts`.

use std::collections::HashMap;

use serde_json::Value;

pub const IMPLEMENTOR_AGENT_IDS: [&str; 4] = [
    "editor-implementor",
    "editor-implementor-opus",
    "editor-implementor-gemini",
    "editor-implementor-gpt-5",
];

const ALL_EDIT_TOOL_NAMES: [&str; 4] = [
    "str_replace",
    "write_file",
    "propose_str_replace",
    "propose_write_file",
];

const SUCCESSFUL_EDIT_MESSAGES: [&str; 9] = [
    "String replace applied successfully",
    "Created file successfully",
    "Created new file",
    "Overwrote file successfully",
    "Wrote file successfully",
    "Updated file",
    "Proposed new file",
    "Proposed changes",
    "Proposed string replacement",
];

fn is_proposed_tool_name(tool_name: Option<&str>) -> bool {
    tool_name.is_some_and(|name| name.starts_with("propose_"))
}

fn get_base_tool_name(tool_name: Option<&str>) -> String {
    let name = tool_name.unwrap_or("");
    if is_proposed_tool_name(tool_name) {
        name.strip_prefix("propose_").unwrap_or(name).to_string()
    } else {
        name.to_string()
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn has_proposed_tools(blocks: Option<&[Value]>) -> bool {
    let Some(blocks) = blocks else {
        return false;
    };
    blocks.iter().any(|block| {
        block.get("type").and_then(Value::as_str) == Some("tool")
            && is_proposed_tool_name(block.get("toolName").and_then(Value::as_str))
    })
}

fn block_type(block: &Value) -> Option<&str> {
    block.get("type").and_then(Value::as_str)
}

fn agent_type(block: &Value) -> &str {
    block.get("agentType").and_then(Value::as_str).unwrap_or("")
}

/// Check if an agent block is an implementor agent.
pub fn is_implementor_agent(agent_block: &Value) -> bool {
    let blocks = agent_block.get("blocks").and_then(Value::as_array);
    if has_proposed_tools(blocks.map(Vec::as_slice)) {
        return true;
    }
    let agent_type = agent_type(agent_block);
    IMPLEMENTOR_AGENT_IDS
        .iter()
        .any(|id| agent_type.contains(id))
}

/// Get the display name for an implementor agent.
pub fn get_implementor_display_name(agent_type: &str, index: Option<usize>) -> String {
    let display_names = [
        ("editor-implementor-opus", "Opus"),
        ("editor-implementor-gemini", "Gemini"),
        ("editor-implementor-gpt-5", "GPT-5"),
        ("editor-implementor", "Sonnet"),
    ];
    let base_name = display_names
        .iter()
        .find(|(id, _)| agent_type.contains(id))
        .map(|(_, name)| *name)
        .unwrap_or("Implementor");
    match index {
        Some(index) => format!("{base_name} #{}", index + 1),
        None => base_name.to_string(),
    }
}

/// Get the 0-based index among same-type implementor siblings.
pub fn get_implementor_index(current_agent: &Value, sibling_blocks: &[Value]) -> Option<i64> {
    if !is_implementor_agent(current_agent) {
        return None;
    }
    let current_type = agent_type(current_agent);
    let siblings: Vec<&Value> = sibling_blocks
        .iter()
        .filter(|block| {
            block_type(block) == Some("agent")
                && is_implementor_agent(block)
                && agent_type(block) == current_type
        })
        .collect();
    if siblings.len() <= 1 {
        return None;
    }
    let current_id = current_agent.get("agentId").and_then(Value::as_str);
    let position = siblings
        .iter()
        .position(|block| block.get("agentId").and_then(Value::as_str) == current_id)
        .map(|index| index as i64)
        .unwrap_or(-1);
    Some(position)
}

fn group_consecutive<F>(blocks: &[Value], start_index: usize, predicate: F) -> (Vec<Value>, usize)
where
    F: Fn(&Value) -> bool,
{
    let mut group = Vec::new();
    let mut index = start_index;
    while index < blocks.len() {
        let block = &blocks[index];
        if !predicate(block) {
            break;
        }
        group.push(block.clone());
        index += 1;
    }
    (group, index)
}

pub fn group_consecutive_implementors(
    blocks: &[Value],
    start_index: usize,
) -> (Vec<Value>, usize) {
    group_consecutive(blocks, start_index, |block| {
        block_type(block) == Some("agent") && is_implementor_agent(block)
    })
}

pub fn group_consecutive_non_implementor_agents(
    blocks: &[Value],
    start_index: usize,
) -> (Vec<Value>, usize) {
    group_consecutive(blocks, start_index, |block| {
        block_type(block) == Some("agent") && !is_implementor_agent(block)
    })
}

pub fn group_consecutive_tool_blocks(
    blocks: &[Value],
    start_index: usize,
) -> (Vec<Value>, usize) {
    group_consecutive(blocks, start_index, |block| block_type(block) == Some("tool"))
}

/// Extract a value for a key from key/value tool output.
pub fn extract_value_for_key(output: &str, key: &str) -> Option<String> {
    if output.is_empty() {
        return None;
    }
    let lines: Vec<&str> = output.split('\n').collect();
    let regex = regex::Regex::new(r###"^\s*([A-Za-z0-9_]+):\s*(.*)$"###).ok()?;
    for (index, line) in lines.iter().enumerate() {
        let Some(captures) = regex.captures(line) else {
            continue;
        };
        if captures.get(1).map(|m| m.as_str()) != Some(key) {
            continue;
        }
        let rest = captures.get(2).map(|m| m.as_str()).unwrap_or("");
        if rest.trim().starts_with('|') {
            let base_indent = lines
                .get(index + 1)
                .map(|line| line.chars().take_while(|ch| ch.is_whitespace()).count())
                .unwrap_or(0);
            let mut acc: Vec<String> = Vec::new();
            for line in lines.iter().skip(index + 1) {
                if line.trim().is_empty() {
                    acc.push(String::new());
                    continue;
                }
                let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
                if indent < base_indent {
                    break;
                }
                acc.push(line.chars().skip(base_indent).collect());
            }
            return Some(acc.join("\n"));
        }
        let mut value = rest.trim().to_string();
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = value[1..value.len() - 1].to_string();
        }
        return Some(value);
    }
    None
}

/// Extract the file path from an edit tool block.
pub fn extract_file_path(tool_block: &Value) -> Option<String> {
    let output_str = tool_block
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(file) = extract_value_for_key(output_str, "file").filter(|value| !value.is_empty()) {
        return Some(file);
    }
    let input = tool_block.get("input").and_then(Value::as_object);
    if let Some(path) = input
        .and_then(|input| input.get("path"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        return Some(path.to_string());
    }
    input
        .and_then(|input| input.get("file_path"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn has_error_message(value: &serde_json::Map<String, Value>) -> bool {
    let direct = value
        .get("errorMessage")
        .map(is_truthy)
        .unwrap_or(false);
    if direct {
        return true;
    }
    value
        .get("value")
        .and_then(Value::as_object)
        .and_then(|nested| nested.get("errorMessage"))
        .map(is_truthy)
        .unwrap_or(false)
}

fn is_successful_edit_message(message: &str) -> bool {
    message.split('\n').any(|line| {
        let trimmed = line.trim();
        SUCCESSFUL_EDIT_MESSAGES
            .iter()
            .any(|success| trimmed.starts_with(success))
    })
}

fn is_successful_message_value(message: Option<&Value>) -> bool {
    message
        .and_then(Value::as_str)
        .map(is_successful_edit_message)
        .unwrap_or(false)
}

fn is_error_output(output: &str) -> bool {
    let trimmed = output.trim();
    trimmed.starts_with("Error:") || trimmed.starts_with("Failed ")
}

fn has_failed_edit_output(
    output_str: &str,
    message: Option<&str>,
    diff_from_output: Option<&str>,
) -> bool {
    let trimmed = output_str.trim();
    if trimmed.is_empty() {
        return false;
    }
    let has_error_key = extract_value_for_key(output_str, "errorMessage")
        .map(|value| !value.is_empty())
        .unwrap_or(false);
    if has_error_key || is_error_output(output_str) {
        return true;
    }
    if diff_from_output.is_some_and(|diff| !diff.is_empty())
        || message.map(is_successful_edit_message).unwrap_or(false)
    {
        return false;
    }
    !is_successful_edit_message(trimmed)
}

fn is_failed_edit_tool_block(tool_block: &Value) -> bool {
    let output_raw = tool_block.get("outputRaw");
    if let Some(items) = output_raw.and_then(Value::as_array)
        && let Some(value) = items.first().and_then(|item| item.get("value"))
        && let Some(object) = value.as_object()
        && has_error_message(object)
    {
        return true;
    }
    if let Some(object) = output_raw.and_then(Value::as_object)
        && has_error_message(object)
    {
        return true;
    }
    let output_str = tool_block
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = extract_value_for_key(output_str, "message");
    let diff_from_output = extract_value_for_key(output_str, "unifiedDiff")
        .filter(|value| !value.is_empty())
        .or_else(|| extract_value_for_key(output_str, "patch").filter(|value| !value.is_empty()));
    has_failed_edit_output(output_str, message.as_deref(), diff_from_output.as_deref())
}

fn construct_diff_from_replacements(replacements: &[Value]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for replacement in replacements {
        let old_string = replacement
            .get("oldString")
            .and_then(Value::as_str)
            .or_else(|| replacement.get("old").and_then(Value::as_str))
            .unwrap_or("");
        let new_string = replacement
            .get("newString")
            .and_then(Value::as_str)
            .or_else(|| replacement.get("new").and_then(Value::as_str))
            .unwrap_or("");
        for line in old_string.split('\n') {
            lines.push(format!("- {line}"));
        }
        for line in new_string.split('\n') {
            lines.push(format!("+ {line}"));
        }
        if replacements.len() > 1 {
            lines.push(String::new());
        }
    }
    lines.join("\n")
}

fn construct_diff_from_write_file(content: &str) -> String {
    content
        .split('\n')
        .map(|line| format!("+ {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Extract a unified diff from tool output or input, or build one.
pub fn extract_diff(tool_block: &Value) -> Option<String> {
    let mut has_successful_output = false;
    let output_raw = tool_block.get("outputRaw");
    if let Some(items) = output_raw.and_then(Value::as_array)
        && let Some(value) = items.first().and_then(|item| item.get("value"))
        && value.is_object()
        && let Some(object) = value.as_object()
    {
        if has_error_message(object) {
            return None;
        }
        if is_successful_message_value(object.get("message")) {
            has_successful_output = true;
        }
        if let Some(diff) = object
            .get("unifiedDiff")
            .filter(|value| is_truthy(value))
            .and_then(Value::as_str)
        {
            return Some(diff.to_string());
        }
        if let Some(patch) = object
            .get("patch")
            .filter(|value| is_truthy(value))
            .and_then(Value::as_str)
        {
            return Some(patch.to_string());
        }
    }
    if let Some(object) = output_raw.and_then(Value::as_object) {
        if has_error_message(object) {
            return None;
        }
        if is_successful_message_value(object.get("message")) {
            has_successful_output = true;
        }
        if let Some(diff) = object
            .get("unifiedDiff")
            .filter(|value| is_truthy(value))
            .and_then(Value::as_str)
        {
            return Some(diff.to_string());
        }
        if let Some(patch) = object
            .get("patch")
            .filter(|value| is_truthy(value))
            .and_then(Value::as_str)
        {
            return Some(patch.to_string());
        }
    }

    let output_str = tool_block
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = extract_value_for_key(output_str, "message");
    let diff_from_output = extract_value_for_key(output_str, "unifiedDiff")
        .filter(|value| !value.is_empty())
        .or_else(|| extract_value_for_key(output_str, "patch").filter(|value| !value.is_empty()));

    if has_failed_edit_output(output_str, message.as_deref(), diff_from_output.as_deref()) {
        return None;
    }
    if message
        .as_deref()
        .map(is_successful_edit_message)
        .unwrap_or(false)
    {
        has_successful_output = true;
    }
    if let Some(diff) = diff_from_output
        && !diff.is_empty()
    {
        return Some(diff);
    }

    let tool_name = tool_block.get("toolName").and_then(Value::as_str);
    let can_use_input_fallback =
        is_proposed_tool_name(tool_name) || output_str.is_empty() || has_successful_output;
    if !can_use_input_fallback {
        return None;
    }

    let input = tool_block.get("input").and_then(Value::as_object);
    let base_tool_name = get_base_tool_name(tool_name);
    if base_tool_name == "str_replace"
        && let Some(replacements) = input
            .and_then(|input| input.get("replacements"))
            .and_then(Value::as_array)
        && !replacements.is_empty()
    {
        return Some(construct_diff_from_replacements(replacements));
    }
    if base_tool_name == "write_file"
        && let Some(content) = input
            .and_then(|input| input.get("content"))
            .and_then(Value::as_str)
    {
        return Some(construct_diff_from_write_file(content));
    }
    if let Some(content) = input
        .and_then(|input| input.get("content"))
        .and_then(Value::as_str)
    {
        return Some(content.to_string());
    }
    None
}

/// Check if a tool is a create-file operation.
pub fn is_create_file(tool_block: &Value) -> bool {
    let output_str = tool_block
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = extract_value_for_key(output_str, "message").unwrap_or_default();
    message.starts_with("Created file successfully")
        || message.starts_with("Created new file")
        || message.starts_with("Proposed new file")
}

fn has_tool_result_output(tool_block: &Value) -> bool {
    let output_str = tool_block
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("");
    !output_str.is_empty() || tool_block.get("outputRaw").is_some()
}

/// Decide whether the direct edit tool renderer should show a diff preview.
pub fn should_show_edit_diff(tool_block: &Value) -> bool {
    if extract_diff(tool_block).is_none() || is_create_file(tool_block) {
        return false;
    }
    let tool_name = tool_block.get("toolName").and_then(Value::as_str);
    is_proposed_tool_name(tool_name) || has_tool_result_output(tool_block)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineItem {
    pub item_type: String,
    pub content: String,
    pub diff: Option<String>,
    pub is_create: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub lines_added: i64,
    pub lines_removed: i64,
    pub hunks: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStats {
    pub path: String,
    pub change_type: String,
    pub stats: DiffStats,
}

/// Parse diff text and extract statistics.
pub fn parse_diff_stats(diff: Option<&str>) -> DiffStats {
    let Some(diff) = diff else {
        return DiffStats::default();
    };
    if diff.is_empty() {
        return DiffStats::default();
    }
    let mut stats = DiffStats::default();
    for line in diff.split('\n') {
        if line.starts_with("@@") {
            stats.hunks += 1;
        } else if line.starts_with('+') && !line.starts_with("+++") {
            stats.lines_added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            stats.lines_removed += 1;
        }
    }
    if stats.hunks == 0 && (stats.lines_added > 0 || stats.lines_removed > 0) {
        stats.hunks = 1;
    }
    stats
}

/// Determine file change type based on tool and output.
pub fn get_file_change_type(tool_block: &Value) -> &'static str {
    let base_tool_name =
        get_base_tool_name(tool_block.get("toolName").and_then(Value::as_str));
    if base_tool_name == "write_file" {
        return if is_create_file(tool_block) { "A" } else { "M" };
    }
    "M"
}

/// Aggregate file stats from all edit blocks.
pub fn get_file_stats_from_blocks(blocks: Option<&[Value]>) -> Vec<FileStats> {
    let Some(blocks) = blocks else {
        return Vec::new();
    };
    let mut file_list: Vec<FileStats> = Vec::new();
    let mut index_by_path: HashMap<String, usize> = HashMap::new();
    for block in blocks {
        if block_type(block) != Some("tool") {
            continue;
        }
        let tool_name = block.get("toolName").and_then(Value::as_str).unwrap_or("");
        if !ALL_EDIT_TOOL_NAMES.contains(&tool_name) {
            continue;
        }
        if is_failed_edit_tool_block(block) {
            continue;
        }
        let Some(file_path) = extract_file_path(block) else {
            continue;
        };
        let diff = extract_diff(block);
        let stats = parse_diff_stats(diff.as_deref());
        let change_type = get_file_change_type(block).to_string();
        if let Some(existing_index) = index_by_path.get(&file_path).copied() {
            let existing = &mut file_list[existing_index];
            existing.stats.lines_added += stats.lines_added;
            existing.stats.lines_removed += stats.lines_removed;
            existing.stats.hunks += stats.hunks;
        } else {
            index_by_path.insert(file_path.clone(), file_list.len());
            file_list.push(FileStats {
                path: file_path,
                change_type,
                stats,
            });
        }
    }
    file_list
}

/// Build an activity timeline from agent blocks.
pub fn build_activity_timeline(blocks: Option<&[Value]>) -> Vec<TimelineItem> {
    let Some(blocks) = blocks else {
        return Vec::new();
    };
    let mut timeline = Vec::new();
    for block in blocks {
        if block_type(block) == Some("text")
            && block.get("textType").and_then(Value::as_str) != Some("reasoning")
        {
            let content = block
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !content.is_empty() {
                timeline.push(TimelineItem {
                    item_type: "commentary".to_string(),
                    content: content.to_string(),
                    diff: None,
                    is_create: false,
                });
            }
        } else if block_type(block) == Some("tool") {
            let tool_name = block.get("toolName").and_then(Value::as_str).unwrap_or("");
            if !ALL_EDIT_TOOL_NAMES.contains(&tool_name) {
                continue;
            }
            if is_failed_edit_tool_block(block) {
                continue;
            }
            let file_path = extract_file_path(block);
            let diff = extract_diff(block).filter(|value| !value.is_empty());
            let is_create = is_create_file(block);
            timeline.push(TimelineItem {
                item_type: "edit".to_string(),
                content: file_path.unwrap_or_else(|| "unknown file".to_string()),
                diff,
                is_create,
            });
        }
    }
    timeline
}

/// Truncate text to fit within maxWidth, adding an ellipsis if needed.
pub fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    let count = text.chars().count();
    if count <= max_width {
        return text.to_string();
    }
    if max_width <= 3 {
        return text.chars().take(max_width).collect();
    }
    let keep: String = text.chars().take(max_width - 3).collect();
    format!("{keep}...")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiPromptProgress {
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub is_selecting: bool,
    pub is_selector_complete: bool,
}

/// Analyze progress of a multi-prompt editor agent.
pub fn get_multi_prompt_progress(blocks: Option<&[Value]>) -> Option<MultiPromptProgress> {
    let blocks = blocks?;
    if blocks.is_empty() {
        return None;
    }
    let implementors: Vec<&Value> = blocks
        .iter()
        .filter(|block| block_type(block) == Some("agent") && is_implementor_agent(block))
        .collect();
    if implementors.is_empty() {
        return None;
    }
    let completed = implementors
        .iter()
        .filter(|agent| agent.get("status").and_then(Value::as_str) == Some("complete"))
        .count();
    let failed = implementors
        .iter()
        .filter(|agent| {
            matches!(
                agent.get("status").and_then(Value::as_str),
                Some("failed" | "cancelled")
            )
        })
        .count();
    let selector_agent = blocks.iter().find(|block| {
        block_type(block) == Some("agent")
            && agent_type(block).contains("best-of-n-selector")
    });
    let is_selecting = selector_agent
        .map(|agent| agent.get("status").and_then(Value::as_str) == Some("running"))
        .unwrap_or(false);
    let is_selector_complete = selector_agent
        .map(|agent| agent.get("status").and_then(Value::as_str) == Some("complete"))
        .unwrap_or(false);
    Some(MultiPromptProgress {
        total: implementors.len(),
        completed,
        failed,
        is_selecting,
        is_selector_complete,
    })
}

fn extract_selection_reason(blocks: Option<&[Value]>) -> Option<String> {
    let blocks = blocks?;
    for block in blocks {
        if block_type(block) != Some("tool")
            || block.get("toolName").and_then(Value::as_str) != Some("set_output")
        {
            continue;
        }
        if let Some(reason) = block
            .get("input")
            .and_then(|input| input.get("data"))
            .and_then(|data| data.get("reason"))
            .and_then(Value::as_str)
        {
            return Some(reason.to_string());
        }
    }
    None
}

/// Generate a progress-focused preview string for multi-prompt editor.
pub fn get_multi_prompt_preview(
    blocks: Option<&[Value]>,
    is_agent_complete: bool,
) -> Option<String> {
    let progress = get_multi_prompt_progress(blocks)?;
    let MultiPromptProgress {
        total,
        completed,
        failed,
        is_selecting,
        is_selector_complete,
    } = progress;
    let finished = completed + failed;

    if is_agent_complete {
        if let Some(reason) = extract_selection_reason(blocks) {
            let formatted_reason = {
                let mut chars = reason.chars();
                match chars.next() {
                    Some(first) => format!(
                        "{}{}",
                        first.to_uppercase(),
                        chars.as_str()
                    ),
                    None => reason.clone(),
                }
            };
            let lines: Vec<&str> = formatted_reason.split('\n').collect();
            let truncated_reason = if lines.len() > 2 {
                format!(
                    "{}...",
                    lines[..2].join("\n").trim_end()
                )
            } else {
                formatted_reason
            };
            return Some(format!(
                "{total} proposals evaluated\n{truncated_reason}"
            ));
        }
        return Some(format!("{total} proposals evaluated"));
    }

    if is_selector_complete {
        return Some("Applying selected changes...".to_string());
    }
    if is_selecting {
        return Some(format!(
            "{total} proposals complete • Selecting best..."
        ));
    }
    if finished == total && total > 0 {
        if failed > 0 {
            return Some(format!(
                "{completed}/{total} proposals complete ({failed} failed)"
            ));
        }
        return Some(format!("{total} proposals complete"));
    }
    if finished > 0 {
        if failed > 0 {
            return Some(format!(
                "{completed}/{total} complete, {failed} failed..."
            ));
        }
        return Some(format!("{completed}/{total} proposals complete..."));
    }
    Some(format!("Generating {total} proposals..."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_and_groups_implementors() {
        assert_eq!(get_implementor_display_name("editor-implementor-opus", None), "Opus");
        assert_eq!(get_implementor_display_name("editor-implementor", Some(0)), "Sonnet #1");
        let blocks = vec![
            json!({ "type": "agent", "agentType": "editor-implementor", "blocks": [] }),
            json!({ "type": "tool", "toolName": "read_files" }),
        ];
        let (group, next) = group_consecutive_implementors(&blocks, 0);
        assert_eq!(group.len(), 1);
        assert_eq!(next, 1);
    }

    #[test]
    fn extracts_keys_and_diff_stats() {
        let output = "file: src/main.rs\nmessage: Updated file\nunifiedDiff: |\n  @@ -1 +1 @@\n  -a\n  +b\n";
        assert_eq!(
            extract_value_for_key(output, "file").as_deref(),
            Some("src/main.rs")
        );
        let diff = extract_value_for_key(output, "unifiedDiff").unwrap();
        let stats = parse_diff_stats(Some(&diff));
        assert_eq!(stats.hunks, 1);
        assert_eq!(stats.lines_added, 1);
        assert_eq!(stats.lines_removed, 1);
        assert_eq!(truncate_with_ellipsis("abcdef", 4), "a...");
    }
}
