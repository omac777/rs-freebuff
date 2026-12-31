//! Native programmatic step driver, ported from
//! `packages/agent-runtime/src/run-programmatic-step.ts`.
//!
//! The reference evaluates JavaScript `handleSteps` generators. This crate has
//! no JavaScript engine by design, so generators are native types that
//! implement [`StepGenerator`] and yield the same values the JS generators
//! yield (`"STEP"`, `"STEP_ALL"`, `STEP_TEXT`, `GENERATE_N`, or a tool call).
//! The driver keeps its behavior: generator registry per run, STEP_ALL mode,
//! yield validation, tool execution and history updates, step accounting,
//! error handling, and cleanup when a turn ends.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_state::AgentState;
use crate::parse_tool_calls_text::{ParsedSegment, parse_text_with_tool_calls};
use crate::tools::tool_executor::{
    ExecuteToolCallRequest, ToolEvent, ToolExecutionOutcome, execute_tool_call,
};
use crate::tools::web::WebToolContext;
use crate::tools::{NATIVE_TOOL_NAMES, ToolExecutor, ToolOutputPart};

/// Input passed to a programmatic generator's `next` step.
pub struct ProgrammaticGeneratorInput {
    pub agent_state: Value,
    pub tool_result: Vec<Value>,
    pub steps_complete: bool,
    pub n_responses: Option<Vec<String>>,
}

/// A native `handleSteps` generator. `next` returns the yielded JSON value,
/// or `None` when the generator is done.
pub trait StepGenerator: Send {
    fn next(&mut self, input: ProgrammaticGeneratorInput) -> Option<Value>;
}

static RUN_ID_TO_GENERATOR: LazyLock<Mutex<BTreeMap<String, Box<dyn StepGenerator>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
static RUN_ID_TO_STEP_ALL: LazyLock<Mutex<BTreeSet<String>>> =
    LazyLock::new(|| Mutex::new(BTreeSet::new()));

/// Register the generator for a run, replacing any existing one.
pub fn register_programmatic_generator(run_id: &str, generator: Box<dyn StepGenerator>) {
    if let Ok(mut generators) = RUN_ID_TO_GENERATOR.lock() {
        generators.insert(run_id.to_string(), generator);
    }
}

/// Whether STEP_ALL mode is active for a run.
pub fn is_step_all(run_id: &str) -> bool {
    RUN_ID_TO_STEP_ALL
        .lock()
        .map(|set| set.contains(run_id))
        .unwrap_or(false)
}

/// Clear the generator cache for all runs and their proposed content.
pub fn clear_agent_generator_cache(executor: &ToolExecutor) {
    let run_ids: Vec<String> = RUN_ID_TO_GENERATOR
        .lock()
        .map(|mut generators| {
            let keys = generators.keys().cloned().collect();
            generators.clear();
            keys
        })
        .unwrap_or_default();
    if let Ok(mut proposed) = executor.proposed_content().lock() {
        for run_id in &run_ids {
            proposed.clear_for_run(run_id);
        }
    }
    if let Ok(mut step_all) = RUN_ID_TO_STEP_ALL.lock() {
        step_all.clear();
    }
}

/// Release all state held for a run: generator, STEP_ALL flag, proposed files.
pub fn clear_programmatic_run_state(run_id: &str, executor: &ToolExecutor) {
    if let Ok(mut generators) = RUN_ID_TO_GENERATOR.lock() {
        generators.remove(run_id);
    }
    if let Ok(mut step_all) = RUN_ID_TO_STEP_ALL.lock() {
        step_all.remove(run_id);
    }
    if let Ok(mut proposed) = executor.proposed_content().lock() {
        proposed.clear_for_run(run_id);
    }
}

/// The public view of the agent state passed to a generator.
pub fn get_public_agent_state(agent_state: &AgentState) -> Value {
    json!({
        "agentId": agent_state.agent_id,
        "runId": agent_state.run_id,
        "parentId": agent_state.parent_id,
        "messageHistory": agent_state.message_history,
        "output": agent_state.output,
        "systemPrompt": agent_state.system_prompt,
        "toolDefinitions": agent_state.tool_definitions,
        "contextTokenCount": agent_state.context_token_count,
    })
}

/// One validated yield value from a generator.
#[derive(Debug, Clone, PartialEq)]
pub enum StepYield {
    Step,
    StepAll,
    StepText(String),
    GenerateN(usize),
    ToolCall {
        tool_name: String,
        input: Value,
        include_tool_call: bool,
    },
}

fn invalid_yield(value: &Value, detail: &str) -> String {
    format!(
        "Invalid yield value from handleSteps: {detail}. Received: {}",
        serde_json::to_string(value).unwrap_or_default()
    )
}

/// Validate a yield value, mirroring `HandleStepsYieldValueSchema`.
pub fn parse_step_yield(value: &Value) -> Result<StepYield, String> {
    match value {
        Value::String(text) if text == "STEP" => return Ok(StepYield::Step),
        Value::String(text) if text == "STEP_ALL" => return Ok(StepYield::StepAll),
        Value::Object(object) => {
            if let Some(kind) = object.get("type").and_then(Value::as_str) {
                match kind {
                    "STEP_TEXT" => {
                        let text = object
                            .get("text")
                            .and_then(Value::as_str)
                            .ok_or_else(|| invalid_yield(value, "STEP_TEXT needs a text string"))?;
                        return Ok(StepYield::StepText(text.to_string()));
                    }
                    "GENERATE_N" => {
                        let n = object
                            .get("n")
                            .and_then(Value::as_u64)
                            .ok_or_else(|| invalid_yield(value, "GENERATE_N needs a positive n"))?;
                        if n == 0 {
                            return Err(invalid_yield(value, "GENERATE_N needs a positive n"));
                        }
                        return Ok(StepYield::GenerateN(n as usize));
                    }
                    other => {
                        return Err(invalid_yield(
                            value,
                            &format!("unknown yield type {other}"),
                        ));
                    }
                }
            }
            let tool_name = object
                .get("toolName")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| invalid_yield(value, "tool call needs toolName"))?;
            let input = object
                .get("input")
                .filter(|input| input.is_object())
                .cloned()
                .ok_or_else(|| invalid_yield(value, "tool call needs an input object"))?;
            let include_tool_call = object
                .get("includeToolCall")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            return Ok(StepYield::ToolCall {
                tool_name: tool_name.to_string(),
                input,
                include_tool_call,
            });
        }
        _ => {}
    }
    Err(invalid_yield(value, "unexpected value"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgrammaticStepRecord {
    pub agent_run_id: String,
    pub step_number: usize,
    pub credits: i64,
    pub child_run_ids: Vec<String>,
    pub status: &'static str,
    pub start_time: u64,
    pub message_id: Option<String>,
    pub error_message: Option<String>,
}

pub type GeneratorFactory<'a> =
    &'a mut dyn FnMut(&AgentState, Option<&str>, Option<&Value>) -> Option<Box<dyn StepGenerator>>;
pub type ProgrammaticLog<'a> = &'a mut dyn FnMut(&str, Value, Option<&str>);

pub struct RunProgrammaticStepParams<'a> {
    pub executor: &'a ToolExecutor,
    pub web: &'a WebToolContext,
    pub agent_state: &'a mut AgentState,
    pub template_id: &'a str,
    pub prompt: Option<&'a str>,
    pub tool_call_params: Option<&'a Value>,
    pub steps_complete: bool,
    pub step_number: usize,
    pub n_responses: Option<Vec<String>>,
    pub on_response_chunk: &'a mut dyn FnMut(Value),
    pub on_log: ProgrammaticLog<'a>,
    pub on_step: &'a mut dyn FnMut(ProgrammaticStepRecord),
    pub generator_factory: Option<GeneratorFactory<'a>>,
    pub root_only_spawning: bool,
    pub context_budget: Option<usize>,
    pub logger: Option<ProgrammaticLog<'a>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgrammaticRunResult {
    pub end_turn: bool,
    pub step_number: usize,
    pub generate_n: Option<usize>,
}

fn all_agent_tool_names(template_tool_names: &[String]) -> Vec<String> {
    let mut names: Vec<String> = NATIVE_TOOL_NAMES
        .iter()
        .map(|name| name.to_string())
        .collect();
    for name in template_tool_names {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

struct ToolCallContext<'a> {
    executor: &'a ToolExecutor,
    web: &'a WebToolContext,
    state: &'a mut AgentState,
    tool_names: &'a [String],
    root_only_spawning: bool,
    context_budget: Option<usize>,
    on_response_chunk: &'a mut dyn FnMut(Value),
}

fn emit_chunk(
    on_response_chunk: &mut dyn FnMut(Value),
    nested_parent_id: Option<&str>,
    event: ToolEvent,
) -> Value {
    let mut value = match event {
        ToolEvent::ToolCall {
            tool_call_id,
            tool_name,
            input,
            agent_id,
            parent_agent_id,
            include_tool_call,
        } => json!({
            "type": "tool_call",
            "toolCallId": tool_call_id,
            "toolName": tool_name,
            "input": input,
            "agentId": agent_id,
            "parentAgentId": parent_agent_id,
            "includeToolCall": include_tool_call,
        }),
        ToolEvent::ToolResult {
            tool_call_id,
            tool_name,
            output,
        } => {
            let parts: Vec<Value> = output
                .iter()
                .map(|part| match part {
                    ToolOutputPart::Json(value) => json!({ "type": "json", "value": value }),
                    ToolOutputPart::Media { data, media_type } => {
                        json!({ "type": "media", "data": data, "mediaType": media_type })
                    }
                })
                .collect();
            json!({
                "type": "tool_result",
                "toolCallId": tool_call_id,
                "toolName": tool_name,
                "output": parts,
            })
        }
        ToolEvent::Error(message) => return Value::String(message),
    };
    if let Some(parent_id) = nested_parent_id {
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "tool_call" | "tool_result")
            && value.get("parentAgentId").is_none_or(Value::is_null)
        {
            value["parentAgentId"] = json!(parent_id);
        }
    }
    on_response_chunk(value.clone());
    value
}

async fn execute_single_tool_call(
    tool_name: &str,
    input: &Value,
    include_tool_call: bool,
    context: &mut ToolCallContext<'_>,
) -> Result<Option<Vec<Value>>, String> {
    let tool_call_id = Uuid::new_v4().to_string();
    let exclude = !include_tool_call;
    if !exclude {
        context.state.message_history.push(json!({
            "role": "assistant",
            "content": [{
                "type": "tool-call",
                "toolCallId": tool_call_id,
                "toolName": tool_name,
                "input": input,
            }],
        }));
    }
    let nested_parent_id = if context.state.parent_id.is_some() {
        Some(context.state.agent_id.clone())
    } else {
        None
    };
    let mut events: Vec<ToolEvent> = Vec::new();
    let outcome: ToolExecutionOutcome = execute_tool_call(
        context.executor,
        context.state,
        context.web,
        ExecuteToolCallRequest {
            tool_name,
            tool_call_id: Some(&tool_call_id),
            input,
            exclude_tool_from_message_history: exclude,
            agent_tool_names: context.tool_names,
            root_only_spawning: context.root_only_spawning,
            context_budget: context.context_budget,
        },
        &mut |event| events.push(event),
    )
    .await;
    for event in events {
        let _ = emit_chunk(
            context.on_response_chunk,
            nested_parent_id.as_deref(),
            event,
        );
    }
    if !exclude
        && let Some(history_result) = outcome.history_result
    {
        context.state.message_history.push(history_result);
    }
    Ok(outcome.tool_result.map(|message| message.content))
}

async fn execute_segments(
    segments: &[ParsedSegment],
    context: &mut ToolCallContext<'_>,
) -> Result<Vec<Value>, String> {
    let mut tool_results: Vec<Value> = Vec::new();
    for segment in segments {
        match segment {
            ParsedSegment::Text(text) => {
                context.state.message_history.push(json!({
                    "role": "assistant",
                    "content": [{ "type": "text", "text": text }],
                }));
                (context.on_response_chunk)(Value::String(text.clone()));
            }
            ParsedSegment::ToolCall { tool_name, input } => {
                if let Some(content) = execute_single_tool_call(tool_name, input, true, context).await?
                    && !content.is_empty()
                {
                    tool_results.extend(content);
                }
            }
        }
    }
    Ok(tool_results)
}

fn handle_programmatic_error(
    message: &str,
    params: &mut RunProgrammaticStepParams<'_>,
    template_id: &str,
    step_number: &mut usize,
    start_time: u64,
    credits_before: u64,
    children_before: usize,
) -> ProgrammaticRunResult {
    let error_message = format!("Error executing handleSteps for agent {template_id}: {message}");
    (params.on_log)(
        "error",
        json!({ "error": message, "template": template_id }),
        Some(&error_message),
    );
    (params.on_response_chunk)(Value::String(error_message.clone()));
    params
        .agent_state
        .message_history
        .push(json!({ "role": "assistant", "content": error_message }));
    let mut output = match params.agent_state.output.take() {
        Some(Value::Object(map)) => map,
        Some(other) => {
            let mut map = serde_json::Map::new();
            map.insert("previous".to_string(), other);
            map
        }
        None => serde_json::Map::new(),
    };
    output.insert("error".to_string(), Value::String(error_message.clone()));
    params.agent_state.output = Some(Value::Object(output));
    if let Some(run_id) = params.agent_state.run_id.clone() {
        let credits = params.agent_state.direct_credits_used as i64 - credits_before as i64;
        let children = params.agent_state.child_run_ids[children_before.min(params.agent_state.child_run_ids.len())..].to_vec();
        (params.on_step)(ProgrammaticStepRecord {
            agent_run_id: run_id,
            step_number: *step_number,
            credits,
            child_run_ids: children,
            status: "skipped",
            start_time,
            message_id: None,
            error_message: Some(error_message),
        });
    } else {
        (params.on_log)(
            "error",
            json!({}),
            Some("No runId found for agent state after failed agent run"),
        );
    }
    *step_number += 1;
    ProgrammaticRunResult {
        end_turn: true,
        step_number: *step_number,
        generate_n: None,
    }
}

/// Run one programmatic step for a template.
pub async fn run_programmatic_step(
    mut params: RunProgrammaticStepParams<'_>,
) -> ProgrammaticRunResult {
    let template_id = params.template_id.to_string();
    let mut step_number = params.step_number;

    let Some(run_id) = params.agent_state.run_id.clone() else {
        let error_message = "Error executing handleSteps for agent ".to_string()
            + &template_id
            + ": Agent state has no run ID";
        (params.on_log)("error", json!({}), Some(&error_message));
        (params.on_response_chunk)(Value::String(error_message.clone()));
        return ProgrammaticRunResult {
            end_turn: true,
            step_number,
            generate_n: None,
        };
    };

    // Initialize the generator when this run has none yet.
    let has_generator = RUN_ID_TO_GENERATOR
        .lock()
        .map(|generators| generators.contains_key(&run_id))
        .unwrap_or(false);
    if !has_generator {
        let prompt = params.prompt.map(str::to_string);
        let tool_call_params = params.tool_call_params.cloned();
        let credits = params.agent_state.direct_credits_used;
        let created = params.generator_factory.as_mut().and_then(|factory| {
            factory(params.agent_state, prompt.as_deref(), tool_call_params.as_ref())
        });
        match created {
            Some(generator) => register_programmatic_generator(&run_id, generator),
            None => {
                let result = handle_programmatic_error(
                    &format!(
                        "No step handler found for agent template {template_id}"
                    ),
                    &mut params,
                    &template_id,
                    &mut step_number,
                    crate::compact_history::now_millis(),
                    credits,
                    0,
                );
                return result;
            }
        }
    }

    // STEP_ALL mode: wait for stepsComplete unless the flag was cleared.
    let step_all = is_step_all(&run_id);
    if step_all {
        if params.steps_complete {
            if let Ok(mut set) = RUN_ID_TO_STEP_ALL.lock() {
                set.remove(&run_id);
            }
        } else {
            return ProgrammaticRunResult {
                end_turn: false,
                step_number,
                generate_n: None,
            };
        }
    }

    let mut tool_result: Vec<Value> = Vec::new();
    let mut end_turn = false;
    let mut generate_n: Option<usize> = None;
    let mut start_time;
    let mut credits_before;
    let mut children_before;
    let tool_names = all_agent_tool_names(&[]);

    loop {
        start_time = crate::compact_history::now_millis();
        credits_before = params.agent_state.direct_credits_used;
        children_before = params.agent_state.child_run_ids.len();
        let public_state = get_public_agent_state(params.agent_state);
        let yielded = {
            let mut generators = match RUN_ID_TO_GENERATOR.lock() {
                Ok(generators) => generators,
                Err(poison) => poison.into_inner(),
            };
            let Some(generator) = generators.get_mut(&run_id) else {
                return handle_programmatic_error(
                    "Programmatic generator disappeared",
                    &mut params,
                    &template_id,
                    &mut step_number,
                    start_time,
                    credits_before,
                    children_before,
                );
            };
            generator.next(ProgrammaticGeneratorInput {
                agent_state: public_state,
                tool_result: std::mem::take(&mut tool_result),
                steps_complete: params.steps_complete,
                n_responses: params.n_responses.clone(),
            })
        };
        let Some(value) = yielded else {
            end_turn = true;
            break;
        };
        let parsed = match parse_step_yield(&value) {
            Ok(parsed) => parsed,
            Err(message) => {
                let full = format!(
                    "Invalid yield value from handleSteps in agent {template_id}: {message}"
                );
                return handle_programmatic_error(
                    &full,
                    &mut params,
                    &template_id,
                    &mut step_number,
                    start_time,
                    credits_before,
                    children_before,
                );
            }
        };
        let yield_value = parsed;
        match yield_value {
            StepYield::Step => break,
            StepYield::StepAll => {
                if let Ok(mut set) = RUN_ID_TO_STEP_ALL.lock() {
                    set.insert(run_id.clone());
                }
                break;
            }
            StepYield::StepText(text) => {
                let segments = parse_text_with_tool_calls(&text);
                if !segments.is_empty() {
                    let mut context = ToolCallContext {
                        executor: params.executor,
                        web: params.web,
                        state: params.agent_state,
                        tool_names: &tool_names,
                        root_only_spawning: params.root_only_spawning,
                        context_budget: params.context_budget,
                        on_response_chunk: params.on_response_chunk,
                    };
                    match execute_segments(&segments, &mut context).await {
                        Ok(results) => tool_result = results,
                        Err(message) => {
                            return handle_programmatic_error(
                                &message,
                                &mut params,
                                &template_id,
                                &mut step_number,
                                start_time,
                                credits_before,
                                children_before,
                            );
                        }
                    }
                }
                continue;
            }
            StepYield::GenerateN(n) => {
                (params.on_log)(
                    "info",
                    json!({ "resultValue": value }),
                    Some("GENERATE_N yielded"),
                );
                generate_n = Some(n);
                end_turn = false;
                break;
            }
            StepYield::ToolCall {
                tool_name,
                input,
                include_tool_call,
            } => {
                {
                    let mut context = ToolCallContext {
                        executor: params.executor,
                        web: params.web,
                        state: params.agent_state,
                        tool_names: &tool_names,
                        root_only_spawning: params.root_only_spawning,
                        context_budget: params.context_budget,
                        on_response_chunk: params.on_response_chunk,
                    };
                    match execute_single_tool_call(
                        &tool_name,
                        &input,
                        include_tool_call,
                        &mut context,
                    )
                    .await
                    {
                        Ok(content) => tool_result = content.unwrap_or_default(),
                        Err(message) => {
                            return handle_programmatic_error(
                                &message,
                                &mut params,
                                &template_id,
                                &mut step_number,
                                start_time,
                                credits_before,
                                children_before,
                            );
                        }
                    }
                }
                let credits =
                    params.agent_state.direct_credits_used as i64 - credits_before as i64;
                let children = params.agent_state.child_run_ids
                    [children_before.min(params.agent_state.child_run_ids.len())..]
                    .to_vec();
                (params.on_step)(ProgrammaticStepRecord {
                    agent_run_id: run_id.clone(),
                    step_number,
                    credits,
                    child_run_ids: children,
                    status: "completed",
                    start_time,
                    message_id: None,
                    error_message: None,
                });
                step_number += 1;
                if tool_name == "end_turn" {
                    end_turn = true;
                    break;
                }
            }
        }
    }

    if end_turn {
        clear_programmatic_run_state(&run_id, params.executor);
    }
    let _ = params.logger;
    ProgrammaticRunResult {
        end_turn,
        step_number,
        generate_n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct SequenceGenerator {
        yields: std::collections::VecDeque<Value>,
    }

    impl StepGenerator for SequenceGenerator {
        fn next(&mut self, _input: ProgrammaticGeneratorInput) -> Option<Value> {
            self.yields.pop_front()
        }
    }

    #[test]
    fn validates_yield_values() {
        assert_eq!(parse_step_yield(&json!("STEP")), Ok(StepYield::Step));
        assert_eq!(parse_step_yield(&json!("STEP_ALL")), Ok(StepYield::StepAll));
        assert_eq!(
            parse_step_yield(&json!({"type": "STEP_TEXT", "text": "hi"})),
            Ok(StepYield::StepText("hi".to_string()))
        );
        assert_eq!(
            parse_step_yield(&json!({"type": "GENERATE_N", "n": 3})),
            Ok(StepYield::GenerateN(3))
        );
        assert_eq!(
            parse_step_yield(&json!({"toolName": "read_files", "input": {"paths": ["a"]}})),
            Ok(StepYield::ToolCall {
                tool_name: "read_files".to_string(),
                input: json!({"paths": ["a"]}),
                include_tool_call: true,
            })
        );
        assert!(parse_step_yield(&json!({"type": "GENERATE_N", "n": 0})).is_err());
        assert!(parse_step_yield(&json!({"toolName": "read_files"})).is_err());
        assert!(parse_step_yield(&json!({"type": "OTHER"})).is_err());
    }

    #[test]
    fn public_state_has_expected_fields() {
        let mut state = AgentState::new("agent-1");
        state.run_id = Some("run-1".to_string());
        state.context_token_count = 42;
        let public = get_public_agent_state(&state);
        assert_eq!(public["agentId"], "agent-1");
        assert_eq!(public["runId"], "run-1");
        assert_eq!(public["contextTokenCount"], 42);
        assert!(public["messageHistory"].is_array());
    }

    #[tokio::test]
    async fn generator_sequence_runs_and_cleans_up() {
        let temp = std::env::temp_dir().join("freebuff-programmatic-step-test");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let run_id = "run-programmatic-test";
        let mut state = AgentState::new("agent-1");
        state.run_id = Some(run_id.to_string());
        register_programmatic_generator(
            run_id,
            Box::new(SequenceGenerator {
                yields: vec![json!("STEP"), json!({"type": "GENERATE_N", "n": 2})]
                    .into_iter()
                    .collect(),
            }),
        );
        let mut chunks: Vec<Value> = Vec::new();
        let mut logs: Vec<Value> = Vec::new();
        let mut steps: Vec<ProgrammaticStepRecord> = Vec::new();
        let mut on_chunk = |chunk: Value| chunks.push(chunk);
        let mut on_log = |_level: &str, data: Value, _message: Option<&str>| logs.push(data);
        let mut on_step = |record: ProgrammaticStepRecord| steps.push(record);
        let result = run_programmatic_step(RunProgrammaticStepParams {
            executor: &executor,
            web: &web,
            agent_state: &mut state,
            template_id: "base",
            prompt: Some("hi"),
            tool_call_params: None,
            steps_complete: false,
            step_number: 1,
            n_responses: None,
            on_response_chunk: &mut on_chunk,
            on_log: &mut on_log,
            on_step: &mut on_step,
            generator_factory: None,
            root_only_spawning: false,
            context_budget: None,
            logger: None,
        })
        .await;
        assert!(!result.end_turn);
        assert_eq!(result.generate_n, Some(2));
        assert_eq!(result.step_number, 1);
        assert!(chunks.is_empty());
        assert!(logs.is_empty());
        assert!(steps.is_empty());
        assert!(!is_step_all(run_id));
    }
}
