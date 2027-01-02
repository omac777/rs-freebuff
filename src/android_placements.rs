//! Android ad placement inventory.
//! Ported from `common/src/ads/android-placements.ts`.

use crate::ios_placements::AdPlacementSlot;
use crate::placement_aliases::canonical_placement_id;

pub const ANDROID_AD_SURFACE: &str = "android";

pub const ANDROID_AD_PLACEMENTS: &[AdPlacementSlot] = &[
    AdPlacementSlot {
        id: "Android-Chat-After-Assistant-Message",
        label: "Chat · after an answer",
        available: true,
    },
    AdPlacementSlot {
        id: "Inline-After-Agent-Android",
        label: "Coding · after an answer",
        available: true,
    },
    AdPlacementSlot {
        id: "Inline-Link-After-Agent-Android",
        label: "Coding · inline link after an answer",
        available: false,
    },
    AdPlacementSlot {
        id: "Inline-After-Buffy-Android",
        label: "Buffy · after a reply",
        available: true,
    },
];

pub fn is_android_ad_placement(id: Option<&str>) -> bool {
    let Some(id) = id else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    let canonical = canonical_placement_id(id);
    ANDROID_AD_PLACEMENTS
        .iter()
        .any(|slot| slot.id == canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_ids_match_canonical_names() {
        assert!(is_android_ad_placement(Some(
            "Inline-After-Agent-Android"
        )));
        assert!(is_android_ad_placement(Some(
            "Android-Coding-After-Assistant-Message"
        )));
        assert!(!is_android_ad_placement(None));
    }
}
