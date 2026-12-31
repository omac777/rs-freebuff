//! Turn progress detection: consecutive steps that changed nothing and
//! returned nothing new. Ported from
//! `packages/agent-runtime/src/util/turn-progress.ts`.

use std::collections::HashSet;

use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::file_edit_loop::is_rejected_edit;
use crate::truncated_write_guard::is_file_mutating_tool;

/// Consecutive model steps with no progress that end a root turn.
pub const NO_PROGRESS_STOP_THRESHOLD: usize = 40;

pub const NO_PROGRESS_STOP_MESSAGE: &str = "I stopped here because my last 40 steps changed no files and returned nothing new. This task is not finished. Tell me what to try differently, or switch model, and I'll pick it up from here.";

/// Bookkeeping, not work: a new to-do list is not a new fact about the task.
const BOOKKEEPING_TOOLS: [&str; 12] = [
    "think_deeply",
    "set_output",
    "set_messages",
    "add_message",
    "update_subgoal",
    "create_plan",
    "render_ui",
    "suggest_followups",
    "suggest_prompts",
    "task_completed",
    "report_project_profile",
    "write_todos",
];

#[derive(Debug, Clone, PartialEq)]
pub struct StepToolCall {
    pub tool_call_id: String,
    pub tool_name: String,
    pub input: Value,
}

/// Counts the consecutive steps of one turn that made no progress.
#[derive(Debug, Default)]
pub struct TurnProgress {
    seen: HashSet<String>,
    steps_without_progress: usize,
}

impl TurnProgress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take one step's calls and results; return the streak it leaves.
    pub fn record_step(&mut self, calls: &[StepToolCall], results: &[Value]) -> usize {
        let mut progressed = false;
        for result in results {
            let tool_name = result
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("");
            if is_file_mutating_tool(tool_name) {
                if !is_rejected_edit(result) {
                    progressed = true;
                }
                continue;
            }
            if BOOKKEEPING_TOOLS.contains(&tool_name) {
                continue;
            }
            let tool_call_id = result
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let input = calls
                .iter()
                .find(|call| call.tool_call_id == tool_call_id)
                .map(|call| call.input.clone());
            let payload = json!([tool_name, input, result.get("content")]);
            let digest = Sha256::digest(payload.to_string().as_bytes());
            let fingerprint = base64::engine::general_purpose::STANDARD.encode(digest);
            if self.seen.insert(fingerprint) {
                progressed = true;
            }
        }
        self.steps_without_progress = if progressed {
            0
        } else {
            self.steps_without_progress + 1
        };
        self.steps_without_progress
    }

    /// A message from the user is a new start, whatever came before it.
    pub fn reset(&mut self) {
        self.steps_without_progress = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_unchanged_results_count_as_no_progress() {
        let mut progress = TurnProgress::new();
        let calls = vec![StepToolCall {
            tool_call_id: "c1".into(),
            tool_name: "read_files".into(),
            input: json!({"paths": ["a.rs"]}),
        }];
        let result = json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1",
                            "content": [{"type": "json", "value": {"path": "a.rs", "content": "x"}}]});
        assert_eq!(progress.record_step(&calls, std::slice::from_ref(&result)), 0);
        assert_eq!(progress.record_step(&calls, std::slice::from_ref(&result)), 1);
        progress.reset();
        assert_eq!(progress.record_step(&calls, &[]), 1);
    }

    #[test]
    fn accepted_edit_is_progress() {
        let mut progress = TurnProgress::new();
        let calls = vec![StepToolCall {
            tool_call_id: "c1".into(),
            tool_name: "write_file".into(),
            input: json!({}),
        }];
        let result = json!({"role": "tool", "toolName": "write_file", "toolCallId": "c1",
                            "content": [{"type": "json", "value": {"message": "wrote"}}]});
        assert_eq!(progress.record_step(&calls, &[result]), 0);
    }
}
