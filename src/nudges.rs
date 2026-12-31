//! Turn-end nudges and reminders. Ported from
//! `empty-final-reply-nudge.ts`, `suggest-prompts-before-answer.ts`,
//! `followup-todo-nudge.ts` and `todo-progress-reminder.ts` in
//! `packages/agent-runtime/src/util/`.

use serde_json::Value;

use crate::think_tags::strip_think_tags;
use crate::todo_loop::parse_todos;
use crate::tools::session::todo_list_key;

// ------------------------------------------------------------ empty final reply

pub const EMPTY_FINAL_REPLY_TAG: &str = "EMPTY_FINAL_REPLY";
pub const EMPTY_FINAL_REPLY_MESSAGE: &str = "Your last response had no text for the user. Give your final answer now: what you found or did, and anything still open. Call a tool only if the work is unfinished.";
pub const EMPTY_FINAL_REPLY_EVENT: &str = "agent.empty_final_reply_nudge";

/// A root step about to end the turn with no visible text, and no tool call or
/// only render_ui buttons, gets one more step. Once per user prompt.
pub fn ends_on_empty_final_reply(
    tool_calls: &[String],
    response_text: &str,
    history: &[Value],
) -> bool {
    if tool_calls.iter().any(|name| name != "render_ui")
        || !strip_think_tags(response_text).trim().is_empty()
    {
        return false;
    }
    for message in history.iter().rev() {
        if tags_include(message, EMPTY_FINAL_REPLY_TAG) {
            return false;
        }
        if message.get("role").and_then(Value::as_str) == Some("user")
            && tags_include(message, "USER_PROMPT")
        {
            break;
        }
    }
    true
}

// --------------------------------------------------- suggest prompts before answer

pub const SUGGEST_PROMPTS_BEFORE_ANSWER_TAG: &str = "SUGGEST_PROMPTS_BEFORE_ANSWER";
pub const SUGGEST_PROMPTS_BEFORE_ANSWER_MESSAGE: &str = "Your last message suggested follow-ups but held only a short line. If you have an answer or result for the user, write it now as plain text. If that line was your whole answer, add nothing. Do not suggest follow-ups again this turn.";

const ANSWER_MIN_CHARS: usize = 300;

pub const FOLLOWUP_SUGGESTION_TOOL_NAMES: [&str; 2] = ["suggest_prompts", "suggest_followups"];
pub const MAX_FOLLOWUP_SUGGESTION_CALLS_PER_RESPONSE: usize = 8;

pub fn is_followup_suggestion_tool(tool_name: &str) -> bool {
    FOLLOWUP_SUGGESTION_TOOL_NAMES.contains(&tool_name)
}

/// A step that calls only a follow-up suggestion tool with a short lead-in
/// gets one more step, once per user prompt.
pub fn ends_on_suggest_prompts_before_answer(
    tool_calls: &[String],
    response_text: &str,
    history: &[Value],
) -> bool {
    if tool_calls.is_empty()
        || tool_calls.len() >= MAX_FOLLOWUP_SUGGESTION_CALLS_PER_RESPONSE
        || !tool_calls
            .iter()
            .all(|name| is_followup_suggestion_tool(name))
        || response_text.trim().chars().count() >= ANSWER_MIN_CHARS
    {
        return false;
    }
    let mut suggest_calls = 0usize;
    for message in history.iter().rev() {
        if message.get("role").and_then(Value::as_str) == Some("user")
            && tags_include(message, "USER_PROMPT")
        {
            break;
        }
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) == Some("tool-call")
                && part
                    .get("toolName")
                    .and_then(Value::as_str)
                    .is_some_and(is_followup_suggestion_tool)
            {
                suggest_calls += 1;
            }
        }
    }
    suggest_calls <= tool_calls.len()
}

// -------------------------------------------------------- follow-up todo nudge

pub const FOLLOWUP_TODO_NUDGE_TAG: &str = "FOLLOWUP_TODO_NUDGE";
pub const MAX_FOLLOWUP_TODO_NUDGES: usize = 3;

const MAX_LISTED_TODOS: usize = 3;
const MAX_TODO_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowupTodoNudgeDecision {
    Nudge {
        open_todos: Vec<String>,
        nudges_so_far: usize,
        message: String,
    },
    End {
        reason: FollowupTodoEndReason,
        open_todos: Vec<String>,
        nudges_so_far: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowupTodoEndReason {
    Cap,
    NoProgress,
}

/// Called when a step is about to end the turn on suggest_followups. Returns
/// None when the to-do list gives no reason to keep going.
pub fn decide_followup_todo_nudge(messages: &[Value]) -> Option<FollowupTodoNudgeDecision> {
    let mut completed_calls: Vec<String> = Vec::new();
    let mut latest: Option<Vec<(String, bool)>> = None;
    let mut latest_key: Option<String> = None;
    let mut nudges = 0usize;
    let mut key_at_last_nudge: Option<String> = None;

    for message in messages.iter().rev() {
        match message.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                if tags_include(message, "USER_PROMPT") {
                    break;
                }
                if tags_include(message, FOLLOWUP_TODO_NUDGE_TAG) {
                    nudges += 1;
                }
                continue;
            }
            "tool" => {
                if message.get("toolName").and_then(Value::as_str) == Some("write_todos")
                    && let Some(id) = message.get("toolCallId").and_then(Value::as_str)
                {
                    completed_calls.push(id.to_string());
                }
                continue;
            }
            "assistant" => {}
            _ => continue,
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts.iter().rev() {
            if part.get("type").and_then(Value::as_str) != Some("tool-call")
                || part.get("toolName").and_then(Value::as_str) != Some("write_todos")
            {
                continue;
            }
            let id = part.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            if !completed_calls.iter().any(|done| done == id) {
                continue;
            }
            let input = part.get("input").cloned().unwrap_or(Value::Null);
            let Some(todos) = parse_todos(&input) else {
                continue;
            };
            let key = todo_list_key(&input);
            if latest.is_none() {
                latest = Some(todos);
                latest_key = key.clone();
            }
            if nudges > 0 && key_at_last_nudge.is_none() {
                key_at_last_nudge = key;
            }
        }
    }

    let latest = latest?;
    let open_todos: Vec<String> = latest
        .iter()
        .filter(|(_, completed)| !completed)
        .map(|(task, _)| task.clone())
        .collect();
    if open_todos.is_empty() {
        return None;
    }
    if !latest.iter().any(|(_, completed)| *completed) {
        return None;
    }
    if nudges >= MAX_FOLLOWUP_TODO_NUDGES {
        return Some(FollowupTodoNudgeDecision::End {
            reason: FollowupTodoEndReason::Cap,
            open_todos,
            nudges_so_far: nudges,
        });
    }
    if nudges > 0 && key_at_last_nudge == latest_key {
        return Some(FollowupTodoNudgeDecision::End {
            reason: FollowupTodoEndReason::NoProgress,
            open_todos,
            nudges_so_far: nudges,
        });
    }
    Some(FollowupTodoNudgeDecision::Nudge {
        message: followup_todo_nudge_message(&open_todos),
        open_todos,
        nudges_so_far: nudges,
    })
}

pub fn followup_todo_nudge_message(open_todos: &[String]) -> String {
    let listed: Vec<String> = open_todos
        .iter()
        .take(MAX_LISTED_TODOS)
        .map(|task| {
            let length = task.chars().count();
            if length > MAX_TODO_CHARS {
                let prefix: String = task.chars().take(MAX_TODO_CHARS - 1).collect();
                format!("\"{prefix}…\"")
            } else {
                format!("\"{task}\"")
            }
        })
        .collect();
    let more = if open_todos.len() > MAX_LISTED_TODOS {
        format!(" and {} more", open_todos.len() - MAX_LISTED_TODOS)
    } else {
        String::new()
    };
    let count = format!(
        "{} unfinished item{}",
        open_todos.len(),
        if open_todos.len() == 1 { "" } else { "s" }
    );
    format!(
        "You suggested followups and were about to end your turn, but your to-do list still has {count}: {}{more}. The task is not finished, so do not stop to wait for the user: continue now with the next unfinished item. Only end your turn before the list is done if you are blocked on something only the user can provide (a decision, credentials, an action on their machine) or they asked you to stop after this step, and then say plainly what you need. If an item is no longer needed, update the list with write_todos.",
        listed.join(", ")
    )
}

// ------------------------------------------------------- todo progress reminder

pub const TODO_PROGRESS_REMINDER_TAG: &str = "TODO_PROGRESS_REMINDER";
pub const TODO_PROGRESS_REMINDER_AFTER: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoProgressReminder {
    pub done: usize,
    pub total: usize,
    pub calls_since_update: usize,
    pub message: String,
}

/// Called after a step that does not end the turn. Returns None when the list
/// is absent, finished, recently updated, or was already reminded about.
pub fn decide_todo_progress_reminder(messages: &[Value]) -> Option<TodoProgressReminder> {
    let mut completed_calls: Vec<String> = Vec::new();
    let mut calls_since_update = 0usize;

    for message in messages.iter().rev() {
        match message.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                if tags_include(message, "USER_PROMPT")
                    || tags_include(message, TODO_PROGRESS_REMINDER_TAG)
                {
                    return None;
                }
                continue;
            }
            "tool" => {
                if message.get("toolName").and_then(Value::as_str) == Some("write_todos") {
                    if let Some(id) = message.get("toolCallId").and_then(Value::as_str) {
                        completed_calls.push(id.to_string());
                    }
                } else {
                    calls_since_update += 1;
                }
                continue;
            }
            "assistant" => {}
            _ => continue,
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts.iter().rev() {
            if part.get("type").and_then(Value::as_str) != Some("tool-call")
                || part.get("toolName").and_then(Value::as_str) != Some("write_todos")
            {
                continue;
            }
            let id = part.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            if !completed_calls.iter().any(|done| done == id) {
                continue;
            }
            let input = part.get("input").cloned().unwrap_or(Value::Null);
            let Some(todos) = parse_todos(&input) else {
                continue;
            };
            let done = todos.iter().filter(|(_, completed)| *completed).count();
            let total = todos.len();
            if total == 0 || done == total {
                return None;
            }
            if calls_since_update < TODO_PROGRESS_REMINDER_AFTER {
                return None;
            }
            return Some(TodoProgressReminder {
                done,
                total,
                calls_since_update,
                message: todo_progress_reminder_message(done, total, calls_since_update),
            });
        }
    }
    None
}

pub fn todo_progress_reminder_message(
    done: usize,
    total: usize,
    calls_since_update: usize,
) -> String {
    format!(
        "Your to-do list still shows {done} of {total} done, and you have made {calls_since_update} tool calls since you last updated it. The user watches that list as your live progress. If you have finished any item since, call write_todos now with it marked completed, then continue with the next item. If you have not finished one yet, do not call write_todos; just continue."
    )
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user_prompt() -> Value {
        json!({"role": "user", "content": "go", "tags": ["USER_PROMPT"]})
    }

    #[test]
    fn empty_final_reply_is_detected_once_per_prompt() {
        let history = vec![user_prompt()];
        assert!(ends_on_empty_final_reply(&[], "", &history));
        assert!(ends_on_empty_final_reply(&["render_ui".into()], "", &history));
        assert!(!ends_on_empty_final_reply(&["read_files".into()], "", &history));
        assert!(!ends_on_empty_final_reply(&[], "hello", &history));
        let reminded = vec![
            user_prompt(),
            json!({"role": "user", "content": "note", "tags": [EMPTY_FINAL_REPLY_TAG]}),
        ];
        assert!(!ends_on_empty_final_reply(&[], "", &reminded));
    }

    #[test]
    fn short_suggest_prompts_step_is_nudged_once() {
        let history = vec![user_prompt()];
        assert!(ends_on_suggest_prompts_before_answer(
            &["suggest_followups".into()],
            "Here's the plan.",
            &history
        ));
        assert!(!ends_on_suggest_prompts_before_answer(
            &["suggest_followups".into()],
            &"x".repeat(300),
            &history
        ));
        assert!(!ends_on_suggest_prompts_before_answer(&[], "short", &history));
    }

    #[test]
    fn todo_progress_reminder_fires_after_five_calls() {
        let input = json!({"todos": [{"task": "a", "completed": true}, {"task": "b", "completed": false}]});
        let mut messages = vec![
            user_prompt(),
            json!({"role": "assistant", "content": [
                {"type": "tool-call", "toolName": "write_todos", "toolCallId": "t1", "input": input}
            ]}),
            json!({"role": "tool", "toolName": "write_todos", "toolCallId": "t1", "content": []}),
        ];
        for n in 0..5 {
            messages.push(json!({"role": "tool", "toolName": "read_files", "toolCallId": format!("r{n}"), "content": []}));
        }
        let reminder = decide_todo_progress_reminder(&messages).expect("reminder");
        assert_eq!(reminder.done, 1);
        assert_eq!(reminder.total, 2);
        assert_eq!(reminder.calls_since_update, 5);
    }

    #[test]
    fn followup_todo_nudge_decisions() {
        let input = json!({"todos": [{"task": "a", "completed": true}, {"task": "b", "completed": false}]});
        let messages = vec![
            user_prompt(),
            json!({"role": "assistant", "content": [
                {"type": "tool-call", "toolName": "write_todos", "toolCallId": "t1", "input": input}
            ]}),
            json!({"role": "tool", "toolName": "write_todos", "toolCallId": "t1", "content": []}),
        ];
        let decision = decide_followup_todo_nudge(&messages).expect("decision");
        let FollowupTodoNudgeDecision::Nudge { open_todos, message, .. } = decision else {
            panic!("expected nudge");
        };
        assert_eq!(open_todos, vec!["b".to_string()]);
        assert!(message.contains("1 unfinished item: \"b\""));
    }
}
