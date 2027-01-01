//! Agent status display info.
//!
//! Port of `cli/src/utils/agent-helpers.ts`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusInfo {
    pub indicator: String,
    pub label: String,
    pub color: String,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct AgentStatusTheme {
    pub primary: String,
    pub foreground: String,
    pub muted: String,
}

pub fn get_agent_status_info(status: Option<&str>, theme: &AgentStatusTheme) -> StatusInfo {
    match status {
        Some("running") => StatusInfo {
            indicator: "●".into(),
            label: "running".into(),
            color: theme.primary.clone(),
            text: "● running".into(),
        },
        Some("failed") => StatusInfo {
            indicator: "✗".into(),
            label: "failed".into(),
            color: "red".into(),
            text: "✗ failed".into(),
        },
        Some("complete") => StatusInfo {
            indicator: "✓".into(),
            label: "completed".into(),
            color: theme.foreground.clone(),
            text: "completed ✓".into(),
        },
        Some("cancelled") => StatusInfo {
            indicator: "⊘".into(),
            label: "cancelled".into(),
            color: "red".into(),
            text: "⊘ cancelled".into(),
        },
        _ => StatusInfo {
            indicator: "○".into(),
            label: "waiting".into(),
            color: theme.muted.clone(),
            text: "○ waiting".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_statuses() {
        let theme = AgentStatusTheme {
            primary: "green".into(),
            foreground: "white".into(),
            muted: "gray".into(),
        };
        assert_eq!(get_agent_status_info(Some("running"), &theme).label, "running");
        assert_eq!(get_agent_status_info(Some("complete"), &theme).text, "completed ✓");
        assert_eq!(get_agent_status_info(None, &theme).label, "waiting");
    }
}
