//! A one-shot model request stream for background requests (task check, turn
//! review, project profile). Mirrors `SummaryStream` and `PromptAiSdkStreamFn`
//! in `conversation-summary.ts` and `contracts/llm.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::stream_chunk::StreamChunk;

#[derive(Debug, Clone, Default)]
pub struct ModelRequest {
    pub messages: Vec<Value>,
    /// Absent: the model's own limit.
    pub max_output_tokens: Option<u64>,
    /// Sent as `codebuff_metadata` on the request.
    pub extra_codebuff_metadata: BTreeMap<String, String>,
}

pub trait ModelRequestStream {
    fn next(&mut self) -> Option<StreamChunk>;
}

/// Starts background model requests. The host supplies the provider.
pub trait ModelRequestFactory {
    fn stream(&mut self, request: ModelRequest) -> Box<dyn ModelRequestStream>;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    pub struct MockRequestStream {
        pub chunks: VecDeque<StreamChunk>,
    }

    impl ModelRequestStream for MockRequestStream {
        fn next(&mut self) -> Option<StreamChunk> {
            self.chunks.pop_front()
        }
    }

    #[derive(Default)]
    pub struct MockRequestFactory {
        pub requests: Vec<ModelRequest>,
        pub responses: Vec<Vec<StreamChunk>>,
    }

    impl ModelRequestFactory for MockRequestFactory {
        fn stream(&mut self, request: ModelRequest) -> Box<dyn ModelRequestStream> {
            self.requests.push(request);
            let chunks = if self.responses.is_empty() {
                Vec::new()
            } else {
                self.responses.remove(0)
            };
            Box::new(MockRequestStream {
                chunks: chunks.into(),
            })
        }
    }
}
