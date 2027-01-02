//! Native mobile placement classification.
//! Ported from `common/src/ads/mobile-placements.ts`.

use crate::android_placements::is_android_ad_placement;
use crate::ios_placements::is_ios_ad_placement;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileAdSurface {
    Ios,
    Android,
}

/// The native app that owns a placement, or `None` for every web/desktop slot.
pub fn mobile_ad_placement_surface(id: Option<&str>) -> Option<MobileAdSurface> {
    if is_ios_ad_placement(id) {
        return Some(MobileAdSurface::Ios);
    }
    if is_android_ad_placement(id) {
        return Some(MobileAdSurface::Android);
    }
    None
}

pub fn is_mobile_ad_placement(id: Option<&str>) -> bool {
    mobile_ad_placement_surface(id).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_surfaces_classify_native_ids() {
        assert_eq!(
            mobile_ad_placement_surface(Some("Inline-After-Buffy-iOS")),
            Some(MobileAdSurface::Ios)
        );
        assert_eq!(
            mobile_ad_placement_surface(Some("Inline-After-Buffy-Android")),
            Some(MobileAdSurface::Android)
        );
        assert!(!is_mobile_ad_placement(Some("Above-Input-Desktop")));
    }
}
