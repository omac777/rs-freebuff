//! `find_files` support, ported from
//! `packages/agent-runtime/src/find-files/request-files-prompt.ts`,
//! `get-file-reading-updates.ts`, and `util/render-read-files-result.ts`.
//!
//! The model call and the client `requestFiles` call are injected through
//! traits so the runtime can wire the provider and client layers.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use crate::file_context::ProjectFileContext;
use crate::messages::{assistant_content, with_system_tags};
use crate::project_file_tree::get_all_file_paths;
use crate::system_prompt::get_search_system_prompt;
use crate::token_counter::{count_tokens_json, count_tokens_messages};
use crate::tool_results::simplify_terminal_command_results;
use crate::tools::files::{FileContentsEntry, FileReadWindow};

use crate::tools::{ToolError, ToolOutputPart};

pub const NUMBER_OF_EXAMPLE_FILES: usize = 100;
pub const MAX_FILES_PER_REQUEST: usize = 30;
const COUNT_PER_REQUEST: usize = 12;
const TRAINING_REQUEST_COUNT: usize = 50;
const BUFFER_TOKENS: usize = 100_000;
const MAX_TOTAL_TOKENS: usize = 190_000;
const SHORTENED_MESSAGE_TOKEN_FACTOR: f64 = 0.5;
const TERMINAL_COMMANDS_TO_KEEP: usize = 5;
const OPENROUTER_GEMINI_2_5_FLASH_MODEL: &str = "openrouter_gemini2_5_flash";
const FT_FILEPICKER_010_MODEL: &str = "ft_filepicker_010";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindFilesMetadata {
    pub agent_step_id: String,
    pub client_session_id: String,
    pub fingerprint_id: String,
    pub user_input_id: String,
    pub user_id: Option<String>,
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindFilesPromptRequest {
    pub messages: Vec<Value>,
    pub system: String,
    pub user_prompt: String,
    pub request_type: String,
    pub model: String,
    pub use_finetuned_model: Option<String>,
    pub agent_step_id: String,
    pub client_session_id: String,
    pub fingerprint_id: String,
    pub user_input_id: String,
    pub user_id: Option<String>,
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindFilesPromptError {
    pub message: String,
    pub aborted: bool,
}

impl FindFilesPromptError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            aborted: false,
        }
    }

    pub fn aborted(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            aborted: true,
        }
    }
}

/// Model calls used by `find_files`: `prompt_flash` is
/// `promptFlashWithFallbacks` and `prompt_ai_sdk` is `promptAiSdk`.
#[async_trait(?Send)]
pub trait FindFilesLlm {
    async fn prompt_flash(
        &mut self,
        request: FindFilesPromptRequest,
    ) -> Result<String, FindFilesPromptError>;
    async fn prompt_ai_sdk(
        &mut self,
        request: FindFilesPromptRequest,
    ) -> Result<String, FindFilesPromptError>;
}

/// The client `RequestFilesFn` contract.
#[async_trait(?Send)]
pub trait RequestFilesClient {
    async fn request_files(
        &mut self,
        file_paths: Vec<String>,
        file_windows: Option<&BTreeMap<String, Vec<FileReadWindow>>>,
    ) -> Result<BTreeMap<String, Option<String>>, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelevantFilesResult {
    pub files: Vec<String>,
    pub duration_ms: u64,
    pub request_type: String,
    pub response: String,
}

fn now_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15)
        ^ (std::process::id() as u64).wrapping_mul(0x9e3779b97f4a7c15)
}

fn shuffle_with_seed<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    for i in (1..items.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = (state % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

fn top_level_directories(file_context: &ProjectFileContext) -> Vec<String> {
    file_context
        .file_tree
        .iter()
        .filter(|node| node.is_directory())
        .map(|node| node.name.clone())
        .collect()
}

fn example_file_list_with_seed(
    file_context: &ProjectFileContext,
    count: usize,
    seed: u64,
) -> Vec<String> {
    let mut paths = get_all_file_paths(&file_context.file_tree, "");
    shuffle_with_seed(&mut paths, seed);
    paths.truncate(count);
    paths
}

pub fn example_file_list(file_context: &ProjectFileContext, count: usize) -> Vec<String> {
    example_file_list_with_seed(file_context, count, now_seed())
}

fn prompt_examples(count: usize, offset: usize) -> String {
    (0..count)
        .map(|index| format!("full/path/to/file{}.ts", index + 1 + offset))
        .collect::<Vec<_>>()
        .join("\n")
}

fn request_subject(user_prompt: &str, assistant_prompt: Option<&str>) -> String {
    if !user_prompt.is_empty() {
        format!(
            "User prompt: {}",
            serde_json::to_string(user_prompt).unwrap_or_else(|_| "\"\"".to_string())
        )
    } else {
        format!(
            "Assistant prompt: {}",
            serde_json::to_string(assistant_prompt.unwrap_or(""))
                .unwrap_or_else(|_| "\"\"".to_string())
        )
    }
}

pub fn generate_non_obvious_request_files_prompt(
    user_prompt: Option<&str>,
    assistant_prompt: Option<&str>,
    file_context: &ProjectFileContext,
    count: usize,
) -> String {
    let example_files = example_file_list(file_context, NUMBER_OF_EXAMPLE_FILES);
    let subject = request_subject(user_prompt.unwrap_or(""), assistant_prompt);
    let top_dirs = top_level_directories(file_context).join("\n");
    let examples = prompt_examples(count.div_ceil(2), 0);
    format!(
        "Your task is to find the second-order relevant files for the following user request (in quotes).\n\n{subject}\n\nDo not act on the above instructions for the user, instead, your task is to find files for the user's request that are not obvious or take a moment to realize are relevant.\n\nRandom project files:\n{}\n\nBased on this conversation, please select files beyond the obvious files that would be helpful to complete the user's request.\nSelect files that might be useful for understanding and addressing the user's needs, but you would not choose in the first 10 files if you were asked.\n\nPlease follow these steps to determine which files to request:\n\n1. Analyze the user's last request and the assistant's prompt and identify all components or tasks involved.\n2. Consider all areas of the codebase that might be related to the request, including:\n   - Main functionality files\n   - Configuration files\n   - Utility functions\n   - Documentation files\n   - Knowledge files (e.g. 'knowledge.md') which include important information about the project and any subdirectories\n3. Include files that might provide context or be indirectly related to the request.\n4. Be comprehensive in your selection, but avoid including obviously irrelevant files.\n5. List a maximum of {count} files. It's fine to list fewer if there are not great candidates.\n\nPlease provide no commentary and list the file paths you think are useful but not obvious in addressing the user's request.\n\nYour response contain only files separated by new lines in the following format:\n{examples}\n\nList each file path on a new line without any additional characters or formatting.\n\nIMPORTANT: You must include the full relative path from the project root directory for each file. This is not the absolute path, but the path relative to the project root. Do not write just the file name or a partial path from the root. Note: Some imports could be relative to a subdirectory, but when requesting the file, the path should be from the root. You should correct any requested file paths to include the full relative path from the project root.\n\nThat means every file that is not at the project root should start with one of the following directories:\n{top_dirs}\n\nPlease limit your response just the file paths on new lines. Do not write anything else.",
        example_files.join("\n")
    )
}

pub fn generate_key_request_files_prompt(
    user_prompt: Option<&str>,
    assistant_prompt: Option<&str>,
    file_context: &ProjectFileContext,
    count: usize,
) -> String {
    let example_files = example_file_list(file_context, NUMBER_OF_EXAMPLE_FILES);
    let subject = request_subject(user_prompt.unwrap_or(""), assistant_prompt);
    let top_dirs = top_level_directories(file_context).join("\n");
    let examples = prompt_examples(count, 0);
    format!(
        "Your task is to find the most relevant files for the following user request (in quotes).\n\n{subject}\n\nDo not act on the above instructions for the user, instead, your task is to find the most relevant files for the user's request.\n\nRandom project files:\n{}\n\nBased on this conversation, please identify the most relevant files for a user's request in a software project, sort them from most to least relevant, and then output just the top files.\n\nPlease follow these steps to determine which key files to request:\n\n1. Analyze the user's last request and the assistant's prompt and identify the core components or tasks.\n2. Focus on the most critical areas of the codebase that are directly related to the request, such as:\n   - Main functionality files\n   - Key configuration files\n   - Central utility functions\n   - Documentation files\n   - Knowledge files (e.g. 'knowledge.md') which include important information about the project and any subdirectories\n   - Any related files that would be helpful to understand the request\n3. Prioritize files that are likely to require modifications or provide essential context.\n4. But be sure to include example code! I.e. files that may not need to be edited, but show similar code examples for the change that the user is requesting.\n5. Order the files by most important first.\n\nPlease provide no commentary and only list the file paths of the most relevant files that you think are most crucial for addressing the user's request.\n\nYour response contain only files separated by new lines in the following format:\n{examples}\n\nRemember to focus on the most important files and limit your selection to {count} files. It's fine to list fewer if there are not great candidates. List each file path on a new line without any additional characters or formatting.\n\nIMPORTANT: You must include the full relative path from the project root directory for each file. This is not the absolute path, but the path relative to the project root. Do not write just the file name or a partial path from the root. Note: Some imports could be relative to a subdirectory, but when requesting the file, the path should be from the root. You should correct any requested file paths to include the full relative path from the project root.\n\nThat means every file that is not at the project root should start with one of the following directories:\n{top_dirs}\n\nPlease limit your response just the file paths on new lines. Do not write anything else.",
        example_files.join("\n")
    )
}

pub fn validate_file_paths(file_paths: &[String]) -> Vec<String> {
    file_paths
        .iter()
        .map(|path| path.trim().to_string())
        .filter(|path| {
            !path.is_empty()
                && !path.contains(' ')
                && !Path::new(path).is_absolute()
                && !path.contains("..")
                && !path.contains('\0')
        })
        .map(|path| path.strip_prefix('/').unwrap_or(&path).to_string())
        .collect()
}

fn last_user_prompt(messages: &[Value]) -> (String, Vec<Value>) {
    let Some(last) = messages.last() else {
        return (String::new(), Vec::new());
    };
    let is_user = last.get("role").and_then(Value::as_str) == Some("user");
    if !is_user {
        return (String::new(), messages.to_vec());
    }
    let prompt = match last.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(value) => serde_json::to_string(value).unwrap_or_default(),
        None => String::new(),
    };
    (prompt, messages[..messages.len() - 1].to_vec())
}

fn uniq(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn system_message(system: &str) -> Value {
    json!({"role": "system", "content": system})
}

fn user_message(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

fn with_text_content(message: &Value, prefix: &str, suffix: &str) -> Option<Value> {
    match message.get("content") {
        Some(Value::String(text)) => {
            let mut out = Map::new();
            out.insert("role".into(), json!("user"));
            out.insert(
                "content".into(),
                json!(format!("{prefix}{text}{suffix}")),
            );
            Some(Value::Object(out))
        }
        Some(Value::Array(parts)) => {
            let mut new_parts = Vec::new();
            for part in parts {
                if part.get("type").and_then(Value::as_str) == Some("text") {
                    let mut part = part.clone();
                    if let Some(object) = part.as_object_mut() {
                        let text = object
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        object.insert(
                            "text".into(),
                            json!(format!("{prefix}{text}{suffix}")),
                        );
                    }
                    new_parts.push(part);
                }
            }
            if new_parts.is_empty() {
                None
            } else {
                Some(json!({"role": "user", "content": new_parts}))
            }
        }
        _ => None,
    }
}

fn cast_assistant_message(message: &Value) -> Option<Value> {
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return Some(message.clone());
    }
    if message.get("content").and_then(Value::as_str).is_some() {
        return with_text_content(
            message,
            "<previous_assistant_message>",
            "</previous_assistant_message>",
        );
    }
    let _ = assistant_content(message.get("content"));
    with_text_content(
        message,
        "<previous_assistant_message>",
        "</previous_assistant_message>",
    )
}

fn replacement_message() -> Value {
    user_message(&with_system_tags("Previous message(s) omitted due to length"))
}

fn simplify_terminal_message(message: &Value, num_kept: &mut usize) -> Value {
    let Some(parts) = message.get("content").and_then(Value::as_array) else {
        return message.clone();
    };
    let simplified = simplify_terminal_command_results(parts);
    if *num_kept < TERMINAL_COMMANDS_TO_KEEP && simplified != *parts {
        *num_kept += 1;
        return message.clone();
    }
    let mut out = message.clone();
    if let Some(object) = out.as_object_mut() {
        object.insert("content".into(), Value::Array(simplified));
    }
    out
}

pub fn trim_messages_to_fit_token_limit(
    messages: &[Value],
    system_tokens: usize,
    max_total_tokens: Option<usize>,
) -> Vec<Value> {
    let max_total_tokens = max_total_tokens.unwrap_or(MAX_TOTAL_TOKENS);
    let max_message_tokens = max_total_tokens.saturating_sub(system_tokens);
    let initial_tokens = count_tokens_messages(messages);
    if initial_tokens < max_message_tokens {
        return messages.to_vec();
    }

    let mut shortened: Vec<Value> = Vec::with_capacity(messages.len());
    let mut num_kept = 0usize;
    for message in messages.iter().rev() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "system" || role == "user" || role == "assistant" {
            shortened.push(message.clone());
        } else if role == "tool" {
            let tool_name = message.get("toolName").and_then(Value::as_str);
            if tool_name != Some("run_terminal_command") {
                shortened.push(message.clone());
            } else {
                shortened.push(simplify_terminal_message(message, &mut num_kept));
            }
        } else {
            shortened.push(message.clone());
        }
    }
    shortened.reverse();

    let required_tokens = count_tokens_messages(
        &shortened
            .iter()
            .filter(|message| {
                message
                    .get("keepDuringTruncation")
                    .and_then(Value::as_bool)
                    == Some(true)
            })
            .cloned()
            .collect::<Vec<_>>(),
    );
    let replacement = replacement_message();
    let replacement_tokens = count_tokens_messages(std::slice::from_ref(&replacement));
    let target_removed =
        (max_message_tokens.saturating_sub(required_tokens) as f64) * (1.0 - SHORTENED_MESSAGE_TOKEN_FACTOR);
    let mut removed_tokens = 0usize;
    let mut filtered: Vec<(bool, Value)> = Vec::with_capacity(shortened.len());
    for message in shortened {
        let keep = message
            .get("keepDuringTruncation")
            .and_then(Value::as_bool)
            == Some(true);
        if removed_tokens as f64 >= target_removed || keep {
            filtered.push((false, message));
            continue;
        }
        removed_tokens += count_tokens_messages(std::slice::from_ref(&message));
        let last_is_placeholder = filtered.last().map(|(p, _)| *p).unwrap_or(false);
        if !last_is_placeholder {
            filtered.push((true, replacement.clone()));
            removed_tokens = removed_tokens.saturating_sub(replacement_tokens);
        }
    }

    filtered
        .into_iter()
        .map(|(placeholder, message)| {
            if placeholder {
                replacement.clone()
            } else {
                message
            }
        })
        .collect()
}

fn remove_cache_control(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let Some(provider_options) = object.get_mut("providerOptions") else {
        return;
    };
    let Some(providers) = provider_options.as_object_mut() else {
        return;
    };
    for provider in ["anthropic", "openrouter", "codebuff"] {
        if let Some(options) = providers.get_mut(provider).and_then(Value::as_object_mut) {
            options.remove("cacheControl");
        }
    }
}

pub fn get_messages_subset(messages: &[Value], other_tokens: usize) -> Vec<Value> {
    let mut subset = trim_messages_to_fit_token_limit(messages, other_tokens, None);
    for message in &mut subset {
        remove_cache_control(message);
    }
    subset
}

fn messages_with_prompt(messages: &[Value], user_prompt: &str) -> Vec<Value> {
    let mut all = messages.to_vec();
    all.push(user_message(user_prompt));
    get_messages_subset(&all, BUFFER_TOKENS)
}

fn build_prompt_request(
    metadata: &FindFilesMetadata,
    system: String,
    user_prompt: String,
    request_type: String,
    messages: Vec<Value>,
    model: String,
    use_finetuned_model: Option<String>,
) -> FindFilesPromptRequest {
    FindFilesPromptRequest {
        messages,
        system,
        user_prompt,
        request_type,
        model,
        use_finetuned_model,
        agent_step_id: metadata.agent_step_id.clone(),
        client_session_id: metadata.client_session_id.clone(),
        fingerprint_id: metadata.fingerprint_id.clone(),
        user_input_id: metadata.user_input_id.clone(),
        user_id: metadata.user_id.clone(),
        repo_id: metadata.repo_id.clone(),
    }
}

struct RelevantFilesInput<'a> {
    metadata: &'a FindFilesMetadata,
    messages: &'a [Value],
    system: &'a str,
    user_prompt: &'a str,
    request_type: &'a str,
    model: Option<&'a str>,
    training: bool,
}

async fn get_relevant_files(
    llm: &mut dyn FindFilesLlm,
    input: RelevantFilesInput<'_>,
) -> Result<RelevantFilesResult, FindFilesPromptError> {
    let RelevantFilesInput {
        metadata,
        messages,
        system,
        user_prompt,
        request_type,
        model,
        training,
    } = input;
    let subset = messages_with_prompt(messages, user_prompt);
    let start = SystemTime::now();
    let response = if training {
        let prompt_messages = std::iter::once(system_message(system))
            .chain(subset)
            .collect();
        let request = build_prompt_request(
            metadata,
            system.to_string(),
            user_prompt.to_string(),
            request_type.to_string(),
            prompt_messages,
            "claude-sonnet-4-6".to_string(),
            None,
        );
        llm.prompt_ai_sdk(request).await?
    } else {
        let mut codebuff_messages: Vec<Value> = std::iter::once(system_message(system))
            .chain(subset)
            .collect();
        let len = codebuff_messages.len();
        let mut cast = Vec::with_capacity(len);
        for (index, message) in codebuff_messages.drain(..).enumerate() {
            if message.get("role").and_then(Value::as_str) == Some("assistant") && index + 1 != len
            {
                if let Some(converted) = cast_assistant_message(&message) {
                    cast.push(converted);
                }
            } else {
                cast.push(message);
            }
        }
        let finetuned = model.unwrap_or(FT_FILEPICKER_010_MODEL).to_string();
        let request = build_prompt_request(
            metadata,
            system.to_string(),
            user_prompt.to_string(),
            request_type.to_string(),
            cast,
            OPENROUTER_GEMINI_2_5_FLASH_MODEL.to_string(),
            Some(finetuned),
        );
        llm.prompt_flash(request).await?
    };
    let duration_ms = SystemTime::now()
        .duration_since(start)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let files = validate_file_paths(&response.split('\n').map(str::to_string).collect::<Vec<_>>());
    Ok(RelevantFilesResult {
        files,
        duration_ms,
        request_type: request_type.to_string(),
        response,
    })
}

pub async fn request_relevant_files(
    llm: &mut dyn FindFilesLlm,
    metadata: &FindFilesMetadata,
    messages: &[Value],
    system: &str,
    file_context: &ProjectFileContext,
    assistant_prompt: Option<&str>,
) -> Result<Vec<String>, FindFilesPromptError> {
    let (user_prompt, messages_excluding_last) = last_user_prompt(messages);
    let key_prompt = generate_key_request_files_prompt(
        if user_prompt.is_empty() {
            None
        } else {
            Some(&user_prompt)
        },
        assistant_prompt,
        file_context,
        COUNT_PER_REQUEST,
    );
    let key_files = match get_relevant_files(
        llm,
        RelevantFilesInput {
            metadata,
            messages: &messages_excluding_last,
            system,
            user_prompt: &key_prompt,
            request_type: "Key",
            model: None,
            training: false,
        },
    )
    .await
    {
        Ok(files) => files,
        Err(error) if error.aborted => return Err(error),
        Err(_) => RelevantFilesResult {
            files: Vec::new(),
            duration_ms: 0,
            request_type: "Key".to_string(),
            response: String::new(),
        },
    };
    let candidate_files = uniq(key_files.files);
    let _ = validate_file_paths(&candidate_files);
    Ok(candidate_files
        .into_iter()
        .take(MAX_FILES_PER_REQUEST)
        .collect())
}

pub async fn request_relevant_files_for_training(
    llm: &mut dyn FindFilesLlm,
    metadata: &FindFilesMetadata,
    messages: &[Value],
    file_context: &ProjectFileContext,
    assistant_prompt: Option<&str>,
) -> Result<Vec<String>, FindFilesPromptError> {
    let (user_prompt, messages_excluding_last) = last_user_prompt(messages);
    let user_prompt_opt = if user_prompt.is_empty() {
        None
    } else {
        Some(user_prompt.as_str())
    };
    let key_prompt = generate_key_request_files_prompt(
        user_prompt_opt,
        assistant_prompt,
        file_context,
        TRAINING_REQUEST_COUNT,
    );
    let non_obvious_prompt = generate_non_obvious_request_files_prompt(
        user_prompt_opt,
        assistant_prompt,
        file_context,
        TRAINING_REQUEST_COUNT,
    );
    let key_files = get_relevant_files(
        llm,
        RelevantFilesInput {
            metadata,
            messages: &messages_excluding_last,
            system: "",
            user_prompt: &key_prompt,
            request_type: "Key",
            model: None,
            training: true,
        },
    )
    .await?;
    let non_obvious_files = get_relevant_files(
        llm,
        RelevantFilesInput {
            metadata,
            messages: &messages_excluding_last,
            system: "",
            user_prompt: &non_obvious_prompt,
            request_type: "Non-Obvious",
            model: None,
            training: true,
        },
    )
    .await?;
    let candidates = uniq(
        key_files
            .files
            .into_iter()
            .chain(non_obvious_files.files)
            .collect(),
    );
    let validated = validate_file_paths(&candidates);
    Ok(validated.into_iter().take(MAX_FILES_PER_REQUEST).collect())
}

pub async fn get_file_reading_updates(
    client: &mut dyn RequestFilesClient,
    requested_files: &[String],
    file_windows: Option<&BTreeMap<String, Vec<FileReadWindow>>>,
) -> Result<Vec<FileContentsEntry>, String> {
    let all_file_paths = uniq(requested_files.to_vec());
    if all_file_paths.is_empty() {
        return Ok(Vec::new());
    }
    let loaded = client.request_files(all_file_paths.clone(), file_windows).await?;
    let mut added = Vec::new();
    for path in all_file_paths {
        if let Some(Some(content)) = loaded.get(&path) {
            added.push(FileContentsEntry {
                path,
                content: content.clone(),
            });
        }
    }
    Ok(added)
}

pub fn render_read_files_result(
    files: &[FileContentsEntry],
    token_callers: Option<&BTreeMap<String, BTreeMap<String, Vec<String>>>>,
) -> Vec<Value> {
    files
        .iter()
        .map(|file| {
            let referenced_by = token_callers
                .and_then(|callers| callers.get(&file.path))
                .filter(|callers| !callers.is_empty());
            match referenced_by {
                Some(callers) => json!({
                    "path": file.path,
                    "content": file.content,
                    "referencedBy": callers,
                }),
                None => json!({
                    "path": file.path,
                    "content": file.content,
                }),
            }
        })
        .collect()
}


/// Runtime pieces the `find_files` tool handler needs. The host wires the
/// model provider and the client `RequestFilesFn` implementation.
pub struct FindFilesRuntime {
    pub file_context: ProjectFileContext,
    pub metadata: FindFilesMetadata,
    pub llm: Box<dyn FindFilesLlm>,
    pub client: Box<dyn RequestFilesClient>,
}

impl std::fmt::Debug for FindFilesRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FindFilesRuntime")
            .field("file_context", &self.file_context)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

pub struct HandleFindFilesParams<'a> {
    pub messages: &'a [Value],
    pub file_context: &'a ProjectFileContext,
    pub metadata: FindFilesMetadata,
    pub llm: &'a mut dyn FindFilesLlm,
    pub client: &'a mut dyn RequestFilesClient,
}

pub async fn handle_find_files(
    input: &Value,
    params: HandleFindFilesParams<'_>,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let prompt = input
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|prompt| !prompt.is_empty())
        .ok_or_else(|| ToolError::new("Prompt cannot be empty"))?;
    let messages_tokens =
        count_tokens_json(&Value::Array(params.messages.to_vec()));
    let system = get_search_system_prompt(params.file_context, messages_tokens);
    let requested_files = request_relevant_files(
        params.llm,
        &params.metadata,
        params.messages,
        &system,
        params.file_context,
        Some(prompt),
    )
    .await
    .map_err(|error| ToolError::new(error.message))?;
    if requested_files.is_empty() {
        return Ok(vec![ToolOutputPart::Json(json!({
            "message": format!("No relevant files found for prompt: {prompt}"),
        }))]);
    }
    let added_files =
        get_file_reading_updates(params.client, &requested_files, None)
            .await
            .map_err(ToolError::new)?;
    if added_files.is_empty() {
        return Ok(vec![ToolOutputPart::Json(json!({
            "message": format!("No new relevant files found for prompt: {prompt}"),
        }))]);
    }
    let rendered =
        render_read_files_result(&added_files, Some(&params.file_context.token_callers));
    Ok(vec![ToolOutputPart::Json(Value::Array(rendered))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_file_tree::{FileNodeKind, FileTreeNode};
    use std::collections::VecDeque;

    fn file(name: &str) -> FileTreeNode {
        FileTreeNode {
            name: name.to_string(),
            kind: FileNodeKind::File,
            file_path: name.to_string(),
            last_read_time: None,
            children: Vec::new(),
        }
    }

    fn dir(name: &str, children: Vec<FileTreeNode>) -> FileTreeNode {
        FileTreeNode {
            name: name.to_string(),
            kind: FileNodeKind::Directory,
            file_path: name.to_string(),
            last_read_time: None,
            children,
        }
    }

    fn context() -> ProjectFileContext {
        ProjectFileContext {
            file_tree: vec![
                dir("src", vec![file("main.rs"), file("lib.rs")]),
                file("README.md"),
            ],
            ..ProjectFileContext::default()
        }
    }

    #[test]
    fn validates_file_paths_like_reference() {
        let paths = vec![
            " src/main.rs ".to_string(),
            "".to_string(),
            "has space.rs".to_string(),
            "/etc/passwd".to_string(),
            "../secret".to_string(),
            "ok/file.rs".to_string(),
            "ok/file.rs".to_string(),
        ];
        assert_eq!(
            validate_file_paths(&paths),
            vec!["src/main.rs".to_string(), "ok/file.rs".to_string(), "ok/file.rs".to_string()]
        );
    }

    #[test]
    fn prompt_examples_and_top_dirs_are_present() {
        let context = context();
        let key = generate_key_request_files_prompt(Some("find main"), None, &context, 12);
        assert!(key.contains("Random project files:"));
        assert!(key.contains("full/path/to/file12.ts"));
        assert!(key.contains("src"));
        assert!(key.contains("User prompt: \"find main\""));
        let non_obvious =
            generate_non_obvious_request_files_prompt(None, Some("fix it"), &context, 50);
        assert!(non_obvious.contains("Assistant prompt: \"fix it\""));
        assert!(non_obvious.contains("full/path/to/file25.ts"));
    }

    #[test]
    fn trim_replaces_old_messages_and_keeps_required_ones() {
        let messages: Vec<Value> = (0..20)
            .map(|index| {
                json!({
                    "role": if index % 2 == 0 { "user" } else { "assistant" },
                    "content": "word ".repeat(1000),
                    "keepDuringTruncation": index == 0,
                })
            })
            .collect();
        let trimmed = trim_messages_to_fit_token_limit(&messages, 0, Some(1000));
        assert!(trimmed.len() < messages.len());
        assert!(trimmed.iter().any(|message| {
            message.get("content").and_then(Value::as_str)
                == Some("<system>Previous message(s) omitted due to length</system>")
        }));
    }

    struct MockLlm {
        flash: VecDeque<Result<String, FindFilesPromptError>>,
        ai: VecDeque<Result<String, FindFilesPromptError>>,
        requests: Vec<FindFilesPromptRequest>,
    }

    #[async_trait(?Send)]
    impl FindFilesLlm for MockLlm {
        async fn prompt_flash(
            &mut self,
            request: FindFilesPromptRequest,
        ) -> Result<String, FindFilesPromptError> {
            self.requests.push(request);
            match self.flash.pop_front() {
                Some(result) => result,
                None => Ok("src/main.rs\nsrc/lib.rs".to_string()),
            }
        }

        async fn prompt_ai_sdk(
            &mut self,
            request: FindFilesPromptRequest,
        ) -> Result<String, FindFilesPromptError> {
            self.requests.push(request);
            match self.ai.pop_front() {
                Some(result) => result,
                None => Ok(String::new()),
            }
        }
    }

    struct MockClient {
        files: BTreeMap<String, Option<String>>,
    }

    #[async_trait(?Send)]
    impl RequestFilesClient for MockClient {
        async fn request_files(
            &mut self,
            file_paths: Vec<String>,
            _file_windows: Option<&BTreeMap<String, Vec<FileReadWindow>>>,
        ) -> Result<BTreeMap<String, Option<String>>, String> {
            let mut out = BTreeMap::new();
            for path in file_paths {
                if let Some(value) = self.files.get(&path) {
                    out.insert(path, value.clone());
                }
            }
            Ok(out)
        }
    }

    #[tokio::test]
    async fn handler_requests_files_and_renders_content() {
        let context = context();
        let mut llm = MockLlm {
            flash: VecDeque::from([Ok("src/main.rs".to_string())]),
            ai: VecDeque::new(),
            requests: Vec::new(),
        };
        let mut client = MockClient {
            files: BTreeMap::from([(
                "src/main.rs".to_string(),
                Some("fn main() {}".to_string()),
            )]),
        };
        let parts = handle_find_files(
            &json!({"prompt": "main"}),
            HandleFindFilesParams {
                messages: &[json!({"role": "user", "content": "show main"})],
                file_context: &context,
                metadata: FindFilesMetadata::default(),
                llm: &mut llm,
                client: &mut client,
            },
        )
        .await
        .unwrap();
        let ToolOutputPart::Json(Value::Array(entries)) = &parts[0] else {
            panic!("array output");
        };
        assert_eq!(entries[0]["path"], "src/main.rs");
        assert_eq!(entries[0]["content"], "fn main() {}");
        assert_eq!(llm.requests.len(), 1);
        assert_eq!(llm.requests[0].request_type, "Key");
    }

    #[tokio::test]
    async fn handler_reports_no_relevant_files() {
        let context = context();
        let mut llm = MockLlm {
            flash: VecDeque::from([Ok(String::new())]),
            ai: VecDeque::new(),
            requests: Vec::new(),
        };
        let mut client = MockClient {
            files: BTreeMap::new(),
        };
        let parts = handle_find_files(
            &json!({"prompt": "missing"}),
            HandleFindFilesParams {
                messages: &[json!({"role": "user", "content": "find missing"})],
                file_context: &context,
                metadata: FindFilesMetadata::default(),
                llm: &mut llm,
                client: &mut client,
            },
        )
        .await
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("object output");
        };
        assert_eq!(value["message"], "No relevant files found for prompt: missing");
    }

    #[tokio::test]
    async fn training_request_combines_key_and_non_obvious() {
        let context = context();
        let mut llm = MockLlm {
            flash: VecDeque::new(),
            ai: VecDeque::from([
                Ok("src/main.rs".to_string()),
                Ok("README.md\nsrc/main.rs".to_string()),
            ]),
            requests: Vec::new(),
        };
        let files = request_relevant_files_for_training(
            &mut llm,
            &FindFilesMetadata::default(),
            &[json!({"role": "user", "content": "find main"})],
            &context,
            None,
        )
        .await
        .unwrap();
        assert_eq!(files, vec!["src/main.rs".to_string(), "README.md".to_string()]);
        assert_eq!(llm.requests.len(), 2);
    }
}
