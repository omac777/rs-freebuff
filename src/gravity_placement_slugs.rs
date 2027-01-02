//! Gravity placement slugs and request limits.
//! Ported from `common/src/ads/gravity-placement-slugs.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::buffy_placements::BUFFY_WEB_PLACEMENT_ID;
use crate::gravity_sidebar::{
    gravity_sidebar_placement_id, internal_gravity_sidebar_placement_id,
};
use crate::placement_aliases::{canonical_placement_id, legacy_placement_id};
use crate::web_desktop_placements::desktop_placement_source;

/// Which renamed placements Gravity knows by their new slug (all false today).
pub fn gravity_slug_flipped(_canonical: &str) -> bool {
    false
}

fn is_flipped(canonical: &str, flipped: &HashSet<String>) -> bool {
    flipped.contains(canonical)
}

/// The `placement_id` Gravity is sent for one of our ids (legacy or canonical).
pub fn to_gravity_slug(id: &str, flipped: &HashSet<String>) -> String {
    let canonical = canonical_placement_id(id);
    let Some(legacy) = legacy_placement_id(&canonical) else {
        return gravity_sidebar_placement_id(id);
    };
    if is_flipped(&canonical, flipped) {
        canonical
    } else {
        legacy
    }
}

/// Our canonical id for a `placement_id` Gravity returned, whichever slug it
/// used.
pub fn from_gravity_slug(slug: &str) -> String {
    canonical_placement_id(&internal_gravity_sidebar_placement_id(slug))
}

const HOSTED_DESKTOP_GRAVITY_SOURCES: &[&str] = &[
    "Inline-After-Agent-Desktop",
    "Above-Input-Desktop",
    "Inline-Link-After-Agent-Desktop",
    "Desktop-Billboard-Sidebar",
];

const HOSTED_DESKTOP_GRAVITY_SLUGS: &[(&str, &str)] =
    &[(BUFFY_WEB_PLACEMENT_ID, "Inline-After-Buffy-Desktop")];

/// The placement whose slug Gravity is sent for this id from this client.
pub fn gravity_placement_for_client(id: &str, client: &str) -> String {
    if client != "hosted_desktop" {
        return id.to_string();
    }
    if let Some((_, slug)) = HOSTED_DESKTOP_GRAVITY_SLUGS
        .iter()
        .find(|(placement, _)| *placement == id)
    {
        return (*slug).to_string();
    }
    let source = canonical_placement_id(&desktop_placement_source(id));
    if HOSTED_DESKTOP_GRAVITY_SOURCES.contains(&source.as_str()) {
        source
    } else {
        id.to_string()
    }
}

/// Gravity's per-slot body cap overrides the dashboard.
pub fn gravity_body_limit(id: &str) -> Option<u32> {
    let canonical = canonical_placement_id(id);
    match canonical.as_str() {
        "Above-Input-CLI"
        | "Inline-Link-After-Agent-Desktop"
        | "Inline-Link-After-Agent-Web"
        | "Inline-Link-After-Agent-iOS"
        | "Inline-Link-After-Agent-Android" => Some(50),
        "Above-Input-Desktop"
        | "Above-Input-Web"
        | "Above-Input-Mobile"
        | "Chat-Assistant-Above-Input-SR"
        | "Inline-After-Agent-Desktop"
        | "Inline-After-Agent-Web"
        | "Inline-After-Agent-CLI"
        | "Inline-After-Agent-iOS"
        | "Inline-After-Agent-Android"
        | "iOS-Chat-After-Assistant-Message"
        | "Android-Chat-After-Assistant-Message"
        | "Legacy-Inline-After-User-Web"
        | "Legacy-Inline-After-Agent-Web"
        | BUFFY_WEB_PLACEMENT_ID
        | "Inline-After-Buffy-Desktop"
        | "Inline-After-Buffy-iOS"
        | "Inline-After-Buffy-Android" => Some(60),
        _ => {
            static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"^CLI-Chat-Inline-[1-8]$").expect("numbered CLI pattern")
            });
            if NUMBERED.is_match(&canonical) {
                Some(60)
            } else {
                None
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GravityRequestPlacement {
    pub placement_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_ad_text_chars: Option<u32>,
}

/// Build the provider fields together so both ad routes send identical limits.
pub fn gravity_request_placement(
    id: &str,
    client: &str,
) -> GravityRequestPlacement {
    let source = gravity_placement_for_client(id, client);
    let placement_id = to_gravity_slug(&source, &HashSet::new());
    let max_ad_text_chars = gravity_body_limit(&source);
    GravityRequestPlacement {
        placement_id,
        max_ad_text_chars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_round_trip_and_flip() {
        assert_eq!(
            to_gravity_slug("Above-Input-Desktop", &HashSet::new()),
            "Desktop-Below-Chat"
        );
        assert_eq!(
            to_gravity_slug("Desktop-Below-Chat", &HashSet::new()),
            "Desktop-Below-Chat"
        );
        let mut flipped = HashSet::new();
        flipped.insert("Above-Input-Desktop".to_string());
        assert_eq!(
            to_gravity_slug("Above-Input-Desktop", &flipped),
            "Above-Input-Desktop"
        );
        assert_eq!(
            from_gravity_slug("Sidebar-Web"),
            "Desktop-Billboard-Sidebar:web"
        );
        assert_eq!(from_gravity_slug("Desktop-Below-Chat"), "Above-Input-Desktop");
        assert!(!gravity_slug_flipped("Above-Input-Desktop"));
    }

    #[test]
    fn hosted_desktop_uses_desktop_slugs() {
        assert_eq!(
            gravity_placement_for_client("Inline-After-Agent-Web", "hosted_desktop"),
            "Inline-After-Agent-Desktop"
        );
        assert_eq!(
            gravity_placement_for_client("Inline-After-Buffy-Web", "hosted_desktop"),
            "Inline-After-Buffy-Desktop"
        );
        assert_eq!(
            gravity_placement_for_client("Inline-After-Agent-Web", "browser"),
            "Inline-After-Agent-Web"
        );
        assert_eq!(gravity_body_limit("Above-Input-CLI"), Some(50));
        assert_eq!(gravity_body_limit("Inline-After-Agent-Desktop"), Some(60));
        assert_eq!(gravity_body_limit("CLI-Chat-Inline-8"), Some(60));
        assert_eq!(gravity_body_limit("CLI-Chat-Inline-9"), None);
        assert_eq!(gravity_body_limit("Desktop-Top-Banner"), None);
        let request = gravity_request_placement("Above-Input-Desktop", "browser");
        assert_eq!(request.placement_id, "Desktop-Below-Chat");
        assert_eq!(request.max_ad_text_chars, Some(60));
        let value = serde_json::to_value(&request).expect("serializes");
        assert_eq!(value["max_ad_text_chars"], 60);
        let no_cap = gravity_request_placement("Desktop-Top-Banner", "browser");
        let value = serde_json::to_value(&no_cap).expect("serializes");
        assert!(value.get("max_ad_text_chars").is_none());
    }
}
