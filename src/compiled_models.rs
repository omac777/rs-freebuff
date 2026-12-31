//! Compiled Freebuff model list and fallback directory.
//!
//! Port of `common/src/constants/freebuff-models.ts` (compiled picker rows,
//! context windows, gating lists, effort helpers and resolution) plus the
//! compiled half of `freebuff-model-directory.ts`.

use serde::{Deserialize, Serialize};

use crate::model_catalog::{
    clamp_reasoning_effort, FALLBACK_FREEBUFF_MODEL_ID, FREEBUFF_DEFAULT_CONTEXT_WINDOW,
};

pub const FREEBUFF_AI_TRAINING_NOTICE: &str = "May use data for AI training";
pub const FREEBUFF_ANONYMOUS_PROVIDER_WARNING: &str = "Anonymous provider retains prompts";
pub const MUSE_SPARK_FALLBACK_NOTICE: &str =
    "When it's busy, DeepSeek V4.1 Flash answers instead.";
pub const FREEBUFF_DEPLOYMENT_HOURS_LABEL: &str = "9am ET-5pm PT every day";

pub const DEEPSEEK_V4_PRO_MODEL_ID: &str = "deepseek/deepseek-v4-pro";
pub const DEEPSEEK_V4_FLASH_MODEL_ID: &str = "deepseek/deepseek-v4-flash";
pub const DEEPSEEK_V4_FLASH_FAST_MODEL_ID: &str = "deepseek/deepseek-v4-flash-fast";
pub const MINIMAX_M3_MODEL_ID: &str = "minimax/minimax-m3";
pub const OX_ALPHA_MODEL_ID: &str = "stealth/ox-alpha";
pub const SPACE_BUNNY_ALPHA_MODEL_ID: &str = "stealth/space-bunny-alpha";
pub const GPT_5_6_LUNA_MODEL_ID: &str = "openai/gpt-5.6-luna";
pub const GPT_5_6_LUNA_ES_MODEL_ID: &str = "openai/gpt-5.6-luna-es";
pub const GPT_6_LUNA_MODEL_ID: &str = "openai/gpt-6-luna";
pub const GPT_61_SOL_MODEL_ID: &str = "openai/gpt-6.1-sol";
pub const GPT_61_TERRA_MODEL_ID: &str = "openai/gpt-6.1-terra";
pub const GEMINI_4_ARGON_MODEL_ID: &str = "google/gemini-4-argon";
pub const GEMINI_38_FLASH_MODEL_ID: &str = "google/gemini-3.8-flash";
pub const GEMINI_PRO_MODEL_ID: &str = "google/gemini-3.1-pro-preview";
pub const SOLAR_PRO_4_MODEL_ID: &str = "upstage/solar-pro4";
pub const SOLAR_MINI_4_MODEL_ID: &str = "upstage/solar-mini4";
pub const MUSE_SPARK_13_MODEL_ID: &str = "meta/muse-spark-1.3-contributor";
pub const MUSE_SPARK_12_MODEL_ID: &str = "meta/muse-spark-1.2-contributor";
pub const GLM_V52_MODEL_ID: &str = "z-ai/glm-5.2";
pub const GLM_V53_FLASH_MODEL_ID: &str = "z-ai/glm-5.3-flash";
pub const MIMO_V25_MODEL_ID: &str = "mimo/mimo-v2.5";
pub const MIMO_V26_PRO_MODEL_ID: &str = "mimo/mimo-v2.6-pro";
pub const FABLE_5_1_MODEL_ID: &str = "anthropic/claude-fable-5.1";
pub const DEEPSEEK_V4_FLASH_FIREWORKS_MODEL_ID: &str = "fireworks/deepseek-v4-flash";

pub const DEFAULT_FREEBUFF_MODEL_ID: &str = DEEPSEEK_V4_FLASH_MODEL_ID;
pub const LIMITED_FREEBUFF_MODEL_ID: &str = DEEPSEEK_V4_FLASH_MODEL_ID;
pub const LIMITED_FREEBUFF_HERO_MODEL_ID: &str = DEEPSEEK_V4_FLASH_MODEL_ID;

const EFFORTS_THROUGH_MAX: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const EFFORTS_LOW_THROUGH_XHIGH: &[&str] = &["low", "medium", "high", "xhigh"];
const EFFORTS_THROUGH_HIGH: &[&str] = &["low", "medium", "high"];
const EFFORTS_HIGH_ONLY: &[&str] = &["high"];
const DEEPSEEK_V4_REASONING_EFFORTS: &[&str] = &["minimal", "low", "high", "max"];
const OX_ALPHA_REASONING_EFFORTS: &[&str] = &["low", "high", "max"];
const GLM_V53_FLASH_REASONING_EFFORTS: &[&str] = &["low", "high"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreebuffModelPill {
    pub short: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffModelSupersededBy {
    pub model_id: String,
    pub notice: String,
    pub action_label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffModelOption {
    pub id: String,
    pub display_name: String,
    pub tagline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tagline_tooltip: Option<String>,
    pub availability: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub data_use: String,
    pub premium: bool,
    pub multimodal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_new: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experimental: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promotional: Option<FreebuffModelPill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leaving_soon: Option<FreebuffModelPill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable_fallback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<FreebuffModelSupersededBy>,
}

fn strs(values: &[&str]) -> Option<Vec<String>> {
    Some(values.iter().map(|value| value.to_string()).collect())
}

fn pill(value: (&str, &str)) -> FreebuffModelPill {
    FreebuffModelPill {
        short: value.0.to_string(),
        tooltip: value.1.to_string(),
    }
}

fn opt(value: Option<&str>) -> Option<String> {
    value.map(str::to_string)
}

fn supported_models() -> Vec<FreebuffModelOption> {
    let training = Some(FREEBUFF_AI_TRAINING_NOTICE);
    let stealth = Some(FREEBUFF_ANONYMOUS_PROVIDER_WARNING);
    let solar_promo = Some(("Promotional", "Temporary price. It goes up when the promotion ends."));
    let leaving = Some((
        "Leaving",
        "This model is leaving Freebuff soon. Pick another model to keep working without interruption.",
    ));
    let sol_promo = Some((
        "1 per day",
        "A promotional price that goes up when the promotion ends. Open with a US connection or a paid plan. One session a day on every plan.",
    ));
    let terra_promo = Some((
        "2 per day",
        "Included with a paid plan (Pro on limited access). Two sessions a day on every plan.",
    ));
    let down_tooltip =
        "If its provider is down, DeepSeek V4.1 Flash answers for the rest of the session.";
    let argon_tooltip =
        "On Google flex capacity. If it is down, DeepSeek V4.1 Flash answers for the rest of the session.";
    vec![
        FreebuffModelOption {
            id: OX_ALPHA_MODEL_ID.into(),
            display_name: "Ox Alpha".into(),
            tagline: "1M context".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: stealth.map(str::to_string),
            data_use: "service".into(),
            premium: false,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(OX_ALPHA_REASONING_EFFORTS),
            default_effort: opt(Some("high")),
            is_new: None,
            experimental: Some(true),
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: SPACE_BUNNY_ALPHA_MODEL_ID.into(),
            display_name: "Space Bunny Alpha".into(),
            tagline: "1M context".into(),
            tagline_tooltip: opt(Some(
                "Stealth model. May change or be withdrawn without notice.",
            )),
            availability: "always".into(),
            warning: stealth.map(str::to_string),
            data_use: "service".into(),
            premium: false,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_THROUGH_MAX),
            default_effort: opt(Some("high")),
            is_new: None,
            experimental: Some(true),
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: DEEPSEEK_V4_PRO_MODEL_ID.into(),
            display_name: "DeepSeek V4 Pro".into(),
            tagline: "Deep reasoning".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: true,
            multimodal: false,
            reasoning_effort: opt(Some("high")),
            efforts: strs(DEEPSEEK_V4_REASONING_EFFORTS),
            default_effort: opt(Some("high")),
            is_new: None,
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: MINIMAX_M3_MODEL_ID.into(),
            display_name: "MiniMax M3".into(),
            tagline: "Fastest".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: None,
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GPT_5_6_LUNA_MODEL_ID.into(),
            display_name: "GPT-5.6 Luna".into(),
            tagline: "Strong all-around".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_THROUGH_MAX),
            default_effort: opt(Some("high")),
            is_new: None,
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GPT_6_LUNA_MODEL_ID.into(),
            display_name: "GPT-6 Luna".into(),
            tagline: "Strong all-around".into(),
            tagline_tooltip: opt(Some(
                "On OpenAI flex capacity, with a standard-tier backup when it’s busy.",
            )),
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_LOW_THROUGH_XHIGH),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: Some(true),
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GPT_61_SOL_MODEL_ID.into(),
            display_name: "GPT-6.1 Sol".into(),
            tagline: "OpenAI flagship · 1 session a day".into(),
            tagline_tooltip: opt(Some(down_tooltip)),
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("medium")),
            efforts: strs(EFFORTS_THROUGH_HIGH),
            default_effort: opt(Some("medium")),
            is_new: Some(true),
            experimental: None,
            promotional: sol_promo.map(pill),
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GPT_61_TERRA_MODEL_ID.into(),
            display_name: "GPT-6.1 Terra".into(),
            tagline: "OpenAI · 2 sessions a day".into(),
            tagline_tooltip: opt(Some(down_tooltip)),
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("medium")),
            efforts: strs(EFFORTS_THROUGH_HIGH),
            default_effort: opt(Some("medium")),
            is_new: Some(true),
            experimental: None,
            promotional: terra_promo.map(pill),
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GEMINI_4_ARGON_MODEL_ID.into(),
            display_name: "Gemini 4 Argon".into(),
            tagline: "Google flagship".into(),
            tagline_tooltip: opt(Some(argon_tooltip)),
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("medium")),
            efforts: strs(EFFORTS_THROUGH_HIGH),
            default_effort: opt(Some("medium")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: leaving.map(pill),
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: SOLAR_PRO_4_MODEL_ID.into(),
            display_name: "Solar Pro 4".into(),
            tagline: "Upstage flagship".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: false,
            multimodal: false,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: None,
            experimental: None,
            promotional: solar_promo.map(pill),
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: SOLAR_MINI_4_MODEL_ID.into(),
            display_name: "Solar Mini 4.5".into(),
            tagline: "Fast and light".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: false,
            multimodal: false,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: Some(true),
            experimental: None,
            promotional: solar_promo.map(pill),
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GEMINI_38_FLASH_MODEL_ID.into(),
            display_name: "Gemini 3.8 Flash".into(),
            tagline: "1M context".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_HIGH_ONLY),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: leaving.map(pill),
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: MUSE_SPARK_13_MODEL_ID.into(),
            display_name: "Muse Spark 1.3".into(),
            tagline: "Falls back when busy".into(),
            tagline_tooltip: opt(Some(MUSE_SPARK_FALLBACK_NOTICE)),
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: false,
            multimodal: false,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_THROUGH_HIGH),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: MUSE_SPARK_12_MODEL_ID.into(),
            display_name: "Muse Spark 1.2".into(),
            tagline: "Queue".into(),
            tagline_tooltip: opt(Some(MUSE_SPARK_FALLBACK_NOTICE)),
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: false,
            multimodal: false,
            reasoning_effort: opt(Some("high")),
            efforts: strs(EFFORTS_THROUGH_HIGH),
            default_effort: opt(Some("high")),
            is_new: None,
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: Some(FreebuffModelSupersededBy {
                model_id: MUSE_SPARK_13_MODEL_ID.into(),
                notice: "Muse Spark 1.3 replaces Muse Spark 1.2".into(),
                action_label: "Switch to Muse Spark 1.3".into(),
            }),
        },
        FreebuffModelOption {
            id: GLM_V52_MODEL_ID.into(),
            display_name: "GLM 5.2".into(),
            tagline: "Unlock by referring friends".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: false,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: None,
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: GLM_V53_FLASH_MODEL_ID.into(),
            display_name: "GLM 5.3 Flash".into(),
            tagline: "Deep reasoning".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: false,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(GLM_V53_FLASH_REASONING_EFFORTS),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: DEEPSEEK_V4_FLASH_MODEL_ID.into(),
            display_name: "DeepSeek V4.1 Flash 12/14".into(),
            tagline: "Smart & Fast".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: false,
            multimodal: true,
            reasoning_effort: opt(Some("low")),
            efforts: strs(DEEPSEEK_V4_REASONING_EFFORTS),
            default_effort: opt(Some("low")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: DEEPSEEK_V4_FLASH_FAST_MODEL_ID.into(),
            display_name: "DeepSeek V4.1 Flash Fast 12/14".into(),
            tagline: "Fast".into(),
            tagline_tooltip: opt(Some("Runs on DeepSeek’s own API.")),
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: opt(Some("high")),
            efforts: strs(DEEPSEEK_V4_REASONING_EFFORTS),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: opt(Some(DEEPSEEK_V4_FLASH_MODEL_ID)),
            superseded_by: None,
        },
        FreebuffModelOption {
            id: MIMO_V25_MODEL_ID.into(),
            display_name: "MiMo v2.6 Flash Fast".into(),
            tagline: "Balanced".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: false,
            multimodal: true,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: MIMO_V26_PRO_MODEL_ID.into(),
            display_name: "MiMo 2.6 Pro".into(),
            tagline: "Strong reasoning".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: None,
            data_use: "service".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: None,
            efforts: None,
            default_effort: None,
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
        FreebuffModelOption {
            id: FABLE_5_1_MODEL_ID.into(),
            display_name: "Claude Fable 5.1".into(),
            tagline: "Anthropic's most intelligent model".into(),
            tagline_tooltip: None,
            availability: "always".into(),
            warning: training.map(str::to_string),
            data_use: "training".into(),
            premium: true,
            multimodal: true,
            reasoning_effort: None,
            efforts: strs(EFFORTS_THROUGH_MAX),
            default_effort: opt(Some("high")),
            is_new: Some(true),
            experimental: None,
            promotional: None,
            leaving_soon: None,
            unavailable_fallback: None,
            superseded_by: None,
        },
    ]
}

fn find_row<'a>(models: &'a [FreebuffModelOption], id: &str) -> Option<&'a FreebuffModelOption> {
    models.iter().find(|model| model.id == id)
}

fn picker_models() -> Vec<FreebuffModelOption> {
    let supported = supported_models();
    [
        DEEPSEEK_V4_FLASH_MODEL_ID,
        MIMO_V25_MODEL_ID,
        GLM_V53_FLASH_MODEL_ID,
        DEEPSEEK_V4_FLASH_FAST_MODEL_ID,
        GPT_6_LUNA_MODEL_ID,
        MIMO_V26_PRO_MODEL_ID,
        SOLAR_MINI_4_MODEL_ID,
        SOLAR_PRO_4_MODEL_ID,
        GEMINI_38_FLASH_MODEL_ID,
        MUSE_SPARK_13_MODEL_ID,
        GEMINI_4_ARGON_MODEL_ID,
        GPT_61_TERRA_MODEL_ID,
        GPT_61_SOL_MODEL_ID,
    ]
    .into_iter()
    .filter_map(|id| find_row(&supported, id).cloned())
    .collect()
}

fn limited_model_ids() -> [&'static str; 5] {
    [
        DEEPSEEK_V4_FLASH_MODEL_ID,
        MIMO_V25_MODEL_ID,
        GLM_V53_FLASH_MODEL_ID,
        SOLAR_MINI_4_MODEL_ID,
        SOLAR_PRO_4_MODEL_ID,
    ]
}

fn pro_only_catalog_model_ids() -> [&'static str; 5] {
    [
        GEMINI_38_FLASH_MODEL_ID,
        GPT_61_SOL_MODEL_ID,
        GEMINI_4_ARGON_MODEL_ID,
        GPT_61_TERRA_MODEL_ID,
        GPT_6_LUNA_MODEL_ID,
    ]
}

fn limited_tier_plan_only_model_ids() -> Vec<&'static str> {
    let mut ids = vec![MIMO_V26_PRO_MODEL_ID, MUSE_SPARK_13_MODEL_ID];
    ids.extend(pro_only_catalog_model_ids());
    ids
}

fn limited_tier_withdrawn_model_ids() -> [&'static str; 2] {
    [GPT_61_SOL_MODEL_ID, GPT_61_TERRA_MODEL_ID]
}

fn plan_metered_catalog_model_ids() -> [&'static str; 8] {
    [
        GLM_V53_FLASH_MODEL_ID,
        GPT_6_LUNA_MODEL_ID,
        DEEPSEEK_V4_FLASH_MODEL_ID,
        GEMINI_38_FLASH_MODEL_ID,
        MIMO_V26_PRO_MODEL_ID,
        MUSE_SPARK_13_MODEL_ID,
        GPT_61_SOL_MODEL_ID,
        GEMINI_4_ARGON_MODEL_ID,
    ]
}

fn paused_free_model_ids() -> [&'static str; 6] {
    [
        GPT_5_6_LUNA_MODEL_ID,
        MINIMAX_M3_MODEL_ID,
        DEEPSEEK_V4_PRO_MODEL_ID,
        OX_ALPHA_MODEL_ID,
        SPACE_BUNNY_ALPHA_MODEL_ID,
        GLM_V52_MODEL_ID,
    ]
}

fn retired_model_ids() -> [&'static str; 4] {
    [
        MINIMAX_M3_MODEL_ID,
        GLM_V52_MODEL_ID,
        OX_ALPHA_MODEL_ID,
        DEEPSEEK_V4_PRO_MODEL_ID,
    ]
}

fn context_windows() -> [(&'static str, u64); 18] {
    [
        (MINIMAX_M3_MODEL_ID, 524_288),
        (DEEPSEEK_V4_FLASH_MODEL_ID, 1_048_576),
        (DEEPSEEK_V4_FLASH_FAST_MODEL_ID, 1_048_576),
        (DEEPSEEK_V4_PRO_MODEL_ID, 1_048_576),
        (GPT_5_6_LUNA_MODEL_ID, 1_000_000),
        (GPT_6_LUNA_MODEL_ID, 1_000_000),
        (GPT_5_6_LUNA_ES_MODEL_ID, 372_000),
        (MUSE_SPARK_12_MODEL_ID, 1_000_000),
        (OX_ALPHA_MODEL_ID, 1_000_000),
        (GLM_V53_FLASH_MODEL_ID, 1_000_000),
        (SOLAR_PRO_4_MODEL_ID, 500_000),
        (SOLAR_MINI_4_MODEL_ID, 500_000),
        (SPACE_BUNNY_ALPHA_MODEL_ID, 1_000_000),
        (GPT_61_SOL_MODEL_ID, 1_000_000),
        (GPT_61_TERRA_MODEL_ID, 1_000_000),
        (MUSE_SPARK_13_MODEL_ID, 1_000_000),
        (GEMINI_38_FLASH_MODEL_ID, 1_000_000),
        (GEMINI_4_ARGON_MODEL_ID, 1_000_000),
    ]
}

/// All supported rows in declaration order.
pub fn supported_freebuff_models() -> Vec<FreebuffModelOption> {
    supported_models()
}

/// Picker rows in picker order.
pub fn freebuff_models() -> Vec<FreebuffModelOption> {
    picker_models()
}

pub fn freebuff_model_id_matches(candidate: Option<&str>, base_id: &str) -> bool {
    let Some(candidate) = candidate else {
        return false;
    };
    if candidate == base_id {
        return true;
    }
    let Some(rest) = candidate.strip_prefix(base_id).and_then(|rest| rest.strip_prefix('-')) else {
        return false;
    };
    let digits = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if !(6..=8).contains(&digits) {
        return false;
    }
    matches!(rest[digits..].chars().next(), None | Some('-') | Some(':'))
}

pub fn is_supported_freebuff_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| supported_models().iter().any(|model| model.id == id))
}

pub fn is_freebuff_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| picker_models().iter().any(|model| model.id == id))
}

pub fn is_freebuff_premium_model_id(id: Option<&str>) -> bool {
    let Some(id) = id else {
        return false;
    };
    picker_models()
        .into_iter()
        .filter(|model| model.premium)
        .any(|model| freebuff_model_id_matches(Some(id), &model.id))
}

pub fn is_freebuff_paused_free_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| {
        paused_free_model_ids()
            .iter()
            .any(|model_id| freebuff_model_id_matches(Some(id), model_id))
    })
}

pub fn is_freebuff_retired_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| {
        retired_model_ids()
            .iter()
            .any(|model_id| freebuff_model_id_matches(Some(id), model_id))
    })
}

pub fn is_freebuff_limited_offer_model_id(id: Option<&str>) -> bool {
    id == Some(FABLE_5_1_MODEL_ID)
}

pub fn is_freebuff_limited_tier_plan_only_model_id(id: &str) -> bool {
    limited_tier_plan_only_model_ids().contains(&id)
}

pub fn is_freebuff_limited_tier_withdrawn_model_id(id: &str) -> bool {
    limited_tier_withdrawn_model_ids().contains(&id)
}

pub fn is_freebuff_pro_only_catalog_model_id(id: &str) -> bool {
    pro_only_catalog_model_ids().contains(&id)
}

pub fn is_freebuff_us_or_paid_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| {
        [GPT_61_SOL_MODEL_ID, GEMINI_4_ARGON_MODEL_ID]
            .iter()
            .any(|model_id| freebuff_model_id_matches(Some(id), model_id))
    })
}

pub fn is_freebuff_pro_only_every_surface_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| {
        pro_only_catalog_model_ids()
            .iter()
            .any(|model_id| freebuff_model_id_matches(Some(id), model_id))
    })
}

pub fn is_freebuff_subscription_model_id_for_access_tier(model: Option<&str>) -> bool {
    model.is_some_and(|model| {
        plan_metered_catalog_model_ids().contains(&model)
            && !is_freebuff_limited_tier_withdrawn_model_id(model)
    })
}

pub fn freebuff_model_label(model: &str) -> String {
    supported_models()
        .into_iter()
        .find(|entry| entry.id == model)
        .map(|entry| entry.display_name)
        .unwrap_or_else(|| model.to_string())
}

pub fn get_freebuff_model(id: &str) -> FreebuffModelOption {
    let supported = supported_models();
    find_row(&supported, id)
        .cloned()
        .or_else(|| find_row(&supported, FALLBACK_FREEBUFF_MODEL_ID).cloned())
        .unwrap_or_else(|| panic!("fallback model row missing"))
}

pub fn freebuff_model_context_window(id: &str) -> u64 {
    context_windows()
        .into_iter()
        .find(|(model_id, _)| *model_id == id)
        .map(|(_, window)| window)
        .unwrap_or(FREEBUFF_DEFAULT_CONTEXT_WINDOW)
}

pub fn get_freebuff_model_efforts(id: Option<&str>) -> Option<Vec<String>> {
    let row = find_freebuff_model_option(id)?;
    row.efforts
        .filter(|efforts| !efforts.is_empty())
}

fn find_freebuff_model_option(id: Option<&str>) -> Option<FreebuffModelOption> {
    let id = id?;
    find_row(&supported_models(), id).cloned()
}

pub fn get_freebuff_model_default_effort(id: Option<&str>) -> Option<String> {
    let entry = find_freebuff_model_option(id)?;
    let efforts = entry.efforts.filter(|efforts| !efforts.is_empty())?;
    Some(
        entry
            .default_effort
            .unwrap_or_else(|| efforts[efforts.len() - 1].clone()),
    )
}

pub fn resolve_freebuff_reasoning_effort(
    model_id: Option<&str>,
    requested: Option<&str>,
) -> Option<String> {
    let efforts = get_freebuff_model_efforts(model_id)?;
    let fallback = get_freebuff_model_default_effort(model_id)?;
    if requested == Some("medium")
        && [
            DEEPSEEK_V4_FLASH_MODEL_ID,
            DEEPSEEK_V4_FLASH_FAST_MODEL_ID,
            DEEPSEEK_V4_PRO_MODEL_ID,
        ]
        .iter()
        .any(|id| freebuff_model_id_matches(model_id, id))
    {
        return Some("high".to_string());
    }
    Some(clamp_reasoning_effort(requested, &efforts, &fallback))
}

pub fn get_freebuff_model_reasoning_effort(id: Option<&str>) -> Option<String> {
    let id = id?;
    find_row(&supported_models(), id)
        .and_then(|entry| entry.reasoning_effort.clone())
}

pub fn get_freebuff_model_superseded_by(
    id: Option<&str>,
    selectable_model_ids: &[String],
) -> Option<FreebuffModelSupersededBy> {
    let id = id?;
    let superseded = find_row(&supported_models(), id)?.superseded_by.clone()?;
    selectable_model_ids
        .iter()
        .any(|selectable| selectable == &superseded.model_id)
        .then_some(superseded)
}

pub fn is_freebuff_model_available(id: &str) -> bool {
    let supported = supported_models();
    let Some(model) = find_row(&supported, id) else {
        return false;
    };
    model.availability == "always"
}

pub fn is_freebuff_session_model_available(id: &str) -> bool {
    let supported = supported_models();
    let model = find_row(&supported, id)
        .or_else(|| find_row(&supported, FALLBACK_FREEBUFF_MODEL_ID));
    model.is_some_and(|model| model.availability == "always")
}

pub fn resolve_freebuff_model(id: Option<&str>) -> String {
    if is_freebuff_model_id(id) {
        id.unwrap_or_default().to_string()
    } else {
        FALLBACK_FREEBUFF_MODEL_ID.to_string()
    }
}

pub fn resolve_supported_freebuff_model(id: Option<&str>) -> String {
    if is_supported_freebuff_model_id(id) {
        id.unwrap_or_default().to_string()
    } else {
        FALLBACK_FREEBUFF_MODEL_ID.to_string()
    }
}

pub fn is_freebuff_model_allowed_for_access_tier(
    model: Option<&str>,
    access_tier: Option<&str>,
    has_paid_subscription: bool,
) -> bool {
    let Some(model) = model else {
        return false;
    };
    if access_tier != Some("limited") {
        return is_freebuff_model_id(Some(model));
    }
    limited_model_ids().contains(&model)
        || (has_paid_subscription
            && is_freebuff_subscription_model_id_for_access_tier(Some(model))
            && is_freebuff_model_id(Some(model)))
}

pub fn is_freebuff_session_model_allowed_for_access_tier(
    model: Option<&str>,
    access_tier: Option<&str>,
    has_paid_subscription: bool,
) -> bool {
    let Some(model) = model else {
        return false;
    };
    if is_freebuff_paused_free_model_id(Some(model)) {
        return false;
    }
    if access_tier != Some("limited") {
        return is_supported_freebuff_model_id(Some(model));
    }
    limited_model_ids().contains(&model)
        || (has_paid_subscription && is_freebuff_subscription_model_id_for_access_tier(Some(model)))
}

pub fn get_freebuff_models_for_access_tier(
    access_tier: Option<&str>,
    has_paid_subscription: bool,
) -> Vec<FreebuffModelOption> {
    let _ = has_paid_subscription;
    let picker = picker_models();
    if access_tier != Some("limited") {
        return picker;
    }
    let limited: Vec<FreebuffModelOption> = limited_model_ids()
        .into_iter()
        .filter_map(|id| find_row(&supported_models(), id).cloned())
        .collect();
    let plan_models = picker.into_iter().filter(|model| {
        is_freebuff_subscription_model_id_for_access_tier(Some(&model.id))
            && !limited_model_ids().contains(&model.id.as_str())
    });
    limited.into_iter().chain(plan_models).collect()
}

pub fn get_recommended_freebuff_model_id(
    access_tier: Option<&str>,
    premium_exhausted: bool,
) -> String {
    if access_tier == Some("limited") {
        return LIMITED_FREEBUFF_HERO_MODEL_ID.to_string();
    }
    if premium_exhausted && is_freebuff_premium_model_id(Some(DEFAULT_FREEBUFF_MODEL_ID)) {
        return FALLBACK_FREEBUFF_MODEL_ID.to_string();
    }
    DEFAULT_FREEBUFF_MODEL_ID.to_string()
}

pub fn get_recommended_freebuff_web_model_id(
    access_tier: Option<&str>,
    premium_exhausted: bool,
) -> String {
    let _ = premium_exhausted;
    if access_tier == Some("limited") {
        return LIMITED_FREEBUFF_HERO_MODEL_ID.to_string();
    }
    GPT_5_6_LUNA_MODEL_ID.to_string()
}

pub fn resolve_freebuff_model_for_access_tier(
    id: Option<&str>,
    access_tier: Option<&str>,
    has_paid_subscription: bool,
) -> String {
    if is_freebuff_limited_offer_model_id(id) {
        return FABLE_5_1_MODEL_ID.to_string();
    }
    if access_tier == Some("limited") {
        return if is_freebuff_model_allowed_for_access_tier(id, access_tier, has_paid_subscription) {
            id.unwrap_or_default().to_string()
        } else {
            LIMITED_FREEBUFF_MODEL_ID.to_string()
        };
    }
    resolve_freebuff_model(id)
}

pub fn resolve_freebuff_session_model_for_access_tier(
    id: Option<&str>,
    access_tier: Option<&str>,
    has_paid_subscription: bool,
) -> String {
    if access_tier == Some("limited") {
        return if is_freebuff_session_model_allowed_for_access_tier(
            id,
            access_tier,
            has_paid_subscription,
        ) {
            id.unwrap_or_default().to_string()
        } else {
            LIMITED_FREEBUFF_MODEL_ID.to_string()
        };
    }
    if is_supported_freebuff_model_id(id) {
        return id.unwrap_or_default().to_string();
    }
    resolve_freebuff_model(id)
}

pub fn resolve_available_freebuff_model(id: Option<&str>) -> String {
    let resolved = resolve_freebuff_model(id);
    if is_freebuff_model_available(&resolved) {
        return resolved;
    }
    let supported = supported_models();
    let declared = find_row(&supported, &resolved).and_then(|model| model.unavailable_fallback.clone());
    if let Some(declared) = declared
        && is_freebuff_model_id(Some(&declared))
        && is_freebuff_model_available(&declared)
    {
        return declared;
    }
    FALLBACK_FREEBUFF_MODEL_ID.to_string()
}

pub const FREEBUFF_PLAN_REQUIRED_LABEL: &str = "Paid plan";
pub const FREEBUFF_PLAN_REQUIRED_LINE: &str = "Included with a paid plan.";

pub fn is_freebuff_subscription_pro_model_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| {
        pro_only_catalog_model_ids()
            .iter()
            .any(|model_id| freebuff_model_id_matches(Some(id), model_id))
    })
}

pub fn freebuff_plan_required(
    model_id: &str,
    has_paid_subscription: bool,
    access_tier: Option<&str>,
) -> bool {
    if has_paid_subscription {
        return false;
    }
    if access_tier == Some("limited") && is_freebuff_limited_tier_plan_only_model_id(model_id) {
        return true;
    }
    is_freebuff_subscription_pro_model_id(Some(model_id))
}

pub fn freebuff_withdrawn_model_message(id: &str) -> String {
    let supported = supported_models();
    let name = find_row(&supported, id)
        .map(|model| model.display_name.clone())
        .unwrap_or_else(|| id.to_string());
    let replacement = find_row(&supported, DEFAULT_FREEBUFF_MODEL_ID)
        .map(|model| model.display_name.clone())
        .unwrap_or_else(|| DEFAULT_FREEBUFF_MODEL_ID.to_string());
    format!("{name} is no longer available in Freebuff. We recommend using {replacement} instead.")
}

pub fn freebuff_withdrawn_model_availability_label() -> &'static str {
    "no longer available in Freebuff"
}

pub fn freebuff_retired_model_message(id: &str) -> String {
    let name = supported_models()
        .into_iter()
        .find(|model| freebuff_model_id_matches(Some(id), &model.id))
        .map(|model| model.display_name)
        .unwrap_or_else(|| id.to_string());
    format!(
        "{name} is no longer available in Freebuff. Update to the latest version to keep coding: run `npm install -g freebuff@latest` for the CLI, or restart Freebuff Desktop to update it."
    )
}

pub fn freebuff_retired_model_availability_label() -> &'static str {
    "retired — update Freebuff to the latest version and pick another model to keep going"
}


/// The compiled half of the model directory: works with no server catalog.
#[derive(Debug, Clone)]
pub struct CompiledModelDirectory {
    now: f64,
}

impl CompiledModelDirectory {
    pub fn new(now: f64) -> Self {
        Self { now }
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn rows(&self) -> Vec<FreebuffModelOption> {
        freebuff_models()
    }

    pub fn recommended_key(&self) -> &'static str {
        DEFAULT_FREEBUFF_MODEL_ID
    }

    pub fn fallback_key(&self) -> &'static str {
        FALLBACK_FREEBUFF_MODEL_ID
    }

    pub fn row(&self, id: Option<&str>) -> Option<FreebuffModelOption> {
        let row = get_freebuff_model(id.unwrap_or(FALLBACK_FREEBUFF_MODEL_ID));
        self.is_known(id).then_some(row)
    }

    pub fn is_known(&self, id: Option<&str>) -> bool {
        is_supported_freebuff_model_id(id)
    }

    pub fn is_picker_model(&self, id: Option<&str>) -> bool {
        is_freebuff_model_id(id)
    }

    pub fn efforts(&self, id: Option<&str>) -> Option<Vec<String>> {
        get_freebuff_model_efforts(id)
    }

    pub fn default_effort(&self, id: Option<&str>) -> Option<String> {
        get_freebuff_model_default_effort(id)
    }

    pub fn is_available(&self, id: &str) -> bool {
        is_freebuff_session_model_available(id)
    }

    pub fn is_premium(&self, id: Option<&str>) -> bool {
        is_freebuff_premium_model_id(id)
    }

    pub fn is_limited_offer(&self, id: Option<&str>) -> bool {
        is_freebuff_limited_offer_model_id(id)
    }

    pub fn plan_required(
        &self,
        id: &str,
        has_paid_subscription: bool,
        access_tier: Option<&str>,
    ) -> bool {
        freebuff_plan_required(id, has_paid_subscription, access_tier)
    }

    pub fn context_window(&self, id: Option<&str>) -> u64 {
        id.map(freebuff_model_context_window)
            .unwrap_or(FREEBUFF_DEFAULT_CONTEXT_WINDOW)
    }

    pub fn resolve_selection(&self, id: Option<&str>) -> String {
        resolve_supported_freebuff_model(id)
    }

    pub fn resolve_for_access_tier(
        &self,
        id: Option<&str>,
        access_tier: Option<&str>,
        has_paid_subscription: bool,
    ) -> String {
        resolve_freebuff_model_for_access_tier(id, access_tier, has_paid_subscription)
    }

    pub fn withdrawn_message(&self, id: &str) -> String {
        freebuff_withdrawn_model_message(id)
    }

    pub fn plans_url(&self) -> Option<&'static str> {
        None
    }

    pub fn handle_for(&self, key: &str) -> Option<String> {
        self.is_known(Some(key)).then(|| key.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_rows_are_twenty_one_and_ordered() {
        let rows = supported_freebuff_models();
        assert_eq!(rows.len(), 21);
        assert_eq!(rows[0].id, OX_ALPHA_MODEL_ID);
        assert_eq!(rows[1].id, SPACE_BUNNY_ALPHA_MODEL_ID);
        assert_eq!(rows[20].id, FABLE_5_1_MODEL_ID);
    }

    #[test]
    fn picker_order_and_fallback() {
        let rows = freebuff_models();
        assert_eq!(rows.len(), 13);
        assert_eq!(rows[0].id, DEEPSEEK_V4_FLASH_MODEL_ID);
        assert_eq!(rows[12].id, GPT_61_SOL_MODEL_ID);
        assert_eq!(resolve_freebuff_model(None), DEEPSEEK_V4_FLASH_MODEL_ID);
        assert_eq!(
            resolve_freebuff_model(Some(OX_ALPHA_MODEL_ID)),
            DEEPSEEK_V4_FLASH_MODEL_ID
        );
    }

    #[test]
    fn limited_tier_catalog_and_resolution() {
        let rows = get_freebuff_models_for_access_tier(Some("limited"), false);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                DEEPSEEK_V4_FLASH_MODEL_ID,
                MIMO_V25_MODEL_ID,
                GLM_V53_FLASH_MODEL_ID,
                SOLAR_MINI_4_MODEL_ID,
                SOLAR_PRO_4_MODEL_ID,
                GPT_6_LUNA_MODEL_ID,
                MIMO_V26_PRO_MODEL_ID,
                GEMINI_38_FLASH_MODEL_ID,
                MUSE_SPARK_13_MODEL_ID,
                GEMINI_4_ARGON_MODEL_ID,
            ]
        );
        assert_eq!(
            resolve_freebuff_model_for_access_tier(Some(FABLE_5_1_MODEL_ID), Some("limited"), false),
            FABLE_5_1_MODEL_ID
        );
        assert_eq!(
            resolve_freebuff_model_for_access_tier(Some(GPT_6_LUNA_MODEL_ID), Some("limited"), false),
            DEEPSEEK_V4_FLASH_MODEL_ID
        );
        assert_eq!(
            resolve_freebuff_model_for_access_tier(Some(GPT_6_LUNA_MODEL_ID), Some("limited"), true),
            GPT_6_LUNA_MODEL_ID
        );
        assert_eq!(
            resolve_freebuff_model_for_access_tier(Some(GPT_61_SOL_MODEL_ID), Some("limited"), true),
            DEEPSEEK_V4_FLASH_MODEL_ID
        );
    }

    #[test]
    fn paused_models_never_admit() {
        assert!(!is_freebuff_session_model_allowed_for_access_tier(
            Some(DEEPSEEK_V4_PRO_MODEL_ID),
            None,
            false
        ));
        assert!(is_supported_freebuff_model_id(Some(DEEPSEEK_V4_PRO_MODEL_ID)));
        assert!(is_freebuff_paused_free_model_id(Some(
            "stealth/ox-alpha-20260101"
        )));
    }

    #[test]
    fn efforts_and_supersedes() {
        assert_eq!(
            get_freebuff_model_efforts(Some(DEEPSEEK_V4_FLASH_MODEL_ID)).unwrap(),
            vec!["minimal", "low", "high", "max"]
        );
        assert_eq!(
            resolve_freebuff_reasoning_effort(Some(DEEPSEEK_V4_FLASH_MODEL_ID), Some("medium")),
            Some("high".to_string())
        );
        assert_eq!(
            resolve_freebuff_reasoning_effort(Some(GPT_6_LUNA_MODEL_ID), Some("max")),
            Some("xhigh".to_string())
        );
        assert!(get_freebuff_model_superseded_by(
            Some(MUSE_SPARK_12_MODEL_ID),
            &[MUSE_SPARK_13_MODEL_ID.to_string()]
        )
        .is_some());
        assert!(get_freebuff_model_superseded_by(Some(MUSE_SPARK_12_MODEL_ID), &[]).is_none());
    }

    #[test]
    fn context_windows_and_labels() {
        assert_eq!(
            freebuff_model_context_window(DEEPSEEK_V4_FLASH_MODEL_ID),
            1_048_576
        );
        assert_eq!(freebuff_model_context_window("unknown"), 131_072);
        assert_eq!(
            freebuff_withdrawn_model_message(DEEPSEEK_V4_PRO_MODEL_ID),
            "DeepSeek V4 Pro is no longer available in Freebuff. We recommend using DeepSeek V4.1 Flash 12/14 instead."
        );
        assert!(freebuff_model_id_matches(
            Some("google/gemini-3.1-pro-preview-20260219"),
            GEMINI_PRO_MODEL_ID
        ));
        assert!(!freebuff_model_id_matches(
            Some("mimo-v2.5-pro"),
            "mimo-v2.5"
        ));
    }
}
