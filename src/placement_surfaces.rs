//! Placement surfaces, browser detection and targeting classification.
//! Ported from `common/src/ads/placement-surfaces.ts`.

use regex::Regex;

use crate::mobile_placements::is_mobile_ad_placement;
use crate::placement_aliases::canonical_placement_id;
use crate::placement_registry::placement_slots;
use crate::web_desktop_placements::{
    is_web_desktop_placement, is_web_workspace_placement,
};

pub const PLACEMENT_SURFACE_OPTIONS: &[&str] = &[
    "cli",
    "desktop",
    "mobile",
    "web_desktop",
    "web_mobile",
];

/// Existing API payloads and saved campaigns use `web` for both browser types.
pub const PLACEMENT_SURFACES: &[&str] = &[
    "cli",
    "desktop",
    "mobile",
    "web_desktop",
    "web_mobile",
    "web",
];

/// Slot inventory. A hosted Desktop app can request a Web slot.
pub fn placement_surface(raw_id: &str) -> Option<&'static str> {
    let id = canonical_placement_id(raw_id);
    if !placement_slots().iter().any(|slot| slot.id == id) {
        return None;
    }
    if is_mobile_ad_placement(Some(&id)) {
        return Some("mobile");
    }
    if is_web_desktop_placement(&id) {
        return Some("web");
    }
    if id.starts_with("Desktop-") || id.ends_with("-Desktop") {
        return Some("desktop");
    }
    if id.starts_with("CLI-") || id.ends_with("-CLI") {
        return Some("cli");
    }
    Some("web")
}

fn mobile_ua_pattern() -> Regex {
    Regex::new(r"(?i)Android|iPhone|iPad|iPod|Mobile|Windows Phone|okhttp/|CFNetwork/")
        .expect("mobile ua pattern valid")
}

fn desktop_ua_pattern() -> Regex {
    Regex::new(r"(?i)^Freebuff-Desktop/").expect("desktop ua pattern valid")
}

/// Also recognizes iPadOS desktop-mode Safari without treating touch laptops
/// as phones.
pub fn browser_ad_mobile_device(user_agent: &str, max_touch_points: i64) -> bool {
    mobile_ua_pattern().is_match(user_agent)
        || (Regex::new(r"(?i)Macintosh")
            .map(|pattern| pattern.is_match(user_agent))
            .unwrap_or(false)
            && max_touch_points > 1)
}

/// Request classification for campaign eligibility.
pub fn ad_targeting_surface(
    placement_id: &str,
    client: &str,
    user_agent: Option<&str>,
    mobile_device: bool,
) -> Option<&'static str> {
    let id = canonical_placement_id(placement_id);
    let slot = placement_surface(&id)?;
    if slot == "mobile" {
        return Some("mobile");
    }
    if slot == "cli" || slot == "desktop" {
        if client != "native" {
            return None;
        }
        // An old placement name cannot make a CLI caller eligible for Desktop ads.
        let ua = user_agent.unwrap_or("");
        if slot == "desktop" && !desktop_ua_pattern().is_match(ua) {
            return None;
        }
        if slot == "cli" && desktop_ua_pattern().is_match(ua) {
            return None;
        }
        return Some(slot);
    }
    if slot != "web" {
        return None;
    }
    let ua = user_agent.unwrap_or("");
    if mobile_device || mobile_ua_pattern().is_match(ua) {
        return Some("web_mobile");
    }
    if client == "hosted_desktop" && is_web_workspace_placement(&id) {
        return Some("desktop");
    }
    if Regex::new(r"(?i)Macintosh|Mac OS X|Windows NT|X11|Linux|CrOS")
        .map(|pattern| pattern.is_match(ua))
        .unwrap_or(false)
    {
        return Some("web_desktop");
    }
    if id == "Above-Input-Mobile" {
        Some("web_mobile")
    } else {
        Some("web")
    }
}

/// Null preserves unrestricted delivery; legacy Web targets either browser.
pub fn placement_surface_allowed(
    surfaces: Option<&[String]>,
    surface: Option<&str>,
) -> bool {
    let Some(surfaces) = surfaces else {
        return true;
    };
    let Some(surface) = surface else {
        return false;
    };
    if surfaces.iter().any(|each| each == surface) {
        return true;
    }
    (surface == "web_desktop" || surface == "web_mobile")
        && surfaces.iter().any(|each| each == "web")
}

/// A slot can be eligible in several clients.
pub fn placement_supports_surfaces(
    surfaces: Option<&[String]>,
    placement_id: &str,
) -> bool {
    let Some(surfaces) = surfaces else {
        return true;
    };
    let Some(slot) = placement_surface(placement_id) else {
        return false;
    };
    if slot != "web" {
        return placement_surface_allowed(Some(surfaces), Some(slot));
    }
    placement_surface_allowed(Some(surfaces), Some("web_desktop"))
        || placement_surface_allowed(Some(surfaces), Some("web_mobile"))
        || (is_web_workspace_placement(placement_id)
            && surfaces.iter().any(|each| each == "desktop"))
}

pub const AD_CLIENT_APPS: &[&str] = &["desktop", "web", "cli", "ios", "android"];

/// The app for one served row, from the surface that decided its delivery.
pub fn ad_client_app(
    surface: Option<&str>,
    native_app: Option<&str>,
) -> Option<String> {
    if let Some(native) = native_app
        && AD_CLIENT_APPS.contains(&native)
    {
        return Some(native.to_string());
    }
    match surface {
        Some("desktop") => Some("desktop".to_string()),
        Some("cli") => Some("cli".to_string()),
        Some("web") | Some("web_desktop") | Some("web_mobile") => {
            Some("web".to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_classify_slots_and_clients() {
        assert_eq!(placement_surface("Inline-After-Agent-iOS"), Some("mobile"));
        assert_eq!(placement_surface("Above-Input-Mobile"), Some("web"));
        assert_eq!(placement_surface("Above-Input-Web"), Some("web"));
        assert_eq!(placement_surface("CLI-Splash"), Some("cli"));
        assert_eq!(placement_surface("Above-Input-Desktop"), Some("desktop"));
        assert_eq!(placement_surface("Unknown"), None);

        assert!(browser_ad_mobile_device("Mozilla/5.0 (iPhone)", 0));
        assert!(browser_ad_mobile_device(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X)",
            5
        ));
        assert!(!browser_ad_mobile_device(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X)",
            0
        ));

        assert_eq!(
            ad_targeting_surface(
                "Inline-After-Agent-Desktop",
                "native",
                Some("Freebuff-Desktop/1.0"),
                false
            ),
            Some("desktop")
        );
        assert_eq!(
            ad_targeting_surface(
                "Inline-After-Agent-CLI",
                "native",
                Some("Freebuff-Desktop/1.0"),
                false
            ),
            None
        );
        assert_eq!(
            ad_targeting_surface(
                "Above-Input-Web",
                "hosted_desktop",
                Some("Mozilla/5.0 (Macintosh; Intel Mac OS X)"),
                false
            ),
            Some("desktop")
        );
        assert_eq!(
            ad_targeting_surface(
                "Inline-After-Agent-Web",
                "browser",
                Some("Mozilla/5.0 (X11; Linux)"),
                false
            ),
            Some("web_desktop")
        );
        assert_eq!(
            ad_targeting_surface("Above-Input-Mobile", "browser", Some("curl"), false),
            Some("web_mobile")
        );
    }

    #[test]
    fn surface_lists_and_client_apps() {
        let web = vec!["web".to_string()];
        assert!(placement_surface_allowed(Some(&web), Some("web_desktop")));
        assert!(placement_surface_allowed(Some(&web), Some("web_mobile")));
        assert!(!placement_surface_allowed(Some(&web), Some("desktop")));
        assert!(placement_surface_allowed(None, None));
        assert!(!placement_surface_allowed(Some(&web), None));

        assert!(placement_supports_surfaces(None, "Above-Input-Desktop"));
        assert!(placement_supports_surfaces(
            Some(&["desktop".to_string()]),
            "Above-Input-Web"
        ));
        assert!(!placement_supports_surfaces(
            Some(&["desktop".to_string()]),
            "Inline-After-Agent-Web"
        ));
        assert_eq!(
            ad_client_app(Some("web_mobile"), None),
            Some("web".to_string())
        );
        assert_eq!(
            ad_client_app(Some("desktop"), Some("ios")),
            Some("ios".to_string())
        );
        assert_eq!(ad_client_app(None, None), None);
    }
}
