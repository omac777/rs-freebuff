//! `mcp.json` loading, ported from `sdk/src/agents/load-mcp-config.ts` and
//! `common/src/types/mcp.ts`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const MCP_CONFIG_FILE_NAME: &str = "mcp.json";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedMcpConfig {
    pub mcp_servers: BTreeMap<String, Value>,
    pub source_file_path: String,
}

fn string_map(value: &Value, field: &str, server: &str) -> Result<Map<String, Value>, String> {
    let Some(object) = value.as_object() else {
        return Err(format!("mcpServers.{server}.{field}: Expected object"));
    };
    let mut out = Map::new();
    for (key, item) in object {
        let Some(text) = item.as_str() else {
            return Err(format!(
                "mcpServers.{server}.{field}.{key}: Expected string"
            ));
        };
        out.insert(key.clone(), Value::String(text.to_string()));
    }
    Ok(out)
}

fn parse_remote_server(server: &str, object: &Map<String, Value>) -> Result<Option<Value>, String> {
    let mut normalized = Map::new();
    let kind = match object.get("type") {
        None => "http",
        Some(Value::String(kind)) if kind == "http" || kind == "sse" => kind.as_str(),
        Some(Value::String(other)) => {
            return Err(format!(
                "mcpServers.{server}.type: Expected 'http' or 'sse', received '{other}'"
            ));
        }
        Some(_) => return Err(format!("mcpServers.{server}.type: Expected string")),
    };
    let Some(url) = object.get("url") else {
        return Ok(None);
    };
    let Some(url) = url.as_str() else {
        return Err(format!("mcpServers.{server}.url: Expected string"));
    };
    for key in object.keys() {
        if !["type", "url", "params", "headers"].contains(&key.as_str()) {
            return Err(format!("mcpServers.{server}.{key}: Unrecognized key"));
        }
    }
    normalized.insert("type".to_string(), json!(kind));
    normalized.insert("url".to_string(), json!(url));
    let params = match object.get("params") {
        Some(value) => string_map(value, "params", server)?,
        None => Map::new(),
    };
    let headers = match object.get("headers") {
        Some(value) => string_map(value, "headers", server)?,
        None => Map::new(),
    };
    normalized.insert("params".to_string(), Value::Object(params));
    normalized.insert("headers".to_string(), Value::Object(headers));
    Ok(Some(Value::Object(normalized)))
}

fn parse_stdio_server(server: &str, object: &Map<String, Value>) -> Result<Option<Value>, String> {
    let Some(command) = object.get("command") else {
        return Ok(None);
    };
    let Some(command) = command.as_str() else {
        return Err(format!("mcpServers.{server}.command: Expected string"));
    };
    let kind = match object.get("type") {
        None => "stdio",
        Some(Value::String(kind)) if kind == "stdio" => "stdio",
        Some(Value::String(other)) => {
            return Err(format!(
                "mcpServers.{server}.type: Expected 'stdio', received '{other}'"
            ));
        }
        Some(_) => return Err(format!("mcpServers.{server}.type: Expected string")),
    };
    for key in object.keys() {
        if !["type", "command", "args", "env"].contains(&key.as_str()) {
            return Err(format!("mcpServers.{server}.{key}: Unrecognized key"));
        }
    }
    let args = match object.get("args") {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            let mut args = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(format!("mcpServers.{server}.args: Expected string"));
                };
                args.push(Value::String(text.to_string()));
            }
            args
        }
        Some(_) => return Err(format!("mcpServers.{server}.args: Expected array")),
    };
    let env = match object.get("env") {
        Some(value) => string_map(value, "env", server)?,
        None => Map::new(),
    };
    let mut normalized = Map::new();
    normalized.insert("type".to_string(), json!(kind));
    normalized.insert("command".to_string(), json!(command));
    normalized.insert("args".to_string(), Value::Array(args));
    normalized.insert("env".to_string(), Value::Object(env));
    Ok(Some(Value::Object(normalized)))
}

fn parse_server(server: &str, config: &Value) -> Result<Value, String> {
    let Some(object) = config.as_object() else {
        return Err(format!("mcpServers.{server}: Expected object"));
    };
    // Union order matches the reference: remote schema first, then stdio.
    if let Some(value) = parse_remote_server(server, object)? {
        return Ok(value);
    }
    if let Some(value) = parse_stdio_server(server, object)? {
        return Ok(value);
    }
    Err(format!(
        "mcpServers.{server}: Invalid input: expected remote or stdio server"
    ))
}

fn resolve_mcp_env(
    env: &Map<String, Value>,
    server_name: &str,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Result<Map<String, Value>, String> {
    let mut resolved = Map::new();
    for (key, value) in env {
        let Some(text) = value.as_str() else {
            return Err(format!("mcpServers.{server_name}.env.{key}: Expected string"));
        };
        if let Some(variable) = text.strip_prefix('$') {
            let Some(env_value) = get_env(variable) else {
                return Err(format!(
                    "Missing environment variable '{variable}' required by MCP server '{server_name}' in mcp.json"
                ));
            };
            resolved.insert(key.clone(), Value::String(env_value));
        } else {
            resolved.insert(key.clone(), Value::String(text.to_string()));
        }
    }
    Ok(resolved)
}

fn resolve_config_env(
    config: &mut BTreeMap<String, Value>,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    for (server_name, server_config) in config.iter_mut() {
        let Some(object) = server_config.as_object_mut() else {
            continue;
        };
        if !object.contains_key("command") {
            continue;
        }
        let Some(env) = object.get("env").and_then(Value::as_object).cloned() else {
            continue;
        };
        let resolved = resolve_mcp_env(&env, server_name, get_env)?;
        object.insert("env".to_string(), Value::Object(resolved));
    }
    Ok(())
}

/// Parse one `mcp.json` document and resolve its `$VAR` environment references.
pub fn parse_mcp_file(
    raw: &Value,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, Value>, String> {
    let Some(object) = raw.as_object() else {
        return Err("Expected object".to_string());
    };
    let Some(servers_value) = object.get("mcpServers") else {
        return Ok(BTreeMap::new());
    };
    let Some(servers) = servers_value.as_object() else {
        return Err("mcpServers: Expected object".to_string());
    };
    let mut parsed = BTreeMap::new();
    for (name, config) in servers {
        parsed.insert(name.clone(), parse_server(name, config)?);
    }
    resolve_config_env(&mut parsed, get_env)?;
    Ok(parsed)
}

/// Default directories searched for `mcp.json`: project, parent, home.
pub fn default_mcp_config_dirs(cwd: &Path, home_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![cwd.join(".agents")];
    if let Some(parent) = cwd.parent() {
        dirs.push(parent.join(".agents"));
    }
    if let Some(home) = home_dir {
        dirs.push(home.join(".agents"));
    }
    dirs
}

fn merge_one_config(
    config_path: &Path,
    get_env: &dyn Fn(&str) -> Option<String>,
    verbose: bool,
    merged: &mut LoadedMcpConfig,
) {
    let content = match std::fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            if verbose {
                eprintln!(
                    "Error loading mcp.json from {}: {error}",
                    config_path.display()
                );
            }
            return;
        }
    };
    let raw: Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            if verbose {
                eprintln!(
                    "Error loading mcp.json from {}: {error}",
                    config_path.display()
                );
            }
            return;
        }
    };
    let servers = match parse_mcp_file(&raw, get_env) {
        Ok(servers) => servers,
        Err(error) => {
            if verbose {
                if error.starts_with("Missing environment variable") {
                    eprintln!("{error}");
                } else {
                    eprintln!("Invalid mcp.json at {}: {error}", config_path.display());
                }
            }
            return;
        }
    };
    let has_servers = !servers.is_empty();
    for (name, config) in servers {
        merged.mcp_servers.insert(name, config);
    }
    if has_servers {
        merged.source_file_path = config_path.to_string_lossy().into_owned();
    }
}

/// Load `mcp.json` synchronously from the given directories. Later directories
/// override earlier ones. Invalid files are skipped (and printed when verbose).
pub fn load_mcp_config_sync(
    config_dirs: &[PathBuf],
    get_env: &dyn Fn(&str) -> Option<String>,
    verbose: bool,
) -> LoadedMcpConfig {
    let mut merged = LoadedMcpConfig::default();
    for dir in config_dirs {
        let config_path = dir.join(MCP_CONFIG_FILE_NAME);
        merge_one_config(&config_path, get_env, verbose, &mut merged);
    }
    merged
}

/// Load `mcp.json` asynchronously from the given directories.
pub async fn load_mcp_config(
    config_dirs: &[PathBuf],
    get_env: &dyn Fn(&str) -> Option<String>,
    verbose: bool,
) -> LoadedMcpConfig {
    load_mcp_config_sync(config_dirs, get_env, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "freebuff-mcp-config-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn parses_both_server_shapes_and_fills_defaults() {
        let raw = json!({
            "mcpServers": {
                "local": {"command": "npx", "env": {"TOKEN": "$NOTION_TOKEN", "PLAIN": "x"}},
                "remote": {"url": "https://example.test/mcp", "headers": {"Authorization": "Bearer x"}},
                "legacy": {"type": "sse", "url": "https://example.test/sse"}
            }
        });
        let env = |key: &str| (key == "NOTION_TOKEN").then(|| "secret".to_string());
        let servers = parse_mcp_file(&raw, &env).unwrap();
        assert_eq!(servers["local"]["type"], "stdio");
        assert_eq!(servers["local"]["args"], json!([]));
        assert_eq!(servers["local"]["env"]["TOKEN"], "secret");
        assert_eq!(servers["local"]["env"]["PLAIN"], "x");
        assert_eq!(servers["remote"]["type"], "http");
        assert_eq!(servers["remote"]["params"], json!({}));
        assert_eq!(servers["legacy"]["type"], "sse");
    }

    #[test]
    fn missing_env_and_bad_shapes_are_errors() {
        let raw = json!({"mcpServers": {"s": {"command": "x", "env": {"K": "$MISSING"}}}});
        let error = parse_mcp_file(&raw, &|_| None).unwrap_err();
        assert!(error.contains("Missing environment variable 'MISSING'"));
        for bad in [
            json!({"mcpServers": {"s": {}}}),
            json!({"mcpServers": {"s": {"command": "x", "url": "https://e.test"}}}),
            json!({"mcpServers": {"s": {"url": "https://e.test", "command": "x"}}}),
            json!({"mcpServers": {"s": {"url": 5}}}),
            json!({"mcpServers": {"s": {"command": "x", "args": [1]}}}),
            json!({"mcpServers": []}),
        ] {
            assert!(parse_mcp_file(&bad, &|_| Some("v".to_string())).is_err(), "{bad}");
        }
    }

    #[test]
    fn later_directories_override_earlier_ones_and_bad_files_are_skipped() {
        let root = temp_dir("merge");
        let project = root.join("project/.agents");
        let home = root.join("home/.agents");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            project.join("mcp.json"),
            r#"{"mcpServers":{"a":{"command":"project"},"b":{"command":"b"}}}"#,
        )
        .unwrap();
        std::fs::write(
            home.join("mcp.json"),
            r#"{"mcpServers":{"a":{"command":"home"}}}"#,
        )
        .unwrap();
        let dirs = vec![project.clone(), home.clone()];
        let loaded = load_mcp_config_sync(&dirs, &|_| None, false);
        assert_eq!(loaded.mcp_servers["a"]["command"], "home");
        assert_eq!(loaded.mcp_servers["b"]["command"], "b");
        assert_eq!(loaded.source_file_path, home.join("mcp.json").to_string_lossy());
        std::fs::write(project.join("mcp.json"), "{bad").unwrap();
        let loaded = load_mcp_config_sync(&dirs, &|_| None, false);
        assert_eq!(loaded.source_file_path, home.join("mcp.json").to_string_lossy());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn default_dirs_put_project_before_home() {
        let cwd = Path::new("/work/repo/src");
        let dirs = default_mcp_config_dirs(cwd, Some(Path::new("/home/u")));
        assert_eq!(dirs[0], PathBuf::from("/work/repo/src/.agents"));
        assert_eq!(dirs[1], PathBuf::from("/work/repo/.agents"));
        assert_eq!(dirs[2], PathBuf::from("/home/u/.agents"));
    }
}
