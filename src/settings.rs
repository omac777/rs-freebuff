//! CLI settings file and Freebuff model preference helpers.
//!
//! Port of `cli/src/utils/settings.ts`, `config-dir.ts` path resolution and
//! `common/src/util/freebuff-default-model-migration.ts`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compiled_models::{
    freebuff_models, get_freebuff_model_efforts, get_freebuff_model_superseded_by,
    is_freebuff_model_id, DEFAULT_FREEBUFF_MODEL_ID,
};
use crate::model_catalog::{is_byok_reasoning_effort, is_reasoning_effort};

pub const FREEBUFF_DEFAULT_MODEL_MIGRATION_ID: &str = "glm-5.3-flash-2026-09-05";
pub const PREVIOUS_DEFAULT_FREEBUFF_MODEL_ID: &str = "deepseek/deepseek-v4-flash";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByokConnection {
    pub id: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebuff_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebuff_model_default_migration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebuff_reasoning_efforts: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebuff_model_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebuff_catalog_reasoning_efforts: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byok_connection: Option<ByokConnection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byok_reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub always_use_a_la_carte: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_to_a_la_carte: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_submitted_first_prompt: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freebucks_intro_seen_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_ads: Option<DisplayAds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_ad_splash_hidden_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DisplayAds {
    All(String),
    List(Vec<String>),
}

pub fn is_freebuff_catalog_key(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    let count = 1 + chars
        .take_while(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-')
        .count();
    count == value.len() && (2..=64).contains(&count)
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

/// Validate a parsed settings value, matching the TS allowlist loader.
pub fn validate_settings(parsed: &Value) -> Settings {
    let mut settings = Settings::default();
    let Some(obj) = parsed.as_object() else {
        return settings;
    };
    if let Some(model) = obj.get("freebuffModel").and_then(Value::as_str)
        && is_freebuff_model_id(Some(model))
    {
        settings.freebuff_model = Some(model.to_string());
    }
    let picker_ids: Vec<String> = freebuff_models().into_iter().map(|row| row.id).collect();
    if let Some(model) = &settings.freebuff_model
        && let Some(replacement) =
            get_freebuff_model_superseded_by(Some(model), &picker_ids).map(|s| s.model_id)
    {
        settings.freebuff_model = Some(replacement);
    }
    if let Some(stamp) = obj
        .get("freebuffModelDefaultMigration")
        .and_then(Value::as_str)
    {
        settings.freebuff_model_default_migration = Some(stamp.to_string());
    }
    if let Some(map) = obj.get("freebuffReasoningEfforts").and_then(Value::as_object) {
        let mut efforts = BTreeMap::new();
        for (model_id, effort) in map {
            let Some(effort) = effort.as_str() else {
                continue;
            };
            if !is_reasoning_effort(effort) {
                continue;
            }
            let Some(ladder) = get_freebuff_model_efforts(Some(model_id)) else {
                continue;
            };
            if ladder.iter().any(|candidate| candidate == effort) {
                efforts.insert(model_id.clone(), effort.to_string());
            }
        }
        if !efforts.is_empty() {
            settings.freebuff_reasoning_efforts = Some(efforts);
        }
    }
    if let Some(key) = obj.get("freebuffModelKey").and_then(Value::as_str)
        && is_freebuff_catalog_key(key)
    {
        settings.freebuff_model_key = Some(key.to_string());
    }
    if let Some(map) = obj
        .get("freebuffCatalogReasoningEfforts")
        .and_then(Value::as_object)
    {
        let mut efforts = BTreeMap::new();
        for (key, effort) in map {
            let Some(effort) = effort.as_str() else {
                continue;
            };
            if !is_freebuff_catalog_key(key) || !is_reasoning_effort(effort) {
                continue;
            }
            efforts.insert(key.clone(), effort.to_string());
        }
        if !efforts.is_empty() {
            settings.freebuff_catalog_reasoning_efforts = Some(efforts);
        }
    }
    if let Some(byok) = obj.get("byokConnection").and_then(Value::as_object)
        && let Some(id) = byok.get("id").and_then(Value::as_str)
        && let Some(revision) = byok.get("revision").and_then(Value::as_u64)
        && revision > 0
    {
        let provider = byok
            .get("provider")
            .and_then(Value::as_str)
            .filter(|provider| {
                matches!(*provider, "openrouter" | "openai-compatible" | "chatgpt")
            })
            .map(str::to_string);
        let model = byok
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty())
            .map(str::to_string);
        settings.byok_connection = Some(ByokConnection {
            id: id.to_string(),
            revision,
            provider,
            model,
        });
    }
    if let Some(effort) = obj.get("byokReasoningEffort").and_then(Value::as_str)
        && is_byok_reasoning_effort(effort)
    {
        settings.byok_reasoning_effort = Some(effort.to_string());
    }
    for (json_key, field) in [
        (
            "alwaysUseALaCarte",
            0usize,
        ),
        ("fallbackToALaCarte", 1),
    ] {
        if let Some(value) = obj.get(json_key).and_then(Value::as_bool) {
            if field == 0 {
                settings.always_use_a_la_carte = Some(value);
            } else {
                settings.fallback_to_a_la_carte = Some(value);
            }
        }
    }
    if let Some(value) = obj.get("hasSubmittedFirstPrompt").and_then(Value::as_bool) {
        settings.has_submitted_first_prompt = Some(value);
    }
    if let Some(value) = obj.get("freebucksIntroSeenAt").and_then(Value::as_str) {
        settings.freebucks_intro_seen_at = Some(value.to_string());
    }
    if let Some(value) = obj.get("displayAds") {
        if let Some(all) = value.as_str() {
            settings.display_ads = Some(DisplayAds::All(all.to_string()));
        } else if let Some(list) = value.as_array()
            && list.iter().all(Value::is_string)
        {
            settings.display_ads = Some(DisplayAds::List(
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            ));
        }
    }
    if let Some(value) = obj.get("displayAdSplashHiddenOn").and_then(Value::as_str)
        && is_iso_date(value)
    {
        settings.display_ad_splash_hidden_on = Some(value.to_string());
    }
    settings
}

pub fn config_dir_from_env(
    get: impl Fn(&str) -> Option<String>,
    home_dir: &Path,
) -> Result<PathBuf, String> {
    if let Some(configured) = get("FREEBUFF_CONFIG_DIR").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(&configured);
        if !path.is_absolute() {
            return Err(
                "FREEBUFF_CONFIG_DIR must be an absolute path so CLI settings cannot be written relative to the current project."
                    .to_string(),
            );
        }
        return Ok(path);
    }
    let environment = get("NEXT_PUBLIC_CB_ENVIRONMENT");
    let suffix = match environment.as_deref() {
        Some(value) if !value.is_empty() && value != "prod" => format!("-{value}"),
        _ => String::new(),
    };
    Ok(home_dir
        .join(".config")
        .join(format!("manicode{suffix}")))
}

pub fn settings_path(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

pub fn load_settings_from(config_dir: &Path) -> Settings {
    let path = settings_path(config_dir);
    if !path.exists() {
        let _ = fs::create_dir_all(config_dir);
        let _ = fs::write(&path, serde_json::to_string_pretty(&Settings::default()).unwrap_or_default());
        return Settings::default();
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return Settings::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return Settings::default();
    };
    validate_settings(&parsed)
}

/// Merge non-`None` fields into the stored settings file.
pub fn save_settings(config_dir: &Path, update: &Settings) {
    let mut merged = load_settings_from(config_dir);
    if update.freebuff_model.is_some() {
        merged.freebuff_model = update.freebuff_model.clone();
    }
    if update.freebuff_model_default_migration.is_some() {
        merged.freebuff_model_default_migration = update.freebuff_model_default_migration.clone();
    }
    if update.freebuff_reasoning_efforts.is_some() {
        merged.freebuff_reasoning_efforts = update.freebuff_reasoning_efforts.clone();
    }
    if update.freebuff_model_key.is_some() {
        merged.freebuff_model_key = update.freebuff_model_key.clone();
    }
    if update.freebuff_catalog_reasoning_efforts.is_some() {
        merged.freebuff_catalog_reasoning_efforts =
            update.freebuff_catalog_reasoning_efforts.clone();
    }
    if update.byok_connection.is_some() {
        merged.byok_connection = update.byok_connection.clone();
    }
    if update.byok_reasoning_effort.is_some() {
        merged.byok_reasoning_effort = update.byok_reasoning_effort.clone();
    }
    if update.always_use_a_la_carte.is_some() {
        merged.always_use_a_la_carte = update.always_use_a_la_carte;
    }
    if update.fallback_to_a_la_carte.is_some() {
        merged.fallback_to_a_la_carte = update.fallback_to_a_la_carte;
    }
    if update.has_submitted_first_prompt.is_some() {
        merged.has_submitted_first_prompt = update.has_submitted_first_prompt;
    }
    if update.freebucks_intro_seen_at.is_some() {
        merged.freebucks_intro_seen_at = update.freebucks_intro_seen_at.clone();
    }
    if update.display_ads.is_some() {
        merged.display_ads = update.display_ads.clone();
    }
    if update.display_ad_splash_hidden_on.is_some() {
        merged.display_ad_splash_hidden_on = update.display_ad_splash_hidden_on.clone();
    }
    if fs::create_dir_all(config_dir).is_err() {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(&merged) else {
        return;
    };
    let _ = fs::write(settings_path(config_dir), text);
}

/// The store view used by the shared default migration.
pub trait SavedModelStore {
    fn read_pick(&mut self) -> Option<String>;
    fn write_pick(&mut self, model: &str);
    fn read_stamp(&mut self) -> Option<String>;
    fn write_stamp(&mut self, stamp: &str);
}

pub fn migrate_saved_default_model(
    store: &mut impl SavedModelStore,
    previous: &str,
    current: &str,
) -> Option<String> {
    let pick = store.read_pick();
    if store.read_stamp().as_deref() == Some(FREEBUFF_DEFAULT_MODEL_MIGRATION_ID) {
        return pick;
    }
    store.write_stamp(FREEBUFF_DEFAULT_MODEL_MIGRATION_ID);
    if pick.as_deref() != Some(previous) {
        return pick;
    }
    store.write_pick(current);
    Some(current.to_string())
}

struct SettingsModelStore<'a> {
    config_dir: &'a Path,
}

impl SavedModelStore for SettingsModelStore<'_> {
    fn read_pick(&mut self) -> Option<String> {
        load_settings_from(self.config_dir).freebuff_model
    }
    fn write_pick(&mut self, model: &str) {
        save_settings(
            self.config_dir,
            &Settings {
                freebuff_model: Some(model.to_string()),
                ..Default::default()
            },
        );
    }
    fn read_stamp(&mut self) -> Option<String> {
        load_settings_from(self.config_dir).freebuff_model_default_migration
    }
    fn write_stamp(&mut self, stamp: &str) {
        save_settings(
            self.config_dir,
            &Settings {
                freebuff_model_default_migration: Some(stamp.to_string()),
                ..Default::default()
            },
        );
    }
}

pub fn load_freebuff_model_preference(config_dir: &Path) -> Option<String> {
    let mut store = SettingsModelStore { config_dir };
    migrate_saved_default_model(
        &mut store,
        PREVIOUS_DEFAULT_FREEBUFF_MODEL_ID,
        DEFAULT_FREEBUFF_MODEL_ID,
    )
}

/// Save an ordinary compiled model pick and clear any saved catalog key.
pub fn save_freebuff_model_preference(config_dir: &Path, model: &str) {
    if !is_freebuff_model_id(Some(model)) {
        return;
    }
    let mut settings = load_settings_from(config_dir);
    settings.freebuff_model = Some(model.to_string());
    settings.freebuff_model_key = None;
    write_settings(config_dir, &settings);
}

pub fn load_freebuff_model_key_preference(config_dir: &Path) -> Option<String> {
    load_settings_from(config_dir).freebuff_model_key
}

pub fn save_freebuff_model_key_preference(config_dir: &Path, key: &str) {
    if !is_freebuff_catalog_key(key) {
        return;
    }
    save_settings(
        config_dir,
        &Settings {
            freebuff_model_key: Some(key.to_string()),
            ..Default::default()
        },
    );
}

pub fn load_freebuff_catalog_reasoning_efforts(
    config_dir: &Path,
) -> BTreeMap<String, String> {
    load_settings_from(config_dir)
        .freebuff_catalog_reasoning_efforts
        .unwrap_or_default()
}

pub fn save_freebuff_catalog_reasoning_effort(
    config_dir: &Path,
    key: &str,
    effort: Option<&str>,
) {
    let mut settings = load_settings_from(config_dir);
    let mut efforts = settings
        .freebuff_catalog_reasoning_efforts
        .take()
        .unwrap_or_default();
    match effort {
        Some(effort) => {
            efforts.insert(key.to_string(), effort.to_string());
        }
        None => {
            efforts.remove(key);
        }
    }
    settings.freebuff_catalog_reasoning_efforts =
        (!efforts.is_empty()).then_some(efforts);
    write_settings(config_dir, &settings);
}

pub fn load_freebuff_reasoning_efforts(config_dir: &Path) -> BTreeMap<String, String> {
    load_settings_from(config_dir)
        .freebuff_reasoning_efforts
        .unwrap_or_default()
}

pub fn save_freebuff_reasoning_effort(config_dir: &Path, model: &str, effort: Option<&str>) {
    let mut settings = load_settings_from(config_dir);
    let mut efforts = settings.freebuff_reasoning_efforts.take().unwrap_or_default();
    match effort {
        Some(effort) => {
            efforts.insert(model.to_string(), effort.to_string());
        }
        None => {
            efforts.remove(model);
        }
    }
    settings.freebuff_reasoning_efforts = (!efforts.is_empty()).then_some(efforts);
    write_settings(config_dir, &settings);
}

fn write_settings(config_dir: &Path, settings: &Settings) {
    if fs::create_dir_all(config_dir).is_err() {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(settings_path(config_dir), text);
    }
}

pub fn has_submitted_first_prompt(config_dir: &Path) -> bool {
    load_settings_from(config_dir).has_submitted_first_prompt == Some(true)
}

pub fn mark_first_prompt_submitted(config_dir: &Path) {
    if has_submitted_first_prompt(config_dir) {
        return;
    }
    save_settings(
        config_dir,
        &Settings {
            has_submitted_first_prompt: Some(true),
            ..Default::default()
        },
    );
}

pub fn has_seen_freebucks_intro(config_dir: &Path) -> bool {
    load_settings_from(config_dir)
        .freebucks_intro_seen_at
        .is_some()
}

pub fn mark_freebucks_intro_seen(config_dir: &Path, now_iso: &str) {
    save_settings(
        config_dir,
        &Settings {
            freebucks_intro_seen_at: Some(now_iso.to_string()),
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_and_migrates_model_settings() {
        let settings = validate_settings(&json!({
            "freebuffModel": "mimo/mimo-v2.5",
            "freebuffModelKey": "m-abc123",
            "freebuffReasoningEfforts": {
                "deepseek/deepseek-v4-flash": "high",
                "mimo/mimo-v2.5": "high"
            },
            "freebuffCatalogReasoningEfforts": { "m-abc123": "low", "Bad Key": "high" },
            "byokReasoningEffort": "high",
            "displayAds": ["cliSplash"],
            "displayAdSplashHiddenOn": "2026-12-31",
        }));
        assert_eq!(
            settings.freebuff_model.as_deref(),
            Some("mimo/mimo-v2.5")
        );
        assert_eq!(settings.freebuff_model_key.as_deref(), Some("m-abc123"));
        assert_eq!(
            settings.freebuff_reasoning_efforts.as_ref().unwrap().len(),
            1
        );
        assert_eq!(
            settings
                .freebuff_catalog_reasoning_efforts
                .as_ref()
                .unwrap()
                .get("m-abc123")
                .map(String::as_str),
            Some("low")
        );
        assert_eq!(settings.byok_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            settings.display_ads,
            Some(DisplayAds::List(vec!["cliSplash".into()]))
        );
    }

    #[test]
    fn superseded_saved_pick_migrates() {
        let settings = validate_settings(&json!({
            "freebuffModel": "meta/muse-spark-1.2-contributor",
        }));
        assert_eq!(
            settings.freebuff_model.as_deref(),
            Some("meta/muse-spark-1.3-contributor")
        );
    }

    #[test]
    fn catalog_key_shape() {
        assert!(is_freebuff_catalog_key("a1"));
        assert!(is_freebuff_catalog_key("m-61c26317cc"));
        assert!(!is_freebuff_catalog_key("A1"));
        assert!(!is_freebuff_catalog_key("a"));
        assert!(!is_freebuff_catalog_key("a_b"));
    }

    #[test]
    fn config_dir_resolution() {
        let home = Path::new("/home/test");
        let get = |key: &str| match key {
            "FREEBUFF_CONFIG_DIR" => Some("/tmp/cfg".to_string()),
            _ => None,
        };
        assert_eq!(
            config_dir_from_env(get, home).unwrap(),
            PathBuf::from("/tmp/cfg")
        );
        let relative = |key: &str| match key {
            "FREEBUFF_CONFIG_DIR" => Some("rel".to_string()),
            _ => None,
        };
        assert!(config_dir_from_env(relative, home).is_err());
        let plain = |_key: &str| None;
        assert_eq!(
            config_dir_from_env(plain, home).unwrap(),
            home.join(".config").join("manicode")
        );
    }
}
