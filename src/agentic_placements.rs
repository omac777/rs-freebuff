//! Where an agentic campaign's offer can appear.
//! Ported from `common/src/ads/agentic-placements.ts`.

use crate::placement_aliases::canonical_placement_id;

pub const AGENTIC_PLACEMENT_KEYS: &[&str] = &["app", "cli"];

pub fn agentic_placement_id(key: &str) -> Option<&'static str> {
    match key {
        "app" => Some("Inline-After-Agent-Desktop"),
        "cli" => Some("Inline-After-Agent-CLI"),
        _ => None,
    }
}

pub fn default_agentic_placement_keys() -> Vec<&'static str> {
    AGENTIC_PLACEMENT_KEYS.to_vec()
}

fn book(key: &str) -> &'static [&'static str] {
    match key {
        "app" => &[
            "Inline-After-Agent-Desktop",
            "Inline-After-Agent-Web",
        ],
        "cli" => &["Inline-After-Agent-CLI"],
        _ => &[],
    }
}

fn key_of(placement_id: &str) -> Option<&'static str> {
    let id = canonical_placement_id(placement_id);
    for key in AGENTIC_PLACEMENT_KEYS {
        if book(key).iter().any(|each| *each == id) {
            return Some(*key);
        }
    }
    None
}

/// Whether `placement_id` is one of the agentic books, by either of its names.
pub fn is_agentic_book_placement(placement_id: &str) -> bool {
    key_of(placement_id).is_some()
}

/// The choices a campaign's stored targets turn on, in display order.
pub fn agentic_placement_keys_of(placement_ids: &[String]) -> Vec<String> {
    let on: Vec<&str> = placement_ids
        .iter()
        .filter_map(|id| key_of(id))
        .collect();
    AGENTIC_PLACEMENT_KEYS
        .iter()
        .filter(|key| on.contains(key))
        .map(|key| (*key).to_string())
        .collect()
}

/// The targets after the advertiser's choice.
pub fn with_agentic_placement_keys(
    placement_ids: &[String],
    keys: &[String],
) -> Vec<String> {
    let wanted: Vec<&str> = keys.iter().map(String::as_str).collect();
    let kept: Vec<String> = placement_ids
        .iter()
        .filter(|id| match key_of(id) {
            None => true,
            Some(key) => wanted.contains(&key),
        })
        .cloned()
        .collect();
    let present: Vec<&str> = kept.iter().filter_map(|id| key_of(id)).collect();
    let mut result = kept;
    for key in AGENTIC_PLACEMENT_KEYS {
        if wanted.contains(key)
            && !present.contains(key)
            && let Some(id) = agentic_placement_id(key)
        {
            result.push(id.to_string());
        }
    }
    result
}

/// The console's one choice of where an agentic offer runs.
pub fn agentic_placement_choice_of(keys: &[String]) -> String {
    if keys.len() == 1 {
        keys[0].clone()
    } else {
        "all".to_string()
    }
}

pub fn agentic_placement_keys_for(choice: &str) -> Vec<String> {
    if choice == "all" {
        AGENTIC_PLACEMENT_KEYS
            .iter()
            .map(|key| (*key).to_string())
            .collect()
    } else if AGENTIC_PLACEMENT_KEYS.contains(&choice) {
        vec![choice.to_string()]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_follow_books_and_aliases() {
        assert!(is_agentic_book_placement("Desktop-Inline-Chat"));
        assert!(is_agentic_book_placement("Inline-After-Agent-Web"));
        assert!(is_agentic_book_placement("Inline-After-Agent-CLI"));
        assert!(!is_agentic_book_placement("Above-Input-Desktop"));
        assert_eq!(
            agentic_placement_keys_of(&[
                "Inline-After-Agent-CLI".to_string(),
                "Inline-After-Agent-Desktop".to_string(),
            ]),
            vec!["app".to_string(), "cli".to_string()]
        );
        assert_eq!(
            with_agentic_placement_keys(
                &[
                    "Above-Input-Desktop".to_string(),
                    "Inline-After-Agent-Web".to_string(),
                    "Inline-After-Agent-CLI".to_string(),
                ],
                &["app".to_string()],
            ),
            vec![
                "Above-Input-Desktop".to_string(),
                "Inline-After-Agent-Web".to_string(),
            ]
        );
        assert_eq!(
            with_agentic_placement_keys(&[], &["app".to_string(), "cli".to_string()]),
            vec![
                "Inline-After-Agent-Desktop".to_string(),
                "Inline-After-Agent-CLI".to_string(),
            ]
        );
        assert_eq!(agentic_placement_choice_of(&["app".to_string()]), "app");
        assert_eq!(
            agentic_placement_choice_of(&["app".to_string(), "cli".to_string()]),
            "all"
        );
        assert_eq!(
            agentic_placement_keys_for("all"),
            vec!["app".to_string(), "cli".to_string()]
        );
    }
}
