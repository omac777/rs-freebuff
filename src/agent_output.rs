//! Agent output extraction, ported from
//! `packages/agent-runtime/src/util/agent-output.ts`.

use serde_json::{Value, json};

use crate::agent_state::AgentState;
use crate::agent_template::{AgentTemplate, OutputMode};
use crate::messages::assistant_content;
use crate::think_tags::strip_think_scaffolding;

/// Messages tagged with these tags are stripped from agent output.
const EXCLUDED_OUTPUT_TAGS: [&str; 1] = ["TOOL_CALL_ERROR"];

fn is_excluded_from_output(message: &Value) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter().any(|tag| {
                tag.as_str()
                    .is_some_and(|tag| EXCLUDED_OUTPUT_TAGS.contains(&tag))
            })
        })
}

fn no_response() -> Value {
    json!({"type": "error", "message": "No response from agent"})
}

/// Last assistant turn: the last assistant message and the tool messages that
/// follow it, bounded by user/system messages.
pub fn get_last_assistant_turn_messages(message_history: &[Value]) -> Vec<Value> {
    let mut last_assistant_index: Option<usize> = None;
    for index in (0..message_history.len()).rev() {
        if message_history[index].get("role").and_then(Value::as_str) == Some("assistant") {
            last_assistant_index = Some(index);
            break;
        }
    }
    let Some(mut last_assistant_index) = last_assistant_index else {
        return Vec::new();
    };
    for index in (0..=last_assistant_index).rev() {
        if message_history[index].get("role").and_then(Value::as_str) == Some("assistant") {
            last_assistant_index = index;
        } else {
            break;
        }
    }
    let mut result = Vec::new();
    for message in &message_history[last_assistant_index..] {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "assistant" || role == "tool" {
            if !is_excluded_from_output(message) {
                result.push(message.clone());
            }
        } else {
            break;
        }
    }
    result
}

/// The agent's output in the shape `AgentOutputSchema` describes.
pub fn get_agent_output(agent_state: &AgentState, agent_template: &AgentTemplate) -> Value {
    match agent_template.output_mode() {
        Some(OutputMode::StructuredOutput) => json!({
            "type": "structuredOutput",
            "value": agent_state.output.clone().unwrap_or(Value::Null),
        }),
        Some(OutputMode::LastMessage) => {
            let last_turn = get_last_assistant_turn_messages(&agent_state.message_history);
            if last_turn.is_empty() {
                no_response()
            } else {
                json!({"type": "lastMessage", "value": last_turn})
            }
        }
        Some(OutputMode::AllMessages) => {
            let agent_messages: Vec<Value> = agent_state
                .message_history
                .iter()
                .skip(1)
                .filter(|message| !is_excluded_from_output(message))
                .cloned()
                .collect();
            json!({"type": "allMessages", "value": agent_messages})
        }
        None => {
            let mode = agent_template
                .raw
                .get("outputMode")
                .map(Value::to_string)
                .unwrap_or_else(|| "undefined".to_string());
            json!({"type": "error", "message": format!("Unknown output mode: {mode}")})
        }
    }
}

/// A spawned agent's output as its parent receives it: a `last_message`
/// agent's answer as plain text, or an error if it wrote none.
pub fn output_for_parent(output: &Value) -> Value {
    if output.get("type").and_then(Value::as_str) != Some("lastMessage") {
        return output.clone();
    }
    let messages = output
        .get("value")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let text = answer_text(&messages);
    if text.is_empty() {
        no_response()
    } else {
        Value::String(text)
    }
}

/// The text of a turn's assistant messages, without reasoning or think tags.
fn answer_text(messages: &[Value]) -> String {
    let mut texts = Vec::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        for part in assistant_content(message.get("content")) {
            if part.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = part.get("text").and_then(Value::as_str)
            {
                let stripped = strip_think_scaffolding(text);
                if !stripped.trim().is_empty() {
                    texts.push(stripped);
                }
            }
        }
    }
    texts.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(output_mode: &str) -> AgentTemplate {
        AgentTemplate::new(json!({"id": "a", "outputMode": output_mode}))
    }

    #[test]
    fn last_message_output_keeps_the_last_turn_and_strips_think_tags() {
        let mut state = AgentState::new("agent");
        state.message_history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "old"}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "old answer"}]}),
            json!({"role": "user", "content": [{"type": "text", "text": "new"}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "new thinkingx</think> answer"}]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": []}),
        ];
        let output = get_agent_output(&state, &template("last_message"));
        assert_eq!(output["type"], "lastMessage");
        assert_eq!(output["value"].as_array().unwrap().len(), 2);
        let parent = output_for_parent(&output);
        assert_eq!(parent, json!("new  answer"));
    }

    #[test]
    fn empty_last_turn_is_an_error() {
        let state = AgentState::new("agent");
        let output = get_agent_output(&state, &template("last_message"));
        assert_eq!(output["type"], "error");
        assert_eq!(output["message"], "No response from agent");
    }

    #[test]
    fn structured_and_all_messages_modes() {
        let mut state = AgentState::new("agent");
        state.output = Some(json!({"x": 1}));
        state.message_history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "first"}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "hi"}], "tags": ["TOOL_CALL_ERROR"]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "ok"}]}),
        ];
        let structured = get_agent_output(&state, &template("structured_output"));
        assert_eq!(structured["type"], "structuredOutput");
        assert_eq!(structured["value"]["x"], 1);
        let all = get_agent_output(&state, &template("all_messages"));
        assert_eq!(all["type"], "allMessages");
        assert_eq!(all["value"].as_array().unwrap().len(), 1);
        let unknown = get_agent_output(&state, &AgentTemplate::new(json!({"id": "a"})));
        assert!(unknown["message"].as_str().unwrap().contains("Unknown output mode"));
    }

    #[test]
    fn output_for_parent_passes_non_last_message_outputs_through() {
        let structured = json!({"type": "structuredOutput", "value": {"a": 1}});
        assert_eq!(output_for_parent(&structured), structured);
        let empty = json!({"type": "lastMessage", "value": []});
        assert_eq!(output_for_parent(&empty), json!({"type": "error", "message": "No response from agent"}));
    }
}
