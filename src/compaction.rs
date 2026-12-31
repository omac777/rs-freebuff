//! Compaction policy helpers and post-compaction follow-up measurement.
//! Ported from `packages/agent-runtime/src/compaction.ts`,
//! `packages/agent-runtime/src/compaction-followup.ts`, and
//! `contextPrunerBudgetForModel` in `common/src/constants/model-config.ts`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::token_counter::{count_tokens_json, count_tokens_messages};

const SUMMARY_LIMIT: usize = 6_000;
const MAX_OUTPUT_TOKENS: usize = 16_384;
const SUMMARY_OUTPUT_SHARE: f64 = 0.5;
/// The share of the trigger threshold a compaction's result may occupy.
const COMPACTION_LOW_WATER: f64 = 0.85;

/// Starts the content of a file the compaction did not carry.
pub const COMPACTED_READ_MARKER: &str = "[read_files: contents dropped at compaction";

pub const COMPACTION_FOLLOWUP_EVENT: &str = "context_compaction.followup";

const KIMI_K27_CODE_MODEL: &str = "moonshotai/kimi-k2.7-code";
const DEEPSEEK_V4_FLASH_MODEL: &str = "deepseek/deepseek-v4-flash";
const DEEPSEEK_V4_FLASH_FAST_MODEL: &str = "deepseek/deepseek-v4-flash-fast";
pub const DEEPSEEK_FLASH_CONTEXT_BUDGET: usize = 375_000;

/// Context-pruner budget for a model id.
pub fn context_pruner_budget_for_model(model: Option<&str>) -> usize {
    match model {
        Some(KIMI_K27_CODE_MODEL) => 250_000,
        Some(DEEPSEEK_V4_FLASH_MODEL | DEEPSEEK_V4_FLASH_FAST_MODEL) => {
            DEEPSEEK_FLASH_CONTEXT_BUDGET
        }
        _ => 400_000,
    }
}

/// Context budget a template's compactContext sets, or the model default.
pub fn context_budget_for_template(model: Option<&str>, max_context_length: Option<usize>) -> usize {
    max_context_length.unwrap_or_else(|| context_pruner_budget_for_model(model))
}

/// What triggered a compaction, matching the context-pruner's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionTrigger {
    ContextLimit,
    CacheExpiry,
    ContextLimitAndCacheExpiry,
}

impl CompactionTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ContextLimit => "context_limit",
            Self::CacheExpiry => "cache_expiry",
            Self::ContextLimitAndCacheExpiry => "context_limit_and_cache_expiry",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "context_limit" => Some(Self::ContextLimit),
            "cache_expiry" => Some(Self::CacheExpiry),
            "context_limit_and_cache_expiry" => Some(Self::ContextLimitAndCacheExpiry),
            _ => None,
        }
    }
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

/// The live request compaction keeps verbatim: the instructions prompt and
/// the trailing user prompts.
fn live_request(messages: &[Value]) -> Vec<Value> {
    let last_prompt = messages
        .iter()
        .rposition(|message| tags_include(message, "USER_PROMPT"));
    let prompt_start = match last_prompt {
        Some(mut start) => {
            while start > 0 && tags_include(&messages[start - 1], "USER_PROMPT") {
                start -= 1;
            }
            start
        }
        None => return Vec::new(),
    };
    let live: Vec<Value> = messages[prompt_start..]
        .iter()
        .filter(|message| tags_include(message, "USER_PROMPT"))
        .cloned()
        .collect();
    match messages
        .iter()
        .rfind(|message| tags_include(message, "INSTRUCTIONS_PROMPT"))
    {
        Some(instructions) => {
            let mut result = vec![instructions.clone()];
            result.extend(live);
            result
        }
        None => live,
    }
}

fn summary_budget(
    max_context_length: usize,
    fixed_token_count: usize,
    suffix_tokens: usize,
    max_output_tokens: Option<u64>,
) -> usize {
    let output_tokens = match max_output_tokens {
        Some(tokens) if tokens > 0 => (tokens as usize).min(MAX_OUTPUT_TOKENS),
        _ => MAX_OUTPUT_TOKENS,
    };
    let room = (max_context_length as i64 - fixed_token_count as i64 - suffix_tokens as i64) / 3;
    let room = room.max(0) as usize;
    let share = ((output_tokens as f64) * SUMMARY_OUTPUT_SHARE).floor() as usize;
    SUMMARY_LIMIT.min(room).min(share)
}

/// The most an automatic compaction may leave behind.
pub fn automatic_compaction_post_ceiling(threshold_tokens: usize) -> usize {
    ((threshold_tokens as f64) * COMPACTION_LOW_WATER).floor() as usize
}

/// The context a compaction is assumed to leave behind.
pub fn compacted_context_ceiling(
    messages: &[Value],
    max_context_length: usize,
    fixed_token_count: usize,
    max_output_tokens: Option<u64>,
) -> usize {
    let suffix_tokens = count_tokens_messages(&live_request(messages));
    let budget = summary_budget(
        max_context_length,
        fixed_token_count,
        suffix_tokens,
        max_output_tokens,
    );
    fixed_token_count + suffix_tokens + budget
}

/// Whether an automatic compaction at `threshold_tokens` leaves real room.
pub fn automatic_compaction_is_worthwhile(
    messages: &[Value],
    max_context_length: usize,
    threshold_tokens: usize,
    fixed_token_count: usize,
    max_output_tokens: Option<u64>,
) -> bool {
    compacted_context_ceiling(
        messages,
        max_context_length,
        fixed_token_count,
        max_output_tokens,
    ) <= automatic_compaction_post_ceiling(threshold_tokens)
}

/// Format an integer with commas, like `toLocaleString('en-US')`.
fn format_en_us(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Why the run stops when compaction left it over the hard budget.
pub fn compaction_over_budget_message(max_context_length: usize, byok: bool) -> String {
    let remedy = if byok {
        "give a BYOK connection a larger context window if its model supports one"
    } else {
        "switch to a model with a larger context window"
    };
    format!(
        "Compaction could not bring this conversation under the model's {}-token context budget. History has been preserved. Start a new thread, or {remedy}.",
        format_en_us(max_context_length)
    )
}

/// Whether the provider refused the request because the prompt is too long.
pub fn is_context_overflow_refusal(status_code: Option<u16>, message: &str) -> bool {
    if status_code != Some(400) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("maximum context length") || lower.contains("prompt is too long")
}

// ---------------------------------------------------- post-compaction window

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionWindow {
    pub compaction_id: Option<String>,
    pub trigger: String,
    pub opened_at_ms: u64,
    /// Every tool call already in the compacted history.
    pub carried_call_ids: BTreeSet<String>,
    /// Files read before the compaction whose results did not survive it.
    pub elided_paths: BTreeSet<String>,
}

struct ReadCall {
    tool_call_id: String,
    paths: Vec<String>,
}

fn read_calls(messages: &[Value]) -> Vec<ReadCall> {
    let mut calls = Vec::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in content {
            if part.get("type").and_then(Value::as_str) != Some("tool-call")
                || part.get("toolName").and_then(Value::as_str) != Some("read_files")
            {
                continue;
            }
            let paths = part
                .get("input")
                .and_then(|input| input.get("paths"))
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| match entry {
                            Value::String(path) if !path.is_empty() => Some(path.clone()),
                            Value::Object(object) => object
                                .get("path")
                                .and_then(Value::as_str)
                                .filter(|path| !path.is_empty())
                                .map(str::to_string),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            calls.push(ReadCall {
                tool_call_id: part
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                paths,
            });
        }
    }
    calls
}

fn tool_call_ids(messages: &[Value]) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in content {
            if part.get("type").and_then(Value::as_str) == Some("tool-call")
                && let Some(id) = part.get("toolCallId").and_then(Value::as_str)
            {
                ids.insert(id.to_string());
            }
        }
    }
    ids
}

/// Paths whose contents a history's read_files results actually hold.
fn held_paths(messages: &[Value]) -> BTreeSet<String> {
    let mut held = BTreeSet::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("tool")
            || message.get("toolName").and_then(Value::as_str) != Some("read_files")
        {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in content {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(files) = part.get("value").and_then(Value::as_array) else {
                continue;
            };
            for file in files {
                let Some(path) = file.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let dropped = file
                    .get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|content| content.starts_with(COMPACTED_READ_MARKER));
                if !dropped {
                    held.insert(path.to_string());
                }
            }
        }
    }
    held
}

/// Open the window a compaction starts.
pub fn open_compaction_window(
    compaction_id: Option<&str>,
    before: &[Value],
    after: &[Value],
    trigger: &str,
    now_ms: Option<u64>,
) -> CompactionWindow {
    let carried_paths = held_paths(after);
    let elided_paths = read_calls(before)
        .into_iter()
        .flat_map(|call| call.paths)
        .filter(|path| !carried_paths.contains(path))
        .collect();
    CompactionWindow {
        compaction_id: compaction_id.map(str::to_string),
        trigger: trigger.to_string(),
        opened_at_ms: now_ms.unwrap_or_else(now_millis),
        carried_call_ids: tool_call_ids(after),
        elided_paths,
    }
}

/// The numbers the window's event carries.
pub fn measure_compaction_window(window: &CompactionWindow, messages: &[Value]) -> Value {
    let new_calls: Vec<ReadCall> = read_calls(messages)
        .into_iter()
        .filter(|call| !window.carried_call_ids.contains(&call.tool_call_id))
        .collect();
    let new_call_ids: BTreeSet<String> = new_calls
        .iter()
        .map(|call| call.tool_call_id.clone())
        .collect();
    let read_paths_after: BTreeSet<String> = new_calls
        .iter()
        .flat_map(|call| call.paths.iter().cloned())
        .collect();
    let mut read_tokens_after = 0usize;
    for message in messages {
        if message.get("role").and_then(Value::as_str) == Some("tool")
            && new_call_ids.contains(message.get("toolCallId").and_then(Value::as_str).unwrap_or(""))
        {
            read_tokens_after += count_tokens_json(message.get("content").unwrap_or(&Value::Null));
        }
    }
    let tool_calls_after = tool_call_ids(messages)
        .into_iter()
        .filter(|id| !window.carried_call_ids.contains(id))
        .count();
    let reread_paths = read_paths_after
        .iter()
        .filter(|path| window.elided_paths.contains(*path))
        .count();
    json!({
        "elided_read_paths": window.elided_paths.len(),
        "read_calls_after": new_calls.len(),
        "read_paths_after": read_paths_after.len(),
        "reread_paths": reread_paths,
        "read_tokens_after": read_tokens_after,
        "tool_calls_after": tool_calls_after,
    })
}

/// Build the content-free follow-up log entry for a closing window.
pub fn close_compaction_window(
    window: &CompactionWindow,
    messages: &[Value],
    ended_by: &str,
    next_trigger: Option<&str>,
    run_id: Option<&str>,
    model: Option<&str>,
    now_ms: Option<u64>,
) -> Value {
    let now = now_ms.unwrap_or_else(now_millis);
    let measured = measure_compaction_window(window, messages);
    json!({
        "axiomEvent": COMPACTION_FOLLOWUP_EVENT,
        "compaction_id": window.compaction_id,
        "agent_run_id": run_id,
        "model": model,
        "trigger_reason": window.trigger,
        "ended_by": ended_by,
        "next_trigger_reason": next_trigger,
        "elided_read_paths": measured["elided_read_paths"],
        "read_calls_after": measured["read_calls_after"],
        "read_paths_after": measured["read_paths_after"],
        "reread_paths": measured["reread_paths"],
        "read_tokens_after": measured["read_tokens_after"],
        "tool_calls_after": measured["tool_calls_after"],
        "window_ms": now.saturating_sub(window.opened_at_ms),
    })
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_compaction_room_checks() {
        // A short history with small fixed costs leaves room under the ceiling.
        let messages = vec![
            json!({"role": "user", "content": "go", "tags": ["USER_PROMPT"]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "hi"}]}),
        ];
        assert!(automatic_compaction_is_worthwhile(
            &messages,
            100_000,
            80_000,
            10_000,
            None
        ));
        // A tiny window cannot hold the fixed prefix and mostly live request.
        assert!(!automatic_compaction_is_worthwhile(
            &messages,
            32_000,
            26_000,
            24_000,
            None
        ));
        assert_eq!(automatic_compaction_post_ceiling(88_000), 74_800);
    }

    #[test]
    fn over_budget_message_formats_and_varies_by_byok() {
        let hosted = compaction_over_budget_message(400_000, false);
        assert!(hosted.contains("400,000-token"));
        assert!(hosted.contains("switch to a model with a larger context window"));
        let byok = compaction_over_budget_message(32_000, true);
        assert!(byok.contains("give a BYOK connection"));
    }

    #[test]
    fn overflow_refusal_matches_status_and_words() {
        assert!(is_context_overflow_refusal(
            Some(400),
            "This model's maximum context length is 128000 tokens"
        ));
        assert!(is_context_overflow_refusal(Some(400), "prompt is too long"));
        assert!(!is_context_overflow_refusal(Some(500), "prompt is too long"));
        assert!(!is_context_overflow_refusal(Some(400), "bad request"));
    }

    #[test]
    fn context_budget_tiers_follow_the_model() {
        assert_eq!(context_pruner_budget_for_model(Some("moonshotai/kimi-k2.7-code")), 250_000);
        assert_eq!(
            context_pruner_budget_for_model(Some("deepseek/deepseek-v4-flash")),
            375_000
        );
        assert_eq!(
            context_pruner_budget_for_model(Some("deepseek/deepseek-v4-flash-fast")),
            375_000
        );
        assert_eq!(context_pruner_budget_for_model(Some("other")), 400_000);
        assert_eq!(context_budget_for_template(Some("other"), Some(10_000)), 10_000);
    }

    #[test]
    fn compaction_window_counts_rereads_of_elided_files() {
        let before = vec![
            json!({"role": "assistant", "content": [{
                "type": "tool-call", "toolCallId": "c1", "toolName": "read_files",
                "input": {"paths": ["a.rs", {"path": "b.rs"}]}
            }]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": [
                {"type": "json", "value": [{"path": "a.rs", "content": "x"}]}
            ]}),
        ];
        let after = vec![
            json!({"role": "assistant", "content": [{
                "type": "tool-call", "toolCallId": "c2", "toolName": "read_files",
                "input": {"paths": ["a.rs"]}
            }]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c2", "content": [
                {"type": "json", "value": [{"path": "a.rs", "content": "[read_files: contents dropped at compaction x]"}]}
            ]}),
        ];
        let window = open_compaction_window(Some("k1"), &before, &after, "context_limit", Some(100));
        assert_eq!(
            window.elided_paths,
            BTreeSet::from(["a.rs".to_string(), "b.rs".to_string()])
        );
        let messages = vec![
            json!({"role": "assistant", "content": [{
                "type": "tool-call", "toolCallId": "c3", "toolName": "read_files",
                "input": {"paths": ["b.rs"]}
            }]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c3", "content": [
                {"type": "json", "value": [{"path": "b.rs", "content": "y"}]}
            ]}),
        ];
        let measured = measure_compaction_window(&window, &messages);
        assert_eq!(measured["elided_read_paths"], 2);
        assert_eq!(measured["read_calls_after"], 1);
        assert_eq!(measured["reread_paths"], 1);
        assert_eq!(measured["tool_calls_after"], 1);
        let closed = close_compaction_window(
            &window,
            &messages,
            "run_end",
            None,
            Some("run-1"),
            Some("model"),
            Some(250),
        );
        assert_eq!(closed["axiomEvent"], COMPACTION_FOLLOWUP_EVENT);
        assert_eq!(closed["window_ms"], 150);
        assert_eq!(closed["ended_by"], "run_end");
    }
}
