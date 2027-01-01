//! Agent block display helpers.
//!
//! Port of `cli/src/utils/agent-display.ts`.

use serde_json::Value;

use crate::message_block_helpers::get_agent_base_name;

const DEFAULT_BASHER_OUTPUT_PREVIEW_MAX_LENGTH: usize = 120;
const PREVIEW_ELLIPSIS: &str = "...";

pub fn truncate_to_single_line_preview(text: &str, max_length: usize) -> Option<String> {
    let single_line = regex::Regex::new(r###"\s+"###)
        .map(|regex| regex.replace_all(text, " ").trim().to_string())
        .unwrap_or_else(|_| text.split_whitespace().collect::<Vec<_>>().join(" "));
    if single_line.is_empty() {
        return None;
    }
    if single_line.chars().count() <= max_length {
        return Some(single_line);
    }
    let preview_length = max_length.saturating_sub(PREVIEW_ELLIPSIS.len());
    let preview: String = single_line.chars().take(preview_length).collect();
    Some(format!("{}{PREVIEW_ELLIPSIS}", preview.trim_end()))
}

pub fn get_agent_display_prompt(agent_block: &Value) -> Option<String> {
    if let Some(initial_prompt) = agent_block
        .get("initialPrompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
    {
        return Some(initial_prompt.to_string());
    }
    let agent_type = agent_block
        .get("agentType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if get_agent_base_name(agent_type) != "basher" {
        return None;
    }
    agent_block
        .get("params")
        .and_then(|params| params.get("what_to_summarize"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn get_text_output(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|block| {
            block.get("type").and_then(Value::as_str) == Some("text")
                && block.get("textType").and_then(Value::as_str) != Some("reasoning")
        })
        .filter_map(|block| block.get("content").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn get_command_output(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|block| {
            block.get("type").and_then(Value::as_str) == Some("tool")
                && block.get("toolName").and_then(Value::as_str) == Some("run_terminal_command")
        })
        .map(|block| {
            block
                .get("output")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn get_basher_finished_output_preview(
    agent_block: &Value,
    max_length: usize,
) -> Option<String> {
    let agent_type = agent_block
        .get("agentType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if get_agent_base_name(agent_type) != "basher"
        || agent_block.get("status").and_then(Value::as_str) == Some("running")
    {
        return None;
    }
    let blocks = agent_block
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    truncate_to_single_line_preview(&get_text_output(blocks), max_length)
        .or_else(|| truncate_to_single_line_preview(&get_command_output(blocks), max_length))
}

pub fn default_basher_preview_max_length() -> usize {
    DEFAULT_BASHER_OUTPUT_PREVIEW_MAX_LENGTH
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_and_prompts() {
        assert_eq!(
            truncate_to_single_line_preview(" hello   world ", 120).as_deref(),
            Some("hello world")
        );
        assert_eq!(truncate_to_single_line_preview("   ", 120), None);
        let short = truncate_to_single_line_preview("abcdef", 4).unwrap();
        assert!(short.ends_with("..."));
        let block = json!({
            "agentType": "basher",
            "status": "complete",
            "params": { "what_to_summarize": "  run tests " },
            "blocks": [{ "type": "text", "content": "all good" }]
        });
        assert_eq!(
            get_agent_display_prompt(&block).as_deref(),
            Some("run tests")
        );
        assert_eq!(
            get_basher_finished_output_preview(&block, 120).as_deref(),
            Some("all good")
        );
    }
}
