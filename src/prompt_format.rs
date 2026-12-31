//! Prompt placeholder formatting and agent prompts, ported from
//! `packages/agent-runtime/src/templates/{strings,prompts,types}.ts`.

use serde_json::{Value, json};

use crate::agent_stream::FunctionTool;

use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::AgentState;
use crate::agent_template::AgentTemplate;
use crate::file_context::ProjectFileContext;
use crate::messages::{escape_string, parse_user_message, unwrap_steering_text};
use crate::system_prompt::{
    get_git_changes_prompt, get_project_file_tree_prompt, get_system_info_prompt,
};

pub const PLACEHOLDERS: [&str; 13] = [
    "{CODEBUFF_AGENT_NAME}",
    "{CODEBUFF_CURRENT_DATE}",
    "{CODEBUFF_FILE_TREE_PROMPT_SMALL}",
    "{CODEBUFF_FILE_TREE_PROMPT}",
    "{CODEBUFF_FILE_TREE_PROMPT_LARGE}",
    "{CODEBUFF_GIT_CHANGES_PROMPT}",
    "{CODEBUFF_INITIAL_AGENT_PROMPT}",
    "{CODEBUFF_KNOWLEDGE_FILES_CONTENTS}",
    "{CODEBUFF_PROJECT_ROOT}",
    "{CODEBUFF_REMAINING_STEPS}",
    "{CODEBUFF_SYSTEM_INFO_PROMPT}",
    "{CODEBUFF_USER_CWD}",
    "{CODEBUFF_USER_INPUT_PROMPT}",
];

const KNOWLEDGE_FILE_NAMES_LOWERCASE: [&str; 2] = ["agents.md", "claude.md"];
const PROJECT_INSTRUCTIONS_HEADER: &str = "Project instructions:\nEach fenced block below is one instructions file, labeled with its path. Follow them for the rest of the session.";

/// The current date formatted like `Intl.DateTimeFormat('en-US', {year, month:'long', day})`.
pub fn format_current_date() -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as libc::time_t)
            .unwrap_or(0);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `now` and `tm` are valid for the call; localtime_r writes into tm.
        let result = unsafe { libc::localtime_r(&now, &mut tm) };
        if !result.is_null() {
            let month = MONTHS
                .get(tm.tm_mon as usize % 12)
                .copied()
                .unwrap_or("January");
            return format!("{month} {}, {}", tm.tm_mday, tm.tm_year + 1900);
        }
    }
    let date = time::OffsetDateTime::now_utc().date();
    let month = MONTHS
        .get(date.month() as usize - 1)
        .copied()
        .unwrap_or("January");
    format!("{month} {}, {}", date.day(), date.year())
}

fn with_system_reminder_tags(text: &str) -> String {
    format!("<system_reminder>{text}</system_reminder>")
}

fn project_instructions(file_context: &ProjectFileContext) -> String {
    let mut blocks = Vec::new();
    for (path, content) in &file_context.knowledge_files {
        let lower = path.to_lowercase();
        if KNOWLEDGE_FILE_NAMES_LOWERCASE.contains(&lower.as_str()) {
            blocks.push(format!("```{path}\n{}\n```", content.trim()));
        }
    }
    for (path, content) in &file_context.user_knowledge_files {
        blocks.push(format!("```{path}\n{}\n```", content.trim()));
    }
    if blocks.is_empty() {
        String::new()
    } else {
        format!("{PROJECT_INSTRUCTIONS_HEADER}\n\n{}", blocks.join("\n\n"))
    }
}

fn is_user_input_message(message: &Value) -> bool {
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let Some(content) = message.get("content").and_then(Value::as_array) else {
        return false;
    };
    let Some(first) = content.first() else {
        return false;
    };
    if first.get("type").and_then(Value::as_str) != Some("text") {
        return false;
    }
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter()
                .any(|tag| tag.as_str() == Some("USER_PROMPT"))
        })
}

fn last_user_input(agent_state: &AgentState) -> Option<String> {
    let message = agent_state
        .message_history
        .iter()
        .rev()
        .find(|message| is_user_input_message(message))?;
    let text = message
        .get("content")
        .and_then(Value::as_array)
        .and_then(|content| content.first())
        .and_then(|part| part.get("text"))
        .and_then(Value::as_str)?;
    Some(parse_user_message(text).unwrap_or_else(|| unwrap_steering_text(text)))
}

async fn template_for(
    registry: &AgentTemplateRegistry,
    agent_type: Option<&str>,
) -> Option<AgentTemplate> {
    let agent_type = agent_type?;
    registry.get_agent_template(agent_type).await.ok().flatten()
}

/// Replace every `{CODEBUFF_*}` placeholder in `prompt` with its current value.
pub async fn format_prompt(
    prompt: &str,
    file_context: &ProjectFileContext,
    agent_state: &AgentState,
    agent_templates: &AgentTemplateRegistry,
    initial_agent_prompt: Option<&str>,
) -> String {
    let agent_template = template_for(agent_templates, agent_state.agent_type.as_deref()).await;
    let last_user_input = last_user_input(agent_state).unwrap_or_default();
    let values: [String; 13] = [
        agent_template
            .as_ref()
            .and_then(|template| template.display_name())
            .filter(|name| !name.is_empty())
            .unwrap_or("Buffy")
            .to_string(),
        format_current_date(),
        get_project_file_tree_prompt(file_context, 2_500, "agent"),
        get_project_file_tree_prompt(file_context, 10_000, "agent"),
        get_project_file_tree_prompt(file_context, 190_000, "search"),
        get_git_changes_prompt(file_context),
        escape_string(initial_agent_prompt.unwrap_or("")),
        project_instructions(file_context),
        file_context.project_root.clone(),
        agent_state
            .steps_remaining
            .map(|steps| steps.to_string())
            .unwrap_or_else(|| "undefined".to_string()),
        get_system_info_prompt(file_context),
        file_context.cwd.clone(),
        escape_string(&last_user_input),
    ];
    let mut result = prompt.to_string();
    for (placeholder, value) in PLACEHOLDERS.iter().zip(values.iter()) {
        result = result.replace(placeholder, value);
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptType {
    SystemPrompt,
    InstructionsPrompt,
    StepPrompt,
}

impl PromptType {
    pub fn field(self) -> &'static str {
        match self {
            Self::SystemPrompt => "systemPrompt",
            Self::InstructionsPrompt => "instructionsPrompt",
            Self::StepPrompt => "stepPrompt",
        }
    }
}

/// The short agent name from a fully qualified agent ID:
/// `codebuff/file-picker@1.0.0` -> `file-picker`.
pub fn get_agent_short_name(agent_type: &str) -> &str {
    let without_version = agent_type.split('@').next().unwrap_or(agent_type);
    without_version
        .split('/')
        .next_back()
        .unwrap_or(without_version)
}

/// The provider-facing tool name for a direct subagent call.
pub fn get_agent_tool_name(agent_type: &str) -> String {
    get_agent_short_name(agent_type).replace('-', "_")
}

/// Agents offered to the model: only when the template has `spawn_agents`.
/// Build an input schema for an agent tool with prompt and params as
/// top-level fields, matching the spawn_agents schema.
pub fn build_agent_tool_input_schema(agent_template: &AgentTemplate) -> Value {
    let mut properties = serde_json::Map::new();
    if let Some(prompt) = agent_template.input_schema_prompt() {
        properties.insert("prompt".to_string(), prompt.clone());
    }
    if let Some(params) = agent_template.input_schema_params() {
        properties.insert("params".to_string(), params.clone());
    }
    json!({"type": "object", "properties": Value::Object(properties)})
}

/// Build tool definitions for spawnable agents: the model can call an agent
/// directly as a tool. Agent IDs stay hyphenated; tool names use underscores.
pub async fn build_agent_tool_set(
    registry: &AgentTemplateRegistry,
    spawnable_agents: &[String],
) -> Vec<FunctionTool> {
    let mut tools = Vec::new();
    for agent_type in spawnable_agents {
        let Ok(Some(agent_template)) = registry.get_agent_template(agent_type).await else {
            continue;
        };
        let tool_name = get_agent_tool_name(agent_type);
        let description = match agent_template.spawner_prompt() {
            Some(prompt) if !prompt.is_empty() => prompt.to_string(),
            _ => {
                let display_name = agent_template
                    .display_name()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(agent_type.as_str());
                format!("Spawn the {display_name} agent")
            }
        };
        let parameters = build_agent_tool_input_schema(&agent_template);
        tools.push(FunctionTool::new(&tool_name, &description, parameters));
    }
    tools
}

pub fn model_spawnable_agents(agent_template: &AgentTemplate) -> Vec<String> {
    if agent_template
        .tool_names()
        .iter()
        .any(|name| name == "spawn_agents")
    {
        agent_template.spawnable_agents()
    } else {
        Vec::new()
    }
}

/// JSON string for an input schema, or `None` when absent.
pub fn schema_to_json_str(schema: Option<&Value>) -> String {
    match schema {
        None => "None".to_string(),
        Some(Value::Null) => "None".to_string(),
        Some(value) => {
            let mut value = value.clone();
            if let Some(object) = value.as_object_mut() {
                object.remove("$schema");
            }
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "None".to_string())
        }
    }
}

fn build_single_agent_description(agent_type: &str, agent_template: Option<&AgentTemplate>) -> String {
    let Some(agent_template) = agent_template else {
        return format!(
            "- {agent_type}: Dynamic agent (description not available)\nprompt: {{\"description\": \"A coding task to complete\", \"type\": \"string\"}}\nparams: None"
        );
    };
    let mut parts: Vec<String> = Vec::new();
    let prompt = match agent_template.spawner_prompt() {
        Some(prompt) => format!("- {agent_type}: {prompt}"),
        None => format!("- {agent_type}: "),
    };
    parts.push(prompt);
    if agent_template.include_message_history() {
        parts.push("This agent can see the current message history.".to_string());
    }
    if agent_template.inherit_parent_system_prompt() {
        parts.push("This agent inherits the parent's system prompt for prompt caching.".to_string());
    }
    let input_schema_str = if agent_template.has_input_schema() {
        format!(
            "prompt: {}\nparams: {}",
            schema_to_json_str(agent_template.input_schema_prompt()),
            schema_to_json_str(agent_template.input_schema_params())
        )
    } else {
        "prompt: None\nparams: None".to_string()
    };
    parts.push(input_schema_str);
    parts.join("\n")
}

/// The full spawnable agents spec, for subagents that inherit the parent's
/// system prompt.
pub async fn build_full_spawnable_agents_spec(
    spawnable_agents: &[String],
    agent_templates: &AgentTemplateRegistry,
) -> String {
    if spawnable_agents.is_empty() {
        return String::new();
    }
    let mut descriptions = Vec::new();
    for agent_type in spawnable_agents {
        let template = template_for(agent_templates, Some(agent_type.as_str())).await;
        descriptions.push(build_single_agent_description(agent_type, template.as_ref()));
    }
    let agents_description = descriptions.join("\n\n");
    format!(
        "You are a subagent that can only spawn the following agents using the spawn_agents tool:\n\n{agents_description}"
    )
}

async fn spawnable_agents_list(
    agent_template: &AgentTemplate,
    agent_templates: &AgentTemplateRegistry,
    heading: &str,
) -> String {
    let agents = model_spawnable_agents(agent_template);
    if agents.is_empty() {
        return String::new();
    }
    let mut lines = Vec::new();
    for agent_type in &agents {
        let template = template_for(agent_templates, Some(agent_type.as_str())).await;
        match template.as_ref().and_then(|template| template.spawner_prompt()) {
            Some(prompt) => lines.push(format!("- {agent_type}: {prompt}")),
            None => lines.push(format!("- {agent_type}")),
        }
    }
    let descriptions = lines.join("\n");
    format!("\n\n{heading}\n\n{descriptions}")
}

/// Build one of an agent template's prompts (`systemPrompt`,
/// `instructionsPrompt`, `stepPrompt`) with placeholders, spawnable agents,
/// and output schema guidance applied.
pub async fn get_agent_prompt(
    agent_template: &AgentTemplate,
    prompt_type: PromptType,
    file_context: &ProjectFileContext,
    agent_state: &AgentState,
    agent_templates: &AgentTemplateRegistry,
    use_parent_tools: bool,
) -> Option<String> {
    let prompt_value = match prompt_type {
        PromptType::SystemPrompt => agent_template.system_prompt().to_string(),
        PromptType::InstructionsPrompt => agent_template.instructions_prompt().to_string(),
        PromptType::StepPrompt => agent_template.step_prompt().to_string(),
    };
    let mut prompt = format_prompt(&prompt_value,
    file_context,
    agent_state,
    agent_templates,
    None,).await;
    let mut addendum = String::new();

    let list_in_system_prompt = agent_template
        .spawnable_agents_in_system_prompt()
        && !agent_template.inherit_parent_system_prompt();

    if prompt_type == PromptType::StepPrompt
        && agent_state.agent_type.is_some()
        && !prompt.is_empty()
    {
        prompt = with_system_reminder_tags(&prompt);
    }

    if prompt_type == PromptType::SystemPrompt && list_in_system_prompt {
        addendum.push_str(
            &spawnable_agents_list(
                agent_template,
                agent_templates,
                "# Agents you can spawn",
            )
            .await,
        );
    }

    if prompt_type == PromptType::InstructionsPrompt && agent_state.agent_type.is_some() {
        let tool_names = agent_template.tool_names();
        let spawnable_agents = agent_template.spawnable_agents();
        if use_parent_tools {
            let tools = if tool_names.is_empty() {
                "none".to_string()
            } else {
                tool_names.join(", ")
            };
            addendum.push_str(&format!(
                "\n\nYou are a subagent that only has access to the following tools: {tools}. Previously referenced tools in the conversation may have only been available to the parent agent. Do not attempt to use any other tools besides these listed here. You will only get tool errors if you do."
            ));
            if !spawnable_agents.is_empty() {
                let spec = build_full_spawnable_agents_spec(&spawnable_agents, agent_templates).await;
                addendum.push_str(&format!("\n\n{spec}"));
            }
        } else if !list_in_system_prompt {
            addendum.push_str(
                &spawnable_agents_list(
                    agent_template,
                    agent_templates,
                    "You can spawn the following agents:",
                )
                .await,
            );
        }

        if let Some(output_schema) = agent_template.output_schema() {
            addendum.push_str("\n\n## Output Schema\n\n");
            addendum.push_str("When using the set_output tool, your output must conform to this schema. You may pass the fields either directly as top-level parameters or inside a `data` field — both are accepted.\n\n");
            addendum.push_str("```json\n");
            addendum.push_str(&schema_to_json_str(Some(output_schema)));
            addendum.push_str("\n```");
        }
    }

    let combined = format!("{prompt}{addendum}").trim().to_string();
    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_template::LocalAgentTemplates;
    use crate::file_context::{ProjectFileContext, SystemInfo};
    use serde_json::json;

    fn test_registry() -> AgentTemplateRegistry {
        let mut templates = LocalAgentTemplates::new();
        templates.insert(
            "base",
            AgentTemplate::new(json!({
                "id": "base",
                "displayName": "Buffy",
                "toolNames": ["spawn_agents"],
                "spawnableAgents": ["file-picker"],
                "systemPrompt": "You are {CODEBUFF_AGENT_NAME} on {CODEBUFF_CURRENT_DATE}. Root: {CODEBUFF_PROJECT_ROOT}. Steps: {CODEBUFF_REMAINING_STEPS}.",
                "instructionsPrompt": "Instr {CODEBUFF_USER_INPUT_PROMPT} cwd {CODEBUFF_USER_CWD}",
                "stepPrompt": "Keep going"
            })),
        );
        templates.insert(
            "file-picker",
            AgentTemplate::new(json!({
                "id": "file-picker",
                "displayName": "File Picker",
                "spawnerPrompt": "Find files",
                "includeMessageHistory": true,
                "outputMode": "structured_output",
                "outputSchema": {"$schema": "x", "type": "object", "properties": {"files": {"type": "array"}}}
            })),
        );
        AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
            .with_local_templates(templates)
    }

    fn test_context() -> ProjectFileContext {
        let mut context = ProjectFileContext {
            project_root: "/tmp/project".into(),
            cwd: "/tmp/project".into(),
            system_info: SystemInfo {
                platform: "linux".into(),
                shell: "bash".into(),
                ..SystemInfo::default()
            },
            ..ProjectFileContext::default()
        };
        context
            .knowledge_files
            .insert("AGENTS.md".into(), "Be nice.".into());
        context
    }

    #[tokio::test]
    async fn placeholders_and_variables_are_filled() {
        let registry = test_registry();
        let file_context = test_context();
        let mut state = AgentState::new("agent");
        state.agent_type = Some("file-picker".into());
        state.steps_remaining = Some(5);
        let rendered = format_prompt("Name {CODEBUFF_AGENT_NAME} date {CODEBUFF_CURRENT_DATE} steps {CODEBUFF_REMAINING_STEPS} root {CODEBUFF_PROJECT_ROOT}",
        &file_context,
        &state,
        &registry,
        None,).await;
        assert!(rendered.starts_with("Name File Picker date "));
        assert!(rendered.contains("steps 5 root /tmp/project"));
        let unknown = format_prompt("{CODEBUFF_AGENT_NAME}", &file_context, &AgentState::new("a"), &registry, None).await;
        assert_eq!(unknown, "Buffy");
        let instructions = project_instructions(&file_context);
        assert!(instructions.starts_with(PROJECT_INSTRUCTIONS_HEADER));
        assert!(instructions.contains("```AGENTS.md\nBe nice.\n```"));
    }

    #[tokio::test]
    async fn user_prompt_placeholder_reads_tagged_user_messages() {
        let registry = test_registry();
        let file_context = test_context();
        let mut state = AgentState::new("agent");
        state.message_history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "<user_message>fix \"bugs\"</user_message>"}], "tags": ["USER_PROMPT"]}),
        ];
        let rendered = format_prompt("Q: {CODEBUFF_USER_INPUT_PROMPT}",
        &file_context,
        &state,
        &registry,
        None,).await;
        assert_eq!(rendered, "Q: fix \\\"bugs\\\"");
    }

    #[tokio::test]
    async fn agent_prompts_add_spawnable_agents_and_output_schema() {
        let registry = test_registry();
        let file_context = test_context();
        let mut state = AgentState::new("agent");
        state.agent_type = Some("base".into());
        let base = registry.get_agent_template("base").await.unwrap().unwrap();
        let system = get_agent_prompt(
            &base,
            PromptType::SystemPrompt,
            &file_context,
            &state,
            &registry,
            false,
        )
        .await
        .unwrap();
        assert!(system.contains("You are Buffy on "));
        assert!(system.contains("Steps: undefined"));
        let instructions = get_agent_prompt(
            &base,
            PromptType::InstructionsPrompt,
            &file_context,
            &state,
            &registry,
            false,
        )
        .await
        .unwrap();
        assert!(instructions.contains("You can spawn the following agents:"));
        assert!(instructions.contains("- file-picker: Find files"));
        let step = get_agent_prompt(
            &base,
            PromptType::StepPrompt,
            &file_context,
            &state,
            &registry,
            false,
        )
        .await
        .unwrap();
        assert_eq!(step, "<system_reminder>Keep going</system_reminder>");

        let picker = registry.get_agent_template("file-picker").await.unwrap().unwrap();
        let picker_instructions = get_agent_prompt(
            &picker,
            PromptType::InstructionsPrompt,
            &file_context,
            &state,
            &registry,
            true,
        )
        .await
        .unwrap();
        assert!(picker_instructions.contains("only has access to the following tools: none."));
        assert!(picker_instructions.contains("## Output Schema"));
        assert!(picker_instructions.contains("\"type\": \"object\""));
        assert!(!picker_instructions.contains("$schema"));
    }

    #[tokio::test]
    async fn spawnable_agent_spec_lists_descriptions() {
        let registry = test_registry();
        let spec = build_full_spawnable_agents_spec(&["file-picker".to_string()], &registry).await;
        assert!(spec.starts_with("You are a subagent that can only spawn the following agents using the spawn_agents tool:"));
        assert!(spec.contains("- file-picker: Find files"));
        assert!(spec.contains("This agent can see the current message history."));
        assert!(spec.contains("prompt: None"));
        assert_eq!(get_agent_short_name("codebuff/file-picker@1.0.0"), "file-picker");
        assert_eq!(get_agent_tool_name("codebuff/file-picker@1.0.0"), "file_picker");
    }
}
