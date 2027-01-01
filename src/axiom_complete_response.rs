//! Axiom completeness guard.
//! Ported from `common/src/util/axiom-complete-response.ts`.

use serde_json::Value;

pub fn is_complete_axiom_response(value: Option<&Value>) -> bool {
    let Some(Value::Object(root)) = value else {
        return false;
    };
    let Some(Value::Object(status)) = root.get("status") else {
        return false;
    };
    status.get("isPartial") == Some(&Value::Bool(false))
}

pub fn assert_complete_axiom_response(value: Option<&Value>, context: &str) -> Result<(), String> {
    if is_complete_axiom_response(value) {
        Ok(())
    } else {
        Err(format!(
            "{context}: Axiom returned a partial or statusless answer; refusing to store it."
        ))
    }
}
