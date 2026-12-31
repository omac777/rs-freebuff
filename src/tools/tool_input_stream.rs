//! Tracks one model response's tool calls while their arguments stream, for
//! display only. Ported from `packages/agent-runtime/src/tools/tool-input-stream.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

/// One display event for tool-call arguments still being written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInputEvent {
    pub input_id: String,
    pub tool_name: String,
    pub delta: String,
    pub done: bool,
    pub agent_id: String,
    pub parent_agent_id: Option<String>,
}

#[derive(Debug, Clone)]
struct OpenInput {
    tool_name: String,
    text: String,
}

/// Forwards each argument delta for clients to paint, ends each call exactly
/// once, and tracks text gaps for logging. Nothing here runs a tool.
#[derive(Debug, Clone)]
pub struct ToolInputStream {
    open: BTreeMap<String, OpenInput>,
    last_text_at: Option<u64>,
    agent_id: String,
    parent_agent_id: Option<String>,
}

impl ToolInputStream {
    pub fn new(agent_id: impl Into<String>, parent_agent_id: Option<String>) -> Self {
        Self {
            open: BTreeMap::new(),
            last_text_at: None,
            agent_id: agent_id.into(),
            parent_agent_id,
        }
    }

    /// Record the time of visible text, used to measure a tool call written
    /// after text.
    pub fn text(&mut self, now_ms: u64) {
        self.last_text_at = Some(now_ms);
    }

    /// Whether a call written after text has started stats tracking.
    pub fn saw_text_since_tool_call(&self) -> bool {
        self.last_text_at.is_some()
    }

    /// Clear the text marker after a call finished.
    pub fn take_last_text_at(&mut self) -> Option<u64> {
        self.last_text_at.take()
    }

    /// Total argument characters seen for an open call (or the fallback input).
    pub fn call_argument_text(&self, tool_call_id: &str, input: &Value) -> (String, bool) {
        match self.open.get(tool_call_id) {
            Some(open) => (open.text.clone(), !open.text.is_empty()),
            None => {
                let text = match input {
                    Value::String(text) => text.clone(),
                    value => serde_json::to_string(value).unwrap_or_default(),
                };
                (text, false)
            }
        }
    }

    fn end(&mut self, input_id: &str, tool_name: &str) -> ToolInputEvent {
        self.open.remove(input_id);
        ToolInputEvent {
            input_id: input_id.to_string(),
            tool_name: tool_name.to_string(),
            delta: String::new(),
            done: true,
            agent_id: self.agent_id.clone(),
            parent_agent_id: self.parent_agent_id.clone(),
        }
    }

    /// Forward one argument delta. Returns the event to emit.
    pub fn delta(&mut self, id: &str, tool_name: &str, delta: &str) -> ToolInputEvent {
        let input = self
            .open
            .entry(id.to_string())
            .or_insert_with(|| OpenInput {
                tool_name: tool_name.to_string(),
                text: String::new(),
            });
        input.text.push_str(delta);
        let tool_name = input.tool_name.clone();
        ToolInputEvent {
            input_id: id.to_string(),
            tool_name,
            delta: delta.to_string(),
            done: false,
            agent_id: self.agent_id.clone(),
            parent_agent_id: self.parent_agent_id.clone(),
        }
    }

    /// The provider finished the call; its open preview ends. Returns one
    /// event when this call had streamed input, None when it had none.
    pub fn finished(&mut self, tool_call_id: &str) -> Option<ToolInputEvent> {
        self.last_text_at = None;
        if !self.open.contains_key(tool_call_id) {
            return None;
        }
        let tool_name = self
            .open
            .get(tool_call_id)
            .map(|input| input.tool_name.clone())?;
        Some(self.end(tool_call_id, &tool_name))
    }

    /// The response is over: end every still-open preview.
    pub fn end_all(&mut self) -> Vec<ToolInputEvent> {
        let ids: Vec<(String, String)> = self
            .open
            .iter()
            .map(|(id, input)| (id.clone(), input.tool_name.clone()))
            .collect();
        ids.into_iter().map(|(id, name)| self.end(&id, &name)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deltas_merge_and_finish_ends_the_preview_once() {
        let mut stream = ToolInputStream::new("agent-1", None);
        stream.text(100);
        let first = stream.delta("c1", "read_files", "{\"paths\":");
        assert!(!first.done);
        assert_eq!(first.agent_id, "agent-1");
        stream.delta("c1", "read_files", "[\"a.rs\"]}");
        assert_eq!(
            stream.call_argument_text("c1", &json!({})),
            ("{\"paths\":[\"a.rs\"]}".to_string(), true)
        );
        let finished = stream.finished("c1").expect("finish event");
        assert!(finished.done);
        assert_eq!(finished.delta, "");
        assert!(stream.finished("c1").is_none());
        assert!(stream.take_last_text_at().is_none());
    }

    #[test]
    fn finished_without_streamed_input_emits_nothing() {
        let mut stream = ToolInputStream::new("a", Some("p".into()));
        assert!(stream.finished("unknown").is_none());
    }

    #[test]
    fn end_all_closes_open_previews() {
        let mut stream = ToolInputStream::new("a", None);
        stream.delta("c1", "glob", "{");
        stream.delta("c2", "read_files", "{");
        let events = stream.end_all();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event.done));
        assert!(stream.end_all().is_empty());
    }
}
