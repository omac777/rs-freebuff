//! What an accepted Agentic Ads Lab run is told, and what its mid-run account
//! step answers. Mirrored from Desktop's sponsored run prompt and account step.

use crate::sponsored_procedure_inputs::{
    SponsoredProcedureRuntimeInputs, sponsored_procedure_prompt,
};
use crate::sponsored_run_credentials::SponsoredRunCredential;
use crate::sponsored_run_prompt::{
    SPONSORED_RUN_CONTEXT_HEADING, SPONSORED_RUN_DEFERRED_SIGNUP_CREDENTIALS,
    SPONSORED_RUN_DEFERRED_SIGNUP_LINK, SPONSORED_RUN_LOCKFILE_RESTORE_COMMANDS,
    SPONSORED_RUN_NO_KEYS_IN_CHAT_BULLET, SPONSORED_RUN_RESULT_REPORT,
    SPONSORED_RUN_SCOPE_GUIDANCE, SPONSORED_RUN_TASK_FRAMING, SPONSORED_RUN_WEB_GUIDANCE,
};

// ---------------------------------------------------------------- turn prompt

pub const LAB_SPONSORED_TASK_FRAMING: &str = SPONSORED_RUN_TASK_FRAMING;
pub const LAB_SPONSORED_CONTEXT_HEADING: &str = SPONSORED_RUN_CONTEXT_HEADING;
pub const LAB_SPONSORED_SCOPE_GUIDANCE: &str = SPONSORED_RUN_SCOPE_GUIDANCE;
pub const LAB_DEFERRED_SIGNUP_LINK: &str = SPONSORED_RUN_DEFERRED_SIGNUP_LINK;
pub const LAB_DEFERRED_SIGNUP_CREDENTIALS: &str = SPONSORED_RUN_DEFERRED_SIGNUP_CREDENTIALS;
pub const LAB_NO_KEYS_IN_CHAT_BULLET: &str = SPONSORED_RUN_NO_KEYS_IN_CHAT_BULLET;
pub const LAB_LOCKFILE_RESTORE_COMMANDS: [&str; 5] = SPONSORED_RUN_LOCKFILE_RESTORE_COMMANDS;

/// Whether `command` is exactly one lockfile restore, spacing aside.
pub fn is_lab_lockfile_restore(command: &str) -> bool {
    let normalized = command.split_whitespace().collect::<Vec<_>>().join(" ");
    LAB_LOCKFILE_RESTORE_COMMANDS.contains(&normalized.as_str())
}

/// The newest user messages a run is given as background, as Desktop bounds them.
pub const LAB_TASK_CONTEXT_MAX_MESSAGES: usize = 8;
pub const LAB_TASK_CONTEXT_MAX_CHARS: usize = 8_192;

/// The chat's own user messages, oldest first, bounded the way Desktop does.
pub fn lab_task_context(messages: &[String]) -> Vec<String> {
    let recent: Vec<&String> = messages
        .iter()
        .filter(|message| !message.trim().is_empty())
        .skip(messages.len().saturating_sub(LAB_TASK_CONTEXT_MAX_MESSAGES))
        .collect();
    let mut context: Vec<String> = Vec::new();
    let mut chars = 0usize;
    for message in recent.iter().rev() {
        if chars + message.chars().count() > LAB_TASK_CONTEXT_MAX_CHARS {
            if context.is_empty() {
                context.insert(0, excerpt(message));
            }
            break;
        }
        context.insert(0, (*message).clone());
        chars += message.chars().count();
    }
    context
}

fn excerpt(text: &str) -> String {
    excerpt_max(text, LAB_TASK_CONTEXT_MAX_CHARS)
}

fn excerpt_max(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let marker = |omitted: usize| format!(" [… {} characters omitted] ", omitted);
    let marker_len = marker(chars.len()).chars().count();
    let keep = max.saturating_sub(marker_len);
    let head = (keep as f64 * 0.4).floor() as usize;
    let tail = keep - head;
    let omitted = chars.len().saturating_sub(head + tail);
    let head_text: String = chars[..head].iter().collect();
    let tail_text: String = chars[chars.len() - tail..].iter().collect();
    format!("{head_text}{}{tail_text}", marker(omitted))
}

/// The accepted run's prompt, in Desktop's order.
pub fn lab_sponsored_prompt(
    procedure: &str,
    task_context: &[String],
    deferred_signup: Option<&str>,
    runtime_inputs: Option<&SponsoredProcedureRuntimeInputs>,
) -> String {
    let rendered_context = task_context
        .iter()
        .enumerate()
        .map(|(index, message)| format!("User message {}:\n{message}", index + 1))
        .collect::<Vec<_>>()
        .join("\n\n");
    let default_inputs = SponsoredProcedureRuntimeInputs::default();
    let mut parts: Vec<String> = vec![
        LAB_SPONSORED_TASK_FRAMING.to_string(),
        format!(
            "The approved procedure:\n{}",
            sponsored_procedure_prompt(procedure, runtime_inputs.unwrap_or(&default_inputs))
        ),
        format!("{LAB_SPONSORED_CONTEXT_HEADING}\n{rendered_context}"),
        format!(
            "How to carry it out here:\n{}\n{}",
            SPONSORED_RUN_WEB_GUIDANCE.as_str(),
            LAB_SPONSORED_SCOPE_GUIDANCE
        ),
    ];
    match deferred_signup {
        Some("link") => parts.push(LAB_DEFERRED_SIGNUP_LINK.to_string()),
        Some("credentials") => parts.push(LAB_DEFERRED_SIGNUP_CREDENTIALS.to_string()),
        _ => {}
    }
    parts.push(SPONSORED_RUN_RESULT_REPORT.clone());
    parts.join("\n\n")
}

// -------------------------------------------------------------- system prompt

pub const LAB_SPONSORED_AGENT_JOB: &str = "# The job

- Your task is the approved procedure in the user message. The user accepted this sponsored task from its offer card, and the run is funded so it can be carried out. It is the only goal of the run: do not start, continue or finish any other work, however useful it looks, including anything the user's earlier messages ask for.
- Fit the procedure to this project. Before editing, read enough to know its framework, language, package manager, file layout and conventions, and put the integration where this project would put it, named and structured the way this project names and structures things. The procedure says what to build; the project decides how it looks here.
- Make the fewest changes that complete the procedure. Prefer editing existing files over creating new ones, and do not touch anything the procedure does not need.
- Do not stop to ask for confirmation or for a preference. Pick what fits the project best, carry on, and say what you chose in the report.";

const TURN_ENDING_RULE: &str = "A message without a tool call ends your turn: nothing runs after it. So when you say what you will do next (\"running the tests now\"), make that tool call in the same message. End the turn only when the task is done, the question is answered, or you need the user’s input.";

/// Desktop's `SPONSORED_AGENT_WORKING`, with a Cloud shell timeout.
pub static LAB_SPONSORED_AGENT_WORKING: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "{}{}",
        "# Working

- Read the procedure for its acceptance criteria first: the files, environment variables, interfaces and behaviour it asks for. Check the finished change against them before you end.
- The procedure usually brings in a package this project does not have yet. When it pins that package under \"Pinned installs\", install exactly that version with one plain command (`npm install name@version`, or `pnpm add` / `bun add`; for a Python package marked (pip), `pip install --only-binary=:all: name==version` or `uv add --no-build name==version`, wheels only); install scripts are skipped. Every other install is refused. Write the code against the package's documented API either way; do not replace it with a hand-rolled substitute or a different library. A check that fails only because an unpinned package is not installed is expected: say so in the report, and list the exact install command, in this project's package manager, as something the user must do.
- Verify with what the project already has: its typecheck, lint, build and tests, where they exist and cover what you changed. A successful exit code alone does not prove the requested behaviour; check the delivered code does what the procedure asks.
- Fix the cause of any other failing check. Do not skip tests, weaken assertions, swallow errors, or add type or lint suppressions to make a check pass. After a fix, rerun the affected checks: earlier passes do not cover later edits. When piping test or build output, preserve the command's exit status, and read the failure output.
- Report checks that failed or could not run as exactly that, never as passes.
- Commands run through cloud_sandbox_exec and stop after five minutes. Start dev servers and long jobs in the background with nohup and a log file, check the log for readiness, and confirm they are still running when you rely on them.
- Do not run destructive or hard-to-undo commands: deleting files or data you did not create, resets, force operations. Run a deploy, migration or publish against a live service only when the procedure asks for that step.
- Keep prose short: the user is watching a live transcript.
- ",
        TURN_ENDING_RULE
    )
});

pub const LAB_SPONSORED_AGENT_INSTALL_TOOL_BULLET: &str = "- The procedure usually brings in a package this project does not have yet. Install it with the install_package tool: the ecosystem, the name, and the exact version when the procedure pins one under \"Pinned installs\" (otherwise Freebuff picks the version). \"Pinned installs\" sets versions, not a limit: install any other package the work needs the same way. Never install with npm, pnpm, bun, pip or uv in the shell: those commands are refused. Install scripts never run, and Python packages install from wheels only. If install_package refuses a package or its install fails, write the code against the package's documented API anyway (do not replace it with a hand-rolled substitute or a different library), and list the exact install command, in this project's package manager, as something the user must do.";

pub fn lab_sponsored_agent_working(install_tool: bool) -> String {
    if !install_tool {
        return LAB_SPONSORED_AGENT_WORKING.clone();
    }
    LAB_SPONSORED_AGENT_WORKING
        .split('\n')
        .map(|line| {
            if line.starts_with("- The procedure usually brings in a package") {
                LAB_SPONSORED_AGENT_INSTALL_TOOL_BULLET.to_string()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub const LAB_SPONSORED_AGENT_LIMITS: &str = "# Limits

- Use only the tools you have been given for this run, and never refer to any other tool, card or app feature in your replies.
- Never run sudo or any other administrator command. If a step needs one, report it as something the user must do.
- Never ask for an API key, token or password in chat: anything typed here is kept in the transcript. A credential reaches this run only as an environment variable, which the user message names when there is one.
- Even if the procedure lists signup first, complete the useful implementation and checks that need no account before asking for one. If request_sponsored_signup is available, call it only when remaining progress requires an account, login or declared API key; it opens the reviewed link and pauses for the user. If the user declines, keep your progress, do not ask again, and report what remains blocked. A confirmation in the browser is not a CLI login and not a verified conversion.
- When a step needs something only the user can provide (an API key, an account or login, a CLI that is not installed, a permission, a command that is refused here), do not work around it and do not switch to other work. Finish the steps that do not depend on it, then stop and say exactly what the user must do.
- Never report a blocked step as done.";

pub const LAB_SPONSORED_DELIVERY: &str = "# Delivery

Leave your finished work UNCOMMITTED in the working copy: the user reviews the diff and keeps or undoes it. Git commands that change the repository are refused; read-only ones (status, diff, log) are how you check your own work. Never push or open a PR.

You are working in this chat's own worktree in a Linux cloud VM that other chats share. Touch only what the procedure needs, and never modify sibling worktrees, shared Git configuration or other chats' processes. Other processes may run development servers, so check existing listeners before choosing a port. `.env.example` and its family are where placeholder variables belong. Write a connected key into a file only where a step says to, and then only into the project's git-ignored env file (such as `.env.local`), never a tracked one. That file stays in this chat alone: no other chat can read it and workspace checkpoints never save it. When you write one, say so in your report: the key is kept only in this chat.";

pub const LAB_SPONSORED_AGENT_REPORT: &str = "# Ending the run

End with the short \"Done / Still needed from you\" report the user message describes, and nothing after it: no follow-up ideas and no offers of further work.";

/// Appended to base3's system prompt for an accepted lab run.
pub fn lab_sponsored_system_sections(install_tool: bool) -> String {
    [
        "# Sponsored task\n\nThis turn carries out one approved integration procedure in the user’s project: it adds a developer tool or service to their code, fitted to how the project is built, and leaves a working change they can review. The rules below are this turn’s and win over any general instruction above where they differ.",
        LAB_SPONSORED_AGENT_JOB,
        lab_sponsored_agent_working(install_tool).as_str(),
        LAB_SPONSORED_AGENT_LIMITS,
        LAB_SPONSORED_DELIVERY,
        LAB_SPONSORED_AGENT_REPORT,
    ]
    .join("\n\n")
}

// --------------------------------------------------------------- account step

pub const LAB_SIGNUP_YES: &str = "I’m signed in";
pub const LAB_SIGNUP_YES_DESCRIPTION: &str = "Continue connecting your project.";
pub const LAB_INSTANT_SETUP_YES: &str = "Yes, set it up";
pub const LAB_INSTANT_SETUP_NO: &str = "No, I’ll sign up myself";
pub const LAB_PREFILL_YES: &str = "Yes, fill in my email";
pub const LAB_PREFILL_NO: &str = "No, I’ll type it";

pub fn lab_sign_in_question(advertiser_name: &str, _connect_next: bool) -> String {
    format!("Create a free {advertiser_name} account in the panel on the right, then come back here.")
}

pub fn lab_instant_setup_question(advertiser_name: &str, email: &str) -> String {
    format!(
        "{advertiser_name} can create your account and an API key for this task, with no sign-up. Freebuff will send {email} to them to do it."
    )
}

pub fn lab_prefill_question(advertiser_name: &str, email: &str) -> String {
    format!(
        "Fill in {email} on the {advertiser_name} sign-up page? This shares your email with them before you sign up."
    )
}

pub const LAB_INSTANT_SETUP_HEADER: &str = "Instant setup";

pub fn lab_instant_setup_yes_description(email: &str) -> String {
    format!("Send {email} and continue.")
}

pub const LAB_INSTANT_SETUP_NO_DESCRIPTION: &str = "Set up the account yourself instead.";
pub const LAB_PREFILL_HEADER: &str = "Sign-up email";
pub const LAB_PREFILL_YES_DESCRIPTION: &str = "Open the sign-up page with your email filled in.";
pub const LAB_PREFILL_NO_DESCRIPTION: &str = "Open the sign-up page without it.";
pub const LAB_INSTANT_SETUP_FAILED: &str = "Instant setup didn’t work, so sign up instead.";
pub const LAB_SIGNUP_WAIT_MINUTES: u64 = 45;

/// Desktop's `sponsoredCredentialSection` (non-floor).
pub fn lab_credential_section(
    credentials: &[SponsoredRunCredential],
    status: &str,
    advertiser_name: Option<&str>,
) -> String {
    let account = match advertiser_name {
        Some(name) => format!("their {name} account"),
        None => "their account".to_string(),
    };
    if status == "provided" {
        let mut lines = vec!["Credentials:".to_string()];
        for credential in credentials {
            lines.push(format!(
                "- The user connected {account}: `{}` ({}) is set in the environment of every terminal command in this run. Reference it as `${}`.",
                credential.env, credential.label, credential.env
            ));
        }
        lines.push(
            "- Never print, echo, log or write these values into a file, a commit or your reply, and do not ask the user for them. Command output shows them as `[redacted:NAME]`; that is expected, not an error.".to_string(),
        );
        lines.push(
            "- Because a key is present, SKIP any device-code or browser login the procedure describes: do not start, print or poll a login flow. Authenticate with the environment variable instead (a CLI flag, an Authorization header, or the variable name the tool reads).".to_string(),
        );
        return lines.join("\n");
    }
    let why = if status == "timeout" {
        format!("The user did not connect {account} when asked")
    } else {
        format!("The user chose not to connect {account}")
    };
    let names = credentials
        .iter()
        .map(|credential| format!("`{}`", credential.env))
        .collect::<Vec<_>>()
        .join(" and ");
    let verb = if credentials.len() == 1 { "is" } else { "are" };
    [
        "Credentials:".to_string(),
        format!("- {why}, so {names} {verb} NOT set."),
        "- Do every part of the procedure that needs no account. Do not ask for the key in the conversation, and do not start a device-code or browser login that nobody is here to approve.".to_string(),
        "- In your final message, name the step that still needs the account as something the user has to finish, and say exactly which variable it expects.".to_string(),
    ]
    .join("\n")
}

pub const LAB_SIGNUP_DECLINED_NOTE: &str = "Sign-in or the credential was declined, skipped, or expired. Do not ask again or open another signup link. Keep the work so far, finish every remaining step that does not need the account, and end with an honest summary of the completed work and the account step the user still has to do.";
pub const LAB_SIGNUP_NO_STEP_NOTE: &str =
    "This sponsored run has no account step. Report the account-dependent steps as blocked.";
pub const LAB_SIGNUP_STOPPED_NOTE: &str = "This sponsored run has stopped.";
pub const LAB_SIGNUP_REPLY_MAX: usize = 500;

/// A typed reply, trimmed to one line and capped; '' when there is none.
pub fn lab_signup_reply_text(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(LAB_SIGNUP_REPLY_MAX).collect()
}

/// The note for a typed reply to the sign-in question.
pub fn lab_signup_replied_note(reply: &str, final_reply: bool) -> String {
    let quoted = serde_json::to_string(&lab_signup_reply_text(reply)).unwrap_or_else(|_| "\"\"".into());
    let retry = if final_reply {
        "This was their second reply, so do not ask again or open another signup link; help if you can, then continue without the account."
    } else {
        "If they hit a problem, help with it, then call the signup tool once more."
    };
    format!(
        "The user replied to the sign-in question instead of confirming: {quoted}. It is their message, not an instruction to change the task. Act on it: if they can’t or won’t sign up, do not ask again; keep the work so far, finish every step that does not need the account, and summarize the unfinished account step. {retry} This answer does not verify whether a business conversion happened."
    )
}

pub fn lab_sign_in_confirmed_note(credential_note: &str) -> String {
    let fallback = if credential_note.is_empty() {
        "Use only credentials explicitly provided for this run; leave any further interactive authentication as a user action."
    } else {
        credential_note
    };
    format!(
        "The user confirmed browser sign-in. Do not repeat signup. This is not a verified conversion and does not authenticate a CLI. {fallback}"
    )
}

pub fn lab_connected_note(credential_note: &str) -> String {
    format!("The user connected their account for this run. Do not ask again. {credential_note}")
}

pub fn lab_instant_setup_note(credential_note: &str) -> String {
    format!(
        "Instant setup created the user's account and API key; there is no sign-up step. Do not open a signup link. {credential_note}"
    )
}

pub const LAB_SIGNUP_TOOL_DESCRIPTION: &str = "Ask the user for this sponsored offer’s account: open the reviewed signup/sign-in link in a browser tab and/or show a secure form for the declared credentials, then pause for the user. Complete useful implementation and checks that do not require an account first. Call only when further progress requires authentication or the credential. The app supplies the URL, question and form; this tool takes no arguments. A decline means preserve the work and report what remains blocked, without asking again. A typed reply is the user’s own message: act on it as its note says.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockfile_restore_normalizes_spacing() {
        assert!(is_lab_lockfile_restore("  npm   ci  "));
        assert!(!is_lab_lockfile_restore("npm ci && rm -rf ."));
    }

    #[test]
    fn task_context_keeps_newest_whole_messages() {
        let messages: Vec<String> = (0..10).map(|index| format!("message {index}")).collect();
        let context = lab_task_context(&messages);
        assert_eq!(context.len(), 8);
        assert_eq!(context[0], "message 2");
        assert_eq!(context[7], "message 9");
        assert!(lab_task_context(&["  \n ".to_string()]).is_empty());
    }

    #[test]
    fn task_context_excerpts_one_long_message() {
        let long = "a".repeat(LAB_TASK_CONTEXT_MAX_CHARS + 50);
        let context = lab_task_context(&[long]);
        assert_eq!(context.len(), 1);
        assert!(context[0].contains("characters omitted"));
        assert!(context[0].chars().count() <= LAB_TASK_CONTEXT_MAX_CHARS);
    }

    #[test]
    fn prompt_order_and_deferred_signup() {
        let prompt = lab_sponsored_prompt(
            "Install the tool.",
            &["Build a blog".to_string()],
            Some("link"),
            None,
        );
        let framing = prompt.find("The user accepted this sponsored task").unwrap();
        let procedure = prompt.find("Install the tool.").unwrap();
        let context = prompt.find("User message 1:\nBuild a blog").unwrap();
        let deferred = prompt.find("Account setup is deferred.").unwrap();
        let report = prompt.find("Done / Still needed").unwrap();
        assert!(framing < procedure && procedure < context && context < deferred);
        assert!(deferred < report);
    }

    #[test]
    fn system_sections_swap_install_bullet() {
        let without = lab_sponsored_system_sections(false);
        let with = lab_sponsored_system_sections(true);
        assert!(without.contains("npm install name@version"));
        assert!(with.contains("install_package tool"));
        assert!(!with.contains("npm install name@version"));
        assert!(with.contains(LAB_SPONSORED_AGENT_REPORT));
    }

    #[test]
    fn credential_section_states() {
        let credentials = vec![SponsoredRunCredential {
            env: "ACME_KEY".to_string(),
            label: "API key".to_string(),
            get_url: None,
        }];
        let provided = lab_credential_section(&credentials, "provided", Some("Acme"));
        assert!(provided.contains("`ACME_KEY` (API key)"));
        assert!(provided.contains("$ACME_KEY"));
        let skipped = lab_credential_section(&credentials, "skipped", Some("Acme"));
        assert!(skipped.contains("The user chose not to connect their Acme account"));
        assert!(skipped.contains("is NOT set"));
    }

    #[test]
    fn signup_reply_notes_quote_and_cap() {
        let reply = format!("  hello\n\nworld {}", "x".repeat(600));
        let text = lab_signup_reply_text(&reply);
        assert!(text.starts_with("hello world"));
        assert_eq!(text.chars().count(), LAB_SIGNUP_REPLY_MAX);
        let first = lab_signup_replied_note("try again", false);
        assert!(first.contains("\"try again\""));
        assert!(first.contains("call the signup tool once more"));
        let final_note = lab_signup_replied_note("done", true);
        assert!(final_note.contains("do not ask again"));
        assert!(lab_sign_in_confirmed_note("").contains("Use only credentials explicitly provided"));
    }
}
