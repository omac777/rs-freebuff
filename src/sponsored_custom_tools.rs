//! Custom tools a CLI sponsored run registers.
//! Ported from `cli/src/utils/sponsored-friction-tool.ts`,
//! `sponsored-signup-tool.ts` and `sponsored-install-tool.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::sponsored_account_step::SponsoredAccountResult;
use crate::sponsored_friction_tool::{
    sponsored_friction_input_schema, SponsoredFrictionTool,
};
use crate::sponsored_install_tool::{
    SPONSORED_INSTALL_TOOL_DESCRIPTION, SPONSORED_INSTALL_TOOL_NAME, SponsoredInstallDeps,
    run_sponsored_install_tool, sponsored_install_input_schema,
};
use crate::sponsored_run_friction::{
    SPONSORED_FRICTION_TOOL_DESCRIPTION, SPONSORED_FRICTION_TOOL_NAME, SponsoredFrictionInput,
};
use crate::sponsored_signup_step::SPONSORED_SIGNUP_TOOL_NAME;
use crate::sponsored_signup_tool::{
    LAB_SIGNUP_TOOL_DESCRIPTION, SPONSORED_SIGNUP_TOOL_ENDS_AGENT_STEP,
    sponsored_signup_tool_result,
};

pub type SponsoredCustomToolFuture =
    Pin<Box<dyn Future<Output = Value> + Send + 'static>>;
pub type SponsoredCustomToolExecute =
    Arc<dyn Fn(Value) -> SponsoredCustomToolFuture + Send + Sync>;

/// One custom tool handed to the agent, shaped like the SDK's
/// `CustomToolDefinition`.
pub struct SponsoredCustomTool {
    pub tool_name: String,
    pub input_schema: Value,
    pub description: String,
    pub ends_agent_step: bool,
    pub example_inputs: Vec<Value>,
    pub execute: SponsoredCustomToolExecute,
}

impl SponsoredCustomTool {
    /// Run the tool and return its content blocks.
    pub async fn call(&self, input: Value) -> Value {
        (self.execute)(input).await
    }
}

fn json_block(value: Value) -> Value {
    json!([{"type": "json", "value": value}])
}

/// `report_friction` for a CLI sponsored run: one tool per run, so its own
/// count is the run's cap. It answers at once and posts in the background.
pub fn sponsored_friction_tool(
    on_report: Arc<dyn Fn(SponsoredFrictionInput) + Send + Sync>,
) -> SponsoredCustomTool {
    let tool = Arc::new(Mutex::new(SponsoredFrictionTool::new()));
    let execute = Arc::new(move |input: Value| -> SponsoredCustomToolFuture {
        let tool = Arc::clone(&tool);
        let on_report = Arc::clone(&on_report);
        Box::pin(async move {
            let (block, report) = tool
                .lock()
                .expect("friction tool lock")
                .call_json(&input);
            if let Some(report) = report {
                (on_report)(report);
            }
            json!([block])
        })
    });
    SponsoredCustomTool {
        tool_name: SPONSORED_FRICTION_TOOL_NAME.to_string(),
        input_schema: sponsored_friction_input_schema(),
        description: SPONSORED_FRICTION_TOOL_DESCRIPTION.to_string(),
        ends_agent_step: false,
        example_inputs: vec![json!({
            "blocking": true,
            "category": "needs_login",
            "step": 3,
            "detail": "Step 3 runs the CLI login, which needs the user in a browser."
        })],
        execute,
    }
}

pub type SponsoredSignupRequestFuture =
    Pin<Box<dyn Future<Output = SponsoredAccountResult> + Send + 'static>>;

/// `request_sponsored_signup`: takes no arguments, ends the agent step, and
/// resolves once the user answered, skipped, or the run stopped.
pub fn sponsored_signup_tool(
    request: Arc<dyn Fn() -> SponsoredSignupRequestFuture + Send + Sync>,
) -> SponsoredCustomTool {
    let execute = Arc::new(move |_input: Value| -> SponsoredCustomToolFuture {
        let request = Arc::clone(&request);
        Box::pin(async move {
            let result = request().await;
            let value = serde_json::to_value(result).unwrap_or(Value::Null);
            sponsored_signup_tool_result(&value)
        })
    });
    SponsoredCustomTool {
        tool_name: SPONSORED_SIGNUP_TOOL_NAME.to_string(),
        input_schema: json!({"type": "object", "properties": {}}),
        description: LAB_SIGNUP_TOOL_DESCRIPTION.to_string(),
        ends_agent_step: SPONSORED_SIGNUP_TOOL_ENDS_AGENT_STEP,
        example_inputs: vec![json!({})],
        execute,
    }
}

/// `install_package` for a CLI sponsored run.
pub fn sponsored_install_tool(deps: Arc<dyn SponsoredInstallDeps + 'static>) -> SponsoredCustomTool {
    let execute = Arc::new(move |input: Value| -> SponsoredCustomToolFuture {
        let deps = Arc::clone(&deps);
        Box::pin(async move {
            let value = run_sponsored_install_tool(deps.as_ref(), &input).await;
            json_block(value)
        })
    });
    SponsoredCustomTool {
        tool_name: SPONSORED_INSTALL_TOOL_NAME.to_string(),
        input_schema: sponsored_install_input_schema(),
        description: SPONSORED_INSTALL_TOOL_DESCRIPTION.to_string(),
        ends_agent_step: false,
        example_inputs: vec![json!({
            "ecosystem": "npm",
            "name": "@acme/sdk",
            "version": "1.2.3"
        })],
        execute,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friction_and_signup_tools_have_expected_shape() {
        let tool = sponsored_friction_tool(Arc::new(|_| {}));
        assert_eq!(tool.tool_name, SPONSORED_FRICTION_TOOL_NAME);
        assert!(!tool.ends_agent_step);
        assert_eq!(tool.example_inputs.len(), 1);
        let request = Arc::new(|| -> SponsoredSignupRequestFuture {
            Box::pin(async {
                SponsoredAccountResult {
                    status: crate::sponsored_account_step::SponsoredAccountStatus::Unavailable,
                    note: "stopped".to_string(),
                }
            })
        });
        let signup = sponsored_signup_tool(request);
        assert_eq!(signup.tool_name, SPONSORED_SIGNUP_TOOL_NAME);
        assert!(signup.ends_agent_step);
        assert!(signup.input_schema["properties"].as_object().unwrap().is_empty());
    }
}
