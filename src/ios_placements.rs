//! iOS ad placement inventory.
//! Ported from `common/src/ads/ios-placements.ts`.

use crate::placement_aliases::canonical_placement_id;

pub const IOS_AD_SURFACE: &str = "ios";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdPlacementSlot {
    pub id: &'static str,
    pub label: &'static str,
    pub available: bool,
}

pub const IOS_AD_PLACEMENTS: &[AdPlacementSlot] = &[
    AdPlacementSlot {
        id: "iOS-Chat-After-Assistant-Message",
        label: "Chat · after an answer",
        available: true,
    },
    AdPlacementSlot {
        id: "iOS-Coding-After-User-Message",
        label: "Coding · after your message",
        available: true,
    },
    AdPlacementSlot {
        id: "Inline-After-Agent-iOS",
        label: "Coding · after an answer",
        available: true,
    },
    AdPlacementSlot {
        id: "Inline-Link-After-Agent-iOS",
        label: "Coding · inline link after an answer",
        available: false,
    },
    AdPlacementSlot {
        id: "Inline-After-Buffy-iOS",
        label: "Buffy · after a reply",
        available: true,
    },
];

pub fn is_ios_ad_placement(id: Option<&str>) -> bool {
    let Some(id) = id else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    let canonical = canonical_placement_id(id);
    IOS_AD_PLACEMENTS
        .iter()
        .any(|slot| slot.id == canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_ids_match_canonical_names() {
        assert!(is_ios_ad_placement(Some("Inline-After-Agent-iOS")));
        assert!(is_ios_ad_placement(Some(
            "Coding-AfterAnswer-Inline-iOS"
        )));
        assert!(!is_ios_ad_placement(Some("")));
        assert!(!is_ios_ad_placement(None));
    }
}
