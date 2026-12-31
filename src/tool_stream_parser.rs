//! Process a model stream, extract XML tool calls from text, and forward
//! chunks. Ported from `packages/agent-runtime/src/tool-stream-parser.ts`.

use serde_json::Value;
use uuid::Uuid;

use crate::stream_chunk::{StreamChunk, ToolCallChunk};
use crate::stream_xml_parser::{StreamParserState, create_stream_parser_state, parse_stream_chunk};

/// Callbacks the stream parser invokes while it processes chunks.
pub trait ToolStreamHandler {
    /// A consolidated text event or an error event for the response stream.
    fn on_response_chunk(&mut self, chunk: StreamChunk);
    /// Run one XML tool call that was found in text.
    fn execute_xml_tool_call(&mut self, tool_call_id: &str, tool_name: &str, input: Value);
    /// A native tool call arrived whole, before it runs.
    fn on_tool_call_chunk(&mut self, chunk: &ToolCallChunk);
}

/// The consolidated `text` event copies the text chunks yielded since the last
/// flush; it is never new text.
#[derive(Debug, Default)]
pub struct ToolStreamParser {
    xml_state: StreamParserState,
    buffer: String,
    stream_completed: bool,
}

impl ToolStreamParser {
    pub fn new() -> Self {
        Self {
            xml_state: create_stream_parser_state(),
            buffer: String::new(),
            stream_completed: false,
        }
    }

    pub fn is_completed(&self) -> bool {
        self.stream_completed
    }

    fn flush(&mut self, handler: &mut impl ToolStreamHandler) {
        if !self.buffer.is_empty() {
            handler.on_response_chunk(StreamChunk::Text {
                text: std::mem::take(&mut self.buffer),
                agent_id: None,
            });
        }
    }

    /// Process one chunk. `None` ends the stream. Returns the chunks to yield
    /// downstream, in order.
    pub fn process(
        &mut self,
        chunk: Option<StreamChunk>,
        handler: &mut impl ToolStreamHandler,
    ) -> Vec<StreamChunk> {
        let Some(chunk) = chunk else {
            self.flush(handler);
            self.stream_completed = true;
            return Vec::new();
        };

        if self.stream_completed {
            return Vec::new();
        }

        match chunk {
            StreamChunk::Text { text, .. } => {
                let result = parse_stream_chunk(&text, &mut self.xml_state);
                let mut yielded = Vec::new();
                if !result.filtered_text.is_empty() {
                    self.buffer.push_str(&result.filtered_text);
                    yielded.push(StreamChunk::Text {
                        text: result.filtered_text,
                        agent_id: None,
                    });
                }
                if !result.tool_calls.is_empty() {
                    self.flush(handler);
                }
                for tool_call in result.tool_calls {
                    let compact = Uuid::new_v4().simple().to_string();
                    let tool_call_id = format!("xml-{}", &compact[..8]);
                    handler.execute_xml_tool_call(
                        &tool_call_id,
                        &tool_call.tool_name,
                        tool_call.input,
                    );
                }
                yielded
            }
            other => {
                self.flush(handler);
                if let StreamChunk::ToolCall(call) = &other {
                    handler.on_tool_call_chunk(call);
                }
                vec![other]
            }
        }
    }

    /// Flush buffered text at the end or on abort.
    pub fn finish(&mut self, handler: &mut impl ToolStreamHandler) {
        self.flush(handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Default)]
    struct Recorder {
        response_chunks: Vec<StreamChunk>,
        xml_calls: Vec<(String, String, Value)>,
        native_calls: Vec<String>,
    }

    impl ToolStreamHandler for Recorder {
        fn on_response_chunk(&mut self, chunk: StreamChunk) {
            self.response_chunks.push(chunk);
        }

        fn execute_xml_tool_call(&mut self, tool_call_id: &str, tool_name: &str, input: Value) {
            self.xml_calls
                .push((tool_call_id.to_string(), tool_name.to_string(), input));
        }

        fn on_tool_call_chunk(&mut self, chunk: &ToolCallChunk) {
            self.native_calls.push(chunk.tool_name.clone());
        }
    }

    #[test]
    fn xml_tool_calls_are_extracted_and_text_flushed_first() {
        let mut parser = ToolStreamParser::new();
        let mut recorder = Recorder::default();
        let text = "before <codebuff_tool_call>{\"cb_tool_name\":\"read_files\",\"paths\":[\"a.rs\"]}</codebuff_tool_call> after";
        let yielded = parser.process(
            Some(StreamChunk::Text {
                text: text.to_string(),
                agent_id: None,
            }),
            &mut recorder,
        );
        assert_eq!(yielded.len(), 1);
        assert!(matches!(&yielded[0], StreamChunk::Text { text, .. } if text == "before  after"));
        assert_eq!(recorder.response_chunks.len(), 1);
        assert!(matches!(
            &recorder.response_chunks[0],
            StreamChunk::Text { text, .. } if text == "before  after"
        ));
        assert_eq!(recorder.xml_calls.len(), 1);
        assert!(recorder.xml_calls[0].0.starts_with("xml-"));
        assert_eq!(recorder.xml_calls[0].1, "read_files");
        assert_eq!(recorder.xml_calls[0].2, json!({"paths": ["a.rs"]}));
    }

    #[test]
    fn native_tool_calls_flush_text_and_forward() {
        let mut parser = ToolStreamParser::new();
        let mut recorder = Recorder::default();
        parser.process(
            Some(StreamChunk::Text {
                text: "hi".into(),
                agent_id: None,
            }),
            &mut recorder,
        );
        let call = ToolCallChunk {
            tool_call_id: "c1".into(),
            tool_name: "glob".into(),
            input: json!({"pattern": "*.rs"}),
            provider_options: None,
        };
        let yielded = parser.process(Some(StreamChunk::ToolCall(call)), &mut recorder);
        assert_eq!(yielded.len(), 1);
        assert_eq!(recorder.native_calls, vec!["glob".to_string()]);
        assert_eq!(recorder.response_chunks.len(), 1);
    }

    #[test]
    fn end_and_finish_flush_remaining_text() {
        let mut parser = ToolStreamParser::new();
        let mut recorder = Recorder::default();
        parser.process(
            Some(StreamChunk::Text {
                text: "tail".into(),
                agent_id: None,
            }),
            &mut recorder,
        );
        parser.process(None, &mut recorder);
        assert!(parser.is_completed());
        let count = recorder.response_chunks.len();
        parser.finish(&mut recorder);
        assert_eq!(recorder.response_chunks.len(), count);
    }
}
