//! Client for the Codebuff web API routes, ported from
//! `packages/agent-runtime/src/llm-api/codebuff-web-api.ts`.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::download::web_api_post_async;

const FETCH_TIMEOUT_MS: u64 = 30_000;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY_MS: u64 = 1_000;
const RETRYABLE_STATUS_CODES: [u16; 6] = [408, 429, 500, 502, 503, 504];

/// How long the route waits on an image job before answering.
pub const GENERATE_IMAGE_DEADLINE_MS: u64 = 95_000;
/// The client waits longer than the route so the route's answer ends the call.
pub const GENERATE_IMAGE_CLIENT_TIMEOUT_MS: u64 = GENERATE_IMAGE_DEADLINE_MS + 10_000;
/// How long the client keeps resuming one image job.
pub const GENERATE_IMAGE_MAX_WAIT_MS: u64 = 5 * 60_000;
pub const GENERATE_IMAGE_MAX_PROMPT_CHARS: usize = 2000;
pub const GENERATE_IMAGE_MAX_URL_CHARS: usize = 2048;

pub const GENERATE_IMAGE_SIZES: [(&str, u32, u32); 9] = [
    ("1:1", 1024, 1024),
    ("16:9", 1392, 752),
    ("9:16", 752, 1392),
    ("4:3", 1184, 880),
    ("3:4", 880, 1184),
    ("3:2", 1248, 832),
    ("2:3", 832, 1248),
    ("21:9", 1568, 672),
    ("9:21", 672, 1568),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestName {
    WebSearch,
    WebFetch,
    DocsSearch,
    GravityIndex,
    GenerateImage,
}

impl RequestName {
    pub fn endpoint(self) -> &'static str {
        match self {
            RequestName::WebSearch => "/api/v1/web-search",
            RequestName::WebFetch => "/api/v1/web-fetch",
            RequestName::DocsSearch => "/api/v1/docs-search",
            RequestName::GravityIndex => "/api/v1/gravity-index",
            RequestName::GenerateImage => "/api/v1/generate-image",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RequestName::WebSearch => "web-search",
            RequestName::WebFetch => "web-fetch",
            RequestName::DocsSearch => "docs-search",
            RequestName::GravityIndex => "gravity-index",
            RequestName::GenerateImage => "generate-image",
        }
    }

    /// Paid requests are never replayed.
    pub fn research(self) -> bool {
        matches!(
            self,
            RequestName::WebSearch | RequestName::WebFetch | RequestName::GenerateImage
        )
    }
}

/// Looks up an environment variable.
pub type EnvGetter = Box<dyn Fn(&str) -> Option<String>>;

/// Environment and credentials for the web API.
pub struct WebApiEnv {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub user_agent: String,
    pub get_env: EnvGetter,
}

impl WebApiEnv {
    pub fn new(
        get_env: impl Fn(&str) -> Option<String> + 'static,
        base_url: Option<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            base_url,
            api_key,
            user_agent: format!("freebuff/{}", env!("CARGO_PKG_VERSION")),
            get_env: Box::new(get_env),
        }
    }

    pub fn from_process_env(base_url: Option<String>, api_key: Option<String>) -> Self {
        Self::new(
            |key| std::env::var(key).ok(),
            base_url,
            api_key,
        )
    }

    fn resolved_base_url(&self) -> Option<String> {
        self.base_url
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| (self.get_env)("NEXT_PUBLIC_CODEBUFF_APP_URL").filter(|value| !value.is_empty()))
    }

    fn resolved_api_key(&self) -> Option<String> {
        self.api_key
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| (self.get_env)("CODEBUFF_API_KEY").filter(|value| !value.is_empty()))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebApiResponse {
    pub json: Option<Value>,
    pub error: Option<String>,
    pub credits_used: Option<f64>,
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

async fn call_codebuff_v1(
    env: &WebApiEnv,
    endpoint: RequestName,
    payload: &Value,
    timeout_ms: u64,
) -> WebApiResponse {
    let (Some(base_url), Some(api_key)) = (env.resolved_base_url(), env.resolved_api_key())
    else {
        return WebApiResponse {
            error: Some("Missing Codebuff base URL or API key".to_string()),
            ..WebApiResponse::default()
        };
    };
    let url = format!("{base_url}{}", endpoint.endpoint());
    let max_attempts = if endpoint.research() {
        1
    } else {
        MAX_RETRIES
    };
    let mut last_error: Option<String> = None;

    for attempt in 1..=max_attempts {
        let result = web_api_post_async(
            &url,
            payload,
            &api_key,
            Duration::from_millis(timeout_ms),
            &env.user_agent,
            &*env.get_env,
        )
        .await;
        let (status, text) = match result {
            Ok(response) => response,
            Err(error) => {
                last_error = Some(error.message);
                if attempt < max_attempts {
                    let delay = RETRY_BASE_DELAY_MS * 2u64.pow(attempt - 1);
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    continue;
                }
                break;
            }
        };
        let parsed: Option<Value> = serde_json::from_str(&text).ok();
        if !(200..300).contains(&status) {
            let error = parsed
                .as_ref()
                .and_then(|json| string_field(json, "error").or_else(|| string_field(json, "message")))
                .unwrap_or_else(|| {
                    if endpoint.research() {
                        format!("Web API {} returned {status}", endpoint.label())
                    } else if !text.is_empty() {
                        text.clone()
                    } else {
                        "Request failed".to_string()
                    }
                });
            if RETRYABLE_STATUS_CODES.contains(&status) && attempt < max_attempts {
                let delay = RETRY_BASE_DELAY_MS * 2u64.pow(attempt - 1);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                last_error = Some(error);
                continue;
            }
            return WebApiResponse {
                error: Some(error),
                ..WebApiResponse::default()
            };
        }
        let credits_used = parsed
            .as_ref()
            .and_then(|json| number_field(json, "creditsUsed"));
        return WebApiResponse {
            json: parsed,
            error: None,
            credits_used,
        };
    }

    WebApiResponse {
        error: Some(last_error.unwrap_or_else(|| "Request failed after all retries".to_string())),
        ..WebApiResponse::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebSearchResponse {
    pub result: Option<String>,
    pub error: Option<String>,
    pub credits_used: Option<f64>,
}

pub struct WebSearchParams {
    pub query: String,
    pub search_queries: Option<Vec<String>>,
    pub objective: Option<String>,
    pub live: Option<bool>,
    pub session_id: Option<String>,
    pub repo_url: Option<String>,
}

pub async fn call_web_search_api(env: &WebApiEnv, params: &WebSearchParams) -> WebSearchResponse {
    let mut payload = Map::new();
    payload.insert("query".to_string(), json!(params.query));
    if let Some(search_queries) = &params.search_queries {
        payload.insert("searchQueries".to_string(), json!(search_queries));
    }
    if let Some(objective) = &params.objective {
        payload.insert("objective".to_string(), json!(objective));
    }
    if let Some(live) = params.live {
        payload.insert("live".to_string(), json!(live));
    }
    if let Some(session_id) = &params.session_id {
        payload.insert("sessionId".to_string(), json!(session_id));
    }
    if let Some(repo_url) = &params.repo_url {
        payload.insert("repoUrl".to_string(), json!(repo_url));
    }
    let res = call_codebuff_v1(
        env,
        RequestName::WebSearch,
        &Value::Object(payload),
        FETCH_TIMEOUT_MS,
    )
    .await;
    if let Some(error) = res.error {
        return WebSearchResponse {
            error: Some(error),
            ..WebSearchResponse::default()
        };
    }
    if let Some(result) = res.json.as_ref().and_then(|json| string_field(json, "result"))
        && !result.is_empty()
    {
        return WebSearchResponse {
            result: Some(result),
            error: None,
            credits_used: res.credits_used,
        };
    }
    WebSearchResponse {
        error: Some(
            res.json
                .as_ref()
                .and_then(|json| string_field(json, "error"))
                .unwrap_or_else(|| "Invalid web search response".to_string()),
        ),
        ..WebSearchResponse::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocsSearchResponse {
    pub documentation: Option<String>,
    pub error: Option<String>,
    pub credits_used: Option<f64>,
}

pub struct DocsSearchParams {
    pub library_title: String,
    pub topic: Option<String>,
    pub max_tokens: Option<u32>,
    pub repo_url: Option<String>,
}

pub async fn call_docs_search_api(env: &WebApiEnv, params: &DocsSearchParams) -> DocsSearchResponse {
    let mut payload = Map::new();
    payload.insert("libraryTitle".to_string(), json!(params.library_title));
    if let Some(topic) = &params.topic {
        payload.insert("topic".to_string(), json!(topic));
    }
    if let Some(max_tokens) = params.max_tokens {
        payload.insert("maxTokens".to_string(), json!(max_tokens));
    }
    if let Some(repo_url) = &params.repo_url {
        payload.insert("repoUrl".to_string(), json!(repo_url));
    }
    let res = call_codebuff_v1(
        env,
        RequestName::DocsSearch,
        &Value::Object(payload),
        FETCH_TIMEOUT_MS,
    )
    .await;
    if let Some(error) = res.error {
        return DocsSearchResponse {
            error: Some(error),
            ..DocsSearchResponse::default()
        };
    }
    if let Some(documentation) = res
        .json
        .as_ref()
        .and_then(|json| string_field(json, "documentation"))
        && !documentation.is_empty()
    {
        return DocsSearchResponse {
            documentation: Some(documentation),
            error: None,
            credits_used: res.credits_used,
        };
    }
    DocsSearchResponse {
        error: Some(
            res.json
                .as_ref()
                .and_then(|json| string_field(json, "error"))
                .unwrap_or_else(|| "Invalid response format".to_string()),
        ),
        ..DocsSearchResponse::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GravityIndexResponse {
    pub result: Option<Value>,
    pub error: Option<String>,
    pub credits_used: Option<f64>,
}

pub async fn call_gravity_index_api(env: &WebApiEnv, input: &Value) -> GravityIndexResponse {
    let res = call_codebuff_v1(env, RequestName::GravityIndex, input, FETCH_TIMEOUT_MS).await;
    if let Some(error) = res.error {
        return GravityIndexResponse {
            error: Some(error),
            ..GravityIndexResponse::default()
        };
    }
    if let Some(json) = res.json.as_ref()
        && json.is_object()
    {
        return GravityIndexResponse {
            result: Some(json.clone()),
            error: None,
            credits_used: res.credits_used,
        };
    }
    GravityIndexResponse {
        error: Some(
            res.json
                .as_ref()
                .and_then(|json| string_field(json, "error"))
                .unwrap_or_else(|| "Invalid response format".to_string()),
        ),
        ..GravityIndexResponse::default()
    }
}

pub struct GenerateImageParams {
    pub prompt: String,
    pub aspect_ratio: Option<String>,
    pub image_url: Option<String>,
}

fn valid_image(json: &Value) -> Option<Value> {
    let url = json.get("url")?.as_str()?;
    let width = json.get("width")?.as_f64()?;
    let height = json.get("height")?.as_f64()?;
    Some(json!({"url": url, "width": width, "height": height}))
}

/// Call the image route and keep waiting on one job until it finishes.
/// Never resubmit the prompt: each new job is a new charge.
pub async fn call_generate_image_api(env: &WebApiEnv, params: &GenerateImageParams) -> Value {
    let give_up_at = Instant::now() + Duration::from_millis(GENERATE_IMAGE_MAX_WAIT_MS);
    let mut payload = Map::new();
    payload.insert("prompt".to_string(), json!(params.prompt));
    if let Some(aspect_ratio) = &params.aspect_ratio {
        payload.insert("aspectRatio".to_string(), json!(aspect_ratio));
    }
    if let Some(image_url) = &params.image_url {
        payload.insert("imageUrl".to_string(), json!(image_url));
    }
    loop {
        let res = call_codebuff_v1(
            env,
            RequestName::GenerateImage,
            &Value::Object(payload.clone()),
            GENERATE_IMAGE_CLIENT_TIMEOUT_MS,
        )
        .await;
        if let Some(error) = res.error {
            return json!({"errorMessage": error});
        }
        let Some(json) = res.json else {
            return json!({"errorMessage": "Invalid image generation response"});
        };
        if let Some(image) = valid_image(&json) {
            return image;
        }
        let Some(job_id) = json.get("jobId").and_then(Value::as_str) else {
            return json!({"errorMessage": "Invalid image generation response"});
        };
        if Instant::now() >= give_up_at {
            return json!({
                "errorMessage": "The image is taking too long to generate. Try again later."
            });
        }
        let mut next = Map::new();
        next.insert("jobId".to_string(), json!(job_id));
        payload = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_without_credentials() -> WebApiEnv {
        WebApiEnv::new(|_| None, None, None)
    }

    #[tokio::test]
    async fn missing_credentials_returns_an_error() {
        let env = env_without_credentials();
        let search = call_web_search_api(
            &env,
            &WebSearchParams {
                query: "rust".to_string(),
                search_queries: None,
                objective: None,
                live: None,
                session_id: None,
                repo_url: None,
            },
        )
        .await;
        assert_eq!(search.error.as_deref(), Some("Missing Codebuff base URL or API key"));
        let image = call_generate_image_api(
            &env,
            &GenerateImageParams {
                prompt: "a cat".to_string(),
                aspect_ratio: None,
                image_url: None,
            },
        )
        .await;
        assert_eq!(image["errorMessage"], "Missing Codebuff base URL or API key");
    }

    #[test]
    fn endpoints_and_labels_match_the_routes() {
        assert_eq!(RequestName::WebSearch.endpoint(), "/api/v1/web-search");
        assert_eq!(RequestName::DocsSearch.endpoint(), "/api/v1/docs-search");
        assert_eq!(RequestName::GravityIndex.endpoint(), "/api/v1/gravity-index");
        assert_eq!(RequestName::GenerateImage.endpoint(), "/api/v1/generate-image");
        assert!(RequestName::WebSearch.research());
        assert!(RequestName::WebFetch.research());
        assert!(RequestName::GenerateImage.research());
        assert!(!RequestName::DocsSearch.research());
        assert!(!RequestName::GravityIndex.research());
    }

    #[test]
    fn image_sizes_match_reference() {
        assert_eq!(GENERATE_IMAGE_SIZES.len(), 9);
        assert_eq!(
            GENERATE_IMAGE_SIZES[0],
            ("1:1", 1024, 1024)
        );
        assert_eq!(
            GENERATE_IMAGE_SIZES[8],
            ("9:21", 672, 1568)
        );
    }

    #[test]
    fn env_falls_back_to_process_variables() {
        let env = WebApiEnv::new(
            |key| match key {
                "NEXT_PUBLIC_CODEBUFF_APP_URL" => Some("https://app.test".to_string()),
                "CODEBUFF_API_KEY" => Some("key".to_string()),
                _ => None,
            },
            None,
            None,
        );
        assert_eq!(env.resolved_base_url().as_deref(), Some("https://app.test"));
        assert_eq!(env.resolved_api_key().as_deref(), Some("key"));
    }
}
