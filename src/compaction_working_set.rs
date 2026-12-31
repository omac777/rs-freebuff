//! Working set carried across a mechanical compaction, ported from
//! `packages/agent-runtime/src/compaction-working-set.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::compaction::COMPACTED_READ_MARKER;
use crate::token_counter::{count_tokens_json, count_tokens_messages};

pub const WORKING_SET_TAG: &str = "COMPACTION_WORKING_SET";
pub const WORKING_SET_TOKEN_LIMIT: usize = 40_000;
pub const WORKING_SET_SHARE: f64 = 0.4;

const STUB_TOKEN_LIMIT: usize = 3_000;
const OUTLINE_MAX_ENTRIES: usize = 20;
const OUTLINE_LINE_CHARS: usize = 80;

const EDIT_TOOLS: &[&str] = &[
    "str_replace",
    "write_file",
    "propose_str_replace",
    "propose_write_file",
];
const DELEGATING_TOOLS: &[&str] = &["spawn_agents"];
const STATUS_PREFIXES: &[&str] = &[
    "[FILE_DOES_NOT_EXIST]",
    "[BLOCKED]",
    "[FILE_OUTSIDE_PROJECT]",
    "[FILE_TOO_LARGE]",
    "[FILE_READ_ERROR]",
    "[IMAGE]",
];

pub fn is_working_set_message(message: &Value) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter()
                .any(|tag| tag.as_str() == Some(WORKING_SET_TAG))
        })
}

#[derive(Debug, Clone)]
struct Read {
    path: String,
    content: String,
    order: usize,
}

fn path_of(input: Option<&Value>) -> Option<String> {
    let path = input?.get("path")?.as_str()?;
    if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    }
}

struct Collected {
    reads: Vec<Read>,
    last_edit: BTreeMap<String, usize>,
    last_delegation: i64,
}

fn collect_reads_and_edits(messages: &[Value]) -> Collected {
    let mut reads = Vec::new();
    let mut last_edit = BTreeMap::new();
    let mut last_delegation: i64 = -1;
    for (order, message) in messages.iter().enumerate() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "assistant" {
            let Some(parts) = message.get("content").and_then(Value::as_array) else {
                continue;
            };
            for part in parts {
                if part.get("type").and_then(Value::as_str) != Some("tool-call") {
                    continue;
                }
                let tool_name = part.get("toolName").and_then(Value::as_str).unwrap_or("");
                if DELEGATING_TOOLS.contains(&tool_name) {
                    last_delegation = order as i64;
                }
                if !EDIT_TOOLS.contains(&tool_name) {
                    continue;
                }
                if let Some(path) = path_of(part.get("input")) {
                    last_edit.insert(path, order);
                }
            }
            continue;
        }
        if role != "tool" || message.get("toolName").and_then(Value::as_str) != Some("read_files") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("json") {
                continue;
            }
            let Some(files) = part.get("value").and_then(Value::as_array) else {
                continue;
            };
            for file in files {
                let Some(object) = file.as_object() else {
                    continue;
                };
                let (Some(path), Some(content)) = (
                    object.get("path").and_then(Value::as_str),
                    object.get("content").and_then(Value::as_str),
                ) else {
                    continue;
                };
                reads.push(Read {
                    path: path.to_string(),
                    content: content.to_string(),
                    order,
                });
            }
        }
    }
    Collected {
        reads,
        last_edit,
        last_delegation,
    }
}

static DECLARATION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"^(export\s+)?(default\s+)?(declare\s+)?(abstract\s+)?(async\s+)?(function\b|class\b|interface\b|type\s+\w|enum\b|namespace\b)",
        r"^export\s+(const|let|var)\b",
        r"^(async\s+)?def\s+\w",
        r"^class\s+\w",
        r"^func\s",
        r"^type\s+\w+\s+(struct|interface)\b",
        r"^(pub(\([^)]*\))?\s+)?(async\s+)?(fn|struct|enum|trait|impl|mod)\b",
        r"^#{1,3}\s+\S",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("valid declaration regex"))
    .collect()
});

static READ_WINDOW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[read_files: showing lines (\d+)-\d+ of (\d+)\.").expect("valid read window regex")
});

/// Top-level declarations with their line numbers.
pub fn outline_of(content: &str) -> (usize, String) {
    let window = READ_WINDOW.captures(content);
    let first_line = window
        .as_ref()
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<usize>().ok())
        .unwrap_or(1);
    let body: Vec<&str> = content.split('\n').collect();
    let lines = window
        .as_ref()
        .and_then(|captures| captures.get(2))
        .and_then(|value| value.as_str().parse::<usize>().ok())
        .unwrap_or(body.len());
    let mut entries: Vec<String> = Vec::new();
    let mut more = 0usize;
    for (index, line) in body.iter().enumerate() {
        if !DECLARATION_PATTERNS.iter().any(|pattern| pattern.is_match(line)) {
            continue;
        }
        if entries.len() >= OUTLINE_MAX_ENTRIES {
            more += 1;
            continue;
        }
        let text = line.trim().trim_end_matches('{').trim_end();
        let text = if text.chars().count() > OUTLINE_LINE_CHARS {
            let truncated: String = text.chars().take(OUTLINE_LINE_CHARS).collect();
            format!("{truncated}…")
        } else {
            text.to_string()
        };
        entries.push(format!("L{} {}", first_line + index, text));
    }
    if more > 0 {
        entries.push(format!("… {more} more"));
    }
    (lines, entries.join("\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StubReason {
    Budget,
    Edited,
    Delegated,
}

fn stub_for(read: &Read, reason: StubReason) -> String {
    if read.content.starts_with(COMPACTED_READ_MARKER) {
        return read.content.clone();
    }
    let (lines, outline) = outline_of(&read.content);
    let why = match reason {
        StubReason::Edited => {
            "You edited it after this read, so read it again before relying on it."
        }
        StubReason::Delegated => {
            "Agents you spawned after this read may have edited it, so read it again before relying on it."
        }
        StubReason::Budget => "Read it again (a section with offset/limit is enough) if you need it.",
    };
    let outline_part = if outline.is_empty() {
        String::new()
    } else {
        format!("\nOutline:\n{outline}")
    };
    format!("{COMPACTED_READ_MARKER}. {lines} lines when read. {why}]{outline_part}")
}

/// The working-set exchange for `older`, or None when there is nothing to carry.
pub struct WorkingSetParams<'a> {
    pub older: &'a [Value],
    pub fresh: &'a [Value],
    pub token_budget: usize,
    pub note_budget: Option<usize>,
    pub now: u64,
}

#[derive(Debug, Clone)]
pub struct WorkingSet {
    pub messages: Vec<Value>,
    pub files: usize,
    pub stubs: usize,
}

fn exchange(files: &[(String, String)], now: u64) -> Vec<Value> {
    let tool_call_id = format!("compacted-read-{}", to_base36(now));
    let paths: Vec<Value> = files
        .iter()
        .map(|(path, _)| Value::String(path.clone()))
        .collect();
    let json_files: Vec<Value> = files
        .iter()
        .map(|(path, content)| json!({ "path": path, "content": content }))
        .collect();
    vec![
        json!({
            "role": "assistant",
            "content": [{
                "type": "tool-call",
                "toolCallId": tool_call_id,
                "toolName": "read_files",
                "input": { "paths": paths },
            }],
            "tags": [WORKING_SET_TAG],
            "sentAt": now,
        }),
        json!({
            "role": "tool",
            "toolCallId": tool_call_id,
            "toolName": "read_files",
            "content": [{ "type": "json", "value": json_files }],
            "tags": [WORKING_SET_TAG],
        }),
    ]
}

fn to_base36(mut value: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    out.iter().rev().collect()
}

fn file_cost(path: &str, content: &str) -> usize {
    let file = json!({ "path": path, "content": content });
    count_tokens_json(&file) + count_tokens_json(&Value::String(path.to_string())) + 1
}

pub fn build_working_set(params: &WorkingSetParams<'_>) -> Option<WorkingSet> {
    let mut combined = Vec::with_capacity(params.older.len() + params.fresh.len());
    combined.extend(params.older.iter().cloned());
    combined.extend(params.fresh.iter().cloned());
    let collected = collect_reads_and_edits(&combined);
    let fresh_start = params.older.len();
    let mut latest: BTreeMap<String, Read> = BTreeMap::new();
    for read in &collected.reads {
        if read.order >= fresh_start {
            continue;
        }
        if STATUS_PREFIXES
            .iter()
            .any(|prefix| read.content.starts_with(prefix))
        {
            continue;
        }
        latest.insert(read.path.clone(), read.clone());
    }
    let fresh_paths: BTreeSet<String> = collected
        .reads
        .iter()
        .filter(|read| read.order >= fresh_start)
        .map(|read| read.path.clone())
        .collect();
    let mut candidates: Vec<Read> = latest
        .into_values()
        .filter(|read| !fresh_paths.contains(&read.path))
        .collect();
    candidates.sort_by_key(|read| std::cmp::Reverse(read.order));
    if candidates.is_empty() {
        return None;
    }

    let mut used = count_tokens_messages(&exchange(&[], params.now));
    let mut carried: Vec<(String, String)> = Vec::new();
    let mut left: Vec<(Read, StubReason)> = Vec::new();
    for read in &candidates {
        let stale = if collected
            .last_edit
            .get(&read.path)
            .is_some_and(|order| *order as i64 > read.order as i64)
        {
            Some(StubReason::Edited)
        } else if collected.last_delegation > read.order as i64 {
            Some(StubReason::Delegated)
        } else {
            None
        };
        let cost = file_cost(&read.path, &read.content);
        if stale.is_none()
            && !read.content.starts_with(COMPACTED_READ_MARKER)
            && used + cost <= params.token_budget
        {
            carried.push((read.path.clone(), read.content.clone()));
            used += cost;
        } else {
            left.push((read.clone(), stale.unwrap_or(StubReason::Budget)));
        }
    }

    let mut stub_room = STUB_TOKEN_LIMIT.min(params.token_budget.saturating_sub(used));
    let mut note_room = params.note_budget.unwrap_or(params.token_budget).saturating_sub(used);
    let mut stubs: Vec<(String, String)> = Vec::new();
    for (read, reason) in &left {
        let content = stub_for(read, *reason);
        let cost = file_cost(&read.path, &content);
        if cost <= stub_room.min(note_room) {
            stubs.push((read.path.clone(), content));
            stub_room = stub_room.saturating_sub(cost);
            note_room = note_room.saturating_sub(cost);
            continue;
        }
        let first_line = content.split('\n').next().unwrap_or("").to_string();
        let note_cost = file_cost(&read.path, &first_line);
        if note_cost > note_room {
            continue;
        }
        stubs.push((read.path.clone(), first_line));
        note_room = note_room.saturating_sub(note_cost);
    }

    let mut files = carried.clone();
    files.extend(stubs.iter().cloned());
    if files.is_empty() {
        return None;
    }
    Some(WorkingSet {
        messages: exchange(&files, params.now),
        files: carried.len(),
        stubs: stubs.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_rust_declarations() {
        let (lines, outline) = outline_of("pub fn one() {\nlet x = 1;\nstruct Two;\n");
        assert_eq!(lines, 4);
        assert!(outline.contains("L1 pub fn one()"));
        assert!(outline.contains("L3 struct Two;"));
    }

    #[test]
    fn working_set_keeps_latest_unedited_read() {
        let older = vec![
            json!({
                "role": "assistant",
                "content": [{
                    "type": "tool-call",
                    "toolCallId": "call-1",
                    "toolName": "read_files",
                    "input": { "paths": ["a.rs"] },
                }],
            }),
            json!({
                "role": "tool",
                "toolCallId": "call-1",
                "toolName": "read_files",
                "content": [{ "type": "json", "value": [{ "path": "a.rs", "content": "[IMAGE]" }] }],
            }),
        ];
        let working = build_working_set(&WorkingSetParams {
            older: &older,
            fresh: &[],
            token_budget: 10_000,
            note_budget: None,
            now: 1,
        })
        .expect("stub exchange");
        assert_eq!(working.files, 0);
        assert_eq!(working.stubs, 1);
    }
}
