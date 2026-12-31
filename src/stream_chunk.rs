//! Provider stream chunk shapes, ported from `StreamChunk` in
//! `common/src/types/contracts/llm.ts`.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamRecoverySource {
    StreamInterrupted,
    OutputLimit,
    ProviderError,
}

impl StreamRecoverySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StreamInterrupted => "stream-interrupted",
            Self::OutputLimit => "output-limit",
            Self::ProviderError => "provider-error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallChunk {
    pub tool_call_id: String,
    pub tool_name: String,
    pub input: Value,
    pub provider_options: Option<Value>,
}

/// One chunk from the model stream. `ToolInput` is display only: the call runs
/// from its `ToolCall` chunk with the same id.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamChunk {
    Text {
        text: String,
        agent_id: Option<String>,
    },
    Reasoning {
        text: String,
        provider_options: Option<Value>,
    },
    ToolInput {
        id: String,
        tool_name: String,
        delta: String,
    },
    ToolCall(ToolCallChunk),
    Error {
        message: String,
        source: Option<StreamRecoverySource>,
        detail: Option<String>,
    },
}

impl StreamChunk {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Reasoning { .. } => "reasoning",
            Self::ToolInput { .. } => "tool-input",
            Self::ToolCall(_) => "tool-call",
            Self::Error { .. } => "error",
        }
    }
}
