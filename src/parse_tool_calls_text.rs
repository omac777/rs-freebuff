//! Parse `<codebuff_tool_call>` XML blocks out of plain text, keeping text and
//! tool calls in order. Ported from
//! `packages/agent-runtime/src/util/parse-tool-calls-from-text.ts`.

use serde_json::Value;

pub const START_TOOL_TAG: &str = "<codebuff_tool_call>";
pub const END_TOOL_TAG: &str = "</codebuff_tool_call>";
pub const TOOL_NAME_PARAM: &str = "cb_tool_name";
const ENDS_AGENT_STEP_PARAM: &str = "cb_easp";

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedSegment {
    Text(String),
    ToolCall { tool_name: String, input: Value },
}

/// Split text into text and tool-call segments in order of appearance.
pub fn parse_text_with_tool_calls(text: &str) -> Vec<ParsedSegment> {
    let mut segments = Vec::new();
    let mut last_index = 0usize;
    let mut search_from = 0usize;

    while let Some(found) = text[search_from..].find(START_TOOL_TAG) {
        let start = search_from + found;
        let body_start = start + START_TOOL_TAG.len();
        let Some(end_found) = text[body_start..].find(END_TOOL_TAG) else {
            break;
        };
        let end = body_start + end_found;
        let match_end = end + END_TOOL_TAG.len();

        if start > last_index {
            let text_before = text[last_index..start].trim();
            if !text_before.is_empty() {
                segments.push(ParsedSegment::Text(text_before.to_string()));
            }
        }

        let json_content = text[body_start..end].trim();
        if let Ok(Value::Object(mut parsed)) = serde_json::from_str::<Value>(json_content)
            && let Some(tool_name) = parsed
                .get(TOOL_NAME_PARAM)
                .and_then(Value::as_str)
                .map(str::to_string)
        {
            parsed.remove(TOOL_NAME_PARAM);
            parsed.remove(ENDS_AGENT_STEP_PARAM);
            segments.push(ParsedSegment::ToolCall {
                tool_name,
                input: Value::Object(parsed),
            });
        }

        last_index = match_end;
        search_from = match_end;
    }

    if last_index < text.len() {
        let text_after = text[last_index..].trim();
        if !text_after.is_empty() {
            segments.push(ParsedSegment::Text(text_after.to_string()));
        }
    }
    segments
}

/// Only the tool calls in a text.
pub fn parse_tool_calls_from_text(text: &str) -> Vec<(String, Value)> {
    parse_text_with_tool_calls(text)
        .into_iter()
        .filter_map(|segment| match segment {
            ParsedSegment::ToolCall { tool_name, input } => Some((tool_name, input)),
            ParsedSegment::Text(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_text_and_calls_in_order() {
        let text = "Some text before\n<codebuff_tool_call>\n{\n  \"cb_tool_name\": \"read_files\",\n  \"paths\": [\"file.ts\"],\n  \"cb_easp\": true\n}\n</codebuff_tool_call>\nSome text after";
        let segments = parse_text_with_tool_calls(text);
        assert_eq!(
            segments,
            vec![
                ParsedSegment::Text("Some text before".into()),
                ParsedSegment::ToolCall {
                    tool_name: "read_files".into(),
                    input: json!({"paths": ["file.ts"]}),
                },
                ParsedSegment::Text("Some text after".into()),
            ]
        );
    }

    #[test]
    fn skips_malformed_json_and_missing_names() {
        let text = "<codebuff_tool_call>{bad}</codebuff_tool_call><codebuff_tool_call>{\"x\":1}</codebuff_tool_call>";
        assert!(parse_text_with_tool_calls(text).is_empty());
    }
}
