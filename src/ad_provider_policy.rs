//! Ad provider enablement and Gravity no-fill release semantics.
//! Ported from `common/src/util/ad-provider-policy.ts`.

use serde_json::Value;

pub const GRAVITY_RELEASED_NO_FILL_STATUS: u16 = 205;

pub fn is_ad_provider_enabled(provider: &str) -> bool {
    matches!(provider, "gravity" | "first_party" | "house")
}

pub fn is_gravity_release_envelope(payload: Option<&Value>) -> bool {
    let Some(Value::Object(envelope)) = payload else {
        return false;
    };
    envelope.get("release") == Some(&Value::Bool(true))
        && matches!(envelope.get("ad"), None | Some(Value::Null))
}
