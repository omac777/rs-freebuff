//! Turn KPIs for the `agent_turn` row, ported from
//! `packages/agent-runtime/src/turn-kpis.ts` and
//! `common/src/constants/agent-turn-kpis.ts`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::agent_state::AgentState;
use crate::free_agents::is_agent_turn_agent;

pub const AGENT_TURN_SURFACES: [&str; 4] = ["cli", "desktop", "web", "mobile"];
pub const TASK_CHECK_ANSWERS: [&str; 3] = ["yes", "no", "undecided"];

/// The share of user turns the task check runs on.
pub const TASK_CHECK_SAMPLE_RATE: f64 = 0.1;
pub const TASK_CHECK_METADATA_KEY: &str = "task_check";
pub const BACKGROUND_WAKE_METADATA_KEY: &str = "freebuff_background_wake";
pub const TASK_CHECK_TIMEOUT_MS: u64 = 5 * 60_000;
pub const TASK_CHECK_TOOL_NAME: &str = "report_task_check";
pub const TASK_CHECK_MAX_FEEDBACK: usize = 3;
pub const TASK_CHECK_FEEDBACK_CHARS: usize = 500;
pub const TASK_CHECK_TOOL_REFUSAL: &str = "This tool only works when a message asks you for the task check. Do not call it again. Carry on with the user's request.";

/// The prompt asking the model to report the task check.
pub const TASK_CHECK_PROMPT: &str = r###"Stop working. Call report_task_check once and do nothing else.

delivered: based only on what the user has asked so far, has the agent delivered it?
- yes: everything the user asked for so far is done.
- no: the user asked for something the agent has not delivered.
- undecided: there is no task yet, the work is still in progress, or the conversation does not show whether it was delivered.
Judge only on what the user asked. Do not count things the user never asked for.

feedback: what would have helped you do this user's work better, or made the product better for them? For example: a tool or capability you were missing, a tool that failed or gave bad results, instructions that were unclear or wrong, or something the user wanted or complained about that the product can't do. Up to 3 items, one short sentence each, specific enough for an engineer to act on. Leave out the user's code, keys and personal details. Leave it empty if nothing."###;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCheckResult {
    pub answer: String,
    pub feedback: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnKpis {
    pub duration_ms: u64,
    pub ttft_ms: Option<u64>,
    pub tool_calls: u64,
    pub bad_tool_calls: u64,
    pub task_check: Option<String>,
    pub task_check_feedback: Vec<String>,
}

impl TurnKpis {
    pub fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("durationMs".to_string(), json!(self.duration_ms));
        object.insert("ttftMs".to_string(), json!(self.ttft_ms));
        object.insert("toolCalls".to_string(), json!(self.tool_calls));
        object.insert(
            "badToolCalls".to_string(),
            json!(self.bad_tool_calls),
        );
        if let Some(answer) = &self.task_check {
            object.insert("taskCheck".to_string(), json!(answer));
        }
        if !self.task_check_feedback.is_empty() {
            object.insert(
                "taskCheckFeedback".to_string(),
                json!(self.task_check_feedback),
            );
        }
        Value::Object(object)
    }
}

/// The feedback as kept: trimmed, empty items dropped, capped.
pub fn clean_task_check_feedback(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| {
            item.trim()
                .chars()
                .take(TASK_CHECK_FEEDBACK_CHARS)
                .collect::<String>()
        })
        .filter(|item| !item.is_empty())
        .take(TASK_CHECK_MAX_FEEDBACK)
        .collect()
}

/// The answer in a task-check reply, or None when it is not one.
pub fn read_task_check(reply: &str) -> Option<String> {
    let lower = reply.to_lowercase();
    let without_thinking = remove_think_blocks(&lower);
    let words: Vec<&str> = without_thinking
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || words.len() > 5 {
        return None;
    }
    let mut found: Vec<&str> = Vec::new();
    for word in words {
        if TASK_CHECK_ANSWERS.contains(&word) && !found.contains(&word) {
            found.push(word);
        }
    }
    if found.len() == 1 {
        Some(found[0].to_string())
    } else {
        None
    }
}

fn remove_think_blocks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        out.push(' ');
        match rest[start + "<think>".len()..].find("</think>") {
            Some(end) => rest = &rest[start + "<think>".len() + end + "</think>".len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

// ------------------------------------------------------------- turn tally

#[derive(Debug, Clone, Default)]
struct Tally {
    started_at: u64,
    first_token_at: Option<u64>,
    ended_at: Option<u64>,
    tool_calls: u64,
    bad_tool_calls: u64,
}

/// A turn whose FINISH never came is dropped past this many open turns.
const MAX_OPEN_TURNS: usize = 1_000;

/// The run a run's turn is keyed by: its root's.
fn root_run_id(agent_state: &AgentState) -> Option<&str> {
    agent_state
        .ancestor_run_ids
        .first()
        .map(String::as_str)
        .or(agent_state.run_id.as_deref())
}

/// Process-local turn tallies keyed by the root run id.
#[derive(Debug, Default)]
pub struct TurnKpiTracker {
    tallies: BTreeMap<String, Tally>,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl TurnKpiTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_turn_tally(&mut self, run_id: &str, started_at: u64) {
        if self.tallies.len() >= MAX_OPEN_TURNS
            && let Some(oldest) = self.tallies.keys().next().cloned()
        {
            self.tallies.remove(&oldest);
        }
        self.tallies.insert(
            run_id.to_string(),
            Tally {
                started_at,
                ..Tally::default()
            },
        );
    }

    pub fn note_turn_first_token(&mut self, agent_state: &AgentState) {
        let Some(id) = root_run_id(agent_state) else {
            return;
        };
        if let Some(tally) = self.tallies.get_mut(id)
            && tally.first_token_at.is_none()
        {
            tally.first_token_at = Some(now_millis());
        }
    }

    /// One tool call the model made; `bad` when it was refused before running.
    pub fn count_turn_tool_call(&mut self, agent_state: &AgentState, bad: bool) {
        let Some(id) = root_run_id(agent_state) else {
            return;
        };
        let Some(tally) = self.tallies.get_mut(id) else {
            return;
        };
        tally.tool_calls += 1;
        if bad {
            tally.bad_tool_calls += 1;
        }
    }

    /// A call already counted was refused.
    pub fn count_turn_bad_tool_call(&mut self, agent_state: &AgentState) {
        let Some(id) = root_run_id(agent_state) else {
            return;
        };
        if let Some(tally) = self.tallies.get_mut(id) {
            tally.bad_tool_calls += 1;
        }
    }

    pub fn end_turn_tally(&mut self, run_id: &str) {
        if let Some(tally) = self.tallies.get_mut(run_id)
            && tally.ended_at.is_none()
        {
            tally.ended_at = Some(now_millis());
        }
    }

    /// The turn's numbers, once, for its FINISH.
    pub fn take_turn_kpis(
        &mut self,
        run_id: &str,
        task_check: Option<&TaskCheckResult>,
    ) -> Option<TurnKpis> {
        let tally = self.tallies.remove(run_id)?;
        let ended_at = tally.ended_at.unwrap_or_else(now_millis);
        Some(TurnKpis {
            duration_ms: ended_at.saturating_sub(tally.started_at),
            ttft_ms: tally
                .first_token_at
                .map(|at| at.saturating_sub(tally.started_at)),
            tool_calls: tally.tool_calls,
            bad_tool_calls: tally.bad_tool_calls,
            task_check: task_check.map(|check| check.answer.clone()),
            task_check_feedback: task_check
                .map(|check| check.feedback.clone())
                .unwrap_or_default(),
        })
    }
}

/// Whether a root turn's model can be asked for a task check.
pub fn offers_task_check_tool(is_root: bool, agent_id: &str) -> bool {
    is_root && is_agent_turn_agent(agent_id)
}

/// The tool call's input as a result, or None when it does not parse.
pub fn read_task_check_tool_input(input: &Value) -> Option<TaskCheckResult> {
    let delivered = input.get("delivered").and_then(Value::as_str)?;
    if !TASK_CHECK_ANSWERS.contains(&delivered) {
        return None;
    }
    let feedback = input
        .get("feedback")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(TaskCheckResult {
        answer: delivered.to_string(),
        feedback: clean_task_check_feedback(&feedback),
    })
}

/// Whether this turn gets a task check.
pub fn should_check_task(
    turn_tallied: bool,
    metadata: Option<&BTreeMap<String, String>>,
    random: impl FnOnce() -> f64,
) -> bool {
    if !turn_tallied {
        return false;
    }
    if metadata
        .and_then(|map| map.get(BACKGROUND_WAKE_METADATA_KEY))
        .map(String::as_str)
        == Some("1")
    {
        return false;
    }
    random() < TASK_CHECK_SAMPLE_RATE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_check_reading_and_feedback_cleaning() {
        assert_eq!(read_task_check("Answer: YES").as_deref(), Some("yes"));
        assert_eq!(read_task_check("<think>yes</think> no").as_deref(), Some("no"));
        assert_eq!(read_task_check("yes and no"), None);
        assert_eq!(
            read_task_check("one two three four five six undecided"),
            None
        );
        let feedback = clean_task_check_feedback(&[
            "  first  ".to_string(),
            "".to_string(),
            "second".to_string(),
            "third".to_string(),
            "fourth".to_string(),
        ]);
        assert_eq!(feedback, vec!["first", "second", "third"]);
        let input = json!({"delivered": "undecided", "feedback": [" a ", ""]});
        let result = read_task_check_tool_input(&input).unwrap();
        assert_eq!(result.answer, "undecided");
        assert_eq!(result.feedback, vec!["a"]);
        assert!(read_task_check_tool_input(&json!({"delivered": "maybe"})).is_none());
    }

    #[test]
    fn turn_tally_collects_kpis_once() {
        let mut tracker = TurnKpiTracker::new();
        tracker.begin_turn_tally("root", 1_000);
        let mut child = AgentState::new("child");
        child.run_id = Some("child-run".to_string());
        child.ancestor_run_ids = vec!["root".to_string()];
        tracker.note_turn_first_token(&child);
        tracker.count_turn_tool_call(&child, false);
        tracker.count_turn_tool_call(&child, true);
        tracker.count_turn_bad_tool_call(&child);
        tracker.end_turn_tally("root");
        let kpis = tracker
            .take_turn_kpis(
                "root",
                Some(&TaskCheckResult {
                    answer: "yes".to_string(),
                    feedback: vec!["f".to_string()],
                }),
            )
            .unwrap();
        assert_eq!(kpis.tool_calls, 2);
        assert_eq!(kpis.bad_tool_calls, 2);
        assert_eq!(kpis.task_check.as_deref(), Some("yes"));
        assert_eq!(kpis.task_check_feedback, vec!["f"]);
        assert!(kpis.ttft_ms.is_some());
        assert_eq!(kpis.to_json()["taskCheck"], "yes");
        assert!(tracker.take_turn_kpis("root", None).is_none());
    }

    #[test]
    fn task_check_sampling() {
        assert!(!should_check_task(false, None, || 0.0));
        let mut metadata = BTreeMap::new();
        metadata.insert(BACKGROUND_WAKE_METADATA_KEY.to_string(), "1".to_string());
        assert!(!should_check_task(true, Some(&metadata), || 0.0));
        assert!(should_check_task(true, None, || 0.05));
        assert!(!should_check_task(true, None, || 0.5));
        assert!(offers_task_check_tool(true, "base2-free"));
        assert!(!offers_task_check_tool(false, "base2-free"));
        assert!(!offers_task_check_tool(true, "other"));
    }
}
