//! Real async model runner for the agent step loop. Builds the
//! chat-completions request from an `AgentStreamRequest` and opens a live
//! `AsyncHttpClient` stream for `process_stream`.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::agent_stream::{AgentStreamConfig, build_chat_request};
use crate::async_http::{AsyncHttpClient, AsyncCancel};
use crate::process_stream::ModelStreamSource;
use crate::prompt_agent_stream::AgentStreamRequest;
use crate::run_agent_step::StepModel;
use crate::stream_chunk::{StreamChunk, StreamRecoverySource};

/// One reusable model runner. `AsyncHttpClient` is cloned per step; the
/// provider conversation is rebuilt from each `AgentStreamRequest`.
pub struct ReqwestStepModel {
    client: AsyncHttpClient,
    base_url: String,
    cancel: Option<AsyncCancel>,
    extra_metadata: BTreeMap<String, Value>,
}

impl ReqwestStepModel {
    pub fn new(client: AsyncHttpClient, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            cancel: None,
            extra_metadata: BTreeMap::new(),
        }
    }

    /// Add session metadata to every request (trace id, git identity, repo
    /// snapshot). Request metadata overrides these keys.
    pub fn with_extra_metadata(mut self, metadata: BTreeMap<String, Value>) -> Self {
        self.extra_metadata = metadata;
        self
    }

    pub fn with_cancel(mut self, cancel: AsyncCancel) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Convert the template-expanded request into the shared provider config.
    pub fn stream_config(&self, request: &AgentStreamRequest) -> AgentStreamConfig {
        let mut config = AgentStreamConfig::new(self.base_url.clone(), request.api_key.clone());
        config.model = request.model.clone();
        config.run_id = request.run_id.clone();
        config.client_id = request.client_session_id.clone();
        config.cost_mode = request.cost_mode.clone();
        config.acting_user_id = request.user_id.clone();
        for (key, value) in &self.extra_metadata {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            config.extra_metadata.insert(key.clone(), text);
        }
        if let Some(metadata) = &request.extra_codebuff_metadata {
            for (key, value) in metadata {
                let text = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                config.extra_metadata.insert(key.clone(), text);
            }
        }
        config
    }
}

struct ErrorSource {
    error: Option<String>,
}

#[async_trait(?Send)]
impl ModelStreamSource for ErrorSource {
    async fn next_chunk(&mut self) -> Option<StreamChunk> {
        self.error.take().map(|message| StreamChunk::Error {
            message,
            source: Some(StreamRecoverySource::ProviderError),
            detail: None,
        })
    }

    fn finish_reason(&self) -> Option<String> {
        Some("error".to_string())
    }
}

#[async_trait(?Send)]
impl StepModel for ReqwestStepModel {
    async fn stream(&mut self, request: AgentStreamRequest) -> Box<dyn ModelStreamSource> {
        let config = self.stream_config(&request);
        let mut body = build_chat_request(&config, &request.messages, &request.tools);
        if let Some(object) = body.as_object_mut() {
            if let Some(max_tokens) = request.max_output_tokens {
                object.insert("max_tokens".to_string(), json!(max_tokens));
            }
            if let Some(tool_choice) = &request.tool_choice {
                object.insert("tool_choice".to_string(), json!(tool_choice));
            }
            if let Some(correlation) = &request.cache_debug_correlation
                && let Some(metadata) = object
                    .get_mut("codebuff_metadata")
                    .and_then(Value::as_object_mut)
            {
                metadata.insert("cache_debug_correlation".to_string(), json!(correlation));
            }
            if let Some(agent_provider) = &request.agent_provider_options {
                object.insert("provider".to_string(), agent_provider.clone());
            }
            for (key, value) in &request.provider_options {
                object.insert(key.clone(), value.clone());
            }
        }
        match self
            .client
            .open_agent_stream(&config, &body, self.cancel.clone())
            .await
        {
            Ok(source) => source,
            Err(error) => Box::new(ErrorSource {
                error: Some(error.to_string()),
            }),
        }
    }
}

/// Placeholder metadata helper used when constructing a runner from env.
pub fn default_extra_metadata() -> BTreeMap<String, String> {
    BTreeMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_stream::{FunctionTool, DEFAULT_FREEBUFF_MODEL_ID};
    use crate::async_http::AsyncHttpConfig;
    use crate::prompt_agent_stream::AgentStreamRequest;
    use serde_json::Map;

    fn request() -> AgentStreamRequest {
        let mut metadata = Map::new();
        metadata.insert("custom".to_string(), json!("x"));
        metadata.insert("number".to_string(), json!(3));
        AgentStreamRequest {
            agent_id: Some("base".to_string()),
            api_key: "tok".to_string(),
            client_session_id: "session".to_string(),
            cost_mode: Some("normal".to_string()),
            extra_codebuff_metadata: Some(metadata),
            fingerprint_id: "fp".to_string(),
            include_cache_control: None,
            local_agent_templates: Default::default(),
            max_output_tokens: Some(100),
            max_retries: 0,
            messages: vec![json!({"role": "user", "content": "hi"})],
            model: DEFAULT_FREEBUFF_MODEL_ID.to_string(),
            provider_options: Map::new(),
            agent_provider_options: None,
            run_id: "run".to_string(),
            spawnable_agents: Vec::new(),
            tool_choice: Some("auto".to_string()),
            tools: vec![FunctionTool::new("read_files", "Read", json!({"type": "object"}))],
            user_id: Some("user".to_string()),
            user_input_id: "input".to_string(),
            cache_debug_correlation: Some("corr".to_string()),
        }
    }

    #[test]
    fn stream_config_carries_identity_and_metadata() {
        let client = AsyncHttpClient::new(AsyncHttpConfig::default()).unwrap();
        let model = ReqwestStepModel::new(client, "https://example.test");
        let config = model.stream_config(&request());
        assert_eq!(config.chat_completions_url(), "https://example.test/api/v1/chat/completions");
        assert_eq!(config.token, "tok");
        assert_eq!(config.model, DEFAULT_FREEBUFF_MODEL_ID);
        assert_eq!(config.run_id, "run");
        assert_eq!(config.client_id, "session");
        assert_eq!(config.cost_mode.as_deref(), Some("normal"));
        assert_eq!(config.acting_user_id.as_deref(), Some("user"));
        assert_eq!(config.extra_metadata.get("custom").map(String::as_str), Some("x"));
        assert_eq!(config.extra_metadata.get("number").map(String::as_str), Some("3"));
    }

    #[test]
    fn model_session_metadata_reaches_config_and_request_wins() {
        let client = AsyncHttpClient::new(AsyncHttpConfig::default()).unwrap();
        let model = ReqwestStepModel::new(client, "https://example.test").with_extra_metadata(
            BTreeMap::from([
                ("trace_session_id".to_string(), json!("trace-1")),
                ("custom".to_string(), json!("session")),
            ]),
        );
        let config = model.stream_config(&request());
        assert_eq!(
            config.extra_metadata.get("trace_session_id").map(String::as_str),
            Some("trace-1")
        );
        assert_eq!(config.extra_metadata.get("custom").map(String::as_str), Some("x"));
    }
}
