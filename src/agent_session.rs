//! Main agent session host: loads the agent template and project file context,
//! then runs each user prompt through `call_main_prompt` with the real async
//! model runner and terminal client tools.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::AgentState;
use crate::agent_stream::AgentStreamConfig;
use crate::async_http::{AsyncHttpClient, AsyncHttpConfig};
use crate::client_tools::TerminalClientToolHandler;
use crate::file_context::{ProjectFileContext, build_project_file_context, to_repo_snapshot};
use crate::find_files::FindFilesMetadata;
use crate::find_files_runtime::{LocalRequestFilesClient, ReqwestFindFilesLlm};
use crate::free_agents::skip_symbol_index_for_agent;
use crate::git_identity::{GitIdentity, get_git_identity};
use crate::main_prompt::{
    CallMainPromptRequest, MainPromptSessionState, call_main_prompt,
};
use crate::main_prompt_runner::LoopMainPromptRunner;
use crate::mcp_client::load_mcp_runtime;
use crate::reqwest_model::ReqwestStepModel;
use crate::skills::{SkillsMap, load_skills, skill_to_context_value};
use crate::tools::ToolExecutor;
use crate::tools::web::WebToolContext;
use crate::tools::web_api::WebApiEnv;

pub const DEFAULT_AGENT_BASE_URL: &str = "https://codebuff.com";
pub const DEFAULT_MAIN_AGENT_ID: &str = "base3-free-deepseek-flash";

/// Everything one session needs from the CLI host.
#[derive(Debug, Clone)]
pub struct AgentSessionConfig {
    pub base_url: String,
    pub api_key: String,
    pub cwd: PathBuf,
    pub agent_id: Option<String>,
    pub cost_mode: Option<String>,
    pub client_session_id: String,
    pub fingerprint_id: String,
    pub user_id: Option<String>,
}

impl AgentSessionConfig {
    pub fn new(api_key: impl Into<String>, cwd: PathBuf, fingerprint_id: impl Into<String>) -> Self {
        Self {
            base_url: DEFAULT_AGENT_BASE_URL.to_string(),
            api_key: api_key.into(),
            cwd,
            agent_id: None,
            cost_mode: None,
            client_session_id: Uuid::new_v4().to_string(),
            fingerprint_id: fingerprint_id.into(),
            user_id: None,
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_agent_id(mut self, agent_id: Option<String>) -> Self {
        self.agent_id = agent_id;
        self
    }

    pub fn with_cost_mode(mut self, cost_mode: Option<String>) -> Self {
        self.cost_mode = cost_mode;
        self
    }

    pub fn with_user_id(mut self, user_id: Option<String>) -> Self {
        self.user_id = user_id;
        self
    }
}

#[derive(Debug)]
pub struct AgentSessionError(pub String);

impl std::fmt::Display for AgentSessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for AgentSessionError {}

impl From<String> for AgentSessionError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// The result of one prompt turn. `actions` holds the host actions sent by
/// `call_main_prompt` (response chunks and the prompt response).
#[derive(Debug, Clone)]
pub struct AgentTurnResult {
    pub output: Value,
    pub actions: Vec<Value>,
}

pub struct AgentSession {
    config: AgentSessionConfig,
    agent_type: String,
    session_state: MainPromptSessionState,
    skills: SkillsMap,
    trace_session_id: String,
    git_identity: Option<GitIdentity>,
    mcp_servers: Value,
    tool_names: Vec<String>,
}

impl AgentSession {
    pub async fn new(config: AgentSessionConfig) -> Result<Self, AgentSessionError> {
        let agent_type = config
            .agent_id
            .clone()
            .unwrap_or_else(crate::bundled_agents::default_agent_id);
        let local_templates =
            crate::bundled_agents::local_agent_templates_with_mcp(&config.cwd).await;
        let registry = AgentTemplateRegistry::new(
            Box::new(|key| std::env::var(key).ok()),
            Some(config.api_key.clone()),
            Some(config.base_url.clone()),
            None,
        )
        .with_local_templates(local_templates);
        let template = registry
            .get_agent_template(&agent_type)
            .await
            .map_err(|error| AgentSessionError(error.to_string()))?
            .ok_or_else(|| {
                AgentSessionError(format!("Agent template not found for type: {agent_type}"))
            })?;
        let mut raw = template.raw.clone();
        raw["id"] = Value::String(agent_type.clone());

        let skip_symbol_index = skip_symbol_index_for_agent(&agent_type);
        let (mut file_context, git_identity) = tokio::join!(
            build_project_file_context(&config.cwd, skip_symbol_index),
            get_git_identity(&config.cwd),
        );
        let skills = load_skills(&config.cwd, None, true);
        file_context.include_home_skills = true;
        file_context.skills = skills
            .iter()
            .map(|(name, skill)| (name.clone(), skill_to_context_value(skill)))
            .collect();
        let mcp_servers = raw.get("mcpServers").cloned().unwrap_or_else(|| json!({}));
        file_context
            .agent_templates
            .insert(format!("{agent_type}.json"), raw);
        let tool_names = template.tool_names();
        let mut state = AgentState::new(Uuid::new_v4().to_string());
        state.agent_type = Some(agent_type.clone());
        state.run_id = Some(Uuid::new_v4().to_string());

        Ok(Self {
            config,
            agent_type,
            session_state: MainPromptSessionState {
                file_context,
                main_agent_state: state,
            },
            skills,
            trace_session_id: Uuid::new_v4().to_string(),
            git_identity,
            mcp_servers,
            tool_names,
        })
    }

    pub fn file_context(&self) -> &ProjectFileContext {
        &self.session_state.file_context
    }

    pub fn agent_state(&self) -> &AgentState {
        &self.session_state.main_agent_state
    }

    pub fn agent_type(&self) -> &str {
        &self.agent_type
    }

    pub async fn prompt(&mut self, prompt: &str) -> Result<AgentTurnResult, AgentSessionError> {
        self.prompt_with_callback(prompt, &mut |_| {}).await
    }

    /// Run one prompt and hand every host action to `on_action` as it is sent.
    pub async fn prompt_with_callback(
        &mut self,
        prompt: &str,
        on_action: &mut dyn FnMut(&Value),
    ) -> Result<AgentTurnResult, AgentSessionError> {
        let config = &self.config;
        let http = AsyncHttpClient::new(AsyncHttpConfig {
            compress_request_bodies: true,
            idle_timeout: Some(Duration::from_secs(120)),
            connect_timeout: Some(Duration::from_secs(30)),
        })
        .map_err(|error| AgentSessionError(error.to_string()))?;
        let find_files_http = http.clone();
        let mut session_metadata = BTreeMap::new();
        session_metadata.insert(
            "trace_session_id".to_string(),
            Value::String(self.trace_session_id.clone()),
        );
        if let Some(snapshot) = to_repo_snapshot(&self.session_state.file_context.git_changes) {
            session_metadata.insert(
                "repo_snapshot".to_string(),
                Value::String(snapshot.to_string()),
            );
        }
        if let Some(identity) = &self.git_identity {
            session_metadata.insert(
                "git_identity".to_string(),
                Value::String(identity.to_json().to_string()),
            );
        }
        let model = ReqwestStepModel::new(http, config.base_url.clone())
            .with_extra_metadata(session_metadata);

        let file_context = self.session_state.file_context.clone();
        let local_templates =
            crate::bundled_agents::local_agent_templates_with_mcp(&config.cwd).await;
        let registry = AgentTemplateRegistry::new(
            Box::new(|key| std::env::var(key).ok()),
            Some(config.api_key.clone()),
            Some(config.base_url.clone()),
            None,
        )
        .with_local_templates(local_templates);
        let run_id = self
            .session_state
            .main_agent_state
            .run_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let executor = ToolExecutor::new(&config.cwd)
            .with_file_context(file_context.file_tree_context())
            .with_run_id(run_id)
            .with_agent_registry(registry)
            .with_root_only_spawning(crate::free_agents::is_freebuff_root_agent(&self.agent_type))
            .with_windowed_file_reads(true)
            .with_client_tool_handler(Box::new(TerminalClientToolHandler::new()));

        let web_api = WebApiEnv::from_process_env(
            Some(config.base_url.clone()),
            Some(config.api_key.clone()),
        );
        let agent_step_id = Uuid::new_v4().to_string();
        let web = WebToolContext {
            web_api,
            agent_id: self.agent_type.clone(),
            agent_step_id: agent_step_id.clone(),
            client_session_id: config.client_session_id.clone(),
            fingerprint_id: config.fingerprint_id.clone(),
            user_input_id: Uuid::new_v4().to_string(),
            repo_id: None,
            repo_url: None,
            run_metadata: BTreeMap::new(),
            project_root: config.cwd.clone(),
            include_home_skills: true,
            skills: self.skills.clone(),
        };
        let find_metadata = FindFilesMetadata {
            agent_step_id,
            client_session_id: config.client_session_id.clone(),
            fingerprint_id: config.fingerprint_id.clone(),
            user_input_id: web.user_input_id.clone(),
            user_id: config.user_id.clone(),
            repo_id: None,
        };
        let llm = ReqwestFindFilesLlm::new(
            find_files_http,
            config.base_url.clone(),
            config.api_key.clone(),
            config.client_session_id.clone(),
            config.fingerprint_id.clone(),
            config.cost_mode.clone(),
            config.user_id.clone(),
        );
        let files_client = LocalRequestFilesClient::new(
            config.cwd.clone(),
            true,
            Some(file_context.token_callers.clone()),
        );
        let mcp_runtime = load_mcp_runtime(&self.mcp_servers, &self.tool_names).await;
        let mcp_tool_definitions = mcp_runtime.definitions.clone();
        let executor = executor
            .with_mcp_runtime(mcp_runtime)
            .with_find_files_runtime(
            file_context.clone(),
            find_metadata,
            Box::new(llm),
            Box::new(files_client),
        );

        let prompt_id = Uuid::new_v4().to_string();
        let session_state = std::mem::take(&mut self.session_state);
        let mut actions = Vec::new();
        let result = {
            let mut send = |action: Value| {
                on_action(&action);
                actions.push(action);
            };
            let mut runner = LoopMainPromptRunner {
                api_key: &config.api_key,
                client_session_id: &config.client_session_id,
                fingerprint_id: &config.fingerprint_id,
                user_id: config.user_id.as_deref(),
                model_runner: Box::new(model),
                executor: &executor,
                web: &web,
                root_only_spawning: crate::free_agents::is_freebuff_root_agent(&self.agent_type),
                context_budget: None,
                steering: None,
                programmatic: None,
                compaction_hook: None,
                ledger: None,
                is_aborted: Box::new(|| false),
                deadline_at_ms: None,
                mcp_tool_definitions,
                project_profile_hooks: (false, false),
            };
            call_main_prompt(CallMainPromptRequest {
                prompt_id,
                agent_id: Some(&self.agent_type),
                cost_mode: config.cost_mode.as_deref(),
                prompt: prompt.to_string(),
                content: None,
                prompt_params: None,
                fingerprint_id: Some(config.fingerprint_id.clone()),
                session_state,
                tool_results: Vec::new(),
                send_action: &mut send,
                runner: &mut runner,
            })
            .await
        };
        self.session_state = result.session_state;
        Ok(AgentTurnResult {
            output: result.output,
            actions,
        })
    }
}

/// Build the provider base URL and token for the current process.
pub fn resolve_credentials(
    stored_token: Option<String>,
    get_env: impl Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    let token = get_env("CODEBUFF_API_KEY")
        .filter(|value| !value.trim().is_empty())
        .or(stored_token)
        .filter(|value| !value.is_empty())?;
    let base_url = get_env("NEXT_PUBLIC_CODEBUFF_APP_URL")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_AGENT_BASE_URL.to_string());
    Some((base_url, token))
}

/// Build the effective stream config for a session (for cache/debug hosts).
pub fn session_stream_config(
    base_url: &str,
    api_key: &str,
    model: &str,
    cost_mode: Option<&str>,
) -> AgentStreamConfig {
    let mut config = AgentStreamConfig::new(base_url, api_key);
    config.model = model.to_string();
    config.cost_mode = cost_mode.map(str::to_string);
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_prefer_env_token_then_stored_token() {
        let env = |key: &str| match key {
            "CODEBUFF_API_KEY" => Some("env-key".to_string()),
            "NEXT_PUBLIC_CODEBUFF_APP_URL" => Some("https://example.test".to_string()),
            _ => None,
        };
        assert_eq!(
            resolve_credentials(Some("stored".to_string()), env),
            Some(("https://example.test".to_string(), "env-key".to_string()))
        );
        let no_env = |_: &str| None;
        assert_eq!(
            resolve_credentials(Some("stored".to_string()), no_env),
            Some((DEFAULT_AGENT_BASE_URL.to_string(), "stored".to_string()))
        );
        assert_eq!(resolve_credentials(None, no_env), None);
    }
}
