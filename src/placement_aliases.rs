//! Placement id renames and retired aliases.
//! Ported from `common/src/ads/placement-aliases.ts`.

/// Canonical id and the legacy id it replaced.
pub const PLACEMENT_RENAMES: &[(&str, &str)] = &[
    ("Above-Input-Desktop", "Desktop-Below-Chat"),
    ("Above-Input-CLI", "Single-Ad-Unit-1"),
    ("Inline-After-Agent-CLI", "CLI-Chat-Inline"),
    ("Inline-After-Agent-Desktop", "Desktop-Inline-Chat"),
    ("Above-Input-Web", "Desktop-Below-Chat:web"),
    ("Inline-After-Agent-Web", "Desktop-Inline-Chat:web"),
    (
        "Legacy-Inline-After-User-Web",
        "Web-Chat-After-User-Message",
    ),
    (
        "Legacy-Inline-After-Agent-Web",
        "Web-Chat-After-Assistant-Message",
    ),
    (
        "Inline-After-Agent-Android",
        "Android-Coding-After-Assistant-Message",
    ),
    ("Inline-After-Agent-iOS", "iOS-Coding-After-Assistant-Message"),
    ("Legacy-Above-Preview-Web", "Above-iFrame"),
    ("Above-Input-Mobile", "Chat-Assistant-Above-Input"),
    ("Waiting-Room-1-CLI", "waiting-room-1"),
    ("Waiting-Room-2-CLI", "waiting-room-2"),
    ("Waiting-Room-3-CLI", "waiting-room-3"),
    ("Waiting-Room-4-CLI", "waiting-room-4"),
];

/// Retired id and the canonical id it maps to.
pub const RETIRED_PLACEMENT_IDS: &[(&str, &str)] = &[
    (
        "Chat-AboveComposer-Rotating-Desktop",
        "Above-Input-Desktop",
    ),
    ("Chat-AboveInput-Rotating-CLI", "Above-Input-CLI"),
    ("Chat-Transcript-Inline-CLI", "Inline-After-Agent-CLI"),
    (
        "Chat-Transcript-Inline-Desktop",
        "Inline-After-Agent-Desktop",
    ),
    (
        "Workspace-AboveComposer-Rotating-Web",
        "Above-Input-Web",
    ),
    (
        "Workspace-Transcript-Inline-Web",
        "Inline-After-Agent-Web",
    ),
    (
        "AgentChat-AfterUserMsg-Inline-Web",
        "Legacy-Inline-After-User-Web",
    ),
    (
        "AgentChat-AfterAnswer-Inline-Web",
        "Legacy-Inline-After-Agent-Web",
    ),
    (
        "Coding-AfterAnswer-Inline-Android",
        "Inline-After-Agent-Android",
    ),
    (
        "Coding-AfterAnswer-Inline-iOS",
        "Inline-After-Agent-iOS",
    ),
    (
        "Project-AbovePreview-Banner-Web",
        "Legacy-Above-Preview-Web",
    ),
    ("Chat-AboveInput-Mobile-Web", "Above-Input-Mobile"),
    ("WaitingRoom-Slot1-CLI", "Waiting-Room-1-CLI"),
    ("WaitingRoom-Slot2-CLI", "Waiting-Room-2-CLI"),
    ("WaitingRoom-Slot3-CLI", "Waiting-Room-3-CLI"),
    ("WaitingRoom-Slot4-CLI", "Waiting-Room-4-CLI"),
];

/// The canonical id for any id: a legacy or retired id maps to its new name,
/// anything else is itself.
pub fn canonical_placement_id(id: &str) -> String {
    for (canonical, legacy) in PLACEMENT_RENAMES {
        if *legacy == id {
            return (*canonical).to_string();
        }
    }
    for (retired, canonical) in RETIRED_PLACEMENT_IDS {
        if *retired == id {
            return (*canonical).to_string();
        }
    }
    id.to_string()
}

/// The legacy id a renamed placement replaced, or `None` for one never renamed.
pub fn legacy_placement_id(id: &str) -> Option<String> {
    let canonical = canonical_placement_id(id);
    PLACEMENT_RENAMES
        .iter()
        .find(|(name, _)| *name == canonical)
        .map(|(_, legacy)| (*legacy).to_string())
}

/// Whether `id` is an old name (legacy or retired) for a renamed placement.
pub fn is_legacy_placement_id(id: &str) -> bool {
    PLACEMENT_RENAMES.iter().any(|(_, legacy)| *legacy == id)
        || RETIRED_PLACEMENT_IDS.iter().any(|(retired, _)| *retired == id)
}

/// Every id one placement has gone by, canonical first.
pub fn placement_id_aliases(id: &str) -> Vec<String> {
    let canonical = canonical_placement_id(id);
    let mut ids = vec![canonical.clone()];
    if let Some(legacy) = PLACEMENT_RENAMES
        .iter()
        .find(|(name, _)| *name == canonical)
        .map(|(_, legacy)| *legacy)
    {
        ids.push(legacy.to_string());
    }
    if let Some((retired, _)) = RETIRED_PLACEMENT_IDS
        .iter()
        .find(|(_, name)| *name == canonical)
    {
        ids.push((*retired).to_string());
    }
    ids
}

/// Whether two ids name the same placement.
pub fn same_placement(a: &str, b: &str) -> bool {
    canonical_placement_id(a) == canonical_placement_id(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_retired_ids_canonicalise() {
        assert_eq!(
            canonical_placement_id("Desktop-Below-Chat"),
            "Above-Input-Desktop"
        );
        assert_eq!(
            canonical_placement_id("Chat-AboveComposer-Rotating-Desktop"),
            "Above-Input-Desktop"
        );
        assert_eq!(canonical_placement_id("Unknown"), "Unknown");
        assert!(is_legacy_placement_id("CLI-Chat-Inline"));
        assert!(!is_legacy_placement_id("Above-Input-Desktop"));
    }

    #[test]
    fn aliases_and_sameness() {
        assert_eq!(
            legacy_placement_id("Desktop-Below-Chat").as_deref(),
            Some("Desktop-Below-Chat")
        );
        assert_eq!(legacy_placement_id("Unknown"), None);
        assert_eq!(
            placement_id_aliases("Chat-AboveComposer-Rotating-Desktop"),
            vec![
                "Above-Input-Desktop".to_string(),
                "Desktop-Below-Chat".to_string(),
                "Chat-AboveComposer-Rotating-Desktop".to_string(),
            ]
        );
        assert!(same_placement("Desktop-Below-Chat", "Above-Input-Desktop"));
        assert!(!same_placement("Above-Input-CLI", "Above-Input-Desktop"));
    }
}
