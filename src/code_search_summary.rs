//! Code-search collapsed preview helpers.
//! Ported from `cli/src/utils/code-search-summary.ts`.

use serde_json::Value;

use crate::message_block_helpers::get_agent_base_name;

pub fn count_code_search_results(output: &str) -> usize {
    if output.is_empty() {
        return 0;
    }
    let lines: Vec<&str> = output.split('\n').collect();
    if let Some(line) = lines
        .iter()
        .find(|line| line.trim().starts_with("Found ") && line.trim().contains(" match"))
    {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("Found ")
            .unwrap_or(trimmed);
        if let Some(number) = rest.split_whitespace().next()
            && (rest.ends_with("matches") || rest.ends_with("match"))
            && let Ok(count) = number.parse::<usize>()
        {
            return count;
        }
    }
    lines
        .iter()
        .filter(|line| {
            let trimmed = line.trim();
            let after_prefix = trimmed
                .strip_prefix("Line ")
                .unwrap_or(trimmed);
            let digits: String = after_prefix
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            !digits.is_empty() && after_prefix[digits.len()..].starts_with(':')
        })
        .count()
}

fn pluralize(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

pub fn get_code_searcher_collapsed_preview(agent_block: &Value) -> Option<String> {
    let agent_type = agent_block
        .get("agentType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if get_agent_base_name(agent_type) != "code-searcher" {
        return None;
    }
    let tool_blocks: Vec<&Value> = agent_block
        .get("blocks")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| {
                    block.get("type").and_then(Value::as_str) == Some("tool")
                        && block.get("toolName").and_then(Value::as_str) == Some("code_search")
                })
                .collect()
        })
        .unwrap_or_default();
    let search_count = agent_block
        .get("params")
        .and_then(|params| params.get("searchQueries"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let search_count = if search_count > 0 {
        search_count
    } else {
        tool_blocks.len()
    };
    if search_count == 0 {
        return None;
    }
    let completed: Vec<&&Value> = tool_blocks
        .iter()
        .filter(|block| block.get("output").and_then(Value::as_str).is_some())
        .collect();
    let search_label = pluralize(search_count, "search", "searches");
    if completed.is_empty() {
        return Some(search_label);
    }
    let total_results: usize = completed
        .iter()
        .map(|block| {
            count_code_search_results(
                block.get("output").and_then(Value::as_str).unwrap_or(""),
            )
        })
        .sum();
    Some(format!(
        "{search_label} · {}",
        pluralize(total_results, "result", "results")
    ))
}
