//! Stateful stream XML parser that extracts tool calls from
//! `<codebuff_tool_call>` XML and filters them out of the text stream.
//! Ported from `packages/agent-runtime/src/util/stream-xml-parser.ts`.

use serde_json::{Value, json};

const TOOL_NAME_PARAM: &str = "cb_tool_name";
const ENDS_AGENT_STEP_PARAM: &str = "cb_easp";
const TOOL_XML_NAME: &str = "codebuff_tool_call";
const START_TOOL_TAG: &str = "<codebuff_tool_call>";
const END_TOOL_TAG: &str = "</codebuff_tool_call>";

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedToolCall {
    pub tool_name: String,
    pub input: Value,
}

/// Text held back at a chunk boundary because it may begin the next tag,
/// whether we are inside a tool call, and the body of the open call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamParserState {
    pub buffer: String,
    pub inside_tool_call: bool,
    pub tool_call_body: Vec<String>,
}

pub fn create_stream_parser_state() -> StreamParserState {
    StreamParserState::default()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseResult {
    pub filtered_text: String,
    pub tool_calls: Vec<ParsedToolCall>,
}

/// Length of the overlap between the end of `text` and the start of `tag`.
fn find_partial_tag_match(text: &str, tag: &str) -> usize {
    let max_overlap = text.chars().count().min(tag.chars().count().saturating_sub(1));
    for len in (1..=max_overlap).rev() {
        let suffix: String = text
            .chars()
            .skip(text.chars().count() - len)
            .collect();
        let prefix: String = tag.chars().take(len).collect();
        if suffix == prefix {
            return len;
        }
    }
    0
}

/// Keep all but the last `len` characters.
fn drop_suffix(text: &str, len: usize) -> String {
    let count = text.chars().count();
    text.chars().take(count.saturating_sub(len)).collect()
}

fn tail_chars(text: &str, len: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(len)).collect()
}

fn parse_tool_call_content(content: &str) -> Option<ParsedToolCall> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(Value::Object(mut parsed)) = serde_json::from_str::<Value>(trimmed) else {
        return None;
    };
    let tool_name = parsed.get(TOOL_NAME_PARAM)?.as_str()?.to_string();
    parsed.remove(TOOL_NAME_PARAM);
    parsed.remove(ENDS_AGENT_STEP_PARAM);
    Some(ParsedToolCall {
        tool_name,
        input: Value::Object(parsed),
    })
}

/// Parse one stream chunk with the mutable parser state.
pub fn parse_stream_chunk(chunk: &str, state: &mut StreamParserState) -> ParseResult {
    if chunk.is_empty() {
        return ParseResult::default();
    }
    let mut text = format!("{}{chunk}", state.buffer);
    state.buffer.clear();
    let mut filtered_text = String::new();
    let mut tool_calls = Vec::new();

    while !text.is_empty() {
        if state.inside_tool_call {
            if let Some(end_index) = text.find(END_TOOL_TAG) {
                state.tool_call_body.push(text[..end_index].to_string());
                let body = state.tool_call_body.join("");
                if let Some(call) = parse_tool_call_content(&body) {
                    tool_calls.push(call);
                }
                state.tool_call_body.clear();
                text = text[end_index + END_TOOL_TAG.len()..].to_string();
                state.inside_tool_call = false;
            } else {
                let partial_end = find_partial_tag_match(&text, END_TOOL_TAG);
                state
                    .tool_call_body
                    .push(drop_suffix(&text, partial_end));
                state.buffer = tail_chars(&text, partial_end);
                text.clear();
            }
        } else if let Some(start_index) = text.find(START_TOOL_TAG) {
            filtered_text.push_str(&text[..start_index]);
            text = text[start_index + START_TOOL_TAG.len()..].to_string();
            state.inside_tool_call = true;
        } else {
            let partial_start = find_partial_tag_match(&text, START_TOOL_TAG);
            if partial_start > 0 {
                filtered_text.push_str(&drop_suffix(&text, partial_start));
                state.buffer = tail_chars(&text, partial_start);
                text.clear();
            } else {
                filtered_text.push_str(&text);
                text.clear();
            }
        }
    }
    ParseResult {
        filtered_text,
        tool_calls,
    }
}

#[allow(dead_code)]
fn _json_shape() -> Value {
    json!({ "cb_tool_name": TOOL_NAME_PARAM, "xml": TOOL_XML_NAME })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_complete_tool_call_and_keeps_text_around_it() {
        let mut state = create_stream_parser_state();
        let chunk = "before <codebuff_tool_call>{\"cb_tool_name\":\"read_files\",\"paths\":[\"a.ts\"],\"cb_easp\":true}</codebuff_tool_call> after";
        let result = parse_stream_chunk(chunk, &mut state);
        assert_eq!(result.filtered_text, "before  after");
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].tool_name, "read_files");
        assert_eq!(result.tool_calls[0].input, json!({"paths": ["a.ts"]}));
    }

    #[test]
    fn holds_partial_tags_across_chunks() {
        let mut state = create_stream_parser_state();
        let first = parse_stream_chunk("hello <codebuff_tool", &mut state);
        assert_eq!(first.filtered_text, "hello ");
        assert_eq!(state.buffer, "<codebuff_tool");
        let second = parse_stream_chunk(
            "_call>{\"cb_tool_name\":\"glob\",\"pattern\":\"*.rs\"}</codebuff_tool_call>!",
            &mut state,
        );
        assert_eq!(second.filtered_text, "!");
        assert_eq!(second.tool_calls[0].tool_name, "glob");
        assert!(!state.inside_tool_call);
    }

    #[test]
    fn bad_json_is_skipped() {
        let mut state = create_stream_parser_state();
        let result = parse_stream_chunk(
            "<codebuff_tool_call>{bad}</codebuff_tool_call>",
            &mut state,
        );
        assert!(result.tool_calls.is_empty());
    }
}
