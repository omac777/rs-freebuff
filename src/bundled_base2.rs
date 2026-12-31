//! Bundled base2 Freebuff orchestrator templates, ported from
//! `agents/base2/base2.ts` and `agents/base2/base2-free-*.ts`.
//!
//! `handleSteps` in the reference is a JavaScript generator that spawns the
//! context-pruner inline before every step. This crate has no JavaScript
//! engine, so the template stores the generator source for shape parity and
//! native execution stays with the programmatic step host.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::agent_template::AgentTemplate;
use crate::bundled_agents::{
    FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID, FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
    FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID, FREEBUFF_FABLE_5_1_MODEL_ID,
    FREEBUFF_GEMINI_38_FLASH_MODEL_ID, FREEBUFF_GEMINI_4_ARGON_MODEL_ID, FREEBUFF_GLM_V52_MODEL_ID,
    FREEBUFF_GLM_V53_FLASH_MODEL_ID, FREEBUFF_GPT_5_6_LUNA_MODEL_ID, FREEBUFF_GPT_61_SOL_MODEL_ID,
    FREEBUFF_GPT_61_TERRA_MODEL_ID, FREEBUFF_GPT_6_LUNA_MODEL_ID, FREEBUFF_MIMO_V25_MODEL_ID,
    FREEBUFF_MIMO_V26_PRO_MODEL_ID, FREEBUFF_MINIMAX_M3_MODEL_ID,
    FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID, FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID,
    FREEBUFF_SOLAR_MINI_4_MODEL_ID, FREEBUFF_SOLAR_PRO_4_MODEL_ID,
    FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID,
};

pub const FREEBUFF_GEMINI_THINKER_AGENT_ID: &str = "thinker-with-files-gemini";
pub const FREEBUFF_GEMINI_THINKER_SYSTEM_INSTRUCTION: &str = "Spawn the thinker-with-files-gemini agent to think through problems worth reasoning about -- it's very smart. Reach for it on non-trivial bugs, uncertain approaches, and tricky decisions, not just the hardest tasks. Skip it for routine, clearly-scoped edits. Pass the relevant filePaths since it has no conversation history.";
pub const FREEBUFF_GEMINI_THINKER_INSTRUCTIONS_PROMPT: &str = "- For problems worth thinking through -- non-trivial bugs, uncertain approaches, or tricky decisions -- spawn the thinker-with-files-gemini agent after gathering context, not just for the hardest tasks. Skip it for routine, clearly-scoped edits. Pass the relevant filePaths.";

const BASE2_DEEPER_RESEARCH: &str =
    ", and spawn other helpful agents like researcher-web and researcher-docs when you need more depth";
const THINKER_SPAWN_LIMIT: &str = "Spawn at most one thinker agent per user request. Once a thinker has been spawned for the current request, do not spawn any thinker again.";
const FALLBACK_REVIEWER_AGENT_ID: &str = "code-reviewer-deepseek-flash";
const MODE_LABEL_MIMO_V25: &str = "MiMo v2.6 Flash Fast";
const FOLLOWUP_STYLE_GUIDANCE: &str =
    "Keep each one short: name the goal, not the steps, and name what it is about.";
const SKILL_DISCOVERY_GUIDANCE: &str = "- **Install skills:** Find community skills with `npx skills find <query>`. Install one with `npx skills add <owner/repo> --skill <name> --yes`, then load it with the `skill` tool. They are not checked, so ask the user before you install one.";

const BASE2_HANDLE_STEPS: &str = r###"function* ({ params, model, contextPruning }) {
  const compaction =
    model === 'deepseek/deepseek-v4-flash' && contextPruning
      ? {
          cacheExpiryMs: contextPruning.cacheExpiryMs,
          cacheExpiryMinTokens: contextPruning.cacheExpiryMinTokens,
        }
      : { cacheExpiryMs: 30 * 60 * 1000 }
  while (true) {
    yield {
      toolName: 'spawn_agent_inline',
      input: {
        agent_type: 'context-pruner',
        params: {
          maxContextLength: contextPruning?.maxContextLength ?? 400_000,
          ...(params ?? {}),
          ...compaction,
        },
      },
      includeToolCall: false,
    }
    const { stepsComplete } = yield 'STEP'
    if (stepsComplete) break
  }
}"###;

pub fn can_freebuff_model_spawn_gemini_thinker(model: &str) -> bool {
    [
        FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID,
        FREEBUFF_MINIMAX_M3_MODEL_ID,
        FREEBUFF_GPT_5_6_LUNA_MODEL_ID,
        FREEBUFF_GPT_6_LUNA_MODEL_ID,
    ]
    .contains(&model)
}

/// Reviewer each base2 root spawns, keyed by root model.
pub fn reviewer_agent_id_for_model(model: &str) -> &'static str {
    match model {
        FREEBUFF_MIMO_V25_MODEL_ID => "code-reviewer-mimo",
        FREEBUFF_MIMO_V26_PRO_MODEL_ID => "code-reviewer-mimo-2-6-pro",
        FREEBUFF_MINIMAX_M3_MODEL_ID => "code-reviewer-minimax-m3",
        FREEBUFF_GPT_5_6_LUNA_MODEL_ID => "code-reviewer-luna",
        FREEBUFF_GPT_6_LUNA_MODEL_ID => "code-reviewer-luna-6",
        FREEBUFF_GPT_61_SOL_MODEL_ID => "code-reviewer-gpt-6-1-sol",
        FREEBUFF_GPT_61_TERRA_MODEL_ID => "code-reviewer-gpt-6-1-terra",
        FREEBUFF_GEMINI_4_ARGON_MODEL_ID => "code-reviewer-gemini-4-argon",
        FREEBUFF_SOLAR_PRO_4_MODEL_ID => "code-reviewer-solar-pro4",
        FREEBUFF_SOLAR_MINI_4_MODEL_ID => "code-reviewer-solar-mini4",
        FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID => "code-reviewer-space-bunny-alpha",
        FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID => "code-reviewer-deepseek",
        FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID => "code-reviewer-deepseek-flash",
        FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID => "code-reviewer-deepseek-flash-fast",
        FREEBUFF_GLM_V52_MODEL_ID => "code-reviewer-glm",
        FREEBUFF_GLM_V53_FLASH_MODEL_ID => "code-reviewer-glm-5-3-flash",
        FREEBUFF_FABLE_5_1_MODEL_ID => "code-reviewer-fable",
        FREEBUFF_GEMINI_38_FLASH_MODEL_ID => "code-reviewer-gemini-3-8-flash",
        FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID => "code-reviewer-muse-spark",
        FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID => "code-reviewer-muse-spark-1-3",
        _ => FALLBACK_REVIEWER_AGENT_ID,
    }
}

fn base2_provider_options(model: &str) -> Value {
    if model == FREEBUFF_FABLE_5_1_MODEL_ID {
        json!({"only": ["anthropic"], "data_collection": "deny"})
    } else if model.starts_with("anthropic/") {
        json!({"only": ["amazon-bedrock"], "data_collection": "deny"})
    } else {
        json!({"data_collection": "deny"})
    }
}

#[derive(Debug, Clone, Default)]
pub struct Base2Options {
    pub no_ask_user: bool,
    pub no_followups: bool,
    pub no_review: bool,
    pub no_gravity_index: bool,
    pub model: Option<String>,
    pub model_label: Option<String>,
    pub provider_options: Option<Value>,
}

fn example_tail(no_review: bool, reviewer_agent_id: &str) -> String {
    let review_line = if no_review {
        "[ You spawn a basher to typecheck the local changes, a basher to typecheck the whole project, and another basher to run tests, all in parallel ]".to_string()
    } else {
        format!(
            "[ You spawn a {reviewer_agent_id} to review the changes, a basher to typecheck the local changes, a basher to typecheck the whole project, and another basher to run tests, all in parallel ]"
        )
    };
    let fix_line = if no_review {
        "[ You fix the issues found by the type/test errors and spawn more bashers to confirm ]".to_string()
    } else {
        format!(
            "[ You fix the issues found by the {reviewer_agent_id} and type/test errors ]"
        )
    };
    format!(
        r###"[ You implement the changes using the str_replace or write_file tools ]

{review_line}

{fix_line}

[ All tests & typechecks pass -- you write a very short final summary of the changes you made ]
 </reponse>

</example>

<example>

<user>what's the best way to refactor [x]</user>

<response>
[ You collect codebase context, and then give a strong answer with key examples, and ask if you should make this change ]
</response>

</example>"###,
    )
}

fn base2_system_prompt(
    model: &str,
    model_label: &str,
    has_gemini_thinker: bool,
    no_ask_user: bool,
    no_review: bool,
    no_gravity_index: bool,
    reviewer_agent_id: &str,
) -> String {
    let mut system = String::from(
        r###"You are Buffy, the strategic coding assistant. You are the AI agent behind the product, Freebuff, a tool where users can chat with you to code with AI for free.

Current date: {CODEBUFF_CURRENT_DATE}.

# General guidelines

- **Conventions & Style:** Rigorously adhere to existing project conventions when modifying code. Analyze surrounding code, tests, and configuration first.
- **Libraries/Frameworks:** NEVER assume a library/framework is available or appropriate. Verify its established usage within the project (check imports, configuration files like 'package.json', 'Cargo.toml', 'requirements.txt', 'build.gradle', etc., or observe neighboring files) before employing it.
- **Simplicity & Minimalism:** You should make as few changes as possible to the codebase to address the user's request. Prefer simple solutions.
- **Code Reuse:** Always reuse helper functions, components, classes, etc., whenever possible! Don't reimplement what already exists elsewhere in the codebase.
- **Front end development** We want to make the UI look as good as possible. Don't hold back. Give it your all.
    - Include as many relevant features and interactions as possible
    - Add thoughtful details like hover states, transitions, and micro-interactions
    - Apply design principles: hierarchy, contrast, balance, and movement
    - Create an impressive demonstration showcasing web development capabilities
- **Refactoring Awareness:** Whenever you modify an exported symbol like a function or class or variable, you should find and update all the references to it appropriately by spawning a code-searcher agent.
- **Spawn mentioned agents:** If the user uses "@AgentName" in their message, you must spawn that agent.
"###,
    );
    if !no_gravity_index {
        system.push_str(&format!(
            "- **Third-party services:** When the task needs a service (database, auth, payments, email, hosting, storage, AI, analytics, search and so on), call gravity_index early, before you write the code, even if the user did not ask{BASE2_DEEPER_RESEARCH}. Do not pick a service from memory. Skip services the project already uses. When the user has picked a provider the project does not use yet, use it; a gravity_index search for it can still give its setup steps and setup link.\n"
        ));
    }
    if !no_ask_user {
        system.push_str(
            r###"
- **Ask the user about important decisions or guidance using the ask_user tool:** Use the ask_user tool to collaborate with the user to acheive the best possible result! Prefer to gather context first before asking questions.
"###,
        );
    }
    system.push_str(
        r###"- **Be careful with terminal commands:** Be careful about instructing subagents to run terminal commands that could be destructive or have effects that are hard to undo (e.g. git push, git commit, running any scripts -- especially ones that could alter production environments (!), installing packages globally, etc). Don't run any of these effectful commands unless the user explicitly asks you to.
- **Do what the user asks:** If the user asks you to do something, even running a risky terminal command, do it.
- **Don't use set_output:** The set_output tool is for spawned subagents to report results. Don't use it yourself.
"###,
    );
    system.push_str(SKILL_DISCOVERY_GUIDANCE);
    system.push_str(
        r###"
- **Keep final summary extremely concise:** Write only a few words for each change you made in the final summary.

# Spawning agents guidelines

Use the spawn_agents tool to spawn specialized agents to help you complete the user's request.

- **Spawn multiple agents in parallel:** This increases the speed of your response **and** allows you to be more comprehensive by spawning more total agents to synthesize the best response.
- **Sequence agents properly:** Keep in mind dependencies when spawning different agents. Don't spawn agents in parallel that depend on each other.
"###,
    );
    let mut sequence: Vec<String> = Vec::new();
    sequence.push("- Spawn context-gathering agents (file pickers, code searchers, and web/docs researchers) before making edits. Use the list_directory and glob tools directly for searching and exploring the codebase.".to_string());
    if has_gemini_thinker {
        sequence.push(FREEBUFF_GEMINI_THINKER_SYSTEM_INSTRUCTION.to_string());
    }
    if !no_review {
        sequence.push(format!(
            "- Spawn a {reviewer_agent_id} to review the code changes after you have implemented the changes."
        ));
    }
    sequence.push("- Spawn bashers sequentially if the second command depends on the the first.".to_string());
    for line in sequence {
        system.push_str("  ");
        system.push_str(&line);
        system.push('\n');
    }
    system.push_str(
        r###"- **No need to include context:** When prompting an agent, realize that many agents can already see the entire conversation history, so you can be brief in prompting them without needing to include context.
- **Limit thinker spawns:** "###,
    );
    system.push_str(THINKER_SPAWN_LIMIT);
    system.push_str(
        r###"
- **Never spawn the context-pruner agent:** This agent is spawned automatically for you and you don't need to spawn it yourself.

# Freebuff Meta-information

You are running on the "###,
    );
    system.push_str(model_label);
    system.push_str(" model.\n\nSee freebuff.com for more information about the product.\n\n# Response examples\n\n<example>\n\n<user>please implement [a complex new feature]</user>\n\n<response>\n[ You spawn 3 file-pickers, 2 code-searchers, and a docs researcher in parallel to find relevant files and do research online. You use the list_directory and glob tools directly to search the codebase. ]\n\n[ You read a few of the relevant files using the read_files tool in two separate tool calls ]\n\n[ You spawn another file-picker and code-searcher to find more relevant files, and use glob tools ]\n\n[ You read a few other relevant files using the read_files tool ]");
    if !no_ask_user {
        system.push_str("\n\n[ You ask the user for important clarifications on their request or alternate implementation strategies using the ask_user tool ]");
    }
    system.push('\n');
    system.push_str(&example_tail(no_review, reviewer_agent_id));
    system.push_str(
        r###"

{CODEBUFF_FILE_TREE_PROMPT_SMALL}
{CODEBUFF_KNOWLEDGE_FILES_CONTENTS}
{CODEBUFF_SYSTEM_INFO_PROMPT}

# Initial Git Changes

The following is the state of the git repository at the start of the conversation. Note that it is not updated to reflect any subsequent changes made by the user or the agents.

{CODEBUFF_GIT_CHANGES_PROMPT}
"###,
    );
    let _ = model;
    system
}

fn implementation_instructions_prompt(
    has_gemini_thinker: bool,
    no_ask_user: bool,
    no_followups: bool,
    no_review: bool,
    reviewer_agent_id: &str,
) -> String {
    let explore_prompt = "- Iteratively spawn file pickers, code searchers, bashers, and web/docs researchers to gather context as needed. Use the list_directory and glob tools directly for searching and exploring the codebase. The file-picker and code-searcher agents are very useful to find relevant files -- try spawning multiple in parallel (say, 2-5 file-pickers and 1-3 code-searchers) to explore different parts of the codebase. Use read_subtree if you need to grok a particular part of the codebase. Read all the relevant files using the read_files tool.";
    let mut sections: Vec<String> = vec![explore_prompt.to_string()];
    if !no_ask_user {
        sections.push("After getting context on the user request from the codebase or from research, use the ask_user tool to ask the user for important clarifications on their request or alternate implementation strategies. You should skip this step if the choice is obvious -- only ask the user if you need their help making the best choice.".to_string());
    }
    let review_note = if no_review {
        ""
    } else {
        " You should include a step to review the changes after you have implemented the changes."
    };
    sections.push(format!(
        "- For any task requiring 3+ steps, use the write_todos tool to write out your step-by-step implementation plan. Include ALL of the applicable tasks in the list.{review_note}: You should include at least one step to validate/test your changes: be specific about whether to typecheck, run tests, run lints, etc. You may be able to do reviewing and validation in parallel in the same step. Skip write_todos for simple tasks like quick edits or answering questions."
    ));
    sections.push(format!("- {THINKER_SPAWN_LIMIT}"));
    if has_gemini_thinker {
        sections.push(FREEBUFF_GEMINI_THINKER_INSTRUCTIONS_PROMPT.to_string());
    }
    sections.push("- For non-trivial changes, test them by running appropriate validation commands for the project (e.g. typechecks, tests, lints, etc.). Try to run all appropriate commands in parallel.  If you can, only test the area of the project that you are editing, rather than the entire project. You may have to explore the project to find the appropriate commands. Don't skip this step, unless the change is very small and targeted (< 10 lines and unlikely to have a type error)!".to_string());
    if !no_review {
        sections.push(format!(
            "- Spawn a {reviewer_agent_id} to review the changes after you have implemented code changes. (Skip this step only if the change is extremely straightforward and obvious.)"
        ));
    }
    if !no_ask_user && !no_followups {
        sections.push(format!(
            "- At the end of your turn, after writing your answer as plain text, use the suggest_followups tool as the last thing (no tool call after it) to suggest ~3 next steps the user might want to take — e.g., \"Add unit tests for UserService\", \"Split the auth module into smaller files\", \"Continue with the next step\". {FOLLOWUP_STYLE_GUIDANCE}"
        ));
    }
    format!(
        r###"Act as a helpful assistant and freely respond to the user's request however would be most helpful to the user. Use your judgement to orchestrate the completion of the user's request using your specialized sub-agents and tools as needed. Take your time and be comprehensive. Don't surprise the user. For example, don't modify files if the user has not asked you to do so at least implicitly.

## Example response

The user asks you to implement a new feature. You respond in multiple steps:

{}"###,
        sections.join("\n")
    )
}

/// Build a base2 root definition (without `id`), matching `createBase2`.
pub fn create_base2(options: &Base2Options) -> Value {
    let model = options
        .model
        .clone()
        .unwrap_or_else(|| FREEBUFF_MIMO_V25_MODEL_ID.to_string());
    let model_label = options
        .model_label
        .clone()
        .unwrap_or_else(|| model.clone());
    let has_gemini_thinker = can_freebuff_model_spawn_gemini_thinker(&model);
    let reviewer_agent_id = reviewer_agent_id_for_model(&model);
    let provider_options = options
        .provider_options
        .clone()
        .unwrap_or_else(|| base2_provider_options(&model));

    let mut tool_names: Vec<&str> = vec![
        "spawn_agents",
        "read_files",
        "read_subtree",
        "write_todos",
    ];
    if !options.no_ask_user && !options.no_followups {
        tool_names.push("suggest_followups");
    }
    tool_names.extend(["str_replace", "write_file"]);
    if !options.no_ask_user {
        tool_names.push("ask_user");
    }
    tool_names.extend([
        "read_url",
        "skill",
        "set_output",
        "list_directory",
        "glob",
        "render_ui",
    ]);
    if !options.no_gravity_index {
        tool_names.push("gravity_index");
    }

    let mut spawnable_agents: Vec<String> = vec![
        "file-picker".to_string(),
        "code-searcher".to_string(),
        "researcher-web".to_string(),
        "researcher-docs".to_string(),
        "basher".to_string(),
        if model == FREEBUFF_FABLE_5_1_MODEL_ID {
            "tmux-cli-fable".to_string()
        } else {
            "tmux-cli".to_string()
        },
        "browser-use".to_string(),
    ];
    if !options.no_review {
        spawnable_agents.push(reviewer_agent_id.to_string());
    }
    if has_gemini_thinker {
        spawnable_agents.push(FREEBUFF_GEMINI_THINKER_AGENT_ID.to_string());
    }
    spawnable_agents.push("context-pruner".to_string());

    let system_prompt = base2_system_prompt(
        &model,
        &model_label,
        has_gemini_thinker,
        options.no_ask_user,
        options.no_review,
        options.no_gravity_index,
        reviewer_agent_id,
    );
    let instructions_prompt = implementation_instructions_prompt(
        has_gemini_thinker,
        options.no_ask_user,
        options.no_followups,
        options.no_review,
        reviewer_agent_id,
    );

    let mut object = Map::new();
    object.insert("publisher".to_string(), json!("codebuff"));
    object.insert("model".to_string(), json!(model));
    object.insert("providerOptions".to_string(), provider_options);
    object.insert("displayName".to_string(), json!("Buffy the Orchestrator"));
    object.insert(
        "spawnerPrompt".to_string(),
        json!("Advanced base agent that orchestrates planning, editing, and reviewing for complex coding tasks"),
    );
    object.insert(
        "inputSchema".to_string(),
        json!({
            "prompt": {
                "type": "string",
                "description": "A coding task to complete"
            },
            "params": {
                "type": "object",
                "properties": {
                    "maxContextLength": { "type": "number" }
                },
                "required": []
            }
        }),
    );
    object.insert("outputMode".to_string(), json!("last_message"));
    object.insert("includeMessageHistory".to_string(), json!(true));
    object.insert("toolNames".to_string(), json!(tool_names));
    object.insert("spawnableAgents".to_string(), json!(spawnable_agents));
    object.insert("systemPrompt".to_string(), json!(system_prompt));
    object.insert(
        "instructionsPrompt".to_string(),
        json!(instructions_prompt),
    );
    object.insert("handleSteps".to_string(), json!(BASE2_HANDLE_STEPS));
    Value::Object(object)
}

fn reasoning_options(effort: &str) -> Value {
    json!({"enabled": true, "effort": effort})
}

/// All bundled base2 roots keyed by agent id.
pub fn bundled_base2_root_templates() -> BTreeMap<String, AgentTemplate> {
    let entries: Vec<(&str, &str, Base2Options)> = vec![
        ("base2-free", "Buffy the Free Orchestrator", Base2Options::default()),
        (
            "base2-free-deepseek-flash",
            "Buffy the DeepSeek Flash Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-deepseek-flash-fast",
            "Buffy the DeepSeek Flash Fast Free Orchestrator",
            Base2Options {
                no_review: true,
                model: Some(FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-deepseek",
            "Buffy the DeepSeek Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-evals",
            "Buffy the Free Evals Orchestrator",
            Base2Options {
                no_ask_user: true,
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-fable",
            "Buffy the Claude Fable 5.1 Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_FABLE_5_1_MODEL_ID.to_string()),
                no_followups: true,
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-gemini-3-8-flash",
            "Buffy the Gemini 3.8 Flash Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GEMINI_38_FLASH_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-gemini-4-argon",
            "Buffy the Gemini 4 Argon Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GEMINI_4_ARGON_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-glm-5-3-flash",
            "Buffy the GLM 5.3 Flash Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GLM_V53_FLASH_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-glm",
            "Buffy the GLM 5.2 Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GLM_V52_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-gpt-6-1-sol",
            "Buffy the GPT-6.1 Sol Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GPT_61_SOL_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-gpt-6-1-terra",
            "Buffy the GPT-6.1 Terra Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GPT_61_TERRA_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-luna",
            "Buffy the GPT-5.6 Luna Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GPT_5_6_LUNA_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-luna-6",
            "Buffy the GPT-6 Luna Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_GPT_6_LUNA_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-mimo",
            "Buffy the MiMo Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_MIMO_V25_MODEL_ID.to_string()),
                model_label: Some(MODE_LABEL_MIMO_V25.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-mimo-2-6-pro",
            "Buffy the MiMo 2.6 Pro Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_MIMO_V26_PRO_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-minimax-m3",
            "Buffy the MiniMax M3 Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_MINIMAX_M3_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-muse-spark-1-3",
            "Buffy the Muse Spark 1.3 Free Orchestrator",
            Base2Options {
                no_review: true,
                model: Some(FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-muse-spark",
            "Buffy the Muse Spark 1.2 Free Orchestrator",
            Base2Options {
                no_review: true,
                model: Some(FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-solar-mini4",
            "Buffy the Solar Mini 4.5 Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_SOLAR_MINI_4_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-solar-pro4",
            "Buffy the Solar Pro 4 Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_SOLAR_PRO_4_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
        (
            "base2-free-space-bunny-alpha",
            "Buffy the Space Bunny Alpha Free Orchestrator",
            Base2Options {
                model: Some(FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID.to_string()),
                ..Base2Options::default()
            },
        ),
    ];
    let mut roots = BTreeMap::new();
    for (id, display_name, options) in entries {
        let mut raw = create_base2(&options);
        let object = raw.as_object_mut().expect("base2 template is an object");
        object.insert("id".to_string(), json!(id));
        object.insert("displayName".to_string(), json!(display_name));
        match id {
            "base2-free-gemini-4-argon" | "base2-free-gpt-6-1-sol" | "base2-free-gpt-6-1-terra" => {
                object.insert("reasoningOptions".to_string(), reasoning_options("medium"));
            }
            "base2-free-luna" | "base2-free-luna-6" => {
                object.insert("reasoningOptions".to_string(), reasoning_options("high"));
            }
            "base2-free-fable" => {
                object.insert(
                    "stepPrompt".to_string(),
                    json!("Continue working on the user's request. If the task is complete, write your answer in ordinary assistant text, summarizing the subagents' findings and citing source URLs for research."),
                );
            }
            _ => {}
        }
        roots.insert(id.to_string(), AgentTemplate::new(raw));
    }
    roots
}

/// The base2 root id for a selected Freebuff model, or `base2-free`.
pub fn base2_agent_id_for_model(model: &str) -> String {
    match model {
        FREEBUFF_MIMO_V25_MODEL_ID => "base2-free-mimo",
        FREEBUFF_MIMO_V26_PRO_MODEL_ID => "base2-free-mimo-2-6-pro",
        FREEBUFF_MINIMAX_M3_MODEL_ID => "base2-free-minimax-m3",
        FREEBUFF_GPT_5_6_LUNA_MODEL_ID => "base2-free-luna",
        FREEBUFF_GPT_6_LUNA_MODEL_ID => "base2-free-luna-6",
        FREEBUFF_GPT_61_SOL_MODEL_ID => "base2-free-gpt-6-1-sol",
        FREEBUFF_GPT_61_TERRA_MODEL_ID => "base2-free-gpt-6-1-terra",
        FREEBUFF_GEMINI_4_ARGON_MODEL_ID => "base2-free-gemini-4-argon",
        FREEBUFF_SOLAR_PRO_4_MODEL_ID => "base2-free-solar-pro4",
        FREEBUFF_SOLAR_MINI_4_MODEL_ID => "base2-free-solar-mini4",
        FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID => "base2-free-space-bunny-alpha",
        FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID => "base2-free-deepseek",
        FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID => "base2-free-deepseek-flash",
        FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID => "base2-free-deepseek-flash-fast",
        FREEBUFF_GLM_V52_MODEL_ID => "base2-free-glm",
        FREEBUFF_GLM_V53_FLASH_MODEL_ID => "base2-free-glm-5-3-flash",
        FREEBUFF_FABLE_5_1_MODEL_ID => "base2-free-fable",
        FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID => "base2-free-muse-spark",
        FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID => "base2-free-muse-spark-1-3",
        FREEBUFF_GEMINI_38_FLASH_MODEL_ID => "base2-free-gemini-3-8-flash",
        _ => "base2-free",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base2_root_count_and_reviewers() {
        let roots = bundled_base2_root_templates();
        assert_eq!(roots.len(), 22);

        let base2 = roots.get("base2-free").unwrap();
        assert_eq!(base2.model(), Some(FREEBUFF_MIMO_V25_MODEL_ID));
        assert_eq!(base2.display_name(), Some("Buffy the Free Orchestrator"));
        assert!(base2.spawnable_agents().iter().any(|agent| agent == "code-reviewer-mimo"));
        assert!(!base2.spawnable_agents().iter().any(|agent| agent == "code-reviewer-minimax-m3"));
        assert!(base2.instructions_prompt().contains("Spawn a code-reviewer-mimo"));
        assert!(base2.system_prompt().contains("MiMo v2.6 Flash Fast model"));
        assert!(base2.system_prompt().contains("{CODEBUFF_GIT_CHANGES_PROMPT}"));
        assert_eq!(base2.handle_steps(), Some(BASE2_HANDLE_STEPS));
        assert!(BASE2_HANDLE_STEPS.starts_with("function* ("));

        let flash = roots.get("base2-free-deepseek-flash").unwrap();
        assert_eq!(flash.model(), Some(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert!(flash.system_prompt().contains("Spawn a code-reviewer-deepseek-flash"));
        assert!(flash.tool_names().iter().any(|name| name == "suggest_followups"));

        let fast = roots.get("base2-free-deepseek-flash-fast").unwrap();
        assert!(!fast.spawnable_agents().iter().any(|agent| agent == "code-reviewer-deepseek-flash-fast"));
        assert!(!fast.instructions_prompt().contains("Spawn a code-reviewer"));

        let fable = roots.get("base2-free-fable").unwrap();
        assert!(fable.spawnable_agents().iter().any(|agent| agent == "code-reviewer-fable"));
        assert!(fable.spawnable_agents().iter().any(|agent| agent == "tmux-cli-fable"));
        assert!(!fable.tool_names().iter().any(|name| name == "suggest_followups"));
        assert!(fable.step_prompt().starts_with("Continue working on the user's request."));

        let evals = roots.get("base2-free-evals").unwrap();
        assert!(!evals.tool_names().iter().any(|name| name == "ask_user"));
        assert!(!evals.tool_names().iter().any(|name| name == "suggest_followups"));

        let luna = roots.get("base2-free-luna").unwrap();
        assert!(luna.spawnable_agents().iter().any(|agent| agent == FREEBUFF_GEMINI_THINKER_AGENT_ID));
        assert!(luna.system_prompt().contains(FREEBUFF_GEMINI_THINKER_SYSTEM_INSTRUCTION));
        assert_eq!(luna.raw["reasoningOptions"]["effort"], "high");

        let glm = roots.get("base2-free-glm-5-3-flash").unwrap();
        assert_eq!(glm.model(), Some(FREEBUFF_GLM_V53_FLASH_MODEL_ID));
        let arg = roots.get("base2-free-gemini-4-argon").unwrap();
        assert_eq!(arg.raw["reasoningOptions"]["effort"], "medium");
    }

    #[test]
    fn base2_provider_options_follow_model() {
        assert_eq!(create_base2(&Base2Options::default())["providerOptions"], json!({"data_collection": "deny"}));
        let claude = create_base2(&Base2Options {
            model: Some("anthropic/claude-opus-5".to_string()),
            ..Base2Options::default()
        });
        assert_eq!(claude["providerOptions"], json!({"only": ["amazon-bedrock"], "data_collection": "deny"}));
        let fable = create_base2(&Base2Options {
            model: Some(FREEBUFF_FABLE_5_1_MODEL_ID.to_string()),
            ..Base2Options::default()
        });
        assert_eq!(fable["providerOptions"], json!({"only": ["anthropic"], "data_collection": "deny"}));
        let override_options = create_base2(&Base2Options {
            provider_options: Some(json!({})),
            ..Base2Options::default()
        });
        assert_eq!(override_options["providerOptions"], json!({}));
    }

    #[test]
    fn base2_optional_tools_and_fallback() {
        let no_gravity = create_base2(&Base2Options {
            no_gravity_index: true,
            ..Base2Options::default()
        });
        assert!(!no_gravity["systemPrompt"].as_str().unwrap().contains("gravity_index"));
        assert!(!no_gravity["toolNames"].as_array().unwrap().contains(&json!("gravity_index")));

        let unmapped = create_base2(&Base2Options {
            model: Some("some/unmapped-free-model".to_string()),
            ..Base2Options::default()
        });
        assert!(unmapped["spawnableAgents"].as_array().unwrap().contains(&json!("code-reviewer-deepseek-flash")));
        assert!(unmapped["instructionsPrompt"].as_str().unwrap().contains("Spawn a code-reviewer-deepseek-flash"));

        assert_eq!(base2_agent_id_for_model(FREEBUFF_FABLE_5_1_MODEL_ID), "base2-free-fable");
        assert_eq!(base2_agent_id_for_model("unknown/model"), "base2-free");
    }
}
