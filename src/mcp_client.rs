//! MCP JSON-RPC client for stdio, streamable HTTP, and legacy SSE servers,
//! plus tool listing, tool calls, and content mapping. Ports
//! `common/src/mcp/client.ts`, `content-mapping.ts`, `list-tools.ts`,
//! `server-url.ts`, and the async parts of `packages/agent-runtime/src/mcp.ts`.

use std::collections::{BTreeMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

use crate::mcp::{
    McpToolDefinition, MCP_TOOL_SEPARATOR, mcp_exposed_tool_name, requested_mcp_tools_by_server,
};
use crate::tools::ToolOutputPart;

const STDERR_BUFFER_CAP: usize = 8192;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const PROTOCOL_VERSION: &str = "2024-11-05";
pub const MCP_LIST_TOOLS_MAX: usize = 200;
pub const MCP_LIST_TOOLS_MAX_PAGES: usize = 20;

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Replace `$VAR_NAME` references in a string. Unknown variables stay as-is.
pub fn substitute_env_in_value(value: &str, get_env: &dyn Fn(&str) -> Option<String>) -> String {
    let re = regex::Regex::new(r"\$([A-Z_][A-Z0-9_]*)").expect("valid env regex");
    re.replace_all(value, |captures: &regex::Captures<'_>| {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or("");
        let Some(variable) = captures.get(1).map(|m| m.as_str()) else {
            return full.to_string();
        };
        get_env(variable).unwrap_or_else(|| full.to_string())
    })
    .into_owned()
}

fn substitute_env_in_record(
    record: &BTreeMap<String, String>,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> BTreeMap<String, String> {
    record
        .iter()
        .map(|(key, value)| (key.clone(), substitute_env_in_value(value, get_env)))
        .collect()
}

/// Whether a field holds an MCP server URL rather than a command line.
pub fn is_mcp_server_address(raw: &str) -> bool {
    let value = raw.trim();
    let http = regex::Regex::new(r"(?i)^https?://").expect("valid regex");
    let host_port = regex::Regex::new(r"^[^\s/:?#]+:\d+(?:[/?#]|$)").expect("valid regex");
    let ipv6 = regex::Regex::new(r"(?i)^\[[0-9a-f:.]+\]:\d+(?:[/?#]|$)").expect("valid regex");
    let localhost = regex::Regex::new(r"(?i)^localhost(?:[/?#]|$)").expect("valid regex");
    http.is_match(value)
        || host_port.is_match(value)
        || ipv6.is_match(value)
        || localhost.is_match(value)
}

/// Add a missing scheme to a pasted MCP server address. Loopback gets `http`.
pub fn normalize_mcp_server_url(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return value.to_string();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("https:{rest}");
    }
    let scheme = regex::Regex::new(r"(?i)^[a-z][a-z0-9+.-]*:").expect("valid regex");
    let host_port = regex::Regex::new(r"^[^\s/:?#]+:\d+(?:[/?#]|$)").expect("valid regex");
    if scheme.is_match(value) && !host_port.is_match(value) {
        return value.to_string();
    }
    let Ok(parsed) = Url::parse(&format!("https://{value}")) else {
        return value.to_string();
    };
    let loopback = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    format!("{}://{value}", if loopback { "http" } else { "https" })
}

/// The URL a remote MCP entry connects to, with params set as query values.
pub fn remote_mcp_url(config: &Value) -> Result<Url, String> {
    let raw = config
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| "MCP server config has no url".to_string())?;
    let normalized = normalize_mcp_server_url(raw);
    let mut url = Url::parse(&normalized)
        .map_err(|error| format!("Invalid MCP server url {raw}: {error}"))?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err(format!(
            "MCP server url must use https (or http), got {}: in {raw}",
            url.scheme()
        ));
    }
    if let Some(params) = config.get("params").and_then(Value::as_object) {
        for (key, value) in params {
            if let Some(value) = value.as_str() {
                url.query_pairs_mut().append_pair(key, value);
            }
        }
    }
    Ok(url)
}

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    value
                        .as_str()
                        .map(|text| (key.clone(), text.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
enum ServerConfig {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: Url,
        headers: BTreeMap<String, String>,
        sse: bool,
    },
}

impl ServerConfig {
    fn parse(config: &Value, get_env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let object = config
            .as_object()
            .ok_or_else(|| "MCP server config must be an object".to_string())?;
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                if object.contains_key("command") {
                    "stdio"
                } else {
                    "http"
                }
            });
        match kind {
            "stdio" => {
                let command = object
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MCP stdio config has no command".to_string())?
                    .to_string();
                Ok(Self::Stdio {
                    command,
                    args: string_array(object.get("args")),
                    env: substitute_env_in_record(&string_map(object.get("env")), get_env),
                })
            }
            "http" | "sse" => Ok(Self::Http {
                url: remote_mcp_url(config)?,
                headers: substitute_env_in_record(&string_map(object.get("headers")), get_env),
                sse: kind == "sse",
            }),
            other => Err(format!("Invalid MCP config type {other}")),
        }
    }

    fn cache_key(&self) -> String {
        match self {
            Self::Stdio {
                command,
                args,
                env,
            } => json!({"type": "stdio", "command": command, "args": args, "env": env}).to_string(),
            Self::Http { url, headers, sse } => json!({
                "type": if *sse { "sse" } else { "http" },
                "url": url.as_str(),
                "headers": headers,
            })
            .to_string(),
        }
    }
}

struct SseStream {
    stream: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buffer: String,
    pending: VecDeque<(Option<String>, String)>,
    finished: bool,
}

impl SseStream {
    fn new(response: reqwest::Response) -> Self {
        Self {
            stream: Box::pin(response.bytes_stream()),
            buffer: String::new(),
            pending: VecDeque::new(),
            finished: false,
        }
    }

    async fn next_event(&mut self) -> Result<Option<(Option<String>, String)>, String> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(Some(event));
        }
        let mut event_name: Option<String> = None;
        let mut data_lines: Vec<String> = Vec::new();
        loop {
            while let Some(index) = self.buffer.find('\n') {
                let line: String = self.buffer.drain(..=index).collect();
                let line = line.trim_end_matches(['\r', '\n']).to_string();
                if line.is_empty() {
                    if data_lines.is_empty() && event_name.is_none() {
                        continue;
                    }
                    let data = data_lines.join("\n");
                    let name = event_name.take();
                    data_lines.clear();
                    return Ok(Some((name, data)));
                }
                if line.starts_with(':') {
                    continue;
                }
                let (field, value) = match line.split_once(':') {
                    Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                    None => (line.as_str(), ""),
                };
                match field {
                    "event" => event_name = Some(value.to_string()),
                    "data" => data_lines.push(value.to_string()),
                    _ => {}
                }
            }
            if self.finished {
                if !data_lines.is_empty() {
                    return Ok(Some((event_name.take(), data_lines.join("\n"))));
                }
                return Ok(None);
            }
            match self.stream.next().await {
                Some(Ok(bytes)) => self.buffer.push_str(&String::from_utf8_lossy(&bytes)),
                Some(Err(error)) => return Err(format!("MCP SSE stream error: {error}")),
                None => self.finished = true,
            }
        }
    }
}

struct StdioConnection {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: Arc<StdMutex<String>>,
    next_id: u64,
}

impl StdioConnection {
    fn stderr_detail(&self) -> String {
        self.stderr
            .lock()
            .map(|value| value.trim().to_string())
            .unwrap_or_default()
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|error| format!("MCP stdio write failed: {error}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|error| format!("MCP stdio flush failed: {error}"))?;
        let mut buffer = String::new();
        loop {
            buffer.clear();
            let read = self
                .stdout
                .read_line(&mut buffer)
                .await
                .map_err(|error| format!("MCP stdio read failed: {error}"))?;
            if read == 0 {
                let detail = self.stderr_detail();
                let mut message = "MCP connection closed".to_string();
                if !detail.is_empty() {
                    message.push_str(&format!("\nServer stderr:\n{detail}"));
                }
                return Err(message);
            }
            let trimmed = buffer.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format_mcp_rpc_error(error));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let mut line = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        })
        .to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|error| format!("MCP stdio write failed: {error}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|error| format!("MCP stdio flush failed: {error}"))?;
        Ok(())
    }
}

fn format_mcp_rpc_error(error: &Value) -> String {
    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("MCP error");
    if error.get("code").is_some() {
        format!("MCP error {code}: {message}")
    } else {
        message.to_string()
    }
}

struct HttpConnection {
    client: reqwest::Client,
    base_url: Url,
    headers: BTreeMap<String, String>,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpConnection {
    fn apply_headers(
        &self,
        builder: reqwest::RequestBuilder,
        accept: &str,
    ) -> reqwest::RequestBuilder {
        let mut builder = builder
            .header(ACCEPT, accept)
            .header("MCP-Protocol-Version", PROTOCOL_VERSION);
        if let Some(session) = &self.session_id {
            builder = builder.header("Mcp-Session-Id", session);
        }
        for (key, value) in &self.headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(key.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                builder = builder.header(name, value);
            }
        }
        builder
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();
        let builder = self
            .client
            .post(self.base_url.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let builder = self.apply_headers(builder, "application/json, text/event-stream");
        let response = builder
            .send()
            .await
            .map_err(|error| format!("MCP HTTP request failed: {error}"))?;
        if let Some(session) = response.headers().get("mcp-session-id")
            && let Ok(text) = session.to_str()
        {
            self.session_id = Some(text.to_string());
        }
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(format!("MCP HTTP error {status}: {text}"));
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        if content_type.contains("text/event-stream") {
            return read_sse_response(response, id).await;
        }
        let value: Value = response
            .json()
            .await
            .map_err(|error| format!("MCP HTTP response error: {error}"))?;
        if let Some(error) = value.get("error") {
            return Err(format_mcp_rpc_error(error));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        })
        .to_string();
        let builder = self
            .client
            .post(self.base_url.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let builder = self.apply_headers(builder, "application/json, text/event-stream");
        let response = builder
            .send()
            .await
            .map_err(|error| format!("MCP HTTP notification failed: {error}"))?;
        if !response.status().is_success() && response.status().as_u16() != 202 {
            return Err(format!(
                "MCP HTTP notification error {}",
                response.status()
            ));
        }
        Ok(())
    }
}

async fn read_sse_response(response: reqwest::Response, expected_id: u64) -> Result<Value, String> {
    let mut stream = SseStream::new(response);
    let future = async {
        loop {
            match stream.next_event().await? {
                Some((_, data)) => {
                    let Ok(message) = serde_json::from_str::<Value>(&data) else {
                        continue;
                    };
                    if message.get("id").and_then(Value::as_u64) != Some(expected_id) {
                        continue;
                    }
                    if let Some(error) = message.get("error") {
                        return Err(format_mcp_rpc_error(error));
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                None => return Err("MCP SSE stream ended before response".to_string()),
            }
        }
    };
    tokio::time::timeout(REQUEST_TIMEOUT, future)
        .await
        .map_err(|_| "MCP request timed out".to_string())?
}

struct SseConnection {
    client: reqwest::Client,
    base_url: Url,
    endpoint: Url,
    headers: BTreeMap<String, String>,
    stream: SseStream,
    next_id: u64,
}

impl SseConnection {
    async fn connect(config: &ServerConfig) -> Result<Self, String> {
        let ServerConfig::Http { url, headers, .. } = config else {
            return Err("SSE connection needs a remote config".to_string());
        };
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| error.to_string())?;
        let mut builder = client.get(url.clone()).header(ACCEPT, "text/event-stream");
        for (key, value) in headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(key.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                builder = builder.header(name, value);
            }
        }
        let response = builder
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("MCP SSE connect error {}", response.status()));
        }
        let mut stream = SseStream::new(response);
        let endpoint = loop {
            let Some((event, data)) = stream.next_event().await? else {
                return Err("MCP SSE stream ended before endpoint event".to_string());
            };
            if event.as_deref() == Some("endpoint") || event.is_none() {
                let resolved = url
                    .join(data.trim())
                    .map_err(|error| format!("Invalid MCP SSE endpoint: {error}"))?;
                break resolved;
            }
        };
        let mut connection = Self {
            client,
            base_url: url.clone(),
            endpoint,
            headers: headers.clone(),
            stream,
            next_id: 0,
        };
        tokio::time::timeout(
            CONNECT_TIMEOUT,
            connection.request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "codebuff", "version": "1.0.0"},
                }),
            ),
        )
        .await
        .map_err(|_| "MCP initialize timed out".to_string())?
        .map_err(|error| error.to_string())?;
        connection
            .notify("notifications/initialized", json!({}))
            .await?;
        Ok(connection)
    }

    fn apply_headers(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder.header(CONTENT_TYPE, "application/json");
        for (key, value) in &self.headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(key.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                builder = builder.header(name, value);
            }
        }
        builder
    }

    async fn wait_response(&mut self, id: u64) -> Result<Value, String> {
        let future = async {
            loop {
                match self.stream.next_event().await? {
                    Some((event, data)) => {
                        if let Some(name) = event
                            && name != "message"
                        {
                            continue;
                        }
                        let Ok(message) = serde_json::from_str::<Value>(&data) else {
                            continue;
                        };
                        if message.get("id").and_then(Value::as_u64) != Some(id) {
                            continue;
                        }
                        if let Some(error) = message.get("error") {
                            return Err(format_mcp_rpc_error(error));
                        }
                        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                    }
                    None => return Err("MCP SSE stream ended".to_string()),
                }
            }
        };
        tokio::time::timeout(REQUEST_TIMEOUT, future)
            .await
            .map_err(|_| "MCP request timed out".to_string())?
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();
        let response = self
            .apply_headers(self.client.post(self.endpoint.clone()).body(body))
            .send()
            .await
            .map_err(|error| format!("MCP SSE post failed: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("MCP SSE post error {}", response.status()));
        }
        let _ = &self.base_url;
        self.wait_response(id).await
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        })
        .to_string();
        let response = self
            .apply_headers(self.client.post(self.endpoint.clone()).body(body))
            .send()
            .await
            .map_err(|error| format!("MCP SSE post failed: {error}"))?;
        if !response.status().is_success() && response.status().as_u16() != 202 {
            return Err(format!("MCP SSE post error {}", response.status()));
        }
        Ok(())
    }
}

enum Connection {
    Stdio(StdioConnection),
    Http(HttpConnection),
    Sse(SseConnection),
}

impl Connection {
    async fn connect(config: &ServerConfig) -> Result<Self, String> {
        match config {
            ServerConfig::Stdio { command, args, env } => {
                let mut process = Command::new(command);
                process.args(args).stdin(std::process::Stdio::piped());
                process.stdout(std::process::Stdio::piped());
                process.stderr(std::process::Stdio::piped());
                process.kill_on_drop(true);
                for (key, value) in env {
                    process.env(key, value);
                }
                let mut child = process.spawn().map_err(|error| {
                    let command_str = std::iter::once(command.as_str())
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!(
                        "{error}. Failed to start MCP server via `{command_str}`. Ensure the command is installed and runnable (e.g. an up-to-date node/npm/npx, or python/uvx) and that any required env vars are set."
                    )
                })?;
                let stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| "MCP stdio has no stdin".to_string())?;
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| "MCP stdio has no stdout".to_string())?;
                let stderr = Arc::new(StdMutex::new(String::new()));
                if let Some(mut child_stderr) = child.stderr.take() {
                    let capture = stderr.clone();
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 1024];
                        loop {
                            match child_stderr.read(&mut buffer).await {
                                Ok(0) | Err(_) => break,
                                Ok(read) => {
                                    let chunk = String::from_utf8_lossy(&buffer[..read]);
                                    if let Ok(mut stderr) = capture.lock() {
                                        let remaining = STDERR_BUFFER_CAP.saturating_sub(stderr.len());
                                        if remaining > 0 {
                                            stderr.push_str(
                                                &chunk.chars().take(remaining).collect::<String>(),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                let mut connection = StdioConnection {
                    _child: child,
                    stdin,
                    stdout: BufReader::new(stdout),
                    stderr,
                    next_id: 0,
                };
                let initialize = tokio::time::timeout(
                    CONNECT_TIMEOUT,
                    connection.request(
                        "initialize",
                        json!({
                            "protocolVersion": PROTOCOL_VERSION,
                            "capabilities": {},
                            "clientInfo": {"name": "codebuff", "version": "1.0.0"},
                        }),
                    ),
                )
                .await
                .map_err(|_| "MCP initialize timed out".to_string())?
                .map_err(|error| {
                    let detail = connection.stderr_detail();
                    let command_str = std::iter::once(command.as_str())
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let mut message = format!(
                        "{error}. Failed to start MCP server via `{command_str}`. Ensure the command is installed and runnable (e.g. an up-to-date node/npm/npx, or python/uvx) and that any required env vars are set."
                    );
                    if !detail.is_empty() {
                        message.push_str(&format!("\nServer stderr:\n{detail}"));
                    }
                    message
                })?;
                let _ = initialize;
                connection
                    .notify("notifications/initialized", json!({}))
                    .await
                    .map_err(|error| {
                        let detail = connection.stderr_detail();
                        let mut message = error;
                        if !detail.is_empty() {
                            message.push_str(&format!("\nServer stderr:\n{detail}"));
                        }
                        message
                    })?;
                Ok(Self::Stdio(connection))
            }
            ServerConfig::Http { url, headers, sse } => {
                let result = if *sse {
                    SseConnection::connect(config).await.map(Self::Sse)
                } else {
                    let client = reqwest::Client::builder()
                        .connect_timeout(CONNECT_TIMEOUT)
                        .build()
                        .map_err(|error| error.to_string());
                    match client {
                        Ok(client) => {
                            let mut connection = HttpConnection {
                                client,
                                base_url: url.clone(),
                                headers: headers.clone(),
                                session_id: None,
                                next_id: 0,
                            };
                            match tokio::time::timeout(
                                CONNECT_TIMEOUT,
                                connection.request(
                                    "initialize",
                                    json!({
                                        "protocolVersion": PROTOCOL_VERSION,
                                        "capabilities": {},
                                        "clientInfo": {"name": "codebuff", "version": "1.0.0"},
                                    }),
                                ),
                            )
                            .await
                            {
                                Ok(Ok(_)) => match connection
                                    .notify("notifications/initialized", json!({}))
                                    .await
                                {
                                    Ok(()) => Ok(Self::Http(connection)),
                                    Err(error) => Err(error),
                                },
                                Ok(Err(error)) => Err(error),
                                Err(_) => Err("MCP initialize timed out".to_string()),
                            }
                        }
                        Err(error) => Err(error),
                    }
                };
                result.map_err(|error| {
                    format!("{error}. Failed to connect to MCP server at {}.", url.as_str())
                })
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let future = async {
            match self {
                Self::Stdio(connection) => connection.request(method, params).await,
                Self::Http(connection) => connection.request(method, params).await,
                Self::Sse(connection) => connection.request(method, params).await,
            }
        };
        tokio::time::timeout(REQUEST_TIMEOUT, future)
            .await
            .map_err(|_| "MCP request timed out".to_string())?
    }
}

type ConnectionCache = BTreeMap<String, Arc<AsyncMutex<Connection>>>;

fn connection_cache() -> &'static AsyncMutex<ConnectionCache> {
    static CACHE: OnceLock<AsyncMutex<ConnectionCache>> = OnceLock::new();
    CACHE.get_or_init(|| AsyncMutex::new(BTreeMap::new()))
}

fn list_cache() -> &'static AsyncMutex<BTreeMap<String, Vec<McpToolDefinition>>> {
    static CACHE: OnceLock<AsyncMutex<BTreeMap<String, Vec<McpToolDefinition>>>> = OnceLock::new();
    CACHE.get_or_init(|| AsyncMutex::new(BTreeMap::new()))
}

async fn get_connection(config: &ServerConfig) -> Result<Arc<AsyncMutex<Connection>>, String> {
    let key = config.cache_key();
    {
        let cache = connection_cache().lock().await;
        if let Some(connection) = cache.get(&key) {
            return Ok(connection.clone());
        }
    }
    let connection = Connection::connect(config).await?;
    let mut cache = connection_cache().lock().await;
    if let Some(existing) = cache.get(&key) {
        return Ok(existing.clone());
    }
    let shared = Arc::new(AsyncMutex::new(connection));
    cache.insert(key, shared.clone());
    Ok(shared)
}

struct ListedPage {
    tools: Vec<McpToolDefinition>,
    next_cursor: Option<String>,
}

fn parse_tools_page(result: &Value) -> Result<ListedPage, String> {
    let Some(tools) = result.get("tools").and_then(Value::as_array) else {
        return Ok(ListedPage {
            tools: Vec::new(),
            next_cursor: result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    };
    let mut parsed = Vec::new();
    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        parsed.push(McpToolDefinition {
            name: name.to_string(),
            description: tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            input_schema: tool
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object"})),
        });
    }
    Ok(ListedPage {
        tools: parsed,
        next_cursor: result
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

async fn list_page(
    connection: &Arc<AsyncMutex<Connection>>,
    cursor: Option<&str>,
) -> Result<ListedPage, String> {
    let params = match cursor {
        Some(cursor) => json!({"cursor": cursor}),
        None => json!({}),
    };
    let result = connection.lock().await.request("tools/list", params).await?;
    parse_tools_page(&result)
}

/// Every page of a server's `tools/list`, with the reference limits.
pub async fn list_mcp_tools(config: &Value) -> Result<Vec<McpToolDefinition>, String> {
    let config = ServerConfig::parse(config, &env_value)?;
    let key = config.cache_key();
    if let Some(tools) = list_cache().lock().await.get(&key).cloned() {
        return Ok(tools);
    }
    let result = async {
        let connection = get_connection(&config).await?;
        let first = list_page(&connection, None).await?;
        let first_len = first.tools.len();
        let mut tools = first.tools;
        let mut names: std::collections::BTreeSet<String> =
            tools.iter().map(|tool| tool.name.clone()).collect();
        let mut followed: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        let mut cursor = first.next_cursor;
        for _page in 1..MCP_LIST_TOOLS_MAX_PAGES {
            let Some(current_cursor) = cursor.clone() else {
                break;
            };
            if followed.contains(&current_cursor) || tools.len() >= MCP_LIST_TOOLS_MAX {
                break;
            }
            followed.insert(current_cursor.clone());
            let next = list_page(&connection, Some(&current_cursor)).await?;
            let mut added = 0;
            for tool in next.tools {
                if names.insert(tool.name.clone()) {
                    tools.push(tool);
                    added += 1;
                }
            }
            if added == 0 {
                break;
            }
            cursor = next.next_cursor;
        }
        tools.truncate(first_len.max(MCP_LIST_TOOLS_MAX));
        Ok::<_, String>(tools)
    }
    .await;
    if let Ok(tools) = &result {
        list_cache().lock().await.insert(key, tools.clone());
    }
    result
}

/// Convert MCP tool-result content blocks into tool output parts.
pub fn mcp_content_to_tool_result_outputs(content: &Value) -> Vec<ToolOutputPart> {
    let Some(items) = content.as_array() else {
        return Vec::new();
    };
    let mut outputs = Vec::new();
    for item in items {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                outputs.push(ToolOutputPart::Json(json!(text)));
            }
            "audio" | "image" => {
                let data = item.get("data").and_then(Value::as_str).unwrap_or("");
                let media_type = item
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                outputs.push(ToolOutputPart::Media {
                    data: data.to_string(),
                    media_type: media_type.to_string(),
                });
            }
            "resource" => {
                let resource = item.get("resource").cloned().unwrap_or(Value::Null);
                if let Some(text) = resource.get("text").and_then(Value::as_str) {
                    outputs.push(ToolOutputPart::Json(json!(text)));
                    continue;
                }
                let mime_type = resource
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                let data = resource
                    .get("blob")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if mime_type.starts_with("image/") {
                    outputs.push(ToolOutputPart::Media {
                        data: data.to_string(),
                        media_type: mime_type.to_string(),
                    });
                    continue;
                }
                let uri = resource.get("uri").and_then(Value::as_str).unwrap_or("");
                let bytes = (data.chars().count() as f64 * 3.0 / 4.0).round() as u64;
                outputs.push(ToolOutputPart::Json(json!(format!(
                    "[Binary resource {uri}: {mime_type}, ~{bytes} bytes, not displayable]"
                ))));
            }
            _ => {
                let value = match item.get("uri").and_then(Value::as_str) {
                    Some(uri) => uri.to_string(),
                    None => serde_json::to_string(item).unwrap_or_default(),
                };
                outputs.push(ToolOutputPart::Json(json!(value)));
            }
        }
    }
    outputs
}

/// Call one MCP tool and map its content to tool output parts.
pub async fn call_mcp_tool(
    config: &Value,
    tool_name: &str,
    arguments: &Value,
) -> Result<Vec<ToolOutputPart>, String> {
    let config = ServerConfig::parse(config, &env_value)?;
    let connection = get_connection(&config).await?;
    let result = connection
        .lock()
        .await
        .request(
            "tools/call",
            json!({"name": tool_name, "arguments": arguments}),
        )
        .await?;
    Ok(mcp_content_to_tool_result_outputs(
        result.get("content").unwrap_or(&Value::Null),
    ))
}

/// One MCP tool binding: the config and original server/tool names to call.
#[derive(Debug, Clone)]
pub struct McpBinding {
    pub config: Value,
    pub server: String,
    pub tool: String,
}

/// Loaded MCP tool definitions and their call bindings.
#[derive(Debug, Clone, Default)]
pub struct McpRuntime {
    pub definitions: BTreeMap<String, Value>,
    pub bindings: BTreeMap<String, McpBinding>,
}

fn fallback_exposed_name(exposed: &str, raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let prefix: String = exposed.chars().take(55).collect();
    format!("{prefix}_{}", &digest[..8])
}

/// Load tool definitions from every configured MCP server. A failed server
/// disables only its own tools.
pub async fn load_mcp_runtime(mcp_servers: &Value, tool_names: &[String]) -> McpRuntime {
    let mut runtime = McpRuntime::default();
    let Some(servers) = mcp_servers.as_object() else {
        return runtime;
    };
    let requested = requested_mcp_tools_by_server(tool_names);
    for (server_name, config) in servers {
        let allowed = requested.get(server_name);
        let Ok(tools) = list_mcp_tools(config).await else {
            continue;
        };
        for tool in tools {
            if let Some(allowed) = allowed
                && !allowed.iter().any(|name| name == &tool.name)
            {
                continue;
            }
            let raw = format!("{server_name}{MCP_TOOL_SEPARATOR}{}", tool.name);
            let mut exposed = mcp_exposed_tool_name(server_name, &tool.name);
            if exposed != raw && runtime.definitions.contains_key(&exposed) {
                exposed = fallback_exposed_name(&exposed, &raw);
            }
            let mut definition = serde_json::Map::new();
            definition.insert("inputSchema".to_string(), tool.input_schema.clone());
            definition.insert("endsAgentStep".to_string(), json!(true));
            definition.insert("description".to_string(), json!(tool.description));
            if exposed != raw {
                definition.insert(
                    "mcpOrigin".to_string(),
                    json!({"server": server_name, "tool": tool.name}),
                );
            }
            runtime
                .definitions
                .insert(exposed.clone(), Value::Object(definition));
            runtime.bindings.insert(
                exposed,
                McpBinding {
                    config: config.clone(),
                    server: server_name.clone(),
                    tool: tool.name,
                },
            );
        }
    }
    runtime
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn server_urls_get_missing_schemes_and_loopback_http() {
        assert_eq!(
            normalize_mcp_server_url("example.com/mcp"),
            "https://example.com/mcp"
        );
        assert_eq!(
            normalize_mcp_server_url("localhost:3000/mcp"),
            "http://localhost:3000/mcp"
        );
        assert_eq!(
            normalize_mcp_server_url("//example.com/sse"),
            "https://example.com/sse"
        );
        assert_eq!(
            normalize_mcp_server_url("javascript:alert(1)"),
            "javascript:alert(1)"
        );
        assert!(is_mcp_server_address("http://example.com/mcp"));
        assert!(is_mcp_server_address("localhost:3845/mcp"));
        assert!(!is_mcp_server_address("npx -y server"));
        let url = remote_mcp_url(&json!({
            "url": "example.com/mcp?x=1",
            "params": {"token": "abc", "x": "2"}
        }))
        .unwrap();
        assert_eq!(url.host_str(), Some("example.com"));
        assert_eq!(url.query_pairs().count(), 2);
        assert!(remote_mcp_url(&json!({"url": "ftp://example.com/mcp"})).is_err());
    }

    #[test]
    fn env_substitution_matches_reference_shape() {
        let get = |key: &str| (key == "TOKEN").then(|| "secret".to_string());
        assert_eq!(substitute_env_in_value("Bearer $TOKEN", &get), "Bearer secret");
        assert_eq!(substitute_env_in_value("$MISSING/x", &get), "$MISSING/x");
    }

    #[test]
    fn content_mapping_keeps_text_as_text_and_images_as_media() {
        let outputs = mcp_content_to_tool_result_outputs(&json!([
            {"type": "text", "text": "hello"},
            {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"},
            {"type": "audio", "data": "AA==", "mimeType": "audio/wav"},
            {"type": "resource", "resource": {"uri": "file:///notes.txt", "text": "Resource 1"}},
            {"type": "resource", "resource": {"uri": "file:///logo.png", "mimeType": "image/png", "blob": "aGVsbG8="}},
            {"type": "resource", "resource": {"uri": "file:///a.gz", "mimeType": "application/gzip", "blob": "aGVsbG8="}},
            {"type": "weird", "uri": "https://example.test/x"}
        ]));
        assert_eq!(outputs.len(), 7);
        assert_eq!(outputs[0], ToolOutputPart::Json(json!("hello")));
        assert!(matches!(&outputs[1], ToolOutputPart::Media { media_type, .. } if media_type == "image/png"));
        assert!(matches!(&outputs[2], ToolOutputPart::Media { media_type, .. } if media_type == "audio/wav"));
        assert_eq!(outputs[3], ToolOutputPart::Json(json!("Resource 1")));
        assert!(matches!(&outputs[4], ToolOutputPart::Media { .. }));
        match &outputs[5] {
            ToolOutputPart::Json(value) => {
                let text = value.as_str().unwrap();
                assert!(text.contains("application/gzip"));
                assert!(text.contains("not displayable"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            outputs[6],
            ToolOutputPart::Json(json!("https://example.test/x"))
        );
    }

    #[test]
    fn tool_pages_parse_and_keep_cursor() {
        let page = parse_tools_page(&json!({
            "tools": [{"name": "a", "description": "A", "inputSchema": {"type": "object"}}],
            "nextCursor": "next"
        }))
        .unwrap();
        assert_eq!(page.tools.len(), 1);
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
        let empty = parse_tools_page(&json!({})).unwrap();
        assert!(empty.tools.is_empty());
        assert_eq!(empty.next_cursor, None);
    }
}
