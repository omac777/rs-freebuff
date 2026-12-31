//! Client-backed tool handlers and their bridge. Ported from
//! `packages/agent-runtime/src/tools/handlers/tool/{browser-logs,ask-user}.ts`
//! and `common/src/browser-actions.ts`.
//!
//! `browser_logs` and `ask_user` are executed by the client. The runtime
//! supplies a `ClientToolCallHandler`; the helpers here validate input,
//! forward the call, and validate the browser response shape.

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::agent_stream::FunctionTool;
use crate::tools::session::validate_ask_user_input;
use crate::tools::{ToolError, ToolOutputPart};

pub const BROWSER_LOGS_DESCRIPTION: &str = "Example:\n<browser_logs_params_example>\n{\n  \"type\": \"navigate\",\n  \"url\": \"localhost:3000\",\n  \"waitUntil\": \"domcontentloaded\"\n}\n</browser_logs_params_example>\n\nPurpose: Use this tool to check the output of console.log or errors in order to debug issues, test functionality, or verify expected behavior.\n\nIMPORTANT: Assume the user's development server is ALREADY running and active, unless you see logs indicating otherwise. Never start the user's development server for them, unless they ask you to do so.\nNever offer to interact with the website aside from reading them (see available actions below). The user will manipulate the website themselves and bring you to the UI they want you to interact with.\n\n### Response Analysis\n\nAfter each action, you'll receive:\n1. Success/failure status\n2. New console logs since last action\n3. Network requests and responses\n4. JavaScript errors with stack traces\n\nUse this data to:\n- Verify expected behavior\n- Debug issues\n- Guide next actions\n- Make informed decisions about fixes\n\n### Best Practices\n\n**Workflow**\n- Navigate to the user's website, probably on localhost, but you can compare with the production site if you want.\n- Scroll to the relevant section\n- Take screenshots and analyze confirm changes\n- Check network requests for anomalies\n\n**Debugging Flow**\n- Start with minimal reproduction steps\n- Collect data at each step\n- Analyze results before next action\n- Take screenshots to track your changes after each UI change you make\n\nThere is currently only one type of browser action available:\nNavigate:\n   - Load a new URL in the current browser window and get the logs after page load.\n   Params:\n   - `type`: (required) Must be equal to 'navigate'\n   - `url`: (required) The URL to navigate to.\n   - `waitUntil`: (required) One of 'load', 'domcontentloaded', 'networkidle0'";

pub fn browser_logs_tool_definition() -> FunctionTool {
    FunctionTool::new(
        "browser_logs",
        BROWSER_LOGS_DESCRIPTION,
        json!({
            "type": "object",
            "properties": {
                "type": {
                    "type": "string",
                    "minLength": 1,
                    "description": "The type of browser action to perform (e.g., \"navigate\")."
                },
                "url": {
                    "type": "string",
                    "minLength": 1,
                    "description": "The URL to navigate to."
                },
                "waitUntil": {
                    "type": "string",
                    "enum": ["load", "domcontentloaded", "networkidle0"],
                    "description": "When to consider navigation successful. Defaults to 'load'."
                }
            },
            "required": ["type", "url"]
        }),
    )
}

pub fn client_tool_definitions() -> Vec<FunctionTool> {
    vec![browser_logs_tool_definition()]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserLogsInput {
    pub action_type: String,
    pub url: String,
    pub wait_until: Option<String>,
}

pub fn parse_browser_logs_input(input: &Value) -> Result<BrowserLogsInput, ToolError> {
    let action_type = input
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::new("Type cannot be empty"))?;
    let url = input
        .get("url")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::new("URL cannot be empty"))?;
    let wait_until = match input.get("waitUntil") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            if !matches!(value.as_str(), "load" | "domcontentloaded" | "networkidle0") {
                return Err(ToolError::new(
                    "Invalid waitUntil: must be load, domcontentloaded, or networkidle0.",
                ));
            }
            Some(value.clone())
        }
        Some(_) => {
            return Err(ToolError::new(
                "Invalid waitUntil: must be load, domcontentloaded, or networkidle0.",
            ));
        }
    };
    Ok(BrowserLogsInput {
        action_type: action_type.to_string(),
        url: url.to_string(),
        wait_until,
    })
}

fn is_number(value: &Value) -> bool {
    value.is_number()
}

fn validate_image_content(value: &Value, field: &str) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err(format!("{field} must be an object."));
    };
    if object.get("type").and_then(Value::as_str) != Some("image") {
        return Err(format!("{field}.type must be image."));
    }
    let Some(source) = object.get("source").and_then(Value::as_object) else {
        return Err(format!("{field}.source must be an object."));
    };
    if source.get("type").and_then(Value::as_str) != Some("base64") {
        return Err(format!("{field}.source.type must be base64."));
    }
    if source.get("media_type").and_then(Value::as_str) != Some("image/jpeg") {
        return Err(format!("{field}.source.media_type must be image/jpeg."));
    }
    if source.get("data").and_then(Value::as_str).is_none() {
        return Err(format!("{field}.source.data must be a string."));
    }
    Ok(())
}

fn validate_log_entry(entry: &Value) -> Result<(), String> {
    let Some(object) = entry.as_object() else {
        return Err("Browser log must be an object.".to_string());
    };
    let log_type = object.get("type").and_then(Value::as_str).unwrap_or("");
    if !matches!(
        log_type,
        "error" | "warning" | "info" | "debug" | "verbose"
    ) {
        return Err("Browser log type is invalid.".to_string());
    }
    if !object.get("message").is_some_and(Value::is_string) {
        return Err("Browser log message must be a string.".to_string());
    }
    if !object.get("timestamp").is_some_and(is_number) {
        return Err("Browser log timestamp must be a number.".to_string());
    }
    for field in ["location", "stack", "category"] {
        if let Some(value) = object.get(field)
            && !value.is_string()
        {
            return Err(format!("Browser log {field} must be a string."));
        }
    }
    if let Some(level) = object.get("level")
        && !is_number(level)
    {
        return Err("Browser log level must be a number.".to_string());
    }
    if let Some(source) = object.get("source")
        && !matches!(source.as_str(), Some("browser" | "tool"))
    {
        return Err("Browser log source must be browser or tool.".to_string());
    }
    Ok(())
}

fn validate_network_event(event: &Value) -> Result<(), String> {
    let Some(object) = event.as_object() else {
        return Err("Network event must be an object.".to_string());
    };
    if !object.get("url").is_some_and(Value::is_string) {
        return Err("Network event url must be a string.".to_string());
    }
    if !object.get("method").is_some_and(Value::is_string) {
        return Err("Network event method must be a string.".to_string());
    }
    if !object.get("timestamp").is_some_and(is_number) {
        return Err("Network event timestamp must be a number.".to_string());
    }
    if let Some(status) = object.get("status")
        && !is_number(status)
    {
        return Err("Network event status must be a number.".to_string());
    }
    if let Some(error_text) = object.get("errorText")
        && !error_text.is_string()
    {
        return Err("Network event errorText must be a string.".to_string());
    }
    Ok(())
}

fn validate_log_filter(value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err("logFilter must be an object.".to_string());
    };
    if let Some(types) = object.get("types") {
        let Some(types) = types.as_array() else {
            return Err("logFilter.types must be an array.".to_string());
        };
        for log_type in types {
            if !matches!(
                log_type.as_str(),
                Some("error" | "warning" | "info" | "debug" | "verbose")
            ) {
                return Err("logFilter.types has an invalid value.".to_string());
            }
        }
    }
    if let Some(min_level) = object.get("minLevel")
        && !is_number(min_level)
    {
        return Err("logFilter.minLevel must be a number.".to_string());
    }
    if let Some(categories) = object.get("categories") {
        let Some(categories) = categories.as_array() else {
            return Err("logFilter.categories must be an array.".to_string());
        };
        if !categories.iter().all(Value::is_string) {
            return Err("logFilter.categories must contain strings.".to_string());
        }
    }
    Ok(())
}

/// Validate a browser action response against `BrowserResponseSchema`.
pub fn validate_browser_response(response: &Value) -> Result<(), String> {
    let Some(object) = response.as_object() else {
        return Err("Browser response must be an object.".to_string());
    };
    if !object.get("success").is_some_and(Value::is_boolean) {
        return Err("Browser response success must be a boolean.".to_string());
    }
    if let Some(error) = object.get("error")
        && !error.is_string()
    {
        return Err("Browser response error must be a string.".to_string());
    }
    let Some(logs) = object.get("logs").and_then(Value::as_array) else {
        return Err("Browser response logs must be an array.".to_string());
    };
    for log in logs {
        validate_log_entry(log)?;
    }
    if let Some(filter) = object.get("logFilter") {
        validate_log_filter(filter)?;
    }
    if let Some(network_events) = object.get("networkEvents") {
        let Some(events) = network_events.as_array() else {
            return Err("Browser response networkEvents must be an array.".to_string());
        };
        for event in events {
            validate_network_event(event)?;
        }
    }
    if let Some(metrics) = object.get("metrics") {
        let Some(metrics) = metrics.as_object() else {
            return Err("Browser response metrics must be an object.".to_string());
        };
        for field in ["loadTime", "memoryUsage", "jsErrors", "networkErrors"] {
            if !metrics.get(field).is_some_and(is_number) {
                return Err(format!("Browser response metrics.{field} must be a number."));
            }
        }
        for field in [
            "ttfb",
            "lcp",
            "fcp",
            "domContentLoaded",
            "sessionDuration",
        ] {
            if let Some(value) = metrics.get(field)
                && !is_number(value)
            {
                return Err(format!("Browser response metrics.{field} must be a number."));
            }
        }
    }
    if let Some(screenshots) = object.get("screenshots") {
        let Some(screenshots) = screenshots.as_object() else {
            return Err("Browser response screenshots must be an object.".to_string());
        };
        if let Some(pre) = screenshots.get("pre") {
            validate_image_content(pre, "screenshots.pre")?;
        }
        let Some(post) = screenshots.get("post") else {
            return Err("Browser response screenshots.post is required.".to_string());
        };
        validate_image_content(post, "screenshots.post")?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClientToolCall {
    pub tool_call_id: Option<String>,
    pub tool_name: String,
    pub input: Value,
    pub provider_options: Option<Value>,
}

impl ClientToolCall {
    pub fn new(tool_name: impl Into<String>, input: Value) -> Self {
        Self {
            tool_call_id: None,
            tool_name: tool_name.into(),
            input,
            provider_options: None,
        }
    }
}

/// The runtime bridge for `requestClientToolCall`.
#[async_trait(?Send)]
pub trait ClientToolCallHandler {
    async fn request_client_tool_call(
        &mut self,
        call: ClientToolCall,
    ) -> Result<Vec<ToolOutputPart>, String>;
}

/// Runtime wrapper so `ToolExecutor` can hold the handler and print debug
/// output without requiring `Debug` on the trait object.
pub struct ClientToolRuntime {
    pub handler: Box<dyn ClientToolCallHandler>,
}

impl std::fmt::Debug for ClientToolRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ClientToolRuntime").finish_non_exhaustive()
    }
}

/// Terminal client implementation of the client tool bridge. `ask_user`
/// prints each question and reads answers from standard input; `browser_logs`
/// has no browser host in the terminal client and reports that error.
#[derive(Debug, Default)]
pub struct TerminalClientToolHandler;

impl TerminalClientToolHandler {
    pub fn new() -> Self {
        Self
    }
}

fn read_line_from_stdin() -> Result<Option<String>, String> {
    use std::io::{BufRead, Write};
    let mut line = String::new();
    print!("Select an option number or type an answer (empty skips): ");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let read = std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn ask_user_questions(input: &Value) -> Result<Value, String> {
    let questions = input
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| "Must provide at least one question".to_string())?;
    let mut answers = Vec::new();
    let mut skipped = false;
    for (question_index, question) in questions.iter().enumerate() {
        let prompt = question
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let header = question
            .get("header")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !header.is_empty() {
            println!("[{header}]");
        }
        println!("{prompt}");
        let options = question
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let labels: Vec<String> = options
            .iter()
            .map(|option| {
                option
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        for (index, option) in options.iter().enumerate() {
            let label = labels[index].as_str();
            let description = option
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if description.is_empty() {
                println!("  {}. {label}", index + 1);
            } else {
                println!("  {}. {label} - {description}", index + 1);
            }
        }
        let answer = read_line_from_stdin()?;
        let Some(answer) = answer else {
            skipped = true;
            break;
        };
        if answer.is_empty() {
            skipped = true;
            break;
        }
        let selected = answer
            .parse::<usize>()
            .ok()
            .filter(|index| *index >= 1 && *index <= labels.len())
            .map(|index| labels[index - 1].clone())
            .unwrap_or(answer);
        answers.push(json!({
            "questionIndex": question_index,
            "selectedOption": selected,
        }));
    }
    let mut response = serde_json::Map::new();
    response.insert("answers".to_string(), Value::Array(answers));
    if skipped {
        response.insert("skipped".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(response))
}

#[async_trait(?Send)]
impl ClientToolCallHandler for TerminalClientToolHandler {
    async fn request_client_tool_call(
        &mut self,
        call: ClientToolCall,
    ) -> Result<Vec<ToolOutputPart>, String> {
        match call.tool_name.as_str() {
            "ask_user" => {
                let response = tokio::task::spawn_blocking(move || ask_user_questions(&call.input))
                    .await
                    .map_err(|error| error.to_string())??;
                Ok(vec![ToolOutputPart::Json(response)])
            }
            "browser_logs" => {
                Err("browser_logs is not available in this client.".to_string())
            }
            other => Err(format!("Unsupported client tool: {other}")),
        }
    }
}

pub async fn handle_browser_logs(
    input: &Value,
    handler: &mut dyn ClientToolCallHandler,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    parse_browser_logs_input(input)?;
    let parts = handler
        .request_client_tool_call(ClientToolCall::new("browser_logs", input.clone()))
        .await
        .map_err(ToolError::new)?;
    for part in &parts {
        if let ToolOutputPart::Json(value) = part {
            validate_browser_response(value).map_err(ToolError::new)?;
        }
    }
    Ok(parts)
}

pub async fn handle_ask_user(
    input: &Value,
    handler: &mut dyn ClientToolCallHandler,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    validate_ask_user_input(input)?;
    handler
        .request_client_tool_call(ClientToolCall::new("ask_user", input.clone()))
        .await
        .map_err(ToolError::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_response() -> Value {
        json!({
            "success": true,
            "logs": [{
                "type": "info",
                "message": "ready",
                "timestamp": 1,
                "source": "browser"
            }],
            "logFilter": {"types": ["info"], "minLevel": 1, "categories": ["console"]},
            "networkEvents": [{
                "url": "http://localhost:3000/",
                "method": "GET",
                "status": 200,
                "timestamp": 2
            }],
            "metrics": {"loadTime": 1, "memoryUsage": 2, "jsErrors": 0, "networkErrors": 0, "ttfb": 1},
            "screenshots": {
                "post": {
                    "type": "image",
                    "source": {"type": "base64", "media_type": "image/jpeg", "data": "abc"}
                }
            }
        })
    }

    #[test]
    fn browser_input_requires_type_url_and_wait_until_enum() {
        let parsed = parse_browser_logs_input(
            &json!({"type": "navigate", "url": "localhost:3000", "waitUntil": "load"}),
        )
        .unwrap();
        assert_eq!(parsed.action_type, "navigate");
        assert_eq!(parsed.wait_until.as_deref(), Some("load"));
        assert!(parse_browser_logs_input(&json!({"type": "", "url": "x"})).is_err());
        assert!(parse_browser_logs_input(&json!({"type": "navigate", "url": ""})).is_err());
        assert!(parse_browser_logs_input(
            &json!({"type": "navigate", "url": "x", "waitUntil": "never"})
        )
        .is_err());
    }

    #[test]
    fn browser_response_schema_checks_required_fields() {
        let response = valid_response();
        assert!(validate_browser_response(&response).is_ok());
        let mut missing_logs = response.clone();
        missing_logs.as_object_mut().unwrap().remove("logs");
        assert!(validate_browser_response(&missing_logs).is_err());
        let mut bad_log = response.clone();
        bad_log["logs"][0]["type"] = json!("trace");
        assert!(validate_browser_response(&bad_log).is_err());
        let mut missing_post = response.clone();
        missing_post["screenshots"].as_object_mut().unwrap().remove("post");
        assert!(validate_browser_response(&missing_post).is_err());
    }

    struct MockClient {
        received: Vec<ClientToolCall>,
        response: Result<Vec<ToolOutputPart>, String>,
    }

    #[async_trait(?Send)]
    impl ClientToolCallHandler for MockClient {
        async fn request_client_tool_call(
            &mut self,
            call: ClientToolCall,
        ) -> Result<Vec<ToolOutputPart>, String> {
            self.received.push(call);
            self.response.clone()
        }
    }

    #[tokio::test]
    async fn browser_handler_forwards_and_returns_response() {
        let mut client = MockClient {
            received: Vec::new(),
            response: Ok(vec![ToolOutputPart::Json(valid_response())]),
        };
        let parts = handle_browser_logs(
            &json!({"type": "navigate", "url": "localhost:3000"}),
            &mut client,
        )
        .await
        .unwrap();
        assert_eq!(client.received.len(), 1);
        assert_eq!(client.received[0].tool_name, "browser_logs");
        assert_eq!(client.received[0].input["url"], "localhost:3000");
        assert_eq!(parts.len(), 1);
    }

    #[tokio::test]
    async fn browser_handler_rejects_invalid_response() {
        let mut client = MockClient {
            received: Vec::new(),
            response: Ok(vec![ToolOutputPart::Json(json!({"success": true}))]),
        };
        let error = handle_browser_logs(
            &json!({"type": "navigate", "url": "localhost:3000"}),
            &mut client,
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("logs"));
    }

    #[tokio::test]
    async fn ask_user_forwards_to_client() {
        let mut client = MockClient {
            received: Vec::new(),
            response: Ok(vec![ToolOutputPart::Json(json!({"answers": [{"header": "A", "answer": "x"}]}))]),
        };
        let parts = handle_ask_user(
            &json!({"questions": [{
                "question": "Which?",
                "header": "Pick",
                "options": [{"label": "A", "description": "a"}, {"label": "B", "description": "b"}]
            }]}),
            &mut client,
        )
        .await
        .unwrap();
        assert_eq!(client.received.len(), 1);
        assert_eq!(client.received[0].tool_name, "ask_user");
        assert_eq!(parts.len(), 1);
    }
}
