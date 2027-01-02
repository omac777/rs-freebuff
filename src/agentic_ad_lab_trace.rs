//! One Agentic Ads Lab batch run as a reviewer reads it.
//! Ported from `common/src/ads/agentic-ad-lab-trace.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::sponsored_skill_checks::SponsoredSkillCheckStatus;
use crate::sponsored_step_driver::SponsoredStepDriveResult;

/// Characters kept of one tool call's input, and of one tool result.
pub const LAB_TRACE_INPUT_CHARS: usize = 2_000;
pub const LAB_TRACE_OUTPUT_CHARS: usize = 4_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRunGrade {
    pub tier: String,
    pub cause_key: String,
    pub cause: String,
    pub steps_completed: Option<u32>,
    pub steps_total: Option<u32>,
    pub grader: String,
    pub rubric_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabRunTraceEntry {
    Text { text: String },
    Tool { name: String, input: String },
    Result { name: Option<String>, output: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRunTrace {
    pub workspace_id: String,
    pub slot: usize,
    pub repository: Option<String>,
    pub run_status: Option<String>,
    pub error: Option<String>,
    pub signup: String,
    pub grade: Option<LabRunGrade>,
    pub entries: Vec<LabRunTraceEntry>,
    pub step_checks: Option<SponsoredStepDriveResult>,
    pub friction: Vec<String>,
    pub truncated: bool,
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn clip(text: &str, max: usize) -> String {
    let length = utf16_len(text);
    if length <= max {
        return text.to_string();
    }
    let units: Vec<u16> = text.encode_utf16().take(max).collect();
    let head = String::from_utf16_lossy(&units);
    format!("{head}… ({} more)", length - max)
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// The run's events, in order, as text, tool calls and tool results.
pub fn lab_run_trace_entries(events: &[(String, Value)]) -> Vec<LabRunTraceEntry> {
    let mut entries: Vec<LabRunTraceEntry> = Vec::new();
    for (kind, payload) in events {
        if kind == "chunk"
            && let Value::String(chunk) = payload
        {
            if let Some(LabRunTraceEntry::Text { text }) = entries.last_mut() {
                text.push_str(chunk);
            } else {
                entries.push(LabRunTraceEntry::Text {
                    text: chunk.clone(),
                });
            }
            continue;
        }
        if kind != "event" {
            continue;
        }
        let Some(event) = payload.as_object() else {
            continue;
        };
        let event_type = event.get("type").and_then(Value::as_str);
        let tool_name = event.get("toolName").and_then(Value::as_str);
        match event_type {
            Some("tool_call") => entries.push(LabRunTraceEntry::Tool {
                name: tool_name.unwrap_or("tool").to_string(),
                input: clip(
                    &as_text(&event.get("input").cloned().unwrap_or(Value::String(String::new()))),
                    LAB_TRACE_INPUT_CHARS,
                ),
            }),
            Some("tool_result") => entries.push(LabRunTraceEntry::Result {
                name: tool_name.map(str::to_string),
                output: clip(
                    &as_text(&event.get("output").cloned().unwrap_or(Value::String(String::new()))),
                    LAB_TRACE_OUTPUT_CHARS,
                ),
            }),
            _ => {}
        }
    }
    entries.retain(|entry| match entry {
        LabRunTraceEntry::Text { text } => !text.trim().is_empty(),
        _ => true,
    });
    entries
}

/// A one-line verdict for an index: tier and cause, or the run's state.
pub fn lab_run_trace_verdict(trace: &LabRunTrace) -> String {
    if let Some(grade) = &trace.grade {
        let steps = match grade.steps_total {
            Some(total) => format!(
                " · step {}/{}",
                grade.steps_completed.unwrap_or(0),
                total
            ),
            None => String::new(),
        };
        return format!("{} · {}{steps}", grade.tier, grade.cause_key);
    }
    trace
        .run_status
        .clone()
        .unwrap_or_else(|| "not started".to_string())
}

static FENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`{3,}").expect("fence pattern"));

/// Longest fence the text contains, so a block around it is never closed early.
fn fenced(text: &str, info: &str) -> String {
    let longest = FENCE_RE
        .find_iter(text)
        .map(|found| found.as_str().len())
        .max()
        .unwrap_or(0)
        .max(2);
    let fence = "`".repeat(longest + 1);
    format!("{fence}{info}\n{text}\n{fence}")
}

fn check_status(status: SponsoredSkillCheckStatus) -> &'static str {
    match status {
        SponsoredSkillCheckStatus::Pass => "pass",
        SponsoredSkillCheckStatus::Fail => "fail",
        SponsoredSkillCheckStatus::Skipped => "skipped",
    }
}

/// The trace as one Markdown file.
pub fn lab_run_trace_markdown(trace: &LabRunTrace, batch_name: &str, ad_name: &str) -> String {
    let mut lines: Vec<String> = vec![
        format!(
            "# Run {}: {}",
            trace.slot + 1,
            trace.repository.as_deref().unwrap_or("unknown repository")
        ),
        String::new(),
        format!("- Batch: {batch_name} ({ad_name})"),
        format!("- Result: {}", lab_run_trace_verdict(trace)),
    ];
    if let Some(grade) = &trace.grade
        && !grade.cause.is_empty()
    {
        lines.push(format!("- Cause: {}", grade.cause));
    }
    if let Some(error) = &trace.error
        && !error.is_empty()
    {
        lines.push(format!("- Run error: {error}"));
    }
    lines.push(format!("- Signup question: {}", trace.signup));
    if let Some(step_checks) = &trace.step_checks {
        lines.push(String::new());
        lines.push(format!(
            "## Step checks ({}, {} fixes)",
            if step_checks.delivered {
                "delivered"
            } else {
                "not delivered"
            },
            step_checks.fixes
        ));
        lines.push(String::new());
        for step in &step_checks.steps {
            let fixes = if step.fixes > 0 {
                format!(" ({} fixes)", step.fixes)
            } else {
                String::new()
            };
            lines.push(format!(
                "{}. **{}**: {}{fixes}",
                step.number,
                step.title,
                step.status.as_str()
            ));
            for check in &step.checks {
                lines.push(format!(
                    "   - {}: {}. {}",
                    check_status(check.status),
                    check.label,
                    check.detail
                ));
            }
        }
    }
    if !trace.friction.is_empty() {
        lines.push(String::new());
        lines.push("## Friction the agent reported".to_string());
        lines.push(String::new());
        for friction in &trace.friction {
            lines.push(format!("- {friction}"));
        }
    }
    lines.push(String::new());
    lines.push("## Transcript".to_string());
    lines.push(String::new());
    for entry in &trace.entries {
        match entry {
            LabRunTraceEntry::Text { text } => {
                lines.push(text.trim().to_string());
                lines.push(String::new());
            }
            LabRunTraceEntry::Tool { name, input } => {
                lines.push(format!("**Tool: {name}**"));
                lines.push(String::new());
                lines.push(fenced(input, "json"));
                lines.push(String::new());
            }
            LabRunTraceEntry::Result { name, output } => {
                lines.push(match name {
                    Some(name) => format!("Result of {name}:"),
                    None => "Result:".to_string(),
                });
                lines.push(String::new());
                lines.push(fenced(output, ""));
                lines.push(String::new());
            }
        }
    }
    if trace.entries.is_empty() {
        lines.push("_The run recorded no agent output._".to_string());
    }
    if trace.truncated {
        lines.push(String::new());
        lines.push(
            "_The trace stops here: the run has more events than a trace reads._".to_string(),
        );
    }
    format!("{}\n", lines.join("\n").trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trace(entries: Vec<LabRunTraceEntry>) -> LabRunTrace {
        LabRunTrace {
            workspace_id: "w".to_string(),
            slot: 0,
            repository: Some("acme/app".to_string()),
            run_status: None,
            error: None,
            signup: "idle".to_string(),
            grade: None,
            entries,
            step_checks: None,
            friction: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn entries_merge_text_and_keep_tool_calls() {
        let events = vec![
            ("chunk".to_string(), json!("hel")),
            ("chunk".to_string(), json!("lo")),
            (
                "event".to_string(),
                json!({"type": "tool_call", "toolName": "read_files", "input": {"a": 1}}),
            ),
            (
                "event".to_string(),
                json!({"type": "tool_result", "output": "ok"}),
            ),
            ("event".to_string(), json!({"type": "finish"})),
        ];
        let entries = lab_run_trace_entries(&events);
        assert_eq!(
            entries[0],
            LabRunTraceEntry::Text {
                text: "hello".to_string()
            }
        );
        match &entries[1] {
            LabRunTraceEntry::Tool { name, .. } => assert_eq!(name, "read_files"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            entries[2],
            LabRunTraceEntry::Result {
                name: None,
                output: "ok".to_string()
            }
        );
    }

    #[test]
    fn verdict_and_markdown_format() {
        let mut with_grade = trace(vec![LabRunTraceEntry::Text {
            text: "work done".to_string(),
        }]);
        with_grade.grade = Some(LabRunGrade {
            tier: "perfect".to_string(),
            cause_key: "all_steps".to_string(),
            cause: "Everything passed.".to_string(),
            steps_completed: Some(2),
            steps_total: Some(2),
            grader: "rules".to_string(),
            rubric_version: "1".to_string(),
        });
        assert_eq!(
            lab_run_trace_verdict(&with_grade),
            "perfect · all_steps · step 2/2"
        );
        let markdown = lab_run_trace_markdown(&with_grade, "Batch", "Ad");
        assert!(markdown.starts_with("# Run 1: acme/app\n"));
        assert!(markdown.contains("- Batch: Batch (Ad)"));
        assert!(markdown.contains("- Cause: Everything passed."));
        assert!(markdown.contains("work done"));
        assert!(markdown.ends_with('\n'));
        assert!(!markdown.ends_with("\n\n"));
        assert!(lab_run_trace_markdown(&trace(Vec::new()), "B", "A")
            .contains("_The run recorded no agent output._"));
        assert_eq!(lab_run_trace_verdict(&trace(Vec::new())), "not started");
    }
}
