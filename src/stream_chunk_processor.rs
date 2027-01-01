//! Stream chunk routing into root or agent text blocks.
//!
//! Port of `cli/src/utils/stream-chunk-processor.ts`.

use serde_json::Value;

use crate::block_operations::{append_text_to_agent_block, append_text_to_root_stream};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkDestination {
    Root { text_type: String },
    Agent { agent_id: String, text_type: String },
}

/// Read the destination for a stream chunk event.
pub fn destination_from_chunk_event(event: &Value) -> Option<ChunkDestination> {
    if event.is_string() {
        return Some(ChunkDestination::Root {
            text_type: "text".to_string(),
        });
    }
    let event_type = event.get("type").and_then(Value::as_str)?;
    if event_type == "subagent_chunk" {
        let agent_id = event
            .get("agentId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Some(ChunkDestination::Agent {
            agent_id,
            text_type: "text".to_string(),
        });
    }
    if event_type == "reasoning_chunk" {
        let ancestors_empty = event
            .get("ancestorRunIds")
            .and_then(Value::as_array)
            .map(Vec::is_empty)
            .unwrap_or(true);
        if ancestors_empty {
            return Some(ChunkDestination::Root {
                text_type: "reasoning".to_string(),
            });
        }
        let agent_id = event
            .get("agentId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Some(ChunkDestination::Agent {
            agent_id,
            text_type: "reasoning".to_string(),
        });
    }
    None
}

/// Append streamed text to the destination's blocks.
pub fn process_text_chunk(
    blocks: &[Value],
    destination: &ChunkDestination,
    text: &str,
) -> Vec<Value> {
    if text.is_empty() {
        return blocks.to_vec();
    }
    match destination {
        ChunkDestination::Agent {
            agent_id,
            text_type,
        } => append_text_to_agent_block(blocks, agent_id, text, text_type),
        ChunkDestination::Root { text_type } => {
            append_text_to_root_stream(blocks, text_type, text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routes_root_and_agent_chunks() {
        let root = destination_from_chunk_event(&json!("hello"));
        assert_eq!(
            root,
            Some(ChunkDestination::Root {
                text_type: "text".to_string()
            })
        );
        let nested = destination_from_chunk_event(&json!({
            "type": "reasoning_chunk",
            "agentId": "a1",
            "ancestorRunIds": ["r0"]
        }));
        assert_eq!(
            nested,
            Some(ChunkDestination::Agent {
                agent_id: "a1".to_string(),
                text_type: "reasoning".to_string()
            })
        );
    }
}
