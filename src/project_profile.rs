//! Project profile reporting, ported from
//! `common/src/constants/project-profile.ts` and
//! `packages/agent-runtime/src/project-profile.ts`.

use serde_json::{Value, json};

use crate::agent_id::parse_agent_id;
use crate::free_agents::FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID;
use crate::model_request::{ModelRequest, ModelRequestFactory};
use crate::stream_chunk::StreamChunk;

pub const PROJECT_PROFILE_TOOL_NAME: &str = "report_project_profile";
pub const PROJECT_APP_KINDS: [&str; 9] = [
    "Web app",
    "Mobile app",
    "Desktop app",
    "Backend / API",
    "CLI tool",
    "Library / package",
    "Game",
    "Data / ML",
    "Other",
];
pub const PROJECT_PROFILE_STATUSES: [&str; 3] = ["unchanged", "updated", "not_enough_context"];
pub const PROJECT_PROFILE_REPORT_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
pub const PROJECT_PROFILE_MAX_TECHNOLOGIES: usize = 60;
pub const PROJECT_PROFILE_MAX_VALUE_LENGTH: usize = 80;
pub const PROJECT_PROFILE_REPORT_TIMEOUT_MS: u64 = 90_000;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectProfile {
    pub app_kinds: Vec<String>,
    pub technologies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectProfileReport {
    Unchanged,
    Updated {
        app_kinds: Vec<String>,
        technologies: Vec<String>,
    },
    NotEnoughContext,
}

fn format_list(values: &[String]) -> String {
    if values.is_empty() {
        "(none)".to_string()
    } else {
        values.join(", ")
    }
}

/// The internal request that asks the model to describe the project.
pub fn build_project_profile_request(current: Option<&ProjectProfile>) -> String {
    let current_profile = match current {
        Some(profile) => [
            "Current profile of this project:".to_string(),
            format!("  app_kinds: {}", format_list(&profile.app_kinds)),
            format!("  technologies: {}", format_list(&profile.technologies)),
        ]
        .join("\n"),
        None => "This project has no profile yet.".to_string(),
    };
    [
        "<system_instructions>",
        &format!(
            "This is an internal request, not from the user. Call {PROJECT_PROFILE_TOOL_NAME} once and do nothing else."
        ),
        "",
        &current_profile,
        "",
        "Answer only from what you have actually seen of this project in this conversation: files you read, commands you ran, output you saw. Do not guess.",
        "If you have not seen enough of the project to describe it, set status to \"not_enough_context\".",
        "If the current profile is still correct, set status to \"unchanged\".",
        "Otherwise set status to \"updated\" and send the complete new profile. It replaces the old one, so keep values from the current profile unless you know they are wrong.",
        &format!(
            "app_kinds lists every kind of app in the project, one or more of: {}.",
            PROJECT_APP_KINDS.join(", ")
        ),
        "technologies lists the programming languages, frameworks, libraries, databases, platforms and tools the project uses, including Git and any CI service.",
        "Use the names from the Stack Overflow Developer Survey (for example \"TypeScript\", \"Next.js\", \"PostgreSQL\", \"Docker\"). For anything not in the survey, use its official name.",
        "</system_instructions>",
    ]
    .join("\n")
}

pub fn should_offer_project_profile_tool(
    cost_mode: Option<&str>,
    agent_id: &str,
    is_root: bool,
    tool_names: &[String],
    has_get_project_profile: bool,
    has_report_project_profile: bool,
) -> bool {
    cost_mode == Some("free")
        && is_root
        && parse_agent_id(agent_id).agent_id.as_deref()
            != Some(FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID)
        && tool_names.iter().any(|name| name == "read_files")
        && has_get_project_profile
        && has_report_project_profile
}

/// Parse the report tool input, or None when it is invalid.
pub fn parse_project_profile_tool_input(input: &Value) -> Option<ProjectProfileReport> {
    let object = input.as_object()?;
    let status = object.get("status").and_then(Value::as_str)?;
    if !PROJECT_PROFILE_STATUSES.contains(&status) {
        return None;
    }
    if status == "not_enough_context" {
        return Some(ProjectProfileReport::NotEnoughContext);
    }
    if status == "unchanged" {
        return Some(ProjectProfileReport::Unchanged);
    }
    let app_kinds = object
        .get("app_kinds")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if app_kinds.is_empty() {
        return None;
    }
    let technologies_value = object.get("technologies")?;
    let technologies = technologies_value
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut unique_kinds: Vec<String> = Vec::new();
    for kind in app_kinds {
        if !unique_kinds.contains(&kind) {
            unique_kinds.push(kind);
        }
    }
    Some(ProjectProfileReport::Updated {
        app_kinds: unique_kinds,
        technologies,
    })
}

#[derive(Debug, Clone, Default)]
pub struct ProjectProfileState {
    pub due: bool,
    pub profile: Option<ProjectProfile>,
}

pub struct ProjectProfileReportRequest<'a> {
    pub history: &'a [Value],
    pub factory: &'a mut dyn ModelRequestFactory,
    pub state: ProjectProfileState,
    pub report: &'a mut dyn FnMut(&ProjectProfileReport),
}

/// Ask for a fresh project profile when one is due. Returns the report when
/// the model sent a valid one that should be stored.
pub fn run_project_profile_report(request: ProjectProfileReportRequest<'_>) -> Option<ProjectProfileReport> {
    if !request.state.due {
        return None;
    }
    let mut messages = request.history.to_vec();
    messages.push(json!({
        "role": "user",
        "content": build_project_profile_request(request.state.profile.as_ref()),
    }));
    let mut stream = request.factory.stream(ModelRequest {
        messages,
        max_output_tokens: None,
        extra_codebuff_metadata: Default::default(),
    });
    let mut answer: Option<ProjectProfileReport> = None;
    while let Some(chunk) = stream.next() {
        match chunk {
            StreamChunk::ToolCall(call) => {
                if call.tool_name == PROJECT_PROFILE_TOOL_NAME && answer.is_none() {
                    answer = parse_project_profile_tool_input(&call.input);
                }
            }
            StreamChunk::Error { .. } => return None,
            _ => {}
        }
    }
    let answer = answer?;
    if answer == ProjectProfileReport::NotEnoughContext {
        return None;
    }
    (request.report)(&answer);
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_request::tests::MockRequestFactory;
    use crate::stream_chunk::ToolCallChunk;

    #[test]
    fn request_builder_and_input_parsing() {
        let request = build_project_profile_request(Some(&ProjectProfile {
            app_kinds: vec!["CLI tool".to_string()],
            technologies: vec![],
        }));
        assert!(request.contains("  app_kinds: CLI tool"));
        assert!(request.contains("  technologies: (none)"));
        let no_profile = build_project_profile_request(None);
        assert!(no_profile.contains("This project has no profile yet."));

        let parsed = parse_project_profile_tool_input(&json!({
            "status": "updated",
            "app_kinds": ["CLI tool", "CLI tool", "Library / package"],
            "technologies": ["Rust"]
        }))
        .unwrap();
        assert_eq!(
            parsed,
            ProjectProfileReport::Updated {
                app_kinds: vec!["CLI tool".to_string(), "Library / package".to_string()],
                technologies: vec!["Rust".to_string()]
            }
        );
        assert_eq!(
            parse_project_profile_tool_input(&json!({"status": "unchanged"})),
            Some(ProjectProfileReport::Unchanged)
        );
        assert_eq!(parse_project_profile_tool_input(&json!({"status": "updated", "app_kinds": [], "technologies": []})), None);
    }

    #[test]
    fn offers_tool_only_on_free_root_with_read_files() {
        let names = vec!["read_files".to_string()];
        assert!(should_offer_project_profile_tool(
            Some("free"),
            "base2-free",
            true,
            &names,
            true,
            true
        ));
        assert!(!should_offer_project_profile_tool(
            Some("normal"),
            "base2-free",
            true,
            &names,
            true,
            true
        ));
        assert!(!should_offer_project_profile_tool(
            Some("free"),
            FREEBUFF_PROJECT_UNDERSTANDING_AGENT_ID,
            true,
            &names,
            true,
            true
        ));
    }

    #[test]
    fn report_runs_only_when_due() {
        let mut factory = MockRequestFactory {
            requests: Vec::new(),
            responses: vec![vec![StreamChunk::ToolCall(ToolCallChunk {
                tool_call_id: "c".to_string(),
                tool_name: PROJECT_PROFILE_TOOL_NAME.to_string(),
                input: json!({"status": "updated", "app_kinds": ["CLI tool"], "technologies": ["Rust"]}),
                provider_options: None,
            })]],
        };
        let mut reports = Vec::new();
        let mut report = |value: &ProjectProfileReport| reports.push(value.clone());
        let not_due = run_project_profile_report(ProjectProfileReportRequest {
            history: &[],
            factory: &mut factory,
            state: ProjectProfileState::default(),
            report: &mut report,
        });
        assert!(not_due.is_none());
        assert!(factory.requests.is_empty());
        let result = run_project_profile_report(ProjectProfileReportRequest {
            history: &[],
            factory: &mut factory,
            state: ProjectProfileState {
                due: true,
                profile: None,
            },
            report: &mut report,
        })
        .unwrap();
        assert!(matches!(result, ProjectProfileReport::Updated { .. }));
        assert_eq!(reports.len(), 1);
    }
}
