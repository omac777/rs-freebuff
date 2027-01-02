//! Gravity sidebar placement helpers.
//! Ported from `common/src/ads/gravity-sidebar.ts`.

use serde_json::Value;
use url::Url;

use crate::billboard::{
    BILLBOARD_SIDEBAR_PLACEMENT_ID, BillboardAssets, billboard_dimensions_error,
    parse_billboard_assets,
};
use crate::web_desktop_placements::desktop_placement_source;

/// Only these existing sidebar slots are opened to Gravity.
pub fn is_gravity_sidebar_placement(id: &str) -> bool {
    desktop_placement_source(id) == BILLBOARD_SIDEBAR_PLACEMENT_ID
}

pub fn is_gravity_sidebar_request(ids: &[String]) -> bool {
    !ids.is_empty() && ids.iter().all(|id| is_gravity_sidebar_placement(id))
}

/// `FREEBUFF_GRAVITY_SIDEBAR`: whether sidebar-only requests ask Gravity first.
pub fn gravity_sidebar_enabled(value: Option<&str>) -> bool {
    value
        .map(|value| value.trim().to_lowercase() == "on")
        .unwrap_or(false)
}

/// External Gravity names are independent of our stable client/reporting ids.
pub fn gravity_sidebar_placement_id(id: &str) -> String {
    if id == BILLBOARD_SIDEBAR_PLACEMENT_ID {
        return "Sidebar-Desktop".to_string();
    }
    if id == format!("{BILLBOARD_SIDEBAR_PLACEMENT_ID}:web") {
        return "Sidebar-Web".to_string();
    }
    id.to_string()
}

/// Accept historical response labels while requests migrate to the new names.
pub fn internal_gravity_sidebar_placement_id(id: &str) -> String {
    if matches!(
        id,
        "Sidebar-Desktop" | "sidebar-desktop" | "billboard-sidebar-desktop"
    ) {
        return BILLBOARD_SIDEBAR_PLACEMENT_ID.to_string();
    }
    if matches!(
        id,
        "Sidebar-Web"
            | "sidebar-web"
            | "billboard-sidebar-web"
    ) || id == format!("{BILLBOARD_SIDEBAR_PLACEMENT_ID}-web")
    {
        return format!("{BILLBOARD_SIDEBAR_PLACEMENT_ID}:web");
    }
    id.to_string()
}

fn is_safe_integer(value: &Value) -> bool {
    value
        .as_f64()
        .map(|number| {
            number.is_finite()
                && number.fract() == 0.0
                && number.abs() <= 9_007_199_254_740_991.0
        })
        .unwrap_or(false)
}

/// Legacy complete-image support for clients without sidebarNative.
pub fn gravity_sidebar_assets(value: &Value) -> Option<BillboardAssets> {
    let assets = parse_billboard_assets(value)?;
    let asset = assets.get("sidebar")?;
    let raw = value.get("sidebar")?;
    if !is_safe_integer(raw.get("width").unwrap_or(&Value::Null))
        || !is_safe_integer(raw.get("height").unwrap_or(&Value::Null))
    {
        return None;
    }
    if billboard_dimensions_error("sidebar", asset.width, asset.height).is_some() {
        return None;
    }
    let url = Url::parse(&asset.url).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    if let Some(port) = url.port()
        && port != 443
    {
        return None;
    }
    let mut result = BillboardAssets::new();
    result.insert("sidebar".to_string(), asset.clone());
    Some(result)
}

/// Native ACK and browser proxies only forward Gravity's own tracking hosts.
pub fn gravity_sidebar_tracking_url(value: Option<&Value>) -> bool {
    let Some(Value::String(text)) = value else {
        return false;
    };
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    if let Some(port) = url.port()
        && port != 443
    {
        return false;
    }
    match url.host_str() {
        Some(host) => host == "trygravity.ai" || host.ends_with(".trygravity.ai"),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sidebar_ids_and_env_flag() {
        assert!(is_gravity_sidebar_placement("Desktop-Billboard-Sidebar"));
        assert!(is_gravity_sidebar_placement(
            "Desktop-Billboard-Sidebar:web"
        ));
        assert!(!is_gravity_sidebar_placement("Desktop-Billboard-Panel"));
        assert!(is_gravity_sidebar_request(&[
            "Desktop-Billboard-Sidebar".to_string()
        ]));
        assert!(!is_gravity_sidebar_request(&[]));
        assert!(gravity_sidebar_enabled(Some(" ON ")));
        assert!(!gravity_sidebar_enabled(Some("off")));
        assert!(!gravity_sidebar_enabled(None));
        assert_eq!(
            gravity_sidebar_placement_id("Desktop-Billboard-Sidebar"),
            "Sidebar-Desktop"
        );
        assert_eq!(
            gravity_sidebar_placement_id("Desktop-Billboard-Sidebar:web"),
            "Sidebar-Web"
        );
        assert_eq!(
            internal_gravity_sidebar_placement_id("sidebar-desktop"),
            "Desktop-Billboard-Sidebar"
        );
        assert_eq!(
            internal_gravity_sidebar_placement_id("Desktop-Billboard-Sidebar-web"),
            "Desktop-Billboard-Sidebar:web"
        );
        assert_eq!(internal_gravity_sidebar_placement_id("other"), "other");
    }

    #[test]
    fn assets_need_valid_https_and_dimensions() {
        let good = json!({
            "sidebar": {
                "url": "https://cdn.example.com/a.png",
                "width": 640,
                "height": 480
            }
        });
        assert!(gravity_sidebar_assets(&good).is_some());
        let mut bad = good.clone();
        bad["sidebar"]["url"] = json!("http://cdn.example.com/a.png");
        assert!(gravity_sidebar_assets(&bad).is_none());
        let mut small = good.clone();
        small["sidebar"]["width"] = json!(320);
        assert!(gravity_sidebar_assets(&small).is_none());
        let mut fractional = good.clone();
        fractional["sidebar"]["width"] = json!(640.5);
        assert!(gravity_sidebar_assets(&fractional).is_none());
    }

    #[test]
    fn tracking_urls_stay_on_gravity_hosts() {
        assert!(gravity_sidebar_tracking_url(Some(&json!(
            "https://trygravity.ai/pixel"
        ))));
        assert!(gravity_sidebar_tracking_url(Some(&json!(
            "https://x.trygravity.ai/pixel"
        ))));
        assert!(!gravity_sidebar_tracking_url(Some(&json!(
            "https://eviltrygravity.ai/pixel"
        ))));
        assert!(!gravity_sidebar_tracking_url(Some(&json!(
            "http://trygravity.ai/pixel"
        ))));
        assert!(!gravity_sidebar_tracking_url(Some(&json!(42))));
        assert!(!gravity_sidebar_tracking_url(None));
    }
}
