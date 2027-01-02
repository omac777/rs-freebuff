//! Placement ids no client is served any more.
//! Ported from `common/src/ads/retired-placements.ts`.

use crate::placement_aliases::canonical_placement_id;

/// The sponsor breaks removed on 2026-11-12.
pub const RETIRED_SPONSOR_BREAK_PLACEMENT_IDS: &[&str] = &[
    "Desktop-Spotlight",
    "Desktop-Spotlight:web",
    "Desktop-Intermission",
    "Desktop-Intermission:web",
];

/// Formats retired on 2026-12-10.
pub const RETIRED_DISPLAY_PLACEMENT_IDS: &[&str] = &[
    "Desktop-Billboard-Sidebar",
    "Desktop-Billboard-Sidebar:web",
    "Desktop-Billboard-Panel",
    "Desktop-Billboard-Panel:web",
    "Desktop-Showcase",
    "Desktop-Showcase:web",
];

pub fn is_retired_sponsor_break_placement(id: Option<&str>) -> bool {
    let Some(id) = id else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    let canonical = canonical_placement_id(id);
    RETIRED_SPONSOR_BREAK_PLACEMENT_IDS
        .iter()
        .any(|each| *each == canonical)
}

pub fn is_retired_ad_placement(id: Option<&str>) -> bool {
    let Some(id) = id else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    let canonical = canonical_placement_id(id);
    RETIRED_SPONSOR_BREAK_PLACEMENT_IDS
        .iter()
        .chain(RETIRED_DISPLAY_PLACEMENT_IDS.iter())
        .any(|each| *each == canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_ids_follow_aliases() {
        assert!(is_retired_sponsor_break_placement(Some(
            "Desktop-Spotlight"
        )));
        assert!(!is_retired_sponsor_break_placement(Some("")));
        assert!(!is_retired_sponsor_break_placement(None));
        assert!(is_retired_ad_placement(Some("Desktop-Billboard-Panel")));
        assert!(is_retired_ad_placement(Some("Desktop-Showcase:web")));
        assert!(!is_retired_ad_placement(Some("Above-Input-Desktop")));
    }
}
