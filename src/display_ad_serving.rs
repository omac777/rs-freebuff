//! The serving gate for display-ad placements.
//! Ported from `common/src/ads/display-ads/serving.ts`.

use std::collections::HashSet;

pub const DISPLAY_AD_SERVED_PLACEMENT_IDS: &[&str] = &[
    "CLI-Splash",
    "Desktop-Home-Takeover",
    "Desktop-Home-Takeover:web",
    "Desktop-Top-Banner",
    "Desktop-Top-Banner:web",
    "Desktop-MCP-Featured",
    "Desktop-MCP-Featured:web",
    "CLI-Statusline",
    "CLI-Deals",
];

pub fn is_display_ad_placement_id(id: &str) -> bool {
    DISPLAY_AD_SERVED_PLACEMENT_IDS.contains(&id)
}

/// Whether a display-ad placement may serve. Production callers pass an empty
/// set.
pub fn is_display_ad_serving_live(id: &str, live: &HashSet<String>) -> bool {
    is_display_ad_placement_id(id) && live.contains(id)
}

/// A display-ad placement that is registered but not yet live.
pub fn is_dark_display_ad_placement(id: &str, live: &HashSet<String>) -> bool {
    is_display_ad_placement_id(id) && !live.contains(id)
}

/// Split a resolved placement list into what may be served and the dark
/// display-ad ids withheld from it. Order is preserved.
pub fn withhold_dark_display_placements(
    placement_ids: &[String],
    live: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let withheld: Vec<String> = placement_ids
        .iter()
        .filter(|id| is_dark_display_ad_placement(id, live))
        .cloned()
        .collect();
    if withheld.is_empty() {
        return (placement_ids.to_vec(), withheld);
    }
    let kept = placement_ids
        .iter()
        .filter(|id| !withheld.contains(id))
        .cloned()
        .collect();
    (kept, withheld)
}

/// The live display-ad ids a policy response announces for one surface.
pub fn live_display_placement_ids(surface: &str, live: &HashSet<String>) -> Vec<String> {
    let web = surface == "web";
    DISPLAY_AD_SERVED_PLACEMENT_IDS
        .iter()
        .filter(|id| live.contains(**id) && id.ends_with(":web") == web)
        .map(|id| (*id).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_placements_are_withheld_and_preserve_order() {
        let live = HashSet::new();
        let input = vec![
            "Above-Input-Desktop".to_string(),
            "Desktop-Top-Banner".to_string(),
            "CLI-Splash".to_string(),
        ];
        let (kept, withheld) = withhold_dark_display_placements(&input, &live);
        assert_eq!(kept, vec!["Above-Input-Desktop".to_string()]);
        assert_eq!(
            withheld,
            vec!["Desktop-Top-Banner".to_string(), "CLI-Splash".to_string()]
        );
        assert!(is_dark_display_ad_placement("Desktop-Top-Banner", &live));
        assert!(!is_dark_display_ad_placement("Above-Input-Desktop", &live));
        assert!(live_display_placement_ids("web", &live).is_empty());

        let mut with_live = HashSet::new();
        with_live.insert("Desktop-Top-Banner:web".to_string());
        assert_eq!(
            live_display_placement_ids("web", &with_live),
            vec!["Desktop-Top-Banner:web".to_string()]
        );
        assert!(live_display_placement_ids("app", &with_live).is_empty());
    }
}
