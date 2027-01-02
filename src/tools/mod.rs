//! Local tool registry for the agent runtime: tool definitions, input repair,
//! and execution. Mirrors `common/src/tools/params/` and the SDK handlers.

pub mod call;
pub mod code_search;
pub mod edit;
pub mod files;
pub mod gravity_index_cta;
pub mod ignore;
pub mod lookup;
pub mod paths;
pub mod propose;
pub mod read_url;
pub mod session;
pub mod spawn_agent_utils;
pub mod spawn_agents;
pub mod subtree;
pub mod terminal;
pub mod schema;
pub mod text;
pub mod tool_executor;
pub mod tool_input_stream;
pub mod web;
pub mod web_api;

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::agent_template::AgentTemplate;

/// All native tool names, matching `toolNames` in
/// `common/src/tools/constants.ts`.
pub const NATIVE_TOOL_NAMES: [&str; 40] = [
    "apply_patch",
    "add_subgoal",
    "add_message",
    "ask_user",
    "browser_logs",
    "code_search",
    "cloud_plan_ready",
    "create_plan",
    "end_turn",
    "find_files",
    "generate_image",
    "glob",
    "gravity_index",
    "list_directory",
    "lookup_agent_info",
    "propose_str_replace",
    "propose_write_file",
    "read_docs",
    "read_files",
    "read_subtree",
    "read_tool_output",
    "read_url",
    "render_ui",
    "report_project_profile",
    "report_task_check",
    "run_file_change_hooks",
    "run_terminal_command",
    "set_messages",
    "set_output",
    "skill",
    "spawn_agents",
    "spawn_agent_inline",
    "str_replace",
    "suggest_followups",
    "task_completed",
    "think_deeply",
    "update_subgoal",
    "web_search",
    "write_file",
    "write_todos",
];

use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::AgentState;
use crate::agent_stream::FunctionTool;
use crate::project_file_tree::FileTreeContext;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for ToolError {}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutputPart {
    Json(Value),
    Media { data: String, media_type: String },
}

/// Subagent execution wired into tool dispatch: the loop to run children with,
/// live cap state, and the shared sink for lifecycle events.
pub struct SpawnRuntime {
    pub runner: Box<dyn spawn_agents::SubagentLoop + Send>,
    pub state: spawn_agents::SpawnRuntimeState,
    pub event_sink: std::sync::Arc<Mutex<Vec<Value>>>,
}

impl std::fmt::Debug for SpawnRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpawnRuntime")
            .field("state", &self.state)
            .field("pending_events", &self.event_sink.lock().map(|sink| sink.len()).ok())
            .finish()
    }
}

pub struct ToolExecutor {
    pub project_root: PathBuf,
    pub windowed_file_reads: bool,
    pub file_context: FileTreeContext,
    pub run_id: String,
    pub agent_registry: AgentTemplateRegistry,
    pub root_only_spawning: bool,
    spawn_runtime: Option<Mutex<SpawnRuntime>>,
    find_files_runtime: Option<Mutex<crate::find_files::FindFilesRuntime>>,
    client_tool_runtime: Option<Mutex<crate::client_tools::ClientToolRuntime>>,
    mcp_runtime: Option<crate::mcp_client::McpRuntime>,
    override_tools: Option<crate::sponsored_override_tools::SponsoredOverrideTools>,
    proposed: Mutex<propose::ProposedContentStore>,
}

impl std::fmt::Debug for ToolExecutor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolExecutor")
            .field("project_root", &self.project_root)
            .field("windowed_file_reads", &self.windowed_file_reads)
            .field("file_context", &self.file_context)
            .field("run_id", &self.run_id)
            .field("agent_registry", &self.agent_registry)
            .field("root_only_spawning", &self.root_only_spawning)
            .field("spawn_runtime", &self.spawn_runtime)
            .field("find_files_runtime", &self.find_files_runtime)
            .field("client_tool_runtime", &self.client_tool_runtime)
            .field("mcp_runtime", &self.mcp_runtime)
            .field(
                "override_tools",
                &self
                    .override_tools
                    .as_ref()
                    .map(|tools| tools.keys().collect::<Vec<_>>()),
            )
            .field("proposed", &self.proposed)
            .finish()
    }
}

impl ToolExecutor {
    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        Self {
            project_root: project_root.into(),
            windowed_file_reads: false,
            file_context: FileTreeContext::default(),
            run_id: "run".to_string(),
            agent_registry: AgentTemplateRegistry::from_process_env(),
            root_only_spawning: false,
            spawn_runtime: None,
            find_files_runtime: None,
            client_tool_runtime: None,
            mcp_runtime: None,
            override_tools: None,
            proposed: Mutex::new(propose::ProposedContentStore::default()),
        }
    }

    /// Wire in subagent execution so `spawn_agents` and `spawn_agent_inline`
    /// run through the tool dispatch. Events are pushed into `event_sink`.
    pub fn with_spawn_runtime(
        mut self,
        runner: Box<dyn spawn_agents::SubagentLoop + Send>,
        event_sink: std::sync::Arc<Mutex<Vec<Value>>>,
    ) -> Self {
        self.spawn_runtime = Some(Mutex::new(SpawnRuntime {
            runner,
            state: spawn_agents::SpawnRuntimeState::new(),
            event_sink,
        }));
        self
    }

    /// Wire in the client tool-call handler for `browser_logs` and `ask_user`.
    pub fn with_client_tool_handler(
        mut self,
        handler: Box<dyn crate::client_tools::ClientToolCallHandler>,
    ) -> Self {
        self.client_tool_runtime = Some(Mutex::new(
            crate::client_tools::ClientToolRuntime { handler },
        ));
        self
    }

    /// Wire in `find_files`: the project file context, a model provider, and
    /// the client file-loading callback.
    pub fn with_find_files_runtime(
        mut self,
        file_context: crate::file_context::ProjectFileContext,
        metadata: crate::find_files::FindFilesMetadata,
        llm: Box<dyn crate::find_files::FindFilesLlm>,
        client: Box<dyn crate::find_files::RequestFilesClient>,
    ) -> Self {
        self.find_files_runtime = Some(Mutex::new(crate::find_files::FindFilesRuntime {
            file_context,
            metadata,
            llm,
            client,
        }));
        self
    }

    /// Wire in loaded MCP tool definitions and call bindings.
    pub fn with_mcp_runtime(mut self, mcp_runtime: crate::mcp_client::McpRuntime) -> Self {
        self.mcp_runtime = Some(mcp_runtime);
        self
    }

    /// Replace local tool handlers with an `overrideTools` map, as a sponsored
    /// turn does. `str_replace` and `apply_patch` fall back to `write_file`.
    pub fn with_override_tools(
        mut self,
        override_tools: crate::sponsored_override_tools::SponsoredOverrideTools,
    ) -> Self {
        self.override_tools = Some(override_tools);
        self
    }

    async fn execute_override_tool(
        &self,
        name: &str,
        input: &Value,
    ) -> Option<Vec<ToolOutputPart>> {
        let tools = self.override_tools.as_ref()?;
        let handler = tools.get(name).or_else(|| {
            matches!(name, "str_replace" | "apply_patch")
                .then(|| tools.get("write_file"))
                .flatten()
        })?;
        Some(match handler.call(input.clone()).await {
            Ok(value) => crate::sponsored_override_tools::override_output_parts(value),
            Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error}))],
        })
    }

    pub fn with_root_only_spawning(mut self, root_only_spawning: bool) -> Self {
        self.root_only_spawning = root_only_spawning;
        self
    }

    pub fn with_windowed_file_reads(mut self, windowed: bool) -> Self {
        self.windowed_file_reads = windowed;
        self
    }

    pub fn with_file_context(mut self, file_context: FileTreeContext) -> Self {
        self.file_context = file_context;
        self
    }

    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = run_id.into();
        self
    }

    pub fn with_agent_registry(mut self, agent_registry: AgentTemplateRegistry) -> Self {
        self.agent_registry = agent_registry;
        self
    }

    /// Access the proposed-content store (for example to clear it when a run
    /// completes).
    pub fn proposed_content(&self) -> &Mutex<propose::ProposedContentStore> {
        &self.proposed
    }

    fn execute_local(
        &self,
        name: &str,
        input: &Value,
    ) -> Result<Vec<ToolOutputPart>, ToolError> {
        match name {
            "read_files" => {
                files::read_files_with_token_callers(
                    &self.project_root,
                    input,
                    self.windowed_file_reads,
                    Some(&self.file_context.token_callers),
                )
            }
            "list_directory" => list_directory_call(&self.project_root, input),
            "glob" => glob_call(&self.project_root, input),
            "write_file" => edit::write_file(&self.project_root, input),
            "str_replace" => edit::str_replace(&self.project_root, input),
            "apply_patch" => edit::apply_patch(&self.project_root, input),
            "run_file_change_hooks" => Ok(terminal::run_file_change_hooks(input)),
            "code_search" => code_search::code_search(&self.project_root, input),
            "read_subtree" => subtree::read_subtree(&self.file_context, input),
            "propose_write_file" => {
                let mut store = self.proposed.lock().unwrap_or_else(|e| e.into_inner());
                propose::propose_write_file(&mut store, &self.run_id, &self.project_root, input)
            }
            "propose_str_replace" => {
                let mut store = self.proposed.lock().unwrap_or_else(|e| e.into_inner());
                propose::propose_str_replace(&mut store, &self.run_id, &self.project_root, input)
            }
            _ => Err(ToolError::new(format!("Unknown tool: {name}"))),
        }
    }

    /// Execute one local tool call and return its JSON and media output parts.
    /// Tool failures become `{"errorMessage": ...}` like the runtime.
    pub fn execute(&self, name: &str, raw_input: &Value) -> Vec<ToolOutputPart> {
        let input = repair_input(name, raw_input);
        match self.execute_local(name, &input) {
            Ok(parts) => parts,
            Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
        }
    }

    /// Execute a local or session tool call with the agent state attached.
    pub async fn execute_with_state(
        &self,
        state: &mut AgentState,
        name: &str,
        raw_input: &Value,
        tool_names: &[String],
    ) -> Vec<ToolOutputPart> {
        let input = repair_input(name, raw_input);
        if let Some(parts) = self.execute_override_tool(name, &input).await {
            return parts;
        }
        if name == "run_terminal_command" {
            return match terminal::run_terminal_command(&self.project_root, &input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "read_url" {
            return match read_url::read_url_call(&input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "lookup_agent_info" {
            return match lookup::lookup_agent_info(&self.agent_registry, &input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "find_files"
            && let Some(result) = self.execute_find_files(state, &input).await
        {
            return match result {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if let Some(result) = self.execute_client_tool(name, &input).await {
            return match result {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        match self.execute_local(name, &input) {
            Ok(parts) => parts,
            Err(error) if error.message.starts_with("Unknown tool:") => {
                if let Some(result) = self.execute_mcp_tool(name, &input).await {
                    return match result {
                        Ok(parts) => parts,
                        Err(error) => {
                            vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                        }
                    };
                }
                match session::execute_session_tool(
                    state,
                    name,
                    &input,
                    tool_names,
                    &self.project_root,
                ) {
                    Some(Ok(parts)) => parts,
                    Some(Err(error)) => {
                        vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                    }
                    None => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
                }
            }
            Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
        }
    }

    /// Execute a local, session, or web-backed tool with the full context.
    pub async fn execute_with_context(
        &self,
        state: &mut AgentState,
        name: &str,
        raw_input: &Value,
        tool_names: &[String],
        web: &web::WebToolContext,
    ) -> Vec<ToolOutputPart> {
        let input = repair_input(name, raw_input);
        if let Some(parts) = self.execute_override_tool(name, &input).await {
            return parts;
        }
        if name == "run_terminal_command" {
            return match terminal::run_terminal_command(&self.project_root, &input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "read_url" {
            return match read_url::read_url_call(&input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "lookup_agent_info" {
            return match lookup::lookup_agent_info(&self.agent_registry, &input).await {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if name == "find_files"
            && let Some(result) = self.execute_find_files(state, &input).await
        {
            return match result {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        if let Some(result) = self.execute_client_tool(name, &input).await {
            return match result {
                Ok(parts) => parts,
                Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
            };
        }
        match self.execute_local(name, &input) {
            Ok(parts) => parts,
            Err(error) if error.message.starts_with("Unknown tool:") => {
                if let Some(result) = self.execute_mcp_tool(name, &input).await {
                    return match result {
                        Ok(parts) => parts,
                        Err(error) => {
                            vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                        }
                    };
                }
                if let Some(result) = session::execute_session_tool(
                    state,
                    name,
                    &input,
                    tool_names,
                    &self.project_root,
                ) {
                    return match result {
                        Ok(parts) => parts,
                        Err(error) => {
                            vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                        }
                    };
                }
                if let Some(result) = self.execute_spawn_tool(state, name, &input, tool_names).await {
                    return match result {
                        Ok(parts) => parts,
                        Err(error) => {
                            vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                        }
                    };
                }
                if let Some(result) = web::execute_web_tool(web, name, &input).await {
                    return match result {
                        Ok(parts) => parts,
                        Err(error) => {
                            vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                        }
                    };
                }
                vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
            }
            Err(error) => vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))],
        }
    }
    /// Dispatch a loaded MCP tool by its exposed name.
    async fn execute_mcp_tool(
        &self,
        name: &str,
        input: &Value,
    ) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
        let runtime = self.mcp_runtime.as_ref()?;
        let binding = runtime.bindings.get(name)?;
        Some(
            match crate::mcp_client::call_mcp_tool(&binding.config, &binding.tool, input).await {
                Ok(parts) => Ok(parts),
                Err(error) => Err(ToolError::new(error)),
            },
        )
    }

    /// Dispatch client-backed tools (`browser_logs` and `ask_user`) when a
    /// client handler is configured.
    #[allow(clippy::await_holding_lock)]
    async fn execute_client_tool(
        &self,
        name: &str,
        input: &Value,
    ) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
        if !matches!(name, "browser_logs" | "ask_user") {
            return None;
        }
        let runtime = self.client_tool_runtime.as_ref()?;
        let mut runtime = runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Some(match name {
            "browser_logs" => {
                crate::client_tools::handle_browser_logs(input, runtime.handler.as_mut()).await
            }
            "ask_user" => {
                crate::client_tools::handle_ask_user(input, runtime.handler.as_mut()).await
            }
            _ => None?,
        })
    }

    /// Dispatch `find_files` when a find-files runtime is configured.
    #[allow(clippy::await_holding_lock)]
    async fn execute_find_files(
        &self,
        state: &AgentState,
        input: &Value,
    ) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
        let runtime = self.find_files_runtime.as_ref()?;
        let mut runtime = runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let crate::find_files::FindFilesRuntime {
            file_context,
            metadata,
            llm,
            client,
        } = &mut *runtime;
        Some(
            crate::find_files::handle_find_files(
                input,
                crate::find_files::HandleFindFilesParams {
                    messages: &state.message_history,
                    file_context,
                    metadata: metadata.clone(),
                    llm: llm.as_mut(),
                    client: client.as_mut(),
                },
            )
            .await,
        )
    }

    /// Dispatch a spawn tool when a spawn runtime is configured.
    #[allow(clippy::await_holding_lock)]
    async fn execute_spawn_tool(
        &self,
        state: &mut AgentState,
        name: &str,
        input: &Value,
        tool_names: &[String],
    ) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
        if !matches!(name, "spawn_agents" | "spawn_agent_inline") {
            return None;
        }
        let parent_template = match state.agent_type.as_deref() {
            Some(agent_type) => self
                .agent_registry
                .get_agent_template(agent_type)
                .await
                .ok()
                .flatten(),
            None => None,
        }
        .unwrap_or_else(|| {
            AgentTemplate::new(json!({"id": state.agent_type.clone().unwrap_or_default()}))
        });
        let runtime = self.spawn_runtime.as_ref()?;
        let mut runtime = runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let SpawnRuntime {
            runner,
            state: spawn_state,
            event_sink,
        } = &mut *runtime;
        let parent_tools = self.parent_function_tools(state, tool_names);
        let current_assistant_messages = crate::agent_output::get_last_assistant_turn_messages(&state.message_history);
        let parent_system_prompt = (!state.system_prompt.is_empty()).then(|| state.system_prompt.clone());
        let user_input_id = state
            .run_id
            .clone()
            .unwrap_or_else(|| self.run_id.clone());
        let mut write = |event: Value| {
            if let Ok(mut sink) = event_sink.lock() {
                sink.push(event);
            }
        };
        if name == "spawn_agents" {
            let parts = spawn_agents::handle_spawn_agents(spawn_agents::SpawnAgentsRequest {
                input,
                parent_agent_state: state,
                parent_template: &parent_template,
                current_assistant_messages: &current_assistant_messages,
                registry: &self.agent_registry,
                runner: &mut **runner,
                spawn_state,
                write_to_client: &mut write,
                root_only_spawning: self.root_only_spawning,
                user_input_id: &user_input_id,
                parent_system_prompt: parent_system_prompt.as_deref(),
                parent_tools: &parent_tools,
            })
            .await;
            Some(Ok(parts))
        } else {
            Some(spawn_agents::handle_spawn_agent_inline(
                spawn_agents::SpawnAgentInlineRequest {
                    input,
                    tool_call_id: "",
                    parent_agent_state: state,
                    parent_template: &parent_template,
                    current_assistant_messages: &current_assistant_messages,
                    registry: &self.agent_registry,
                    runner: &mut **runner,
                    write_to_client: &mut write,
                    root_only_spawning: self.root_only_spawning,
                    user_input_id: &user_input_id,
                    parent_system_prompt: parent_system_prompt.as_deref().unwrap_or(""),
                    parent_tools: &parent_tools,
                },
            )
            .await)
        }
    }

    fn parent_function_tools(&self, state: &AgentState, tool_names: &[String]) -> Vec<crate::agent_stream::FunctionTool> {
        let all = all_tool_definitions();
        tool_names
            .iter()
            .filter_map(|tool_name| {
                if let Some(definition) = state.tool_definitions.get(tool_name) {
                    return Some(crate::agent_stream::FunctionTool::new(
                        tool_name,
                        definition
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        definition
                            .get("inputSchema")
                            .cloned()
                            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                    ));
                }
                all.iter()
                    .find(|tool| &tool.name == tool_name)
                    .map(|tool| {
                        crate::agent_stream::FunctionTool::new(
                            &tool.name,
                            &tool.description,
                            tool.parameters.clone(),
                        )
                    })
            })
            .collect()
    }
}

fn json_part(value: Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    Ok(vec![ToolOutputPart::Json(value)])
}

fn list_directory_call(
    project_root: &std::path::Path,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(path) = input.get("path").and_then(Value::as_str) else {
        return Err(ToolError::new(
            "Invalid input for list_directory: path must be a string.",
        ));
    };
    json_part(files::list_directory(project_root, path))
}

fn glob_call(
    project_root: &std::path::Path,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let pattern = input
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|pattern| !pattern.is_empty())
        .ok_or_else(|| ToolError::new("Pattern cannot be empty"))?;
    let cwd = match input.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(cwd)) => Some(cwd.as_str()),
        Some(_) => return Err(ToolError::new("Invalid cwd: must be a string.")),
    };
    let max_results = match input.get("max_results") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(result) if result >= 1 => Some(result as usize),
            _ => {
                return Err(ToolError::new(
                    "Invalid max_results: must be a positive integer.",
                ));
            }
        },
    };
    json_part(files::glob(project_root, pattern, cwd, max_results))
}

// ------------------------------------------------------------- trimmed writes

pub const READ_FILES_DESCRIPTION: &str = "Read text files and images (PNG, JPEG, GIF, WebP). Read many files in one call. A text file stops after 2,000 lines. For a big file, find the lines with code_search, then read a range of a few hundred lines.";
pub const LIST_DIRECTORY_DESCRIPTION: &str = "List the files and folders in a folder.";
pub const GLOB_DESCRIPTION: &str = "Find files by name pattern. Returns paths, newest first.";
pub const WRITE_FILE_DESCRIPTION: &str =
    "Create a file, or replace all of its content. To delete or rename a file, use the terminal.";
pub const STR_REPLACE_DESCRIPTION: &str =
    "Edit a file by replacing exact text. Put all edits to one file in one call.";
pub const APPLY_PATCH_DESCRIPTION: &str = "Change one file with a Codex-style patch.\n- create_file: path and diff, every line starts with +.\n- update_file: path and a unified diff with @@ hunks.\n- delete_file: path only.";
pub const RUN_FILE_CHANGE_HOOKS_DESCRIPTION: &str =
    "Run the project's checks (tests, lint, typecheck) that match the files you changed.";
pub const CODE_SEARCH_DESCRIPTION: &str = "Search file contents and names with ripgrep. Skips binary, hidden and gitignored files, and never searches .env files. Use a narrow pattern, e.g. \"function handleAuth\", not \"handleAuth\".\nResults have line numbers.";

const GIT_COMMIT_ATTRIBUTION_STEP: &str = "4. End the message with this footer, unless the user or an instruction file says no AI attribution:\n   🤖 Generated with Freebuff\n   Co-Authored-By: Freebuff <noreply@freebuff.com>";
const GIT_COMMIT_PLAIN_STEP: &str = "4. Add no footer, trailer or co-author line.";
const GIT_COMMIT_GUIDE_HEAD: &str = "\nGit commits (only when the user asks):\n1. Run git diff and git log, to see the changes and the message style.\n2. Stage only the files of this change.\n3. Write 1 or 2 sentences that say why.\n";
const GIT_COMMIT_GUIDE_TAIL: &str = "\n5. Use a HEREDOC for the message. Do not push unless the user asked. Do not make an empty commit. Do not use interactive flags (-i).";

pub fn build_git_commit_guide_prompt(attribution: bool) -> String {
    format!(
        "{GIT_COMMIT_GUIDE_HEAD}{}{GIT_COMMIT_GUIDE_TAIL}",
        if attribution {
            GIT_COMMIT_ATTRIBUTION_STEP
        } else {
            GIT_COMMIT_PLAIN_STEP
        }
    )
}

pub fn build_run_terminal_command_description(attribution: bool) -> String {
    let body = format!(
        "Run a bash command.\n- The user's request lets you do the normal steps for it: run scripts, install packages, build, test, start servers. Do not ask again for these.\n- Ask first before you push, deploy, publish, change production data, delete data you did not make, or change system settings.\n- If a tool refuses an action, do not try to go around it.\n- Use the file edit tools to change source files.\n- Check the exit code and the result before you say that it worked.\n{}",
        build_git_commit_guide_prompt(attribution)
    );
    body.trim().to_string()
}

/// The spawn tool definitions (`spawn_agents`, `spawn_agent_inline`).
pub fn spawn_tool_definitions() -> Vec<FunctionTool> {
    vec![
        FunctionTool::new(
            "spawn_agents",
            "Start agents to do parts of the task. They run at the same time and return their final answers. Max 6 per call. To use a tool, call it directly, not through an agent.",
            json!({
                "type": "object",
                "properties": {
                    "agents": {
                        "type": "array",
                        "maxItems": 6,
                        "items": {
                            "type": "object",
                            "properties": {
                                "agent_type": {"type": "string", "description": "An agent name, not a tool name."},
                                "name": {"type": "string", "description": "A 1-2 word name for its part of the work. The user sees it."},
                                "prompt": {"type": "string", "description": "The task for the agent."},
                                "params": {"type": "object", "description": "The agent's params. Give every required field."}
                            },
                            "required": ["agent_type"]
                        }
                    }
                },
                "required": ["agents"]
            }),
        ),
        FunctionTool::new(
            "spawn_agent_inline",
            "Spawn a single agent that runs within the current message history. \nThe spawned agent sees all previous messages and any messages it adds \nare preserved when control returns to you.\n\nYou should prefer to use the spawn_agents tool unless instructed otherwise. This tool is only for special cases.\n\nThis is useful for:\n- Delegating specific tasks while maintaining context\n- Having specialized agents process information inline\n- Managing message history (e.g., summarization)\nThe agent will run until it calls end_turn, then control returns to you. There is no tool result for this tool.\nExample:\n<spawn_agent_inline_params_example>\n{\n  \"agent_type\": \"file-picker\",\n  \"prompt\": \"Find files related to authentication\",\n  \"params\": {\n    \"paths\": [\n      \"src/auth.ts\",\n      \"src/user.ts\"\n    ]\n  }\n}\n</spawn_agent_inline_params_example>",
            json!({
                "type": "object",
                "properties": {
                    "agent_type": {"type": "string", "description": "Agent to spawn"},
                    "prompt": {"type": "string", "description": "Prompt to send to the agent"},
                    "params": {"type": "object", "description": "Parameters object for the agent (if any)"}
                },
                "required": ["agent_type"]
            }),
        ),
    ]
}

/// The local, session, web, and spawn tool definitions together.
pub fn all_tool_definitions() -> Vec<FunctionTool> {
    let mut tools = tool_definitions();
    tools.extend(spawn_tool_definitions());
    tools.extend(session::session_tool_definitions());
    tools.extend(web::web_tool_definitions());
    tools.extend(crate::client_tools::client_tool_definitions());
    tools
}

/// Like `all_tool_definitions`, with the available skills inserted into the
/// skill tool description.
pub fn all_tool_definitions_with_skills(skills: &crate::skills::SkillsMap) -> Vec<FunctionTool> {
    let mut tools = tool_definitions();
    tools.extend(spawn_tool_definitions());
    tools.extend(session::session_tool_definitions());
    tools.extend(web::web_tool_definitions_with_skills(skills));
    tools.extend(crate::client_tools::client_tool_definitions());
    tools
}

/// Build the tool list an agent sees (`getToolSet` in `tools/prompts.ts`):
/// native tools in the agent's own order, then custom definitions, then agent
/// tools. `suppress_commit_attribution` selects the no-attribution terminal
/// command description.
pub fn build_tool_set(
    tool_names: &[String],
    suppress_commit_attribution: bool,
    skills: &crate::skills::SkillsMap,
    additional: &[FunctionTool],
    agent_tools: &[FunctionTool],
) -> Vec<FunctionTool> {
    let native = all_tool_definitions_with_skills(skills);
    let mut tool_set: Vec<FunctionTool> = Vec::new();
    for name in tool_names {
        if let Some(tool) = native.iter().find(|tool| &tool.name == name) {
            let mut tool = tool.clone();
            if tool.name == "run_terminal_command" && suppress_commit_attribution {
                tool.description = build_run_terminal_command_description(false);
            }
            tool_set.push(tool);
        }
    }
    for tool in additional {
        tool_set.push(tool.clone());
    }
    for tool in agent_tools {
        tool_set.push(tool.clone());
    }
    tool_set
}

/// The local tool list.
pub fn tool_definitions() -> Vec<FunctionTool> {
    vec![
        FunctionTool::new(
            "find_files",
            FIND_FILES_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "minLength": 1,
                        "description": "A brief natural language description of the files or the name of a function or class you are looking for. It's also helpful to mention a directory or two to look within."
                    }
                },
                "required": ["prompt"]
            }),
        ),
        FunctionTool::new(
            "read_files",
            READ_FILES_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "description": "Each entry is a path, or {path, offset, limit} for a line range.",
                        "items": {
                            "anyOf": [
                                {"type": "string", "minLength": 1, "description": "Path from the project root."},
                                {
                                    "type": "object",
                                    "properties": {
                                        "path": {"type": "string", "minLength": 1, "description": "Path from the project root."},
                                        "offset": {"type": "integer", "minimum": 1, "description": "First line, from 1."},
                                        "limit": {"type": "integer", "minimum": 1, "description": "Max lines. Default 2,000."}
                                    },
                                    "required": ["path"]
                                }
                            ]
                        }
                    }
                },
                "required": ["paths"]
            }),
        ),
        FunctionTool::new(
            "list_directory",
            LIST_DIRECTORY_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path from the project root."}
                },
                "required": ["path"]
            }),
        ),
        FunctionTool::new(
            "glob",
            GLOB_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "minLength": 1, "description": "e.g. *.js or src/glob/*.ts"},
                    "cwd": {"type": "string", "description": "Directory to search, from the project root."},
                    "max_results": {"type": "integer", "minimum": 1, "description": "Max paths to return."}
                },
                "required": ["pattern"]
            }),
        ),
        FunctionTool::new(
            "code_search",
            CODE_SEARCH_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "minLength": 1, "description": "Rust regex. Escape { and }."},
                    "flags": {"type": "string", "description": "ripgrep flags, e.g. \"-i\", \"-g *.ts\", \"-g !*.test.ts\", \"-C 2\", \"-l\", \"-F\"."},
                    "cwd": {"type": "string", "description": "Directory to search, from the project root. Default: the whole project."},
                    "maxResults": {"type": "integer", "minimum": 1, "default": 15, "description": "Max results per file. Default 15. Max 250 in total."}
                },
                "required": ["pattern"]
            }),
        ),
        FunctionTool::new(
            "write_file",
            WRITE_FILE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "Path from the project root."},
                    "instructions": {"type": "string", "description": "One sentence: what the change does."},
                    "content": {"type": "string", "description": "The full file content."}
                },
                "required": ["path", "content"]
            }),
        ),
        FunctionTool::new(
            "str_replace",
            STR_REPLACE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "File to edit."},
                    "replacements": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "oldString": {"type": "string", "minLength": 1, "description": "Exact text to replace, with its whitespace."},
                                "newString": {"type": "string", "description": "New text. Empty deletes."},
                                "allowMultiple": {"type": "boolean", "default": false, "description": "Replace every match."}
                            },
                            "required": ["oldString", "newString"]
                        }
                    }
                },
                "required": ["path", "replacements"]
            }),
        ),
        FunctionTool::new(
            "apply_patch",
            APPLY_PATCH_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "operation": {
                        "anyOf": [
                            {
                                "type": "object",
                                "properties": {
                                    "type": {"const": "create_file"},
                                    "path": {"type": "string", "minLength": 1},
                                    "diff": {"type": "string", "minLength": 1}
                                },
                                "required": ["type", "path", "diff"]
                            },
                            {
                                "type": "object",
                                "properties": {
                                    "type": {"const": "update_file"},
                                    "path": {"type": "string", "minLength": 1},
                                    "diff": {"type": "string", "minLength": 1}
                                },
                                "required": ["type", "path", "diff"]
                            },
                            {
                                "type": "object",
                                "properties": {
                                    "type": {"const": "delete_file"},
                                    "path": {"type": "string", "minLength": 1}
                                },
                                "required": ["type", "path"]
                            }
                        ]
                    }
                },
                "required": ["operation"]
            }),
        ),
        FunctionTool::new(
            "run_terminal_command",
            &build_run_terminal_command_description(true),
            json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "minLength": 1, "description": "Bash command. Use bash syntax on Windows too (rm, mv, /dev/null). Never use > nul."},
                    "process_type": {"type": "string", "enum": ["SYNC", "BACKGROUND"], "default": "SYNC", "description": "SYNC waits for the output. BACKGROUND starts the command and returns at once."},
                    "cwd": {"type": "string", "description": "Directory to run in. Default: the project root."},
                    "timeout_seconds": {"type": "number", "default": 30, "description": "Seconds to wait. Default 30. Leave it out for most commands. Max 600. -1 waits with no limit. Not used for BACKGROUND."}
                },
                "required": ["command"]
            }),
        ),
        FunctionTool::new(
            "run_file_change_hooks",
            RUN_FILE_CHANGE_HOOKS_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "files": {"type": "array", "items": {"type": "string"}, "description": "The files you changed."}
                },
                "required": ["files"]
            }),
        ),
        FunctionTool::new(
            "read_url",
            READ_URL_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "url": {"type": "string", "description": "The URL to read. Must use http:// or https://."},
                    "objective": {"type": "string", "minLength": 1, "maxLength": 5000, "description": "What to find on the page. Leave out to read it in order."},
                    "live": {"type": "boolean", "description": "Get a fresh copy. Use only for recent facts."},
                    "max_chars": {"type": "integer", "minimum": 1000, "maximum": 50000, "default": 20000, "description": "Max characters. Default 20,000."}
                },
                "required": ["url"]
            }),
        ),
        FunctionTool::new(
            "read_subtree",
            &read_subtree_description(),
            json!({
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "List of paths to directories or files. Relative to the project root. If omitted, the entire project tree is used."
                    },
                    "maxTokens": {
                        "type": "integer",
                        "minimum": 1,
                        "default": 4000,
                        "description": "Maximum token budget for the subtree blob; the tree will be truncated to fit within this budget by first dropping file variables and then removing the most-nested files and directories."
                    }
                }
            }),
        ),
        FunctionTool::new(
            "lookup_agent_info",
            lookup::LOOKUP_AGENT_INFO_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "agentId": {"type": "string", "description": "Agent ID (short local or full published format)"}
                },
                "required": ["agentId"]
            }),
        ),
        FunctionTool::new(
            "propose_write_file",
            propose::PROPOSE_WRITE_FILE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "Path to the file relative to the **project root**"},
                    "instructions": {"type": "string", "description": "What the change is intended to do in only one sentence."},
                    "content": {"type": "string", "description": "Complete file content to write to the file."}
                },
                "required": ["path", "content"]
            }),
        ),
        FunctionTool::new(
            "propose_str_replace",
            propose::PROPOSE_STR_REPLACE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "The path to the file to edit."},
                    "replacements": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Array of replacements to make.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "oldString": {"type": "string", "minLength": 1, "description": "The string to replace. This must be an *exact match* of the string you want to replace, including whitespace and punctuation."},
                                "newString": {"type": "string", "description": "The string to replace the corresponding oldString with. Can be empty to delete."},
                                "allowMultiple": {"type": "boolean", "default": false, "description": "Whether to allow multiple replacements of oldString."}
                            },
                            "required": ["oldString", "newString"]
                        }
                    }
                },
                "required": ["path", "replacements"]
            }),
        ),
    ]
}

pub const FIND_FILES_DESCRIPTION: &str = "Example:\n<find_files_params_example>\n{\n  \"prompt\": \"The implementation of function foo\"\n}\n</find_files_params_example>\n\nPurpose: Better fulfill the user request by reading files which could contain information relevant to the user's request.\nUse cases:\n- If you are calling a function or creating a class and want to know how it works, use this tool to get the implementation.\n- If you need to understand a section of the codebase, read more files in that directory or subdirectories.\n- Some requests require a broad understanding of multiple parts of the codebase. Consider using find_files to gain more context before making changes.\n\nDon't use this tool if:\n- You already know the exact path of the file(s) you are looking for — in this case, use read_files.\n- You already read the files you need in context.\n- You know the name of the file you need. Instead use run_terminal_command with `find -name` (or `dir /s /b` or `Get-ChildItem -Recurse -Filter`)\n\nThis tool is not guaranteed to find the correct file. In general, prefer using read_files instead of find_files.";

pub const READ_URL_DESCRIPTION: &str = "Read the text of a web page. Use it instead of curl.";

pub fn read_subtree_description() -> String {
    let example = serde_json::to_string_pretty(&json!({
        "paths": ["src", "package.json"],
        "maxTokens": 4000
    }))
    .unwrap_or_default();
    format!(
        "Example:\n<read_subtree_params_example>\n{example}\n</read_subtree_params_example>\n\nPurpose: Read a directory subtree and return a blob containing subdirectories, file names, and parsed variable/functions names from source files. For files, return only the parsed variable names. If no paths are provided, returns the entire project tree. The output is truncated to fit within the provided token budget.\n\n- Use this tool on particular subdirectories when you need to know all the nested files and directories. E.g. for a refactoring task, or to understand a particular part of the codebase.\n- In normal use, don't set maxTokens beyond 10,000."
    )
}

// ---------------------------------------------------------------- input repair

fn coerce_to_array(value: &Value) -> Value {
    match value {
        Value::Array(_) => value.clone(),
        Value::String(text) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(text.trim())
                && parsed.is_array()
            {
                return parsed;
            }
            Value::Array(vec![value.clone()])
        }
        Value::Null => value.clone(),
        other => Value::Array(vec![other.clone()]),
    }
}

fn coerce_to_object(value: &Value) -> Value {
    match value {
        Value::String(text) => match serde_json::from_str::<Value>(text.trim()) {
            Ok(parsed @ Value::Object(_)) => parsed,
            _ => value.clone(),
        },
        other => other.clone(),
    }
}

fn normalize_replacement_aliases(value: &Value) -> Value {
    let Some(object) = value.as_object() else {
        return value.clone();
    };
    let mut replacement = object.clone();
    for (target, aliases) in [
        ("oldString", &["old", "old_str", "old_string"][..]),
        (
            "newString",
            &["new", "new_str", "new_string", "replacement"][..],
        ),
    ] {
        if replacement.contains_key(target) {
            continue;
        }
        if let Some(alias) = aliases
            .iter()
            .find(|alias| replacement.get(**alias).is_some_and(Value::is_string))
        {
            let value = replacement.get(*alias).cloned().unwrap_or(Value::Null);
            replacement.insert(target.to_string(), value);
        }
    }
    Value::Object(replacement)
}

fn repair_read_files(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    let Some(paths) = object.get("paths") else {
        return Value::Object(repaired);
    };
    let mut entries: Vec<Value> = match coerce_to_array(paths) {
        Value::Array(array) => array,
        other => vec![other],
    };
    let mut out: Vec<Value> = Vec::new();
    for entry in entries.drain(..) {
        let previous_is_path = out.last().is_some_and(Value::is_string);
        if let Value::Object(window) = &entry
            && !window.contains_key("path")
            && previous_is_path
        {
            let previous = out.pop().unwrap_or(Value::Null);
            let path = previous.as_str().unwrap_or("").to_string();
            let mut joined = Map::new();
            joined.insert("path".to_string(), Value::String(path));
            for (key, value) in window {
                joined.insert(key.clone(), value.clone());
            }
            out.push(Value::Object(joined));
        } else {
            out.push(entry);
        }
    }
    let out: Vec<Value> = out
        .into_iter()
        .map(|entry| {
            let Value::Object(mut window) = entry else {
                return entry;
            };
            if window.get("offset").and_then(Value::as_i64) == Some(0) {
                window.remove("offset");
            }
            if window.get("limit").and_then(Value::as_i64) == Some(0) {
                window.remove("limit");
            }
            Value::Object(window)
        })
        .collect();
    repaired.insert("paths".to_string(), Value::Array(out));
    Value::Object(repaired)
}

fn repair_code_search(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if repaired.get("flags").is_some_and(Value::is_number) {
        repaired.remove("flags");
    }
    Value::Object(repaired)
}

fn repair_write_file(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if !repaired.contains_key("content") {
        let alias = repaired
            .get("contents")
            .or_else(|| repaired.get("_content"))
            .filter(|value| value.is_string())
            .cloned();
        if let Some(alias) = alias {
            repaired.insert("content".to_string(), alias);
        }
    }
    Value::Object(repaired)
}

fn repair_str_replace(input: &Value) -> Value {
    if input.as_object().is_none() {
        return input.clone();
    }
    let mut edit = normalize_replacement_aliases(input);
    let Some(edit_object) = edit.as_object_mut() else {
        return input.clone();
    };
    if !edit_object.contains_key("replacements") {
        let alias = edit_object
            .get("replacement")
            .or_else(|| edit_object.get("replaces"))
            .cloned();
        let replacement_array = match alias {
            Some(Value::Array(_)) => alias,
            Some(Value::String(text)) => serde_json::from_str::<Value>(text.trim())
                .ok()
                .filter(Value::is_array),
            _ => None,
        };
        if let Some(replacements) = replacement_array {
            edit_object.remove("replacement");
            edit_object.remove("replaces");
            edit_object.insert("replacements".to_string(), replacements);
        }
    }
    if !edit_object.contains_key("replacements")
        && edit_object.get("oldString").is_some_and(Value::is_string)
    {
        let old_string = edit_object
            .get("oldString")
            .cloned()
            .unwrap_or(Value::Null);
        let new_string = edit_object
            .get("newString")
            .cloned()
            .unwrap_or(Value::String(String::new()));
        let allow_multiple = edit_object
            .get("allowMultiple")
            .cloned()
            .unwrap_or(Value::Bool(false));
        edit_object.remove("oldString");
        edit_object.remove("newString");
        edit_object.remove("allowMultiple");
        edit_object.insert(
            "replacements".to_string(),
            Value::Array(vec![json!({
                "oldString": old_string,
                "newString": new_string,
                "allowMultiple": allow_multiple,
            })]),
        );
    }
    if let Some(replacements) = edit_object.get("replacements").cloned() {
        let coerced = coerce_to_array(&replacements);
        if let Value::Array(items) = coerced {
            let items = items
                .into_iter()
                .map(|item| normalize_replacement_aliases(&item))
                .collect();
            edit_object.insert("replacements".to_string(), Value::Array(items));
        }
    }
    edit
}

fn repair_run_terminal_command(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if !repaired.contains_key("command")
        && let Some(Value::String(cmd)) = repaired.get("cmd").cloned()
    {
        repaired.insert("command".to_string(), Value::String(cmd));
    }
    if let Some(Value::String(raw_type)) = repaired.get("process_type").cloned() {
        let first = raw_type.split_whitespace().next().unwrap_or("").to_uppercase();
        let normalized = match first.as_str() {
            "SYN" | "SYNCHRONOUS" | "BLOCKING" => "SYNC",
            other => other,
        };
        repaired.insert(
            "process_type".to_string(),
            Value::String(normalized.to_string()),
        );
    }
    Value::Object(repaired)
}

fn repair_write_todos(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(todos) = repaired.get("todos").cloned() {
        repaired.insert("todos".to_string(), coerce_to_array(&todos));
    }
    Value::Object(repaired)
}

fn repair_ask_user(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    let Some(questions) = repaired.get("questions").cloned() else {
        return Value::Object(repaired);
    };
    let questions = match coerce_to_array(&questions) {
        Value::Array(items) => items,
        other => vec![other],
    };
    let questions: Vec<Value> = questions
        .into_iter()
        .map(|question| {
            let Value::Object(mut object) = question else {
                return question;
            };
            if let Some(options) = object.get("options").cloned() {
                object.insert("options".to_string(), coerce_to_array(&options));
            }
            Value::Object(object)
        })
        .collect();
    repaired.insert("questions".to_string(), Value::Array(questions));
    Value::Object(repaired)
}

fn repair_suggest_followups(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(followups) = repaired.get("followups").cloned() {
        repaired.insert("followups".to_string(), coerce_to_array(&followups));
    }
    Value::Object(repaired)
}

fn repair_render_ui(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(widget) = repaired.get("widget").cloned() {
        repaired.insert("widget".to_string(), coerce_to_object(&widget));
    }
    Value::Object(repaired)
}

fn repair_web_search(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(Value::Array(queries)) = repaired.get("additional_queries").cloned() {
        repaired.insert(
            "additional_queries".to_string(),
            Value::Array(queries.into_iter().take(2).collect()),
        );
    }
    Value::Object(repaired)
}

/// An out-of-range `max_chars` is clamped rather than refused.
fn repair_read_url(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(Value::Number(number)) = repaired.get("max_chars")
        && let Some(value) = number.as_f64()
    {
        let clamped = value.clamp(1_000.0, 50_000.0);
        repaired.insert("max_chars".to_string(), json!(clamped));
    }
    Value::Object(repaired)
}

fn repair_apply_patch(input: &Value) -> Value {
    let Some(object) = input.as_object() else {
        return input.clone();
    };
    let mut repaired = object.clone();
    if let Some(operation) = repaired.get("operation").cloned() {
        repaired.insert("operation".to_string(), coerce_to_object(&operation));
    }
    Value::Object(repaired)
}

/// Apply the model-mistake repairs each tool's schema performs before
/// validation, matching `common/src/tools/params/tool/*`.
pub fn repair_input(name: &str, input: &Value) -> Value {
    match name {
        "read_files" => repair_read_files(input),
        "code_search" => repair_code_search(input),
        "write_file" => repair_write_file(input),
        "str_replace" => repair_str_replace(input),
        "run_terminal_command" => repair_run_terminal_command(input),
        "apply_patch" => repair_apply_patch(input),
        "write_todos" => repair_write_todos(input),
        "ask_user" => repair_ask_user(input),
        "suggest_followups" => repair_suggest_followups(input),
        "render_ui" => repair_render_ui(input),
        "web_search" => repair_web_search(input),
        "propose_str_replace" => repair_str_replace(input),
        "read_url" => repair_read_url(input),
        _ => input.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_cover_the_local_tools_with_schemas() {
        let tools = tool_definitions();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        for expected in [
            "read_files",
            "list_directory",
            "glob",
            "code_search",
            "write_file",
            "str_replace",
            "apply_patch",
            "run_terminal_command",
            "run_file_change_hooks",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }
        let read = tools.iter().find(|tool| tool.name == "read_files").unwrap();
        assert_eq!(read.parameters["required"][0], "paths");
        let terminal = tools
            .iter()
            .find(|tool| tool.name == "run_terminal_command")
            .unwrap();
        assert!(terminal.description.contains("Git commits (only when the user asks)"));
        assert!(terminal.description.contains("Co-Authored-By: Freebuff <noreply@freebuff.com>"));
        let plain = build_run_terminal_command_description(false);
        assert!(!plain.contains("Co-Authored-By"));
        assert!(plain.contains("Add no footer, trailer or co-author line."));
    }

    #[test]
    fn read_files_repair_coerces_paths_and_joins_windows() {
        let repaired = repair_input(
            "read_files",
            &json!({"paths": "a.rs", "bad": true}),
        );
        assert_eq!(repaired["paths"], json!(["a.rs"]));
        let repaired = repair_input(
            "read_files",
            &json!({"paths": ["a.rs", {"offset": 10, "limit": 5}, {"path": "b.rs", "offset": 0}]}),
        );
        assert_eq!(repaired["paths"][0]["path"], "a.rs");
        assert_eq!(repaired["paths"][0]["offset"], 10);
        assert_eq!(repaired["paths"][1]["path"], "b.rs");
        assert!(repaired["paths"][1].get("offset").is_none());
    }

    #[test]
    fn str_replace_repair_lifts_single_edit_and_aliases() {
        let repaired = repair_input(
            "str_replace",
            &json!({"path": "a.rs", "old_string": "x", "new": "y"}),
        );
        assert_eq!(repaired["replacements"][0]["oldString"], "x");
        assert_eq!(repaired["replacements"][0]["newString"], "y");
        let repaired = repair_input(
            "str_replace",
            &json!({"path": "a.rs", "replacement": "[{\"old\": \"a\", \"replacement\": \"b\"}]"}),
        );
        assert_eq!(repaired["replacements"][0]["oldString"], "a");
        assert_eq!(repaired["replacements"][0]["newString"], "b");
        let repaired = repair_input(
            "str_replace",
            &json!({"path": "a.rs", "replacements": {"old": "a", "new": "b"}}),
        );
        assert!(repaired["replacements"].is_array());
        assert_eq!(repaired["replacements"][0]["new"], "b");
    }

    #[test]
    fn other_repairs_fix_common_slips() {
        let repaired = repair_input("write_file", &json!({"path": "a", "contents": "hi"}));
        assert_eq!(repaired["content"], "hi");
        let repaired = repair_input("code_search", &json!({"pattern": "x", "flags": 3}));
        assert!(repaired.get("flags").is_none());
        let repaired = repair_input(
            "run_terminal_command",
            &json!({"cmd": "ls", "process_type": "background\n"}),
        );
        assert_eq!(repaired["command"], "ls");
        assert_eq!(repaired["process_type"], "BACKGROUND");
        let repaired = repair_input(
            "run_terminal_command",
            &json!({"command": "ls", "process_type": "synchronous"}),
        );
        assert_eq!(repaired["process_type"], "SYNC");
        let repaired = repair_input(
            "apply_patch",
            &json!({"operation": "{\"type\": \"delete_file\", \"path\": \"a\"}"}),
        );
        assert_eq!(repaired["operation"]["type"], "delete_file");
    }

    #[test]
    fn execute_dispatches_and_wraps_errors() {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-tools-dispatch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let executor = ToolExecutor::new(&dir);
        let parts = executor.execute("read_files", &json!({"paths": "missing.txt"}));
        let ToolOutputPart::Json(value) = &parts[0] else { panic!() };
        assert_eq!(value[0]["content"], "[FILE_DOES_NOT_EXIST]");
        let parts = executor.execute("nope", &json!({}));
        let ToolOutputPart::Json(value) = &parts[0] else { panic!() };
        assert!(value["errorMessage"].as_str().unwrap().contains("Unknown tool: nope"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
