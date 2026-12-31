//! Agent session state and long tool-result capping, ported from
//! `common/src/types/session-state.ts` and
//! `packages/agent-runtime/src/util/tool-output-cap.ts`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// The most one tool result may put in context, in characters.
pub const TOOL_OUTPUT_CAP_CHARS: usize = 10_000;
/// What one `read_tool_output` call returns.
pub const TOOL_OUTPUT_PAGE_CHARS: usize = 10_000;
/// Kept per cut text: from its start to the end of the cut, at most this.
const STORED_TEXT_CHARS: usize = 200_000;
/// Kept results: the newest only.
const STORED_RESULTS: usize = 5;
/// A string shorter than this is never cut.
const MIN_CUT_CHARS: usize = 2_000;
/// Tools whose output can run long: command output and search hits.
const CAPPED_TOOLS: [&str; 3] = ["run_terminal_command", "terminal", "code_search"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subgoal {
    pub objective: Option<String>,
    pub status: Option<String>,
    pub plan: Option<String>,
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolMessage {
    pub tool_name: String,
    pub tool_call_id: String,
    /// Tool result parts in the Codebuff shape: `{"type":"json","value":...}`
    /// or `{"type":"media","data":...,"mediaType":...}`.
    pub content: Vec<Value>,
}

impl ToolMessage {
    pub fn json(tool_name: &str, tool_call_id: &str, value: Value) -> Self {
        Self {
            tool_name: tool_name.to_string(),
            tool_call_id: tool_call_id.to_string(),
            content: vec![json!({"type": "json", "value": value})],
        }
    }

    /// As a chat-completions history entry.
    pub fn to_history_message(&self) -> Value {
        json!({
            "role": "tool",
            "toolCallId": self.tool_call_id,
            "toolName": self.tool_name,
            "content": self.content,
        })
    }
}

/// A provider token receipt for the context at one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContextTokenBaseline {
    pub model: String,
    pub tokens: u64,
    pub estimated_tokens: u64,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct AgentState {
    pub agent_id: String,
    pub parent_id: Option<String>,
    pub agent_type: Option<String>,
    pub message_history: Vec<Value>,
    pub output: Option<Value>,
    /// Stored cut tool outputs, newest last, keyed by tool call id.
    pub tool_outputs: Vec<(String, BTreeMap<String, String>)>,
    pub subgoals: BTreeMap<String, Subgoal>,
    pub run_id: Option<String>,
    pub ancestor_run_ids: Vec<String>,
    pub subagents: Vec<String>,
    pub child_run_ids: Vec<String>,
    pub system_prompt: String,
    pub tool_definitions: BTreeMap<String, Value>,
    pub context_token_baseline: Option<ContextTokenBaseline>,
    pub context_token_count: u64,
    pub steps_remaining: Option<u32>,
    pub credits_used: u64,
    pub direct_credits_used: u64,
}

impl AgentState {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            ..Self::default()
        }
    }

    /// Keep the start and end of a long tool result in context and store the
    /// whole text on the state, where `read_tool_output` reads it.
    pub fn cap_tool_result(&mut self, result: &ToolMessage, tool_names: &[String]) -> ToolMessage {
        if !tool_names.iter().any(|name| name == "read_tool_output") {
            return result.clone();
        }
        if !CAPPED_TOOLS.contains(&result.tool_name.as_str()) {
            return result.clone();
        }
        let size: usize = result
            .content
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("json"))
            .filter_map(|part| part.get("value"))
            .map(|value| value.to_string().chars().count())
            .sum();
        if size <= TOOL_OUTPUT_CAP_CHARS {
            return result.clone();
        }

        let mut content = result.content.clone();
        let multiple_parts = content.len() > 1;
        let mut leaves: Vec<(String, String)> = Vec::new();
        for (index, part) in content.iter_mut().enumerate() {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(value) = part.get_mut("value") else {
                continue;
            };
            let prefix = if multiple_parts {
                index.to_string()
            } else {
                String::new()
            };
            collect_string_leaves(value, &prefix, &mut leaves);
        }
        let long: Vec<(String, String)> = leaves
            .into_iter()
            .filter(|(_, text)| text.chars().count() > MIN_CUT_CHARS)
            .collect();
        if long.is_empty() {
            return result.clone();
        }
        let long_chars: usize = long.iter().map(|(_, text)| text.chars().count()).sum();
        let limit = cut_length(
            &long.iter().map(|(_, text)| text.chars().count()).collect::<Vec<_>>(),
            size.saturating_sub(long_chars),
        );

        let mut stored: BTreeMap<String, String> = BTreeMap::new();
        let mut cut_map: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (path, text) in &long {
            let text_len = text.chars().count();
            if text_len <= limit {
                continue;
            }
            let field = if path.is_empty() {
                "text".to_string()
            } else {
                path.clone()
            };
            let head_chars = (limit * 2) / 3;
            let tail_chars = limit - head_chars;
            let chars: Vec<char> = text.chars().collect();
            let head: String = chars[..head_chars].iter().collect();
            let tail: String = chars[text_len - tail_chars..].iter().collect();
            let cut_end = text_len - tail_chars;
            let cut: String = chars[head_chars..cut_end].iter().collect();
            let kept = cut_end.min(STORED_TEXT_CHARS);
            let args = serde_json::to_string(&json!({
                "id": result.tool_call_id,
                "field": field,
                "offset": head_chars,
            }))
            .unwrap_or_default();
            let readable = if kept < cut_end {
                format!(" Only the first {} chars of them are kept.", kept - head_chars)
            } else {
                String::new()
            };
            let marker = format!(
                "[{} lines ({} chars) cut. The tool already ran.{} To read them: read_tool_output {}]",
                line_count(&cut),
                cut.chars().count(),
                readable,
                args
            );
            let new_text = format!("{head}\n{marker}\n{tail}");
            cut_map.insert(path.clone(), (new_text, field.clone()));
            stored.insert(field, chars[..kept].iter().collect());
        }
        if stored.is_empty() {
            return result.clone();
        }

        let mut replaced = content.clone();
        for (index, part) in replaced.iter_mut().enumerate() {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(value) = part.get_mut("value") else {
                continue;
            };
            let prefix = if multiple_parts {
                index.to_string()
            } else {
                String::new()
            };
            replace_string_leaves(value, &prefix, &cut_map);
        }
        content = replaced;

        self.tool_outputs.retain(|(id, _)| id != &result.tool_call_id);
        self.tool_outputs.push((result.tool_call_id.clone(), stored));
        while self.tool_outputs.len() > STORED_RESULTS {
            self.tool_outputs.remove(0);
        }
        ToolMessage {
            tool_name: result.tool_name.clone(),
            tool_call_id: result.tool_call_id.clone(),
            content,
        }
    }

    /// One page of a stored text, for `read_tool_output`.
    pub fn read_tool_output(&self, input: &Value) -> Value {
        let id = input.get("id").and_then(Value::as_str).unwrap_or("");
        let Some((_, fields)) = self
            .tool_outputs
            .iter()
            .rev()
            .find(|(stored_id, _)| stored_id == id)
        else {
            return json!({
                "error": format!("No stored output for id {id}. Only the newest {STORED_RESULTS} cut results are kept. Run the tool again with a narrower request."),
            });
        };
        let requested_field = input.get("field").and_then(Value::as_str);
        let field = match requested_field {
            Some(field) => field,
            None => match fields.keys().next() {
                Some(field) => field.as_str(),
                None => "",
            },
        };
        let Some(text) = fields.get(field) else {
            let requested = requested_field.unwrap_or("undefined");
            let available: Vec<&str> = fields.keys().map(String::as_str).collect();
            return json!({
                "error": format!(
                    "No field {requested} for id {id}. Fields: {}.",
                    available.join(", ")
                ),
            });
        };
        let offset = input
            .get("offset")
            .and_then(Value::as_f64)
            .map(|value| value.max(0.0).floor() as usize)
            .unwrap_or(0);
        let chars: Vec<char> = text.chars().collect();
        let end = chars.len().min(offset + TOOL_OUTPUT_PAGE_CHARS);
        let page: String = if offset < chars.len() {
            chars[offset.min(chars.len())..end].iter().collect()
        } else {
            String::new()
        };
        let mut value = json!({
            "id": input.get("id").and_then(Value::as_str).unwrap_or(""),
            "field": field,
            "offset": offset,
            "totalChars": chars.len(),
            "text": page,
        });
        if end < chars.len() {
            value["nextOffset"] = json!(end);
        }
        value
    }
}

fn collect_string_leaves(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) => out.push((path.to_string(), text.clone())),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let child = if path.is_empty() {
                    index.to_string()
                } else {
                    format!("{path}.{index}")
                };
                collect_string_leaves(item, &child, out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                collect_string_leaves(item, &child, out);
            }
        }
        _ => {}
    }
}

fn replace_string_leaves(
    value: &mut Value,
    path: &str,
    cuts: &BTreeMap<String, (String, String)>,
) {
    match value {
        Value::String(text) => {
            if let Some((new_text, _)) = cuts.get(path) {
                *text = new_text.clone();
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                let child = if path.is_empty() {
                    index.to_string()
                } else {
                    format!("{path}.{index}")
                };
                replace_string_leaves(item, &child, cuts);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                replace_string_leaves(item, &child, cuts);
            }
        }
        _ => {}
    }
}

fn cut_length(lengths: &[usize], fixed: usize) -> usize {
    let mut sorted = lengths.to_vec();
    sorted.sort_by(|left, right| right.cmp(left));
    let budget = TOOL_OUTPUT_CAP_CHARS as i64 - fixed as i64;
    for index in 0..sorted.len() {
        let rest: i64 = sorted[index + 1..].iter().map(|value| *value as i64).sum();
        let limit = (budget - rest).div_euclid((index + 1) as i64);
        let next = sorted.get(index + 1).copied().unwrap_or(0) as i64;
        if limit >= next {
            return (limit.max(MIN_CUT_CHARS as i64)) as usize;
        }
    }
    MIN_CUT_CHARS
}

fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.split('\n').count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn short_results_are_not_capped() {
        let mut state = AgentState::new("agent");
        let message = ToolMessage::json("run_terminal_command", "call-1", json!({"stdout": "ok"}));
        let capped = state.cap_tool_result(&message, &tool_names(&["read_tool_output"]));
        assert_eq!(capped, message);
        assert!(state.tool_outputs.is_empty());
    }

    #[test]
    fn long_output_is_cut_and_paged_back() {
        let mut state = AgentState::new("agent");
        let text = "a".repeat(30_000);
        let message = ToolMessage::json("run_terminal_command", "call-1", json!({"stdout": text}));
        let capped = state.cap_tool_result(&message, &tool_names(&["read_tool_output"]));
        let json_part = capped.content[0]["value"]["stdout"].as_str().unwrap();
        assert!(json_part.contains("cut. The tool already ran."));
        assert!(json_part.contains("read_tool_output {\"id\":\"call-1\",\"field\":\"stdout\""));
        let stored = &state.tool_outputs[0].1;
        assert_eq!(stored["stdout"].chars().count(), 30_000);

        let page = state.read_tool_output(&json!({"id": "call-1", "field": "stdout"}));
        assert_eq!(page["totalChars"], 30_000);
        assert_eq!(page["text"].as_str().unwrap().chars().count(), 10_000);
        assert_eq!(page["nextOffset"], 10_000);
        let last = state.read_tool_output(&json!({"id": "call-1", "field": "stdout", "offset": 25_000}));
        assert_eq!(last["text"].as_str().unwrap().chars().count(), 5_000);
        assert!(last.get("nextOffset").is_none());
    }

    #[test]
    fn cap_requires_the_reader_and_a_capped_tool() {
        let mut state = AgentState::new("agent");
        let text = "a".repeat(30_000);
        let message = ToolMessage::json("run_terminal_command", "call-1", json!({"stdout": text}));
        assert_eq!(state.cap_tool_result(&message, &tool_names(&["read_files"])), message);
        let other = ToolMessage::json("read_files", "call-2", json!({"content": text}));
        assert_eq!(state.cap_tool_result(&other, &tool_names(&["read_tool_output"])), other);
    }

    #[test]
    fn stored_outputs_keep_only_the_newest_five() {
        let mut state = AgentState::new("agent");
        for index in 0..6 {
            let text = "b".repeat(30_000);
            let message = ToolMessage::json(
                "code_search",
                &format!("call-{index}"),
                json!({"stdout": text}),
            );
            let _ = state.cap_tool_result(&message, &tool_names(&["read_tool_output"]));
        }
        assert_eq!(state.tool_outputs.len(), 5);
        assert!(!state.tool_outputs.iter().any(|(id, _)| id == "call-0"));
        let missing = state.read_tool_output(&json!({"id": "call-0"}));
        assert!(missing["error"].as_str().unwrap().contains("No stored output for id call-0"));
        let wrong = state.read_tool_output(&json!({"id": "call-1", "field": "nope"}));
        assert!(wrong["error"].as_str().unwrap().contains("No field nope for id call-1"));
    }
}
