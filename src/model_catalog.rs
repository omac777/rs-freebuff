//! Server-driven Freebuff model catalog wire types, validation, legacy id
//! digests, catalog root agent builder, and the catalog-mode model directory.
//! Ported from `common/src/types/freebuff-model-catalog.ts`,
//! `common/src/constants/reasoning-effort.ts`,
//! `common/src/util/freebuff-catalog-compiled-model.ts`,
//! `cli/src/utils/freebuff-model-directory.ts`, and
//! `cli/src/utils/freebuff-catalog-agent.ts`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_template::AgentTemplate;
use crate::bundled_agents::{
    CliRootOptions, CompactionPolicy, FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID, RootCompactionPolicy,
    create_base3_cli_root,
};

pub const FREEBUFF_CATALOG_PROTOCOL_HEADER: &str = "x-freebuff-catalog-protocol";
pub const FREEBUFF_CATALOG_PHONE_HEADER: &str = "x-freebuff-catalog-phone";
pub const FREEBUFF_CATALOG_PROTOCOL_VERSION: &str = "1";
pub const FREEBUFF_MODEL_CATALOG_PATH: &str = "/api/v1/freebuff/models";
pub const FREEBUFF_MODEL_HANDLE_PREFIX: &str = "fbm1.";
pub const FREEBUFF_CATALOG_FETCH_HEADER: &str = "x-freebuff-catalog-fetch";
pub const FREEBUFF_DEVICE_KEYS_PATH: &str = "/api/v1/freebuff/device-keys";
pub const FREEBUFF_DEVICE_KEY_HEADER: &str = "x-freebuff-device-key";
pub const FREEBUFF_DEVICE_TIMESTAMP_HEADER: &str = "x-freebuff-device-ts";
pub const FREEBUFF_DEVICE_SIGNATURE_HEADER: &str = "x-freebuff-device-sig";
pub const FREEBUFF_CATALOG_STALE_ERROR: &str = "freebuff_catalog_stale";
pub const FALLBACK_FREEBUFF_MODEL_ID: &str = "deepseek/deepseek-v4-flash";
pub const FREEBUFF_DEFAULT_CONTEXT_WINDOW: u64 = 131_072;

pub fn is_freebuff_model_handle(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.starts_with(FREEBUFF_MODEL_HANDLE_PREFIX))
}

/// The exact string a device signs (UTF-8). Signature is base64url.
pub fn freebuff_device_signature_payload(
    method: &str,
    path: &str,
    timestamp_ms: i64,
    body_sha256: &str,
    fetch_id: Option<&str>,
) -> String {
    [
        "freebuff-device-v1",
        &method.to_uppercase(),
        path,
        &timestamp_ms.to_string(),
        body_sha256,
        fetch_id.unwrap_or(""),
    ]
    .join("\n")
}

/// Ordered reasoning-effort vocabulary, ascending.
pub const REASONING_EFFORTS: [&str; 7] = [
    "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
pub const DEFAULT_REASONING_EFFORT: &str = "high";
pub const BYOK_REASONING_EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub const CHATGPT_REASONING_EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

pub fn is_reasoning_effort(value: &str) -> bool {
    REASONING_EFFORTS.contains(&value)
}

pub fn reasoning_effort_rank(value: &str) -> Option<usize> {
    REASONING_EFFORTS.iter().position(|effort| *effort == value)
}

pub fn reasoning_effort_label(effort: &str, ladder: &[String]) -> &'static str {
    let has_minimal = ladder.iter().any(|item| item == "minimal");
    let has_medium = ladder.iter().any(|item| item == "medium");
    if has_minimal && !has_medium {
        if effort == "minimal" {
            return "Instant";
        }
        if effort == "low" {
            return "Balanced";
        }
    }
    match effort {
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Balanced",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => "",
    }
}

/// Highest allowed rung no higher than `requested`; least allowed rung when all
/// allowed rungs are above `requested`; `fallback` when absent or unknown.
pub fn clamp_reasoning_effort(
    requested: Option<&str>,
    allowed: &[String],
    fallback: &str,
) -> String {
    if allowed.is_empty() {
        return fallback.to_string();
    }
    let Some(requested) = requested.filter(|value| is_reasoning_effort(value)) else {
        return fallback.to_string();
    };
    let wanted = reasoning_effort_rank(requested).unwrap_or(0);
    let mut best: Option<(&str, usize)> = None;
    for candidate in allowed {
        let Some(rank) = reasoning_effort_rank(candidate) else {
            continue;
        };
        if rank > wanted {
            continue;
        }
        if best.is_none_or(|(_, best_rank)| rank > best_rank) {
            best = Some((candidate.as_str(), rank));
        }
    }
    if let Some((value, _)) = best {
        return value.to_string();
    }
    allowed
        .iter()
        .filter_map(|candidate| reasoning_effort_rank(candidate).map(|rank| (candidate, rank)))
        .min_by_key(|(_, rank)| *rank)
        .map(|(candidate, _)| candidate.clone())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn is_byok_reasoning_effort(value: &str) -> bool {
    BYOK_REASONING_EFFORTS.contains(&value)
}

pub fn byok_reasoning_efforts(provider: &str) -> &'static [&'static str] {
    if provider == "chatgpt" {
        &CHATGPT_REASONING_EFFORTS
    } else {
        &BYOK_REASONING_EFFORTS
    }
}

pub fn is_provider_reasoning_effort(value: &str) -> bool {
    CHATGPT_REASONING_EFFORTS.contains(&value)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCatalogBadge {
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beside_name: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCatalogPlacement {
    pub section: String,
    pub order: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCatalogSection {
    pub id: String,
    pub label: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCatalogCompaction {
    pub cache_expiry_ms: u64,
    pub cache_expiry_min_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lean: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCatalogRow {
    pub key: String,
    pub handle: String,
    pub display_name: String,
    pub tagline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tagline_tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub badges: Vec<FreebuffCatalogBadge>,
    pub multimodal: bool,
    pub premium: bool,
    pub data_use: String,
    pub access: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<FreebuffCatalogCompaction>,
    pub sort_order: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<FreebuffCatalogPlacement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_pills: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_digests: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCostLadderStop {
    pub stop: String,
    pub label: String,
    pub tooltip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffCostLadder {
    pub stops: Vec<FreebuffCostLadderStop>,
    pub top: String,
    pub new_tab: String,
    pub resets_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreebuffShowAllModels {
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffModelCatalog {
    pub protocol: u32,
    pub version: String,
    pub issued_at: f64,
    pub refresh_at: f64,
    pub rows: Vec<FreebuffCatalogRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_key: Option<String>,
    pub plans_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<FreebuffCatalogSection>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_all_models: Option<FreebuffShowAllModels>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_model_picker: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_model_picker: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_slider: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hybrid_model_picker: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filled_slider: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub powerful_fixed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ultra_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_model_picker: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_ladder: Option<FreebuffCostLadder>,
}

fn valid_effort_field(value: Option<&str>) -> bool {
    value.is_none_or(is_reasoning_effort)
}

fn valid_row(row: &FreebuffCatalogRow) -> bool {
    if row.key.is_empty() || row.handle.is_empty() || row.display_name.is_empty() {
        return false;
    }
    if !matches!(row.data_use.as_str(), "service" | "training") {
        return false;
    }
    if !matches!(row.access.as_str(), "open" | "locked") {
        return false;
    }
    if let Some(efforts) = &row.efforts
        && efforts.iter().any(|effort| !is_reasoning_effort(effort))
    {
        return false;
    }
    if !valid_effort_field(row.default_effort.as_deref())
        || !valid_effort_field(row.reasoning_effort.as_deref())
    {
        return false;
    }
    if let Some(window) = row.context_window
        && window == 0
    {
        return false;
    }
    if let Some(compaction) = &row.compaction {
        if compaction.cache_expiry_ms == 0 {
            return false;
        }
        if compaction.max_context_length == Some(0) {
            return false;
        }
    }
    if let Some(placement) = &row.placement
        && placement.section.is_empty()
    {
        return false;
    }
    if let Some(peak_pills) = &row.peak_pills
        && !matches!(peak_pills.as_str(), "both" | "peak" | "none")
    {
        return false;
    }
    true
}

fn valid_catalog(catalog: &FreebuffModelCatalog) -> bool {
    if catalog.protocol != 1 {
        return false;
    }
    if catalog.rows.iter().any(|row| !valid_row(row)) {
        return false;
    }
    if let Some(sections) = &catalog.sections
        && sections
            .iter()
            .any(|section| section.id.is_empty() || section.label.is_empty())
    {
        return false;
    }
    if let Some(ultra) = &catalog.ultra_effort
        && !matches!(ultra.as_str(), "option" | "default")
    {
        return false;
    }
    if let Some(ladder) = &catalog.cost_ladder {
        for stop in &ladder.stops {
            if let Some(effort) = &stop.effort
                && !is_reasoning_effort(effort)
            {
                return false;
            }
            if !matches!(stop.state.as_str(), "open" | "closed" | "paid") {
                return false;
            }
        }
    }
    true
}

/// Parse a catalog response; `None` when it is not one this client speaks.
pub fn parse_freebuff_model_catalog(body: &Value) -> Option<FreebuffModelCatalog> {
    let catalog: FreebuffModelCatalog = serde_json::from_value(body.clone()).ok()?;
    valid_catalog(&catalog).then_some(catalog)
}

/// Digest of a legacy (pre-catalog) model id, matched against a row's
/// `legacyDigests`. FNV-1a over the UTF-16 code units of a namespaced string.
pub fn freebuff_legacy_model_digest(model_id: &str) -> String {
    let input = format!("freebuff-legacy-model:{model_id}");
    let mut h1: u32 = 0x811c_9dc5;
    let mut h2: u32 = 0x0100_0193 ^ 0x5bd1_e995;
    for unit in input.encode_utf16() {
        let c = u32::from(unit);
        h1 = (h1 ^ c).wrapping_mul(0x0100_0193);
        h2 = (h2 ^ c).wrapping_mul(0x5bd1_e995);
    }
    format!("{h1:08x}{h2:08x}")
}

/// Rows a client may list: everything already open when the catalog was
/// issued, judged against the catalog's own `issuedAt` when it has one.
pub fn listable_freebuff_catalog_rows(
    catalog: &FreebuffModelCatalog,
    _now: f64,
) -> Vec<FreebuffCatalogRow> {
    let at = catalog.issued_at;
    catalog
        .rows
        .iter()
        .filter(|row| row.opens_at.is_none_or(|opens_at| opens_at <= at))
        .cloned()
        .collect()
}

/// The row a legacy saved model id maps to, if the catalog carries one.
pub fn find_freebuff_catalog_row_for_legacy_id<'a>(
    rows: &'a [FreebuffCatalogRow],
    legacy_model_id: &str,
) -> Option<&'a FreebuffCatalogRow> {
    let digest = freebuff_legacy_model_digest(legacy_model_id);
    rows.iter()
        .find(|row| row.legacy_digests.as_ref().is_some_and(|digests| digests.contains(&digest)))
}

/// The compiled model id a server-catalog row replaces, by its legacy digests.
pub fn compiled_freebuff_model_id_of_row(
    row: &FreebuffCatalogRow,
    supported_ids: &[&str],
) -> Option<String> {
    let digests = row.legacy_digests.as_ref()?;
    for id in supported_ids {
        if digests.contains(&freebuff_legacy_model_digest(id)) {
            return Some((*id).to_string());
        }
    }
    None
}

/// Build the `base3-free-catalog` root definition from a catalog row.
pub fn freebuff_catalog_root_agent(
    row: &FreebuffCatalogRow,
    supported_ids: &[&str],
) -> AgentTemplate {
    let compaction = row.compaction.as_ref().map(|compaction| RootCompactionPolicy {
        policy: CompactionPolicy {
            cache_expiry_ms: compaction.cache_expiry_ms,
            cache_expiry_min_tokens: compaction.cache_expiry_min_tokens,
        },
        max_context_length: compaction.max_context_length.map(|value| value as usize),
        lean: compaction.lean.unwrap_or(false),
    });
    let compiled_model_id = compiled_freebuff_model_id_of_row(row, supported_ids);
    let options = CliRootOptions {
        is_freebuff: true,
        model_label: Some(row.display_name.clone()),
        compaction,
        compiled_model_id,
        ..CliRootOptions::default()
    };
    let root = create_base3_cli_root(&row.handle, &options);
    let mut object = root.as_object().cloned().unwrap_or_default();
    object.insert(
        "id".to_string(),
        serde_json::json!(FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID),
    );
    object.insert(
        "displayName".to_string(),
        serde_json::json!(format!("Buffy on {}", row.display_name)),
    );
    AgentTemplate::new(Value::Object(object))
}

/// Catalog-mode model directory: every id it hands out or accepts is a row
/// key; a legacy id resolves through the row's `legacyDigests`.
#[derive(Debug, Clone)]
pub struct CatalogModelDirectory {
    pub catalog: FreebuffModelCatalog,
    rows: Vec<FreebuffCatalogRow>,
    recommended_key: String,
    fallback_key: String,
    now: f64,
}

impl CatalogModelDirectory {
    pub fn new(catalog: FreebuffModelCatalog, now: f64) -> Self {
        let rows = listable_freebuff_catalog_rows(&catalog, now);
        let recommended_key = catalog
            .recommended_key
            .clone()
            .filter(|key| rows.iter().any(|row| &row.key == key))
            .or_else(|| {
                rows.iter()
                    .find(|row| row.access == "open")
                    .map(|row| row.key.clone())
            })
            .or_else(|| rows.first().map(|row| row.key.clone()))
            .unwrap_or_else(|| FALLBACK_FREEBUFF_MODEL_ID.to_string());
        let fallback_key = catalog
            .fallback_key
            .clone()
            .filter(|key| rows.iter().any(|row| &row.key == key))
            .unwrap_or_else(|| recommended_key.clone());
        Self {
            catalog,
            rows,
            recommended_key,
            fallback_key,
            now,
        }
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn rows(&self) -> &[FreebuffCatalogRow] {
        &self.rows
    }

    pub fn recommended_key(&self) -> &str {
        &self.recommended_key
    }

    pub fn fallback_key(&self) -> &str {
        &self.fallback_key
    }

    pub fn row(&self, id: Option<&str>) -> Option<&FreebuffCatalogRow> {
        let id = id?;
        self.rows
            .iter()
            .find(|row| row.key == id)
            .or_else(|| find_freebuff_catalog_row_for_legacy_id(&self.rows, id))
    }

    pub fn is_known(&self, id: Option<&str>) -> bool {
        self.row(id).is_some()
    }

    pub fn efforts(&self, id: Option<&str>) -> Option<&[String]> {
        self.row(id)
            .and_then(|row| row.efforts.as_deref())
            .filter(|efforts| !efforts.is_empty())
    }

    pub fn default_effort(&self, id: Option<&str>) -> Option<String> {
        let row = self.row(id)?;
        let efforts = row.efforts.as_ref().filter(|efforts| !efforts.is_empty())?;
        Some(
            row.default_effort
                .clone()
                .unwrap_or_else(|| efforts[efforts.len() - 1].clone()),
        )
    }

    pub fn is_available(&self, id: &str) -> bool {
        self.row(Some(id)).is_some()
    }

    pub fn is_premium(&self, id: Option<&str>) -> bool {
        self.row(id).is_some_and(|row| row.premium)
    }

    pub fn plan_required(&self, id: &str) -> bool {
        self.row(Some(id)).is_some_and(|row| row.access == "locked")
    }

    pub fn badges(&self, id: &str) -> Vec<FreebuffCatalogBadge> {
        self.row(Some(id)).map(|row| row.badges.clone()).unwrap_or_default()
    }

    pub fn context_window(&self, id: Option<&str>) -> u64 {
        self.row(id)
            .and_then(|row| row.context_window)
            .unwrap_or(FREEBUFF_DEFAULT_CONTEXT_WINDOW)
    }

    pub fn resolve_selection(&self, id: Option<&str>) -> String {
        self.row(id)
            .map(|row| row.key.clone())
            .unwrap_or_else(|| self.recommended_key.clone())
    }

    pub fn resolve_for_access_tier(&self, id: &str) -> String {
        self.resolve_selection(Some(id))
    }

    pub fn withdrawn_message(&self, id: &str) -> String {
        let display = |key: &str| -> String {
            self.row(Some(key))
                .map(|row| row.display_name.clone())
                .unwrap_or_else(|| key.to_string())
        };
        format!(
            "{} is no longer available in Freebuff. We recommend using {} instead.",
            display(id),
            display(&self.recommended_key)
        )
    }

    pub fn plans_url(&self) -> &str {
        &self.catalog.plans_url
    }

    /// The handle a key is sent as, from the catalog held right now.
    pub fn handle_for(&self, key: &str, now: f64) -> Option<String> {
        listable_freebuff_catalog_rows(&self.catalog, now)
            .into_iter()
            .find(|row| row.key == key)
            .map(|row| row.handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_row(key: &str, handle: &str) -> FreebuffCatalogRow {
        FreebuffCatalogRow {
            key: key.to_string(),
            handle: handle.to_string(),
            display_name: "Sample".to_string(),
            tagline: "A sample".to_string(),
            tagline_tooltip: None,
            warning: None,
            badges: vec![],
            multimodal: false,
            premium: false,
            data_use: "service".to_string(),
            access: "open".to_string(),
            locked_label: None,
            locked_tooltip: None,
            efforts: Some(vec!["low".to_string(), "high".to_string()]),
            default_effort: None,
            reasoning_effort: None,
            context_window: Some(200_000),
            compaction: Some(FreebuffCatalogCompaction {
                cache_expiry_ms: 1000,
                cache_expiry_min_tokens: 0,
                max_context_length: Some(110_000),
                lean: Some(true),
            }),
            sort_order: 1.0,
            placement: None,
            peak_pills: None,
            opens_at: None,
            legacy_digests: Some(vec![freebuff_legacy_model_digest("sample/model")]),
            replaces_keys: None,
        }
    }

    fn sample_catalog() -> Value {
        json!({
            "protocol": 1,
            "version": "v1",
            "issuedAt": 1000,
            "refreshAt": 2000,
            "plansUrl": "https://freebuff.com/plans",
            "recommendedKey": "k1",
            "rows": [
                {
                    "key": "k1",
                    "handle": "fbm1.abc",
                    "displayName": "Sample",
                    "tagline": "A sample",
                    "badges": [],
                    "multimodal": false,
                    "premium": false,
                    "dataUse": "service",
                    "access": "open",
                    "efforts": ["low", "high"],
                    "contextWindow": 200000,
                    "sortOrder": 1,
                    "legacyDigests": [freebuff_legacy_model_digest("sample/model")]
                },
                {
                    "key": "future",
                    "handle": "fbm1.future",
                    "displayName": "Future",
                    "tagline": "Later",
                    "badges": [],
                    "multimodal": false,
                    "premium": true,
                    "dataUse": "training",
                    "access": "locked",
                    "sortOrder": 2,
                    "opensAt": 5000
                }
            ]
        })
    }

    #[test]
    fn protocol_constants_and_signature_payload_match() {
        assert!(is_freebuff_model_handle(Some("fbm1.abc")));
        assert!(!is_freebuff_model_handle(Some("deepseek/deepseek-v4-flash")));
        assert_eq!(
            freebuff_device_signature_payload("get", "/api/v1/freebuff/models", 42, "abc", Some("f1")),
            "freebuff-device-v1\nGET\n/api/v1/freebuff/models\n42\nabc\nf1"
        );
        assert_eq!(
            freebuff_device_signature_payload("post", "/x", 1, "d", None),
            "freebuff-device-v1\nPOST\n/x\n1\nd\n"
        );
    }

    #[test]
    fn reasoning_effort_vocabulary_and_clamp() {
        assert_eq!(reasoning_effort_rank("high"), Some(3));
        assert_eq!(reasoning_effort_rank("nope"), None);
        assert_eq!(reasoning_effort_label("medium", &[]), "Balanced");
        let deepseek = vec!["minimal".to_string(), "low".to_string(), "high".to_string(), "max".to_string()];
        assert_eq!(reasoning_effort_label("minimal", &deepseek), "Instant");
        assert_eq!(reasoning_effort_label("low", &deepseek), "Balanced");
        let allowed = vec!["low".to_string(), "high".to_string()];
        assert_eq!(clamp_reasoning_effort(Some("max"), &allowed, "high"), "high");
        assert_eq!(clamp_reasoning_effort(Some("minimal"), &allowed, "high"), "low");
        assert_eq!(clamp_reasoning_effort(None, &allowed, "high"), "high");
        assert_eq!(clamp_reasoning_effort(Some("bogus"), &allowed, "high"), "high");
        assert_eq!(clamp_reasoning_effort(Some("low"), &[], "high"), "high");
        assert_eq!(byok_reasoning_efforts("chatgpt"), &CHATGPT_REASONING_EFFORTS);
        assert_eq!(byok_reasoning_efforts("openai"), &BYOK_REASONING_EFFORTS);
        assert!(is_provider_reasoning_effort("xhigh"));
    }

    #[test]
    fn digest_is_stable_and_legacy_lookup_finds_rows() {
        let digest = freebuff_legacy_model_digest("sample/model");
        assert_eq!(digest.len(), 16);
        assert_eq!(digest, freebuff_legacy_model_digest("sample/model"));
        let catalog = parse_freebuff_model_catalog(&sample_catalog()).unwrap();
        let now = 1000.0;
        let rows = listable_freebuff_catalog_rows(&catalog, now);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "k1");
        let found = find_freebuff_catalog_row_for_legacy_id(&catalog.rows, "sample/model").unwrap();
        assert_eq!(found.key, "k1");
        assert_eq!(
            compiled_freebuff_model_id_of_row(&rows[0], &["sample/model", "other/model"]),
            Some("sample/model".to_string())
        );
        assert_eq!(compiled_freebuff_model_id_of_row(&rows[0], &["other/model"]), None);
        assert!(find_freebuff_catalog_row_for_legacy_id(&catalog.rows, "unknown/model").is_none());
    }

    #[test]
    fn catalog_parsing_rejects_bad_payloads() {
        assert!(parse_freebuff_model_catalog(&sample_catalog()).is_some());
        let mut bad = sample_catalog();
        bad["protocol"] = json!(2);
        assert!(parse_freebuff_model_catalog(&bad).is_none());
        let mut bad = sample_catalog();
        bad["rows"][0]["dataUse"] = json!("other");
        assert!(parse_freebuff_model_catalog(&bad).is_none());
        let mut bad = sample_catalog();
        bad["rows"][0]["efforts"] = json!(["bogus"]);
        assert!(parse_freebuff_model_catalog(&bad).is_none());
        let mut bad = sample_catalog();
        bad["rows"][0]["access"] = json!("secret");
        assert!(parse_freebuff_model_catalog(&bad).is_none());
    }

    #[test]
    fn catalog_directory_and_root_agent_follow_rows() {
        let catalog = parse_freebuff_model_catalog(&sample_catalog()).unwrap();
        let directory = CatalogModelDirectory::new(catalog, 1000.0);
        assert_eq!(directory.recommended_key(), "k1");
        assert_eq!(directory.fallback_key(), "k1");
        assert!(directory.row(Some("k1")).is_some());
        assert_eq!(directory.row(Some("sample/model")).unwrap().key, "k1");
        assert!(directory.row(Some("future")).is_none());
        assert_eq!(directory.resolve_selection(Some("sample/model")), "k1");
        assert_eq!(directory.resolve_selection(Some("missing")), "k1");
        assert_eq!(directory.efforts(Some("k1")), Some(&["low".to_string(), "high".to_string()][..]));
        assert_eq!(directory.default_effort(Some("k1")), Some("high".to_string()));
        assert!(!directory.is_premium(Some("k1")));
        assert!(!directory.plan_required("k1"));
        assert_eq!(directory.context_window(Some("k1")), 200_000);
        assert_eq!(directory.context_window(None), FREEBUFF_DEFAULT_CONTEXT_WINDOW);
        assert_eq!(directory.handle_for("k1", 1000.0), Some("fbm1.abc".to_string()));
        assert!(directory.withdrawn_message("gone").contains("no longer available"));

        let row = sample_row("k1", "fbm1.abc");
        let template = freebuff_catalog_root_agent(&row, &["sample/model"]);
        assert_eq!(template.id(), FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID);
        assert_eq!(template.display_name(), Some("Buffy on Sample"));
        assert_eq!(template.model(), Some("fbm1.abc"));
        assert!(template.system_prompt().contains("Model: Sample."));
        assert_eq!(template.compact_context_max_length(), Some(110_000));
        assert!(template.system_prompt().contains("# Context budget"));
    }
}
