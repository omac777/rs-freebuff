//! Freebuff root agent ids and helpers, ported from
//! `common/src/constants/free-agents.ts` (the root id list and predicates).

use crate::agent_id::parse_agent_id;

pub const FREEBUFF_DESKTOP_THREAD_AGENT_ID: &str = "freebuff-desktop-thread";
pub const FREEBUFF_DESKTOP_THREAD_V3_SUFFIX: &str = "v3";
pub const FREEBUFF_DESKTOP_AUTORUN_AGENT_ID: &str = "freebuff-desktop-autorun";
pub const FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID: &str = "freebuff-project-understanding";
pub const FREEBUFF_BASE3_FAST_AGENT_ID: &str = "base3-fast-free-deepseek-flash";

/// The desktop thread root ids: the unsuffixed id and the local/worktree ones.
pub fn freebuff_desktop_thread_agent_ids() -> Vec<&'static str> {
    vec![
        FREEBUFF_DESKTOP_THREAD_AGENT_ID,
        "freebuff-desktop-thread-local",
        "freebuff-desktop-thread-worktree",
        "freebuff-desktop-thread-local-v3",
        "freebuff-desktop-thread-worktree-v3",
    ]
}

pub const FREEBUFF_ROOT_AGENT_IDS: &[&str] = &[
    "base2-free",
    "base2-free-deepseek",
    "base2-free-deepseek-flash",
    "base2-free-deepseek-flash-fast",
    "base2-free-mimo",
    "base2-free-mimo-2-6-pro",
    "base2-free-minimax-m3",
    "base2-free-luna",
    "base2-free-luna-6",
    "base2-free-gpt-6-1-sol",
    "base2-free-gpt-6-1-terra",
    "base2-free-gemini-4-argon",
    "base2-free-solar-pro4",
    "base2-free-solar-mini4",
    "base2-free-space-bunny-alpha",
    "base2-free-glm",
    "base2-free-glm-5-3-flash",
    "base2-free-kimi-k3-eco",
    "base2-free-luna-es",
    "base2-free-deepseek-v4-1-flash",
    "base2-free-glm-5-3",
    "base2-free-gpt-6-sol",
    "base2-free-gpt-6-sol-pro",
    "base2-free-gpt-6-luna-pro",
    "base2-free-gpt-6-astra",
    "base2-free-gpt-6-astra-pro",
    "base2-free-gpt-5-6-sol",
    "base2-free-gpt-5-6-sol-pro",
    "base2-free-gpt-5-6-terra",
    "base2-free-gpt-5-6-terra-pro",
    "base2-free-gpt-5-6-luna-pro",
    "base2-free-gpt-5-5",
    "base2-free-gpt-5-5-pro",
    "base2-free-gpt-5-4-pro",
    "base2-free-o3-pro",
    "base2-free-claude-opus-5-5",
    "base2-free-claude-opus-5",
    "base2-free-claude-sonnet-5",
    "base2-free-claude-opus-4-8",
    "base2-free-claude-sonnet-4-6",
    "base2-free-qwen3-8-max-prime",
    "base2-free-qwen3-8-max-0902",
    "base2-free-qwen3-8-flash",
    "base2-free-qwen3-8-27b",
    "base2-free-qwen3-7-max",
    "base2-free-qwen3-7-plus",
    "base2-free-qwen3-6-max-preview",
    "base2-free-qwen3-6-plus",
    "base2-free-grok-4-7",
    "base2-free-grok-4-6",
    "base2-free-grok-4-5",
    "base2-free-grok-4-20",
    "base2-free-gemini-3-7-flash",
    "base2-free-gemini-3-6-flash",
    "base2-free-gemini-3-5-flash",
    "base2-free-kimi-k3",
    "base2-free-glm-5-3-prime",
    "base2-free-glm-5-3-flashx",
    "base2-free-glm-5-turbo",
    "base2-free-mistral-large",
    "base2-free-codestral-2508",
    "base2-free-llama-4-maverick",
    "base2-free-muse-spark",
    "base2-free-muse-spark-1-3",
    "base2-free-gemini-3-8-flash",
    "base2-free-ox-alpha",
    "base2-free-fable",
    "base2-free-cloud-planner",
    "base2-free-cloud-planner-limited",
    "base3-free-deepseek",
    "base3-free-deepseek-flash",
    "base3-free-mimo",
    "base3-free-mimo-2-6-pro",
    "base3-free-minimax-m3",
    "base3-free-luna",
    "base3-free-luna-6",
    "base3-free-gpt-6-1-sol",
    "base3-free-gpt-6-1-terra",
    "base3-free-gemini-4-argon",
    "base3-free-solar-pro4",
    "base3-free-solar-mini4",
    "base3-free-space-bunny-alpha",
    "base3-free-glm",
    "base3-free-glm-5-3-flash",
    "base3-free-kimi-k3-eco",
    "base3-free-luna-es",
    "base3-free-muse-spark",
    "base3-free-muse-spark-1-3",
    "base3-free-ox-alpha",
    "base3-free-gemini-3-8-flash",
    "base3-free-catalog",
    FREEBUFF_BASE3_FAST_AGENT_ID,
    // Desktop thread roots.
    FREEBUFF_DESKTOP_THREAD_AGENT_ID,
    "freebuff-desktop-thread-local",
    "freebuff-desktop-thread-worktree",
    "freebuff-desktop-thread-local-v3",
    "freebuff-desktop-thread-worktree-v3",
    FREEBUFF_DESKTOP_AUTORUN_AGENT_ID,
    FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID,
];


/// Every base3 root id, whichever surface registered it.
pub const FREEBUFF_BASE3_AGENT_IDS: &[&str] = &[
    "base3-free-deepseek",
    "base3-free-deepseek-flash",
    FREEBUFF_BASE3_FAST_AGENT_ID,
    "base3-free-mimo",
    "base3-free-mimo-2-6-pro",
    "base3-free-minimax-m3",
    "base3-free-luna",
    "base3-free-luna-6",
    "base3-free-gpt-6-1-sol",
    "base3-free-gpt-6-1-terra",
    "base3-free-gemini-4-argon",
    "base3-free-glm",
    "base3-free-glm-5-3-flash",
    "base3-free-kimi-k3-eco",
    "base3-free-luna-es",
    "base3-free-muse-spark",
    "base3-free-muse-spark-1-3",
    "base3-free-ox-alpha",
    "base3-free-solar-pro4",
    "base3-free-solar-mini4",
    "base3-free-space-bunny-alpha",
    "base3-free-gemini-3-8-flash",
    "base3-free-catalog",
];

/// Whether a full agent id names a base3 root.
pub fn is_base3_agent_id(full_agent_id: &str) -> bool {
    let parsed = parse_agent_id(full_agent_id);
    let Some(agent_id) = parsed.agent_id else {
        return false;
    };
    if parsed
        .publisher_id
        .as_deref()
        .is_some_and(|publisher| publisher != "codebuff")
    {
        return false;
    }
    FREEBUFF_BASE3_AGENT_IDS.contains(&agent_id.as_str())
}

/// A base3 root skips the symbol index and only uses the file tree.
pub fn skip_symbol_index_for_agent(full_agent_id: &str) -> bool {
    is_base3_agent_id(full_agent_id)
}

/// Whether a full agent id names a Freebuff root agent.
pub fn is_freebuff_root_agent(full_agent_id: &str) -> bool {
    let parsed = parse_agent_id(full_agent_id);
    let Some(agent_id) = parsed.agent_id else {
        return false;
    };
    if parsed
        .publisher_id
        .as_deref()
        .is_some_and(|publisher| publisher != "codebuff")
    {
        return false;
    }
    FREEBUFF_ROOT_AGENT_IDS.contains(&agent_id.as_str())
}

/// A root run of one of these is a user turn.
pub fn is_agent_turn_agent(full_agent_id: &str) -> bool {
    if !is_freebuff_root_agent(full_agent_id) {
        return false;
    }
    let Some(agent_id) = parse_agent_id(full_agent_id).agent_id else {
        return false;
    };
    agent_id != FREEBUFF_DESKTOP_AUTORUN_AGENT_ID
        && agent_id != FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_turn_predicates() {
        assert!(is_freebuff_root_agent("base2-free"));
        assert!(is_freebuff_root_agent("codebuff/base2-free"));
        assert!(is_freebuff_root_agent("base3-free-catalog"));
        assert!(!is_freebuff_root_agent("other/base2-free"));
        assert!(!is_freebuff_root_agent("base"));
        assert!(is_agent_turn_agent("base2-free"));
        assert!(!is_agent_turn_agent(FREEBUFF_DESKTOP_AUTORUN_AGENT_ID));
        assert!(!is_agent_turn_agent(FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID));
        assert_eq!(freebuff_desktop_thread_agent_ids().len(), 5);
    }
}
