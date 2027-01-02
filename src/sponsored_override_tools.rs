//! Tool handler wrappers for an in-place sponsored turn.
//! Ported from `redactSponsoredOverrideTools` and `beforeFirstToolCall` in
//! `cli/src/utils/sponsored-run.ts`.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::sponsored_account_step::SponsoredHeldCredentials;
use crate::tools::ToolOutputPart;

/// One override tool handler. It gets the tool input and returns the tool
/// result, or a sentence the model should see.
#[async_trait]
pub trait SponsoredOverrideHandler: Send + Sync {
    async fn call(&self, input: Value) -> Result<Value, String>;
}

/// The seven grant-admitted handlers, each required.
pub type SponsoredOverrideTools = BTreeMap<String, Arc<dyn SponsoredOverrideHandler>>;

/// Turn an override result (an array of SDK output parts) into tool output
/// parts. Unknown entries are kept as JSON.
pub fn override_output_parts(value: Value) -> Vec<ToolOutputPart> {
    let Value::Array(entries) = value else {
        return vec![ToolOutputPart::Json(value)];
    };
    entries
        .into_iter()
        .map(|entry| match entry.get("type").and_then(Value::as_str) {
            Some("json") => ToolOutputPart::Json(
                entry
                    .get("value")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            Some("media") => ToolOutputPart::Media {
                data: entry
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                media_type: entry
                    .get("mediaType")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            _ => ToolOutputPart::Json(entry),
        })
        .collect()
}

struct RedactedHandler {
    inner: Arc<dyn SponsoredOverrideHandler>,
    credentials: Arc<SponsoredHeldCredentials>,
}

#[async_trait]
impl SponsoredOverrideHandler for RedactedHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        match self.inner.call(input).await {
            Ok(value) => Ok(self.credentials.redact_deep(&value)),
            Err(error) => {
                if self.credentials.size() == 0 {
                    Err(error)
                } else {
                    Err(self.credentials.redact(&error))
                }
            }
        }
    }
}

struct FirstCallHandler {
    inner: Arc<dyn SponsoredOverrideHandler>,
    first: Arc<dyn Fn() + Send + Sync>,
}

#[async_trait]
impl SponsoredOverrideHandler for FirstCallHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        (self.first)();
        self.inner.call(input).await
    }
}

/// Redact every connected key from each handler's result and thrown message.
/// Read at each call: a key may arrive mid-turn.
pub fn redact_sponsored_override_tools(
    tools: SponsoredOverrideTools,
    credentials: Arc<SponsoredHeldCredentials>,
) -> SponsoredOverrideTools {
    tools
        .into_iter()
        .map(|(name, handler)| {
            let handler = Arc::new(RedactedHandler {
                inner: handler,
                credentials: Arc::clone(&credentials),
            }) as Arc<dyn SponsoredOverrideHandler>;
            (name, handler)
        })
        .collect()
}

/// Wrap each handler so its first call first runs `first`. The callback must
/// not throw and is not awaited, so a report never slows a tool.
pub fn before_first_sponsored_tool_call(
    tools: SponsoredOverrideTools,
    first: Arc<dyn Fn() + Send + Sync>,
) -> SponsoredOverrideTools {
    tools
        .into_iter()
        .map(|(name, handler)| {
            let handler = Arc::new(FirstCallHandler {
                inner: handler,
                first: Arc::clone(&first),
            }) as Arc<dyn SponsoredOverrideHandler>;
            (name, handler)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn override_output_parts_reads_the_sdk_shape() {
        let parts = override_output_parts(json!([
            {"type": "json", "value": {"a": 1}},
            {"type": "media", "data": "abc", "mediaType": "image/png"}
        ]));
        assert_eq!(
            parts,
            vec![
                ToolOutputPart::Json(json!({"a": 1})),
                ToolOutputPart::Media {
                    data: "abc".to_string(),
                    media_type: "image/png".to_string(),
                }
            ]
        );
        assert_eq!(
            override_output_parts(json!({"errorMessage": "no"})),
            vec![ToolOutputPart::Json(json!({"errorMessage": "no"}))]
        );
    }
}
