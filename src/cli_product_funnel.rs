//! Product funnel capture for CLI launch events.
//! Ported from `cli/src/utils/cli-product-funnel.ts`.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub fn cli_funnel_key(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("cli-funnel:v1:{value}").as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub struct CliFunnelEvent<'a> {
    pub flow_id: &'a str,
    pub release: &'a str,
    pub platform: &'a str,
    pub stage: &'a str,
    pub state: &'a str,
    pub details: &'a Map<String, Value>,
    pub once: Option<&'a str>,
}

/// Build and capture one CLI funnel event.
///
/// `seen` tracks once-only keys. `capture` returns false when the event could
/// not be recorded, matching the reference behavior.
pub fn emit_cli_funnel_event(
    event: &CliFunnelEvent<'_>,
    seen: &mut HashSet<String>,
    capture: &mut dyn FnMut(&Value) -> bool,
) -> Option<Value> {
    let key = event
        .once
        .map(|once| format!("{}:{}:{once}", event.stage, event.state));
    if let Some(key) = &key
        && seen.contains(key)
    {
        return None;
    }
    let mut properties = event.details.clone();
    properties.insert("product".to_string(), json!("cli"));
    properties.insert("flow_id".to_string(), json!(event.flow_id));
    properties.insert("event_version".to_string(), json!(1));
    properties.insert("entry_route".to_string(), json!("cli"));
    properties.insert("surface".to_string(), json!("cli"));
    properties.insert("observer".to_string(), json!("cli"));
    properties.insert("funnel_stage".to_string(), json!(event.stage));
    properties.insert("funnel_state".to_string(), json!(event.state));
    properties.insert("release".to_string(), json!(event.release));
    let platform = match event.platform {
        "darwin" | "win32" | "linux" => event.platform,
        _ => "other",
    };
    properties.insert("platform".to_string(), json!(platform));
    let value = Value::Object(properties);
    if !capture(&value) {
        return None;
    }
    if let Some(key) = key
        && seen.len() < 500
    {
        seen.insert(key);
    }
    Some(value)
}
