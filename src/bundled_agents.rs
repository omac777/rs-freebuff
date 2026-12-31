//! Bundled base3 CLI agent templates and Freebuff model-to-agent selection,
//! ported from `agents/base3.ts`, `agents/base3-free-*.ts`,
//! `common/src/constants/compaction-policy.ts`,
//! `common/src/constants/agent-work-style.ts`,
//! `common/src/constants/base3-step-prompt.ts`,
//! `common/src/constants/turn-ending-rule.ts`, and
//! `common/src/constants/freebuff-models.ts` (the parts the roots use).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::agent_template::{AgentTemplate, LocalAgentTemplates};
use crate::mcp_config::{default_mcp_config_dirs, load_mcp_config};

pub const FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID: &str = "deepseek/deepseek-v4-flash";
pub const FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID: &str = "deepseek/deepseek-v4-pro";
pub const FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID: &str = "deepseek/deepseek-v4-flash-fast";
pub const FREEBUFF_MINIMAX_M3_MODEL_ID: &str = "minimax/minimax-m3";
pub const FREEBUFF_MIMO_V25_MODEL_ID: &str = "mimo/mimo-v2.5";
pub const FREEBUFF_MIMO_V26_PRO_MODEL_ID: &str = "mimo/mimo-v2.6-pro";
pub const FREEBUFF_GPT_5_6_LUNA_MODEL_ID: &str = "openai/gpt-5.6-luna";
pub const FREEBUFF_GPT_6_LUNA_MODEL_ID: &str = "openai/gpt-6-luna";
pub const FREEBUFF_GPT_61_SOL_MODEL_ID: &str = "openai/gpt-6.1-sol";
pub const FREEBUFF_GPT_61_TERRA_MODEL_ID: &str = "openai/gpt-6.1-terra";
pub const FREEBUFF_GEMINI_4_ARGON_MODEL_ID: &str = "google/gemini-4-argon";
pub const FREEBUFF_FABLE_5_1_MODEL_ID: &str = "anthropic/claude-fable-5.1";
pub const FREEBUFF_GEMINI_38_FLASH_MODEL_ID: &str = "google/gemini-3.8-flash";
pub const FREEBUFF_GLM_V52_MODEL_ID: &str = "z-ai/glm-5.2";
pub const FREEBUFF_GLM_V53_FLASH_MODEL_ID: &str = "z-ai/glm-5.3-flash";
pub const FREEBUFF_OX_ALPHA_MODEL_ID: &str = "stealth/ox-alpha";
pub const FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID: &str = "stealth/space-bunny-alpha";
pub const FREEBUFF_SOLAR_PRO_4_MODEL_ID: &str = "upstage/solar-pro4";
pub const FREEBUFF_SOLAR_MINI_4_MODEL_ID: &str = "upstage/solar-mini4";
pub const FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID: &str = "meta/muse-spark-1.2-contributor";
pub const FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID: &str = "meta/muse-spark-1.3-contributor";
pub const DEFAULT_FREEBUFF_MODEL_ID: &str = FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID;
pub const FREEBUFF_BASE3_FAST_AGENT_ID: &str = "base3-fast-free-deepseek-flash";
pub const FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID: &str = "base3-free-catalog";

const BASE3_FREEBUFF_OPENING: &str = "You are Buffy, the coding agent behind Freebuff.";
const TURN_ENDING_RULE: &str = "A message without a tool call ends your turn: nothing runs after it. So when you say what you will do next (\"running the tests now\"), make that tool call in the same message. End the turn only when the task is done, the question is answered, or you need the user’s input.";
const TURN_ENDING_NOTE: &str = "<system>Do not reply with a status line or an announcement of your next step. If the message above needs work, your response must call the tools that do it; a response without a tool call ends your turn and nothing runs after it. If it needs no work, or asks only for an answer, explanation or plan, give it here in full.</system>";
const BASE3_WRITING_TURN_PROMPT: &str = "When you write to the user: write in the language the user writes in, and keep it brief and straightforward (in English, use simple English, ASD-STE100). Use short sentences, common words and the active voice, one idea per sentence. Do not use jargon or terms the user did not use without saying what they mean.";
const BASE3_BATCHING_STEP_PROMPT: &str = "Work in batches: make every tool call you already can in this response. Send all the searches you can think of together. Read every file worth reading in one read_files call. Search and read with code_search, glob and read_files, not grep, cat or ls in the terminal. Make all the edits you know, and run their checks in this same response as one command. When every part of the request is done and checked, write the final message instead. Keep your thinking short.";
const BATCHING_GUIDANCE: &str = r###"# Work in batches

Each response is a round trip, so do as much as you can in each one. Batching is about fewer round trips, never about doing less: do every part of the request and verify it.

- Make every tool call that does not need another call's result in the same response.
- Search: send every code_search and glob you can think of together (the names, strings and paths it could be under), not one search per response.
- Read: read every file that looks relevant in one read_files call, often 5 to 15 of them. Read more only when a result points to a specific file.
- Explore with code_search, glob, list_directory and read_files, not ls, cat, grep and find in the terminal: they take many patterns or paths per call, and each lone terminal command is a round trip of its own.
- Edit: make all the edits you already know in one response.
- Check: run the checks in the same response as your last edits, as one command that runs every check the change needs (for example the typecheck and the tests that cover it) and echoes each exit status. Do not pipe it into head or tail."###;
const GRAVITY_GUIDANCE: &str = "- **Third-party services:** When the task needs a service (database, auth, payments, email, hosting, storage, AI, analytics, search and so on), call gravity_index early, before you write the code, even if the user did not ask. Do not pick a service from memory. Skip services the project already uses. When the user has picked a provider the project does not use yet, use it; a gravity_index search for it can still give its setup steps and setup link.";
const SKILL_DISCOVERY_GUIDANCE: &str = "- **Install skills:** Find community skills with `npx skills find <query>`. Install one with `npx skills add <owner/repo> --skill <name> --yes`, then load it with the `skill` tool. They are not checked, so ask the user before you install one.";
const WORKSPACE_QUESTION_GUIDANCE: &str = "Ask the user only when you cannot continue without information that you cannot find yourself. Otherwise make a reasonable choice, say it, and continue. Do not ask for permission to do work the user already asked for.";

fn agent_messages_guidance(turn_ending_rule: &str, todos: bool) -> String {
    format!(
        r###"# Messages

- {turn_ending_rule}
- For a task with several steps, say your plan in one sentence first. After that, write one or two sentences only when the plan changes, a new phase starts, or you are blocked. Write them as text in the same message as the next tool call. Do not describe each tool call. For a quick task, give only the final answer.
- When the work is done, finish all tool calls{}, then write the final message. It must stand alone: when the turn ends, the user sees only that message."###,
        if todos { " (and the last to-do)" } else { "" }
    )
}

fn agent_checks_guidance(website: bool) -> String {
    let website_section = if website {
        "\nFor a website or app, the check is: one build or typecheck passes, the dev server starts, and you show the preview.\n"
    } else {
        ""
    };
    format!(
        r###"# Checks

Run the smallest check that covers the change: one compile, typecheck or build. Run a focused existing test only to check changed logic or a suspected regression. For a text or style edit, reading the change can be enough. When the check passes, stop.
{website_section}
Do more only when the user or the project instructions ask for it, or a specific failure or risk in the changed behavior needs it. Unless asked, do not:
- run broad test suites, audits, or browser and end-to-end tests
- write tests or test scripts for a routine change
- take screenshots, click through pages, or try each screen size, link or route
- read back files you wrote, or run a passed check again

A request for screenshots is a visual review, not a request to test every interaction.

When a check fails, fix the cause. Do not skip tests, weaken assertions or hide errors to make it pass. Then run only that check again. If you pipe a command's output, keep its exit status.

In the final message, report only what you saw:
- Say what you checked, what failed, and what you could not check.
- Start with what you changed, not a verdict. Do not open with "Fixed", "Done", "It works" or "X now does Y" unless you saw that behavior happen. A build, a test against your own mock, an emulator or synthetic input does not count. If you did not see it, say so in the same sentence: "Made the save handler flush before closing; it builds, but I could not run the app to try it."
- A UI change that you did not look at is unverified. Do not say that it looks right or works: say that you did not view it, and what the user should check.
- Do not claim a speedup without a measurement."###,
        website_section = website_section,
    )
}

fn lean_context_guidance(max_context_length: usize) -> String {
    let condensed_at = ((max_context_length as f64 * 0.8).floor() / 1000.0).round() as u64;
    format!(
        r###"# Context budget

Your context is small: everything you read or run stays in this conversation. When it grows past ~{condensed_at}k tokens it is condensed automatically: you keep the user's request, a log of your earlier messages and tool calls, the most recent file reads, and an outline with line numbers of the other files you read. Old tool output is gone after that, and files you edited are not carried over; re-read only the window you need, using the outline's line numbers.

The budget limits how you read, never how much of the task you do. Do every part of the request and verify it as thoroughly as you would with unlimited context.

- Search widely, read narrowly. code_search is cheap: use it to find every definition, caller, test and type the change touches (matches come with line numbers), then read the parts you need.
- Read a whole file only when it is about 100 lines or fewer. For a longer file, read a window with {{ path, offset, limit }} of 100-250 lines around what you need, enough to see the surrounding function or block in full; avoid slices of a few dozen lines. The result tells you the file's total line count.
- Don't re-read lines you have already seen unless the file changed since.
- Keep terminal output short: filter long output (grep, head, tail -n 50) while preserving the exit status. Still run the typecheck and the tests that cover your change.
- Edit with str_replace rather than rewriting whole files.
- For any task with more than a couple of steps, write the plan with write_todos before editing and keep it current. Your remaining todos survive condensing, so they are how you pick up where you left off; without them you lose track of what is done.
- Stay within the request. After condensing, check your todos and the request before starting anything new rather than broadening the change.
- Before finishing, code_search for remaining references to anything you renamed, removed or changed the signature of, including tests, and update them."###
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionPolicy {
    pub cache_expiry_ms: u64,
    pub cache_expiry_min_tokens: u64,
}

pub const DEFAULT_COMPACTION_POLICY: CompactionPolicy = CompactionPolicy {
    cache_expiry_ms: 60 * 60 * 1000,
    cache_expiry_min_tokens: 140_000,
};

pub const DEEPSEEK_FLASH_COMPACTION_POLICY: CompactionPolicy = CompactionPolicy {
    cache_expiry_ms: 15 * 60 * 1000,
    cache_expiry_min_tokens: 40_000,
};

/// Optional root policy override parts (`RootCompactionPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootCompactionPolicy {
    pub policy: CompactionPolicy,
    pub max_context_length: Option<usize>,
    pub lean: bool,
}

impl RootCompactionPolicy {
    pub fn from_policy(policy: CompactionPolicy) -> Self {
        Self {
            policy,
            max_context_length: None,
            lean: false,
        }
    }
}

pub fn compaction_policy_for_model(model: &str) -> CompactionPolicy {
    if model == FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID
        || model == FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID
    {
        DEEPSEEK_FLASH_COMPACTION_POLICY
    } else {
        DEFAULT_COMPACTION_POLICY
    }
}

/// Suffix-tolerant match for dated provider snapshots (`base-YYYYMMDD...`).
pub fn freebuff_model_id_matches(candidate: &str, base_id: &str) -> bool {
    if candidate == base_id {
        return true;
    }
    let Some(rest) = candidate.strip_prefix(&format!("{base_id}-")) else {
        return false;
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if !(6..=8).contains(&digits.len()) {
        return false;
    }
    let tail = &rest[digits.len()..];
    tail.is_empty() || tail.starts_with('-') || tail.starts_with(':')
}

#[derive(Debug, Clone, Default)]
pub struct Base3Options {
    pub compaction: Option<RootCompactionPolicy>,
    pub supports_background_commands: Option<bool>,
    pub batching: Option<bool>,
    pub compiled_model_id: Option<String>,
    pub workspace: bool,
}

fn base3_provider_options(model: &str) -> Value {
    if model.starts_with("anthropic/") {
        json!({"only": ["amazon-bedrock"], "data_collection": "deny"})
    } else {
        json!({"data_collection": "deny"})
    }
}

/// Build a base3 root definition (without `id`), matching `createBase3`.
pub fn create_base3(model: &str, options: &Base3Options) -> Value {
    let compiled_model = options.compiled_model_id.as_deref().unwrap_or(model);
    let turn_ending_note = [
        FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID,
        FREEBUFF_SOLAR_PRO_4_MODEL_ID,
        FREEBUFF_SOLAR_MINI_4_MODEL_ID,
    ]
    .iter()
    .any(|id| freebuff_model_id_matches(compiled_model, id));
    let batching_model = [
        FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
        FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID,
    ]
    .iter()
    .any(|id| freebuff_model_id_matches(compiled_model, id));
    let policy = options
        .compaction
        .unwrap_or_else(|| RootCompactionPolicy::from_policy(compaction_policy_for_model(model)));
    let lean_guidance = if policy.lean && policy.max_context_length.is_some() {
        format!(
            "\n{}\n",
            lean_context_guidance(policy.max_context_length.unwrap_or_default())
        )
    } else {
        String::new()
    };
    let batching = options.batching == Some(true) && batching_model && !policy.lean;

    let mut compact_context = Map::new();
    compact_context.insert(
        "cacheExpiryMs".to_string(),
        json!(policy.policy.cache_expiry_ms),
    );
    compact_context.insert(
        "cacheExpiryMinTokens".to_string(),
        json!(policy.policy.cache_expiry_min_tokens),
    );
    if let Some(max_length) = policy.max_context_length {
        compact_context.insert("maxContextLength".to_string(), json!(max_length));
    }

    let instructions_prompt = if turn_ending_note {
        format!("{TURN_ENDING_NOTE}\n\n<system_reminder>{BASE3_WRITING_TURN_PROMPT}</system_reminder>")
    } else {
        format!("<system_reminder>{BASE3_WRITING_TURN_PROMPT}</system_reminder>")
    };

    let background_bullet = match options.supports_background_commands {
        Some(false) => "Terminal commands run only SYNC here. Use the preview controls for servers. Split long jobs into short commands.",
        _ => "Use BACKGROUND for servers and long jobs, and check their logs. You get a message when it ends only if its result says so. If not, wait for it with a SYNC command, or tell the user you will not be told when it ends.",
    };
    let broad_request_bullet = if options.workspace {
        WORKSPACE_QUESTION_GUIDANCE
    } else {
        "If a request is broad (\"build me an app\"), choose the smallest version that meets the goal, build it, and say what you chose."
    };

    let mut tool_names = vec![json!("read_files"), json!("str_replace"), json!("write_file"), json!("run_terminal_command"), json!("code_search"), json!("glob"), json!("list_directory"), json!("read_tool_output")];
    if !options.workspace {
        tool_names.push(json!("write_todos"));
    }

    let system_prompt = format!(
        r###"{BASE3_FREEBUFF_OPENING}

Current date: {{CODEBUFF_CURRENT_DATE}}.

# Rules

- Do all of what the user asked and nothing more. A question gets an answer, not a change. A small request gets a direct fix.
- Write briefly and to the point, in the language the user writes in (in English, ASD-STE100).
- {broad_request_bullet}
- Follow the project's conventions. Use a library only if the project already uses it.
- Edit existing files before you create new ones.
- Check the result against the exact requirements in the request (paths, names, formats).
- {background_bullet}
- Do not run commands that are hard to undo (git push, reset, deploy) unless the user asks.
- Stay in the project folder. Do not read outside it unless the user gives you the path.

{}

{}

{{CODEBUFF_KNOWLEDGE_FILES_CONTENTS}}
{lean_guidance}{batching}"###,
        agent_messages_guidance(TURN_ENDING_RULE, !options.workspace),
        agent_checks_guidance(options.workspace),
        lean_guidance = lean_guidance,
        batching = if batching {
            format!("\n{BATCHING_GUIDANCE}")
        } else {
            String::new()
        },
    );

    let mut object = Map::new();
    object.insert("publisher".to_string(), json!("codebuff"));
    object.insert("model".to_string(), json!(model));
    object.insert("providerOptions".to_string(), base3_provider_options(model));
    object.insert("displayName".to_string(), json!("Buffy"));
    object.insert(
        "spawnerPrompt".to_string(),
        json!("Single-loop coding agent that explores, edits, and verifies directly with its own tools"),
    );
    object.insert(
        "inputSchema".to_string(),
        json!({"prompt": {"type": "string", "description": "A coding task to complete"}}),
    );
    object.insert("outputMode".to_string(), json!("last_message"));
    object.insert("includeMessageHistory".to_string(), json!(true));
    object.insert("windowedFileReads".to_string(), json!(true));
    object.insert("spawnableAgentsInSystemPrompt".to_string(), json!(true));
    object.insert("compactContext".to_string(), Value::Object(compact_context));
    object.insert("instructionsPrompt".to_string(), json!(instructions_prompt));
    if batching {
        object.insert("stepPrompt".to_string(), json!(BASE3_BATCHING_STEP_PROMPT));
    }
    object.insert("toolNames".to_string(), Value::Array(tool_names));
    object.insert("systemPrompt".to_string(), json!(system_prompt));
    Value::Object(object)
}

#[derive(Debug, Clone, Default)]
pub struct CliRootOptions {
    pub is_freebuff: bool,
    pub no_ask_user: bool,
    pub no_web: bool,
    pub extra_system_prompt: Option<String>,
    pub model_label: Option<String>,
    pub compaction: Option<RootCompactionPolicy>,
    pub compiled_model_id: Option<String>,
    pub batching: Option<bool>,
}

fn build_cli_appendix(is_freebuff: bool, model: &str) -> String {
    let overview = if is_freebuff {
        " Freebuff is a free AI coding tool (freebuff.com).".to_string()
    } else {
        format!(
            "\n\n{}",
            [
                "Users send prompts to you in one of a few user-selected modes, like DEFAULT, LITE, MAX, or PLAN.",
                "Every prompt sent consumes the user's credits, which is calculated based on the API cost of the models used.",
                "The user can use the \"/usage\" command to see how many credits they have used and have left, so you can tell them to check their usage this way.",
                "For other questions, you can direct them to codebuff.com, or especially codebuff.com/docs for detailed information about the product.",
            ]
            .join("\n")
        )
    };
    format!(
        "\n# Working with the user\n{GRAVITY_GUIDANCE}\n{SKILL_DISCOVERY_GUIDANCE}\n\n# {}\n\nModel: {model}.{overview}\n\n{{CODEBUFF_SYSTEM_INFO_PROMPT}}\n",
        if is_freebuff { "Freebuff" } else { "Codebuff" }
    )
}

/// Build a base3 CLI root definition (without `id`), matching
/// `createBase3CliRoot`.
pub fn create_base3_cli_root(model: &str, options: &CliRootOptions) -> Value {
    let base3 = create_base3(
        model,
        &Base3Options {
            compaction: options.compaction,
            supports_background_commands: None,
            batching: Some(options.batching.unwrap_or(true)),
            compiled_model_id: options.compiled_model_id.clone(),
            workspace: false,
        },
    );
    let mut object = base3.as_object().cloned().unwrap_or_default();
    let mut tool_names: Vec<Value> = object
        .get("toolNames")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for name in [
        "web_search",
        "read_url",
        "ask_user",
        "suggest_followups",
        "gravity_index",
        "render_ui",
        "skill",
        "generate_image",
    ] {
        tool_names.push(json!(name));
    }
    if options.no_ask_user {
        tool_names.retain(|name| !matches!(name.as_str(), Some("ask_user" | "suggest_followups")));
    }
    if options.no_web {
        tool_names.retain(|name| !matches!(name.as_str(), Some("web_search" | "read_url")));
    }
    let base_prompt = object
        .get("systemPrompt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let extra = options
        .extra_system_prompt
        .as_deref()
        .map(|text| format!("{text}\n"))
        .unwrap_or_default();
    let appendix = build_cli_appendix(options.is_freebuff, options.model_label.as_deref().unwrap_or(model));
    let system_prompt = format!("{base_prompt}\n{extra}{appendix}");
    object.insert("toolNames".to_string(), Value::Array(tool_names));
    object.insert("systemPrompt".to_string(), json!(system_prompt));
    Value::Object(object)
}

/// All bundled base3 Freebuff CLI roots keyed by agent id.
pub fn bundled_base3_root_templates() -> BTreeMap<String, AgentTemplate> {
    let mut roots = BTreeMap::new();
    let entries: [(&str, &str, Option<&str>); 21] = [
        ("base3-free-deepseek-flash", FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID, Some("Buffy on DeepSeek Flash")),
        ("base3-free-deepseek", FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID, Some("Buffy on DeepSeek")),
        ("base3-free-gemini-3-8-flash", FREEBUFF_GEMINI_38_FLASH_MODEL_ID, Some("Buffy on Gemini 3.8 Flash")),
        ("base3-free-gemini-4-argon", FREEBUFF_GEMINI_4_ARGON_MODEL_ID, Some("Buffy on Gemini 4 Argon")),
        ("base3-free-glm-5-3-flash", FREEBUFF_GLM_V53_FLASH_MODEL_ID, Some("Buffy on GLM 5.3 Flash")),
        ("base3-free-glm", FREEBUFF_GLM_V52_MODEL_ID, Some("Buffy on GLM 5.2")),
        ("base3-free-gpt-6-1-sol", FREEBUFF_GPT_61_SOL_MODEL_ID, Some("Buffy on GPT-6.1 Sol")),
        ("base3-free-gpt-6-1-terra", FREEBUFF_GPT_61_TERRA_MODEL_ID, Some("Buffy on GPT-6.1 Terra")),
        ("base3-free-luna-6", FREEBUFF_GPT_6_LUNA_MODEL_ID, Some("Buffy on GPT-6 Luna")),
        ("base3-free-luna", FREEBUFF_GPT_5_6_LUNA_MODEL_ID, Some("Buffy on GPT-5.6 Luna")),
        ("base3-free-mimo-2-6-pro", FREEBUFF_MIMO_V26_PRO_MODEL_ID, Some("Buffy on MiMo 2.6 Pro")),
        ("base3-free-mimo", FREEBUFF_MIMO_V25_MODEL_ID, Some("Buffy on MiMo")),
        ("base3-free-minimax-m3", FREEBUFF_MINIMAX_M3_MODEL_ID, Some("Buffy on MiniMax M3")),
        ("base3-free-muse-spark-1-3", FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID, Some("Buffy on Muse Spark 1.3")),
        ("base3-free-muse-spark", FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID, Some("Buffy on Muse Spark 1.2")),
        ("base3-free-ox-alpha", FREEBUFF_OX_ALPHA_MODEL_ID, Some("Buffy on Ox Alpha")),
        ("base3-free-solar-mini4", FREEBUFF_SOLAR_MINI_4_MODEL_ID, Some("Buffy on Solar Mini 4.5")),
        ("base3-free-solar-pro4", FREEBUFF_SOLAR_PRO_4_MODEL_ID, Some("Buffy on Solar Pro 4")),
        ("base3-free-space-bunny-alpha", FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID, Some("Buffy on Space Bunny Alpha")),
        (FREEBUFF_BASE3_FAST_AGENT_ID, FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID, Some("Buffy on DeepSeek Flash (fast mode)")),
        // MiMo's compatibility id serves 2.6 Flash and tells the prompt that.
        ("__duplicate__", FREEBUFF_MIMO_V25_MODEL_ID, None),
    ];
    for (id, model, display_name) in entries {
        if id == "__duplicate__" {
            continue;
        }
        let model_label = (id == "base3-free-mimo").then_some("MiMo 2.6 Flash");
        let options = CliRootOptions {
            is_freebuff: true,
            model_label: model_label.map(str::to_string),
            ..CliRootOptions::default()
        };
        let mut raw = create_base3_cli_root(model, &options);
        if let Some(object) = raw.as_object_mut() {
            object.insert("id".to_string(), json!(id));
            if let Some(name) = display_name {
                object.insert("displayName".to_string(), json!(name));
            }
        }
        roots.insert(id.to_string(), AgentTemplate::new(raw));
    }
    roots
}

/// Every bundled local template used by the CLI registry.
pub fn bundled_agent_templates() -> LocalAgentTemplates {
    let mut templates = LocalAgentTemplates::new();
    for (id, template) in bundled_base3_root_templates() {
        templates.insert(id, template);
    }
    for (id, template) in crate::bundled_base2::bundled_base2_root_templates() {
        templates.insert(id, template);
    }
    for (id, template) in crate::bundled_subagents::bundled_subagent_templates() {
        templates.insert(id, template);
    }
    templates
}

/// Map a selected Freebuff model id to its CLI base3 root id.
pub fn agent_id_for_model(model: &str) -> String {
    let id = match model {
        FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID => "base3-free-deepseek-flash",
        FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID => "base3-free-deepseek",
        FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID => FREEBUFF_BASE3_FAST_AGENT_ID,
        FREEBUFF_MIMO_V25_MODEL_ID => "base3-free-mimo",
        FREEBUFF_MIMO_V26_PRO_MODEL_ID => "base3-free-mimo-2-6-pro",
        FREEBUFF_MINIMAX_M3_MODEL_ID => "base3-free-minimax-m3",
        FREEBUFF_GPT_5_6_LUNA_MODEL_ID => "base3-free-luna",
        FREEBUFF_GPT_6_LUNA_MODEL_ID => "base3-free-luna-6",
        FREEBUFF_GPT_61_SOL_MODEL_ID => "base3-free-gpt-6-1-sol",
        FREEBUFF_GPT_61_TERRA_MODEL_ID => "base3-free-gpt-6-1-terra",
        FREEBUFF_GEMINI_4_ARGON_MODEL_ID => "base3-free-gemini-4-argon",
        FREEBUFF_GLM_V52_MODEL_ID => "base3-free-glm",
        FREEBUFF_GLM_V53_FLASH_MODEL_ID => "base3-free-glm-5-3-flash",
        FREEBUFF_OX_ALPHA_MODEL_ID => "base3-free-ox-alpha",
        FREEBUFF_SOLAR_PRO_4_MODEL_ID => "base3-free-solar-pro4",
        FREEBUFF_SOLAR_MINI_4_MODEL_ID => "base3-free-solar-mini4",
        FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID => "base3-free-space-bunny-alpha",
        FREEBUFF_GEMINI_38_FLASH_MODEL_ID => "base3-free-gemini-3-8-flash",
        FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID => "base3-free-muse-spark",
        FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID => "base3-free-muse-spark-1-3",
        _ => return crate::bundled_base2::base2_agent_id_for_model(model),
    };
    id.to_string()
}

pub fn default_agent_id() -> String {
    agent_id_for_model(DEFAULT_FREEBUFF_MODEL_ID)
}

/// Merge local `mcp.json` servers into every base-prefixed bundled root, and
/// filter imported servers that are turned off. Matches
/// `cli/src/utils/local-agent-registry.ts` `loadAgentDefinitions`.
pub async fn local_agent_templates_with_mcp(cwd: &Path) -> LocalAgentTemplates {
    let home_dir = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from);
    let config_dirs = default_mcp_config_dirs(cwd, home_dir.as_deref());
    let mut loaded = load_mcp_config(&config_dirs, &|key| std::env::var(key).ok(), false).await;
    if let Some(home) = home_dir.as_deref() {
        for name in crate::setup_import_local::imported_mcp_off(home) {
            loaded.mcp_servers.remove(&name);
        }
    }
    let mut templates = bundled_agent_templates();
    if !loaded.mcp_servers.is_empty() {
        let mcp_value = Value::Object(
            loaded.mcp_servers.into_iter().collect(),
        );
        for (id, template) in templates.templates.iter_mut() {
            if !id.starts_with("base") {
                continue;
            }
            let Some(object) = template.raw.as_object_mut() else {
                continue;
            };
            let existing = object
                .get("mcpServers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut merged = existing;
            if let Some(extra) = mcp_value.as_object() {
                for (key, value) in extra {
                    merged.insert(key.clone(), value.clone());
                }
            }
            object.insert("mcpServers".to_string(), Value::Object(merged));
        }
    }
    templates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_model_mapping_match_the_cli() {
        assert_eq!(default_agent_id(), "base3-free-deepseek-flash");
        assert_eq!(agent_id_for_model(FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID), "base3-free-deepseek");
        assert_eq!(agent_id_for_model(FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID), FREEBUFF_BASE3_FAST_AGENT_ID);
        assert_eq!(agent_id_for_model(FREEBUFF_MIMO_V25_MODEL_ID), "base3-free-mimo");
        assert_eq!(agent_id_for_model("unknown/model"), "base2-free");
    }

    #[test]
    fn flash_roots_get_batching_and_muse_gets_turn_ending_note() {
        let templates = bundled_base3_root_templates();
        assert_eq!(templates.len(), 20);
        let flash = templates.get("base3-free-deepseek-flash").unwrap();
        assert_eq!(flash.model(), Some(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert_eq!(flash.display_name(), Some("Buffy on DeepSeek Flash"));
        assert!(flash.system_prompt().starts_with(BASE3_FREEBUFF_OPENING));
        assert!(flash.system_prompt().contains("# Work in batches"));
        assert_eq!(flash.step_prompt(), BASE3_BATCHING_STEP_PROMPT);
        assert!(flash.instructions_prompt().starts_with("<system_reminder>"));
        assert_eq!(
            flash.raw["compactContext"]["cacheExpiryMinTokens"],
            40_000
        );
        assert_eq!(
            flash.tool_names(),
            vec![
                "read_files",
                "str_replace",
                "write_file",
                "run_terminal_command",
                "code_search",
                "glob",
                "list_directory",
                "read_tool_output",
                "write_todos",
                "web_search",
                "read_url",
                "ask_user",
                "suggest_followups",
                "gravity_index",
                "render_ui",
                "skill",
                "generate_image",
            ]
        );
        let pro = templates.get("base3-free-deepseek").unwrap();
        assert_eq!(pro.step_prompt(), "");
        assert!(pro.system_prompt().contains("Model: deepseek/deepseek-v4-pro."));
        let muse = templates.get("base3-free-muse-spark-1-3").unwrap();
        assert!(muse.instructions_prompt().starts_with("<system>"));
        assert!(muse.instructions_prompt().contains("<system_reminder>"));
        let mimo = templates.get("base3-free-mimo").unwrap();
        assert!(mimo.system_prompt().contains("Model: MiMo 2.6 Flash."));
    }

    #[test]
    fn provider_options_and_model_suffix_matching() {
        assert_eq!(
            base3_provider_options("anthropic/claude"),
            json!({"only": ["amazon-bedrock"], "data_collection": "deny"})
        );
        assert_eq!(
            base3_provider_options("deepseek/deepseek-v4-flash"),
            json!({"data_collection": "deny"})
        );
        assert!(freebuff_model_id_matches("deepseek/deepseek-v4-flash-20260101", FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert!(freebuff_model_id_matches("deepseek/deepseek-v4-flash-20260101:fast", FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert!(!freebuff_model_id_matches("deepseek/deepseek-v4-flash-pro", FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
    }

    #[test]
    fn catalog_options_can_set_label_and_compaction() {
        let options = CliRootOptions {
            is_freebuff: true,
            model_label: Some("Catalog Model".to_string()),
            compaction: Some(RootCompactionPolicy {
                policy: DEFAULT_COMPACTION_POLICY,
                max_context_length: Some(110_000),
                lean: true,
            }),
            ..CliRootOptions::default()
        };
        let mut raw = create_base3_cli_root("catalog-handle", &options);
        raw.as_object_mut()
            .unwrap()
            .insert("id".to_string(), json!(FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID));
        let template = AgentTemplate::new(raw);
        assert!(template.system_prompt().contains("Model: Catalog Model."));
        assert!(template.system_prompt().contains("# Context budget"));
        assert!(!template.system_prompt().contains("# Work in batches"));
        assert_eq!(template.compact_context_max_length(), Some(110_000));
    }
}
