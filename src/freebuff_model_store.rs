//! Freebuff model selection store.
//!
//! Port of `cli/src/state/freebuff-model-store.ts` (without the session-meter
//! default helper, which lives with session pools).

use std::collections::BTreeMap;
use std::path::Path;

use crate::compiled_models::{resolve_available_freebuff_model, DEFAULT_FREEBUFF_MODEL_ID};
use crate::freebuff_catalog_store::FreebuffModelDirectory;
use crate::freebuff_model_presets::{
    get_freebuff_model_presets, FreebuffModelPresetId, FreebuffModelPresetParams,
    FreebuffPresetModel,
};
use crate::freebuff_session_pools::{get_freebuff_model_meter, FreebuffFreebucksInfo};
use crate::settings::{
    load_freebuff_catalog_reasoning_efforts, load_freebuff_model_key_preference,
    load_freebuff_model_preference, load_freebuff_reasoning_efforts,
    save_freebuff_catalog_reasoning_effort, save_freebuff_model_key_preference,
    save_freebuff_model_preference, save_freebuff_reasoning_effort,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FreebuffModelStore {
    pub selected_model: String,
    pub has_explicit_pick: bool,
    pub reasoning_effort_by_model: BTreeMap<String, String>,
}

impl FreebuffModelStore {
    /// Initialize from persisted settings, mirroring the store initializer.
    pub fn load(config_dir: &Path) -> Self {
        let saved_pick = load_freebuff_model_preference(config_dir);
        let saved_key = load_freebuff_model_key_preference(config_dir);
        let selected_model = resolve_available_freebuff_model(Some(
            saved_pick.as_deref().unwrap_or(DEFAULT_FREEBUFF_MODEL_ID),
        ));
        let mut reasoning_effort_by_model = load_freebuff_reasoning_efforts(config_dir);
        reasoning_effort_by_model.extend(load_freebuff_catalog_reasoning_efforts(config_dir));
        Self {
            selected_model,
            has_explicit_pick: saved_pick.is_some() || saved_key.is_some(),
            reasoning_effort_by_model,
        }
    }

    pub fn selected(&self) -> &str {
        &self.selected_model
    }

    /// In-memory selection only. It does not persist.
    pub fn set_selected_model(&mut self, directory: &FreebuffModelDirectory, model: &str) {
        self.selected_model = directory.resolve_selection(Some(model));
    }

    /// Persist or clear an effort override for one model or catalog key.
    pub fn set_reasoning_effort(
        &mut self,
        config_dir: &Path,
        directory: &FreebuffModelDirectory,
        model: &str,
        effort: Option<&str>,
    ) {
        let catalog_row = directory
            .row(Some(model))
            .is_some_and(|row| row.key == model);
        if catalog_row {
            save_freebuff_catalog_reasoning_effort(config_dir, model, effort);
        } else {
            save_freebuff_reasoning_effort(config_dir, model, effort);
        }
        match effort {
            Some(effort) => {
                self.reasoning_effort_by_model
                    .insert(model.to_string(), effort.to_string());
            }
            None => {
                self.reasoning_effort_by_model.remove(model);
            }
        }
    }

    /// The user's override for a model, re-checked against its current ladder.
    pub fn reasoning_effort_for_model(
        &self,
        directory: &FreebuffModelDirectory,
        model: &str,
    ) -> Option<String> {
        let saved = self
            .reasoning_effort_by_model
            .get(model)
            .cloned()
            .or_else(|| self.legacy_effort_for_catalog_key(directory, model));
        let saved = saved?;
        let efforts = directory.efforts(Some(model))?;
        efforts
            .iter()
            .any(|effort| effort == &saved)
            .then_some(saved)
    }

    /// A catalog row with no effort of its own inherits the one saved for the
    /// compiled model it replaces.
    fn legacy_effort_for_catalog_key(
        &self,
        directory: &FreebuffModelDirectory,
        key: &str,
    ) -> Option<String> {
        directory.row_key(Some(key)).filter(|row_key| row_key == key)?;
        self.reasoning_effort_by_model
            .iter()
            .find(|(id, _)| {
                id.as_str() != key
                    && directory.row_key(Some(id)).as_deref() == Some(key)
            })
            .map(|(_, effort)| effort.clone())
    }

    /// Persist an explicit pick so the next launch opens on it.
    pub fn persist_model_pick(
        &mut self,
        config_dir: &Path,
        directory: &FreebuffModelDirectory,
        model: &str,
    ) {
        self.has_explicit_pick = true;
        let catalog_row = directory
            .row(Some(model))
            .is_some_and(|row| row.key == model);
        if catalog_row {
            save_freebuff_model_key_preference(config_dir, model);
        } else {
            save_freebuff_model_preference(config_dir, model);
        }
    }

    /// The effort a turn on this model will actually run at.
    pub fn effective_reasoning_effort(
        &self,
        directory: &FreebuffModelDirectory,
        model: &str,
    ) -> Option<String> {
        self.reasoning_effort_for_model(directory, model)
            .or_else(|| directory.default_effort(Some(model)))
    }

    pub fn selected_reasoning_effort(
        &self,
        directory: &FreebuffModelDirectory,
    ) -> Option<String> {
        self.reasoning_effort_for_model(directory, &self.selected_model)
    }
}

/// The Desktop and Web slider's Balanced stop, or the catalog recommendation
/// when the meter cannot start it.
pub fn freebuff_default_model_for_session(
    directory: &FreebuffModelDirectory,
    access_tier: Option<&str>,
    is_subscriber: bool,
    freebucks: Option<Option<&FreebuffFreebucksInfo>>,
    now_ms: i64,
) -> String {
    let balance = freebucks.flatten().map(|info| info.balance).unwrap_or(0.0);
    let catalog_models: Option<Vec<FreebuffPresetModel>> =
        directory.catalog_mode().map(|_| {
            directory
                .picker_models(access_tier, is_subscriber)
                .into_iter()
                .map(|model| FreebuffPresetModel {
                    available: Some(!directory.plan_required(
                        &model.id,
                        is_subscriber,
                        access_tier,
                    )),
                    id: model.id,
                    display_name: model.display_name,
                    ..Default::default()
                })
                .collect()
        });
    let recommended = directory.recommended_model_id(access_tier);
    let params = FreebuffModelPresetParams {
        access_tier,
        is_subscriber,
        balance,
        pricing: None,
        models: catalog_models.as_deref(),
        recommended_model_id: directory
            .catalog_mode()
            .map(|_| recommended.as_str()),
        chat_mode: false,
    };
    let presets = get_freebuff_model_presets(&params);
    let balanced = presets
        .iter()
        .find(|preset| preset.id == FreebuffModelPresetId::Balanced)
        .cloned();
    let Some(balanced) = balanced else {
        return recommended;
    };
    let model = directory.resolve_selection(Some(&balanced.model_id));
    if get_freebuff_model_meter(Some(&model), freebucks, None, None, now_ms).can_start {
        model
    } else {
        recommended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freebuff_catalog_store::compiled_freebuff_model_directory;

    #[test]
    fn selection_is_resolved_through_directory() {
        let directory = compiled_freebuff_model_directory();
        let mut store = FreebuffModelStore::default();
        store.set_selected_model(&directory, "deepseek/deepseek-v4-flash-fast");
        assert_eq!(store.selected(), "deepseek/deepseek-v4-flash-fast");
        store.set_selected_model(&directory, "unknown/model");
        assert_eq!(store.selected(), "deepseek/deepseek-v4-flash");
    }

    #[test]
    fn effort_rechecked_against_ladder() {
        let directory = compiled_freebuff_model_directory();
        let mut store = FreebuffModelStore::default();
        store
            .reasoning_effort_by_model
            .insert("deepseek/deepseek-v4-flash".into(), "xhigh".into());
        assert_eq!(
            store.reasoning_effort_for_model(&directory, "deepseek/deepseek-v4-flash"),
            None
        );
        store
            .reasoning_effort_by_model
            .insert("deepseek/deepseek-v4-flash".into(), "high".into());
        assert_eq!(
            store
                .reasoning_effort_for_model(&directory, "deepseek/deepseek-v4-flash")
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            store
                .effective_reasoning_effort(&directory, "deepseek/deepseek-v4-flash")
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            store
                .effective_reasoning_effort(&directory, "openai/gpt-6-luna")
                .as_deref(),
            Some("high")
        );
    }
}
