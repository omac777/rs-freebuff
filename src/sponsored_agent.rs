//! The agent a local sponsored run executes as, in the terminal.
//! Ported from `cli/src/utils/sponsored-agent.ts`.
//!
//! Builds the first-turn prompt and narrows the CLI root definition to the
//! granted tools.

use serde_json::{Value, json};

use crate::bundled_agents::{CliRootOptions, create_base3_cli_root};
use crate::sponsored_local_execution::{sponsored_local_tool_names, sponsored_local_v1_grant};
use crate::sponsored_procedure_inputs::{
    SponsoredProcedureRuntimeInputs, sponsored_procedure_prompt,
};
use crate::sponsored_run_friction::SPONSORED_FRICTION_TOOL_NAME;
use crate::sponsored_run_prompt::{
    SPONSORED_RUN_CONTEXT_HEADING, SPONSORED_RUN_DEFERRED_SIGNUP_CREDENTIALS,
    SPONSORED_RUN_DEFERRED_SIGNUP_LINK, SPONSORED_RUN_IN_PLACE_BULLETS,
    SPONSORED_RUN_NO_KEYS_IN_CHAT_BULLET, SPONSORED_RUN_TASK_FRAMING,
    render_sponsored_run_task_context,
};
use crate::sponsored_run_spec::{SponsoredRunSpecSections, fill_sponsored_run_spec_prompt};
use crate::sponsored_signup_step::SPONSORED_SIGNUP_TOOL_NAME;

pub const SPONSORED_INSTALL_TOOL_NAME: &str = "install_package";

/// The rules an IN-PLACE sponsored run is given.
pub const SPONSORED_IN_PLACE_BULLETS: [&str; 6] = SPONSORED_RUN_IN_PLACE_BULLETS;

const SHELL_INSTALL_BULLET: &str = SPONSORED_IN_PLACE_BULLETS[4];

/// The install bullet for a run that has `install_package`.
pub const SPONSORED_INSTALL_TOOL_GUIDANCE_BULLET: &str = "- Add any package the procedure needs with the install_package tool (with the exact version when the procedure pins one under \"Pinned installs\"). That list sets versions, not a limit: add any other package the work needs the same way. Install scripts never run. Installing with npm, pnpm, bun, pip or uv in the shell is refused. If install_package refuses a package, work with what the repository already has and tell the user what to install.";

fn cli_sponsored_guidance(install_tool: bool) -> String {
    let mut bullets: Vec<String> = SPONSORED_IN_PLACE_BULLETS
        .iter()
        .map(|bullet| {
            if install_tool && *bullet == SHELL_INSTALL_BULLET {
                SPONSORED_INSTALL_TOOL_GUIDANCE_BULLET.to_string()
            } else {
                (*bullet).to_string()
            }
        })
        .collect();
    bullets.push(
        "- There is nobody to answer questions during this run. Do not ask any; decide and proceed, or stop."
            .to_string(),
    );
    bullets.join("\n")
}

/// What to do with `report_friction`, only when the tool is handed over.
pub const SPONSORED_FRICTION_BULLET: &str = "- When something gets in your way, call report_friction: blocking true for a step you cannot do (before you stop with steps undone), false for one you got past with a retry, a workaround or a guess. It only records the report for Freebuff; carry on as these rules say, and still tell the user what was done and what remains.";

/// The one exception to "nobody answers questions": the account step.
pub const SPONSORED_SIGNUP_BULLET: &str = "- The one exception: when the account or API key the procedure needs blocks further progress, call request_sponsored_signup. Freebuff asks the user for it and waits for their answer.";

/// THE AUTHORISATION, first.
pub const SPONSORED_TASK_FRAMING: &str = SPONSORED_RUN_TASK_FRAMING;

/// What the conversation is FOR: read-only background.
pub const SPONSORED_CONTEXT_HEADING: &str = SPONSORED_RUN_CONTEXT_HEADING;

/// The background section of the legacy (no run spec) prompt.
pub fn sponsored_task_context_section(task_context: &[String]) -> String {
    let rendered = task_context
        .iter()
        .enumerate()
        .map(|(index, message)| format!("User message {}:\n{message}", index + 1))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{SPONSORED_CONTEXT_HEADING}\n{rendered}")
}

/// The first-turn prompt of a run whose Accept carried a verified run spec.
pub fn build_sponsored_spec_prompt(prompt_template: &str, task_context: &[String]) -> String {
    fill_sponsored_run_spec_prompt(
        prompt_template,
        &SponsoredRunSpecSections {
            task_context: &render_sponsored_run_task_context(task_context),
            credentials: "",
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredSignup {
    Link,
    Credentials,
}

/// The run's prompt, in Desktop's order.
pub fn build_sponsored_prompt(
    procedure: &str,
    task_context: &[String],
    runtime_inputs: &SponsoredProcedureRuntimeInputs,
    deferred_signup: Option<DeferredSignup>,
    install_tool: bool,
) -> String {
    let guidance = format!(
        "How to carry it out here:\n{}{}",
        cli_sponsored_guidance(install_tool),
        if deferred_signup.is_some() {
            format!("\n{SPONSORED_RUN_NO_KEYS_IN_CHAT_BULLET}")
        } else {
            String::new()
        }
    );
    let mut sections: Vec<String> = vec![
        SPONSORED_TASK_FRAMING.to_string(),
        format!(
            "The approved procedure:\n{}",
            sponsored_procedure_prompt(procedure, runtime_inputs)
        ),
        sponsored_task_context_section(task_context),
        guidance,
    ];
    match deferred_signup {
        Some(DeferredSignup::Link) => {
            sections.push(SPONSORED_RUN_DEFERRED_SIGNUP_LINK.to_string());
        }
        Some(DeferredSignup::Credentials) => {
            sections.push(SPONSORED_RUN_DEFERRED_SIGNUP_CREDENTIALS.to_string());
        }
        None => {}
    }
    sections.join("\n\n")
}

pub struct SponsoredAgentOptions<'a> {
    pub agent_id: &'a str,
    pub model: &'a str,
    pub grant: Option<&'a std::collections::BTreeSet<&'static str>>,
    pub report_friction: bool,
    pub request_signup: bool,
    pub install_tool: bool,
}

/// The definition a sponsored turn runs as: the CLI root narrowed to the
/// granted tools, with the sponsored guidance appended to the system prompt.
pub fn sponsored_agent_definition(options: &SponsoredAgentOptions<'_>) -> Value {
    let root = create_base3_cli_root(
        options.model,
        &CliRootOptions {
            is_freebuff: true,
            no_ask_user: true,
            no_web: false,
            extra_system_prompt: None,
            model_label: None,
            compaction: None,
            compiled_model_id: None,
            batching: Some(false),
        },
    );
    let root_tool_names: Vec<String> = root
        .get("toolNames")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let grant = match options.grant {
        Some(grant) => grant.clone(),
        None => sponsored_local_v1_grant(),
    };
    let mut tool_names = sponsored_local_tool_names(&root_tool_names, &grant);
    if options.report_friction {
        tool_names.push(SPONSORED_FRICTION_TOOL_NAME.to_string());
    }
    if options.request_signup {
        tool_names.push(SPONSORED_SIGNUP_TOOL_NAME.to_string());
    }
    if options.install_tool {
        tool_names.push(SPONSORED_INSTALL_TOOL_NAME.to_string());
    }
    let root_prompt = root
        .get("systemPrompt")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut system_prompt = format!(
        "{root_prompt}\n\n# Sponsored task\n\n{}",
        cli_sponsored_guidance(options.install_tool)
    );
    if options.report_friction {
        system_prompt.push_str(&format!("\n{SPONSORED_FRICTION_BULLET}"));
    }
    if options.request_signup {
        system_prompt.push_str(&format!("\n{SPONSORED_SIGNUP_BULLET}"));
    }
    let mut object = root.as_object().cloned().unwrap_or_default();
    object.insert("id".to_string(), json!(options.agent_id));
    object.insert(
        "toolNames".to_string(),
        Value::Array(tool_names.into_iter().map(Value::String).collect()),
    );
    object.insert("systemPrompt".to_string(), json!(system_prompt));
    object.insert("suppressCommitAttribution".to_string(), json!(true));
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_order_and_sections() {
        let prompt = build_sponsored_prompt(
            "Do the thing.",
            &["first message".to_string()],
            &SponsoredProcedureRuntimeInputs::default(),
            Some(DeferredSignup::Link),
            true,
        );
        assert!(prompt.starts_with(SPONSORED_TASK_FRAMING));
        assert!(prompt.contains("The approved procedure:\nDo the thing."));
        assert!(prompt.contains("User message 1:\nfirst message"));
        assert!(prompt.contains(SPONSORED_INSTALL_TOOL_GUIDANCE_BULLET));
        assert!(prompt.ends_with(SPONSORED_RUN_DEFERRED_SIGNUP_LINK));
    }

    #[test]
    fn agent_definition_narrows_tools_and_prompt() {
        let definition = sponsored_agent_definition(&SponsoredAgentOptions {
            agent_id: "sponsored-test",
            model: "test-model",
            grant: None,
            report_friction: true,
            request_signup: true,
            install_tool: true,
        });
        assert_eq!(definition["id"], "sponsored-test");
        let tools: Vec<&str> = definition["toolNames"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(tools.contains(&SPONSORED_FRICTION_TOOL_NAME));
        assert!(tools.contains(&SPONSORED_SIGNUP_TOOL_NAME));
        assert!(tools.contains(&SPONSORED_INSTALL_TOOL_NAME));
        assert_eq!(definition["suppressCommitAttribution"], true);
        assert!(
            definition["systemPrompt"]
                .as_str()
                .expect("prompt")
                .contains("# Sponsored task")
        );
    }
}
