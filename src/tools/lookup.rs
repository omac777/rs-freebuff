//! `lookup_agent_info` tool handler, ported from
//! `packages/agent-runtime/src/tools/handlers/tool/lookup-agent-info.ts`.

use serde_json::{Map, Value, json};

use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_template::AgentTemplate;

use super::{ToolError, ToolOutputPart};

pub const LOOKUP_AGENT_INFO_DESCRIPTION: &str = "Retrieve information about an agent by ID for proper spawning. Use this when you see a request with a full agent ID like \"@publisher/agent-id@version\" to validate the agent exists and get its metadata. Only agents that are published under a publisher and version are supported for this tool. \n\nExample:\n<lookup_agent_info_params_example>\n{\n  \"agentId\": \"codebuff/researcher@0.0.1\"\n}\n</lookup_agent_info_params_example>";

fn json_part(value: Value) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(value)]
}

fn agent_value(full_agent_id: &str, template: &AgentTemplate) -> Value {
    let mut agent = Map::new();
    agent.insert("fullAgentId".to_string(), json!(full_agent_id));
    let raw = &template.raw;
    for key in [
        "id",
        "displayName",
        "model",
        "toolNames",
        "spawnableAgents",
        "includeMessageHistory",
        "spawnerPrompt",
        "outputMode",
    ] {
        if let Some(value) = raw.get(key)
            && !value.is_null()
        {
            agent.insert(key.to_string(), value.clone());
        }
    }
    if template.has_input_schema() {
        let mut schema = Map::new();
        if let Some(prompt) = template.input_schema_prompt() {
            schema.insert("prompt".to_string(), prompt.clone());
        }
        if let Some(params) = template.input_schema_params() {
            schema.insert("params".to_string(), params.clone());
        }
        agent.insert("inputSchema".to_string(), Value::Object(schema));
    }
    if let Some(output_schema) = template.output_schema() {
        agent.insert("outputSchema".to_string(), output_schema.clone());
    }
    Value::Object(agent)
}

pub async fn lookup_agent_info(
    registry: &AgentTemplateRegistry,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let agent_id = input
        .get("agentId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ToolError::new("Invalid parameters for lookup_agent_info: agentId must be a string.")
        })?;
    let template = registry.get_agent_template(agent_id).await
        .map_err(|error| ToolError::new(error.to_string()))?;
    let Some(template) = template else {
        return Ok(json_part(json!({
            "found": false,
            "error": format!("Agent '{agent_id}' not found"),
        })));
    };
    Ok(json_part(json!({
        "found": true,
        "agent": agent_value(agent_id, &template),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_template::LocalAgentTemplates;

    #[tokio::test]
    async fn lookup_reports_found_agents_with_their_metadata() {
        let mut templates = LocalAgentTemplates::new();
        templates.insert(
            "codebuff/researcher@0.0.1",
            AgentTemplate::new(json!({
                "id": "codebuff/researcher@0.0.1",
                "displayName": "Researcher",
                "model": "m",
                "toolNames": ["read_files"],
                "spawnableAgents": [],
                "includeMessageHistory": false,
                "outputMode": "last_message",
                "inputSchema": {"prompt": {"type": "string"}}
            })),
        );
        let registry = AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
            .with_local_templates(templates);
        let parts = lookup_agent_info(
            &registry,
            &json!({"agentId": "codebuff/researcher@0.0.1"}),
        )
        .await
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert_eq!(value["found"], true);
        assert_eq!(value["agent"]["fullAgentId"], "codebuff/researcher@0.0.1");
        assert_eq!(value["agent"]["displayName"], "Researcher");
        assert_eq!(value["agent"]["inputSchema"]["prompt"]["type"], "string");
        assert!(value["agent"].get("spawnerPrompt").is_none());
        assert!(value["agent"].get("outputSchema").is_none());

        let missing = lookup_agent_info(&registry, &json!({"agentId": "nope"})).await.unwrap();
        let ToolOutputPart::Json(value) = &missing[0] else {
            panic!("expected json");
        };
        assert_eq!(value["found"], false);
        assert_eq!(value["error"], "Agent 'nope' not found");
        assert!(lookup_agent_info(&registry, &json!({})).await.is_err());
    }
}
