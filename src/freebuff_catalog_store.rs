//! Unified compiled/catalog model directory and catalog store.
//!
//! Port of `cli/src/utils/freebuff-model-directory.ts` and
//! `cli/src/state/freebuff-catalog-store.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::compiled_models::{
    get_freebuff_model, get_freebuff_models_for_access_tier,
    get_freebuff_model_default_effort, get_freebuff_model_efforts,
    get_freebuff_model_superseded_by, get_recommended_freebuff_model_id,
    is_freebuff_limited_offer_model_id, is_freebuff_model_available,
    is_freebuff_model_id, is_freebuff_premium_model_id,
    resolve_freebuff_model_for_access_tier, resolve_supported_freebuff_model,
    CompiledModelDirectory, FreebuffModelOption, FABLE_5_1_MODEL_ID,
};
use crate::model_catalog::{
    find_freebuff_catalog_row_for_legacy_id, listable_freebuff_catalog_rows,
    CatalogModelDirectory, FreebuffCatalogBadge, FreebuffCatalogRow, FreebuffModelCatalog,
    FREEBUFF_DEFAULT_CONTEXT_WINDOW,
};
use crate::model_catalog::FALLBACK_FREEBUFF_MODEL_ID;

pub type RefreshAfterStale = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// A catalog row in the shape the picker draws. `id` is the row key.
pub fn freebuff_catalog_row_model_option(row: &FreebuffCatalogRow) -> FreebuffModelOption {
    FreebuffModelOption {
        id: row.key.clone(),
        display_name: row.display_name.clone(),
        tagline: row.tagline.clone(),
        tagline_tooltip: row.tagline_tooltip.clone(),
        availability: "always".to_string(),
        warning: row.warning.clone(),
        data_use: row.data_use.clone(),
        premium: row.premium,
        multimodal: row.multimodal,
        reasoning_effort: row
            .reasoning_effort
            .clone()
            .or_else(|| row.default_effort.clone()),
        efforts: row
            .efforts
            .clone()
            .filter(|efforts| !efforts.is_empty()),
        default_effort: row.default_effort.clone(),
        is_new: None,
        experimental: None,
        promotional: None,
        leaving_soon: None,
        unavailable_fallback: None,
        superseded_by: None,
    }
}

#[derive(Debug, Clone)]
pub enum FreebuffModelDirectory {
    Compiled(CompiledModelDirectory),
    Catalog(Box<CatalogModelDirectory>),
}

impl Default for FreebuffModelDirectory {
    fn default() -> Self {
        Self::compiled()
    }
}

impl FreebuffModelDirectory {
    pub fn compiled() -> Self {
        Self::Compiled(CompiledModelDirectory::new(0.0))
    }

    pub fn catalog(catalog: FreebuffModelCatalog, now: f64) -> Self {
        Self::Catalog(Box::new(CatalogModelDirectory::new(catalog, now)))
    }

    pub fn catalog_mode(&self) -> Option<&FreebuffModelCatalog> {
        match self {
            Self::Compiled(_) => None,
            Self::Catalog(directory) => Some(&directory.catalog),
        }
    }

    pub fn is_catalog_mode(&self) -> bool {
        matches!(self, Self::Catalog(_))
    }

    pub fn picker_models(
        &self,
        access_tier: Option<&str>,
        has_paid_subscription: bool,
    ) -> Vec<FreebuffModelOption> {
        match self {
            Self::Compiled(_) => {
                get_freebuff_models_for_access_tier(access_tier, has_paid_subscription)
            }
            Self::Catalog(directory) => listable_freebuff_catalog_rows(
                &directory.catalog,
                directory.now(),
            )
            .iter()
            .map(freebuff_catalog_row_model_option)
            .collect(),
        }
    }

    pub fn get(&self, id: &str) -> FreebuffModelOption {
        match self {
            Self::Compiled(_) => get_freebuff_model(id),
            Self::Catalog(directory) => match directory.row(Some(id)) {
                Some(row) => freebuff_catalog_row_model_option(row),
                None => get_freebuff_model(id),
            },
        }
    }

    pub fn is_known(&self, id: Option<&str>) -> bool {
        match self {
            Self::Compiled(_) => crate::compiled_models::is_supported_freebuff_model_id(id),
            Self::Catalog(directory) => directory.is_known(id),
        }
    }

    pub fn is_picker_model(&self, id: Option<&str>) -> bool {
        match self {
            Self::Compiled(_) => is_freebuff_model_id(id),
            Self::Catalog(directory) => directory.is_known(id),
        }
    }

    pub fn row(&self, id: Option<&str>) -> Option<FreebuffCatalogRow> {
        match self {
            Self::Compiled(_) => None,
            Self::Catalog(directory) => directory.row(id).cloned(),
        }
    }

    /// The row key an id or legacy id names, when the directory is a catalog.
    pub fn row_key(&self, id: Option<&str>) -> Option<String> {
        match self {
            Self::Compiled(_) => None,
            Self::Catalog(directory) => directory.row(id).map(|row| row.key.clone()),
        }
    }

    pub fn efforts(&self, id: Option<&str>) -> Option<Vec<String>> {
        match self {
            Self::Compiled(_) => get_freebuff_model_efforts(id),
            Self::Catalog(directory) => directory.efforts(id).map(|efforts| efforts.to_vec()),
        }
    }

    pub fn default_effort(&self, id: Option<&str>) -> Option<String> {
        match self {
            Self::Compiled(_) => get_freebuff_model_default_effort(id),
            Self::Catalog(directory) => directory.default_effort(id),
        }
    }

    pub fn is_available(&self, id: &str) -> bool {
        match self {
            Self::Compiled(_) => is_freebuff_model_available(id),
            Self::Catalog(directory) => directory.is_available(id),
        }
    }

    pub fn is_premium(&self, id: Option<&str>) -> bool {
        match self {
            Self::Compiled(_) => is_freebuff_premium_model_id(id),
            Self::Catalog(directory) => directory.is_premium(id),
        }
    }

    pub fn is_limited_offer(&self, id: Option<&str>) -> bool {
        match self {
            Self::Compiled(_) => is_freebuff_limited_offer_model_id(id),
            Self::Catalog(directory) => {
                let Some(key) = directory.row(id).map(|row| row.key.as_str()) else {
                    return false;
                };
                let listable = FreebuffCatalogListing {
                    rows: listable_freebuff_catalog_rows(&directory.catalog, directory.now()),
                };
                find_freebuff_catalog_row_for_legacy_id(&listable.rows, FABLE_5_1_MODEL_ID)
                    .is_some_and(|row| row.key == key)
            }
        }
    }

    pub fn fallback_model_id(&self) -> String {
        match self {
            Self::Compiled(_) => FALLBACK_FREEBUFF_MODEL_ID.to_string(),
            Self::Catalog(directory) => directory.fallback_key().to_string(),
        }
    }

    pub fn recommended_model_id(&self, access_tier: Option<&str>) -> String {
        match self {
            Self::Compiled(_) => get_recommended_freebuff_model_id(access_tier, false),
            Self::Catalog(directory) => directory.recommended_key().to_string(),
        }
    }

    pub fn superseded_by(
        &self,
        id: Option<&str>,
        selectable_model_ids: &[String],
    ) -> Option<crate::compiled_models::FreebuffModelSupersededBy> {
        match self {
            Self::Compiled(_) => get_freebuff_model_superseded_by(id, selectable_model_ids),
            Self::Catalog(_) => None,
        }
    }

    pub fn plan_required(
        &self,
        id: &str,
        has_paid_subscription: bool,
        access_tier: Option<&str>,
    ) -> bool {
        match self {
            Self::Compiled(_) => {
                crate::compiled_models::freebuff_plan_required(id, has_paid_subscription, access_tier)
            }
            Self::Catalog(directory) => directory.plan_required(id),
        }
    }

    pub fn badges(&self, id: &str) -> Vec<FreebuffCatalogBadge> {
        match self {
            Self::Compiled(_) => Vec::new(),
            Self::Catalog(directory) => directory.badges(id),
        }
    }

    pub fn context_window(&self, id: Option<&str>) -> u64 {
        match self {
            Self::Compiled(_) => id
                .map(crate::compiled_models::freebuff_model_context_window)
                .unwrap_or(FREEBUFF_DEFAULT_CONTEXT_WINDOW),
            Self::Catalog(directory) => directory.context_window(id),
        }
    }

    pub fn resolve_selection(&self, id: Option<&str>) -> String {
        match self {
            Self::Compiled(_) => resolve_supported_freebuff_model(id),
            Self::Catalog(directory) => directory.resolve_selection(id),
        }
    }

    pub fn resolve_for_access_tier(
        &self,
        id: Option<&str>,
        access_tier: Option<&str>,
        has_paid_subscription: bool,
    ) -> String {
        match self {
            Self::Compiled(_) => {
                resolve_freebuff_model_for_access_tier(id, access_tier, has_paid_subscription)
            }
            Self::Catalog(directory) => directory.resolve_for_access_tier(id.unwrap_or("")),
        }
    }

    pub fn withdrawn_message(&self, id: &str) -> String {
        match self {
            Self::Compiled(_) => crate::compiled_models::freebuff_withdrawn_model_message(id),
            Self::Catalog(directory) => directory.withdrawn_message(id),
        }
    }

    pub fn plans_url(&self) -> Option<&str> {
        match self {
            Self::Compiled(_) => None,
            Self::Catalog(directory) => Some(directory.plans_url()),
        }
    }

    pub fn handle_for(&self, key: &str) -> Option<String> {
        match self {
            Self::Compiled(_) => {
                is_freebuff_model_id(Some(key)).then(|| key.to_string())
            }
            Self::Catalog(directory) => directory
                .row(Some(key))
                .filter(|row| row.key == key)
                .map(|row| row.handle.clone()),
        }
    }
}

struct FreebuffCatalogListing {
    rows: Vec<FreebuffCatalogRow>,
}

/// The compiled directory constant equivalent.
pub fn compiled_freebuff_model_directory() -> FreebuffModelDirectory {
    FreebuffModelDirectory::compiled()
}

pub fn catalog_freebuff_model_directory(
    catalog: FreebuffModelCatalog,
    now: f64,
) -> FreebuffModelDirectory {
    FreebuffModelDirectory::catalog(catalog, now)
}

pub fn freebuff_catalog_handle_for(
    catalog: Option<&FreebuffModelCatalog>,
    key: &str,
    now: f64,
) -> Option<String> {
    let catalog = catalog?;
    listable_freebuff_catalog_rows(catalog, now)
        .into_iter()
        .find(|row| row.key == key)
        .map(|row| row.handle)
}

#[derive(Clone, Default)]
pub struct FreebuffCatalogStore {
    pub catalog: Option<FreebuffModelCatalog>,
    pub directory: FreebuffModelDirectory,
    pub refresh_after_stale: Option<RefreshAfterStale>,
}

impl FreebuffCatalogStore {
    pub fn new() -> Self {
        Self {
            catalog: None,
            directory: FreebuffModelDirectory::compiled(),
            refresh_after_stale: None,
        }
    }

    /// Replace the held catalog (`None` returns to compiled fallback mode).
    pub fn set_catalog(&mut self, catalog: Option<FreebuffModelCatalog>, now: f64) {
        let held = catalog.map(|catalog| {
            let rows = listable_freebuff_catalog_rows(&catalog, now);
            if rows.len() == catalog.rows.len() {
                catalog
            } else {
                FreebuffModelCatalog {
                    rows,
                    ..catalog
                }
            }
        });
        self.directory = match &held {
            Some(catalog) => catalog_freebuff_model_directory(catalog.clone(), now),
            None => compiled_freebuff_model_directory(),
        };
        self.catalog = held;
    }

    pub fn get_catalog(&self) -> Option<&FreebuffModelCatalog> {
        self.catalog.as_ref()
    }

    pub fn is_catalog_mode(&self) -> bool {
        self.catalog.is_some()
    }

    pub fn directory(&self) -> &FreebuffModelDirectory {
        if self.catalog.is_none() && self.directory.is_catalog_mode() {
            // Cannot happen through `set_catalog`; safe fallback.
            return &self.directory;
        }
        &self.directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_directory_modes_and_selection() {
        let directory = compiled_freebuff_model_directory();
        assert!(!directory.is_catalog_mode());
        assert_eq!(directory.recommended_model_id(None), FALLBACK_FREEBUFF_MODEL_ID);
        assert_eq!(
            directory.resolve_selection(Some("meta/muse-spark-1.2-contributor")),
            "meta/muse-spark-1.2-contributor"
        );
        assert_eq!(directory.resolve_selection(Some("unknown/model")), FALLBACK_FREEBUFF_MODEL_ID);
        assert_eq!(directory.picker_models(None, false).len(), 13);
        assert_eq!(directory.picker_models(Some("limited"), false).len(), 10);
        assert!(directory.handle_for(FALLBACK_FREEBUFF_MODEL_ID).is_some());
        assert_eq!(directory.handle_for("unknown/model"), None);
    }

    #[test]
    fn catalog_store_replaces_directory() {
        let mut store = FreebuffCatalogStore::new();
        assert!(!store.is_catalog_mode());
        store.set_catalog(None, 0.0);
        assert_eq!(
            store.directory().recommended_model_id(None),
            FALLBACK_FREEBUFF_MODEL_ID
        );
    }
}
