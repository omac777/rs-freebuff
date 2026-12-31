//! Task check request, ported from
//! `packages/agent-runtime/src/task-check.ts`. The check is one background
//! request with the agent's system prompt and history, answered by calling
//! `report_task_check`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::messages::with_system_instruction_tags;
use crate::model_request::{ModelRequest, ModelRequestFactory};
use crate::stream_chunk::StreamChunk;

pub use crate::turn_kpis::{
    TASK_CHECK_METADATA_KEY, TASK_CHECK_PROMPT, TASK_CHECK_TOOL_NAME, TaskCheckResult,
    clean_task_check_feedback, read_task_check, read_task_check_tool_input,
};

/// Fetch a JSON tool-call input from a streamed response, collecting text.
fn collect_task_check_stream(
    factory: &mut dyn ModelRequestFactory,
    system: &str,
    history: &[Value],
) -> Result<(String, Option<TaskCheckResult>), String> {
    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(json!({"role": "system", "content": system}));
    messages.extend_from_slice(history);
    messages.push(json!({
        "role": "user",
        "content": with_system_instruction_tags(TASK_CHECK_PROMPT),
    }));
    let mut metadata = BTreeMap::new();
    metadata.insert(TASK_CHECK_METADATA_KEY.to_string(), "1".to_string());
    let mut stream = factory.stream(ModelRequest {
        messages,
        max_output_tokens: None,
        extra_codebuff_metadata: metadata,
    });
    let mut text = String::new();
    let mut result: Option<TaskCheckResult> = None;
    let mut tool_called = false;
    while let Some(chunk) = stream.next() {
        match chunk {
            StreamChunk::Text { text: piece, .. } => text.push_str(&piece),
            StreamChunk::ToolCall(call) => {
                if call.tool_name == TASK_CHECK_TOOL_NAME && !tool_called {
                    tool_called = true;
                    result = read_task_check_tool_input(&call.input);
                }
            }
            StreamChunk::Error { message, .. } => return Err(message),
            _ => {}
        }
    }
    if !tool_called
        && let Some(answer) = read_task_check(&text)
    {
        result = Some(TaskCheckResult {
            answer,
            feedback: Vec::new(),
        });
    }
    Ok((text, result))
}

/// Ask the question. `history` must match what the agent's next request sends.
pub fn check_task(
    history: &[Value],
    system: &str,
    factory: &mut dyn ModelRequestFactory,
) -> Option<TaskCheckResult> {
    collect_task_check_stream(factory, system, history)
        .ok()
        .and_then(|(_, result)| result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_request::tests::MockRequestFactory;

    #[test]
    fn check_task_reads_tool_call_or_text() {
        let mut factory = MockRequestFactory {
            requests: Vec::new(),
            responses: vec![vec![StreamChunk::ToolCall(
                crate::stream_chunk::ToolCallChunk {
                    tool_call_id: "t".to_string(),
                    tool_name: TASK_CHECK_TOOL_NAME.to_string(),
                    input: json!({"delivered": "yes", "feedback": ["nice"]}),
                    provider_options: None,
                },
            )]],
        };
        let result = check_task(&[], "system", &mut factory).unwrap();
        assert_eq!(result.answer, "yes");
        assert_eq!(result.feedback, vec!["nice"]);
        assert_eq!(factory.requests.len(), 1);
        assert_eq!(factory.requests[0].extra_codebuff_metadata[TASK_CHECK_METADATA_KEY], "1");
        assert_eq!(factory.requests[0].messages.len(), 2);

        let mut text_factory = MockRequestFactory {
            requests: Vec::new(),
            responses: vec![vec![StreamChunk::Text {
                text: "undecided".to_string(),
                agent_id: None,
            }]],
        };
        let result = check_task(&[], "system", &mut text_factory).unwrap();
        assert_eq!(result.answer, "undecided");
        assert!(result.feedback.is_empty());
    }
}
