//! Desktop's full-bleed image billboard placements.
//! Ported from `common/src/ads/billboard.ts`.

use std::collections::BTreeMap;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::web_desktop_placements::desktop_placement_source;

pub const BILLBOARD_SIDEBAR_PLACEMENT_ID: &str = "Desktop-Billboard-Sidebar";
pub const BILLBOARD_PANEL_PLACEMENT_ID: &str = "Desktop-Billboard-Panel";

pub const BILLBOARD_SHAPES: &[&str] = &[
    "sidebar",
    "panel_tall",
    "panel_portrait",
    "panel_square",
    "panel_landscape",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardShapeSpec {
    pub ratio: f64,
    pub min_width: u32,
    pub min_height: u32,
    pub label: &'static str,
}

pub fn billboard_shape_spec(shape: &str) -> Option<BillboardShapeSpec> {
    match shape {
        "sidebar" => Some(BillboardShapeSpec {
            ratio: 4.0 / 3.0,
            min_width: 640,
            min_height: 480,
            label: "Sidebar 4:3",
        }),
        "panel_tall" => Some(BillboardShapeSpec {
            ratio: 2.0 / 5.0,
            min_width: 640,
            min_height: 1600,
            label: "Panel tall 2:5",
        }),
        "panel_portrait" => Some(BillboardShapeSpec {
            ratio: 3.0 / 5.0,
            min_width: 960,
            min_height: 1600,
            label: "Panel portrait 3:5",
        }),
        "panel_square" => Some(BillboardShapeSpec {
            ratio: 1.0,
            min_width: 1200,
            min_height: 1200,
            label: "Panel square 1:1",
        }),
        "panel_landscape" => Some(BillboardShapeSpec {
            ratio: 16.0 / 9.0,
            min_width: 1920,
            min_height: 1080,
            label: "Panel landscape 16:9",
        }),
        _ => None,
    }
}

pub fn is_billboard_shape(value: &str) -> bool {
    BILLBOARD_SHAPES.contains(&value)
}

pub const BILLBOARD_RATIO_TOLERANCE: f64 = 0.02;
pub const BILLBOARD_DISMISS_LOCK_MS: i64 = 10_000;
pub const BILLBOARD_SIDEBAR_MAX_SHOW_MS: i64 = 3 * 60_000;

const HOUR_MS: i64 = 60 * 60_000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BillboardCapLimit {
    #[serde(rename = "maxImpressions")]
    pub max_impressions: u32,
    #[serde(rename = "windowMs")]
    pub window_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BillboardFrequencyCap {
    pub per: &'static str,
    pub limits: Vec<BillboardCapLimit>,
}

pub fn billboard_frequency_caps() -> Vec<(&'static str, BillboardFrequencyCap)> {
    vec![
        (
            BILLBOARD_SIDEBAR_PLACEMENT_ID,
            BillboardFrequencyCap {
                per: "campaign",
                limits: vec![
                    BillboardCapLimit {
                        max_impressions: 5,
                        window_ms: DAY_MS,
                    },
                    BillboardCapLimit {
                        max_impressions: 1,
                        window_ms: HOUR_MS,
                    },
                ],
            },
        ),
        (
            BILLBOARD_PANEL_PLACEMENT_ID,
            BillboardFrequencyCap {
                per: "campaign",
                limits: vec![BillboardCapLimit {
                    max_impressions: 1,
                    window_ms: DAY_MS,
                }],
            },
        ),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillboardAsset {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

pub type BillboardAssets = BTreeMap<String, BillboardAsset>;

/// The shapes that can fill a placement; any one of them suffices.
pub fn billboard_shapes_for_placement(placement_id: &str) -> Vec<&'static str> {
    let source = desktop_placement_source(placement_id);
    if source == BILLBOARD_SIDEBAR_PLACEMENT_ID {
        return vec!["sidebar"];
    }
    if source == BILLBOARD_PANEL_PLACEMENT_ID {
        return vec![
            "panel_tall",
            "panel_portrait",
            "panel_square",
            "panel_landscape",
        ];
    }
    Vec::new()
}

pub fn is_billboard_asset(value: &Value) -> bool {
    let Some(asset) = value.as_object() else {
        return false;
    };
    let url_ok = asset
        .get("url")
        .and_then(Value::as_str)
        .map(|url| {
            Regex::new(r"^https?://")
                .map(|pattern| pattern.is_match(url))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let width_ok = asset
        .get("width")
        .and_then(Value::as_f64)
        .map(|width| width > 0.0)
        .unwrap_or(false);
    let height_ok = asset
        .get("height")
        .and_then(Value::as_f64)
        .map(|height| height > 0.0)
        .unwrap_or(false);
    url_ok && width_ok && height_ok
}

fn parse_asset(value: &Value) -> Option<BillboardAsset> {
    if !is_billboard_asset(value) {
        return None;
    }
    let object = value.as_object()?;
    Some(BillboardAsset {
        url: object.get("url")?.as_str()?.to_string(),
        width: object.get("width")?.as_f64()? as u32,
        height: object.get("height")?.as_f64()? as u32,
    })
}

/// Keep only well-formed assets for known shapes; untrusted wire input.
pub fn parse_billboard_assets(value: &Value) -> Option<BillboardAssets> {
    let object = value.as_object()?;
    let mut parsed = BillboardAssets::new();
    for shape in BILLBOARD_SHAPES {
        if let Some(asset) = object.get(*shape).and_then(parse_asset) {
            parsed.insert((*shape).to_string(), asset);
        }
    }
    if parsed.is_empty() { None } else { Some(parsed) }
}

pub fn billboard_assets_fill_placement(
    placement_id: &str,
    assets: Option<&BillboardAssets>,
) -> bool {
    let Some(assets) = assets else {
        return false;
    };
    billboard_shapes_for_placement(placement_id)
        .iter()
        .any(|shape| assets.contains_key(*shape))
}

fn log(value: f64) -> f64 {
    value.ln()
}

/// The panel artwork to draw in a box of `box_ratio`.
pub fn choose_billboard_panel_shape(
    box_ratio: f64,
    assets: &BillboardAssets,
) -> Option<&'static str> {
    let preferred = if box_ratio < 0.5 {
        "panel_tall"
    } else if box_ratio < 0.78 {
        "panel_portrait"
    } else if box_ratio < 1.25 {
        "panel_square"
    } else {
        "panel_landscape"
    };
    if assets.contains_key(preferred) {
        return Some(preferred);
    }
    let available: Vec<&'static str> = billboard_shapes_for_placement(
        BILLBOARD_PANEL_PLACEMENT_ID,
    )
    .into_iter()
    .filter(|shape| assets.contains_key(*shape))
    .collect();
    let first = *available.first()?;
    let distance = |shape: &str| -> f64 {
        let ratio = billboard_shape_spec(shape)
            .map(|spec| spec.ratio)
            .unwrap_or(1.0);
        (log(ratio) - log(box_ratio.max(0.01))).abs()
    };
    Some(
        available
            .into_iter()
            .fold(first, |best, shape| {
                if distance(shape) < distance(best) {
                    shape
                } else {
                    best
                }
            }),
    )
}

/// Whether stored pixel dimensions are a valid file for `shape`.
pub fn billboard_dimensions_error(
    shape: &str,
    width: u32,
    height: u32,
) -> Option<String> {
    let spec = billboard_shape_spec(shape)?;
    if width < spec.min_width || height < spec.min_height {
        return Some(format!(
            "{} artwork must be at least {}x{}.",
            spec.label, spec.min_width, spec.min_height
        ));
    }
    if ((width as f64 / height as f64 - spec.ratio) / spec.ratio).abs()
        > BILLBOARD_RATIO_TOLERANCE
    {
        return Some(format!("{} artwork must match its aspect ratio.", spec.label));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shapes_and_assets() {
        assert!(is_billboard_shape("panel_tall"));
        assert!(!is_billboard_shape("other"));
        assert_eq!(
            billboard_shapes_for_placement("Desktop-Billboard-Sidebar:web"),
            vec!["sidebar"]
        );
        assert_eq!(
            billboard_shapes_for_placement("Desktop-Billboard-Panel"),
            vec!["panel_tall", "panel_portrait", "panel_square", "panel_landscape"]
        );
        let raw = json!({
            "sidebar": { "url": "https://cdn/a.png", "width": 640, "height": 480 },
            "bad": { "url": "ftp://x", "width": 1, "height": 1 }
        });
        let assets = parse_billboard_assets(&raw).expect("assets");
        assert_eq!(assets.len(), 1);
        assert!(billboard_assets_fill_placement(
            "Desktop-Billboard-Sidebar",
            Some(&assets)
        ));
        assert!(!billboard_assets_fill_placement(
            "Desktop-Billboard-Panel",
            Some(&assets)
        ));
        assert!(parse_billboard_assets(&json!({})).is_none());
    }

    #[test]
    fn panel_selection_and_dimension_errors() {
        let mut assets = BillboardAssets::new();
        assets.insert(
            "panel_portrait".to_string(),
            BillboardAsset {
                url: "https://cdn/p.png".to_string(),
                width: 960,
                height: 1600,
            },
        );
        assert_eq!(choose_billboard_panel_shape(0.6, &assets), Some("panel_portrait"));
        assert_eq!(choose_billboard_panel_shape(2.0, &assets), Some("panel_portrait"));
        assert_eq!(
            choose_billboard_panel_shape(0.6, &BillboardAssets::new()),
            None
        );
        assert_eq!(billboard_dimensions_error("sidebar", 640, 480), None);
        assert_eq!(
            billboard_dimensions_error("sidebar", 320, 240).as_deref(),
            Some("Sidebar 4:3 artwork must be at least 640x480.")
        );
        assert_eq!(
            billboard_dimensions_error("sidebar", 640, 200).as_deref(),
            Some("Sidebar 4:3 artwork must match its aspect ratio.")
        );
        assert!(billboard_dimensions_error("nope", 1, 1).is_none());
    }
}
