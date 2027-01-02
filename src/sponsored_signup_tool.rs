//! `request_sponsored_signup` for a CLI sponsored run.
//! Ported from `cli/src/utils/sponsored-signup-tool.ts`.
//!
//! It takes no arguments: the link, the question and the form are the host's.

use serde_json::{Value, json};

use crate::agent_stream::FunctionTool;
use crate::sponsored_signup_step::SPONSORED_SIGNUP_TOOL_NAME;

pub const LAB_SIGNUP_TOOL_DESCRIPTION: &str = "Ask the user for this sponsored offer’s account: open the reviewed signup/sign-in link in a browser tab and/or show a secure form for the declared credentials, then pause for the user. Complete useful implementation and checks that do not require an account first. Call only when further progress requires authentication or the credential. The app supplies the URL, question and form; this tool takes no arguments. A decline means preserve the work and report what remains blocked, without asking again. A typed reply is the user’s own message: act on it as its note says.";

/// The tool definition for the SDK. `endsAgentStep` is true.
pub fn sponsored_signup_tool_definition() -> FunctionTool {
    FunctionTool::new(
        SPONSORED_SIGNUP_TOOL_NAME,
        LAB_SIGNUP_TOOL_DESCRIPTION,
        json!({"type": "object", "properties": {}}),
    )
}

/// Whether the tool ends the agent step (it does).
pub const SPONSORED_SIGNUP_TOOL_ENDS_AGENT_STEP: bool = true;

/// Wrap an account step result as the tool's JSON content block.
pub fn sponsored_signup_tool_result(result: &Value) -> Value {
    json!([{"type": "json", "value": result}])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_takes_no_arguments() {
        let definition = sponsored_signup_tool_definition();
        assert_eq!(definition.name, SPONSORED_SIGNUP_TOOL_NAME);
        assert_eq!(definition.parameters["type"], "object");
        assert!(definition.parameters["properties"].as_object().expect("props").is_empty());
        const { assert!(SPONSORED_SIGNUP_TOOL_ENDS_AGENT_STEP) };
    }
}
