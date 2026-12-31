//! Runtime wiring for `find_files`: an async chat-completions client for the
//! file-picker prompts and a local file reader for the client callback.

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_stream::{AgentStreamConfig, build_chat_request};
use crate::async_http::AsyncHttpClient;
use crate::find_files::{
    FindFilesLlm, FindFilesPromptError, FindFilesPromptRequest, RequestFilesClient,
};
use crate::tools::files::{FileReadWindow, read_files_with_token_callers};
use crate::tools::ToolOutputPart;

pub const GEMINI_FLASH_MODEL_ID: &str = "google/gemini-2.5-flash";
pub const CLAUDE_SONNET_4_6_MODEL_ID: &str = "anthropic/claude-sonnet-4.6";
pub const CLAUDE_HAIKU_4_5_MODEL_ID: &str = "anthropic/claude-haiku-4.5";

fn resolve_model_id(model: &str) -> &str {
    match model {
        "openrouter_gemini2_5_flash" => GEMINI_FLASH_MODEL_ID,
        "ft_filepicker_010" => "3808739064941641728",
        "ft_filepicker_010_epoch_2" => "6231675664466968576",
        "claude-sonnet-4-6" => CLAUDE_SONNET_4_6_MODEL_ID,
        "claude-haiku-4-5" => CLAUDE_HAIKU_4_5_MODEL_ID,
        "openrouter_gemini2_5_flash_thinking" => "google/gemini-2.5-flash-thinking",
        other => other,
    }
}

pub struct ReqwestFindFilesLlm {
    client: AsyncHttpClient,
    base_url: String,
    api_key: String,
    client_session_id: String,
    fingerprint_id: String,
    cost_mode: Option<String>,
    user_id: Option<String>,
}

impl ReqwestFindFilesLlm {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: AsyncHttpClient,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        client_session_id: impl Into<String>,
        fingerprint_id: impl Into<String>,
        cost_mode: Option<String>,
        user_id: Option<String>,
    ) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            api_key: api_key.into(),
            client_session_id: client_session_id.into(),
            fingerprint_id: fingerprint_id.into(),
            cost_mode,
            user_id,
        }
    }

    async fn complete(
        &self,
        model: &str,
        request: &FindFilesPromptRequest,
    ) -> Result<String, FindFilesPromptError> {
        let mut config = AgentStreamConfig::new(self.base_url.clone(), self.api_key.clone());
        config.model = resolve_model_id(model).to_string();
        config.run_id = Uuid::new_v4().to_string();
        config.client_id = if request.client_session_id.is_empty() {
            self.client_session_id.clone()
        } else {
            request.client_session_id.clone()
        };
        config.cost_mode = self.cost_mode.clone();
        config.acting_user_id = request
            .user_id
            .clone()
            .or_else(|| self.user_id.clone());
        let fingerprint_id = if request.fingerprint_id.is_empty() {
            self.fingerprint_id.clone()
        } else {
            request.fingerprint_id.clone()
        };
        config
            .extra_metadata
            .insert("fingerprint_id".to_string(), fingerprint_id);
        config
            .extra_metadata
            .insert("user_input_id".to_string(), request.user_input_id.clone());
        let body = build_chat_request(&config, &request.messages, &[]);
        let mut on_event = |_event| {};
        let turn = self
            .client
            .stream_agent_body(&config, &body, None, &mut on_event)
            .await
            .map_err(|error| FindFilesPromptError::new(error.to_string()))?;
        Ok(turn.text)
    }
}

#[async_trait(?Send)]
impl FindFilesLlm for ReqwestFindFilesLlm {
    async fn prompt_flash(
        &mut self,
        request: FindFilesPromptRequest,
    ) -> Result<String, FindFilesPromptError> {
        if let Some(finetuned) = request.use_finetuned_model.clone() {
            match self.complete(&finetuned, &request).await {
                Ok(text) => return Ok(text),
                Err(error) => {
                    // Fall through to the base Gemini model, like
                    // `promptFlashWithFallbacks`.
                    let _ = error;
                }
            }
        }
        match self.complete(&request.model, &request).await {
            Ok(text) => Ok(text),
            Err(_) => {
                self.complete(CLAUDE_HAIKU_4_5_MODEL_ID, &request).await
            }
        }
    }

    async fn prompt_ai_sdk(
        &mut self,
        request: FindFilesPromptRequest,
    ) -> Result<String, FindFilesPromptError> {
        self.complete(&request.model, &request).await
    }
}

/// Local implementation of the client `requestFiles` callback.
pub struct LocalRequestFilesClient {
    pub cwd: PathBuf,
    pub windowed: bool,
    pub token_callers: Option<BTreeMap<String, BTreeMap<String, Vec<String>>>>,
}

impl LocalRequestFilesClient {
    pub fn new(
        cwd: impl Into<PathBuf>,
        windowed: bool,
        token_callers: Option<BTreeMap<String, BTreeMap<String, Vec<String>>>>,
    ) -> Self {
        Self {
            cwd: cwd.into(),
            windowed,
            token_callers,
        }
    }
}

#[async_trait(?Send)]
impl RequestFilesClient for LocalRequestFilesClient {
    async fn request_files(
        &mut self,
        file_paths: Vec<String>,
        file_windows: Option<&BTreeMap<String, Vec<FileReadWindow>>>,
    ) -> Result<BTreeMap<String, Option<String>>, String> {
        let mut entries = Vec::new();
        for path in &file_paths {
            if let Some(windows) = file_windows.and_then(|map| map.get(path)) {
                if windows.is_empty() {
                    entries.push(json!({ "path": path }));
                    continue;
                }
                for window in windows {
                    let mut entry = serde_json::Map::new();
                    entry.insert("path".to_string(), Value::String(path.clone()));
                    if let Some(offset) = window.offset {
                        entry.insert("offset".to_string(), json!(offset));
                    }
                    if let Some(limit) = window.limit {
                        entry.insert("limit".to_string(), json!(limit));
                    }
                    entries.push(Value::Object(entry));
                }
            } else {
                entries.push(json!({ "path": path }));
            }
        }
        let input = json!({ "paths": entries });
        let parts = read_files_with_token_callers(
            &self.cwd,
            &input,
            self.windowed,
            self.token_callers.as_ref(),
        )
        .map_err(|error| error.message)?;
        let mut result: BTreeMap<String, Option<String>> = file_paths
            .iter()
            .map(|path| (path.clone(), None))
            .collect();
        if let Some(ToolOutputPart::Json(Value::Array(entries))) = parts.first() {
            for entry in entries {
                let Some(path) = entry.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let Some(content) = entry.get("content").and_then(Value::as_str) else {
                    continue;
                };
                match result.get_mut(path) {
                    Some(Some(existing)) => {
                        existing.push('\n');
                        existing.push_str(content);
                    }
                    Some(slot) => *slot = Some(content.to_string()),
                    None => {
                        result.insert(path.to_string(), Some(content.to_string()));
                    }
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_aliases_resolve_to_provider_ids() {
        assert_eq!(resolve_model_id("openrouter_gemini2_5_flash"), GEMINI_FLASH_MODEL_ID);
        assert_eq!(resolve_model_id("ft_filepicker_010"), "3808739064941641728");
        assert_eq!(resolve_model_id("claude-sonnet-4-6"), CLAUDE_SONNET_4_6_MODEL_ID);
        assert_eq!(resolve_model_id("deepseek/v4"), "deepseek/v4");
    }
}
