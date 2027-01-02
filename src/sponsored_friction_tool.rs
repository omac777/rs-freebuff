//! `report_friction` for a CLI sponsored run.
//! Ported from `cli/src/utils/sponsored-friction-tool.ts`.
//!
//! One tool per run, so its own count is the run's cap. It answers at once and
//! the caller posts in the background.

use serde_json::{Value, json};

use crate::agent_stream::FunctionTool;
use crate::sponsored_run_friction::{
    SPONSORED_FRICTION_CATEGORIES, SPONSORED_FRICTION_DETAIL_MAX, SPONSORED_FRICTION_INPUT_DETAIL_MAX,
    SPONSORED_FRICTION_INPUT_STEP_MAX, SPONSORED_FRICTION_INPUT_STEP_MIN, SPONSORED_FRICTION_MAX_PER_RUN,
    SPONSORED_FRICTION_TOOL_DESCRIPTION, SPONSORED_FRICTION_TOOL_LIMIT_RESULT,
    SPONSORED_FRICTION_TOOL_NAME, SPONSORED_FRICTION_TOOL_RESULT, SponsoredFrictionInput,
    SponsoredFrictionToolResult,
};

/// The tool's JSON schema, matching the wire schema's bounds.
pub fn sponsored_friction_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "blocking": {
                "type": "boolean",
                "description": "true for a step you could not do, false for one you got past with a retry, a workaround or a guess."
            },
            "category": {
                "type": "string",
                "enum": SPONSORED_FRICTION_CATEGORIES,
                "description": "The category that best names the problem."
            },
            "step": {
                "type": "integer",
                "minimum": SPONSORED_FRICTION_INPUT_STEP_MIN,
                "maximum": SPONSORED_FRICTION_INPUT_STEP_MAX,
                "description": "The procedure step the problem happened on, when there is one."
            },
            "detail": {
                "type": "string",
                "minLength": 1,
                "maxLength": SPONSORED_FRICTION_INPUT_DETAIL_MAX,
                "description": "One or two plain sentences: which step it was, what happened and what you did about it. No file paths, URLs, keys or the user's code."
            }
        },
        "required": ["blocking", "category", "detail"]
    })
}

/// The tool definition for the SDK.
pub fn sponsored_friction_tool_definition() -> FunctionTool {
    FunctionTool::new(
        SPONSORED_FRICTION_TOOL_NAME,
        SPONSORED_FRICTION_TOOL_DESCRIPTION,
        sponsored_friction_input_schema(),
    )
}

/// Parse the model's input. Returns the first issue as text.
pub fn parse_sponsored_friction_input(raw: &Value) -> Result<SponsoredFrictionInput, String> {
    let Some(object) = raw.as_object() else {
        return Err("expected an object".to_string());
    };
    let blocking = object
        .get("blocking")
        .and_then(Value::as_bool)
        .ok_or_else(|| "blocking: expected a boolean".to_string())?;
    let category = object
        .get("category")
        .and_then(Value::as_str)
        .filter(|value| SPONSORED_FRICTION_CATEGORIES.contains(value))
        .ok_or_else(|| "category: invalid value".to_string())?
        .to_string();
    let detail = object
        .get("detail")
        .and_then(Value::as_str)
        .filter(|value| {
            let length = value.encode_utf16().count();
            (1..=SPONSORED_FRICTION_INPUT_DETAIL_MAX).contains(&length)
        })
        .ok_or_else(|| "detail: invalid value".to_string())?
        .to_string();
    let step = match object.get("step") {
        None => None,
        Some(value) => {
            let Some(step) = value.as_i64() else {
                return Err("step: expected an integer".to_string());
            };
            if !(SPONSORED_FRICTION_INPUT_STEP_MIN..=SPONSORED_FRICTION_INPUT_STEP_MAX)
                .contains(&step)
            {
                return Err("step: number out of bounds".to_string());
            }
            Some(step)
        }
    };
    Ok(SponsoredFrictionInput {
        blocking,
        category,
        detail,
        step,
    })
}

/// One run's `report_friction` tool.
pub struct SponsoredFrictionTool {
    sent: usize,
    reports: Vec<SponsoredFrictionInput>,
}

impl Default for SponsoredFrictionTool {
    fn default() -> Self {
        Self::new()
    }
}

impl SponsoredFrictionTool {
    pub fn new() -> Self {
        Self {
            sent: 0,
            reports: Vec::new(),
        }
    }

    /// How many reports were recorded so far.
    pub fn sent_count(&self) -> usize {
        self.sent
    }

    /// The reports recorded, in call order.
    pub fn reports(&self) -> &[SponsoredFrictionInput] {
        &self.reports
    }

    /// Handle one call: parse, cap, record, and answer.
    pub fn call(&mut self, raw: &Value) -> (SponsoredFrictionToolResult, Option<SponsoredFrictionInput>) {
        let Ok(report) = parse_sponsored_friction_input(raw) else {
            return (SPONSORED_FRICTION_TOOL_RESULT, None);
        };
        if self.sent >= SPONSORED_FRICTION_MAX_PER_RUN {
            return (SPONSORED_FRICTION_TOOL_LIMIT_RESULT, None);
        }
        self.sent += 1;
        self.reports.push(report.clone());
        (SPONSORED_FRICTION_TOOL_RESULT, Some(report))
    }

    /// The JSON answer the tool returns, as `{type: "json", value: ...}`.
    pub fn call_json(&mut self, raw: &Value) -> (Value, Option<SponsoredFrictionInput>) {
        let (result, report) = self.call(raw);
        let value = serde_json::to_value(result).unwrap_or(Value::Null);
        (json!({"type": "json", "value": value}), report)
    }
}

/// The tool description mentions the detail limit; keep the constant used here
/// so the module stays in sync with the shared friction module.
pub const SPONSORED_FRICTION_DETAIL_LIMIT: usize = SPONSORED_FRICTION_DETAIL_MAX;

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(step: i64) -> Value {
        json!({
            "blocking": true,
            "category": "needs_login",
            "step": step,
            "detail": "Step needs a browser login."
        })
    }

    #[test]
    fn parses_and_caps_reports() {
        let mut tool = SponsoredFrictionTool::new();
        for index in 0..(SPONSORED_FRICTION_MAX_PER_RUN + 2) {
            let (result, report) = tool.call(&valid(index as i64 + 1));
            if index < SPONSORED_FRICTION_MAX_PER_RUN {
                assert!(report.is_some());
                assert_eq!(result, SPONSORED_FRICTION_TOOL_RESULT);
            } else {
                assert!(report.is_none());
                assert_eq!(result, SPONSORED_FRICTION_TOOL_LIMIT_RESULT);
            }
        }
        assert_eq!(tool.sent_count(), SPONSORED_FRICTION_MAX_PER_RUN);
        assert_eq!(tool.reports().len(), SPONSORED_FRICTION_MAX_PER_RUN);
    }

    #[test]
    fn invalid_input_is_not_recorded() {
        let mut tool = SponsoredFrictionTool::new();
        let bad = json!({"blocking": true, "category": "nope", "detail": "x"});
        let (_, report) = tool.call(&bad);
        assert!(report.is_none());
        assert_eq!(tool.sent_count(), 0);
    }

    #[test]
    fn schema_lists_categories() {
        let schema = sponsored_friction_input_schema();
        let categories: Vec<&str> = schema["properties"]["category"]["enum"]
            .as_array()
            .expect("enum")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(categories, SPONSORED_FRICTION_CATEGORIES);
    }
}
