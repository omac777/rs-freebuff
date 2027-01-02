//! Partner slot intent triggers and composer intent placements.
//! Ported from `common/src/ads/partner-triggers.ts`.

pub const PR_INTENT_KEYWORDS: &[&str] = &[
    "pr", "prs", "pull", "merge", "merges", "merged", "merging", "review",
    "reviews", "reviewed", "reviewing", "reviewer",
];

pub const LAUNCH_INTENT_KEYWORDS: &[&str] = &[
    "launch",
    "launches",
    "launched",
    "launching",
    "ship",
    "ships",
    "shipped",
    "shipping",
    "deploy",
    "deploys",
    "deployed",
    "deploying",
    "deployment",
    "announce",
    "announces",
    "announced",
    "announcing",
    "announcement",
    "demo",
    "demos",
    "video",
    "videos",
    "deck",
    "slides",
    "pitch",
    "landing",
    "producthunt",
    "changelog",
];

fn mentions_any_word(text: &str, words: &[&str]) -> bool {
    text.to_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|word| words.contains(&word))
}

/// Whether `text` mentions pull requests, merging or code review.
pub fn mentions_pr_keyword(text: &str) -> bool {
    mentions_any_word(text, PR_INTENT_KEYWORDS)
}

/// Whether `text` is about launching, deploying or showing off the work.
pub fn mentions_launch_keyword(text: &str) -> bool {
    mentions_any_word(text, LAUNCH_INTENT_KEYWORDS)
}

pub const COMPOSER_INTENT_PLACEMENTS: &[(&str, &[&str])] = &[
    ("Desktop-Intent", &["Desktop-Partner-Composer-Launch"]),
    (
        "CLI-Intent",
        &["CLI-Partner-Composer-PR", "CLI-Partner-Composer-Launch"],
    ),
];

pub const DESKTOP_COMPOSER_INTENT_PLACEMENT_ID: &str = "Desktop-Intent";
pub const CLI_COMPOSER_INTENT_PLACEMENT_ID: &str = "CLI-Intent";

pub fn composer_intent_placement_ids() -> Vec<&'static str> {
    COMPOSER_INTENT_PLACEMENTS
        .iter()
        .map(|(id, _)| *id)
        .collect()
}

/// The partner slots a request is decided over when it names one composer
/// intent placement, or `None` for any other request.
pub fn composer_intent_partner_slots(
    placement_ids: &[String],
) -> Option<Vec<String>> {
    if placement_ids.len() != 1 {
        return None;
    }
    let only = placement_ids.first()?;
    COMPOSER_INTENT_PLACEMENTS
        .iter()
        .find(|(id, _)| *id == only)
        .map(|(_, slots)| slots.iter().map(|slot| (*slot).to_string()).collect())
}

pub const PARTNER_SLOT_INTENTS: &[(&str, &str)] = &[
    (
        "Desktop-Partner-Composer-PR",
        "working on a pull request: opening, reviewing, fixing review comments on or merging one, or asking for a code review",
    ),
    (
        "CLI-Partner-Composer-PR",
        "working on a pull request: opening, reviewing, fixing review comments on or merging one, or asking for a code review",
    ),
    (
        "Desktop-Partner-Composer-Launch",
        "launching or shipping what they built: deploying it, announcing it, or making a demo, video, deck, landing page or launch post for it",
    ),
    (
        "CLI-Partner-Composer-Launch",
        "launching or shipping what they built: deploying it, announcing it, or making a demo, video, deck, landing page or launch post for it",
    ),
];

pub fn partner_slot_intent(slot: &str) -> Option<&'static str> {
    PARTNER_SLOT_INTENTS
        .iter()
        .find(|(id, _)| *id == slot)
        .map(|(_, intent)| *intent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_match_whole_words_only() {
        assert!(mentions_pr_keyword("PR#12 is failing"));
        assert!(mentions_pr_keyword("ready to merge?"));
        assert!(mentions_pr_keyword("pr-123"));
        assert!(!mentions_pr_keyword("print the logs"));
        assert!(!mentions_pr_keyword("improve speed"));
        assert!(mentions_launch_keyword("deploy it now"));
        assert!(mentions_launch_keyword("make a ProductHunt post"));
        assert!(!mentions_launch_keyword("release the build"));
    }

    #[test]
    fn composer_intent_slots_resolve() {
        assert_eq!(composer_intent_placement_ids(), vec!["Desktop-Intent", "CLI-Intent"]);
        assert_eq!(
            composer_intent_partner_slots(&["CLI-Intent".to_string()]),
            Some(vec![
                "CLI-Partner-Composer-PR".to_string(),
                "CLI-Partner-Composer-Launch".to_string(),
            ])
        );
        assert_eq!(
            composer_intent_partner_slots(&["Desktop-Intent".to_string()]),
            Some(vec!["Desktop-Partner-Composer-Launch".to_string()])
        );
        assert_eq!(
            composer_intent_partner_slots(&[
                "CLI-Intent".to_string(),
                "Desktop-Intent".to_string()
            ]),
            None
        );
        assert_eq!(composer_intent_partner_slots(&[]), None);
        assert!(partner_slot_intent("CLI-Partner-Composer-PR").is_some());
        assert_eq!(partner_slot_intent("other"), None);
    }
}
