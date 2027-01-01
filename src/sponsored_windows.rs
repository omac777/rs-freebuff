//! Windows Desktop serving for agentic campaigns.
//! Ported from `common/src/ads/sponsored-windows.ts`.

use serde::Serialize;
use serde_json::Value;

pub use crate::sponsored_local_execution::{
    SPONSORED_WINDOWS_CONTAINMENT, SPONSORED_WINDOWS_EXECUTION_SURFACE,
};
pub use crate::sponsored_os_policy::sponsored_os_switch_state as sponsored_windows_switch_state;
pub use crate::sponsored_os_policy::throttled_unrecognised_switch_reporter;
use crate::sponsored_os_policy::{
    SPONSORED_OS_ON, SponsoredOsPolicy, SponsoredSwitchedOs, read_sponsored_os_policy,
    sponsored_os_execution_capable,
};

pub type SponsoredWindowsPolicy = SponsoredOsPolicy;

pub const SPONSORED_WINDOWS_ON: SponsoredWindowsPolicy = SPONSORED_OS_ON;

pub type SponsoredExecutionContainment = &'static str;

/// Read the Windows switch; only the exact value `on` admits anything.
pub fn read_sponsored_windows_policy(
    env: &dyn Fn(&str) -> Option<String>,
    on_unrecognised: Option<&mut dyn FnMut(&str)>,
) -> Option<SponsoredWindowsPolicy> {
    read_sponsored_os_policy(SponsoredSwitchedOs::Windows, env, on_unrecognised)
}

/// The containment a run on this execution surface gets, when not an OS sandbox.
pub fn sponsored_execution_containment(
    surface: Option<&str>,
) -> Option<SponsoredExecutionContainment> {
    (surface == Some(SPONSORED_WINDOWS_EXECUTION_SURFACE))
        .then_some(SPONSORED_WINDOWS_CONTAINMENT)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredContainmentFunnelMetadata {
    pub execution_surface: &'static str,
    pub containment: SponsoredExecutionContainment,
}

/// Funnel metadata for a floor-contained run, or `None` for other runs.
pub fn sponsored_containment_funnel_metadata(
    containment: Option<&str>,
) -> Option<SponsoredContainmentFunnelMetadata> {
    (containment == Some(SPONSORED_WINDOWS_CONTAINMENT)).then_some(
        SponsoredContainmentFunnelMetadata {
            execution_surface: SPONSORED_WINDOWS_EXECUTION_SURFACE,
            containment: SPONSORED_WINDOWS_CONTAINMENT,
        },
    )
}

/// The OS pairing every serving gate applies: only the matching Desktop surface.
pub fn sponsored_desktop_surface_matches_os(
    surface: Option<&str>,
    reported_os: Option<&str>,
    windows: bool,
) -> bool {
    (reported_os == Some("macos") && surface == Some("desktop_macos"))
        || (reported_os == Some("linux") && surface == Some("desktop_linux"))
        || (windows
            && reported_os == Some("windows")
            && surface == Some(SPONSORED_WINDOWS_EXECUTION_SURFACE))
}

/// Whether a Windows request proves its client can run a paid procedure.
pub fn sponsored_windows_execution_capable(capability: Option<&Value>) -> bool {
    sponsored_os_execution_capable(SponsoredSwitchedOs::Windows, capability)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_floor_containment_gets_funnel_metadata() {
        assert!(sponsored_containment_funnel_metadata(Some("floor")).is_some());
        assert!(sponsored_containment_funnel_metadata(Some("bubblewrap")).is_none());
        assert!(sponsored_containment_funnel_metadata(None).is_none());
    }

    #[test]
    fn desktop_surface_must_match_reported_os() {
        assert!(sponsored_desktop_surface_matches_os(
            Some("desktop_windows"),
            Some("windows"),
            true
        ));
        assert!(!sponsored_desktop_surface_matches_os(
            Some("desktop_windows"),
            Some("windows"),
            false
        ));
        assert!(!sponsored_desktop_surface_matches_os(
            Some("desktop_linux"),
            Some("windows"),
            true
        ));
    }
}
