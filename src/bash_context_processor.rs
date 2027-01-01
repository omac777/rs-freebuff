//! Turn pending bash executions into chat history and prompt context.
//!
//! Port of `cli/src/utils/bash-context-processor.ts`.

use serde_json::Value;

use crate::bash_messages::{
    BuildBashHistoryParams, PendingBashMessage, RunTerminalToolResultParams,
    build_bash_history_messages, create_run_terminal_tool_result, format_bash_context_for_prompt,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BashContext {
    pub bash_messages: Vec<Value>,
    pub bash_context_for_prompt: String,
}

/// Convert pending bash messages into history messages and prompt context.
pub fn process_bash_context(pending_bash_messages: &[PendingBashMessage]) -> BashContext {
    let bash_context_for_prompt = format_bash_context_for_prompt(pending_bash_messages);
    let mut bash_messages = Vec::new();
    for bash in pending_bash_messages {
        if bash.added_to_history == Some(true) {
            continue;
        }
        let tool_call_id = uuid::Uuid::new_v4().to_string();
        let cwd = bash
            .cwd
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
        let tool_result_output = create_run_terminal_tool_result(&RunTerminalToolResultParams {
            command: bash.command.clone(),
            cwd: cwd.clone(),
            stdout: Some(bash.stdout.clone()).filter(|value| !value.is_empty()),
            stderr: Some(bash.stderr.clone()).filter(|value| !value.is_empty()),
            exit_code: bash.exit_code,
            error_message: None,
        });
        let output_json = serde_json::to_string(&tool_result_output).unwrap_or_default();
        let (assistant_message, _) = build_bash_history_messages(&BuildBashHistoryParams {
            command: bash.command.clone(),
            cwd,
            tool_call_id: Some(tool_call_id),
            output: Some(output_json),
            is_complete: true,
        });
        bash_messages.push(assistant_message);
    }
    BashContext {
        bash_messages,
        bash_context_for_prompt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_history_added_commands() {
        let pending = vec![
            PendingBashMessage {
                id: "1".to_string(),
                command: "ls".to_string(),
                exit_code: 0,
                cwd: Some("/tmp".to_string()),
                added_to_history: Some(true),
                ..Default::default()
            },
            PendingBashMessage {
                id: "2".to_string(),
                command: "pwd".to_string(),
                stdout: "/tmp".to_string(),
                exit_code: 0,
                cwd: Some("/tmp".to_string()),
                ..Default::default()
            },
        ];
        let context = process_bash_context(&pending);
        assert_eq!(context.bash_messages.len(), 1);
        assert!(context.bash_context_for_prompt.contains("Command: pwd"));
    }
}
