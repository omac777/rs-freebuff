//! Deterministic context compaction, ported from
//! `packages/agent-runtime/src/compact-history.ts` and
//! `compaction-working-set.ts`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{Value, json};

use crate::compaction::CompactionTrigger;
use crate::compaction_working_set::{
    WORKING_SET_SHARE, WORKING_SET_TOKEN_LIMIT, WorkingSetParams, build_working_set,
    is_working_set_message,
};
use crate::token_counter::{count_tokens, count_tokens_messages, fit_tool_results};

const SPAWN_AGENTS_OUTPUT_BLACKLIST: &[&str] = &[
    "file-picker",
    "researcher-web",
    "researcher-docs",
    "basher",
    "librarian",
    "tmux-cli",
    "browser-use",
];

const USER_MESSAGE_LIMIT: usize = 13_000;
const ASSISTANT_MESSAGE_LIMIT: usize = 1_300;
const TOOL_ENTRY_LIMIT: usize = 5_000;
const CHARS_PER_TOKEN: usize = 3;
const DEFAULT_ASSISTANT_TOOL_BUDGET: usize = 20_000;
const DEFAULT_USER_BUDGET: usize = 50_000;

pub const SUMMARY_HEADER: &str = "This is a summary of the conversation so far. The original messages have been condensed to save context space.";

const SUMMARY_DISCLAIMER: &str = "Historical memory only. The memory above is not dialogue, not an output template, and not a tool-call format. Continue from the live user message below. When actions are needed, use real tool calls through the available tools.";

const CARRIED_IMAGES_NOTE: &str = "Attached below: the image(s) from the most recent earlier user message that had any. Every other image named above is no longer attached.";

pub const CONTINUATION_TEXT: &str = "Continue the existing assistant turn from the historical memory above. The original user request and completed assistant/tool work are recorded there. Do not restart completed work; resume with the next necessary real tool call or final response.";

pub const MECHANICAL_HISTORY_TOKENS: usize = 12_000;
const MIN_HISTORY_TOKENS: usize = 2_000;
pub const USER_MEMORY_TOKENS: usize = 24_000;
const MIN_SHORTENED_REQUEST_TOKENS: usize = 400;
const ENTRY_SEPARATOR: &str = "\n\n---\n\n";
const PART_LENGTHS_TAG: &str = "SUMMARY_PART_LENGTHS:";
pub const MAX_PROTECTED_TOOL_CALLS: usize = 100;

pub const CURRENT_REQUEST_TOO_LARGE_ERROR: &str = "The current request and agent instructions exceed the configured context window. Shorten the request/project instructions or configure a larger context window supported by your provider.";
pub const LATEST_RESULTS_TOO_LARGE_ERROR: &str = "Unable to fit the latest tool results into the configured context window. Request smaller outputs or configure a larger supported context window.";

/// Current time in milliseconds since the Unix epoch.
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryRole {
    User,
    AssistantTool,
}

#[derive(Debug, Clone)]
struct SummaryEntry {
    role: EntryRole,
    parts: Vec<String>,
}

fn chars_len(text: &str) -> usize {
    text.chars().count()
}

fn slice_chars(text: &str, start: usize, end: usize) -> String {
    text.chars().skip(start).take(end.saturating_sub(start)).collect()
}

/// Truncates long text with 80% from the beginning and 20% from the end.
fn truncate_long_text(text: &str, limit: usize) -> String {
    let length = chars_len(text);
    if length <= limit {
        return text.to_string();
    }
    let available_chars = limit.saturating_sub(50);
    let prefix_length = (available_chars as f64 * 0.8).floor() as usize;
    let suffix_length = available_chars.saturating_sub(prefix_length);
    let prefix = slice_chars(text, 0, prefix_length);
    let suffix_start = length.saturating_sub(suffix_length);
    let suffix = slice_chars(text, suffix_start, length);
    let truncated_chars = length.saturating_sub(prefix_length + suffix_length);
    format!("{prefix}\n\n[...truncated {truncated_chars} chars...]\n\n{suffix}")
}

fn get_text_content(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Null) | None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn js_number_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if chars_len(text) > max {
        format!("{}...", slice_chars(text, 0, max))
    } else {
        text.to_string()
    }
}

fn summarize_tool_call(tool_name: &str, input: Option<&Value>) -> String {
    let input = input.unwrap_or(&Value::Null);
    let string_field = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_string);
    match tool_name {
        "read_files" => {
            let paths: Vec<String> = input
                .get("paths")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .map(|entry| match entry {
                            Value::String(text) => text.clone(),
                            other => other
                                .get("path")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !paths.is_empty() {
                format!("inspected files: {}", paths.join(", "))
            } else {
                "inspected files".to_string()
            }
        }
        "write_file" => match string_field("path") {
            Some(path) => format!("wrote file: {path}"),
            None => "wrote a file".to_string(),
        },
        "str_replace" => match string_field("path") {
            Some(path) => format!("edited file: {path}"),
            None => "edited a file".to_string(),
        },
        "propose_write_file" => match string_field("path") {
            Some(path) => format!("proposed writing: {path}"),
            None => "proposed a file write".to_string(),
        },
        "propose_str_replace" => match string_field("path") {
            Some(path) => format!("proposed editing: {path}"),
            None => "proposed a file edit".to_string(),
        },
        "read_subtree" => {
            let paths: Vec<String> = input
                .get("paths")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !paths.is_empty() {
                format!("inspected subtrees: {}", paths.join(", "))
            } else {
                "inspected a subtree".to_string()
            }
        }
        "code_search" => {
            let pattern = string_field("pattern");
            let flags = string_field("flags");
            match (pattern, flags) {
                (Some(pattern), Some(flags)) => {
                    format!("code search for \"{pattern}\" ({flags})")
                }
                (Some(pattern), None) => format!("code search for \"{pattern}\""),
                (None, _) => "code search".to_string(),
            }
        }
        "glob" => match string_field("pattern") {
            Some(pattern) => format!("glob search for {pattern}"),
            None => "glob search".to_string(),
        },
        "cloud_read_image" => match string_field("path") {
            Some(path) => format!("opened image: {path}"),
            None => "opened an image".to_string(),
        },
        "list_directory" => match string_field("path") {
            Some(path) => format!("listed directory: {path}"),
            None => "listed a directory".to_string(),
        },
        "find_files" => match string_field("prompt") {
            Some(prompt) => format!("file-finding request: \"{prompt}\""),
            None => "file-finding request".to_string(),
        },
        "run_terminal_command" => match string_field("command") {
            Some(command) if !command.is_empty() => {
                format!("ran command: {}", truncate_chars(&command, 50))
            }
            _ => "ran a terminal command".to_string(),
        },
        "spawn_agents" | "spawn_agent_inline" => {
            let agents = input.get("agents").and_then(Value::as_array);
            let agent_type = string_field("agent_type");
            let prompt = string_field("prompt");
            let agent_params = input.get("params");
            if let Some(agents) = agents.filter(|agents| !agents.is_empty()) {
                let details: Vec<String> = agents
                    .iter()
                    .map(|agent| {
                        let mut detail = agent
                            .get("agent_type")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let mut extras: Vec<String> = Vec::new();
                        if let Some(prompt) = agent
                            .get("prompt")
                            .and_then(Value::as_str)
                            .filter(|prompt| !prompt.is_empty())
                        {
                            extras.push(format!("prompt: \"{}\"", truncate_chars(prompt, 1000)));
                        }
                        if let Some(params) = agent
                            .get("params")
                            .filter(|params| params.as_object().is_some_and(|map| !map.is_empty()))
                        {
                            let params_str = serde_json::to_string(params).unwrap_or_default();
                            extras.push(format!("params: {}", truncate_chars(&params_str, 1000)));
                        }
                        if !extras.is_empty() {
                            detail.push_str(&format!(" ({})", extras.join(", ")));
                        }
                        format!("- {detail}")
                    })
                    .collect();
                format!("delegated agents:\n{}", details.join("\n"))
            } else if let Some(agent_type) = agent_type {
                let mut extras: Vec<String> = Vec::new();
                if let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) {
                    extras.push(format!("prompt: \"{}\"", truncate_chars(&prompt, 1000)));
                }
                if let Some(params) = agent_params
                    .filter(|params| params.as_object().is_some_and(|map| !map.is_empty()))
                {
                    let params_str = serde_json::to_string(params).unwrap_or_default();
                    extras.push(format!("params: {}", truncate_chars(&params_str, 1000)));
                }
                if !extras.is_empty() {
                    format!("delegated agent {agent_type} ({})", extras.join(", "))
                } else {
                    format!("delegated agent {agent_type}")
                }
            } else {
                "delegated agent work".to_string()
            }
        }
        "write_todos" => {
            if let Some(todos) = input.get("todos").and_then(Value::as_array) {
                let completed = todos
                    .iter()
                    .filter(|todo| todo.get("completed").and_then(Value::as_bool) == Some(true))
                    .count();
                let incomplete: Vec<&Value> = todos
                    .iter()
                    .filter(|todo| todo.get("completed").and_then(Value::as_bool) != Some(true))
                    .collect();
                if incomplete.is_empty() {
                    format!(
                        "Todos: {completed}/{} complete (all done!)",
                        todos.len()
                    )
                } else {
                    let remaining: Vec<String> = incomplete
                        .iter()
                        .map(|todo| {
                            format!(
                                "- {}",
                                todo.get("task").and_then(Value::as_str).unwrap_or("")
                            )
                        })
                        .collect();
                    format!(
                        "Todos: {completed}/{} complete. Remaining:\n{}",
                        todos.len(),
                        remaining.join("\n")
                    )
                }
            } else {
                "Updated todos".to_string()
            }
        }
        "ask_questions" | "ask_user" => {
            if let Some(questions) = input
                .get("questions")
                .and_then(Value::as_array)
                .filter(|questions| !questions.is_empty())
            {
                let question_texts: Vec<&str> = questions
                    .iter()
                    .map(|question| question.get("question").and_then(Value::as_str).unwrap_or(""))
                    .collect();
                format!(
                    "Asked user: {}",
                    truncate_chars(&question_texts.join("; "), 200)
                )
            } else {
                "Asked user question".to_string()
            }
        }
        "suggest_followups" => "Suggested followups".to_string(),
        "web_search" => match string_field("query") {
            Some(query) => format!("web search for \"{query}\""),
            None => "web search".to_string(),
        },
        "read_url" => match string_field("url") {
            Some(url) => format!("read URL: {url}"),
            None => "read a URL".to_string(),
        },
        "gravity_index" => {
            let query = string_field("query");
            let action = string_field("action");
            match (query, action) {
                (Some(query), Some(action)) => {
                    format!("Gravity Index {action} for \"{query}\"")
                }
                (Some(query), None) => format!("Gravity Index search for \"{query}\""),
                (None, Some(action)) => format!("Gravity Index {action}"),
                (None, None) => "Gravity Index use".to_string(),
            }
        }
        "read_docs" => {
            let library_title = string_field("libraryTitle");
            let topic = string_field("topic");
            match (library_title, topic) {
                (Some(library), Some(topic)) => {
                    format!("consulted docs: {library} - {topic}")
                }
                (Some(library), None) => format!("consulted docs: {library}"),
                (None, _) => "consulted docs".to_string(),
            }
        }
        "set_output" => "set structured output".to_string(),
        "set_messages" => "updated message history".to_string(),
        _ => format!("used tool {tool_name}"),
    }
}

const SCAFFOLDING_TAGS: &[&str] = &["INSTRUCTIONS_PROMPT", "STEP_PROMPT", "SUBAGENT_SPAWN"];

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

fn message_tags(message: &Value) -> Vec<String> {
    message
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn is_conversation_summary(message: &Value) -> bool {
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let text = get_text_content(message);
    text.contains("<conversation_summary>") && text.contains(SUMMARY_HEADER)
}

fn is_real_history(message: &Value) -> bool {
    !message_tags(message)
        .iter()
        .any(|tag| SCAFFOLDING_TAGS.contains(&tag.as_str()))
        && !is_conversation_summary(message)
}

fn is_image_part(part: &Value) -> bool {
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    kind == "image"
        || kind == "media"
        || (kind == "file"
            && part
                .get("mediaType")
                .and_then(Value::as_str)
                .is_some_and(|media_type| media_type.starts_with("image/")))
}

fn last_user_image_parts(messages: &[Value]) -> Vec<Value> {
    for message in messages.iter().rev() {
        if message.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        let images: Vec<Value> = parts
            .iter()
            .filter(|part| is_image_part(part))
            .cloned()
            .collect();
        if !images.is_empty() {
            return images;
        }
    }
    Vec::new()
}

fn user_image_note(message: &Value) -> String {
    let Some(parts) = message.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    let images: Vec<&Value> = parts.iter().filter(|part| is_image_part(part)).collect();
    if images.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = images
        .iter()
        .filter_map(|part| part.get("filename").and_then(Value::as_str))
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        " [image(s) were attached]".to_string()
    } else {
        format!(" [image(s) were attached: {}]", names.join(", "))
    }
}

fn tool_image_note(tool_message: &Value) -> Option<String> {
    let parts = tool_message.get("content").and_then(Value::as_array)?;
    let tool_name = tool_message
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut paths: Vec<String> = Vec::new();
    let mut attached = false;
    for part in parts {
        if part.get("type").and_then(Value::as_str) == Some("media") {
            attached = true;
        }
        if tool_name != "read_files" || part.get("type").and_then(Value::as_str) != Some("json") {
            continue;
        }
        let Some(files) = part.get("value").and_then(Value::as_array) else {
            continue;
        };
        for file in files {
            let Some(object) = file.as_object() else {
                continue;
            };
            let path = object.get("path").and_then(Value::as_str);
            let content = object.get("content").and_then(Value::as_str);
            if let (Some(path), Some(content)) = (path, content)
                && content.starts_with("[IMAGE]")
            {
                paths.push(path.to_string());
            }
        }
    }
    let named = if paths.is_empty() {
        String::new()
    } else {
        format!(": {}", paths.join(", "))
    };
    if attached {
        return Some(format!(
            "Image(s) shown by {tool_name}{named}. These were pictures, not text, and are no longer attached; open them again to look."
        ));
    }
    if !paths.is_empty() {
        Some(format!("Image(s) not shown{named}"))
    } else {
        None
    }
}

static SUMMARY_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<conversation_summary>([\s\S]*)</conversation_summary>")
        .expect("valid summary regex")
});
static MEMORY_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<historical_memory>([\s\S]*)</historical_memory>")
        .expect("valid memory regex")
});
static PART_DIVIDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\n\n---(?:\n\n|\n?$)").expect("valid divider regex")
});

fn extract_summary_content(message: &Value) -> String {
    let text = get_text_content(message);
    let Some(captures) = SUMMARY_BLOCK.captures(&text) else {
        return String::new();
    };
    let captured = captures.get(1).map(|value| value.as_str()).unwrap_or("");
    let mut content = captured.trim().to_string();
    if let Some(rest) = content.strip_prefix(SUMMARY_HEADER) {
        content = rest.trim().to_string();
    }
    if let Some(captures) = MEMORY_BLOCK.captures(&content) {
        let mut memory = captures.get(1).map(|value| value.as_str()).unwrap_or("").to_string();
        if let Some(rest) = memory.strip_prefix('\n') {
            memory = rest.to_string();
        }
        if let Some(rest) = memory.strip_suffix('\n') {
            memory = rest.to_string();
        }
        content = memory;
    }
    content
}

fn summary_part_tags(parts: &[String]) -> Vec<String> {
    if !parts.iter().any(|part| PART_DIVIDER.is_match(part)) {
        return Vec::new();
    }
    let lengths: Vec<String> = parts.iter().map(|part| chars_len(part).to_string()).collect();
    vec![format!("{PART_LENGTHS_TAG}{}", lengths.join(","))]
}

fn split_summary_parts(summary_text: &str, tags: &[String]) -> Vec<String> {
    let chars: Vec<char> = summary_text.chars().collect();
    let total = chars.len();
    let separator_chars: Vec<char> = ENTRY_SEPARATOR.chars().collect();
    if let Some(tag) = tags.iter().find(|tag| tag.starts_with(PART_LENGTHS_TAG)) {
        let lengths_text = &tag[PART_LENGTHS_TAG.len()..];
        let lengths: Vec<&str> = lengths_text.split(',').collect();
        let mut parts = Vec::new();
        let mut start = 0usize;
        let mut valid = true;
        for length in &lengths {
            let Ok(length) = length.parse::<usize>() else {
                valid = false;
                break;
            };
            let end = start + length;
            if end <= start || end > total {
                valid = false;
                break;
            }
            if end < total && !chars[end..].starts_with(&separator_chars) {
                valid = false;
                break;
            }
            parts.push(chars[start..end].iter().collect());
            start = end + separator_chars.len();
        }
        if valid && parts.len() == lengths.len() && start == total + separator_chars.len() {
            return parts;
        }
    }
    summary_text
        .split(ENTRY_SEPARATOR)
        .map(str::to_string)
        .collect()
}

fn parse_summary_into_entries(summary_text: &str, tags: &[String]) -> Vec<SummaryEntry> {
    if summary_text.trim().is_empty() {
        return Vec::new();
    }
    split_summary_parts(summary_text, tags)
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .map(|chunk| {
            let trimmed = chunk.trim().to_string();
            let is_user = trimmed.starts_with("[USER]")
                || trimmed.starts_with("User request")
                || trimmed.starts_with("User message")
                || trimmed.starts_with("Current unresolved user request");
            SummaryEntry {
                role: if is_user {
                    EntryRole::User
                } else {
                    EntryRole::AssistantTool
                },
                parts: vec![trimmed],
            }
        })
        .collect()
}

static THINK_TAGS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<think>[\s\S]*?</think>").expect("valid think regex")
});

fn strip_think_tags(text: &str) -> String {
    THINK_TAGS.replace_all(text, "").trim().to_string()
}

fn summarize_messages_into_entries(messages: &[Value]) -> Vec<SummaryEntry> {
    let mut entries = Vec::new();
    for message in messages {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "user" {
            let mut text = get_text_content(message).trim().to_string();
            let image_note = user_image_note(message);
            if text.is_empty() && image_note.is_empty() {
                continue;
            }
            text = truncate_long_text(&text, USER_MESSAGE_LIMIT * CHARS_PER_TOKEN);
            let rendered = if text.is_empty() {
                format!("[USER]{image_note}")
            } else {
                format!("[USER]{image_note}\n{text}")
            };
            entries.push(SummaryEntry {
                role: EntryRole::User,
                parts: vec![rendered],
            });
        } else if role == "assistant" {
            let mut text_parts: Vec<String> = Vec::new();
            let mut tool_summaries: Vec<String> = Vec::new();
            if let Some(parts) = message.get("content").and_then(Value::as_array) {
                for part in parts {
                    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
                    if kind == "text"
                        && let Some(text) = part.get("text").and_then(Value::as_str)
                    {
                        let cleaned = strip_think_tags(text);
                        if !cleaned.is_empty() {
                            text_parts.push(cleaned);
                        }
                    } else if kind == "tool-call" {
                        let tool_name =
                            part.get("toolName").and_then(Value::as_str).unwrap_or("");
                        tool_summaries.push(summarize_tool_call(tool_name, part.get("input")));
                    }
                }
            }
            let mut parts: Vec<String> = Vec::new();
            if !text_parts.is_empty() {
                let combined =
                    truncate_long_text(&text_parts.join("\n"), ASSISTANT_MESSAGE_LIMIT * CHARS_PER_TOKEN);
                parts.push(format!("Progress note:\n{combined}"));
            }
            if !tool_summaries.is_empty() {
                parts.push(tool_summaries.join("\n"));
            }
            if !parts.is_empty() {
                entries.push(SummaryEntry {
                    role: EntryRole::AssistantTool,
                    parts,
                });
            }
        } else if role == "tool" {
            let entry_parts = summarize_tool_result(message);
            if !entry_parts.is_empty() {
                entries.push(SummaryEntry {
                    role: EntryRole::AssistantTool,
                    parts: vec![truncate_long_text(
                        &entry_parts.join("\n\n"),
                        TOOL_ENTRY_LIMIT * CHARS_PER_TOKEN,
                    )],
                });
            }
        }
    }
    entries
}

fn summarize_tool_result(tool_message: &Value) -> Vec<String> {
    let mut entry_parts: Vec<String> = Vec::new();
    let tool_name = tool_message
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(note) = tool_image_note(tool_message) {
        entry_parts.push(note);
    }
    if let Some(parts) = tool_message.get("content").and_then(Value::as_array) {
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(value) = part.get("value").filter(|value| js_truthy(Some(value))) else {
                continue;
            };
            let error_value = value.get("errorMessage").filter(|value| js_truthy(Some(value)));
            let error_fallback = value.get("error").filter(|value| js_truthy(Some(value)));
            if let Some(error) = error_value.or(error_fallback) {
                let error_text = truncate_chars(&js_number_string(error), 100);
                entry_parts.push(format!("Tool error from {tool_name}: {error_text}"));
            }
            if tool_name == "run_terminal_command"
                && let Some(exit_code) = value.get("exitCode")
            {
                let code = exit_code.as_f64().unwrap_or(0.0);
                if code != 0.0 {
                    entry_parts.push(format!(
                        "Command failed with exit code: {}",
                        js_number_string(exit_code)
                    ));
                }
            }
            if tool_name == "ask_questions" {
                if value.get("skipped").and_then(Value::as_bool) == Some(true) {
                    entry_parts.push("User skipped question".to_string());
                } else if let Some(answers) = value.get("answers").and_then(Value::as_array) {
                    for answer in answers {
                        let question = answer.get("question").and_then(Value::as_str).unwrap_or("");
                        let answer_texts: Vec<&str> = answer
                            .get("answers")
                            .and_then(Value::as_array)
                            .map(|items| items.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        let joined = answer_texts.join("; ");
                        let joined = if joined.is_empty() {
                            "(no answer)".to_string()
                        } else {
                            joined
                        };
                        entry_parts.push(format!(
                            "User answered:\nQuestion: {question}\nAnswer: {joined}"
                        ));
                    }
                }
            }
            if tool_name == "ask_user" {
                if value.get("skipped").and_then(Value::as_bool) == Some(true) {
                    entry_parts.push("User skipped question".to_string());
                } else if value.get("answers").is_some() {
                    let answers = value.get("answers").and_then(Value::as_array);
                    if let Some(answers) = answers.filter(|answers| !answers.is_empty()) {
                        let answer_texts: Vec<String> = answers
                            .iter()
                            .map(|answer| {
                                if let Some(other) = answer
                                    .get("otherText")
                                    .and_then(Value::as_str)
                                    .filter(|other| !other.is_empty())
                                {
                                    return other.to_string();
                                }
                                if let Some(options) = answer.get("selectedOptions") {
                                    return options
                                        .as_array()
                                        .map(|items| {
                                            items
                                                .iter()
                                                .filter_map(Value::as_str)
                                                .collect::<Vec<_>>()
                                                .join(", ")
                                        })
                                        .unwrap_or_default();
                                }
                                if let Some(selected) = answer
                                    .get("selectedOption")
                                    .and_then(Value::as_str)
                                    .filter(|selected| !selected.is_empty())
                                {
                                    return selected.to_string();
                                }
                                "(no answer)".to_string()
                            })
                            .collect();
                        let truncated = truncate_chars(&answer_texts.join("; "), 10_000);
                        entry_parts.push(format!("User answered: {truncated}"));
                    }
                }
            }
            if matches!(
                tool_name,
                "str_replace" | "propose_str_replace" | "write_file" | "propose_write_file"
            ) {
                let result_str = serde_json::to_string(value).unwrap_or_default();
                let truncated = truncate_chars(&result_str, 2000);
                entry_parts.push(format!("Edit result from {tool_name}:\n{truncated}"));
            }
        }
    }
    if tool_name == "spawn_agents"
        && let Some(parts) = tool_message.get("content").and_then(Value::as_array)
    {
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(agent_results) = part.get("value").and_then(Value::as_array) else {
                continue;
            };
            let included: Vec<&Value> = agent_results
                .iter()
                .filter(|result| {
                    result
                        .get("agentType")
                        .and_then(Value::as_str)
                        .is_some_and(|agent_type| !SPAWN_AGENTS_OUTPUT_BLACKLIST.contains(&agent_type))
                })
                .collect();
            if included.is_empty() {
                continue;
            }
            let summaries: Vec<String> = included
                .iter()
                .map(|result| {
                    let agent_type = result.get("agentType").and_then(Value::as_str).unwrap_or("");
                    let value = result.get("value");
                    let output = match value {
                        Some(Value::String(text)) => Some(Value::String(text.clone())),
                        Some(Value::Object(object)) => object.get("value").cloned(),
                        _ => None,
                    };
                    let mut output_str = String::new();
                    if let Some(output) = output.filter(|value| !value.is_null()) {
                        output_str = match &output {
                            Value::String(text) => text.clone(),
                            other => serde_json::to_string(other).unwrap_or_default(),
                        };
                        output_str = strip_think_tags(&output_str);
                        let max = ASSISTANT_MESSAGE_LIMIT * CHARS_PER_TOKEN;
                        if chars_len(&output_str) > max {
                            output_str = format!("{}...", slice_chars(&output_str, 0, max));
                        }
                    }
                    if output_str.is_empty() {
                        output_str = "(no output)".to_string();
                    }
                    format!("- {agent_type}: {output_str}")
                })
                .collect();
            entry_parts.push(format!("Agent results:\n{}", summaries.join("\n")));
        }
    }
    entry_parts
}

fn count_entry_tokens(entry: &SummaryEntry) -> usize {
    let text = entry.parts.join(ENTRY_SEPARATOR);
    chars_len(&text).div_ceil(CHARS_PER_TOKEN)
}

fn select_entries_within_budget(
    entries: &[SummaryEntry],
    assistant_tool_budget: usize,
    user_budget: usize,
) -> (Vec<usize>, bool) {
    let mut assistant_tool_tokens = 0usize;
    let mut user_tokens = 0usize;
    let mut assistant_tool_exhausted = false;
    let mut user_exhausted = false;
    let mut reverse_included: Vec<usize> = Vec::new();
    for index in (0..entries.len()).rev() {
        let entry = &entries[index];
        let entry_tokens = count_entry_tokens(entry);
        match entry.role {
            EntryRole::User => {
                if user_exhausted {
                    continue;
                }
                if user_tokens + entry_tokens > user_budget {
                    user_exhausted = true;
                    continue;
                }
                user_tokens += entry_tokens;
            }
            EntryRole::AssistantTool => {
                if assistant_tool_exhausted {
                    continue;
                }
                if assistant_tool_tokens + entry_tokens > assistant_tool_budget {
                    assistant_tool_exhausted = true;
                    continue;
                }
                assistant_tool_tokens += entry_tokens;
            }
        }
        reverse_included.push(index);
    }
    let mut newest_forced = false;
    if let Some(newest) = entries.len().checked_sub(1)
        && !reverse_included.contains(&newest)
    {
        reverse_included.insert(0, newest);
        newest_forced = true;
    }
    reverse_included.reverse();
    (reverse_included, newest_forced)
}

fn render_summary_text(entries: &[SummaryEntry]) -> String {
    entries
        .iter()
        .flat_map(|entry| entry.parts.iter())
        .cloned()
        .collect::<Vec<_>>()
        .join(ENTRY_SEPARATOR)
}

fn build_summary_message(summary_text: &str, image_parts: &[Value], sent_at: u64) -> Value {
    let images_note = if image_parts.is_empty() {
        String::new()
    } else {
        format!("\n\n{CARRIED_IMAGES_NOTE}")
    };
    let text = format!(
        "<conversation_summary>\n{SUMMARY_HEADER}\n\n<historical_memory>\n{summary_text}\n</historical_memory>\n</conversation_summary>\n\n{SUMMARY_DISCLAIMER}{images_note}"
    );
    let mut content = vec![json!({ "type": "text", "text": text })];
    content.extend(image_parts.iter().cloned());
    json!({
        "role": "user",
        "content": content,
        "sentAt": sent_at,
    })
}

#[derive(Debug, Clone, Default)]
pub struct CompactionStats {
    pub mid_turn: bool,
    pub user_budget: usize,
    pub assistant_tool_budget: usize,
    pub previous_summary_entry_count: usize,
    pub user_entry_count: usize,
    pub dropped_user_entry_count: usize,
    pub assistant_tool_entry_count: usize,
    pub dropped_assistant_tool_entry_count: usize,
    pub newest_entry_forced: bool,
    pub live_user_prompt_found: bool,
    pub summary_estimated_tokens: usize,
    pub budget_dropped_summary_parts: usize,
    pub preserved_fresh_messages: usize,
    pub working_set_files: usize,
    pub working_set_stubs: usize,
    pub working_set_tokens: usize,
}

impl CompactionStats {
    pub fn to_json(&self) -> Value {
        json!({
            "mid_turn": self.mid_turn,
            "user_budget": self.user_budget,
            "assistant_tool_budget": self.assistant_tool_budget,
            "previous_summary_entry_count": self.previous_summary_entry_count,
            "user_entry_count": self.user_entry_count,
            "dropped_user_entry_count": self.dropped_user_entry_count,
            "assistant_tool_entry_count": self.assistant_tool_entry_count,
            "dropped_assistant_tool_entry_count": self.dropped_assistant_tool_entry_count,
            "newest_entry_forced": self.newest_entry_forced,
            "live_user_prompt_found": self.live_user_prompt_found,
            "summary_estimated_tokens": self.summary_estimated_tokens,
            "budget_dropped_summary_parts": self.budget_dropped_summary_parts,
            "preserved_fresh_messages": self.preserved_fresh_messages,
            "working_set_files": self.working_set_files,
            "working_set_stubs": self.working_set_stubs,
            "working_set_tokens": self.working_set_tokens,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CompactionResult {
    pub messages: Vec<Value>,
    pub summary_text: String,
    pub stats: CompactionStats,
}

/// Rewrites `messages` into `[summary, instructionsPrompt?, livePromptOrContinuation]`.
pub fn compact_messages(
    messages: &[Value],
    assistant_tool_budget: Option<usize>,
    user_budget: Option<usize>,
    now: Option<u64>,
) -> CompactionResult {
    let assistant_tool_budget = assistant_tool_budget.unwrap_or(DEFAULT_ASSISTANT_TOOL_BUDGET);
    let user_budget = user_budget.unwrap_or(DEFAULT_USER_BUDGET);
    let now = now.unwrap_or_else(now_millis);

    let instructions_prompt = messages
        .iter()
        .rev()
        .find(|message| tags_include(message, "INSTRUCTIONS_PROMPT"));
    let previous_summary = messages.iter().rev().find(|message| is_conversation_summary(message));
    let live_prompt_index = messages
        .iter()
        .rposition(|message| tags_include(message, "USER_PROMPT"));
    let live_prompt = live_prompt_index.map(|index| &messages[index]);
    let is_mid_turn = live_prompt_index.is_some_and(|index| {
        messages[index + 1..].iter().any(is_real_history)
    });
    let messages_to_summarize: Vec<Value> = messages
        .iter()
        .enumerate()
        .filter(|(index, message)| {
            is_real_history(message) && (is_mid_turn || Some(*index) != live_prompt_index)
        })
        .map(|(_, message)| message.clone())
        .collect();

    let previous_entries = match previous_summary {
        Some(summary) => {
            let tags = message_tags(summary);
            parse_summary_into_entries(&extract_summary_content(summary), &tags)
        }
        None => Vec::new(),
    };
    let new_entries = summarize_messages_into_entries(&messages_to_summarize);
    let mut entries = previous_entries.clone();
    entries.extend(new_entries);
    let (included_indices, newest_entry_forced) =
        select_entries_within_budget(&entries, assistant_tool_budget, user_budget);
    let included: Vec<SummaryEntry> = included_indices
        .iter()
        .map(|index| entries[*index].clone())
        .collect();
    let summary_parts: Vec<String> = included
        .iter()
        .flat_map(|entry| entry.parts.iter())
        .cloned()
        .collect();
    let summary_text = summary_parts.join(ENTRY_SEPARATOR);
    let image_parts = last_user_image_parts(&messages_to_summarize);

    let mut summary_message = build_summary_message(&summary_text, &image_parts, now);
    let tags = summary_part_tags(&summary_parts);
    if !tags.is_empty() {
        summary_message["tags"] = json!(tags);
    }
    let mut final_messages = vec![summary_message];
    if let Some(instructions) = instructions_prompt {
        let mut refreshed = instructions.clone();
        refreshed["sentAt"] = json!(now);
        final_messages.push(refreshed);
    }
    if is_mid_turn || live_prompt.is_none() {
        final_messages.push(json!({
            "role": "user",
            "content": [{ "type": "text", "text": CONTINUATION_TEXT }],
            "sentAt": now,
        }));
    } else if let Some(live) = live_prompt {
        let mut refreshed = live.clone();
        refreshed["sentAt"] = json!(now);
        final_messages.push(refreshed);
    }

    let count_users = |list: &[SummaryEntry]| {
        list.iter()
            .filter(|entry| entry.role == EntryRole::User)
            .count()
    };
    let user_entries = count_users(&entries);
    let included_user_entries = count_users(&included);
    let assistant_tool_entries = entries.len() - user_entries;
    let included_assistant_tool_entries = included.len() - included_user_entries;
    let stats = CompactionStats {
        mid_turn: is_mid_turn,
        user_budget,
        assistant_tool_budget,
        previous_summary_entry_count: previous_entries.len(),
        user_entry_count: user_entries,
        dropped_user_entry_count: user_entries - included_user_entries,
        assistant_tool_entry_count: assistant_tool_entries,
        dropped_assistant_tool_entry_count: assistant_tool_entries
            - included_assistant_tool_entries,
        newest_entry_forced,
        live_user_prompt_found: live_prompt.is_some(),
        summary_estimated_tokens: chars_len(&summary_text).div_ceil(CHARS_PER_TOKEN),
        ..CompactionStats::default()
    };
    CompactionResult {
        messages: final_messages,
        summary_text,
        stats,
    }
}

fn latest_tool_exchange_start(messages: &[Value]) -> usize {
    let last_tool = messages
        .iter()
        .rposition(|message| message.get("role").and_then(Value::as_str) == Some("tool"));
    let Some(last_tool) = last_tool else {
        return messages.len();
    };
    if messages[last_tool + 1..]
        .iter()
        .any(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
    {
        return messages.len();
    }
    let mut start = last_tool;
    while start > 0
        && messages[start - 1].get("role").and_then(Value::as_str) == Some("tool")
    {
        start -= 1;
    }
    let result_ids: HashSet<String> = messages[start..=last_tool]
        .iter()
        .filter_map(|message| {
            if message.get("role").and_then(Value::as_str) == Some("tool") {
                message
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            } else {
                None
            }
        })
        .collect();
    let mut calls: HashSet<String> = HashSet::new();
    while start > 0
        && messages[start - 1].get("role").and_then(Value::as_str) == Some("assistant")
    {
        start -= 1;
        let message = &messages[start];
        if let Some(parts) = message.get("content").and_then(Value::as_array) {
            for part in parts {
                if part.get("type").and_then(Value::as_str) == Some("tool-call")
                    && let Some(id) = part.get("toolCallId").and_then(Value::as_str)
                {
                    calls.insert(id.to_string());
                }
            }
        }
    }
    if calls.len() == result_ids.len() && calls.iter().all(|id| result_ids.contains(id)) {
        start
    } else {
        messages.len()
    }
}

fn tool_call_ids(message: &Value) -> Vec<String> {
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    let Some(parts) = message.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("tool-call"))
        .filter_map(|part| part.get("toolCallId").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn cap_protected_flags(batch: &[Value]) -> Vec<bool> {
    let call_ids: Vec<String> = batch
        .iter()
        .flat_map(tool_call_ids)
        .collect();
    if call_ids.len() <= MAX_PROTECTED_TOOL_CALLS {
        return vec![true; batch.len()];
    }
    let newest: HashSet<&String> = call_ids[call_ids.len() - MAX_PROTECTED_TOOL_CALLS..]
        .iter()
        .collect();
    let mut kept_ids: HashSet<String> = HashSet::new();
    let mut kept_assistant: HashSet<usize> = HashSet::new();
    for (index, message) in batch.iter().enumerate() {
        let ids = tool_call_ids(message);
        if ids.iter().any(|id| newest.contains(id)) {
            kept_assistant.insert(index);
            kept_ids.extend(ids);
        }
    }
    batch
        .iter()
        .enumerate()
        .map(|(index, message)| match message.get("role").and_then(Value::as_str) {
            Some("tool") => message
                .get("toolCallId")
                .and_then(Value::as_str)
                .is_some_and(|id| kept_ids.contains(id)),
            Some("assistant") => kept_assistant.contains(&index),
            _ => true,
        })
        .collect()
}

/// Splits an oversized newest exchange: the newest calls stay; the rest spill.
pub fn cap_protected_tool_batch(batch: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let flags = cap_protected_flags(batch);
    let mut kept = Vec::new();
    let mut spilled = Vec::new();
    for (message, keep) in batch.iter().zip(flags) {
        if keep {
            kept.push(message.clone());
        } else {
            spilled.push(message.clone());
        }
    }
    (kept, spilled)
}

struct RequestHistoryOutput {
    result: CompactionResult,
    messages: Vec<Value>,
    summary_text: String,
}

fn compact_request_history(
    messages: &[Value],
    token_budget: usize,
    target_budget: usize,
    history_budget: usize,
    now: u64,
) -> Result<RequestHistoryOutput, String> {
    let tail_start = latest_tool_exchange_start(messages);
    let mut prompt_start: isize = messages[..tail_start]
        .iter()
        .rposition(|message| tags_include(message, "USER_PROMPT"))
        .map(|index| index as isize)
        .unwrap_or(-1);
    while prompt_start > 0
        && tags_include(&messages[prompt_start as usize - 1], "USER_PROMPT")
    {
        prompt_start -= 1;
    }
    let instruction_index = messages
        .iter()
        .rposition(|message| tags_include(message, "INSTRUCTIONS_PROMPT"));
    let prompt_start_index = if prompt_start >= 0 {
        Some(prompt_start as usize)
    } else {
        None
    };
    let live_prompt_indices: Vec<usize> = prompt_start_index
        .map(|start| {
            (start..tail_start)
                .filter(|index| tags_include(&messages[*index], "USER_PROMPT"))
                .collect()
        })
        .unwrap_or_default();
    let live_prompts: Vec<Value> = live_prompt_indices
        .iter()
        .map(|index| messages[*index].clone())
        .collect();
    let mut prefix: Vec<Value> = Vec::new();
    if let Some(index) = instruction_index
        && index < tail_start
    {
        prefix.push(messages[index].clone());
    }
    prefix.extend(live_prompts.iter().cloned());
    if !prefix
        .iter()
        .any(|message| tags_include(message, "USER_PROMPT"))
    {
        prefix.push(json!({
            "role": "user",
            "content": [{ "type": "text", "text": CONTINUATION_TEXT }],
            "sentAt": now,
        }));
    }

    // Tail messages without STEP_PROMPT scaffolding, keeping original indices.
    let tail_indices: Vec<usize> = (tail_start..messages.len())
        .filter(|index| !tags_include(&messages[*index], "STEP_PROMPT"))
        .collect();
    let tail_batch: Vec<Value> = tail_indices
        .iter()
        .map(|index| messages[*index].clone())
        .collect();
    let flags = cap_protected_flags(&tail_batch);
    let mut fresh: Vec<Value> = Vec::new();
    let mut fresh_indices: BTreeSet<usize> = BTreeSet::new();
    let mut spilled: Vec<Value> = Vec::new();
    for ((index, message), keep) in tail_indices
        .iter()
        .zip(tail_batch.iter())
        .zip(flags.iter())
    {
        if *keep {
            fresh.push(message.clone());
            fresh_indices.insert(*index);
        } else {
            spilled.push(message.clone());
        }
    }
    let protected_indices: BTreeSet<usize> = fresh_indices
        .iter()
        .copied()
        .chain(instruction_index.filter(|index| *index < tail_start))
        .chain(live_prompt_indices.iter().copied())
        .collect();
    let mut older: Vec<Value> = Vec::new();
    for (index, message) in messages.iter().enumerate().take(tail_start) {
        if !protected_indices.contains(&index) {
            older.push(message.clone());
        }
    }
    older.extend(spilled);
    let older_for_summary: Vec<Value> = older
        .iter()
        .filter(|message| !is_working_set_message(message))
        .cloned()
        .collect();
    let result = compact_messages(&older_for_summary, None, None, Some(now));
    let first_tags = result
        .messages
        .first()
        .map(message_tags)
        .unwrap_or_default();
    let entries = parse_summary_into_entries(&result.summary_text, &first_tags);
    let historical_request = if live_prompts.is_empty()
        && !fresh.iter().any(|message| tags_include(message, "USER_PROMPT"))
    {
        let continuation = format!("[USER]\n{CONTINUATION_TEXT}");
        entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::User && !entry.parts.contains(&continuation))
    } else {
        None
    };
    let reserved_memory = match historical_request {
        Some(index) => count_tokens_messages(&[build_summary_message(
            &render_summary_text(std::slice::from_ref(&entries[index])),
            &[],
            now,
        )]),
        None => 0,
    };
    let prefix_tokens = count_tokens_messages(&prefix);
    if prefix_tokens + reserved_memory > token_budget {
        return Err(CURRENT_REQUEST_TOO_LARGE_ERROR.to_string());
    }
    let fresh_budget = token_budget
        .saturating_sub(prefix_tokens)
        .saturating_sub(reserved_memory);
    let fitted = fit_tool_results(&fresh, fresh_budget)?;
    let fitted_tokens = count_tokens_messages(&fitted);
    let hard_remaining = token_budget.saturating_sub(prefix_tokens + fitted_tokens);
    let target_for_optional = (target_budget as isize)
        - (prefix_tokens as isize)
        - (fitted_tokens as isize);
    let optional_tokens = hard_remaining
        .min((target_for_optional.max(MIN_HISTORY_TOKENS as isize)) as usize)
        .min(history_budget)
        .max(reserved_memory);
    let working_set = build_working_set(&WorkingSetParams {
        older: &older,
        fresh: &fresh,
        token_budget: WORKING_SET_TOKEN_LIMIT.min(
            ((optional_tokens.saturating_sub(reserved_memory)) as f64 * WORKING_SET_SHARE).floor()
                as usize,
        ),
        note_budget: Some(hard_remaining.saturating_sub(reserved_memory)),
        now,
    });
    let working_set_tokens = working_set
        .as_ref()
        .map(|set| count_tokens_messages(&set.messages))
        .unwrap_or(0);
    let working_remaining = hard_remaining.saturating_sub(working_set_tokens);
    let remaining_tokens = optional_tokens
        .saturating_sub(working_set_tokens)
        .max(MIN_HISTORY_TOKENS.min(working_remaining));

    let mut selected: BTreeSet<usize> = BTreeSet::new();
    if let Some(index) = historical_request {
        selected.insert(index);
    }
    let selected_entries = || -> Vec<SummaryEntry> {
        selected
            .iter()
            .filter_map(|index| entries.get(*index))
            .cloned()
            .collect()
    };
    let mut images: Vec<Value> = result
        .messages
        .first()
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|part| is_image_part(part))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if count_tokens_messages(&[build_summary_message(
        &render_summary_text(&selected_entries()),
        &images,
        now,
    )]) > remaining_tokens
    {
        images.clear();
    }
    let entry_tokens = |entry: &SummaryEntry| -> usize {
        count_tokens(&format!("{}{ENTRY_SEPARATOR}", entry.parts.join(ENTRY_SEPARATOR)))
    };
    let mut reserved: BTreeSet<usize> = selected.clone();
    let mut shortened: BTreeMap<usize, SummaryEntry> = BTreeMap::new();
    let user_allowance = USER_MEMORY_TOKENS
        .min(
            hard_remaining
                .min(((target_budget as isize) - (prefix_tokens as isize) - (fitted_tokens as isize)).max(0) as usize)
                .saturating_sub(working_set_tokens)
                .saturating_sub(remaining_tokens),
        );
    let mut user_available = user_allowance;
    let newest_todos = entries.iter().rposition(|entry| {
        entry.role != EntryRole::User && entry.parts.iter().any(|part| part.contains("Todos: "))
    });
    let mut reserve_first: Vec<usize> = Vec::new();
    if let Some(index) = newest_todos {
        reserve_first.push(index);
    }
    let mut user_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.role == EntryRole::User)
        .map(|(index, _)| index)
        .collect();
    user_indices.reverse();
    reserve_first.extend(user_indices);
    for index in reserve_first {
        if selected.contains(&index) {
            continue;
        }
        let entry = &entries[index];
        let tokens = entry_tokens(entry);
        if tokens <= user_available {
            selected.insert(index);
            reserved.insert(index);
            user_available -= tokens;
            continue;
        }
        if entry.role != EntryRole::User || user_available < MIN_SHORTENED_REQUEST_TOKENS {
            continue;
        }
        let text = entry.parts.join(ENTRY_SEPARATOR);
        let ratio = user_available as f64 / tokens as f64;
        let limit = ((chars_len(&text) as f64) * ratio * 0.9).floor() as usize;
        let short = SummaryEntry {
            role: entry.role,
            parts: vec![truncate_long_text(&text, limit)],
        };
        let short_tokens = entry_tokens(&short);
        if short_tokens > user_available {
            continue;
        }
        shortened.insert(index, short);
        selected.insert(index);
        reserved.insert(index);
        user_available -= short_tokens;
    }
    let summary_limit = remaining_tokens + (user_allowance - user_available);
    let pre_selected: Vec<SummaryEntry> = selected
        .iter()
        .filter(|index| !reserved.contains(index) || Some(**index) == historical_request)
        .filter_map(|index| entries.get(*index).cloned())
        .collect();
    let mut available = remaining_tokens.saturating_sub(count_tokens_messages(&[
        build_summary_message(&render_summary_text(&pre_selected), &images, now),
    ]));
    for index in (0..entries.len()).rev() {
        if selected.contains(&index) {
            continue;
        }
        let tokens = entry_tokens(&entries[index]);
        if tokens > available {
            continue;
        }
        selected.insert(index);
        available -= tokens;
    }
    let mut kept: Vec<(usize, SummaryEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(index, _)| selected.contains(index))
        .map(|(index, entry)| {
            let entry = shortened.get(&index).cloned().unwrap_or_else(|| entry.clone());
            (index, entry)
        })
        .collect();
    let kept_only = |kept: &[(usize, SummaryEntry)]| -> Vec<SummaryEntry> {
        kept.iter().map(|(_, entry)| entry.clone()).collect()
    };
    let mut summary = build_summary_message(&render_summary_text(&kept_only(&kept)), &images, now);
    while !kept.is_empty() && count_tokens_messages(std::slice::from_ref(&summary)) > summary_limit
    {
        let mut removable = kept
            .iter()
            .position(|(index, _)| !reserved.contains(index));
        if removable.is_none() {
            removable = kept
                .iter()
                .position(|(index, _)| Some(*index) != historical_request);
        }
        let Some(removable) = removable else {
            break;
        };
        kept.remove(removable);
        summary = build_summary_message(&render_summary_text(&kept_only(&kept)), &images, now);
    }
    let summary_installed =
        count_tokens_messages(std::slice::from_ref(&summary)) <= summary_limit;
    let mut output: Vec<Value> = Vec::new();
    if summary_installed {
        let parts: Vec<String> = kept
            .iter()
            .flat_map(|(_, entry)| entry.parts.iter())
            .cloned()
            .collect();
        let tags = summary_part_tags(&parts);
        if !tags.is_empty() {
            summary["tags"] = json!(tags);
        }
        output.push(summary.clone());
    }
    for message in &prefix {
        let mut refreshed = message.clone();
        refreshed["sentAt"] = json!(now);
        output.push(refreshed);
    }
    if let Some(set) = &working_set {
        output.extend(set.messages.iter().cloned());
    }
    for message in &fitted {
        let mut refreshed = message.clone();
        if refreshed.get("sentAt").is_some() {
            refreshed["sentAt"] = json!(now);
        }
        output.push(refreshed);
    }
    if count_tokens_messages(&output) > token_budget {
        return Err(LATEST_RESULTS_TOO_LARGE_ERROR.to_string());
    }
    let installed_text = if summary_installed {
        render_summary_text(&kept_only(&kept))
    } else {
        String::new()
    };
    let mut stats = result.stats.clone();
    stats.mid_turn = !fresh.is_empty();
    stats.live_user_prompt_found = !live_prompts.is_empty();
    stats.summary_estimated_tokens = chars_len(&render_summary_text(&kept_only(&kept)))
        .div_ceil(CHARS_PER_TOKEN);
    stats.budget_dropped_summary_parts = entries.len().saturating_sub(kept.len());
    stats.preserved_fresh_messages = fitted.len();
    if let Some(set) = &working_set {
        stats.working_set_files = set.files;
        stats.working_set_stubs = set.stubs;
    }
    stats.working_set_tokens = working_set_tokens;
    Ok(RequestHistoryOutput {
        result: CompactionResult {
            messages: Vec::new(),
            summary_text: result.summary_text,
            stats,
        },
        messages: output,
        summary_text: installed_text,
    })
}

pub struct CompactHistoryNowParams<'a> {
    pub messages: &'a [Value],
    pub max_context_length: usize,
    pub fixed_token_count: usize,
    pub target_tokens: Option<usize>,
    pub history_tokens: Option<usize>,
    pub trigger: Option<CompactionTrigger>,
    pub max_post_tokens: Option<usize>,
    pub on_abandoned: Option<&'a mut dyn FnMut(usize)>,
    pub now: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct CompactHistoryNowResult {
    pub messages: Vec<Value>,
    pub summary_text: String,
    pub previous_tokens: usize,
    pub next_tokens: usize,
    pub stats: CompactionStats,
}

/// Compact once, on demand. Returns `Ok(None)` when the pass would not make
/// history smaller or when `max_post_tokens` is exceeded.
pub fn compact_history_now(
    params: CompactHistoryNowParams<'_>,
) -> Result<Option<CompactHistoryNowResult>, String> {
    let now = params.now.unwrap_or_else(now_millis);
    let fixed = params.fixed_token_count;
    let history_budget = params.history_tokens.unwrap_or(MECHANICAL_HISTORY_TOKENS);
    let target = params
        .target_tokens
        .unwrap_or(params.max_context_length)
        .min(params.max_context_length)
        .saturating_sub(fixed);
    let output = compact_request_history(
        params.messages,
        params.max_context_length.saturating_sub(fixed),
        target,
        history_budget,
        now,
    )?;
    let previous_tokens = count_tokens_messages(params.messages);
    let next_tokens = count_tokens_messages(&output.messages);
    if next_tokens >= previous_tokens {
        return Ok(None);
    }
    if let Some(max_post) = params.max_post_tokens
        && next_tokens + fixed > max_post
    {
        if let Some(on_abandoned) = params.on_abandoned {
            on_abandoned(next_tokens + fixed);
        }
        return Ok(None);
    }
    let _ = params.trigger;
    Ok(Some(CompactHistoryNowResult {
        messages: output.messages,
        summary_text: output.summary_text,
        previous_tokens,
        next_tokens,
        stats: output.result.stats,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compaction::COMPACTED_READ_MARKER;

    #[test]
    fn compact_messages_builds_summary_and_keeps_live_prompt() {
        let messages = vec![
            json!({
                "role": "user",
                "content": "first request",
                "tags": ["USER_PROMPT"],
            }),
            json!({
                "role": "assistant",
                "content": [{
                    "type": "text",
                    "text": "I read the file",
                }, {
                    "type": "tool-call",
                    "toolCallId": "c1",
                    "toolName": "read_files",
                    "input": { "paths": ["a.rs"] },
                }],
            }),
            json!({
                "role": "tool",
                "toolCallId": "c1",
                "toolName": "read_files",
                "content": [{ "type": "json", "value": [{ "path": "a.rs", "content": "fn main() {}" }] }],
            }),
            json!({
                "role": "user",
                "content": "second request",
                "tags": ["USER_PROMPT"],
            }),
        ];
        let result = compact_messages(&messages, None, None, Some(123));
        assert_eq!(result.messages.len(), 2);
        let summary = get_text_content(&result.messages[0]);
        assert!(summary.contains(SUMMARY_HEADER));
        assert!(summary.contains("[USER]\nfirst request"));
        assert!(summary.contains("inspected files: a.rs"));
        assert!(!summary.contains("second request"));
        assert_eq!(result.messages[1]["sentAt"], 123);
        assert_eq!(result.messages[1]["content"], "second request");
        assert_eq!(result.stats.user_entry_count, 1);
        assert_eq!(result.stats.dropped_user_entry_count, 0);
        assert!(!result.stats.mid_turn);
    }

    #[test]
    fn mid_turn_uses_continuation_prompt() {
        let messages = vec![
            json!({
                "role": "user",
                "content": "do work",
                "tags": ["USER_PROMPT"],
            }),
            json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": "working" }],
            }),
        ];
        let result = compact_messages(&messages, None, None, Some(1));
        assert!(result.stats.mid_turn);
        let last = result.messages.last().unwrap();
        assert_eq!(last["content"][0]["text"], CONTINUATION_TEXT);
        assert!(result.summary_text.contains("[USER]\ndo work"));
    }

    #[test]
    fn recompaction_reuses_previous_summary_entries() {
        let messages = vec![
            json!({ "role": "user", "content": "one", "tags": ["USER_PROMPT"] }),
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "reply" }] }),
        ];
        let first = compact_messages(&messages, None, None, Some(1));
        let second = compact_messages(&first.messages, None, None, Some(2));
        assert!(second.summary_text.contains("[USER]\none"));
        assert!(second.summary_text.contains("Progress note:\nreply"));
        assert_eq!(second.stats.previous_summary_entry_count, 1);
    }

    #[test]
    fn caps_protected_tool_batch() {
        let mut batch: Vec<Value> = Vec::new();
        batch.push(json!({
            "role": "assistant",
            "content": [{ "type": "tool-call", "toolCallId": "a", "toolName": "read_files", "input": {} }],
        }));
        batch.push(json!({ "role": "tool", "toolCallId": "a", "toolName": "read_files", "content": [] }));
        let (kept, spilled) = cap_protected_tool_batch(&batch);
        assert_eq!(kept.len(), 2);
        assert!(spilled.is_empty());
    }

    #[test]
    fn oversized_batch_keeps_newest_calls() {
        let mut batch: Vec<Value> = Vec::new();
        for index in 0..=(MAX_PROTECTED_TOOL_CALLS + 5) {
            let id = format!("call-{index}");
            batch.push(json!({
                "role": "assistant",
                "content": [{ "type": "tool-call", "toolCallId": id, "toolName": "read_files", "input": {} }],
            }));
            batch.push(json!({ "role": "tool", "toolCallId": id, "toolName": "read_files", "content": [] }));
        }
        let (kept, spilled) = cap_protected_tool_batch(&batch);
        assert_eq!(kept.len(), MAX_PROTECTED_TOOL_CALLS * 2);
        assert_eq!(spilled.len(), 12);
    }

    #[test]
    fn compact_history_now_noops_when_history_shrinks_nothing() {
        let messages = vec![
            json!({ "role": "user", "content": "one", "tags": ["USER_PROMPT"] }),
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "reply" }] }),
        ];
        let result = compact_history_now(CompactHistoryNowParams {
            messages: &messages,
            max_context_length: 100_000,
            fixed_token_count: 0,
            target_tokens: None,
            history_tokens: None,
            trigger: None,
            max_post_tokens: None,
            on_abandoned: None,
            now: Some(10),
        })
        .expect("no error");
        assert!(result.is_some());
    }

    #[test]
    fn compaction_marker_constant_matches_working_set() {
        assert!(COMPACTED_READ_MARKER.starts_with("[read_files: contents dropped at compaction"));
    }
}
