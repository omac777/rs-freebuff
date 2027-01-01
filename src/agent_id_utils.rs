//! Simple agent-id parsing.
//!
//! Port of `cli/src/utils/agent-id-utils.ts`.

/// Extract the simple id from a qualified agent id.
pub fn get_simple_agent_id(qualified_id: &str) -> String {
    qualified_id
        .split('/')
        .next_back()
        .and_then(|part| part.split('@').next())
        .unwrap_or(qualified_id)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_simple_ids() {
        assert_eq!(get_simple_agent_id("my-agent"), "my-agent");
        assert_eq!(get_simple_agent_id("publisher/my-agent@1.0.0"), "my-agent");
    }
}
