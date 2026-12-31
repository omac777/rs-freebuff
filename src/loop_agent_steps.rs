//! The agent step loop: prompt assembly, tools, compaction triggers,
//! programmatic hooks, step execution, steering, no-progress stop, deadline
//! reminders, output schema retry, completion check, and the final output.
//! Ported from `loopAgentSteps` in
//! `packages/agent-runtime/src/run-agent-step.ts`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::agent_output::{get_agent_output, output_for_parent};
use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::AgentState;
use crate::agent_stream::FunctionTool;
use crate::agent_template::{AgentTemplate, LocalAgentTemplates, OutputMode};
use crate::compaction::{
    CompactionTrigger, automatic_compaction_is_worthwhile, compaction_over_budget_message,
    context_pruner_budget_for_model,
};
use crate::context_token_count::{estimate_context_tokens, recount_context_tokens, same_context_model};
use crate::file_context::ProjectFileContext;
use crate::messages::{
    build_user_message_content, expire_messages, frame_steering_content, with_system_instruction_tags,
    with_system_tags,
};
use crate::prompt_format::{PromptType, build_agent_tool_set, get_agent_prompt, model_spawnable_agents};
use crate::run_agent_step::{
    STEP_WARNING_MESSAGE, RunAgentStepParams, StepFailure, StepModel, run_agent_step,
    supports_cache_control,
};
use crate::skills::{SkillDefinition, SkillsMap};
use crate::task_check::TASK_CHECK_TOOL_NAME;
use crate::turn_kpis::offers_task_check_tool;
use crate::token_counter::{count_tokens, count_tokens_json, count_tokens_messages};
use crate::tool_images::cap_user_image_history;
use crate::tools::schema::to_token_count_input_schema;
use crate::tools::web::WebToolContext;
use crate::tools::{ToolExecutor, build_tool_set};
use crate::turn_kpis::TurnKpis;
use crate::turn_progress::{NO_PROGRESS_STOP_MESSAGE, NO_PROGRESS_STOP_THRESHOLD, StepToolCall, TurnProgress};

const PROJECT_PROFILE_TOOL_NAME: &str = "report_project_profile";

/// Threshold a conversation may reach before compaction: 80% of the budget.
pub fn compaction_threshold(max_context_length: usize) -> usize {
    (max_context_length as f64 * 0.8).floor() as usize
}

/// Run tracking hooks (start, per-step, finish). All optional.
pub trait RunLedger {
    fn start_agent_run(&mut self, agent_id: &str, ancestor_run_ids: &[String]) -> Option<String>;
    fn add_agent_step(
        &mut self,
        _run_id: &str,
        _step_number: usize,
        _credits: f64,
        _child_run_ids: &[String],
        _message_id: Option<&str>,
        _status: &str,
    ) {
    }
    fn finish_agent_run(&mut self, _finish: RunFinish<'_>) {}
}

/// Run finish data for the ledger.
pub struct RunFinish<'a> {
    pub run_id: &'a str,
    pub status: &'a str,
    pub total_steps: usize,
    pub direct_credits: f64,
    pub total_credits: f64,
    pub error_message: Option<&'a str>,
    pub turn_kpis: Option<&'a TurnKpis>,
}

/// A compaction pass (conversation summary or mechanical history shrink).
pub struct LoopCompactionRequest<'a> {
    pub agent_state: &'a mut AgentState,
    pub trigger: CompactionTrigger,
    pub threshold_tokens: usize,
    pub max_context_length: usize,
    pub fresh_turn: bool,
    pub over_budget: bool,
    pub fixed_token_count: usize,
    pub system: &'a str,
    pub model: Option<&'a str>,
}

pub trait LoopCompactor {
    /// Apply a compaction. Returns true when the history was replaced.
    fn compact(&mut self, request: LoopCompactionRequest<'_>) -> bool;
}

/// The result of one programmatic step (agents with `handleSteps`).
#[derive(Debug, Clone)]
pub struct ProgrammaticStepOutcome {
    pub end_turn: bool,
    pub step_number: usize,
    pub generate_n: Option<u32>,
}

/// Inputs for one programmatic step.
pub struct ProgrammaticStepContext<'a> {
    pub prompt: Option<&'a str>,
    pub step_number: usize,
    pub steps_complete: bool,
    pub system: &'a str,
    pub tools: &'a [FunctionTool],
}

/// Runs one programmatic step. Native implementations of the bundled
/// programmatic agents plug in here.
pub trait ProgrammaticStepRunner {
    fn run(
        &mut self,
        agent_state: &mut AgentState,
        context: ProgrammaticStepContext<'_>,
    ) -> ProgrammaticStepOutcome;
}

pub struct LoopAgentStepsParams<'a> {
    pub api_key: &'a str,
    pub client_session_id: &'a str,
    pub cost_mode: Option<&'a str>,
    pub fingerprint_id: &'a str,
    pub user_id: Option<&'a str>,
    pub user_input_id: &'a str,
    pub agent_type: String,
    pub agent_template: Option<AgentTemplate>,
    pub agent_state: AgentState,
    pub clear_user_prompt_messages_after_response: bool,
    pub content: Option<Vec<Value>>,
    pub file_context: ProjectFileContext,
    pub local_agent_templates: LocalAgentTemplates,
    pub parent_system_prompt: Option<&'a str>,
    pub parent_tools: Option<&'a [FunctionTool]>,
    pub prompt: Option<String>,
    pub spawn_params: Option<Value>,
    pub prompt_is_continuation: bool,
    pub steering: Option<&'a mut (dyn FnMut() -> Vec<String> + 'static)>,
    pub programmatic: Option<&'a mut (dyn ProgrammaticStepRunner + 'static)>,
    pub compaction_hook: Option<&'a mut (dyn LoopCompactor + 'static)>,
    pub ledger: Option<&'a mut (dyn RunLedger + 'static)>,
    pub is_aborted: &'a (dyn Fn() -> bool + 'static),
    pub deadline_at_ms: Option<u64>,
    /// Preloaded MCP tool definitions keyed by exposed name.
    pub mcp_tool_definitions: BTreeMap<String, Value>,
    /// Whether the host offers `getProjectProfile` and `reportProjectProfile`.
    pub project_profile_hooks: (bool, bool),
    pub model_runner: &'a mut dyn StepModel,
    pub executor: &'a ToolExecutor,
    pub web: &'a WebToolContext,
    pub root_only_spawning: bool,
    pub context_budget: Option<usize>,
    pub on_response_chunk: &'a mut dyn FnMut(Value),
}

#[derive(Debug, Clone)]
pub struct LoopAgentStepsResult {
    pub agent_state: AgentState,
    pub output: Value,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn skills_map_from_context(skills: &BTreeMap<String, Value>) -> SkillsMap {
    let mut map = SkillsMap::new();
    for (key, value) in skills {
        let Some(object) = value.as_object() else {
            continue;
        };
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(key)
            .to_string();
        let description = object
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let content = object
            .get("content")
            .or_else(|| object.get("body"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        map.insert(
            key.clone(),
            SkillDefinition {
                name,
                description,
                license: object
                    .get("license")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                disable_model_invocation: object
                    .get("disableModelInvocation")
                    .and_then(Value::as_bool),
                metadata: object.get("metadata").and_then(Value::as_object).cloned(),
                content,
                file_path: object
                    .get("filePath")
                    .and_then(Value::as_str)
                    .unwrap_or(key)
                    .to_string(),
            },
        );
    }
    map
}

fn additional_definition_to_tool(name: &str, definition: &Value) -> Option<FunctionTool> {
    let object = definition.as_object()?;
    Some(FunctionTool::new(
        name,
        object
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or(""),
        object
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    ))
}

fn tool_definitions_from_tools(tools: &[FunctionTool]) -> BTreeMap<String, Value> {
    tools
        .iter()
        .map(|tool| {
            let mut definition = serde_json::Map::new();
            if !tool.description.is_empty() {
                definition.insert("description".to_string(), json!(tool.description));
            }
            definition.insert(
                "inputSchema".to_string(),
                to_token_count_input_schema(Some(&tool.parameters))
                    .unwrap_or_else(|| json!({})),
            );
            (tool.name.clone(), Value::Object(definition))
        })
        .collect()
}

fn tools_for_context_estimate(definitions: &BTreeMap<String, Value>) -> Value {
    Value::Array(
        definitions
            .iter()
            .map(|(name, definition)| {
                let mut entry = serde_json::Map::new();
                entry.insert("name".to_string(), json!(name));
                if let Some(description) = definition.get("description").and_then(Value::as_str)
                    && !description.is_empty()
                {
                    entry.insert("description".to_string(), json!(description));
                }
                entry.insert(
                    "input_schema".to_string(),
                    to_token_count_input_schema(definition.get("inputSchema"))
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                );
                Value::Object(entry)
            })
            .collect(),
    )
}

fn user_prompt_tags(prompt_is_continuation: bool) -> Vec<&'static str> {
    let mut tags = vec!["USER_PROMPT"];
    if prompt_is_continuation {
        tags.push("CONTINUATION_PROMPT");
    }
    tags
}

/// Run the agent loop until the turn ends or every step is spent.
pub async fn loop_agent_steps(
    params: LoopAgentStepsParams<'_>,
) -> Result<LoopAgentStepsResult, String> {
    let LoopAgentStepsParams {
        api_key,
        client_session_id,
        cost_mode,
        fingerprint_id,
        user_id,
        user_input_id,
        agent_type,
        agent_template,
        mut agent_state,
        clear_user_prompt_messages_after_response,
        content,
        file_context,
        local_agent_templates,
        parent_system_prompt,
        parent_tools,
        prompt,
        spawn_params,
        prompt_is_continuation,
        mut steering,
        mut programmatic,
        mut compaction_hook,
        mut ledger,
        is_aborted,
        deadline_at_ms,
        mcp_tool_definitions,
        project_profile_hooks,
        model_runner,
        executor,
        web,
        root_only_spawning,
        context_budget,
        on_response_chunk,
    } = params;

    let mut template = match agent_template {
        Some(template) => template,
        None => local_agent_templates
            .get(&agent_type)
            .cloned()
            .ok_or_else(|| format!("Agent template not found for type: {agent_type}"))?,
    };

    let is_root = agent_state.parent_id.is_none();
    let offers_project_profile = cost_mode == Some("free")
        && is_root
        && crate::agent_id::parse_agent_id(template.id()).agent_id.as_deref()
            != Some(crate::free_agents::FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID)
        && template.tool_names().iter().any(|name| name == "read_files")
        && project_profile_hooks.0
        && project_profile_hooks.1;
    if offers_project_profile && !template.tool_names().iter().any(|name| name == PROJECT_PROFILE_TOOL_NAME) {
        append_template_tool(&mut template, PROJECT_PROFILE_TOOL_NAME);
    }
    if offers_task_check_tool(is_root, template.id())
        && !template.tool_names().iter().any(|name| name == TASK_CHECK_TOOL_NAME)
    {
        append_template_tool(&mut template, TASK_CHECK_TOOL_NAME);
    }

    if (is_aborted)() {
        return Ok(LoopAgentStepsResult {
            agent_state,
            output: json!({"type": "error", "message": "Run cancelled by user"}),
        });
    }

    let mut registry_templates = local_agent_templates.clone();
    registry_templates.insert(template.id(), template.clone());
    let registry = AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
        .with_local_templates(registry_templates);
    let context_registry = AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
        .with_local_templates(LocalAgentTemplates::new());

    let use_parent_tools = template.inherit_parent_system_prompt()
        && parent_tools.is_some();
    let skill_map = skills_map_from_context(&file_context.skills);

    // Additional tool definitions: custom tools for this agent's tool names,
    // then its MCP tools.
    let tool_names = template.tool_names();
    let mut additional_definitions: BTreeMap<String, Value> = BTreeMap::new();
    for (name, definition) in &file_context.custom_tool_definitions {
        if template.tool_names().iter().any(|tool| tool == name) {
            additional_definitions.insert(name.clone(), definition.clone());
        }
    }
    for (name, definition) in &mcp_tool_definitions {
        additional_definitions.insert(name.clone(), definition.clone());
    }
    let additional_tools: Vec<FunctionTool> = additional_definitions
        .iter()
        .filter_map(|(name, definition)| additional_definition_to_tool(name, definition))
        .collect();

    let mut template_for_registry = registry_templates_for(&local_agent_templates, &template);
    let _ = &mut template_for_registry;

    let system = if template.inherit_parent_system_prompt() {
        parent_system_prompt.unwrap_or("").to_string()
    } else {
        get_agent_prompt(
            &template,
            PromptType::SystemPrompt,
            &file_context,
            &agent_state,
            &registry,
            false,
        )
        .await
        .unwrap_or_default()
    };
    let instructions_prompt = get_agent_prompt(
        &template,
        PromptType::InstructionsPrompt,
        &file_context,
        &agent_state,
        &registry,
        use_parent_tools,
    )
    .await
    .unwrap_or_default();

    let tools: Vec<FunctionTool> = if use_parent_tools {
        parent_tools.unwrap_or(&[]).to_vec()
    } else {
        let agent_tools = build_agent_tool_set(
            &registry,
            &model_spawnable_agents(&template),
        )
        .await;
        build_tool_set(
            &tool_names,
            template
                .raw
                .get("suppressCommitAttribution")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            &skill_map,
            &additional_tools,
            &agent_tools,
        )
    };
    let _ = context_registry;

    let has_user_message = !prompt.as_deref().unwrap_or("").is_empty()
        || spawn_params
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|params| !params.is_empty())
        || content.as_ref().is_some_and(|content| !content.is_empty());
    let user_prompt_message: Option<Value> = if has_user_message {
        let tags = user_prompt_tags(prompt_is_continuation);
        Some(json!({
            "role": "user",
            "content": build_user_message_content(
                prompt.as_deref(),
                spawn_params.as_ref(),
                content.as_deref(),
            ),
            "tags": tags,
            "sentAt": now_millis(),
            "keepDuringTruncation": true,
        }))
    } else {
        None
    };

    let prior_messages = cap_user_image_history(
        &agent_state.message_history,
        user_prompt_message.as_slice(),
    );
    let mut initial_messages = prior_messages.clone();
    if has_user_message && let Some(user_prompt) = &user_prompt_message {
        initial_messages.push(user_prompt.clone());
        if let Some(prompt_text) = prompt.as_deref()
            && prompt_text == "/compact"
        {
            initial_messages.push(json!({
                "role": "user",
                "content": with_system_instruction_tags(
                    "Summarize the conversation so far so the user can continue with a smaller history.",
                ),
            }));
        }
    }
    if !instructions_prompt.is_empty() {
        initial_messages.push(json!({
            "role": "user",
            "content": instructions_prompt,
            "tags": ["INSTRUCTIONS_PROMPT"],
            "keepLastTags": ["INSTRUCTIONS_PROMPT"],
        }));
    }

    let tool_definitions = tool_definitions_from_tools(&tools);
    let earlier_prompts: Vec<Value> = initial_messages
        .iter()
        .filter(|message| {
            message
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|tags| tags.iter().any(|tag| tag == "USER_PROMPT"))
        })
        .cloned()
        .collect();

    agent_state.message_history = initial_messages;
    agent_state.system_prompt = system.clone();
    agent_state.tool_definitions = tool_definitions;
    if !same_context_model(
        agent_state
            .context_token_baseline
            .as_ref()
            .map(|baseline| baseline.model.as_str()),
        template.model(),
    ) {
        agent_state.context_token_baseline = None;
    }
    let tools_for_token_count = tools_for_context_estimate(&agent_state.tool_definitions);

    let run_id = match ledger.as_mut() {
        Some(ledger) => {
            let id = ledger.start_agent_run(template.id(), &agent_state.ancestor_run_ids);
            match id {
                Some(id) => id,
                None if (is_aborted)() => {
                    return Ok(LoopAgentStepsResult {
                        agent_state,
                        output: json!({"type": "error", "message": "Run cancelled by user"}),
                    });
                }
                None => return Err("Failed to start agent run".to_string()),
            }
        }
        None => agent_state
            .run_id
            .clone()
            .unwrap_or_else(|| format!("run-{}", now_millis())),
    };
    agent_state.run_id = Some(run_id.clone());

    let max_context_length = template
        .compact_context_max_length()
        .unwrap_or_else(|| context_pruner_budget_for_model(template.model()));
    let stops_on_no_progress = is_root && template.handle_steps().is_none();
    let mut turn_progress = TurnProgress::new();
    let mut should_end_turn = false;
    let mut has_retried_output_schema = false;
    let mut has_checked_completion = false;
    let mut used_work_tools = false;
    let mut deadline_reminder_level = 0u8;
    let mut current_prompt = prompt;
    let mut total_steps = 0usize;
    let mut idle_checked = false;

    loop {
        // Step prompt for the compaction fixed-prefix estimate.
        let step_prompt = get_agent_prompt(
            &template,
            PromptType::StepPrompt,
            &file_context,
            &agent_state,
            &registry,
            false,
        )
        .await;

        let fixed_token_count = count_tokens(&system)
            + count_tokens_json(&tools_for_token_count)
            + step_prompt
                .as_ref()
                .map(|prompt| {
                    count_tokens_messages(&[json!({
                        "role": "user",
                        "content": prompt,
                    })])
                })
                .unwrap_or(0);

        if template
            .raw
            .get("compactContext")
            .is_some_and(|value| !value.is_null())
            && !should_end_turn
            && let Some(hook) = compaction_hook.as_mut()
        {
            let threshold_tokens = compaction_threshold(max_context_length);
            let baseline_tokens = agent_state.context_token_baseline.as_ref().and_then(|baseline| {
                same_context_model(Some(&baseline.model), template.model())
                    .then_some(baseline.tokens)
            });
            let history = &agent_state.message_history;
            let last_user_prompt = history
                .iter()
                .rposition(|message| {
                    message
                        .get("tags")
                        .and_then(Value::as_array)
                        .is_some_and(|tags| tags.iter().any(|tag| tag == "USER_PROMPT"))
                })
                .map(|index| index + 1)
                .unwrap_or(0);
            let fresh_turn = !history[last_user_prompt.min(history.len())..]
                .iter()
                .any(|message| message.get("role").and_then(Value::as_str) == Some("assistant"));
            let over_budget = baseline_tokens.is_some_and(|tokens| {
                tokens > max_context_length as u64
                    || (fresh_turn && agent_state.context_token_count > max_context_length as u64)
            });
            let over_limit = over_budget
                || baseline_tokens.is_some_and(|tokens| {
                    tokens > threshold_tokens as u64
                        && automatic_compaction_is_worthwhile(
                            history,
                            max_context_length,
                            threshold_tokens,
                            fixed_token_count,
                            template.max_output_tokens(),
                        )
                });
            let _ = idle_checked;
            idle_checked = true;
            let trigger = if over_limit {
                Some(CompactionTrigger::ContextLimit)
            } else if agent_state
                .context_token_baseline
                .as_ref()
                .is_some_and(|_| {
                    // Idle cache expiry is decided by the conversation
                    // summary implementation; the loop passes the context
                    // limit trigger here.
                    false
                })
            {
                Some(CompactionTrigger::CacheExpiry)
            } else {
                None
            };
            if let Some(trigger) = trigger {
                let compacted = hook.compact(LoopCompactionRequest {
                    agent_state: &mut agent_state,
                    trigger,
                    threshold_tokens,
                    max_context_length,
                    fresh_turn,
                    over_budget,
                    fixed_token_count,
                    system: &system,
                    model: template.model(),
                });
                if !compacted && over_budget {
                    return Err(compaction_over_budget_message(
                        max_context_length,
                        false,
                    ));
                }
            }
        }

        // 1. Programmatic step for agents with handleSteps.
        let mut n: Option<u32> = None;
        if template.handle_steps().is_some()
            && let Some(programmatic) = programmatic.as_deref_mut()
        {
            let outcome = programmatic.run(
                &mut agent_state,
                ProgrammaticStepContext {
                    prompt: current_prompt.as_deref(),
                    step_number: total_steps,
                    steps_complete: should_end_turn,
                    system: &system,
                    tools: &tools,
                },
            );
            n = outcome.generate_n;
            total_steps = outcome.step_number;
            should_end_turn = outcome.end_turn;
        }

        // Output required but not set yet: one retry.
        if template.output_schema().is_some()
            && agent_state.output.is_none()
            && should_end_turn
            && !has_retried_output_schema
        {
            has_retried_output_schema = true;
            agent_state.message_history.push(json!({
                "role": "user",
                "content": with_system_tags(
                    "You must use the \"set_output\" tool to provide a result that matches the output schema before ending your turn. The output schema is required for this agent.",
                ),
                "keepDuringTruncation": true,
            }));
            should_end_turn = false;
        }

        // One completion check after concrete work.
        if should_end_turn
            && template
                .raw
                .get("completionCheck")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            && template.handle_steps().is_none()
            && used_work_tools
            && !has_checked_completion
            && agent_state.steps_remaining.is_some_and(|steps| steps > 0)
            && deadline_at_ms.is_none_or(|deadline| deadline.saturating_sub(now_millis()) >= 120_000)
        {
            has_checked_completion = true;
            if template.output_mode() == Some(OutputMode::LastMessage)
                && output_for_parent(&get_agent_output(&agent_state, &template)).is_string()
            {
                // The checkpoint only matters for optional-check rollback,
                // which the Rust runner leaves to the caller.
            }
            agent_state.message_history.push(json!({
                "role": "user",
                "content": with_system_tags(
                    "Final completion check: compare the actual deliverables with the user request: exact paths, interfaces, formats, correctness, and any performance requirements. If a necessary check or repair is missing, use the available tools to finish it. Verify the final edited files; rerun affected checks after repairs, but do not repeat passing checks when the relevant files have not changed. Preserve the tested command's exit status when filtering output (for example, Bash pipefail or explicit status capture); a successful output filter is not a passing test. Fix causes rather than skipping tests, weakening assertions, swallowing errors, or adding type/lint suppressions just to pass. If changing a check is required by the requested behavior, explain why and verify that behavior. Respect permission boundaries, refusals, and requests to stop; if awaiting user input or genuinely blocked, report that and end. Otherwise give a concise final answer stating what was verified, which checks failed or could not run, and any remaining limitations.",
                ),
            }));
            should_end_turn = false;
        }

        if should_end_turn {
            break;
        }

        if let Some(deadline) = deadline_at_ms {
            let remaining_ms = deadline.saturating_sub(now_millis());
            let seconds = remaining_ms.div_ceil(1_000);
            let level = if seconds <= 60 {
                3
            } else if seconds <= 300 {
                2
            } else {
                1
            };
            if level > deadline_reminder_level {
                deadline_reminder_level = level;
                agent_state.message_history.push(json!({
                    "role": "user",
                    "content": with_system_tags(&format!(
                        "Time budget: approximately {seconds} seconds remain before the host deadline. Prioritize saving usable deliverables and checking the required contract. Avoid optional exploration or starting work that cannot finish in time.",
                    )),
                }));
            }
        }

        if (is_aborted)() {
            agent_state.message_history.push(json!({
                "role": "user",
                "content": with_system_tags(crate::messages::USER_INTERRUPTED_MESSAGE),
            }));
            if let Some(ledger) = ledger.as_mut() {
                ledger.finish_agent_run(RunFinish {
                    run_id: &run_id,
                    status: "cancelled",
                    total_steps,
                    direct_credits: agent_state.direct_credits_used as f64,
                    total_credits: agent_state.credits_used as f64,
                    error_message: None,
                    turn_kpis: None,
                });
            }
            return Ok(LoopAgentStepsResult {
                agent_state,
                output: json!({"type": "error", "message": "Run cancelled by user"}),
            });
        }

        let credits_before = agent_state.direct_credits_used;
        let children_before = agent_state.child_run_ids.len();
        let step_result = {
            let mut chunk_writer = |chunk: Value| (on_response_chunk)(chunk);
            run_agent_step(RunAgentStepParams {
                api_key,
                client_session_id,
                cost_mode,
                fingerprint_id,
                user_id,
                user_input_id,
                agent_type: agent_type.clone(),
                agent_template: template.clone(),
                agent_state: agent_state.clone(),
                file_context: file_context.clone(),
                local_agent_templates: local_agent_templates.clone(),
                system: system.clone(),
                n,
                tools: tools.clone(),
                additional_tool_definitions: additional_definitions.clone(),
                model_runner: &mut *model_runner,
                executor,
                web,
                root_only_spawning,
                context_budget,
                on_response_chunk: &mut chunk_writer,
            })
            .await
        };

        let step = match step_result {
            Ok(step) => step,
            Err(StepFailure::TodoLoop | StepFailure::FileEditLoop) => {
                let message = match step_result {
                    Err(StepFailure::TodoLoop) => StepFailure::TodoLoop.message(),
                    Err(StepFailure::FileEditLoop) => StepFailure::FileEditLoop.message(),
                    _ => unreachable!(),
                };
                if let Some(ledger) = ledger.as_mut() {
                    ledger.finish_agent_run(RunFinish {
                    run_id: &run_id,
                    status: "failed",
                    total_steps,
                    direct_credits: agent_state.direct_credits_used as f64,
                    total_credits: agent_state.credits_used as f64,
                    error_message: Some(&message),
                    turn_kpis: None,
                });
                }
                return Ok(LoopAgentStepsResult {
                    agent_state,
                    output: json!({"type": "error", "message": message}),
                });
            }
            Err(StepFailure::Stream(message)) => {
                if let Some(ledger) = ledger.as_mut() {
                    ledger.finish_agent_run(RunFinish {
                    run_id: &run_id,
                    status: "failed",
                    total_steps,
                    direct_credits: agent_state.direct_credits_used as f64,
                    total_credits: agent_state.credits_used as f64,
                    error_message: Some(&message),
                    turn_kpis: None,
                });
                }
                return Ok(LoopAgentStepsResult {
                    agent_state,
                    output: json!({"type": "error", "message": format!("Agent run error: {message}")}),
                });
            }
        };

        total_steps += 1;
        let new_state = step.agent_state;
        if let Some(ledger) = ledger.as_mut()
            && let Some(run_id_state) = new_state.run_id.as_deref()
        {
            let new_children = new_state
                .child_run_ids
                .get(children_before..)
                .unwrap_or(&[])
                .to_vec();
            ledger.add_agent_step(
                run_id_state,
                total_steps,
                (new_state.direct_credits_used - credits_before) as f64,
                &new_children,
                step.message_id.as_deref(),
                "completed",
            );
        }
        agent_state = new_state;
        should_end_turn = step.should_end_turn;
        used_work_tools = used_work_tools || step.used_work_tools;
        current_prompt = None;

        let steered: Vec<String> = steering.as_deref_mut().map(|drain| drain()).unwrap_or_default();
        if !steered.is_empty() {
            let mut messages: Vec<Value> = Vec::new();
            for text in steered {
                let content = build_user_message_content(Some(&text), None, None);
                messages.push(json!({
                    "role": "user",
                    "content": frame_steering_content(&content),
                    "tags": ["USER_PROMPT"],
                    "keepDuringTruncation": true,
                }));
            }
            let before = agent_state.message_history.clone();
            let history = cap_user_image_history(&before, &messages);
            agent_state.message_history = history;
            agent_state.message_history.extend(messages);
            should_end_turn = false;
            turn_progress = TurnProgress::new();
        } else {
            let calls: Vec<StepToolCall> = step
                .step_tool_calls
                .iter()
                .filter_map(|call| {
                    Some(StepToolCall {
                        tool_call_id: call
                            .get("toolCallId")
                            .and_then(Value::as_str)?
                            .to_string(),
                        tool_name: call
                            .get("toolName")
                            .and_then(Value::as_str)?
                            .to_string(),
                        input: call.get("input").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            let results: Vec<Value> = step
                .step_tool_results
                .iter()
                .map(|result| result.to_history_message())
                .collect();
            let steps_without_progress = turn_progress.record_step(&calls, &results);
            if stops_on_no_progress
                && !should_end_turn
                && steps_without_progress >= NO_PROGRESS_STOP_THRESHOLD
            {
                (on_response_chunk)(Value::String(format!("{NO_PROGRESS_STOP_MESSAGE}\n\n")));
                agent_state.message_history.push(json!({
                    "role": "assistant",
                    "content": NO_PROGRESS_STOP_MESSAGE,
                }));
                break;
            }
        }
    }

    if clear_user_prompt_messages_after_response {
        agent_state.message_history = expire_messages(&agent_state.message_history, "userPrompt");
    }
    agent_state.context_token_count = recount_context_tokens(
        &agent_state,
        &system,
        &tools_for_token_count,
        template.model(),
    ) as u64;

    if let Some(ledger) = ledger.as_mut() {
        ledger.finish_agent_run(RunFinish {
                    run_id: &run_id,
                    status: "completed",
                    total_steps,
                    direct_credits: agent_state.direct_credits_used as f64,
                    total_credits: agent_state.credits_used as f64,
                    error_message: None,
                    turn_kpis: None,
                });
    }

    let output = get_agent_output(&agent_state, &template);
    let _ = (
        earlier_prompts,
        supports_cache_control,
        STEP_WARNING_MESSAGE,
        estimate_context_tokens,
    );

    Ok(LoopAgentStepsResult {
        agent_state,
        output,
    })
}

fn registry_templates_for(
    local_agent_templates: &LocalAgentTemplates,
    template: &AgentTemplate,
) -> LocalAgentTemplates {
    let mut templates = local_agent_templates.clone();
    templates.insert(template.id(), template.clone());
    templates
}

fn append_template_tool(template: &mut AgentTemplate, tool_name: &str) {
    if let Some(object) = template.raw.as_object_mut() {
        let entry = object
            .entry("toolNames".to_string())
            .or_insert_with(|| json!([]));
        if let Some(tool_names) = entry.as_array_mut() {
            tool_names.push(json!(tool_name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_stream::ModelStreamSource;
    use crate::run_agent_step::StepModel;
    use crate::stream_chunk::StreamChunk;
    use crate::prompt_agent_stream::AgentStreamRequest;

    struct ScriptedModel {
        turns: std::collections::VecDeque<Vec<StreamChunk>>,
    }

    struct ScriptedSource {
        chunks: std::collections::VecDeque<StreamChunk>,
    }

    #[async_trait::async_trait(?Send)]
    impl ModelStreamSource for ScriptedSource {
        async fn next_chunk(&mut self) -> Option<StreamChunk> {
            self.chunks.pop_front()
        }
        fn finish_reason(&self) -> Option<String> {
            Some("stop".to_string())
        }
    }

    #[async_trait::async_trait(?Send)]
    impl StepModel for ScriptedModel {
        async fn stream(&mut self, _request: AgentStreamRequest) -> Box<dyn ModelStreamSource> {
            let chunks = self.turns.pop_front().unwrap_or_default();
            Box::new(ScriptedSource {
                chunks: chunks.into(),
            })
        }
    }

    fn text_turn(text: &str) -> Vec<StreamChunk> {
        vec![StreamChunk::Text {
            text: text.to_string(),
            agent_id: None,
        }]
    }

    async fn run_loop(
        turns: Vec<Vec<StreamChunk>>,
        template: Value,
    ) -> (LoopAgentStepsResult, Vec<Value>, Vec<AgentState>) {
        struct RecordingLedger {
            states: Vec<AgentState>,
        }
        impl RunLedger for RecordingLedger {
            fn start_agent_run(&mut self, _agent_id: &str, _ancestor_run_ids: &[String]) -> Option<String> {
                Some("run-1".to_string())
            }
            fn finish_agent_run(&mut self, _finish: RunFinish<'_>) {}
        }
        let temp = std::env::temp_dir().join("freebuff-loop-agent-steps-test");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let mut state = AgentState::new("agent-1");
        state.steps_remaining = Some(5);
        let mut model = ScriptedModel {
            turns: turns.into(),
        };
        let mut events = Vec::new();
        let mut ledger = RecordingLedger { states: Vec::new() };
        let result = {
            let mut write = |event: Value| events.push(event);
            loop_agent_steps(LoopAgentStepsParams {
                api_key: "key",
                client_session_id: "s",
                cost_mode: None,
                fingerprint_id: "fp",
                user_id: None,
                user_input_id: "input-1",
                agent_type: "base".to_string(),
                agent_template: Some(AgentTemplate::new(template)),
                agent_state: state,
                clear_user_prompt_messages_after_response: true,
                content: None,
                file_context: ProjectFileContext::default(),
                local_agent_templates: LocalAgentTemplates::new(),
                parent_system_prompt: None,
                parent_tools: None,
                prompt: Some("hi".to_string()),
                spawn_params: None,
                prompt_is_continuation: false,
                steering: None,
                programmatic: None,
                compaction_hook: None,
                ledger: Some(&mut ledger),
                is_aborted: &|| false,
                deadline_at_ms: None,
                mcp_tool_definitions: BTreeMap::new(),
                project_profile_hooks: (false, false),
                model_runner: &mut model,
                executor: &executor,
                web: &web,
                root_only_spawning: false,
                context_budget: None,
                on_response_chunk: &mut write,
            })
            .await
            .unwrap()
        };
        (result, events, ledger.states)
    }

    #[tokio::test]
    async fn single_text_turn_completes_with_last_message_output() {
        let (result, _events, _) = run_loop(
            vec![text_turn("Hello there")],
            json!({
                "id": "base",
                "model": "deepseek/v4",
                "toolNames": [],
                "systemPrompt": "System prompt",
                "instructionsPrompt": "Do the task",
                "outputMode": "last_message",
            }),
        )
        .await;
        assert_eq!(result.output["type"], "lastMessage");
        let state = &result.agent_state;
        assert_eq!(state.run_id.as_deref(), Some("run-1"));
        assert_eq!(state.system_prompt, "System prompt");
        assert_eq!(state.steps_remaining, Some(4));
        // The user prompt expires at the end of the turn; its content moved on.
        let assistant_texts: Vec<String> = state
            .message_history
            .iter()
            .filter(|message| message["role"] == "assistant")
            .filter_map(|message| {
                message["content"]
                    .as_array()
                    .and_then(|parts| parts.first())
                    .and_then(|part| part["text"].as_str())
                    .map(str::to_string)
            })
            .collect();
        assert!(assistant_texts.iter().any(|text| text == "Hello there"));
    }

    #[tokio::test]
    async fn tool_step_continues_until_final_text() {
        use crate::stream_chunk::ToolCallChunk;
        let first_turn = vec![StreamChunk::ToolCall(ToolCallChunk {
            tool_call_id: "c1".to_string(),
            tool_name: "read_files".to_string(),
            input: json!({"paths": ["missing.txt"]}),
            provider_options: None,
        })];
        let (result, _events, _) = run_loop(
            vec![first_turn, text_turn("All done")],
            json!({
                "id": "base",
                "model": "deepseek/v4",
                "toolNames": ["read_files"],
                "outputMode": "last_message",
            }),
        )
        .await;
        assert_eq!(result.output["type"], "lastMessage");
        assert_eq!(result.agent_state.steps_remaining, Some(3));
        let has_tool = result
            .agent_state
            .message_history
            .iter()
            .any(|message| message["role"] == "tool");
        assert!(has_tool);
    }

    #[tokio::test]
    async fn missing_template_is_an_error() {
        let temp = std::env::temp_dir().join("freebuff-loop-agent-steps-test-2");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let mut model = ScriptedModel {
            turns: Default::default(),
        };
        let mut state = AgentState::new("agent-1");
        state.steps_remaining = Some(1);
        let result = loop_agent_steps(LoopAgentStepsParams {
            api_key: "key",
            client_session_id: "s",
            cost_mode: None,
            fingerprint_id: "fp",
            user_id: None,
            user_input_id: "input-1",
            agent_type: "missing".to_string(),
            agent_template: None,
            agent_state: state,
            clear_user_prompt_messages_after_response: true,
            content: None,
            file_context: ProjectFileContext::default(),
            local_agent_templates: LocalAgentTemplates::new(),
            parent_system_prompt: None,
            parent_tools: None,
            prompt: None,
            spawn_params: None,
            prompt_is_continuation: false,
            steering: None,
            programmatic: None,
            compaction_hook: None,
            ledger: None,
            is_aborted: &|| false,
            deadline_at_ms: None,
            mcp_tool_definitions: BTreeMap::new(),
            project_profile_hooks: (false, false),
            model_runner: &mut model,
            executor: &executor,
            web: &web,
            root_only_spawning: false,
            context_budget: None,
            on_response_chunk: &mut |_| {},
        })
        .await;
        assert_eq!(result.unwrap_err(), "Agent template not found for type: missing");
    }
}
