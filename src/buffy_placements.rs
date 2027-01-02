//! Buffy's inline ad placement ids and campaign helpers.
//! Ported from `common/src/ads/buffy-placements.ts`.

use crate::retired_placements::is_retired_ad_placement;

pub const BUFFY_PLACEMENT_SOURCES: &[(&str, &str)] = &[
    ("Inline-After-Buffy-Web", "Inline-After-Agent-Web"),
    ("Inline-After-Buffy-iOS", "Inline-After-Agent-iOS"),
    ("Inline-After-Buffy-Android", "Inline-After-Agent-Android"),
];

/// The most of an ad's words Buffy's bubble shows whole.
pub const BUFFY_AD_TEXT_MAX_LENGTH: usize = 200;

pub const BUFFY_WEB_PLACEMENT_ID: &str = "Inline-After-Buffy-Web";

pub fn is_buffy_placement(id: Option<&str>) -> bool {
    match id {
        Some(id) if !id.is_empty() => BUFFY_PLACEMENT_SOURCES
            .iter()
            .any(|(placement, _)| *placement == id),
        _ => false,
    }
}

/// A Buffy campaign: one that runs on Buffy's ids and nowhere else.
pub fn is_buffy_campaign(placement_ids: &[String]) -> bool {
    let live: Vec<&String> = placement_ids
        .iter()
        .filter(|id| !is_retired_ad_placement(Some(id.as_str())))
        .collect();
    !live.is_empty()
        && live
            .iter()
            .all(|id| is_buffy_placement(Some(id.as_str())))
}

/// The Chat/Code slot a Buffy id inherits its campaigns from.
pub fn buffy_placement_source(id: &str) -> Option<&'static str> {
    BUFFY_PLACEMENT_SOURCES
        .iter()
        .find(|(placement, _)| *placement == id)
        .map(|(_, source)| *source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffy_ids_inherit_and_classify() {
        assert!(is_buffy_placement(Some("Inline-After-Buffy-Web")));
        assert!(!is_buffy_placement(Some("")));
        assert!(!is_buffy_placement(None));
        assert_eq!(
            buffy_placement_source("Inline-After-Buffy-Web"),
            Some("Inline-After-Agent-Web")
        );
        assert!(is_buffy_campaign(&["Inline-After-Buffy-Web".to_string()]));
        assert!(is_buffy_campaign(&[
            "Inline-After-Buffy-Web".to_string(),
            "Desktop-Showcase".to_string(),
        ]));
        assert!(!is_buffy_campaign(&[
            "Inline-After-Buffy-Web".to_string(),
            "Above-Input-Desktop".to_string(),
        ]));
        assert!(!is_buffy_campaign(&[]));
    }
}
