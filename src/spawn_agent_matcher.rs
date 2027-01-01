//! Spawn-agent matching and block resolution.
//!
//! Port of `cli/src/utils/spawn-agent-matcher.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::message_block_helpers::{get_agent_base_name, move_spawn_agent_block};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnAgentInfo {
    pub index: usize,
    pub agent_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnAgentMatch {
    pub temp_id: String,
    pub info: SpawnAgentInfo,
}

/// Find the first pending spawn matching an event agent type by base name.
pub fn find_matching_spawn_agent(
    spawn_agents_map: &BTreeMap<String, SpawnAgentInfo>,
    event_agent_type: &str,
) -> Option<SpawnAgentMatch> {
    let event_base_name = get_agent_base_name(event_agent_type);
    spawn_agents_map
        .iter()
        .find(|(_, info)| get_agent_base_name(&info.agent_type) == event_base_name)
        .map(|(temp_id, info)| SpawnAgentMatch {
            temp_id: temp_id.clone(),
            info: info.clone(),
        })
}

pub struct ResolveSpawnAgentOptions<'a> {
    pub blocks: &'a [Value],
    pub match_info: &'a SpawnAgentMatch,
    pub real_agent_id: &'a str,
    pub real_agent_type: Option<&'a str>,
    pub parent_agent_id: Option<&'a str>,
    pub params: Option<&'a Value>,
    pub prompt: Option<&'a str>,
}

pub fn resolve_spawn_agent_to_real(options: ResolveSpawnAgentOptions<'_>) -> Vec<Value> {
    move_spawn_agent_block(
        options.blocks,
        &options.match_info.temp_id,
        options.real_agent_id,
        options.parent_agent_id,
        options.params,
        options.prompt,
        options.real_agent_type,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_by_base_name() {
        let mut map = BTreeMap::new();
        map.insert(
            "temp-1".to_string(),
            SpawnAgentInfo {
                index: 0,
                agent_type: "publisher/basher@1.0.0".into(),
            },
        );
        let found = find_matching_spawn_agent(&map, "basher").unwrap();
        assert_eq!(found.temp_id, "temp-1");
        let blocks = vec![json!({
            "type": "agent",
            "agentId": "temp-1",
            "agentType": "basher",
            "initialPrompt": ""
        })];
        let updated = resolve_spawn_agent_to_real(ResolveSpawnAgentOptions {
            blocks: &blocks,
            match_info: &found,
            real_agent_id: "real-1",
            real_agent_type: Some("basher"),
            parent_agent_id: None,
            params: None,
            prompt: Some("do it"),
        });
        assert_eq!(updated[0].get("agentId").and_then(Value::as_str), Some("real-1"));
        assert_eq!(
            updated[0].get("initialPrompt").and_then(Value::as_str),
            Some("do it")
        );
    }
}
