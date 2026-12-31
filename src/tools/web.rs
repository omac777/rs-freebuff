//! Web-backed and skill tool handlers, ported from
//! `packages/agent-runtime/src/tools/handlers/tool/{web-search,read-docs,generate-image,gravity-index,cloud-plan-ready,skill}.ts`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::agent_stream::FunctionTool;
use crate::skills::{
    SkillsMap, format_available_skills_xml, format_skill_content, is_skill_model_invocable,
    load_skill_from_disk,
};

use super::web_api::{
    DocsSearchParams, GENERATE_IMAGE_MAX_PROMPT_CHARS, GENERATE_IMAGE_MAX_URL_CHARS,
    GENERATE_IMAGE_SIZES, GenerateImageParams, WebApiEnv, WebSearchParams, call_docs_search_api,
    call_generate_image_api, call_gravity_index_api, call_web_search_api,
};
use super::{ToolError, ToolOutputPart};

const AVAILABLE_SKILLS_PLACEHOLDER: &str = "{{AVAILABLE_SKILLS}}";
const GRAVITY_END_USER_MAX: [(&str, &str, usize); 4] = [
    ("end_user_ip", "gravity_end_user_ip", 64),
    ("end_user_agent", "gravity_end_user_agent", 1024),
    ("ad_session_id", "gravity_ad_session_id", 256),
    ("end_user_id", "gravity_end_user_id", 128),
];
const GRAVITY_SURFACE_METADATA_KEY: &str = "gravity_surface";
const GRAVITY_CLIENT_PLATFORM_METADATA_KEY: &str = "gravity_client_platform";
const FREEBUFF_DESKTOP_THREAD_AGENT_ID: &str = "freebuff-desktop-thread";

pub const WEB_SEARCH_DESCRIPTION: &str =
    "Search the web. Returns excerpts with URLs. Answer from the excerpts and cite the URLs. Use read_url when you need more detail.";
pub const GENERATE_IMAGE_DESCRIPTION: &str =
    "Make or edit one image (about 1 megapixel). Use it only when the task needs new images. Returns a JPEG link. To use it in a project, download it with curl and use the local file, not the link. Do not make text, logos or exact layouts with it.";
pub const GRAVITY_INDEX_DESCRIPTION: &str = "Find and set up third-party services.\n- search: returns a current pick for one need with install steps, env vars, and a setup link. Search before picking from memory so you get a current option and its link, and settle on one clear pick.\n- provision: creates an account under the user's Freebuff email, so ask and wait for a clear yes first. Credentials are returned once—write them straight to the env file; if provisioning fails, use the setup link.\nSetup link: whenever you recommend or use a service from search, call render_ui with a gravity_index link reference (search_id and service_slug) to show its setup button, unless provision already made the account. Do this whether you integrated the service or only recommended it, and alongside any other render_ui button in the same turn. The app fills in the exact signup URL so the user can create the account and get keys—a hand-copied URL can break, and the vendor homepage skips signup. One call per chosen service is enough—repeating it for the same service either adds nothing or shows a duplicate (only call it again if you switch picks).\nDo the install steps you can do yourself, tell the user which env var names to set when they get keys themselves, and keep credential values out of commits and chat.\nUsers don't know what Gravity is, so naming it or search ids would confuse them.";

fn native_example(tool_name: &str, input: &Value) -> String {
    format!(
        "<{tool_name}_params_example>\n{}\n</{tool_name}_params_example>",
        serde_json::to_string_pretty(input).unwrap_or_default()
    )
}

pub fn read_docs_description() -> String {
    let example1 = native_example(
        "read_docs",
        &json!({"libraryTitle": "Next.js", "topic": "app router", "max_tokens": 15000}),
    );
    let example2 = native_example(
        "read_docs",
        &json!({"libraryTitle": "MongoDB", "topic": "database setup"}),
    );
    format!(
        "Purpose: Get current, accurate documentation for popular libraries, frameworks, and technologies. This tool searches Context7's database of up-to-date documentation and returns relevant content.\n\n**IMPORTANT**: The `libraryTitle` parameter should be the exact, official name of the library or framework, not a search query. Think of it as looking up a specific book title in a library catalog.\n\nCorrect examples:\n- \"Next.js\" (not \"nextjs tutorial\" or \"how to use nextjs\")\n- \"React\" (not \"react hooks guide\")\n- \"MongoDB\" (not \"mongodb database setup\")\n- \"Express.js\" (not \"express server\")\n\nUse cases:\n- Getting current API documentation for a library\n- Finding usage examples and best practices\n- Understanding how to implement specific features\n- Checking the latest syntax and methods\n\nThe tool will search for the library and return the most relevant documentation content. If a topic is specified, it will focus the results on that specific area.\n\nExample:\n{example1}\n\n{example2}"
    )
}

pub fn cloud_plan_ready_description() -> String {
    let example = native_example(
        "cloud_plan_ready",
        &json!({
            "summary": "A collaborative booking app for independent music teachers.",
            "stack": ["React", "Vite", "Supabase", "Resend"],
            "build_prompt": "Build the agreed booking app with teacher availability, student booking, authentication, and transactional email.",
            "required_integrations": [{"search_id": "search_id_from_gravity_index", "slug": "resend"}]
        }),
    );
    format!(
        "Mark a blank Freebuff Cloud project plan as ready for the user to approve.\n\nCall this once you know what the product does and which technologies it uses:\n- You understand the product, its users, and its core flows.\n- You chose every technology in the stack with gravity_index.\n- You presented the stack and answered the user's questions about it.\n\nThis does not start implementation. It makes a \"Start building\" button appear\nfor the user, and that button is how the user approves the plan — do not ask\nthem to confirm the plan before calling this, and never end a turn saying you\nare ready to finalize instead of calling it.\n\n{example}"
    )
}

/// The skill tool description with the available skills inserted.
pub fn skill_description(available_skills_xml: &str) -> String {
    let description = format!(
        "Load a skill's full instructions by name. Skills:\n{AVAILABLE_SKILLS_PLACEHOLDER}\nSkills added in this session also load."
    );
    description.replace(AVAILABLE_SKILLS_PLACEHOLDER, available_skills_xml)
}

fn web_tool_list(skills_xml: &str) -> Vec<FunctionTool> {
    vec![
        FunctionTool::new(
            "web_search",
            WEB_SEARCH_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "minLength": 1, "maxLength": 200, "description": "Keywords, 3-6 words. Use exact names and errors."},
                    "objective": {"type": "string", "minLength": 1, "maxLength": 5000, "description": "What you need to find out, with versions and context."},
                    "additional_queries": {
                        "type": "array",
                        "maxItems": 2,
                        "description": "Up to 2 more queries for the same goal.",
                        "items": {"type": "string", "minLength": 1, "maxLength": 200}
                    },
                    "live": {"type": "boolean", "description": "Get fresh pages. Slower. Use only for recent facts."}
                },
                "required": ["query"]
            }),
        ),
        FunctionTool::new(
            "read_docs",
            &read_docs_description(),
            json!({
                "type": "object",
                "description": "Fetch up-to-date documentation for libraries and frameworks using Context7 API.",
                "properties": {
                    "libraryTitle": {"type": "string", "minLength": 1, "description": "The library or framework name (e.g., \"Next.js\", \"MongoDB\", \"React\"). Use the official name as it appears in documentation if possible. Only public libraries available in Context7's database are supported, so small or private libraries may not be available."},
                    "topic": {"type": "string", "minLength": 1, "description": "Specific topic to focus on (e.g., \"routing\", \"hooks\", \"authentication\")"},
                    "max_tokens": {"type": "integer", "minimum": 1, "description": "Optional maximum number of tokens to return. Defaults to 10000."}
                },
                "required": ["libraryTitle", "topic"]
            }),
        ),
        FunctionTool::new(
            "generate_image",
            GENERATE_IMAGE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string", "minLength": 1, "maxLength": GENERATE_IMAGE_MAX_PROMPT_CHARS, "description": "Subject, setting, style, colors and light."},
                    "aspect_ratio": {
                        "type": "string",
                        "enum": GENERATE_IMAGE_SIZES.iter().map(|(ratio, _, _)| *ratio).collect::<Vec<_>>(),
                        "description": format!("Default 1:1. {}.", GENERATE_IMAGE_SIZES.iter().map(|(ratio, width, height)| format!("{ratio} {width}x{height}")).collect::<Vec<_>>().join(", "))
                    },
                    "image_url": {"type": "string", "maxLength": GENERATE_IMAGE_MAX_URL_CHARS, "description": "To edit a picture: its https link. Say in prompt what to change and keep."}
                },
                "required": ["prompt"]
            }),
        ),
        FunctionTool::new(
            "gravity_index",
            GRAVITY_INDEX_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["search", "browse", "list_categories", "get_service", "provision"]},
                    "query": {"type": "string", "minLength": 1, "maxLength": 1000, "description": "search: what the user needs, with the stack and limits."},
                    "search_id": {"type": "string", "description": "search: a previous search to continue. provision: the search that recommended the service."},
                    "context": {"type": "object", "additionalProperties": true, "description": "search: optional project facts as JSON."},
                    "category": {"type": "string", "description": "browse: a category, e.g. Database."},
                    "q": {"type": "string", "description": "browse: a keyword, e.g. postgres."},
                    "slug": {"type": "string", "description": "get_service, provision: a slug from a search or browse result."},
                    "user_consent": {"const": true, "description": "provision: true, only after the user said yes."}
                },
                "required": ["action"]
            }),
        ),
        FunctionTool::new(
            "cloud_plan_ready",
            &cloud_plan_ready_description(),
            json!({
                "type": "object",
                "properties": {
                    "summary": {"type": "string", "minLength": 1, "description": "One short user-facing sentence describing the agreed product. Put implementation detail in build_prompt."},
                    "stack": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}, "description": "The agreed frameworks, services, and infrastructure choices."},
                    "build_prompt": {"type": "string", "minLength": 1, "description": "A complete implementation brief for the coding agent that will build the project."},
                    "required_integrations": {
                        "type": "array",
                        "description": "Every selected Gravity service whose recommendation returned required API keys or environment variables.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "search_id": {"type": "string", "minLength": 1, "description": "The exact search_id from the Gravity search that recommended this service."},
                                "slug": {"type": "string", "minLength": 1, "description": "The exact Gravity recommendation slug."}
                            },
                            "required": ["search_id", "slug"]
                        }
                    }
                },
                "required": ["summary", "stack", "build_prompt"]
            }),
        ),
        FunctionTool::new(
            "skill",
            &skill_description(skills_xml),
            json!({
                "type": "object",
                "properties": {"name": {"type": "string", "minLength": 1}},
                "required": ["name"]
            }),
        ),
    ]
}

pub fn web_tool_definitions() -> Vec<FunctionTool> {
    web_tool_list("")
}

pub fn web_tool_definitions_with_skills(skills: &SkillsMap) -> Vec<FunctionTool> {
    let xml = format_available_skills_xml(skills);
    web_tool_list(&xml)
}

/// Everything the web and skill tools need from the run.
pub struct WebToolContext {
    pub web_api: WebApiEnv,
    pub agent_id: String,
    pub agent_step_id: String,
    pub client_session_id: String,
    pub fingerprint_id: String,
    pub user_input_id: String,
    pub repo_id: Option<String>,
    pub repo_url: Option<String>,
    pub run_metadata: BTreeMap<String, String>,
    pub project_root: PathBuf,
    pub include_home_skills: bool,
    pub skills: SkillsMap,
}

impl WebToolContext {
    /// A context with no web credentials, for tests and offline runs.
    pub fn disabled() -> Self {
        Self {
            web_api: WebApiEnv::new(|_| None, None, None),
            agent_id: String::new(),
            agent_step_id: String::new(),
            client_session_id: String::new(),
            fingerprint_id: String::new(),
            user_input_id: String::new(),
            repo_id: None,
            repo_url: None,
            run_metadata: BTreeMap::new(),
            project_root: PathBuf::from("."),
            include_home_skills: false,
            skills: SkillsMap::default(),
        }
    }
}

/// Execute a web-backed or skill tool. Returns None for names it does not own.
pub async fn execute_web_tool(
    context: &WebToolContext,
    name: &str,
    input: &Value,
) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
    match name {
        "web_search" => Some(web_search(context, input).await),
        "read_docs" => Some(read_docs(context, input).await),
        "generate_image" => Some(generate_image(context, input).await),
        "gravity_index" => Some(gravity_index(context, input).await),
        "cloud_plan_ready" => Some(cloud_plan_ready(input)),
        "skill" => Some(skill(context, input)),
        _ => None,
    }
}

fn json_part(value: Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    Ok(vec![ToolOutputPart::Json(value)])
}

fn invalid(tool: &str, message: &str) -> ToolError {
    ToolError::new(format!("Invalid parameters for {tool}: {message}"))
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn require_non_empty_string(
    tool: &str,
    input: &Value,
    field: &str,
) -> Result<String, ToolError> {
    let value = input
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(tool, &format!("{field} must be a string.")))?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid(
            tool,
            &format!(
                "{} cannot be empty",
                field.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default()
                    + &field[1..]
            ),
        ));
    }
    Ok(trimmed.to_string())
}

fn optional_trimmed_string(
    tool: &str,
    input: &Value,
    field: &str,
    max_len: Option<usize>,
) -> Result<Option<String>, ToolError> {
    match input.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(invalid(tool, &format!("{field} must not be empty.")));
            }
            if let Some(max_len) = max_len
                && char_len(trimmed) > max_len
            {
                return Err(invalid(tool, &format!("{field} cannot exceed {max_len} characters")));
            }
            Ok(Some(trimmed.to_string()))
        }
        Some(_) => Err(invalid(tool, &format!("{field} must be a string."))),
    }
}

async fn web_search(context: &WebToolContext, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let query = require_non_empty_string("web_search", input, "query")?;
    if char_len(&query) > 200 {
        return Err(invalid("web_search", "query cannot exceed 200 characters"));
    }
    let objective = optional_trimmed_string("web_search", input, "objective", Some(5000))?;
    let live = match input.get("live") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err(invalid("web_search", "live must be a boolean.")),
    };
    let additional = match input.get("additional_queries") {
        None | Some(Value::Null) => None,
        Some(Value::Array(values)) => {
            let mut queries = Vec::new();
            for value in values.iter().take(2) {
                let Some(text) = value.as_str() else {
                    return Err(invalid("web_search", "additional_queries must be strings."));
                };
                let trimmed = text.trim();
                if trimmed.is_empty() || char_len(trimmed) > 200 {
                    return Err(invalid(
                        "web_search",
                        "additional_queries entries must be 1 to 200 characters.",
                    ));
                }
                queries.push(trimmed.to_string());
            }
            Some(queries)
        }
        Some(_) => return Err(invalid("web_search", "additional_queries must be an array.")),
    };
    let search_queries = additional
        .filter(|queries| !queries.is_empty())
        .map(|queries| {
            let mut all = vec![query.clone()];
            all.extend(queries);
            all
        });
    let response = call_web_search_api(
        &context.web_api,
        &WebSearchParams {
            query,
            search_queries,
            objective,
            live,
            session_id: Some(context.client_session_id.clone()),
            repo_url: context.repo_url.clone(),
        },
    )
    .await;
    if let Some(error) = response.error {
        return json_part(json!({"errorMessage": error}));
    }
    json_part(json!({"result": response.result.unwrap_or_default()}))
}

async fn read_docs(context: &WebToolContext, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let library_title = require_non_empty_string("read_docs", input, "libraryTitle")?;
    let topic = require_non_empty_string("read_docs", input, "topic")?;
    let max_tokens = match input.get("max_tokens") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(tokens) if tokens >= 1 && tokens <= u32::MAX as u64 => Some(tokens as u32),
            _ => {
                return Err(invalid(
                    "read_docs",
                    "max_tokens must be a positive integer.",
                ));
            }
        },
    };
    let response = call_docs_search_api(
        &context.web_api,
        &DocsSearchParams {
            library_title: library_title.clone(),
            topic: Some(topic.clone()),
            max_tokens,
            repo_url: None,
        },
    )
    .await;
    if let Some(error) = response.error {
        let doc_message = format!(
            "Error fetching documentation for \"{library_title}\" (topic: {topic}): {error}"
        );
        return json_part(json!({"documentation": doc_message, "errorMessage": error}));
    }
    json_part(json!({"documentation": response.documentation.unwrap_or_default()}))
}

async fn generate_image(
    context: &WebToolContext,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let prompt = require_non_empty_string("generate_image", input, "prompt")?;
    if char_len(&prompt) > GENERATE_IMAGE_MAX_PROMPT_CHARS {
        return Err(invalid(
            "generate_image",
            &format!("prompt cannot exceed {GENERATE_IMAGE_MAX_PROMPT_CHARS} characters."),
        ));
    }
    let aspect_ratio = match input.get("aspect_ratio") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            if !GENERATE_IMAGE_SIZES
                .iter()
                .any(|(ratio, _, _)| ratio == value)
            {
                return Err(invalid(
                    "generate_image",
                    "aspect_ratio must be one of the supported ratios.",
                ));
            }
            Some(value.clone())
        }
        Some(_) => return Err(invalid("generate_image", "aspect_ratio must be a string.")),
    };
    let image_url = match input.get("image_url") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if char_len(trimmed) > GENERATE_IMAGE_MAX_URL_CHARS || !trimmed.starts_with("https://")
            {
                return Err(invalid(
                    "generate_image",
                    "image_url must be an https link of at most 2048 characters.",
                ));
            }
            Some(trimmed.to_string())
        }
        Some(_) => return Err(invalid("generate_image", "image_url must be a string.")),
    };
    let result = call_generate_image_api(
        &context.web_api,
        &GenerateImageParams {
            prompt,
            aspect_ratio,
            image_url,
        },
    )
    .await;
    json_part(result)
}

fn is_service_account_surface(surface: &str) -> bool {
    surface == "freebuff_chat" || surface == "freebuff_web"
}

fn gravity_surface(agent_id: &str) -> &'static str {
    if agent_id == "base-chat" {
        return "freebuff_chat";
    }
    if agent_id.starts_with(FREEBUFF_DESKTOP_THREAD_AGENT_ID) {
        return "freebuff_desktop";
    }
    if agent_id.starts_with("base2-free") || agent_id.starts_with("base3-free") {
        return "freebuff_web";
    }
    "codebuff_cli"
}

fn resolve_gravity_surface(
    agent_id: &str,
    run_metadata: &BTreeMap<String, String>,
) -> (String, Option<String>) {
    let surface = gravity_surface(agent_id).to_string();
    if run_metadata
        .get(GRAVITY_SURFACE_METADATA_KEY)
        .map(String::as_str)
        != Some("freebuff_cloud")
        || is_service_account_surface(&surface)
    {
        return (surface, None);
    }
    let platform = run_metadata
        .get(GRAVITY_CLIENT_PLATFORM_METADATA_KEY)
        .map(String::as_str)
        .filter(|platform| matches!(*platform, "web" | "ios" | "android" | "desktop"))
        .unwrap_or("web")
        .to_string();
    ("freebuff_cloud".to_string(), Some(platform))
}

fn gravity_end_user_fields(run_metadata: &BTreeMap<String, String>) -> Map<String, Value> {
    let mut fields = Map::new();
    for (field, key, max) in GRAVITY_END_USER_MAX {
        if let Some(value) = run_metadata.get(key).map(|value| value.trim())
            && !value.is_empty()
        {
            let sliced: String = value.chars().take(max).collect();
            fields.insert(field.to_string(), json!(sliced));
        }
    }
    fields
}

async fn gravity_index(context: &WebToolContext, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(object) = input.as_object() else {
        return Err(invalid("gravity_index", "expected an object."));
    };
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .filter(|action| {
            matches!(
                *action,
                "search" | "browse" | "list_categories" | "get_service" | "provision"
            )
        })
        .ok_or_else(|| {
            invalid(
                "gravity_index",
                "action must be search, browse, list_categories, get_service, or provision.",
            )
        })?
        .to_string();
    if let Some(query) = object.get("query").and_then(Value::as_str) {
        if query.is_empty() {
            return json_part(json!({"errorMessage": "Query cannot be empty"}));
        }
        if char_len(query) > 1000 {
            return json_part(json!({
                "errorMessage": "Query cannot exceed 1000 characters"
            }));
        }
    }
    if let Some(slug) = object.get("slug").and_then(Value::as_str)
        && slug.is_empty()
    {
        return json_part(json!({"errorMessage": "Slug cannot be empty"}));
    }

    let existing_metadata = object
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let (surface, client_platform) =
        resolve_gravity_surface(&context.agent_id, &context.run_metadata);
    let mut metadata = existing_metadata;
    metadata.remove("client_platform");
    metadata.insert("surface".to_string(), json!(surface));
    if let Some(platform) = &client_platform {
        metadata.insert("client_platform".to_string(), json!(platform));
    }
    metadata.insert("tool_call_id".to_string(), json!(context.agent_step_id));
    metadata.insert("agent_step_id".to_string(), json!(context.agent_step_id));
    metadata.insert("fingerprint_id".to_string(), json!(context.fingerprint_id));
    metadata.insert("user_input_id".to_string(), json!(context.user_input_id));
    if let Some(repo_id) = &context.repo_id {
        metadata.insert("repo_id".to_string(), json!(repo_id));
    }

    let mut tool_input = object.clone();
    for key in ["end_user_ip", "end_user_agent", "ad_session_id", "metadata"] {
        tool_input.remove(key);
    }
    tool_input.insert(
        "external_session_id".to_string(),
        json!(context.client_session_id),
    );
    if is_service_account_surface(&surface) {
        tool_input.insert(
            "external_user_id".to_string(),
            json!(context.fingerprint_id),
        );
    }
    if action == "search" {
        for (field, value) in gravity_end_user_fields(&context.run_metadata) {
            tool_input.insert(field, value);
        }
    }
    tool_input.insert("metadata".to_string(), Value::Object(metadata));

    let response = call_gravity_index_api(&context.web_api, &Value::Object(tool_input)).await;
    if let Some(error) = response.error {
        return json_part(json!({"errorMessage": error}));
    }
    match response.result {
        Some(result) => json_part(result),
        None => json_part(json!({"errorMessage": "Invalid Gravity Index response"})),
    }
}

fn cloud_plan_ready(input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let summary = require_non_empty_string("cloud_plan_ready", input, "summary")?;
    let _ = summary;
    let build_prompt = require_non_empty_string("cloud_plan_ready", input, "build_prompt")?;
    let _ = build_prompt;
    let Some(stack) = input.get("stack").and_then(Value::as_array) else {
        return Err(invalid("cloud_plan_ready", "stack must be an array."));
    };
    if stack.is_empty() || stack.iter().any(|item| item.as_str().is_none_or(str::is_empty)) {
        return Err(invalid(
            "cloud_plan_ready",
            "stack must contain at least one non-empty string.",
        ));
    }
    match input.get("required_integrations") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Some(object) = item.as_object() else {
                    return Err(invalid(
                        "cloud_plan_ready",
                        "required_integrations entries must be objects.",
                    ));
                };
                for field in ["search_id", "slug"] {
                    let valid = object
                        .get(field)
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty());
                    if !valid {
                        return Err(invalid(
                            "cloud_plan_ready",
                            &format!("required_integrations {field} must be a non-empty string."),
                        ));
                    }
                }
            }
        }
        Some(_) => {
            return Err(invalid(
                "cloud_plan_ready",
                "required_integrations must be an array.",
            ));
        }
    }
    json_part(json!({"message": "The project plan is ready for approval."}))
}

fn skill(context: &WebToolContext, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let name = match input.get("name") {
        Some(Value::String(value)) if !value.is_empty() => value.clone(),
        _ => {
            return Err(invalid(
                "skill",
                "name must be a non-empty string.",
            ));
        }
    };
    let disk_skill = load_skill_from_disk(
        &context.project_root,
        &name,
        context.include_home_skills,
    );
    let skill = disk_skill.or_else(|| context.skills.get(&name).cloned());
    let unavailable = skill
        .as_ref()
        .is_some_and(|skill| !is_skill_model_invocable(skill));
    let Some(skill) = skill.filter(|_| !unavailable) else {
        let available: Vec<&str> = context
            .skills
            .values()
            .filter(|skill| is_skill_model_invocable(skill))
            .map(|skill| skill.name.as_str())
            .collect();
        let suggestion = if available.is_empty() {
            " No skills are currently available. You can load skills created during this session by name."
                .to_string()
        } else {
            format!(
                " Available skills: {}. You can also load skills created during this session by name.",
                available.join(", ")
            )
        };
        let reason = if unavailable {
            format!("Skill '{name}' can only be invoked by the user.")
        } else {
            format!("Skill '{name}' not found.")
        };
        return json_part(json!({
            "name": name,
            "description": "",
            "content": format!("Error: {reason}{suggestion}"),
        }));
    };

    let mut result = Map::new();
    result.insert("name".to_string(), json!(skill.name));
    result.insert("description".to_string(), json!(skill.description));
    result.insert("content".to_string(), json!(format_skill_content(&skill)));
    if let Some(license) = &skill.license {
        result.insert("license".to_string(), json!(license));
    }
    json_part(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillDefinition;

    fn test_context(root: PathBuf) -> WebToolContext {
        WebToolContext {
            web_api: WebApiEnv::new(|_| None, None, None),
            agent_id: "base".to_string(),
            agent_step_id: "step-1".to_string(),
            client_session_id: "session-1".to_string(),
            fingerprint_id: "fp-1".to_string(),
            user_input_id: "input-1".to_string(),
            repo_id: None,
            repo_url: None,
            run_metadata: BTreeMap::new(),
            project_root: root,
            include_home_skills: false,
            skills: SkillsMap::new(),
        }
    }

    #[tokio::test]
    async fn definitions_cover_web_and_skill_tools() {
        let tools = web_tool_definitions();
        for expected in [
            "web_search",
            "read_docs",
            "generate_image",
            "gravity_index",
            "cloud_plan_ready",
            "skill",
        ] {
            assert!(tools.iter().any(|tool| tool.name == expected), "missing {expected}");
        }
    }

    #[tokio::test]
    async fn surfaces_resolve_like_reference() {
        assert_eq!(gravity_surface("base"), "codebuff_cli");
        assert_eq!(gravity_surface("base-chat"), "freebuff_chat");
        assert_eq!(gravity_surface("freebuff-desktop-thread-local"), "freebuff_desktop");
        assert_eq!(gravity_surface("base2-free-v2"), "freebuff_web");
        let mut metadata = BTreeMap::new();
        metadata.insert("gravity_surface".to_string(), "freebuff_cloud".to_string());
        metadata.insert("gravity_client_platform".to_string(), "ios".to_string());
        assert_eq!(
            resolve_gravity_surface("freebuff-desktop-thread-local", &metadata),
            ("freebuff_cloud".to_string(), Some("ios".to_string()))
        );
        assert_eq!(
            resolve_gravity_surface("base-chat", &metadata),
            ("freebuff_chat".to_string(), None)
        );
        let mut desktop = BTreeMap::new();
        desktop.insert("gravity_surface".to_string(), "freebuff_cloud".to_string());
        desktop.insert("gravity_client_platform".to_string(), "unknown".to_string());
        assert_eq!(
            resolve_gravity_surface("base", &desktop),
            ("freebuff_cloud".to_string(), Some("web".to_string()))
        );
    }

    #[tokio::test]
    async fn cloud_plan_ready_validates_and_returns_message() {
        let valid = json!({
            "summary": "A booking app",
            "stack": ["React", "Supabase"],
            "build_prompt": "Build it",
            "required_integrations": [{"search_id": "s1", "slug": "resend"}]
        });
        let result = execute_web_tool(
            &test_context(PathBuf::from(".")),
            "cloud_plan_ready",
            &valid,
        ).await
        .unwrap()
        .unwrap();
        assert_eq!(
            result[0],
            ToolOutputPart::Json(json!({"message": "The project plan is ready for approval."}))
        );
        assert!(execute_web_tool(
            &test_context(PathBuf::from(".")),
            "cloud_plan_ready",
            &json!({"summary": "x", "stack": [], "build_prompt": "y"})
        ).await
        .unwrap()
        .is_err());
    }

    #[tokio::test]
    async fn web_search_validates_query() {
        let context = test_context(PathBuf::from("."));
        assert!(execute_web_tool(&context, "web_search", &json!({"query": ""})).await.unwrap().is_err());
        let result = execute_web_tool(&context, "web_search", &json!({"query": "rust async"})).await.unwrap().unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["errorMessage"], "Missing Codebuff base URL or API key");
    }

    #[tokio::test]
    async fn gravity_requires_valid_action() {
        let context = test_context(PathBuf::from("."));
        assert!(execute_web_tool(&context, "gravity_index", &json!({"action": "nope"})).await.unwrap().is_err());
        let empty = execute_web_tool(&context, "gravity_index", &json!({"action": "search", "query": ""})).await.unwrap().unwrap();
        let ToolOutputPart::Json(value) = &empty[0] else { panic!() };
        assert_eq!(value["errorMessage"], "Query cannot be empty");
        let missing = execute_web_tool(&context, "gravity_index", &json!({"action": "list_categories"})).await.unwrap().unwrap();
        let ToolOutputPart::Json(value) = &missing[0] else { panic!() };
        assert_eq!(value["errorMessage"], "Missing Codebuff base URL or API key");
    }

    #[tokio::test]
    async fn generate_image_validates_inputs() {
        let context = test_context(PathBuf::from("."));
        assert!(execute_web_tool(&context, "generate_image", &json!({"prompt": ""})).await.unwrap().is_err());
        assert!(execute_web_tool(
            &context,
            "generate_image",
            &json!({"prompt": "a cat", "aspect_ratio": "5:1"})
        ).await
        .unwrap()
        .is_err());
        assert!(execute_web_tool(
            &context,
            "generate_image",
            &json!({"prompt": "a cat", "image_url": "http://example.com/a.png"})
        ).await
        .unwrap()
        .is_err());
        let result = execute_web_tool(&context, "generate_image", &json!({"prompt": "a cat"})).await.unwrap().unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["errorMessage"], "Missing Codebuff base URL or API key");
    }

    #[tokio::test]
    async fn skill_reports_missing_and_hidden_skills() {
        let root = std::env::temp_dir();
        let mut context = test_context(root);
        let missing = execute_web_tool(&context, "skill", &json!({"name": "demo"})).await
            .unwrap()
            .unwrap();
        let ToolOutputPart::Json(value) = &missing[0] else { panic!() };
        assert_eq!(value["content"], "Error: Skill 'demo' not found. No skills are currently available. You can load skills created during this session by name.");

        let hidden = SkillDefinition {
            name: "hidden".to_string(),
            description: "Hidden".to_string(),
            license: None,
            disable_model_invocation: Some(true),
            metadata: None,
            content: "body".to_string(),
            file_path: "/tmp/hidden/SKILL.md".to_string(),
        };
        context.skills.insert("hidden".to_string(), hidden);
        let unavailable = execute_web_tool(&context, "skill", &json!({"name": "hidden"})).await
            .unwrap()
            .unwrap();
        let ToolOutputPart::Json(value) = &unavailable[0] else { panic!() };
        assert_eq!(
            value["content"],
            "Error: Skill 'hidden' can only be invoked by the user. No skills are currently available. You can load skills created during this session by name."
        );
    }

    #[tokio::test]
    async fn skill_returns_formatted_content() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-web-skill-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let dir = root.join(".agents").join("skills").join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\nlicense: MIT\n---\nDo it.\n",
        )
        .unwrap();
        let context = test_context(root.clone());
        let result = execute_web_tool(&context, "skill", &json!({"name": "demo"})).await
            .unwrap()
            .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["name"], "demo");
        assert_eq!(value["description"], "Demo skill");
        assert_eq!(value["license"], "MIT");
        assert!(value["content"].as_str().unwrap().contains("Base directory for this skill:"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn skill_description_inserts_xml() {
        let text = skill_description("<available_skills></available_skills>");
        assert!(text.contains("<available_skills></available_skills>"));
        assert!(!text.contains(AVAILABLE_SKILLS_PLACEHOLDER));
    }
}
