//! Show-all-models switch and one-model picker catalog.
//! Ported from `common/src/util/freebuff-show-all-models.ts`.

use serde_json::{Value, json};

use crate::model_catalog::freebuff_legacy_model_digest;

pub const FREEBUFF_ONE_MODEL_TAGLINE: &str =
    "Performs at the level of Claude Opus 5 on benchmarks";
pub const FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID: &str = "deepseek/deepseek-v4-flash";

pub fn show_all_models_switch(catalog: Option<&Value>, choice: Option<bool>) -> Option<bool> {
    let option = catalog?.get("showAllModels")?;
    if !option.is_object() && !option.is_boolean() {
        return None;
    }
    if let Some(choice) = choice {
        return Some(choice);
    }
    option
        .get("default")
        .and_then(Value::as_bool)
        .or_else(|| option.as_bool())
}

pub fn picker_freebuff_catalog(catalog: &Value, choice: Option<bool>) -> Value {
    if show_all_models_switch(Some(catalog), choice) != Some(false) {
        return catalog.clone();
    }
    let digest = freebuff_legacy_model_digest(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID);
    let rows = catalog.get("rows").and_then(Value::as_array);
    let Some(row) = rows.and_then(|rows| {
        rows.iter().find(|row| {
            row.get("legacyDigests")
                .and_then(Value::as_array)
                .is_some_and(|digests| digests.iter().any(|value| value.as_str() == Some(digest.as_str())))
        })
    }) else {
        return catalog.clone();
    };
    if row.get("access").and_then(Value::as_str) != Some("open") {
        return catalog.clone();
    }
    let key = row.get("key").cloned().unwrap_or(Value::Null);
    let mut updated_row = row.clone();
    if let Some(object) = updated_row.as_object_mut() {
        object.insert("tagline".to_string(), json!(FREEBUFF_ONE_MODEL_TAGLINE));
    }
    let version = catalog
        .get("version")
        .and_then(Value::as_str)
        .map(|version| format!("{version}.one"))
        .unwrap_or_else(|| "0.one".to_string());
    let mut updated = catalog.clone();
    if let Some(object) = updated.as_object_mut() {
        object.insert("version".to_string(), json!(version));
        object.insert("rows".to_string(), json!([updated_row]));
        object.insert("recommendedKey".to_string(), key.clone());
        object.insert("fallbackKey".to_string(), key);
    }
    updated
}
