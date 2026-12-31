//! MCP tool naming, authorization, and tool data loading, ported from
//! `packages/agent-runtime/src/mcp.ts` and `mcp-constants.ts`.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const MCP_TOOL_SEPARATOR: &str = "__";

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn legacy_valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The tool name the model sees for one MCP tool.
pub fn mcp_exposed_tool_name(server: &str, tool: &str) -> String {
    let raw = format!("{server}{MCP_TOOL_SEPARATOR}{tool}");
    if legacy_valid_tool_name(&raw) {
        return raw;
    }
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if valid_tool_name(&cleaned) {
        return cleaned;
    }
    let hash: String = sha256_hex(&raw).chars().take(8).collect();
    let prefix: String = cleaned.chars().take(55).collect();
    format!("{prefix}_{hash}")
}

/// Parse `<mcpServer>/<toolName>` entries from an agent's tool names.
pub fn requested_mcp_tools_by_server(
    tool_names: &[String],
) -> BTreeMap<String, Vec<String>> {
    let mut requested: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in tool_names {
        let Some((server, tool)) = name.split_once('/') else {
            continue;
        };
        if server.is_empty() {
            continue;
        }
        requested
            .entry(server.to_string())
            .or_default()
            .push(tool.to_string());
    }
    requested
}

/// Call-time authorization check for an MCP tool target.
pub fn is_mcp_tool_allowed(
    target: Option<(&str, &str)>,
    mcp_servers: &Value,
    tool_names: &[String],
) -> bool {
    let Some((server, tool)) = target else {
        return false;
    };
    let configured = mcp_servers
        .as_object()
        .is_some_and(|servers| servers.contains_key(server));
    if !configured {
        return false;
    }
    match requested_mcp_tools_by_server(tool_names).get(server) {
        None => true,
        Some(allowed) => allowed.iter().any(|name| name == tool),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Loads the tool list for one MCP server. `allowed_tools` is the per-server
/// allowlist from the agent's tool names, when there is one.
pub type McpToolDataRequester<'a> = dyn FnMut(
        &str,
        &Value,
        Option<&[String]>,
    ) -> Result<Vec<McpToolDefinition>, String>
    + 'a;

/// Load tool definitions from every configured MCP server into `write_to`.
/// A failed server disables only its own tools.
pub fn get_mcp_tool_data(
    tool_names: &[String],
    mcp_servers: &Value,
    write_to: &mut BTreeMap<String, Value>,
    request_mcp_tool_data: &mut McpToolDataRequester<'_>,
) {
    let requested_tools = requested_mcp_tools_by_server(tool_names);
    let Some(servers) = mcp_servers.as_object() else {
        return;
    };
    for (server_name, config) in servers {
        let allowed_tools = requested_tools.get(server_name);
        let Ok(tools) = request_mcp_tool_data(
            server_name,
            config,
            allowed_tools.map(Vec::as_slice),
        ) else {
            continue;
        };
        for tool in tools {
            if let Some(allowed) = allowed_tools
                && !allowed.iter().any(|name| name == &tool.name)
            {
                continue;
            }
            let raw = format!("{server_name}{MCP_TOOL_SEPARATOR}{}", tool.name);
            let mut exposed = mcp_exposed_tool_name(server_name, &tool.name);
            if exposed != raw && write_to.contains_key(&exposed) {
                let full_hash = sha256_hex(&raw);
                let prefix: String = exposed.chars().take(55).collect();
                exposed = format!(
                    "{prefix}_{}",
                    full_hash.chars().take(8).collect::<String>()
                );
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
            write_to.insert(exposed, Value::Object(definition));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposed_names_stay_legal_and_stable() {
        assert_eq!(mcp_exposed_tool_name("supabase", "list_tables"), "supabase__list_tables");
        let sanitized = mcp_exposed_tool_name("my.server", "do:it");
        assert_eq!(sanitized, "my_server__do_it");
        let long_server = "a".repeat(60);
        let long = mcp_exposed_tool_name(&long_server, "tool");
        assert_eq!(long.len(), 64);
        assert!(valid_tool_name(&long));
        // Same input gives the same name.
        assert_eq!(long, mcp_exposed_tool_name(&long_server, "tool"));
    }

    #[test]
    fn allowlists_and_server_configuration() {
        let tools = vec![
            "read_files".to_string(),
            "supabase/list_tables".to_string(),
        ];
        let map = requested_mcp_tools_by_server(&tools);
        assert_eq!(map.get("supabase").unwrap(), &vec!["list_tables".to_string()]);
        let servers = json!({"supabase": {}, "other": {}});
        assert!(!is_mcp_tool_allowed(None, &servers, &tools));
        assert!(is_mcp_tool_allowed(Some(("supabase", "list_tables")), &servers, &tools));
        assert!(!is_mcp_tool_allowed(Some(("supabase", "drop_table")), &servers, &tools));
        assert!(is_mcp_tool_allowed(Some(("other", "anything")), &servers, &tools));
        assert!(!is_mcp_tool_allowed(Some(("missing", "x")), &servers, &tools));
    }

    #[test]
    fn loads_tools_and_records_origins() {
        let mut write_to = BTreeMap::new();
        let servers = json!({"my.server": {}});
        let mut request = |_server: &str, _config: &Value, allowed: Option<&[String]>| {
            assert!(allowed.is_none());
            Ok(vec![McpToolDefinition {
                name: "do:it".to_string(),
                description: "Does it".to_string(),
                input_schema: json!({"type": "object"}),
            }])
        };
        get_mcp_tool_data(&[], &servers, &mut write_to, &mut request);
        let definition = write_to.get("my_server__do_it").unwrap();
        assert_eq!(definition["endsAgentStep"], true);
        assert_eq!(definition["mcpOrigin"]["server"], "my.server");
    }
}
