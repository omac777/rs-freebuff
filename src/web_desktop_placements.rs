//! Desktop inventory mirrored in the computer-sized Cloud workspace.
//! Ported from `common/src/ads/web-desktop-placements.ts`.

use crate::buffy_placements::{BUFFY_WEB_PLACEMENT_ID, buffy_placement_source};
use crate::placement_aliases::{canonical_placement_id, placement_id_aliases};

pub const WEB_DESKTOP_SOURCE_PLACEMENTS: &[&str] = &[
    "Inline-After-Agent-Desktop",
    "Inline-Link-After-Agent-Desktop",
    "Above-Input-Desktop",
    "Desktop-Showcase",
    "Desktop-Buffy-Bubble",
    "Desktop-Buffy-Bubble-Image",
    "Desktop-Buffy-Bubble-Carousel",
    "Desktop-Partner-Skill-Picker",
    "Desktop-Partner-Composer-PR",
    "Desktop-Partner-Composer-Launch",
    "Desktop-Billboard-Sidebar",
    "Desktop-Billboard-Panel",
    "Desktop-Top-Banner",
    "Desktop-Home-Takeover",
    "Desktop-MCP-Featured",
];

/// Source placement id and its explicit Web copy id.
pub const WEB_COPY_BY_SOURCE: &[(&str, &str)] = &[
    ("Inline-After-Agent-Desktop", "Inline-After-Agent-Web"),
    ("Inline-Link-After-Agent-Desktop", "Inline-Link-After-Agent-Web"),
    ("Above-Input-Desktop", "Above-Input-Web"),
    ("Desktop-Showcase", "Desktop-Showcase:web"),
    ("Desktop-Buffy-Bubble", "Desktop-Buffy-Bubble:web"),
    (
        "Desktop-Buffy-Bubble-Image",
        "Desktop-Buffy-Bubble-Image:web",
    ),
    (
        "Desktop-Buffy-Bubble-Carousel",
        "Desktop-Buffy-Bubble-Carousel:web",
    ),
    (
        "Desktop-Partner-Skill-Picker",
        "Desktop-Partner-Skill-Picker:web",
    ),
    (
        "Desktop-Partner-Composer-PR",
        "Desktop-Partner-Composer-PR:web",
    ),
    (
        "Desktop-Partner-Composer-Launch",
        "Desktop-Partner-Composer-Launch:web",
    ),
    ("Desktop-Billboard-Sidebar", "Desktop-Billboard-Sidebar:web"),
    ("Desktop-Billboard-Panel", "Desktop-Billboard-Panel:web"),
    ("Desktop-Top-Banner", "Desktop-Top-Banner:web"),
    ("Desktop-Home-Takeover", "Desktop-Home-Takeover:web"),
    ("Desktop-MCP-Featured", "Desktop-MCP-Featured:web"),
];

/// The Web copy of a Desktop source (legacy or canonical id), if it has one.
pub fn web_desktop_placement(id: &str) -> Option<&'static str> {
    let canonical = canonical_placement_id(id);
    WEB_COPY_BY_SOURCE
        .iter()
        .find(|(source, _)| *source == canonical)
        .map(|(_, web)| *web)
}

/// The canonical Desktop source a Web copy inherits from; any other id comes
/// back unchanged.
pub fn desktop_placement_source(id: &str) -> String {
    let canonical = canonical_placement_id(id);
    if let Some((source, _)) = WEB_COPY_BY_SOURCE
        .iter()
        .find(|(_, web)| *web == canonical)
    {
        return (*source).to_string();
    }
    id.to_string()
}

pub fn is_web_desktop_placement(id: &str) -> bool {
    let canonical = canonical_placement_id(id);
    WEB_COPY_BY_SOURCE.iter().any(|(_, web)| *web == canonical)
}

pub fn is_web_workspace_placement(id: &str) -> bool {
    id == BUFFY_WEB_PLACEMENT_ID || is_web_desktop_placement(id)
}

fn push_unique(target: &mut Vec<String>, value: String) {
    if !target.contains(&value) {
        target.push(value);
    }
}

fn serving_chain(id: &str) -> Vec<String> {
    let buffy_source = buffy_placement_source(id);
    let ids: Vec<&str> = match buffy_source {
        Some(source) => vec![id, source],
        None => vec![id],
    };
    let mut chain = Vec::new();
    for each in ids {
        push_unique(&mut chain, each.to_string());
        push_unique(&mut chain, desktop_placement_source(each));
    }
    chain
}

/// Every stored target id that can serve these placements.
pub fn inherited_placement_targets(ids: &[String]) -> Vec<String> {
    let mut targets = Vec::new();
    for id in ids {
        for each in serving_chain(id) {
            push_unique(&mut targets, each.clone());
            for alias in placement_id_aliases(&each) {
                push_unique(&mut targets, alias);
            }
        }
    }
    targets
}

pub fn campaign_targets_placement(targets: &[String], placement: &str) -> bool {
    let serving: Vec<String> = serving_chain(placement)
        .iter()
        .map(|each| canonical_placement_id(each))
        .collect();
    targets
        .iter()
        .map(|target| canonical_placement_id(target))
        .any(|target| serving.contains(&target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_to_web_copies_map_both_ways() {
        assert_eq!(
            web_desktop_placement("Above-Input-Desktop"),
            Some("Above-Input-Web")
        );
        assert_eq!(
            web_desktop_placement("Desktop-Below-Chat"),
            Some("Above-Input-Web")
        );
        assert_eq!(
            desktop_placement_source("Inline-After-Agent-Web"),
            "Inline-After-Agent-Desktop"
        );
        assert_eq!(desktop_placement_source("Unknown"), "Unknown");
        assert!(is_web_desktop_placement("Desktop-Showcase:web"));
        assert!(is_web_workspace_placement("Inline-After-Buffy-Web"));
        assert!(!is_web_workspace_placement("Above-Input-Desktop"));
    }

    #[test]
    fn inheritance_expands_buffy_and_web_targets() {
        let targets = inherited_placement_targets(&["Inline-After-Buffy-Web".to_string()]);
        assert!(targets.iter().any(|target| target == "Inline-After-Agent-Web"));
        assert!(targets
            .iter()
            .any(|target| target == "Inline-After-Agent-Desktop"));
        assert!(targets.iter().any(|target| target == "Inline-After-Buffy-Web"));

        let stored = vec!["Desktop-Inline-Chat".to_string()];
        assert!(campaign_targets_placement(
            &stored,
            "Inline-After-Agent-Web"
        ));
        assert!(!campaign_targets_placement(
            &stored,
            "Above-Input-Desktop"
        ));
    }
}
