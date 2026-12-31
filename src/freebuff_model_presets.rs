//! Freebuff model presets (Efficient / Balanced / Powerful stops).
//!
//! Port of `common/src/util/freebuff-model-presets.ts`.

use std::collections::HashMap;

use crate::compiled_models::{
    freebuff_model_id_matches, DEEPSEEK_V4_FLASH_MODEL_ID, MIMO_V25_MODEL_ID,
    MUSE_SPARK_13_MODEL_ID,
};

pub const FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY: &str = "m-61c26317cc";
pub const FREEBUFF_DEEPSEEK_FLASH_CATALOG_KEY: &str = "m-8db1ccbba6";
pub const FREEBUFF_MIMO_SLOW_CATALOG_KEY: &str = FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY;
pub const FREEBUFF_DEEPSEEK_SLOW_CATALOG_KEY: &str = FREEBUFF_DEEPSEEK_FLASH_CATALOG_KEY;

pub const FREEBUFF_THINKING_LEVELS_SUMMARY: &str =
    "Instant answers quickest; Max thinks longest.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffModelPresetId {
    Efficient,
    Balanced,
    Powerful,
}

impl FreebuffModelPresetId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Efficient => "efficient",
            Self::Balanced => "balanced",
            Self::Powerful => "powerful",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffModelPreset {
    pub id: FreebuffModelPresetId,
    pub label: String,
    pub model_id: String,
    pub reasoning_effort: Option<String>,
    pub thinking_level: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FreebuffPresetModel {
    pub id: String,
    pub compiled_id: Option<String>,
    pub display_name: String,
    pub price: Option<f64>,
    pub available: Option<bool>,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FreebuffModelPresetParams<'a> {
    pub access_tier: Option<&'a str>,
    pub is_subscriber: bool,
    pub balance: f64,
    pub pricing: Option<&'a HashMap<String, f64>>,
    pub models: Option<&'a [FreebuffPresetModel]>,
    pub recommended_model_id: Option<&'a str>,
    pub chat_mode: bool,
}

pub fn freebuff_thinking_level_hint(id: FreebuffModelPresetId) -> &'static str {
    match id {
        FreebuffModelPresetId::Efficient => {
            "Instant: light reasoning, quickest replies. Good for small edits and questions."
        }
        FreebuffModelPresetId::Balanced => {
            "Default: thinks the task through before answering. Best for most work."
        }
        FreebuffModelPresetId::Powerful => {
            "Max: the most reasoning, slowest replies. For hard bugs and large changes."
        }
    }
}

fn thinking_level_label(id: FreebuffModelPresetId) -> &'static str {
    match id {
        FreebuffModelPresetId::Efficient => "Instant",
        FreebuffModelPresetId::Balanced => "Default",
        FreebuffModelPresetId::Powerful => "Max",
    }
}

fn flash_slow_offered(models: Option<&[FreebuffPresetModel]>) -> bool {
    match models {
        None => true,
        Some(rows) => rows.iter().any(|row| {
            row.id == FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY && row.available != Some(false)
        }),
    }
}

pub fn get_freebuff_model_presets(params: &FreebuffModelPresetParams<'_>) -> Vec<FreebuffModelPreset> {
    let presets = tier_presets(params);
    if !params.chat_mode || !flash_slow_offered(params.models) {
        return presets;
    }
    presets
        .into_iter()
        .map(|preset| {
            if preset.id == FreebuffModelPresetId::Balanced {
                FreebuffModelPreset {
                    id: FreebuffModelPresetId::Balanced,
                    label: preset.label,
                    model_id: FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY.to_string(),
                    reasoning_effort: None,
                    thinking_level: false,
                }
            } else {
                preset
            }
        })
        .collect()
}

fn tier_presets(params: &FreebuffModelPresetParams<'_>) -> Vec<FreebuffModelPreset> {
    let models = params.models;
    let only = models.and_then(|rows| {
        if rows.len() == 1 {
            rows.first()
        } else {
            None
        }
    });
    if let Some(only) = only
        && only.efforts.len() > 1
    {
        return thinking_level_presets(only, &only.efforts);
    }

    let limited = params.access_tier == Some("limited");
    let premium = params.is_subscriber || params.balance >= 100.0;
    let row_for = |id: &str| -> Option<&FreebuffPresetModel> {
        models.and_then(|rows| {
            rows.iter()
                .find(|row| freebuff_model_id_matches(Some(row.compiled_id.as_deref().unwrap_or(&row.id)), id))
        })
    };
    let pricing = params.pricing;
    let preset = |id: FreebuffModelPresetId,
                  label: &str,
                  model_id: &str,
                  reasoning_effort: Option<&str>|
     -> FreebuffModelPreset {
        let row = row_for(model_id)
            .or_else(|| {
                (model_id != MIMO_V25_MODEL_ID)
                    .then(|| row_for(DEEPSEEK_V4_FLASH_MODEL_ID))
                    .flatten()
            })
            .or_else(|| row_for(MIMO_V25_MODEL_ID));
        let resolved_id = row
            .and_then(|row| row.compiled_id.as_deref().or(Some(row.id.as_str())))
            .unwrap_or(model_id);
        let effort = if freebuff_model_id_matches(Some(resolved_id), model_id) {
            reasoning_effort.map(str::to_string)
        } else if freebuff_model_id_matches(Some(resolved_id), MIMO_V25_MODEL_ID) {
            None
        } else {
            Some("high".to_string())
        };
        FreebuffModelPreset {
            id,
            label: label.to_string(),
            model_id: row.map(|row| row.id.clone()).unwrap_or_else(|| model_id.to_string()),
            reasoning_effort: effort,
            thinking_level: false,
        }
    };

    if !limited {
        return vec![
            preset(
                FreebuffModelPresetId::Efficient,
                "Instant",
                DEEPSEEK_V4_FLASH_MODEL_ID,
                Some("low"),
            ),
            preset(
                FreebuffModelPresetId::Balanced,
                "Balanced",
                DEEPSEEK_V4_FLASH_MODEL_ID,
                Some("low"),
            ),
            preset(
                FreebuffModelPresetId::Powerful,
                "Powerful",
                DEEPSEEK_V4_FLASH_MODEL_ID,
                Some("max"),
            ),
        ];
    }

    let flash_slow = |id: FreebuffModelPresetId, label: &str| -> FreebuffModelPreset {
        if flash_slow_offered(models) {
            FreebuffModelPreset {
                id,
                label: label.to_string(),
                model_id: FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY.to_string(),
                reasoning_effort: None,
                thinking_level: false,
            }
        } else {
            preset(id, label, DEEPSEEK_V4_FLASH_MODEL_ID, Some("low"))
        }
    };

    let starts_word = |text: &str, prefix: &str| -> bool {
        let Some(rest) = text.strip_prefix(prefix) else {
            return false;
        };
        rest.chars()
            .next()
            .is_none_or(|ch| !(ch.is_ascii_alphanumeric() || ch == '_'))
    };
    let name_matches = |name: &str| -> bool {
        let lower = name.to_lowercase();
        starts_word(&lower, "glyph")
            || starts_word(&lower, "solar mini")
            || starts_word(&lower, "solar pro")
    };
    let free = models.and_then(|rows| {
        rows.iter().find(|row| {
            if row.available == Some(false) || !name_matches(&row.display_name) {
                return false;
            }
            let price = row
                .price
                .or_else(|| pricing.and_then(|prices| prices.get(&row.id).copied()));
            price == Some(0.0)
        })
    });

    let recommended: Option<(String, Option<String>)> = match params.recommended_model_id {
        None => None,
        Some(recommended_model_id) => match models {
            Some(rows) => rows
                .iter()
                .find(|row| row.id == recommended_model_id && row.available != Some(false))
                .map(|row| (row.id.clone(), row.default_effort.clone())),
            None => Some((recommended_model_id.to_string(), None)),
        },
    };
    let base = |id: FreebuffModelPresetId, label: &str| -> FreebuffModelPreset {
        match &recommended {
            Some((model_id, default_effort)) => FreebuffModelPreset {
                id,
                label: label.to_string(),
                model_id: model_id.clone(),
                reasoning_effort: default_effort.clone(),
                thinking_level: false,
            },
            None => flash_slow(id, label),
        }
    };

    let efficient = match free {
        Some(row) => FreebuffModelPreset {
            id: FreebuffModelPresetId::Efficient,
            label: "Efficient".to_string(),
            model_id: row.id.clone(),
            reasoning_effort: row
                .default_effort
                .clone()
                .or_else(|| row.efforts.first().cloned()),
            thinking_level: false,
        },
        None => base(FreebuffModelPresetId::Efficient, "Efficient"),
    };
    let powerful = if premium {
        preset(
            FreebuffModelPresetId::Powerful,
            "Powerful",
            MUSE_SPARK_13_MODEL_ID,
            Some("high"),
        )
    } else {
        preset(
            FreebuffModelPresetId::Powerful,
            "Powerful",
            DEEPSEEK_V4_FLASH_MODEL_ID,
            Some("high"),
        )
    };
    vec![
        efficient,
        base(FreebuffModelPresetId::Balanced, "Balanced"),
        powerful,
    ]
}

fn thinking_level_presets(
    row: &FreebuffPresetModel,
    efforts: &[String],
) -> Vec<FreebuffModelPreset> {
    let balanced = row
        .default_effort
        .clone()
        .filter(|effort| efforts.iter().any(|candidate| candidate == effort))
        .unwrap_or_else(|| efforts[efforts.len() - 1].clone());
    let first = efforts[0].clone();
    let last = efforts[efforts.len() - 1].clone();
    let mut stops = vec![first];
    if !stops.contains(&balanced) {
        stops.push(balanced.clone());
    }
    if !stops.contains(&last) {
        stops.push(last);
    }
    stops
        .into_iter()
        .map(|effort| {
            let id = if effort == balanced {
                FreebuffModelPresetId::Balanced
            } else if efforts.iter().position(|candidate| candidate == &effort)
                < efforts.iter().position(|candidate| candidate == &balanced)
            {
                FreebuffModelPresetId::Efficient
            } else {
                FreebuffModelPresetId::Powerful
            };
            FreebuffModelPreset {
                id,
                label: thinking_level_label(id).to_string(),
                model_id: row.id.clone(),
                reasoning_effort: Some(effort),
                thinking_level: true,
            }
        })
        .collect()
}

pub fn matching_freebuff_model_preset<'a>(
    presets: &'a [FreebuffModelPreset],
    model_id: Option<&str>,
    effort: Option<&str>,
) -> Option<&'a FreebuffModelPreset> {
    let matches = |preset: &FreebuffModelPreset| -> bool {
        model_id.is_some_and(|model_id| freebuff_model_id_matches(Some(model_id), &preset.model_id))
            && effort == preset.reasoning_effort.as_deref()
    };
    presets
        .iter()
        .find(|preset| preset.id == FreebuffModelPresetId::Balanced && matches(preset))
        .or_else(|| presets.iter().find(|preset| matches(preset)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_presets() {
        let presets = get_freebuff_model_presets(&FreebuffModelPresetParams::default());
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[0].label, "Instant");
        assert_eq!(presets[0].reasoning_effort.as_deref(), Some("low"));
        assert_eq!(presets[1].label, "Balanced");
        assert_eq!(presets[2].label, "Powerful");
        assert_eq!(presets[2].reasoning_effort.as_deref(), Some("max"));
    }

    #[test]
    fn limited_presets_use_flash_slow_key() {
        let params = FreebuffModelPresetParams {
            access_tier: Some("limited"),
            ..Default::default()
        };
        let presets = get_freebuff_model_presets(&params);
        assert_eq!(presets[0].model_id, FREEBUFF_DEEPSEEK_FLASH_SLOW_CATALOG_KEY);
        assert_eq!(presets[2].reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn thinking_levels_for_single_model() {
        let row = FreebuffPresetModel {
            id: "m-one".into(),
            display_name: "One".into(),
            efforts: vec!["low".into(), "high".into(), "max".into()],
            default_effort: Some("high".into()),
            ..Default::default()
        };
        let params = FreebuffModelPresetParams {
            models: Some(std::slice::from_ref(&row)),
            ..Default::default()
        };
        let presets = get_freebuff_model_presets(&params);
        assert_eq!(presets.len(), 3);
        assert!(presets.iter().all(|preset| preset.thinking_level));
        assert_eq!(presets[1].label, "Default");
        assert_eq!(presets[1].reasoning_effort.as_deref(), Some("high"));
    }
}
