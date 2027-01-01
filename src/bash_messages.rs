//! Bash history messages and prompt context formatting.
//!
//! Port of `cli/src/utils/bash-messages.ts`.

use serde_json::{Map, Value, json};

use crate::helpers::format_timestamp;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PendingBashMessage {
    pub id: String,
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i64,
    pub is_running: bool,
    pub start_time: Option<f64>,
    pub cwd: Option<String>,
    pub added_to_history: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct RunTerminalToolResultParams {
    pub command: String,
    pub cwd: String,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub exit_code: i64,
    pub error_message: Option<String>,
}

/// Build the JSON tool result output for a run_terminal_command call.
pub fn create_run_terminal_tool_result(params: &RunTerminalToolResultParams) -> Vec<Value> {
    if let Some(error_message) = params
        .error_message
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        return vec![json!({
            "type": "json",
            "value": {
                "command": params.command,
                "startingCwd": params.cwd,
                "errorMessage": error_message,
            }
        })];
    }
    let stdout = params
        .stdout
        .clone()
        .filter(|value| !value.is_empty())
        .map(Value::String)
        .unwrap_or(Value::Null);
    let stderr = params
        .stderr
        .clone()
        .filter(|value| !value.is_empty())
        .map(Value::String)
        .unwrap_or(Value::Null);
    vec![json!({
        "type": "json",
        "value": {
            "command": params.command,
            "startingCwd": params.cwd,
            "stdout": stdout,
            "stderr": stderr,
            "exitCode": params.exit_code,
        }
    })]
}

#[derive(Debug, Clone, Default)]
pub struct BuildBashHistoryParams {
    pub command: String,
    pub cwd: String,
    pub tool_call_id: Option<String>,
    pub output: Option<String>,
    pub is_complete: bool,
}

/// Build assistant message with a run_terminal_command tool block.
pub fn build_bash_history_messages(params: &BuildBashHistoryParams) -> (Value, String) {
    let tool_call_id = params
        .tool_call_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let output = params.output.clone().unwrap_or_else(|| "...".to_string());
    let tool_block = json!({
        "type": "tool",
        "toolName": "run_terminal_command",
        "toolCallId": tool_call_id,
        "input": { "command": params.command },
        "output": output,
    });
    let mut metadata = Map::new();
    metadata.insert("bashCwd".into(), json!(params.cwd));
    let assistant_message = json!({
        "id": format!("bash-result-{tool_call_id}"),
        "variant": "ai",
        "content": "",
        "blocks": [tool_block],
        "timestamp": format_timestamp(),
        "isComplete": params.is_complete,
        "metadata": Value::Object(metadata),
    });
    (assistant_message, tool_call_id)
}

fn current_dir_string() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Format pending bash messages as prompt context.
pub fn format_bash_context_for_prompt(pending_bash_messages: &[PendingBashMessage]) -> String {
    let completed: Vec<&PendingBashMessage> = pending_bash_messages
        .iter()
        .filter(|message| !message.is_running)
        .collect();
    if completed.is_empty() {
        return String::new();
    }
    let commands_context = completed
        .iter()
        .map(|bash| {
            let cwd = bash
                .cwd
                .clone()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(current_dir_string);
            let mut result = format!(
                "Command: {}\nDirectory: {}\nExit code: {}",
                bash.command, cwd, bash.exit_code
            );
            if !bash.stdout.is_empty() {
                result.push_str(&format!("\nStdout:\n{}", bash.stdout));
            }
            if !bash.stderr.is_empty() {
                result.push_str(&format!("\nStderr:\n{}", bash.stderr));
            }
            result
        })
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    format!(
        "<user_terminal_commands>\nThe user ran the following terminal command(s) before this message:\n\n{commands_context}\n</user_terminal_commands>\n\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_history_and_context() {
        let params = BuildBashHistoryParams {
            command: "ls".to_string(),
            cwd: "/tmp".to_string(),
            tool_call_id: Some("call-1".to_string()),
            output: Some("out".to_string()),
            is_complete: true,
        };
        let (message, call_id) = build_bash_history_messages(&params);
        assert_eq!(call_id, "call-1");
        assert_eq!(
            message.get("id").and_then(Value::as_str),
            Some("bash-result-call-1")
        );
        let pending = vec![PendingBashMessage {
            id: "1".to_string(),
            command: "pwd".to_string(),
            stdout: "/tmp".to_string(),
            exit_code: 0,
            cwd: Some("/tmp".to_string()),
            ..Default::default()
        }];
        let context = format_bash_context_for_prompt(&pending);
        assert!(context.contains("Command: pwd"));
        assert!(context.contains("Stdout:\n/tmp"));
    }
}
