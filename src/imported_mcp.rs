//! Resolve an imported MCP connector from the user's own `~/.agents/mcp.json`.
//! Ported from `cli/src/utils/imported-mcp.ts`.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::setup_import::{SetupImportMcp, SetupImportSource, mcp_config, regular_text};
use crate::setup_import_local::{
    KeyringVault, SecretVault, resolve_imported_mcp, same_imported_mcp,
};

fn setup_mcp_from_request(request: &Value) -> Result<SetupImportMcp, String> {
    let Some(object) = request.as_object() else {
        return Err("Connector configuration changed.".to_string());
    };
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("http");
    if kind == "sse" {
        return Err("Connector configuration changed.".to_string());
    }
    if kind == "http"
        && object
            .get("params")
            .and_then(Value::as_object)
            .is_some_and(|params| !params.is_empty())
    {
        return Err("Connector configuration changed.".to_string());
    }
    let mut config = Map::new();
    if kind == "stdio" {
        for key in ["type", "command", "args", "env"] {
            if let Some(value) = object.get(key) {
                config.insert(key.to_string(), value.clone());
            }
        }
        return mcp_config(&Value::Object(config), SetupImportSource::Claude)
            .map_err(|_| "Connector configuration changed.".to_string());
    }
    config.insert("type".to_string(), json!("http"));
    for key in ["url", "headers"] {
        if let Some(value) = object.get(key) {
            config.insert(key.to_string(), value.clone());
        }
    }
    mcp_config(&Value::Object(config), SetupImportSource::Claude)
        .map_err(|_| "Connector configuration changed.".to_string())
}

fn setup_mcp_to_request(config: &SetupImportMcp) -> Value {
    match config {
        SetupImportMcp::Stdio { command, args, env } => {
            let env: Map<String, Value> = env
                .iter()
                .map(|(key, value)| (key.clone(), json!(value)))
                .collect();
            json!({
                "type": "stdio",
                "command": command,
                "args": args,
                "env": Value::Object(env)
            })
        }
        SetupImportMcp::Http { url, headers } => {
            let headers: Map<String, Value> = headers
                .iter()
                .map(|(key, value)| (key.clone(), json!(value)))
                .collect();
            json!({
                "type": "http",
                "url": url,
                "params": {},
                "headers": Value::Object(headers)
            })
        }
    }
}

pub fn resolve_cli_imported_mcp_with_vault(
    request: &Value,
    vault: &dyn SecretVault,
) -> Result<Value, String> {
    let config = setup_mcp_from_request(request)?;
    let path = PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(".agents")
        .join("mcp.json");
    let raw = regular_text(&path, 1_048_576)
        .ok()
        .flatten();
    let Some(raw) = raw else {
        return Err("The imported connector needs review on this computer.".to_string());
    };
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|_| "The imported connector needs review on this computer.".to_string())?;
    let servers = parsed
        .get("mcpServers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, entry) in servers {
        let Ok(stored) = mcp_config(&entry, SetupImportSource::Claude) else {
            continue;
        };
        if !same_imported_mcp(&stored, &config) {
            continue;
        }
        let resolved = resolve_imported_mcp(&name, &config, vault)
            .map_err(|_| "This connector credential is unavailable on this computer.".to_string())?;
        let mut value = setup_mcp_to_request(&resolved);
        if value.get("type").and_then(Value::as_str) == Some("http")
            && let Some(object) = value.as_object_mut()
        {
            object.insert("params".to_string(), json!({}));
        }
        return Ok(value);
    }
    Err("The imported connector needs review on this computer.".to_string())
}

pub fn resolve_cli_imported_mcp(request: &Value) -> Result<Value, String> {
    resolve_cli_imported_mcp_with_vault(request, &KeyringVault)
}
