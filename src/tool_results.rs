//! Simplified copies of tool results for transcripts. Ported from
//! `packages/agent-runtime/src/util/simplify-tool-results.ts`.

use serde_json::{Value, json};

fn json_results(parts: &[Value]) -> Vec<Value> {
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("json"))
        .filter_map(|part| part.get("value").cloned())
        .collect()
}

/// `read_files` results with file content replaced by a flag.
pub fn simplify_read_file_results(parts: &[Value]) -> Vec<Value> {
    let values = json_results(parts);
    let entries = values
        .first()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let simplified: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "path": entry.get("path").cloned().unwrap_or(Value::Null),
                "contentOmittedForLength": true,
            })
        })
        .collect();
    vec![json!({"type": "json", "value": simplified})]
}

/// `run_terminal_command` results without stdout, unless still running or failed.
pub fn simplify_terminal_command_results(parts: &[Value]) -> Vec<Value> {
    let clone = parts.to_vec();
    let Some(Value::Object(content)) = json_results(parts).first().cloned() else {
        return vec![json!({
            "type": "json",
            "value": {"command": "", "stdoutOmittedForLength": true},
        })];
    };
    if content.contains_key("processId") || content.contains_key("errorMessage") {
        return clone;
    }
    let command = content.get("command").cloned().unwrap_or(Value::Null);
    let message = content
        .get("message")
        .filter(|message| match message {
            Value::String(text) => !text.is_empty(),
            Value::Null => false,
            _ => true,
        })
        .cloned();
    let mut simplified = serde_json::Map::new();
    simplified.insert("command".to_string(), command);
    if let Some(message) = message {
        simplified.insert("message".to_string(), message);
    }
    simplified.insert("stdoutOmittedForLength".to_string(), Value::Bool(true));
    if let Some(exit_code) = content.get("exitCode").filter(|value| !value.is_null()) {
        simplified.insert("exitCode".to_string(), exit_code.clone());
    }
    vec![json!({"type": "json", "value": Value::Object(simplified)})]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_files_keeps_only_paths() {
        let parts = vec![json!({"type": "json", "value": [
            {"path": "a.rs", "content": "secret"}
        ]})];
        let out = simplify_read_file_results(&parts);
        assert_eq!(
            out[0]["value"],
            json!([{"path": "a.rs", "contentOmittedForLength": true}])
        );
    }

    #[test]
    fn terminal_results_omit_stdout_but_keep_running_ones() {
        let done = vec![json!({"type": "json", "value": {"command": "ls", "message": "m", "stdout": "x", "exitCode": 0}})];
        let out = simplify_terminal_command_results(&done);
        assert_eq!(
            out[0]["value"],
            json!({"command": "ls", "message": "m", "stdoutOmittedForLength": true, "exitCode": 0})
        );
        let running = vec![json!({"type": "json", "value": {"command": "ls", "processId": "p1"}})];
        assert_eq!(simplify_terminal_command_results(&running), running);
        let bad = vec![json!({"type": "json", "value": "nope"})];
        assert_eq!(
            simplify_terminal_command_results(&bad)[0]["value"],
            json!({"command": "", "stdoutOmittedForLength": true})
        );
    }
}
