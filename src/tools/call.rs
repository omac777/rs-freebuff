//! Raw tool-call parsing guard, ported from
//! `packages/agent-runtime/src/tools/tool-executor.ts` and the guards in
//! `packages/agent-runtime/src/util/truncated-write-guard.ts`.

use serde_json::{Value, json};

/// Tools whose call changes files on disk. A cut-off call to one of these gets
/// the "nothing was written" answer.
pub const FILE_MUTATING_TOOL_NAMES: [&str; 6] = [
    "write_file",
    "str_replace",
    "apply_patch",
    "propose_write_file",
    "propose_str_replace",
    "create_plan",
];

/// Tools allowed to repair a single bare string field like `{"query": foo}`.
fn bare_string_field_allowlist(tool_name: &str) -> Option<&'static [&'static str]> {
    match tool_name {
        "code_search" => Some(&["pattern"]),
        "find_files" => Some(&["prompt"]),
        "glob" => Some(&["pattern"]),
        "list_directory" => Some(&["path"]),
        "lookup_agent_info" => Some(&["agentId"]),
        "read_files" => Some(&["paths"]),
        "read_subtree" => Some(&["paths"]),
        "read_url" => Some(&["url"]),
        "skill" => Some(&["name"]),
        "web_search" => Some(&["query"]),
        _ => None,
    }
}

/// True when `text` is the start of a JSON object, array or string that stops
/// before it is closed: the shape of arguments cut off mid-generation.
pub fn is_truncated_json_prefix(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let first = trimmed.chars().next().unwrap_or('\0');
    if first != '{' && first != '[' && first != '"' {
        return false;
    }
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in trimmed.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => stack.push(ch),
            '}' | ']' => {
                let Some(open) = stack.pop() else {
                    return false;
                };
                if (open == '{') != (ch == '}') {
                    return false;
                }
            }
            _ => {}
        }
    }
    in_string || !stack.is_empty()
}

/// Best-effort `path` from arguments that did not parse, for the message.
pub fn extract_path_from_partial_arguments(text: &str) -> Option<String> {
    let pattern = regex::Regex::new(r#""path"\s*:\s*("(?:[^"\\]|\\.)*")"#).ok()?;
    let captures = pattern.captures(text)?;
    let raw = captures.get(1)?.as_str();
    let value: String = serde_json::from_str(raw).ok()?;
    if value.is_empty() { None } else { Some(value) }
}

fn cut_off_cause() -> &'static str {
    "the response most likely hit the output token limit, or the connection dropped mid-response"
}

/// The answer to a cut-off call to a non-file tool.
pub fn truncated_tool_call_message(tool_name: &str, path: Option<&str>) -> String {
    let cause = cut_off_cause();
    if !FILE_MUTATING_TOOL_NAMES.contains(&tool_name) {
        return format!(
            "Your {tool_name} call was cut off before its arguments were complete ({cause}), so it was not run. Re-issue it with complete arguments."
        );
    }
    let target = match path {
        Some(path) => format!("`{path}`"),
        None => "the file".to_string(),
    };
    [
        format!(
            "Your {tool_name} call was cut off before its arguments were complete ({cause}). It was NOT applied: nothing was written, and {target} is unchanged on disk."
        ),
        "Do not re-send the same oversized call, and do not conclude that the file itself is truncated.".to_string(),
        "Make smaller edits instead: change existing files with str_replace, a few targeted replacements per call. For a large new file, create it with a shorter write_file and add the remaining sections with further str_replace calls.".to_string(),
        "Never write a partial version of an existing file with write_file: it replaces the entire file with exactly what you send.".to_string(),
    ]
    .join(" ")
}

/// The answer to a cut-off call to a host-defined tool.
pub fn truncated_custom_tool_call_message(tool_name: &str, text: &str) -> String {
    let inner = if tool_name == "call_tool" {
        regex::Regex::new(r#"^\s*\{\s*"name"\s*:\s*"([\w-]+)""#)
            .ok()
            .and_then(|pattern| pattern.captures(text))
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str().to_string())
    } else {
        None
    };
    let name = inner.as_deref().unwrap_or(tool_name);
    let edit_like = name == "edit" || name.starts_with("edit_") || name.ends_with("_edit");
    if edit_like {
        format!(
            "Your {name} call was cut off, most likely because it was too long, so it was not run. Send smaller edits."
        )
    } else {
        truncated_tool_call_message(name, None)
    }
}

/// Format a raw tool input for an error message.
pub fn format_value_for_error(value: &Value, max_length: usize) -> String {
    let text = match value {
        Value::Null => "null".to_string(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| "undefined".to_string()),
    };
    let truncated = if text.chars().count() > max_length {
        let prefix: String = text.chars().take(max_length).collect();
        format!("{prefix}...(truncated)")
    } else {
        text
    };
    match value {
        Value::Null => format!("{truncated} (type: null)"),
        Value::Bool(_) => format!("{truncated} (type: boolean)"),
        Value::Number(_) => format!("{truncated} (type: number)"),
        Value::String(_) => format!("{truncated} (type: string)"),
        Value::Array(_) | Value::Object(_) => truncated,
    }
}

/// Message for a tool this agent does not have right now.
pub fn unavailable_tool_message(tool_name: &str) -> String {
    format!(
        "Tool `{tool_name}` is not currently available. The tools you can use can change during a conversation (plan mode, or the user's computer going offline, removes some), so use only the tools in your latest instructions. If the one you need is gone, tell the user what you would do with it instead of calling it again."
    )
}

/// The shape hint appended to a validation error for edit tools.
pub fn tool_validation_hint(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "str_replace" | "propose_str_replace" => Some(
            "Expected shape: { \"path\": string, \"replacements\": [{ \"oldString\": string, \"newString\": string, \"allowMultiple\"?: boolean }] }.",
        ),
        "write_file" | "propose_write_file" => Some(
            "Expected shape: { \"path\": string, \"content\": string, \"instructions\"?: string }. Quote string values and escape newlines/quotes inside content.",
        ),
        _ => None,
    }
}

/// Summarize missing required `oldString`/`newString` fields in a
/// `str_replace` validation failure.
pub fn summarize_missing_replacement_fields(tool_name: &str, issues: &[Value]) -> Option<String> {
    if tool_name != "str_replace" && tool_name != "propose_str_replace" {
        return None;
    }
    let mut missing = Vec::new();
    for issue in issues {
        let is_missing_string = issue.get("code").and_then(Value::as_str) == Some("invalid_type")
            && issue.get("expected").and_then(Value::as_str) == Some("string")
            && issue
                .get("message")
                .and_then(Value::as_str)
                .is_some_and(|message| message.contains("received undefined"));
        let path = issue.get("path").and_then(Value::as_array);
        let root = path.and_then(|path| path.first()).and_then(Value::as_str);
        let index = path.and_then(|path| path.get(1)).and_then(Value::as_u64);
        let field = path.and_then(|path| path.get(2)).and_then(Value::as_str);
        if is_missing_string
            && root == Some("replacements")
            && let Some(index) = index
            && matches!(field, Some("oldString" | "newString"))
        {
            missing.push(format!(
                "replacements[{index}].{}",
                field.unwrap_or_default()
            ));
        }
    }
    if missing.len() != issues.len() || missing.is_empty() {
        return None;
    }
    let mut lines = vec!["Missing required replacement fields:".to_string()];
    for field in missing {
        lines.push(format!("- {field}"));
    }
    lines.push(String::new());
    lines.push("If the intent is deletion, set \"newString\": \"\" explicitly.".to_string());
    Some(lines.join("\n"))
}

/// `replacements` that arrived as unparseable text.
pub fn unparsed_replacements_summary(tool_name: &str, input: &Value) -> Option<String> {
    if tool_name != "str_replace" && tool_name != "propose_str_replace" {
        return None;
    }
    let replacements = input.get("replacements")?;
    if !replacements.is_string() {
        return None;
    }
    Some(
        "`replacements` arrived as text that is not valid JSON, usually because a double quote inside the code was not escaped. Send `replacements` as an array of { \"oldString\", \"newString\" } objects, and escape every \" inside the code as \\\".".to_string(),
    )
}

fn repair_bare_string_field_object(input: &str, tool_name: &str) -> Option<Value> {
    let allowed = bare_string_field_allowlist(tool_name)?;
    let pattern = regex::Regex::new(
        r#"^\{\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*:\s*([^"\[\]{},][^{}\[\],]*)\s*\}$"#,
    )
    .ok()?;
    let captures = pattern.captures(input.trim())?;
    let field = captures.get(1)?.as_str();
    if !allowed.contains(&field) {
        return None;
    }
    let value = captures.get(2)?.as_str().trim();
    if value.is_empty() || value == "null" || value == "undefined" {
        return None;
    }
    Some(json!({ field: value }))
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedInput {
    pub input: Value,
    pub parse_error: Option<String>,
}

/// Parse tool arguments that may arrive as a JSON string, possibly encoded more
/// than once.
pub fn parse_stringified_tool_input(input: &Value, tool_name: &str) -> ParsedInput {
    let mut parsed = input.clone();
    let mut parse_error: Option<String> = None;
    for _ in 0..3 {
        let Value::String(text) = parsed.clone() else {
            break;
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                parsed = value;
                parse_error = None;
            }
            Err(error) => {
                if let Some(repaired) = repair_bare_string_field_object(&text, tool_name) {
                    parsed = repaired;
                    parse_error = None;
                } else {
                    parse_error = Some(error.to_string());
                }
                break;
            }
        }
    }
    ParsedInput {
        input: parsed,
        parse_error,
    }
}

fn string_input_error(tool_name: &str, parse_error: Option<&str>) -> String {
    let parse_details = match parse_error {
        Some(error) => format!(
            " Parsing as JSON failed: {error}. The arguments may be malformed or incomplete."
        ),
        None => " Parsing succeeded, but the parsed value was still a string.".to_string(),
    };
    format!(
        "Invalid parameters for {tool_name}: expected the tool arguments to be an object, but received a string.{parse_details} Re-issue the tool call with the full arguments object and properly escaped string values."
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawToolCall {
    pub tool_name: String,
    pub tool_call_id: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub tool_name: String,
    pub tool_call_id: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallError {
    pub tool_name: String,
    pub tool_call_id: String,
    pub input: Value,
    pub error: String,
    /// The arguments were cut off mid-generation. The partial input is not
    /// echoed back.
    pub truncated: bool,
}

/// Parser result, matching `CodebuffToolCall | ToolCallError`.
pub type ParsedToolCall = Result<ToolCall, ToolCallError>;

/// Stand-in for a tool's parameter schema: returns the validated input or a
/// serialized list of validation issues.
pub type ToolInputValidator<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, String>;

/// Parse a raw tool call. String arguments are decoded and repaired first. The
/// optional `validate` function stands in for the tool's parameter schema: it
/// returns the validated input or a serialized list of validation issues.
pub fn parse_raw_tool_call(
    raw: RawToolCall,
    validate: Option<ToolInputValidator<'_>>,
) -> ParsedToolCall {
    let tool_name = raw.tool_name;
    let processed = parse_stringified_tool_input(&raw.input, &tool_name);

    if let Value::String(text) = &processed.input {
        if processed.parse_error.is_some() && is_truncated_json_prefix(text) {
            let path = extract_path_from_partial_arguments(text);
            return Err(ToolCallError {
                tool_name: tool_name.clone(),
                tool_call_id: raw.tool_call_id,
                input: json!({}),
                error: truncated_tool_call_message(&tool_name, path.as_deref()),
                truncated: true,
            });
        }
        return Err(ToolCallError {
            tool_name: tool_name.clone(),
            tool_call_id: raw.tool_call_id,
            input: json!({}),
            error: string_input_error(&tool_name, processed.parse_error.as_deref()),
            truncated: false,
        });
    }

    let validated = match validate {
        Some(validate) => match validate(&tool_name, &processed.input) {
            Ok(value) => value,
            Err(details) => {
                let hint = tool_validation_hint(&tool_name);
                let issues: Option<Vec<Value>> = serde_json::from_str(&details).ok();
                let summary = unparsed_replacements_summary(&tool_name, &processed.input)
                    .or_else(|| {
                        issues
                            .as_deref()
                            .and_then(|issues| summarize_missing_replacement_fields(&tool_name, issues))
                    });
                let body = match summary {
                    Some(summary) => format!("{summary}\n\nRaw validation issues:\n{details}"),
                    None => details,
                };
                let error = match hint {
                    Some(hint) => format!("Invalid parameters for {tool_name}: {body}\n\n{hint}"),
                    None => format!("Invalid parameters for {tool_name}: {body}"),
                };
                return Err(ToolCallError {
                    tool_name,
                    tool_call_id: raw.tool_call_id,
                    input: raw.input,
                    error,
                    truncated: false,
                });
            }
        },
        None => processed.input,
    };

    let mut input = validated;
    if let Value::Object(object) = &mut input {
        object.remove("codebuff_end_step");
    }
    Ok(ToolCall {
        tool_name,
        tool_call_id: raw.tool_call_id,
        input,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_prefix_is_detected() {
        assert!(is_truncated_json_prefix("{\"path\": \"a.ts\", \"content\": \"fn main"));
        assert!(is_truncated_json_prefix("[1, 2"));
        assert!(is_truncated_json_prefix("\"abc"));
        assert!(!is_truncated_json_prefix("{\"a\": 1}"));
        assert!(!is_truncated_json_prefix("{\"a\": ]"));
        assert!(!is_truncated_json_prefix("plain text"));
        assert!(!is_truncated_json_prefix("  "));
    }

    #[test]
    fn partial_path_is_extracted() {
        assert_eq!(
            extract_path_from_partial_arguments("{\"path\": \"src/a\\\"b.ts\", \"content\": \"x"),
            Some("src/a\"b.ts".to_string())
        );
        assert_eq!(extract_path_from_partial_arguments("{\"content\": \"x"), None);
    }

    #[test]
    fn truncated_messages_distinguish_file_tools() {
        let write = truncated_tool_call_message("write_file", Some("src/a.rs"));
        assert!(write.contains("NOT applied"));
        assert!(write.contains("`src/a.rs` is unchanged on disk"));
        let read = truncated_tool_call_message("read_files", None);
        assert!(read.contains("so it was not run. Re-issue it with complete arguments."));
        let edit = truncated_custom_tool_call_message("call_tool", "{\"name\":\"edit_file\",\"x");
        assert!(edit.contains("Send smaller edits."));
    }

    #[test]
    fn stringified_inputs_are_parsed_repeatedly() {
        let once = parse_stringified_tool_input(&json!("{\"path\": \"a\"}"), "read_files");
        assert_eq!(once.input, json!({"path": "a"}));
        assert!(once.parse_error.is_none());
        let twice = parse_stringified_tool_input(&json!("\"{\\\"path\\\": \\\"a\\\"}\""), "read_files");
        assert_eq!(twice.input, json!({"path": "a"}));
    }

    #[test]
    fn bare_string_fields_repair_only_allowlisted_tools() {
        let repaired = parse_stringified_tool_input(&json!("{\"query\": rust async}"), "web_search");
        assert_eq!(repaired.input, json!({"query": "rust async"}));
        let refused = parse_stringified_tool_input(&json!("{\"path\": foo}"), "write_file");
        assert!(refused.input.is_string());
        assert!(refused.parse_error.is_some());
    }

    #[test]
    fn raw_call_parse_errors_report_expected_object() {
        let error = parse_raw_tool_call(
            RawToolCall {
                tool_name: "read_files".to_string(),
                tool_call_id: "call-1".to_string(),
                input: json!("not json"),
            },
            None,
        )
        .unwrap_err();
        assert!(!error.truncated);
        assert!(error.error.contains("expected the tool arguments to be an object"));
        assert!(error.error.contains("Parsing as JSON failed"));
    }

    #[test]
    fn raw_call_truncation_has_empty_input_and_flag() {
        let error = parse_raw_tool_call(
            RawToolCall {
                tool_name: "write_file".to_string(),
                tool_call_id: "call-2".to_string(),
                input: json!("{\"path\": \"src/x.ts\", \"content\": \"const a = "),
            },
            None,
        )
        .unwrap_err();
        assert!(error.truncated);
        assert_eq!(error.input, json!({}));
        assert!(error.error.contains("`src/x.ts`"));
    }

    #[test]
    fn validation_errors_add_hint() {
        let validate = |_tool: &str, _input: &Value| {
            Err("[\n  {\"code\": \"invalid_type\"}\n]".to_string())
        };
        let error = parse_raw_tool_call(
            RawToolCall {
                tool_name: "write_file".to_string(),
                tool_call_id: "call-3".to_string(),
                input: json!({"path": "a"}),
            },
            Some(&validate),
        )
        .unwrap_err();
        assert!(error.error.starts_with("Invalid parameters for write_file: "));
        assert!(error.error.contains("Expected shape: { \"path\": string"));
        assert_eq!(error.input, json!({"path": "a"}));
    }

    #[test]
    fn valid_call_drops_end_step_marker() {
        let validate = |_tool: &str, input: &Value| Ok(input.clone());
        let call = parse_raw_tool_call(
            RawToolCall {
                tool_name: "read_files".to_string(),
                tool_call_id: "call-4".to_string(),
                input: json!({"paths": ["a"], "codebuff_end_step": true}),
            },
            Some(&validate),
        )
        .unwrap();
        assert_eq!(call.input, json!({"paths": ["a"]}));
    }

    #[test]
    fn error_formatting_truncates_long_values() {
        let long = format_value_for_error(&json!({"text": "x".repeat(600)}), 500);
        assert!(long.ends_with("...(truncated)"));
        assert_eq!(format_value_for_error(&json!(null), 500), "null (type: null)");
        assert!(unavailable_tool_message("write_file").contains("Tool `write_file` is not currently available."));
    }
}
