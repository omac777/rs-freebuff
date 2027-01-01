//! Native CLI run funnel events.
//!
//! Port of `cli/src/utils/cli-run-funnel.ts`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

const HIDDEN_TOOL_NAMES: [&str; 3] = ["set_output", "set_messages", "add_message"];
const CONTROL_TOOL_NAMES: [&str; 4] = [
    "end_turn",
    "ask_user",
    "spawn_agents",
    "spawn_agent_inline",
];

fn can_agent_hide_tool_call(tool_name: &str) -> bool {
    HIDDEN_TOOL_NAMES.contains(&tool_name)
}

#[derive(Debug, Clone, Default)]
pub struct CliRunFunnelEvent<'a> {
    pub kind: &'a str,
    pub parent_agent_id: Option<&'a str>,
    pub include_tool_call: Option<bool>,
    pub tool_name: Option<&'a str>,
}

type CaptureFn = Box<dyn FnMut(&str, &str, Option<Value>)>;
type NowFn = Box<dyn FnMut() -> i64>;

pub struct CliRunFunnel {
    capture: CaptureFn,
    now: NowFn,
    started_at: i64,
    accepted: bool,
    started: bool,
    ended: bool,
    output_kinds: BTreeSet<&'static str>,
}

impl CliRunFunnel {
    pub fn new(
        capture: impl FnMut(&str, &str, Option<Value>) + 'static,
        now: impl FnMut() -> i64 + 'static,
    ) -> Self {
        Self {
            capture: Box::new(capture),
            now: Box::new(now),
            started_at: 0,
            accepted: false,
            started: false,
            ended: false,
            output_kinds: BTreeSet::new(),
        }
    }

    fn emit(&mut self, stage: &str, state: &str, details: Option<Value>) {
        let capture = &mut self.capture;
        // A capture failure must never interrupt a run.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            capture(stage, state, details);
        }));
        let _ = result;
    }

    pub fn accept(&mut self) {
        if self.accepted || self.ended {
            return;
        }
        self.accepted = true;
        self.started_at = (self.now)();
        self.emit("send", "accepted", None);
    }

    pub fn event(&mut self, event: &CliRunFunnelEvent<'_>) {
        if !self.accepted || self.ended {
            return;
        }
        if event.kind == "start" && !self.started {
            self.started = true;
            self.emit("turn", "started", None);
        }
        if event.kind == "tool_call"
            && event.parent_agent_id.is_none()
            && let Some(tool_name) = event.tool_name
        {
            let hidden = event.include_tool_call == Some(false)
                && can_agent_hide_tool_call(tool_name);
            if !hidden && !CONTROL_TOOL_NAMES.contains(&tool_name) {
                self.output("tool");
            }
        }
    }

    fn output(&mut self, kind: &'static str) {
        if !self.accepted || self.ended || self.output_kinds.contains(kind) {
            return;
        }
        self.output_kinds.insert(kind);
        self.emit("response", "received", Some(json!({ "output_kind": kind })));
    }

    pub fn chunk(&mut self, chunk: &str) {
        if !chunk.trim().is_empty() {
            self.output("text");
        }
    }

    pub fn finish(&mut self, success: bool) {
        if !self.accepted || self.ended {
            return;
        }
        self.ended = true;
        let has_output = !self.output_kinds.is_empty();
        let reason = if !success {
            Some("error")
        } else if !has_output {
            Some("empty")
        } else {
            None
        };
        let duration_ms = 7 * 24 * 60 * 60 * 1000_i64.min(((self.now)() - self.started_at).max(0));
        let mut details = json!({
            "has_output": has_output,
            "duration_ms": duration_ms,
        });
        if let Some(reason) = reason
            && let Some(object) = details.as_object_mut()
        {
            object.insert("reason".to_string(), json!(reason));
        }
        let state = if success && has_output {
            "succeeded"
        } else {
            "failed"
        };
        self.emit("turn", state, Some(details));
    }

    pub fn cancel(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        if !self.accepted {
            return;
        }
        let has_output = !self.output_kinds.is_empty();
        self.emit(
            "turn",
            "cancelled",
            Some(json!({ "has_output": has_output })),
        );
    }
}

pub fn create_cli_run_funnel(
    capture: impl FnMut(&str, &str, Option<Value>) + 'static,
    now: impl FnMut() -> i64 + 'static,
) -> CliRunFunnel {
    CliRunFunnel::new(capture, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn records_run_outcomes() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        let mut funnel = create_cli_run_funnel(
            move |stage, state, details| {
                sink.borrow_mut().push((stage.to_string(), state.to_string(), details));
            },
            || 10_000,
        );
        funnel.accept();
        funnel.event(&CliRunFunnelEvent {
            kind: "start",
            ..Default::default()
        });
        funnel.chunk("hello");
        funnel.finish(true);
        let events = events.borrow();
        assert_eq!(events.len(), 4);
        assert_eq!(events[1], ("turn".to_string(), "started".to_string(), None));
        assert_eq!(events[2].0, "response");
        assert_eq!(events[3].1, "succeeded");
    }
}
