//! Display-ad placement flags, local hide state, and sponsor colours.
//! Ported from `common/src/ads/display-ads/placements.ts`,
//! `cli/src/ads/display-ads.ts` and `cli/src/ads/display-ads-store.ts`.

use std::collections::BTreeSet;
use std::process::Command;

use regex::Regex;
use serde_json::Value;
use time::OffsetDateTime;

pub const DISPLAY_AD_PLACEMENTS: &[&str] = &[
    "cliSplash",
    "homeTakeover",
    "topBanner",
    "mcpFeatured",
    "cliStatusline",
];

pub fn display_ad_placement_id(slot: &str, surface: &str) -> Option<&'static str> {
    match (slot, surface) {
        ("cliSplash", "cli") => Some("CLI-Splash"),
        ("homeTakeover", "desktop") => Some("Desktop-Home-Takeover"),
        ("homeTakeover", "web") => Some("Desktop-Home-Takeover:web"),
        ("topBanner", "desktop") => Some("Desktop-Top-Banner"),
        ("topBanner", "web") => Some("Desktop-Top-Banner:web"),
        ("mcpFeatured", "desktop") => Some("Desktop-MCP-Featured"),
        ("mcpFeatured", "web") => Some("Desktop-MCP-Featured:web"),
        ("cliStatusline", "cli") => Some("CLI-Statusline"),
        ("deals", "cli") => Some("CLI-Deals"),
        _ => None,
    }
}

pub fn is_display_ad_placement(value: &str) -> bool {
    DISPLAY_AD_PLACEMENTS.contains(&value)
}

pub fn parse_display_ad_override(raw: Option<&Value>) -> BTreeSet<&'static str> {
    let mut set = BTreeSet::new();
    let Some(raw) = raw else {
        return set;
    };
    let parts: Vec<String> = match raw {
        Value::String(text) => text.split(',').map(|p| p.trim().to_string()).collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|p| p.trim().to_string())
            .collect(),
        _ => return set,
    };
    if parts.iter().any(|p| p == "all") {
        return DISPLAY_AD_PLACEMENTS.iter().copied().collect();
    }
    for part in parts {
        if let Some(found) = DISPLAY_AD_PLACEMENTS.iter().find(|p| **p == part) {
            set.insert(*found);
        }
    }
    set
}

pub fn display_ad_enabled(placement: &str, raw_override: Option<&Value>) -> bool {
    // Every placement's checked-in default is off.
    is_display_ad_placement(placement) && parse_display_ad_override(raw_override).contains(placement)
}

pub fn local_day_from_parts(year: i32, month: u8, day: u8) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn local_day() -> String {
    if let Ok(output) = Command::new("date").arg("+%Y-%m-%d").output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    let now = OffsetDateTime::now_utc();
    local_day_from_parts(now.year(), u8::from(now.month()), now.day())
}

pub fn is_splash_hidden_today(saved_day: Option<&str>, today: &str) -> bool {
    saved_day == Some(today)
}

const CUBE_LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];

fn nearest_level(c: i32) -> usize {
    let mut best = 0;
    for (i, level) in CUBE_LEVELS.iter().enumerate() {
        if (level - c).abs() < (CUBE_LEVELS[best] - c).abs() {
            best = i;
        }
    }
    best
}

pub fn nearest_xterm256(hex: &str) -> Option<u8> {
    let pattern = Regex::new(r"^#[0-9a-fA-F]{6}$").ok()?;
    if !pattern.is_match(hex) {
        return None;
    }
    let parse = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(i32::from);
    let (r, g, b) = (parse(1)?, parse(3)?, parse(5)?);
    let index = 16 + 36 * nearest_level(r) + 6 * nearest_level(g) + nearest_level(b);
    Some(index as u8)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSponsorColors {
    pub truecolor: bool,
    pub fill: String,
    pub ink: String,
    pub tint: String,
    pub tint_text: String,
    pub tint_muted: String,
    pub border: String,
}

#[allow(clippy::too_many_arguments)]
pub fn cli_sponsor_colors(
    fill: &str,
    ink_if_light: &str,
    ink_if_dark: &str,
    fill_is_light: bool,
    surface: &str,
    foreground: &str,
    muted: &str,
    truecolor: bool,
) -> CliSponsorColors {
    if !truecolor {
        return CliSponsorColors {
            truecolor,
            fill: nearest_xterm256(fill)
                .map(|index| format!("indexed:{index}"))
                .unwrap_or_else(|| fill.to_string()),
            ink: if fill_is_light { "indexed:16" } else { "indexed:231" }.to_string(),
            tint: surface.to_string(),
            tint_text: foreground.to_string(),
            tint_muted: muted.to_string(),
            border: fill.to_string(),
        };
    }
    let _ = (ink_if_light, ink_if_dark);
    CliSponsorColors {
        truecolor,
        fill: fill.to_string(),
        ink: if fill_is_light { ink_if_light.to_string() } else { ink_if_dark.to_string() },
        tint: surface.to_string(),
        tint_text: foreground.to_string(),
        tint_muted: muted.to_string(),
        border: fill.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_parse_all_and_names() {
        let all = parse_display_ad_override(Some(&Value::String("all".to_string())));
        assert_eq!(all.len(), DISPLAY_AD_PLACEMENTS.len());
        let one = parse_display_ad_override(Some(&Value::String("cliSplash, nope".to_string())));
        assert!(one.contains("cliSplash"));
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn nearest_xterm256_matches_cube() {
        assert_eq!(nearest_xterm256("#000000"), Some(16));
        assert_eq!(nearest_xterm256("#ffffff"), Some(231));
    }
}
