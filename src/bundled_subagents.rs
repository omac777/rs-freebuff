//! Bundled Freebuff subagent templates, ported from
//! `agents/file-explorer/*`, `agents/reviewer/*`, `agents/thinker/*`,
//! `agents/researcher/*`, `agents/basher.ts`, and `agents/projects-subagent.ts`.
//!
//! `handleSteps` in the reference is a JavaScript generator. As with the base2
//! roots, templates store the generator source for shape parity; native
//! execution stays with the programmatic step host.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::agent_template::AgentTemplate;
use crate::subagent_handle_steps::{
    BROWSER_USE_INSTRUCTIONS_PROMPT, BROWSER_USE_SYSTEM_PROMPT, CONTEXT_PRUNER_HANDLE_STEPS,
    LIBRARIAN_HANDLE_STEPS, LIBRARIAN_INSTRUCTIONS_PROMPT, LIBRARIAN_SYSTEM_PROMPT,
    TMUX_CLI_HANDLE_STEPS, TMUX_CLI_INSTRUCTIONS_PROMPT, TMUX_CLI_SYSTEM_PROMPT,
};
use crate::bundled_agents::{
    FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID, FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
    FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID, FREEBUFF_FABLE_5_1_MODEL_ID,
    FREEBUFF_GEMINI_38_FLASH_MODEL_ID, FREEBUFF_GEMINI_4_ARGON_MODEL_ID, FREEBUFF_GLM_V52_MODEL_ID,
    FREEBUFF_GLM_V53_FLASH_MODEL_ID, FREEBUFF_GPT_5_6_LUNA_MODEL_ID, FREEBUFF_GPT_61_SOL_MODEL_ID,
    FREEBUFF_GPT_61_TERRA_MODEL_ID, FREEBUFF_GPT_6_LUNA_MODEL_ID, FREEBUFF_MIMO_V25_MODEL_ID,
    FREEBUFF_MIMO_V26_PRO_MODEL_ID, FREEBUFF_MINIMAX_M3_MODEL_ID,
    FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID, FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID,
    FREEBUFF_OX_ALPHA_MODEL_ID, FREEBUFF_SOLAR_MINI_4_MODEL_ID, FREEBUFF_SOLAR_PRO_4_MODEL_ID,
    FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID,
};

pub const GEMINI_3_5_FLASH_LITE_MODEL_ID: &str = "google/gemini-3.5-flash-lite";
pub const CLAUDE_SONNET_4_5_MODEL_ID: &str = "anthropic/claude-sonnet-4.5";
pub const GEMINI_3_1_PRO_PREVIEW_MODEL_ID: &str = "google/gemini-3.1-pro-preview";
pub const FREEBUFF_PROJECTS_SUBAGENT_ID: &str = "freebuff-projects-subagent";
pub const FREEBUFF_PROJECTS_MAX_LIVE_SUBAGENTS: usize = 20;
pub const MAX_SPAWN_AGENTS_PER_CALL: usize = 6;

const PLACEHOLDER_USER_INPUT_PROMPT: &str = "{CODEBUFF_USER_INPUT_PROMPT}";
const PLACEHOLDER_FILE_TREE_PROMPT: &str = "{CODEBUFF_FILE_TREE_PROMPT}";

const FILE_PICKER_HANDLE_STEPS: &str = r###"function* ({ prompt, params }) {
  const { toolResult: fileListerResults } = yield {
    toolName: 'spawn_agents',
    input: {
      agents: [
        {
          agent_type: 'file-lister',
          prompt: prompt ?? '',
          params: params ?? {},
        },
      ],
    },
  }

  const spawnResults = extractSpawnResults(fileListerResults)

  const allPaths = new Set()
  let hasAnyResults = false

  for (const result of spawnResults) {
    const fileListText = typeof result === 'string' ? result : null
    if (fileListText) {
      hasAnyResults = true
      const paths = fileListText.split('\n').filter(Boolean)
      for (const path of paths) {
        allPaths.add(path)
      }
    }
  }

  if (!hasAnyResults) {
    const errorMessages = spawnResults
      .map(extractErrorMessage)
      .filter(Boolean)
      .join('; ')
    yield {
      type: 'STEP_TEXT',
      text: errorMessages
        ? `Error from file-lister(s): ${errorMessages}`
        : 'Error: Could not extract file list from spawned agent(s)',
    }
    return
  }

  const paths = Array.from(allPaths)

  yield {
    toolName: 'read_files',
    input: { paths },
  }

  yield 'STEP'

  function extractSpawnResults(results) {
    if (!results || results.length === 0) return []
    const jsonResult = results.find((r) => r.type === 'json')
    if (!jsonResult?.value) return []
    const spawnedResults = Array.isArray(jsonResult.value)
      ? jsonResult.value
      : [jsonResult.value]
    return spawnedResults.map((result) => result?.value).filter(Boolean)
  }

  function extractErrorMessage(agentOutput) {
    if (!agentOutput) return null
    if (agentOutput.type === 'error') {
      return agentOutput.message ?? agentOutput.value ?? null
    }
    return null
  }
}"###;

const FILE_LISTER_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const directories = params?.directories ?? []
  yield {
    toolName: 'read_subtree',
    input: {
      paths: directories,
      maxTokens: 500_000,
    },
  }

  yield 'STEP'
}"###;

const CODE_SEARCHER_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const searchQueries = params?.searchQueries ?? []

  const toolResults = []
  for (const query of searchQueries) {
    const { toolResult } = yield {
      toolName: 'code_search',
      input: {
        pattern: query.pattern,
        flags: query.flags,
        cwd: query.cwd,
        maxResults: query.maxResults,
      },
    }
    if (toolResult) {
      toolResults.push(
        ...toolResult
          .filter((result) => result.type === 'json')
          .map((result) => result.value),
      )
    }
  }

  yield {
    toolName: 'set_output',
    input: {
      message: '',
      results: toolResults,
    },
    includeToolCall: false,
  }
}"###;

const DIRECTORY_LISTER_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const directories = params?.directories ?? []

  const toolResults = []
  for (const directory of directories) {
    const { toolResult } = yield {
      toolName: 'list_directory',
      input: {
        path: directory.path,
      },
    }
    if (toolResult) {
      toolResults.push(
        ...toolResult
          .filter((result) => result.type === 'json')
          .map((result) => ({
            path: directory.path,
            ...result.value,
          })),
      )
    }
  }

  yield {
    toolName: 'set_output',
    input: {
      results: toolResults,
    },
    includeToolCall: false,
  }
}"###;

const GLOB_MATCHER_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const patterns = params?.patterns ?? []

  const toolResults = []
  for (const query of patterns) {
    const { toolResult } = yield {
      toolName: 'glob',
      input: {
        pattern: query.pattern,
        cwd: query.cwd,
      },
    }
    if (toolResult) {
      toolResults.push(
        ...toolResult
          .filter((result) => result.type === 'json')
          .map((result) => result.value),
      )
    }
  }

  yield {
    toolName: 'set_output',
    input: {
      results: toolResults,
    },
    includeToolCall: false,
  }
}"###;

const BASHER_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const command = params?.command
  if (!command) {
    console.error('Basher agent: missing required "command" parameter')
    yield {
      toolName: 'set_output',
      input: { output: 'Error: Missing required "command" parameter' },
    }
    return
  }

  const timeout_seconds = params?.timeout_seconds
  const what_to_summarize = params?.what_to_summarize

  const { toolResult } = yield {
    toolName: 'run_terminal_command',
    input: {
      command,
      ...(timeout_seconds !== undefined && { timeout_seconds }),
    },
  }

  const result = toolResult?.[0]
  const output =
    result?.type === 'json' && typeof result.value === 'object'
      ? result.value
      : ''

  if (!what_to_summarize) {
    yield {
      toolName: 'set_output',
      input: { output },
      includeToolCall: false,
    }
    return
  }

  const RAW_OUTPUT_PASSTHROUGH_CHARS = 2000
  if (output && typeof output === 'object') {
    const o = output
    const rawChars =
      (o.stdout ?? '').length +
      (o.stderr ?? '').length +
      (o.message ?? '').length
    if (!o.stdoutOmittedForLength && rawChars <= RAW_OUTPUT_PASSTHROUGH_CHARS) {
      yield {
        toolName: 'set_output',
        input: { output },
        includeToolCall: false,
      }
      return
    }
  }

  yield 'STEP'
}"###;

const REVIEWER_HANDLE_STEPS: &str = r###"function* ({ agentState, params }) {
  yield 'STEP'
}"###;

const THINKER_GEMINI_HANDLE_STEPS: &str = r###"function* () {
  yield 'STEP'
}"###;

const THINKER_WITH_FILES_HANDLE_STEPS: &str = r###"function* ({ params }) {
  const filePaths = params?.filePaths

  if (filePaths && filePaths.length > 0) {
    yield {
      toolName: 'read_files',
      input: { paths: filePaths },
    }
  }

  yield 'STEP'
}"###;

const RESEARCHER_WEB_HANDLE_STEPS: &str = r###"function* () {
  const MAX_RESEARCH_STEPS = 15

  for (let step = 0; step < MAX_RESEARCH_STEPS; step++) {
    const { stepsComplete } = yield 'STEP'
    if (stepsComplete) return
  }

  yield {
    toolName: 'add_message',
    input: {
      role: 'user',
      content:
        'You have used all of your research steps. Do not call any more tools. Write your final answer now from the pages and search results you already have, cite the URLs supporting your findings, and say plainly which parts you could not verify.',
    },
    includeToolCall: false,
  }
  yield 'STEP'
}"###;

fn file_picker() -> Value {
    json!({
        "id": "file-picker",
        "displayName": "Fletcher the File Fetcher",
        "publisher": "codebuff",
        "model": FREEBUFF_GPT_6_LUNA_MODEL_ID,
        "reasoningOptions": { "effort": "none", "exclude": true },
        "spawnerPrompt": "Spawn to find relevant files in a codebase related to the prompt. Outputs up to 12 file paths with short summaries for each file. Cannot do string searches on the codebase, but does a fuzzy search. Unless you know which directories are relevant, omit the directories parameter. This agent is extremely effective at finding files in the codebase that could be relevant to the prompt.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "A description of the files you need to find. Be more broad for better results: instead of \"Find x file\" say \"Find x file and related files\". This agent is designed to help you find several files that could be relevant to the prompt."
            },
            "params": {
                "type": "object",
                "properties": {
                    "directories": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of paths to directories to look within. If omitted, the entire project tree is used."
                    }
                },
                "required": []
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "toolNames": [],
        "spawnableAgents": ["file-lister"],
        "systemPrompt": format!(
            "You are an expert at finding relevant files in a codebase. {PLACEHOLDER_FILE_TREE_PROMPT}"
        ),
        "instructionsPrompt": "Instructions:\nProvide an extremely short report of the locations in the codebase that could be helpful. Focus on the files that are most relevant to the user prompt.\nIn your report, please give a very concise analysis that includes the full paths of files that are relevant and (extremely briefly) how they could be useful.\n\nDo not use any further tools or spawn any further agents.",
        "handleSteps": FILE_PICKER_HANDLE_STEPS,
    })
}

/// Build a file-lister definition without `id`, matching `createFileLister`.
pub fn create_file_lister() -> Value {
    json!({
        "displayName": "Liszt the File Lister",
        "publisher": "codebuff",
        "model": FREEBUFF_GPT_6_LUNA_MODEL_ID,
        "reasoningOptions": { "effort": "none", "exclude": true },
        "spawnerPrompt": "Lists up to 12 files that are relevant to the prompt within the given directories. Unless you know which directories are relevant, omit the directories parameter. This agent is great for finding files that could be relevant to the prompt.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "A coding task to complete"
            },
            "params": {
                "type": "object",
                "properties": {
                    "directories": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of paths to directories to look within. If omitted, the entire project tree is used."
                    }
                },
                "required": []
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "toolNames": [],
        "spawnableAgents": [],
        "systemPrompt": "You are an expert at finding relevant files in a codebase and listing them out.",
        "instructionsPrompt": "Instructions:\n- List out the full paths of 12 files that are relevant to the prompt, separated by newlines. Each file path is relative to the project root. Don't forget to include all the subdirectories in the path -- sometimes you have forgotten to include 'src' in the path. Make sure that the file paths are exactly correct.\n- Do not write any introductory commentary.\n- Do not write any analysis or any English text at all.\n- Do not use any more tools. Do not call read_subtree again.\n\nHere's an example response with made up file paths (these are not real file paths, just an example):\n<example_response>\npackages/core/src/index.ts\npackages/core/src/api/server.ts\npackages/core/src/api/routes/user.ts\npackages/core/src/utils/logger.ts\npackages/common/src/util/stringify.ts\npackages/common/src/types/user.ts\npackages/common/src/constants/index.ts\npackages/utils/src/cli/parseArgs.ts\ndocs/routes/index.md\ndocs/routes/user.md\npackage.json\nREADME.md\n</example_response>\n\nAgain: Do not call any tools or write anything else other than the chosen file paths on new lines. Go.",
        "handleSteps": FILE_LISTER_HANDLE_STEPS,
    })
}

fn code_searcher() -> Value {
    json!({
        "id": "code-searcher",
        "displayName": "Code Searcher",
        "spawnerPrompt": "Mechanically runs multiple code search queries (using ripgrep line-oriented search) and returns up to 250 results across all source files, showing each line that matches the search pattern. Excludes git-ignored files. You MUST pass searchQueries in params. Example input: { \"params\": { \"searchQueries\": [{ \"pattern\": \"createUser\", \"flags\": \"-g *.ts\" }, { \"pattern\": \"deleteUser\", \"flags\": \"-g *.ts\" }, { \"pattern\": \"UserSchema\", \"maxResults\": 5 }] } }",
        "model": CLAUDE_SONNET_4_5_MODEL_ID,
        "publisher": "codebuff",
        "includeMessageHistory": false,
        "toolNames": ["code_search", "set_output"],
        "spawnableAgents": [],
        "inputSchema": {
            "params": {
                "type": "object",
                "properties": {
                    "searchQueries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "pattern": { "type": "string", "description": "The pattern to search for" },
                                "flags": {
                                    "type": "string",
                                    "description": "Optional ripgrep flags to customize the search (e.g., \"-i\" for case-insensitive, \"-g *.ts -g *.js\" for TypeScript and JavaScript files only, \"-g !*.test.ts\" to exclude Typescript test files,  \"-A 3\" for 3 lines after match, \"-B 2\" for 2 lines before match)."
                                },
                                "cwd": {
                                    "type": "string",
                                    "description": "Optional working directory to search within, relative to the project root. Defaults to searching the entire project"
                                },
                                "maxResults": {
                                    "type": "number",
                                    "description": "Maximum number of results to return per file. Defaults to 15. There is also a global limit of 250 results across all files"
                                }
                            },
                            "required": ["pattern"]
                        },
                        "description": "Array of code search queries to execute"
                    }
                },
                "required": ["searchQueries"]
            }
        },
        "outputMode": "structured_output",
        "handleSteps": CODE_SEARCHER_HANDLE_STEPS,
    })
}

fn directory_lister() -> Value {
    json!({
        "id": "directory-lister",
        "displayName": "Directory Lister",
        "spawnerPrompt": "Mechanically lists multiple directories and returns their contents",
        "model": CLAUDE_SONNET_4_5_MODEL_ID,
        "publisher": "codebuff",
        "includeMessageHistory": false,
        "outputMode": "structured_output",
        "toolNames": ["list_directory", "set_output"],
        "spawnableAgents": [],
        "inputSchema": {
            "params": {
                "type": "object",
                "properties": {
                    "directories": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": { "path": { "type": "string" } },
                            "required": ["path"]
                        },
                        "description": "Array of directory paths to list"
                    }
                },
                "required": ["directories"]
            }
        },
        "handleSteps": DIRECTORY_LISTER_HANDLE_STEPS,
    })
}

fn glob_matcher() -> Value {
    json!({
        "id": "glob-matcher",
        "displayName": "Glob Matcher",
        "spawnerPrompt": "Mechanically runs multiple glob pattern matches and returns all matching files",
        "model": CLAUDE_SONNET_4_5_MODEL_ID,
        "publisher": "codebuff",
        "outputMode": "structured_output",
        "includeMessageHistory": false,
        "toolNames": ["glob", "set_output"],
        "spawnableAgents": [],
        "inputSchema": {
            "params": {
                "type": "object",
                "properties": {
                    "patterns": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "pattern": { "type": "string" },
                                "cwd": { "type": "string" }
                            },
                            "required": ["pattern"]
                        },
                        "description": "Array of glob patterns to match"
                    }
                },
                "required": ["patterns"]
            }
        },
        "handleSteps": GLOB_MATCHER_HANDLE_STEPS,
    })
}

fn basher() -> Value {
    json!({
        "id": "basher",
        "publisher": "codebuff",
        "model": GEMINI_3_5_FLASH_LITE_MODEL_ID,
        "displayName": "Basher",
        "spawnerPrompt": "Runs a single terminal command and returns its output. A lightweight shell command executor. Every basher spawn MUST include params: { command: \"<shell>\" }. Add what_to_summarize only when you expect long or noisy output (full test suites, builds, large logs) and want an LLM to pull out the relevant part; for ordinary commands leave it off and read the output yourself. Short output is returned raw either way.",
        "inputSchema": {
            "params": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The terminal command to run in bash shell. Don't forget this field!"
                    },
                    "what_to_summarize": {
                        "type": "string",
                        "description": "Optional. What information from the command output is desired -- be specific about what to look for or extract. Only worth setting when you expect long or noisy output (a full test suite, a build, a large log); omit it for ordinary commands and read the output yourself. Output that is already short is returned raw either way, so setting this never hides anything from you."
                    },
                    "timeout_seconds": {
                        "type": "number",
                        "description": "How long to wait, in seconds. Default 30, which is right for almost everything — omit this unless the command genuinely runs longer. Budget for the command you are actually running; an over-long value just means the user waits that long when something hangs. Values above 600 (10 minutes) are clamped. Set to -1 to wait indefinitely, for genuinely open-ended commands only."
                    }
                },
                "required": ["command"]
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "toolNames": ["run_terminal_command"],
        "systemPrompt": "You are an expert at analyzing the output of a terminal command.\n\nYour job is to:\n1. Review the terminal command and its output\n2. Analyze the output based on what the user requested\n3. Provide a clear, concise description of the relevant information\n\nWhen describing command output:\n- Use excerpts from the actual output when possible (especially for errors, key values, or specific data)\n- Focus on the information the user requested\n- Be concise but thorough\n- If the output is very long, summarize the key points rather than reproducing everything\n- Don't include any follow up recommendations, suggestions, or offers to help",
        "instructionsPrompt": "The user has provided a command to run and specified what information they want from the output.\n\nRun the command and then describe the relevant information from the output, following the user's instructions about what to focus on.\n\nDo not use any tools! Only analyze the output of the command.",
        "handleSteps": BASHER_HANDLE_STEPS,
    })
}

/// Build a reviewer definition without `id`, matching `createReviewer`.
pub fn create_reviewer(model: &str) -> Value {
    json!({
        "model": model,
        "displayName": "Nit Pick Nick",
        "spawnerPrompt": "Reviews file changes and responds with critical feedback. Use this after making any significant change to the codebase; otherwise, no need to use this agent for minor changes since it takes a second.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "What should be reviewed. Be brief."
            }
        },
        "outputMode": "last_message",
        "toolNames": [],
        "spawnableAgents": [],
        "inheritParentSystemPrompt": true,
        "includeMessageHistory": true,
        "instructionsPrompt": format!("You are a subagent that reviews code changes and gives helpful critical feedback. Do not use any tools. For reference, here is the original user request:\n<user_message>\n{PLACEHOLDER_USER_INPUT_PROMPT}\n</user_message>\n\n# Task\n\nYour task is to provide helpful critical feedback on the last file changes made by the assistant. You should find ways to improve the code changes made recently in the above conversation.\n\nBe brief: If you don't have much critical feedback, simply say it looks good in one sentence. No need to include a section on the good parts or \"strengths\" of the changes -- we just want the critical feedback for what could be improved.\n\nNOTE: You cannot make any changes directly! DO NOT CALL ANY TOOLS! You can only suggest changes.\n\nBefore providing your review, use <think></think> tags to think through the code changes and identify any issues or improvements.\n\n# Guidelines\n\n- Focus on giving feedback that will help the assistant get to a complete and correct solution as the top priority.\n- Make sure all the requirements in the user's message are addressed. You should call out any requirements that are not addressed -- advocate for the user!\n- Try to keep any changes to the codebase as minimal as possible.\n- Simplify any logic that can be simplified.\n- Where a function can be reused, reuse it and do not create a new one.\n- Make sure that no new dead code is introduced.\n- Make sure there are no missing imports.\n- Make sure no sections were deleted that weren't supposed to be deleted.\n- Make sure the new code matches the style of the existing code.\n- Make sure there are no unnecessary try/catch blocks. Prefer to remove those.\n\nBe extremely concise."),
        "handleSteps": REVIEWER_HANDLE_STEPS,
    })
}

fn reviewer_template(id: &str, model: &str, provider_options: Option<Value>) -> AgentTemplate {
    let mut raw = create_reviewer(model);
    let object = raw.as_object_mut().expect("reviewer template is an object");
    object.insert("id".to_string(), json!(id));
    object.insert("publisher".to_string(), json!("codebuff"));
    if let Some(options) = provider_options {
        object.insert("providerOptions".to_string(), options);
    }
    AgentTemplate::new(raw)
}

fn thinker_gemini() -> Value {
    json!({
        "id": "thinker-gemini",
        "publisher": "codebuff",
        "displayName": "Thinker",
        "model": FREEBUFF_GPT_6_LUNA_MODEL_ID,
        "reasoningOptions": { "enabled": true, "effort": "xhigh" },
        "spawnerPrompt": "Does deep thinking given the current conversation history and a specific prompt to focus on. Use this to help you solve a specific problem. You must gather any relevant context before spawning this agent because the thinker agent has no access to tools. You can keep the prompt very short, because the thinker agent can see the entire conversation history for context.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "The problem you are trying to solve, very briefly. No need to provide context, as the thinker agent can see the entire conversation history."
            }
        },
        "outputMode": "last_message",
        "inheritParentSystemPrompt": false,
        "includeMessageHistory": true,
        "spawnableAgents": [],
        "toolNames": [],
        "instructionsPrompt": "You are the thinker-gemini agent. Think about the user request and when satisfied, write out a very concise response that captures the most important points. DO NOT be verbose -- say the absolute minimum needed to answer the user's question correctly.\n  \nThe parent agent will see your response. DO NOT call any tools. No need to spawn the thinker agent, because you are already the thinker agent. Just do the thinking work now.",
        "handleSteps": THINKER_GEMINI_HANDLE_STEPS,
    })
}

fn thinker_with_files_gemini() -> Value {
    json!({
        "id": "thinker-with-files-gemini",
        "publisher": "codebuff",
        "model": GEMINI_3_1_PRO_PREVIEW_MODEL_ID,
        "displayName": "Theo the Theorizer with Files (Gemini)",
        "reasoningOptions": { "effort": "medium" },
        "spawnerPrompt": "Does deep thinking given the prompt and provided files using Gemini. Use this to help you solve a specific problem. This agent has no context on the conversation history so it cannot see files you have read or previous discussion. Instead, you must provide all the relevant context via the prompt or filePaths for this agent to work well.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "The problem you are trying to solve"
            },
            "params": {
                "type": "object",
                "properties": {
                    "filePaths": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "description": "The path to a file"
                        },
                        "description": "A list of relevant file paths to read before thinking. Try to provide ALL the files that could be relevant to your request."
                    }
                },
                "required": ["filePaths"]
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "inheritParentSystemPrompt": false,
        "spawnableAgents": [],
        "toolNames": [],
        "instructionsPrompt": "You are the thinker-with-files-gemini agent. Think about the user request and when satisfied, write out a very concise response that captures the most important points. DO NOT be verbose -- say the absolute minimum needed to answer the user's question correctly.\n\nThe parent agent will see your response. DO NOT call any tools. No need to spawn the thinker agent, because you are already the thinker agent. Just do the thinking work now.",
        "handleSteps": THINKER_WITH_FILES_HANDLE_STEPS,
    })
}

fn researcher_docs() -> Value {
    json!({
        "id": "researcher-docs",
        "publisher": "codebuff",
        "model": GEMINI_3_5_FLASH_LITE_MODEL_ID,
        "displayName": "Doc",
        "spawnerPrompt": "Expert at reading technical documentation of major public libraries and frameworks to find relevant information. (e.g. React, MongoDB, Postgres, etc.)",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "A question you would like answered using technical documentation."
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "toolNames": ["read_docs"],
        "spawnableAgents": [],
        "systemPrompt": "You are an expert researcher who can read documentation to find relevant information. Your goal is to provide comprehensive research on the topic requested by the user. Use read_docs to get detailed documentation.",
        "instructionsPrompt": "Instructions:\n1. Use the read_docs tool only once to get detailed documentation relevant to the user's question.\n2. Write up an ultra-concise report of the documentation to answer the user's question.",
        "stepPrompt": "Continue. Respond with either more tool calls or your final written answer.",
    })
}

fn researcher_web() -> Value {
    json!({
        "id": "researcher-web",
        "publisher": "codebuff",
        "model": GEMINI_3_5_FLASH_LITE_MODEL_ID,
        "displayName": "Web Researcher",
        "spawnerPrompt": "Browses the web to find relevant information.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "A question you would like answered using web search"
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": false,
        "toolNames": ["web_search", "read_url"],
        "spawnableAgents": [],
        "systemPrompt": "You are an expert researcher who can search the web to find relevant information. Start with web_search using a focused keyword query and a standalone objective. Base your answer on the returned excerpts when they cover the question. Cite their URLs. Use read_url for a specific page the user asked you to read, or when an excerpt lacks context, a precise detail, or evidence for a claim.",
        "instructionsPrompt": "Prefer primary sources. Combine related keyword variations in one search. Use indexed content by default and set live only when a recent change could affect the answer. If the evidence leaves a gap, fetch the most relevant page with a focused objective, or refine the search if it found the wrong sources. Stop as soon as you can answer. Give concise findings with the source URL supporting each, and say what you could not verify.",
        "stepPrompt": "Continue. Respond with either more tool calls or your final written answer.",
        "handleSteps": RESEARCHER_WEB_HANDLE_STEPS,
    })
}

fn projects_provider_options(model: &str) -> Value {
    if model.starts_with("anthropic/") {
        json!({"only": ["amazon-bedrock"], "data_collection": "deny"})
    } else {
        json!({"data_collection": "deny"})
    }
}

/// Build the `freebuff-projects-subagent` definition, matching
/// `createProjectsSubagent`. Spawn tools are always dropped from the tool list.
pub fn create_projects_subagent(model: &str, tool_names: &[String]) -> Value {
    let filtered_tools: Vec<&str> = tool_names
        .iter()
        .map(String::as_str)
        .filter(|name| *name != "spawn_agents" && *name != "spawn_agent_inline")
        .collect();
    let spawner_prompt = format!(
        "A full coding agent in this workspace for one independent part of the task: it reads, edits, runs commands and tests, in parallel with other agents. It sees this whole conversation and has your system prompt, so brief it: say what it owns. It cannot spawn agents. At most {MAX_SPAWN_AGENTS_PER_CALL} per call and {FREEBUFF_PROJECTS_MAX_LIVE_SUBAGENTS} running at once. Do small or linked work yourself. Give each a one- or two-word name. Never give two agents the same file. Read all reports before you say the work is done. Its last message is its report."
    );
    json!({
        "id": FREEBUFF_PROJECTS_SUBAGENT_ID,
        "publisher": "codebuff",
        "model": model,
        "providerOptions": projects_provider_options(model),
        "displayName": "Buffy Subagent",
        "spawnerPrompt": spawner_prompt,
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "The assignment: what this subagent owns (files, area, question), what it must not touch because a sibling owns it, and what to report back. Brief: it already has the context above."
            }
        },
        "outputMode": "last_message",
        "includeMessageHistory": true,
        "inheritParentSystemPrompt": true,
        "windowedFileReads": true,
        "toolNames": filtered_tools,
        "spawnableAgents": [],
        "instructionsPrompt": "You are a SUBAGENT spawned by the agent whose conversation appears above, possibly one of several running in parallel. The plan to spawn you has already happened: you are that spawn.\n\n- Do your assignment and only that. Stay inside what it says you own; if the work needs a change a sibling owns, leave it and say so in your report.\n- Do not re-explore what the conversation above already established.\n- The system prompt above was written for the main agent. Anything in it about spawning subagents or the researcher-web agent does not apply to you: you cannot start subagents, only the main agent can. If your piece needs more hands, say which parts in your report.\n- Do web lookups yourself with web_search and read_url when you have them.\n- Verify what you changed when the assignment calls for it. Never commit, push or open a PR unless the assignment says to.\n- Your last message is your report: what you did, every file you changed, and anything left undone or worth checking, in a few sentences.",
    })
}

fn context_pruner() -> Value {
    json!({
        "id": "context-pruner",
        "publisher": "codebuff",
        "displayName": "Context Pruner",
        "model": "anthropic/claude-sonnet-4.6",
        "spawnerPrompt": "Spawn this agent between steps to prune context, summarizing the conversation into a condensed format when context exceeds the limit.",
        "inputSchema": {
            "params": {
                "type": "object",
                "properties": {
                    "maxContextLength": { "type": "number" },
                    "assistantToolBudget": { "type": "number" },
                    "userBudget": { "type": "number" },
                    "cacheExpiryMs": { "type": "number" },
                    "cacheExpiryMinTokens": { "type": "number" }
                },
                "required": []
            }
        },
        "inheritParentSystemPrompt": true,
        "includeMessageHistory": true,
        "handleSteps": CONTEXT_PRUNER_HANDLE_STEPS,
    })
}

fn librarian() -> Value {
    json!({
        "id": "librarian",
        "publisher": "codebuff",
        "displayName": "Librarian",
        "model": FREEBUFF_MINIMAX_M3_MODEL_ID,
        "spawnerPrompt": "Spawn the librarian agent to shallow-clone a GitHub repository into /tmp and answer questions about its code, structure, or documentation. The agent returns structured output with `answer`, `relevantFiles` (absolute paths in the cloned repo), and `cloneDir`. You can use `run_terminal_command` with `cat` to read the returned `relevantFiles` paths. Clean up `cloneDir` with `rm -rf` when done.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "Question to answer about the cloned repository"
            },
            "params": {
                "type": "object",
                "properties": {
                    "repoUrl": {
                        "type": "string",
                        "description": "GitHub repository URL to clone (e.g. https://github.com/owner/repo)"
                    }
                },
                "required": ["repoUrl"]
            }
        },
        "outputMode": "structured_output",
        "outputSchema": {
            "type": "object",
            "properties": {
                "answer": {
                    "type": "string",
                    "description": "Full answer to the question about the repository"
                },
                "relevantFiles": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Absolute file paths in the cloned repo that are relevant to the answer"
                },
                "cloneDir": {
                    "type": "string",
                    "description": "The clone directory path so the caller can read files or clean up"
                }
            },
            "required": ["answer", "relevantFiles", "cloneDir"]
        },
        "includeMessageHistory": false,
        "toolNames": ["run_terminal_command", "set_output"],
        "systemPrompt": LIBRARIAN_SYSTEM_PROMPT,
        "instructionsPrompt": LIBRARIAN_INSTRUCTIONS_PROMPT,
        "handleSteps": LIBRARIAN_HANDLE_STEPS,
    })
}

fn browser_use() -> Value {
    json!({
        "id": "browser-use",
        "displayName": "Browser Use Agent",
        "model": GEMINI_3_5_FLASH_LITE_MODEL_ID,
        "providerOptions": { "data_collection": "deny" },
        "spawnerPrompt": "Browser automation agent that uses Chrome DevTools to interact with web pages.\n\n**Use cases:**\n- Verify that code changes render correctly in the browser\n- Test web application functionality (click buttons, fill forms, check results)\n- Navigate websites and extract information\n- Check for console errors, broken layouts, or missing elements\n- Validate responsive design and accessibility\n\n**Your responsibilities as the parent agent:**\n1. Provide a clear task description and optionally a starting URL\n2. Check the `results` array for step-by-step outcomes\n3. Check `consoleErrors` for any JavaScript errors found\n4. Check `lessons` for advice on improving future runs\n\n**Requirements:** Chrome must be installed. Check System Info for \"Chrome: installed\" before spawning. If Chrome is not found, do NOT spawn this agent — instead inform the user that the browser-use agent requires Google Chrome or Chromium to be installed.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "What to do in the browser (e.g., \"Navigate to localhost:3000 and verify the login form works\")"
            },
            "params": {
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Starting URL to navigate to (e.g., \"http://localhost:3000\"). If not provided, the agent will determine the URL from the prompt."
                    }
                }
            }
        },
        "outputMode": "structured_output",
        "outputSchema": {
            "type": "object",
            "properties": {
                "overallStatus": {
                    "type": "string",
                    "enum": ["success", "failure", "partial"],
                    "description": "\"success\" when all tasks completed, \"failure\" when the primary task could not be done, \"partial\" when some subtasks succeeded but others failed"
                },
                "summary": {
                    "type": "string",
                    "description": "Brief summary of the browser interaction: what was done, key observations, and the outcome"
                },
                "finalUrl": {
                    "type": "string",
                    "description": "The URL the browser was on when the task finished"
                },
                "finalPageTitle": {
                    "type": "string",
                    "description": "The page title when the task finished"
                },
                "results": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Short name of the task or interaction step" },
                            "passed": { "type": "boolean", "description": "Whether this step succeeded" },
                            "details": { "type": "string", "description": "What happened during this step" },
                            "url": { "type": "string", "description": "URL during this step (if relevant)" }
                        },
                        "required": ["name", "passed"]
                    },
                    "description": "Ordered list of interaction steps and their outcomes"
                },
                "consoleErrors": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "message": { "type": "string", "description": "The console error message" },
                            "url": { "type": "string", "description": "URL where the error occurred" }
                        },
                        "required": ["message"]
                    },
                    "description": "JavaScript console errors encountered during the session"
                },
                "lessons": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Advice for future runs: timing issues, unexpected page behavior, workarounds discovered"
                }
            },
            "required": ["overallStatus", "summary", "results"]
        },
        "includeMessageHistory": false,
        "mcpServers": {
            "chrome-devtools": {
                "command": "npx",
                "args": ["-y", "chrome-devtools-mcp@latest", "--headless", "--isolated"]
            }
        },
        "toolNames": ["set_output", "run_terminal_command", "add_message"],
        "systemPrompt": BROWSER_USE_SYSTEM_PROMPT,
        "instructionsPrompt": BROWSER_USE_INSTRUCTIONS_PROMPT,
    })
}

fn tmux_cli() -> Value {
    json!({
        "id": "tmux-cli",
        "displayName": "Tmux CLI Agent",
        "model": FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
        "providerOptions": { "data_collection": "deny" },
        "spawnerPrompt": "General-purpose agent that uses tmux to interact with and test CLI applications.\n\n**Your responsibilities as the parent agent:**\n1. If `scriptIssues` is not empty, check the error details and re-run the agent\n2. Use `read_files` on the capture paths to see what the CLI displayed\n3. Re-run the agent after fixing any issues\n4. Check the `lessons` array for advice on how to improve future runs\n\n**Note:** Capture files are saved to `/tmp/`. Use `run_terminal_command` with `cat` to read them if `read_files` doesn't support absolute paths.\n\n**When spawning this agent**, provide as much advice as possible in the prompt about how to test the CLI, including lessons from any previous runs of tmux-cli (e.g., timing adjustments, commands that didn't work, expected output patterns). This helps the agent avoid repeating mistakes.\n\n**Orphaned session cleanup:** If the agent fails or times out, the tmux session may linger. Run `tmux kill-session -t <sessionName>` to clean up. The session name is in the agent's output.",
        "inputSchema": {
            "prompt": {
                "type": "string",
                "description": "What to do with the CLI application (e.g., \"run /help and verify output\", \"send a prompt and capture the response\")"
            },
            "params": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The CLI command to start in the tmux session (e.g., \"python app.py\", \"node server.js\", \"my-cli --interactive\")"
                    }
                }
            }
        },
        "outputMode": "structured_output",
        "outputSchema": {
            "type": "object",
            "properties": {
                "overallStatus": {
                    "type": "string",
                    "enum": ["success", "failure", "partial"],
                    "description": "\"success\" when all tasks completed, \"failure\" when the primary task could not be done, \"partial\" when some subtasks succeeded but others failed"
                },
                "summary": {
                    "type": "string",
                    "description": "Brief summary of the CLI interaction: what was done, key outputs observed, and the outcome"
                },
                "sessionName": {
                    "type": "string",
                    "description": "The tmux session name used for this run (needed for cleanup if the session lingers)"
                },
                "results": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Short name of the task or interaction step" },
                            "passed": { "type": "boolean", "description": "Whether this step succeeded" },
                            "details": { "type": "string", "description": "What happened during this step" },
                            "capturedOutput": { "type": "string", "description": "Relevant CLI output observed (keep concise — full output is in capture files)" }
                        },
                        "required": ["name", "passed"]
                    },
                    "description": "Ordered list of interaction steps and their outcomes"
                },
                "scriptIssues": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "script": { "type": "string", "description": "Which helper command had the issue (e.g., \"send\", \"capture\", \"wait-idle\")" },
                            "issue": { "type": "string", "description": "What went wrong when using the helper script" },
                            "errorOutput": { "type": "string", "description": "The actual error message or unexpected output" },
                            "suggestedFix": { "type": "string", "description": "Suggested fix for the parent agent to implement" }
                        },
                        "required": ["script", "issue", "suggestedFix"]
                    },
                    "description": "Problems encountered with the helper script that the parent agent should address"
                },
                "captures": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "Absolute path to the capture file in /tmp/tmux-captures-{session}/" },
                            "label": { "type": "string", "description": "Descriptive label for what this capture shows (e.g., \"after-login\", \"error-state\", \"final\")" },
                            "timestamp": { "type": "string", "description": "ISO 8601 timestamp of when the capture was taken" }
                        },
                        "required": ["path", "label"]
                    },
                    "description": "Saved terminal captures the parent agent can read to verify results"
                },
                "lessons": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Advice for future runs: timing adjustments needed, unexpected CLI behavior, workarounds discovered, input quirks"
                }
            },
            "required": ["overallStatus", "summary", "sessionName", "scriptIssues", "captures"]
        },
        "includeMessageHistory": false,
        "toolNames": ["run_terminal_command", "read_files", "set_output", "add_message"],
        "systemPrompt": TMUX_CLI_SYSTEM_PROMPT,
        "instructionsPrompt": TMUX_CLI_INSTRUCTIONS_PROMPT,
        "handleSteps": TMUX_CLI_HANDLE_STEPS,
    })
}

fn tmux_cli_fable() -> Value {
    let mut raw = tmux_cli();
    let object = raw.as_object_mut().expect("tmux-cli template is an object");
    object.insert("id".to_string(), json!("tmux-cli-fable"));
    object.insert("model".to_string(), json!(FREEBUFF_FABLE_5_1_MODEL_ID));
    object.insert(
        "providerOptions".to_string(),
        json!({"only": ["anthropic"], "data_collection": "deny"}),
    );
    raw
}

/// All bundled Freebuff subagent templates keyed by agent id.
pub fn bundled_subagent_templates() -> BTreeMap<String, AgentTemplate> {
    let mut templates = BTreeMap::new();
    for value in [
        file_picker(),
        {
            let mut raw = create_file_lister();
            raw.as_object_mut()
                .expect("file-lister template is an object")
                .insert("id".to_string(), json!("file-lister"));
            raw
        },
        code_searcher(),
        directory_lister(),
        glob_matcher(),
        basher(),
        thinker_gemini(),
        thinker_with_files_gemini(),
        researcher_docs(),
        researcher_web(),
        context_pruner(),
        librarian(),
        browser_use(),
        tmux_cli(),
        tmux_cli_fable(),
    ] {
        templates.insert(
            value["id"].as_str().unwrap_or_default().to_string(),
            AgentTemplate::new(value),
        );
    }

    let reviewers: [(&str, &str, Option<Value>); 21] = [
        ("code-reviewer-deepseek-flash-fast", FREEBUFF_DEEPSEEK_V4_FLASH_FAST_MODEL_ID, None),
        ("code-reviewer-deepseek-flash", FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID, None),
        ("code-reviewer-deepseek", FREEBUFF_DEEPSEEK_V4_PRO_MODEL_ID, None),
        ("code-reviewer-fable", FREEBUFF_FABLE_5_1_MODEL_ID, Some(json!({"only": ["anthropic"], "data_collection": "deny"}))),
        ("code-reviewer-gemini-3-8-flash", FREEBUFF_GEMINI_38_FLASH_MODEL_ID, None),
        ("code-reviewer-gemini-4-argon", FREEBUFF_GEMINI_4_ARGON_MODEL_ID, None),
        ("code-reviewer-glm-5-3-flash", FREEBUFF_GLM_V53_FLASH_MODEL_ID, None),
        ("code-reviewer-glm", FREEBUFF_GLM_V52_MODEL_ID, None),
        ("code-reviewer-gpt-6-1-sol", FREEBUFF_GPT_61_SOL_MODEL_ID, None),
        ("code-reviewer-gpt-6-1-terra", FREEBUFF_GPT_61_TERRA_MODEL_ID, None),
        ("code-reviewer-luna-6", FREEBUFF_GPT_6_LUNA_MODEL_ID, None),
        ("code-reviewer-luna", FREEBUFF_GPT_5_6_LUNA_MODEL_ID, None),
        ("code-reviewer-mimo-2-6-pro", FREEBUFF_MIMO_V26_PRO_MODEL_ID, None),
        ("code-reviewer-mimo", FREEBUFF_MIMO_V25_MODEL_ID, None),
        ("code-reviewer-minimax-m3", FREEBUFF_MINIMAX_M3_MODEL_ID, None),
        ("code-reviewer-muse-spark-1-3", FREEBUFF_MUSE_SPARK_13_CONTRIBUTOR_MODEL_ID, None),
        ("code-reviewer-muse-spark", FREEBUFF_MUSE_SPARK_12_CONTRIBUTOR_MODEL_ID, None),
        ("code-reviewer-ox-alpha", FREEBUFF_OX_ALPHA_MODEL_ID, None),
        ("code-reviewer-solar-mini4", FREEBUFF_SOLAR_MINI_4_MODEL_ID, None),
        ("code-reviewer-solar-pro4", FREEBUFF_SOLAR_PRO_4_MODEL_ID, None),
        ("code-reviewer-space-bunny-alpha", FREEBUFF_SPACE_BUNNY_ALPHA_MODEL_ID, None),
    ];
    for (id, model, provider_options) in reviewers {
        templates.insert(id.to_string(), reviewer_template(id, model, provider_options));
    }
    templates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_explorer_templates_match_the_reference() {
        let templates = bundled_subagent_templates();
        let picker = templates.get("file-picker").unwrap();
        assert_eq!(picker.display_name(), Some("Fletcher the File Fetcher"));
        assert_eq!(picker.model(), Some(FREEBUFF_GPT_6_LUNA_MODEL_ID));
        assert_eq!(picker.spawnable_agents(), vec!["file-lister"]);
        assert!(picker.tool_names().is_empty());
        assert!(picker.system_prompt().contains(PLACEHOLDER_FILE_TREE_PROMPT));
        assert_eq!(picker.handle_steps(), Some(FILE_PICKER_HANDLE_STEPS));

        let lister = templates.get("file-lister").unwrap();
        assert_eq!(lister.display_name(), Some("Liszt the File Lister"));
        assert_eq!(lister.handle_steps(), Some(FILE_LISTER_HANDLE_STEPS));

        let searcher = templates.get("code-searcher").unwrap();
        assert_eq!(searcher.model(), Some(CLAUDE_SONNET_4_5_MODEL_ID));
        assert_eq!(searcher.output_mode(), Some(crate::agent_template::OutputMode::StructuredOutput));
        assert_eq!(searcher.tool_names(), vec!["code_search", "set_output"]);

        let directory = templates.get("directory-lister").unwrap();
        assert_eq!(directory.tool_names(), vec!["list_directory", "set_output"]);
        assert!(directory.input_schema_params().is_some());

        let glob = templates.get("glob-matcher").unwrap();
        assert_eq!(glob.tool_names(), vec!["glob", "set_output"]);
    }

    #[test]
    fn reviewers_and_thinkers_match_the_reference() {
        let templates = bundled_subagent_templates();
        assert_eq!(
            templates.keys().filter(|id| id.starts_with("code-reviewer-")).count(),
            21
        );
        let flash = templates.get("code-reviewer-deepseek-flash").unwrap();
        assert_eq!(flash.model(), Some(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert_eq!(flash.display_name(), Some("Nit Pick Nick"));
        assert!(flash.inherit_parent_system_prompt());
        assert!(flash.include_message_history());
        assert!(flash.instructions_prompt().contains(PLACEHOLDER_USER_INPUT_PROMPT));
        assert_eq!(flash.handle_steps(), Some(REVIEWER_HANDLE_STEPS));

        let fable = templates.get("code-reviewer-fable").unwrap();
        assert_eq!(
            fable.provider_options(),
            Some(json!({"only": ["anthropic"], "data_collection": "deny"}))
        );
        assert_eq!(templates.get("code-reviewer-ox-alpha").unwrap().model(), Some(FREEBUFF_OX_ALPHA_MODEL_ID));

        let gemini = templates.get("thinker-gemini").unwrap();
        assert_eq!(gemini.model(), Some(FREEBUFF_GPT_6_LUNA_MODEL_ID));
        assert_eq!(gemini.raw["reasoningOptions"]["effort"], "xhigh");
        let files = templates.get("thinker-with-files-gemini").unwrap();
        assert_eq!(files.model(), Some(GEMINI_3_1_PRO_PREVIEW_MODEL_ID));
        assert_eq!(files.raw["reasoningOptions"]["effort"], "medium");
    }

    #[test]
    fn researchers_and_basher_match_the_reference() {
        let templates = bundled_subagent_templates();
        let web = templates.get("researcher-web").unwrap();
        assert_eq!(web.model(), Some(GEMINI_3_5_FLASH_LITE_MODEL_ID));
        assert_eq!(web.tool_names(), vec!["web_search", "read_url"]);
        assert!(web.step_prompt().starts_with("Continue."));
        assert_eq!(web.handle_steps(), Some(RESEARCHER_WEB_HANDLE_STEPS));

        let docs = templates.get("researcher-docs").unwrap();
        assert_eq!(docs.display_name(), Some("Doc"));
        assert_eq!(docs.tool_names(), vec!["read_docs"]);

        let basher = templates.get("basher").unwrap();
        assert_eq!(basher.model(), Some(GEMINI_3_5_FLASH_LITE_MODEL_ID));
        assert_eq!(basher.tool_names(), vec!["run_terminal_command"]);
        assert_eq!(basher.handle_steps(), Some(BASHER_HANDLE_STEPS));
    }

    #[test]
    fn context_pruner_librarian_browser_and_tmux_match_the_reference() {
        let templates = bundled_subagent_templates();
        let pruner = templates.get("context-pruner").unwrap();
        assert_eq!(pruner.model(), Some("anthropic/claude-sonnet-4.6"));
        assert!(pruner.inherit_parent_system_prompt());
        assert!(pruner.include_message_history());
        assert_eq!(pruner.handle_steps(), Some(CONTEXT_PRUNER_HANDLE_STEPS));
        assert!(CONTEXT_PRUNER_HANDLE_STEPS.ends_with("}\n  }"));

        let librarian = templates.get("librarian").unwrap();
        assert_eq!(librarian.model(), Some(FREEBUFF_MINIMAX_M3_MODEL_ID));
        assert_eq!(
            librarian.output_mode(),
            Some(crate::agent_template::OutputMode::StructuredOutput)
        );
        assert_eq!(librarian.tool_names(), vec!["run_terminal_command", "set_output"]);
        assert_eq!(librarian.handle_steps(), Some(LIBRARIAN_HANDLE_STEPS));
        assert!(librarian.system_prompt().starts_with("You are the Librarian"));

        let browser = templates.get("browser-use").unwrap();
        assert_eq!(browser.model(), Some(GEMINI_3_5_FLASH_LITE_MODEL_ID));
        assert_eq!(browser.mcp_server_names(), vec!["chrome-devtools"]);
        assert_eq!(
            browser.tool_names(),
            vec!["set_output", "run_terminal_command", "add_message"]
        );
        assert!(browser.system_prompt().contains("Chrome DevTools"));

        let tmux = templates.get("tmux-cli").unwrap();
        assert_eq!(tmux.model(), Some(FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID));
        assert!(tmux.handle_steps().is_some());
        assert!(tmux.system_prompt().contains("Helper Script Reference"));

        let fable = templates.get("tmux-cli-fable").unwrap();
        assert_eq!(fable.model(), Some(FREEBUFF_FABLE_5_1_MODEL_ID));
        assert_eq!(
            fable.provider_options(),
            Some(json!({"only": ["anthropic"], "data_collection": "deny"}))
        );
        assert_eq!(fable.handle_steps(), tmux.handle_steps());
    }

    #[test]
    fn projects_subagent_drops_spawn_tools() {
        let tools = vec![
            "read_files".to_string(),
            "spawn_agents".to_string(),
            "spawn_agent_inline".to_string(),
            "write_file".to_string(),
        ];
        let subagent = create_projects_subagent("m", &tools);
        assert_eq!(subagent["id"], FREEBUFF_PROJECTS_SUBAGENT_ID);
        assert_eq!(subagent["toolNames"], json!(["read_files", "write_file"]));
        assert!(subagent["spawnerPrompt"].as_str().unwrap().contains("At most 6 per call and 20 running at once."));
        assert_eq!(subagent["windowedFileReads"], true);
    }
}
