//! Bridges `call_main_prompt` / `main_prompt` to the Rust step loop
//! (`loop_agent_steps`). The host supplies the model runner, tool executor,
//! compaction and programmatic hooks.

use async_trait::async_trait;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::loop_agent_steps::{
    LoopAgentStepsParams, LoopAgentStepsResult, LoopCompactor, ProgrammaticStepRunner, RunLedger,
    loop_agent_steps,
};
use crate::main_prompt::{
    MainPromptError, MainPromptLoop, MainPromptLoopOutcome, MainPromptLoopRequest,
};
use crate::run_agent_step::StepModel;
use crate::tools::ToolExecutor;
use crate::tools::web::WebToolContext;

/// A `MainPromptLoop` that runs the real `loop_agent_steps`.
pub struct LoopMainPromptRunner<'a> {
    pub api_key: &'a str,
    pub client_session_id: &'a str,
    pub fingerprint_id: &'a str,
    pub user_id: Option<&'a str>,
    pub model_runner: Box<dyn StepModel>,
    pub executor: &'a ToolExecutor,
    pub web: &'a WebToolContext,
    pub root_only_spawning: bool,
    pub context_budget: Option<usize>,
    pub steering: Option<Box<dyn FnMut() -> Vec<String>>>,
    pub programmatic: Option<Box<dyn ProgrammaticStepRunner>>,
    pub compaction_hook: Option<Box<dyn LoopCompactor>>,
    pub ledger: Option<Box<dyn RunLedger>>,
    pub is_aborted: Box<dyn Fn() -> bool>,
    pub deadline_at_ms: Option<u64>,
    pub mcp_tool_definitions: BTreeMap<String, Value>,
    pub project_profile_hooks: (bool, bool),
}

#[async_trait(?Send)]
impl MainPromptLoop for LoopMainPromptRunner<'_> {
    async fn run(
        &mut self,
        request: MainPromptLoopRequest,
        on_response_chunk: &mut dyn FnMut(Value),
    ) -> Result<MainPromptLoopOutcome, MainPromptError> {
        let content = match request.content {
            Some(Value::Array(parts)) => Some(parts),
            Some(other) => Some(vec![other]),
            None => None,
        };
        let cost_mode = request.cost_mode.as_deref();
        let user_input_id = request.user_input_id.clone();
        let steering: Option<&mut dyn FnMut() -> Vec<String>> = self.steering.as_deref_mut();
        let programmatic: Option<&mut dyn ProgrammaticStepRunner> = self.programmatic.as_deref_mut();
        let compaction_hook: Option<&mut dyn LoopCompactor> = self.compaction_hook.as_deref_mut();
        let ledger: Option<&mut dyn RunLedger> = self.ledger.as_deref_mut();
        let result: Result<LoopAgentStepsResult, String> = loop_agent_steps(LoopAgentStepsParams {
            api_key: self.api_key,
            client_session_id: self.client_session_id,
            cost_mode,
            fingerprint_id: self.fingerprint_id,
            user_id: self.user_id,
            user_input_id: &user_input_id,
            agent_type: request.agent_type,
            agent_template: Some(request.agent_template),
            agent_state: request.agent_state,
            clear_user_prompt_messages_after_response: true,
            content,
            file_context: request.file_context,
            local_agent_templates: request.local_agent_templates,
            parent_system_prompt: None,
            parent_tools: None,
            prompt: Some(request.prompt),
            spawn_params: request.prompt_params,
            prompt_is_continuation: false,
            steering,
            programmatic,
            compaction_hook,
            ledger,
            is_aborted: self.is_aborted.as_ref(),
            deadline_at_ms: self.deadline_at_ms,
            mcp_tool_definitions: std::mem::take(&mut self.mcp_tool_definitions),
            project_profile_hooks: self.project_profile_hooks,
            model_runner: self.model_runner.as_mut(),
            executor: self.executor,
            web: self.web,
            root_only_spawning: self.root_only_spawning,
            context_budget: self.context_budget,
            on_response_chunk,
        })
        .await;
        let outcome = result.map_err(MainPromptError::new)?;
        Ok(MainPromptLoopOutcome {
            agent_state: outcome.agent_state,
            output: outcome.output,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_state::AgentState;
    use crate::agent_template::AgentTemplate;
    use crate::file_context::ProjectFileContext;
    use crate::main_prompt::{
        CallMainPromptRequest, MainPromptSessionState, call_main_prompt,
    };
    use crate::process_stream::ModelStreamSource;
    use crate::prompt_agent_stream::AgentStreamRequest;
    use crate::stream_chunk::StreamChunk;
    use serde_json::json;

    struct OneTextModel;

    struct OneTextSource {
        done: bool,
    }

    #[async_trait::async_trait(?Send)]
    impl ModelStreamSource for OneTextSource {
        async fn next_chunk(&mut self) -> Option<StreamChunk> {
            if self.done {
                return None;
            }
            self.done = true;
            Some(StreamChunk::Text {
                text: "Hello from the loop".to_string(),
                agent_id: None,
            })
        }
        fn finish_reason(&self) -> Option<String> {
            Some("stop".to_string())
        }
    }

    #[async_trait::async_trait(?Send)]
    impl StepModel for OneTextModel {
        async fn stream(&mut self, _request: AgentStreamRequest) -> Box<dyn ModelStreamSource> {
            Box::new(OneTextSource { done: false })
        }
    }

    #[tokio::test]
    async fn call_main_prompt_runs_the_real_loop() {
        let temp = std::env::temp_dir().join("freebuff-main-prompt-runner-test");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let model = OneTextModel;
        let mut file_context = ProjectFileContext::default();
        file_context.agent_templates.insert(
            "base.json".to_string(),
            json!({
                "id": "base",
                "model": "deepseek/v4",
                "toolNames": [],
                "systemPrompt": "You are a test agent.",
                "outputMode": "last_message",
            }),
        );
        let mut state = AgentState::new("main-1");
        state.agent_type = Some("base".to_string());
        state.steps_remaining = Some(3);
        let mut actions = Vec::new();
        let result = {
            let mut send = |action: Value| actions.push(action);
            let mut runner = LoopMainPromptRunner {
                api_key: "key",
                client_session_id: "session",
                fingerprint_id: "fp",
                user_id: None,
                model_runner: Box::new(model),
                executor: &executor,
                web: &web,
                root_only_spawning: false,
                context_budget: None,
                steering: None,
                programmatic: None,
                compaction_hook: None,
                ledger: None,
                is_aborted: Box::new(|| false),
                deadline_at_ms: None,
                mcp_tool_definitions: BTreeMap::new(),
                project_profile_hooks: (false, false),
            };
            call_main_prompt(CallMainPromptRequest {
                prompt_id: "p1".to_string(),
                agent_id: None,
                cost_mode: None,
                prompt: "hello".to_string(),
                content: None,
                prompt_params: None,
                fingerprint_id: None,
                session_state: MainPromptSessionState {
                    file_context,
                    main_agent_state: state,
                },
                tool_results: Vec::new(),
                send_action: &mut send,
                runner: &mut runner,
            })
            .await
        };
        assert_eq!(result.output["type"], "lastMessage");
        assert_eq!(result.session_state.main_agent_state.steps_remaining, Some(2));
        assert!(result.session_state.main_agent_state.message_history.iter().any(|message| {
            message["role"] == "assistant"
                && message["content"][0]["text"] == "Hello from the loop"
        }));
        // start chunk, text delta, finish chunk, prompt-response
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[0]["chunk"]["type"], "start");
        assert_eq!(actions[1]["chunk"], "Hello from the loop");
        assert_eq!(actions[2]["chunk"]["type"], "finish");
        assert_eq!(actions[3]["type"], "prompt-response");
        assert_eq!(actions[3]["output"]["type"], "lastMessage");
        let _ = AgentTemplate::new(json!({"id": "base"}));
    }
}
