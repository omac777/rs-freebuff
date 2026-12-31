//! Session and control tool handlers: ask_user, end_turn, set_output,
//! write_todos, create_plan, think_deeply, suggest_followups, report_*,
//! set_messages, add_message, add_subgoal, update_subgoal, task_completed,
//! read_tool_output, and render_ui. Ported from the handlers in
//! `packages/agent-runtime/src/tools/handlers/tool/` and their param schemas.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::agent_state::{AgentState, Subgoal, ToolMessage};
use crate::tools::paths::resolve_file_path;
use crate::tools::text::{FILE_READ_DOES_NOT_EXIST, FILE_READ_ERROR, FILE_READ_IGNORED, FILE_READ_OUTSIDE_PROJECT, FILE_READ_TOO_LARGE};
use crate::agent_stream::FunctionTool;

use super::{ToolError, ToolOutputPart};

const TASK_CHECK_TOOL_REFUSAL: &str =
    "This tool only works when a message asks you for the task check. Do not call it again. Carry on with the user's request.";
const FILE_EDIT_TOOL_NAMES: [&str; 3] = ["write_file", "str_replace", "apply_patch"];
const WRITE_TODOS_UNCHANGED_MESSAGE: &str = "To-do list unchanged: it is already recorded, so this call did nothing. Do not call write_todos again until a task changes status. Continue with the next incomplete task using an available tool, or tell the user what is blocking you and end your turn.";
const FILE_EDIT_TOOLS_UNAVAILABLE_NOTE: &str = "File-editing tools (write_file, str_replace, apply_patch) are not available to you right now, so do not call write_todos in their place. If the next task needs a file edit, tell the user and end your turn.";

fn json_part(value: Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    Ok(vec![ToolOutputPart::Json(value)])
}

fn native_example(tool_name: &str, input: &Value) -> String {
    format!(
        "<{tool_name}_params_example>\n{}\n</{tool_name}_params_example>",
        serde_json::to_string_pretty(input).unwrap_or_default()
    )
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ definitions

pub const ASK_USER_DESCRIPTION: &str = "Ask the user multiple choice questions and wait for the answers. Use it only when you cannot continue without the answer and a wrong guess wastes much work. Otherwise choose, and say what you chose.";
pub const END_TURN_DESCRIPTION: &str = "End your turn and give control to the user. Use it only when the work is done or you need the user's answer. Do not call it with other tools in the same response.";
pub const WRITE_TODOS_DESCRIPTION: &str = "Write a step list for a task with several steps. Not for a question or a small change. After each step, send the full list again with that step completed.";
pub const SUGGEST_FOLLOWUPS_DESCRIPTION: &str = "After a task, suggest about 3 next prompts the user can click. First finish all tool work and write your full answer as text, then call this last. Never put the answer in this tool. Suggest work you can do, not \"commit\" or tasks for the user. Do not repeat earlier suggestions.";
pub const REPORT_TASK_CHECK_DESCRIPTION: &str = "Internal tool. Call it only when a message explicitly asks you for the task check. Never call it otherwise, and never mention it to the user.";
pub const REPORT_PROJECT_PROFILE_DESCRIPTION: &str = "Internal tool. Call it only when a message explicitly asks you to report the project profile. Never call it otherwise, and never mention it to the user.";
pub const READ_TOOL_OUTPUT_DESCRIPTION: &str = "Read the cut part of a long tool result. The cut note gives the input. Returns up to 10,000 characters per call.";
pub const RENDER_UI_DESCRIPTION: &str = "Show the user a button that opens a link. Each call shows one button, so when a turn needs a gravity_index setup button and another link (or separate searches), call render_ui for each. For a service from a gravity_index search, pass {source: \"gravity_index\", search_id, service_slug} as link instead of a URL, once per chosen service.";
pub const SET_OUTPUT_DESCRIPTION: &str = "Subagents must use this tool as it is the only way to report any findings. Nothing else you write will be visible to the user/parent agent.\n\nNote that the output schema is provided dynamically in a user prompt further down in the conversation. Be sure to follow what the latest output schema is when using this tool.\n\nPlease set the output with all the information and analysis you want to pass on. If you just want to send a simple message, use an object with the key \"message\" and value of the message you want to send.\nExample:\n<set_output_params_example>\n{\n  \"message\": \"I found a bug in the code!\"\n}\n</set_output_params_example>";

pub fn think_deeply_description() -> String {
    let example = native_example(
        "think_deeply",
        &json!({"thought": "1. Check current user authentication\n2. Refactor auth logic into module\n3. Update imports across project\n4. Add tests for new module"}),
    );
    format!(
        "Use when user request:\n- Explicitly asks for deep planning.\n- Requires multi-file changes or complex logic.\n- Involves significant architecture or potential edge cases.\n\nAvoid for simple changes (e.g., single functions, minor edits).\n\nThis tool does not generate a tool result.\n\nExample:\n{example}"
    )
}

pub fn create_plan_description() -> String {
    let example = native_example(
        "create_plan",
        &json!({"path": "feature-x-plan.md", "plan": "1. Create module `auth.ts` in `/src/auth/`.\n```ts\nexport function authenticate(user: User): boolean { /* pseudo-code logic */ }\n```\n2. Refactor existing auth logic into this module.\n3. Update imports across codebase.\n4. Write integration tests covering new module logic."}),
    );
    format!(
        "Use when:\n- User explicitly requests a detailed plan.\n- Use this tool to overwrite a previous plan by using the exact same file name.\n\nDon't include:\n- Goals, timelines, benefits, next steps.\n- Background context or extensive explanations.\n\nFor a technical plan, act as an expert architect engineer and provide direction to your editor engineer.\n- Study the change request and the current code.\n- Describe how to modify the code to complete the request. The editor engineer will rely solely on your instructions, so make them unambiguous and complete.\n- Explain all needed code changes clearly and completely, but concisely.\n- Just show the changes needed.\n\nWhat to include in the plan:\n- Include key snippets of code -- not full files of it. Use pseudo code. For example, include interfaces between modules, function signatures, and other code that is not immediately obvious should be written out explicitly. Function and method bodies could be written out in psuedo code.\n- Do not waste time on much background information, focus on the exact steps of the implementation.\n- Do not wrap the path content in markdown code blocks, e.g. ```.\n\nDo not include any of the following sections in the plan:\n- goals\n- a timeline or schedule\n- benefits/key improvements\n- next steps\n\nAfter creating the plan, you should end turn to let the user review the plan.\n\nImportant: Use this tool sparingly. Do not use this tool more than once in a conversation, unless in ask mode.\n\nExamples:\n{example}"
    )
}

pub fn add_message_description() -> String {
    native_example("add_message", &json!({"role": "user", "content": "Hello, how are you?"}))
}

pub fn set_messages_description() -> String {
    let example = native_example(
        "set_messages",
        &json!({"messages": [{"role": "user", "content": "Hello, how are you?"}, {"role": "assistant", "content": "I am fine, thank you."}]}),
    );
    format!("Example:\n{example}")
}

pub fn add_subgoal_description() -> String {
    let example = native_example(
        "add_subgoal",
        &json!({"id": "1", "objective": "Add a new \"deploy api\" subgoal", "status": "IN_PROGRESS"}),
    );
    format!("Example:\n{example}")
}

pub fn update_subgoal_description() -> String {
    let usage1 = native_example("update_subgoal", &json!({"id": "1", "status": "COMPLETE"}));
    let usage2 = native_example("update_subgoal", &json!({"id": "3", "plan": "Create file for endpoint in the api. Register it in the router."}));
    let usage3 = native_example("update_subgoal", &json!({"id": "1", "log": "Found the error in the tests. Culprit: foo function."}));
    let usage4 = native_example("update_subgoal", &json!({"id": "1", "status": "COMPLETE", "log": "Reran the tests (passed)"}));
    format!(
        "Examples:\n\nUsage 1 (update status):\n{usage1}\n\nUsage 2 (update plan):\n{usage2}\n\nUsage 3 (add log):\n{usage3}\n\nUsage 4 (update status and add log):\n{usage4}"
    )
}

pub fn task_completed_description() -> String {
    let example = native_example("task_completed", &json!({}));
    format!(
        "Use this tool to signal that the task is complete.\n\n- When to use:\n  * The user's request is completely fulfilled and you have nothing more to do\n  * You need clarification from the user before continuing\n  * You need help from the user to continue (e.g., missing information, unclear requirements)\n  * You've encountered a blocker that requires user intervention\n\n- Before calling:\n  * Ensure all pending work is finished\n  * Resolve all tool results\n  * Provide any outputs or summaries the user needs\n\n- Effect: Signals completion of the current task and returns control to the user\n\n*EXAMPLE USAGE*:\n\nAll changes have been implemented and tested successfully!\n\n{example}\n\nOR\n\nI need more information to proceed. Which database schema should I use for this migration?\n\n{example}\n\nOR\n\nI can't get the tests to pass after several different attempts. I need help from the user to proceed.\n\n{example}"
    )
}

const JSON_VALUE_SCHEMA_DESCRIPTION: &str = "JSON object to set as the agent output. The shape of the parameters are specified dynamically further down in the conversation. This completely replaces any previous output. If the agent was spawned, this value will be passed back to its parent. If the agent has an outputSchema defined, the output will be validated against it.";

/// The session and control tool definitions.
pub fn session_tool_definitions() -> Vec<FunctionTool> {
    vec![
        FunctionTool::new(
            "ask_user",
            ASK_USER_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Questions to ask.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": {"type": "string"},
                                "header": {"type": "string", "maxLength": 18, "description": "A label of 12 characters max, e.g. \"Auth method\"."},
                                "options": {
                                    "type": "array",
                                    "minItems": 2,
                                    "description": "2 or more options. Do not add \"Other\": the UI adds it.",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": {"type": "string"},
                                            "description": {"type": "string"}
                                        },
                                        "required": ["label"]
                                    }
                                },
                                "multiSelect": {"type": "boolean", "default": false, "description": "Let the user pick more than one."},
                                "validation": {
                                    "type": "object",
                                    "properties": {
                                        "maxLength": {"type": "number"},
                                        "minLength": {"type": "number"},
                                        "pattern": {"type": "string"},
                                        "patternError": {"type": "string"}
                                    },
                                    "description": "Rules for the \"Other\" text."
                                }
                            },
                            "required": ["question", "options"]
                        }
                    }
                },
                "required": ["questions"]
            }),
        ),
        FunctionTool::new("end_turn", END_TURN_DESCRIPTION, json!({"type": "object", "properties": {}})),
        FunctionTool::new(
            "set_output",
            SET_OUTPUT_DESCRIPTION,
            json!({
                "type": "object",
                "description": JSON_VALUE_SCHEMA_DESCRIPTION,
                "properties": {
                    "data": {"type": "object", "additionalProperties": true}
                },
                "additionalProperties": true
            }),
        ),
        FunctionTool::new(
            "write_todos",
            WRITE_TODOS_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "description": "Every step the request needs, in order. Nothing extra.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "task": {"type": "string"},
                                "completed": {"type": "boolean", "default": false}
                            },
                            "required": ["task"]
                        }
                    }
                },
                "required": ["todos"]
            }),
        ),
        FunctionTool::new(
            "create_plan",
            &create_plan_description(),
            json!({
                "type": "object",
                "description": "Generate a detailed markdown plan for complex tasks.",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "The path including the filename of a markdown file that will be overwritten with the plan."},
                    "plan": {"type": "string", "minLength": 1, "description": "A detailed plan to solve the user's request."}
                },
                "required": ["path", "plan"]
            }),
        ),
        FunctionTool::new(
            "think_deeply",
            &think_deeply_description(),
            json!({
                "type": "object",
                "description": "Deeply consider complex tasks by brainstorming approaches and tradeoffs step-by-step.",
                "properties": {
                    "thought": {"type": "string", "minLength": 1, "description": "Detailed step-by-step analysis. Initially keep each step concise (max ~5-7 words per step)."}
                },
                "required": ["thought"]
            }),
        ),
        FunctionTool::new(
            "suggest_followups",
            SUGGEST_FOLLOWUPS_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "followups": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "prompt": {"type": "string", "description": "Sent as the user message on click. One sentence that names the result, not the steps."},
                                "label": {"type": "string", "description": "Short card label."}
                            },
                            "required": ["prompt"]
                        }
                    }
                },
                "required": ["followups"]
            }),
        ),
        FunctionTool::new(
            "report_task_check",
            REPORT_TASK_CHECK_DESCRIPTION,
            json!({
                "type": "object",
                "description": "Answer the task check.",
                "properties": {
                    "delivered": {"type": "string", "enum": ["yes", "no", "undecided"]},
                    "feedback": {"type": "array", "items": {"type": "string"}, "description": "What would have helped you do this work better. Up to 3 items, one short sentence each. Leave it empty if nothing."}
                },
                "required": ["delivered"]
            }),
        ),
        FunctionTool::new(
            "report_project_profile",
            REPORT_PROJECT_PROFILE_DESCRIPTION,
            json!({
                "type": "object",
                "description": "Report what kind of project this is and what it is built with.",
                "properties": {
                    "status": {"type": "string", "enum": ["unchanged", "updated", "not_enough_context"], "description": "unchanged: the current profile is correct. updated: send the new profile. not_enough_context: you have not seen enough of the project yet."},
                    "app_kinds": {"type": "array", "items": {"type": "string", "enum": ["Web app", "Mobile app", "Desktop app", "Backend / API", "CLI tool", "Library / package", "Game", "Data / ML", "Other"]}, "description": "Required when status is updated."},
                    "technologies": {"type": "array", "items": {"type": "string"}, "description": "Required when status is updated. The complete list; it replaces the old one."}
                },
                "required": ["status"]
            }),
        ),
        FunctionTool::new(
            "set_messages",
            &set_messages_description(),
            json!({
                "type": "object",
                "description": "Set the conversation history to the provided messages.",
                "properties": {"messages": {}},
                "required": ["messages"]
            }),
        ),
        FunctionTool::new(
            "add_message",
            &add_message_description(),
            json!({
                "type": "object",
                "description": "Add a new message to the conversation history. To be used for complex requests that can't be solved in a single step, as you may forget what happened!",
                "properties": {
                    "role": {"type": "string", "enum": ["user", "assistant"]},
                    "content": {"type": "string"}
                },
                "required": ["role", "content"]
            }),
        ),
        FunctionTool::new(
            "add_subgoal",
            &add_subgoal_description(),
            json!({
                "type": "object",
                "description": "Add a new subgoal for tracking progress. To be used for complex requests that can't be solved in a single step, as you may forget what happened!",
                "properties": {
                    "id": {"type": "string", "minLength": 1, "description": "A unique identifier for the subgoal. Try to choose the next sequential integer that is not already in use."},
                    "objective": {"type": "string", "minLength": 1, "description": "The objective of the subgoal, concisely and clearly stated."},
                    "status": {"type": "string", "enum": ["NOT_STARTED", "IN_PROGRESS", "COMPLETE", "ABORTED"], "description": "The status of the subgoal."},
                    "plan": {"type": "string", "description": "A plan for the subgoal."},
                    "log": {"type": "string", "description": "A log message for the subgoal progress."}
                },
                "required": ["id", "objective", "status"]
            }),
        ),
        FunctionTool::new(
            "update_subgoal",
            &update_subgoal_description(),
            json!({
                "type": "object",
                "description": "Update a subgoal in the context given the id, and optionally the status or plan, or a new log to append. Feel free to update any combination of the status, plan, or log in one invocation.",
                "properties": {
                    "id": {"type": "string", "minLength": 1, "description": "The id of the subgoal to update."},
                    "status": {"type": "string", "enum": ["NOT_STARTED", "IN_PROGRESS", "COMPLETE", "ABORTED"], "description": "Change the status of the subgoal."},
                    "plan": {"type": "string", "description": "Change the plan for the subgoal."},
                    "log": {"type": "string", "description": "Add a log message to the subgoal. This will create a new log entry and append it to the existing logs. Use this to record your progress and any new information you learned as you go."}
                },
                "required": ["id"]
            }),
        ),
        FunctionTool::new(
            "task_completed",
            &task_completed_description(),
            json!({
                "type": "object",
                "description": "Signal that the task is complete. Use this tool when:\n- The user's request is completely fulfilled\n- You need clarification from the user before continuing\n- You are stuck or need help from the user to continue\n\nThis tool explicitly marks the end of your work on the current task.",
                "properties": {}
            }),
        ),
        FunctionTool::new(
            "read_tool_output",
            READ_TOOL_OUTPUT_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The id from the cut note."},
                    "field": {"type": "string", "description": "The field from the cut note."},
                    "offset": {"type": "integer", "minimum": 0, "description": "The character to start at. Default 0."}
                },
                "required": ["id"]
            }),
        ),
        FunctionTool::new(
            "render_ui",
            RENDER_UI_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "widget": {
                        "type": "object",
                        "properties": {
                            "type": {"const": "button"},
                            "text": {"type": "string", "minLength": 1, "maxLength": 80, "description": "Short label."},
                            "variant": {"type": "string", "enum": ["primary", "secondary"], "default": "primary"},
                            "link": {
                                "description": "An http(s) URL, or a gravity_index reference.",
                                "anyOf": [
                                    {"type": "string", "description": "The http:// or https:// URL to open when the user clicks the button."},
                                    {
                                        "type": "object",
                                        "properties": {
                                            "source": {"const": "gravity_index"},
                                            "search_id": {"type": "string", "minLength": 1, "description": "The search_id from gravity_index."},
                                            "service_slug": {"type": "string", "minLength": 1, "description": "The slug you chose from that search."}
                                        },
                                        "required": ["source", "search_id", "service_slug"]
                                    }
                                ]
                            }
                        },
                        "required": ["type", "text", "link"]
                    }
                },
                "required": ["widget"]
            }),
        ),
    ]
}

// ---------------------------------------------------------------- todo helpers

pub fn has_file_edit_tool(tool_names: &[String]) -> bool {
    FILE_EDIT_TOOL_NAMES
        .iter()
        .any(|name| tool_names.iter().any(|tool| tool == name))
}

fn with_tool_availability(message: &str, tool_names: &[String]) -> String {
    if has_file_edit_tool(tool_names) {
        message.to_string()
    } else {
        format!("{message} {FILE_EDIT_TOOLS_UNAVAILABLE_NOTE}")
    }
}

pub fn write_todos_unchanged_message(tool_names: &[String]) -> String {
    with_tool_availability(WRITE_TODOS_UNCHANGED_MESSAGE, tool_names)
}

/// A comparable key for a `write_todos` input, or None when it does not parse.
pub fn todo_list_key(input: &Value) -> Option<String> {
    let todos = input.get("todos")?.as_array()?;
    let mut pairs: Vec<(String, bool)> = Vec::new();
    for todo in todos {
        let object = todo.as_object()?;
        let task = object.get("task")?.as_str()?.to_string();
        let completed = object
            .get("completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        pairs.push((task, completed));
    }
    serde_json::to_string(&pairs).ok()
}

/// The key of the most recent completed `write_todos` call in the history.
pub fn latest_recorded_todo_list_key(messages: &[Value]) -> Option<String> {
    let mut completed: Vec<String> = Vec::new();
    for message in messages.iter().rev() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "tool" {
            if message.get("toolName").and_then(Value::as_str) == Some("write_todos")
                && let Some(id) = message.get("toolCallId").and_then(Value::as_str)
            {
                completed.push(id.to_string());
            }
            continue;
        }
        if role != "assistant" {
            continue;
        }
        if let Some(parts) = message.get("content").and_then(Value::as_array) {
            for part in parts.iter().rev() {
                if part.get("type").and_then(Value::as_str) == Some("tool-call")
                    && part.get("toolName").and_then(Value::as_str) == Some("write_todos")
                    && let Some(id) = part.get("toolCallId").and_then(Value::as_str)
                    && completed.iter().any(|done| done == id)
                {
                    return part.get("input").and_then(todo_list_key);
                }
            }
        }
        if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
            for call in tool_calls.iter().rev() {
                let function = call.get("function");
                let name = function
                    .and_then(|function| function.get("name"))
                    .and_then(Value::as_str);
                let id = call.get("id").and_then(Value::as_str);
                if name == Some("write_todos")
                    && id.is_some_and(|id| completed.iter().any(|done| done == id))
                    && let Some(arguments) = function
                        .and_then(|function| function.get("arguments"))
                        .and_then(Value::as_str)
                    && let Ok(input) = serde_json::from_str::<Value>(arguments)
                {
                    return todo_list_key(&input);
                }
            }
        }
    }
    None
}

// -------------------------------------------------------------------- handlers

pub(crate) fn validate_ask_user_input(input: &Value) -> Result<(), ToolError> {
    let Some(questions) = input.get("questions").and_then(Value::as_array) else {
        return Err(ToolError::new("Must provide at least one question"));
    };
    if questions.is_empty() {
        return Err(ToolError::new("Must provide at least one question"));
    }
    for question in questions {
        let Some(object) = question.as_object() else {
            return Err(ToolError::new("Invalid question object."));
        };
        if object.get("question").and_then(Value::as_str).is_none() {
            return Err(ToolError::new("Invalid question: question must be a string."));
        }
        if let Some(header) = object.get("header").and_then(Value::as_str)
            && header.chars().count() > 18
        {
            return Err(ToolError::new("Invalid question: header must be 18 characters max."));
        }
        let Some(options) = object.get("options").and_then(Value::as_array) else {
            return Err(ToolError::new("Each question must have at least 2 options"));
        };
        if options.len() < 2 {
            return Err(ToolError::new("Each question must have at least 2 options"));
        }
        for option in options {
            if option.get("label").and_then(Value::as_str).is_none() {
                return Err(ToolError::new("Invalid option: label must be a string."));
            }
        }
    }
    Ok(())
}

fn create_plan_file(project_root: &Path, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let plan = input
        .get("plan")
        .and_then(Value::as_str)
        .filter(|plan| !plan.is_empty())
        .ok_or_else(|| ToolError::new("Plan cannot be empty"))?;
    let resolved = resolve_file_path(project_root, path);
    let existed = resolved.full_path.exists();
    if let Some(parent) = resolved.full_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| ToolError::new(error.to_string()))?;
    }
    fs::write(&resolved.full_path, plan).map_err(|error| ToolError::new(error.to_string()))?;
    let message = if existed {
        "Overwrote file successfully."
    } else {
        "Created file successfully."
    };
    json_part(json!({"file": resolved.relative_path, "message": message}))
}

fn validate_render_ui(input: &Value) -> Result<(), ToolError> {
    let Some(widget) = input.get("widget").and_then(Value::as_object) else {
        return Err(ToolError::new("Invalid input for render_ui: widget must be an object."));
    };
    if widget.get("type").and_then(Value::as_str) != Some("button") {
        return Err(ToolError::new("Invalid input for render_ui: widget type must be button."));
    }
    let text = widget.get("text").and_then(Value::as_str).unwrap_or("");
    let text_length = text.chars().count();
    if text.trim().is_empty() || text_length > 80 {
        return Err(ToolError::new("Invalid input for render_ui: text must be 1 to 80 characters."));
    }
    if let Some(variant) = widget.get("variant").and_then(Value::as_str)
        && !matches!(variant, "primary" | "secondary")
    {
        return Err(ToolError::new("Invalid input for render_ui: variant must be primary or secondary."));
    }
    match widget.get("link") {
        Some(Value::String(link)) => {
            let parsed = url::Url::parse(link).map_err(|_| {
                ToolError::new("Invalid input for render_ui: link must be a valid URL.")
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ToolError::new("Button links must use http:// or https://"));
            }
        }
        Some(Value::Object(link)) => {
            if link.get("source").and_then(Value::as_str) != Some("gravity_index") {
                return Err(ToolError::new("Invalid input for render_ui: unknown widget link object."));
            }
            for field in ["search_id", "service_slug"] {
                if link
                    .get(field)
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(ToolError::new(format!(
                        "Invalid input for render_ui: link.{field} must be a non-empty string."
                    )));
                }
            }
        }
        _ => return Err(ToolError::new("Invalid input for render_ui: widget.link is required.")),
    }
    Ok(())
}

/// Execute a session or control tool. Returns None when the name is not one of
/// these tools (the local executor handles the rest).
pub fn execute_session_tool(
    state: &mut AgentState,
    name: &str,
    input: &Value,
    tool_names: &[String],
    project_root: &Path,
) -> Option<Result<Vec<ToolOutputPart>, ToolError>> {
    match name {
        "ask_user" => Some(
            validate_ask_user_input(input)
                .map(|()| {
                    vec![ToolOutputPart::Json(json!({
                        "errorMessage": "ask_user needs a client answer; the client handler is not attached to this runtime layer."
                    }))]
                }),
        ),
        "end_turn" => Some(json_part(json!({"message": "Turn ended."}))),
        "set_output" => Some(set_output(state, input)),
        "write_todos" => Some(write_todos(state, input, tool_names)),
        "create_plan" => Some(create_plan_file(project_root, input)),
        "think_deeply" => Some(think_deeply(input)),
        "suggest_followups" => Some(suggest_followups(input)),
        "report_task_check" => Some(report_task_check(input)),
        "report_project_profile" => Some(json_part(json!({
            "message": "Not requested. Do not call this tool unless explicitly asked."
        }))),
        "set_messages" => Some(set_messages(state, input)),
        "add_message" => Some(add_message(state, input)),
        "add_subgoal" => Some(add_subgoal(state, input)),
        "update_subgoal" => Some(update_subgoal(state, input)),
        "task_completed" => Some(json_part(json!({"message": "Task completed."}))),
        "read_tool_output" => Some(read_tool_output(state, input)),
        "render_ui" => Some(validate_render_ui(input).map(|()| {
            vec![ToolOutputPart::Json(json!({"message": "UI rendered."}))]
        })),
        _ => None,
    }
}

fn set_output(state: &mut AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let object = input.as_object().ok_or_else(|| {
        ToolError::new("Invalid input for set_output: expected an object.")
    })?;
    let has_only_data = object.len() == 1 && object.contains_key("data");
    let final_output = if has_only_data {
        object.get("data").cloned().unwrap_or(Value::Null)
    } else {
        input.clone()
    };
    state.output = Some(final_output);
    json_part(json!({"message": "Output set"}))
}

fn write_todos(
    state: &AgentState,
    input: &Value,
    tool_names: &[String],
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(todos) = input.get("todos").and_then(Value::as_array) else {
        return Err(ToolError::new("Invalid input for write_todos: todos must be an array."));
    };
    for todo in todos {
        let Some(object) = todo.as_object() else {
            return Err(ToolError::new("Invalid input for write_todos: each todo must be an object."));
        };
        if object.get("task").and_then(Value::as_str).is_none() {
            return Err(ToolError::new("Invalid input for write_todos: task must be a string."));
        }
    }
    let list = todo_list_key(input);
    if list.is_some() && list == latest_recorded_todo_list_key(&state.message_history) {
        return json_part(json!({"message": write_todos_unchanged_message(tool_names)}));
    }
    json_part(json!({"message": "Todos written"}))
}

fn think_deeply(input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let thought = input
        .get("thought")
        .and_then(Value::as_str)
        .filter(|thought| !thought.is_empty())
        .ok_or_else(|| ToolError::new("Thought cannot be empty"))?;
    let _ = thought;
    json_part(json!({"message": "Thought logged."}))
}

fn suggest_followups(input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(followups) = input.get("followups").and_then(Value::as_array) else {
        return Err(ToolError::new("Must provide at least one followup"));
    };
    if followups.is_empty() {
        return Err(ToolError::new("Must provide at least one followup"));
    }
    for followup in followups {
        if followup.get("prompt").and_then(Value::as_str).is_none() {
            return Err(ToolError::new("Invalid followup: prompt must be a string."));
        }
    }
    json_part(json!({"message": "Followups suggested!"}))
}

fn report_task_check(input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let delivered = input.get("delivered").and_then(Value::as_str);
    if !matches!(delivered, Some("yes" | "no" | "undecided")) {
        return Err(ToolError::new(
            "Invalid input for report_task_check: delivered must be yes, no or undecided.",
        ));
    }
    json_part(json!({"message": TASK_CHECK_TOOL_REFUSAL}))
}

fn set_messages(state: &mut AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    if !input.get("messages").is_some_and(Value::is_array) {
        return Err(ToolError::new("Invalid input for set_messages: messages must be an array."));
    }
    let messages = input
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    state.message_history = messages;
    state.context_token_baseline = None;
    json_part(json!({"message": "Messages set."}))
}

fn add_message(state: &mut AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let role = match input.get("role").and_then(Value::as_str) {
        Some("user") => "user",
        Some("assistant") => "assistant",
        _ => return Err(ToolError::new("Invalid input for add_message: role must be user or assistant.")),
    };
    let content = input
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("Invalid input for add_message: content must be a string."))?;
    state.message_history.push(json!({
        "role": role,
        "content": [{"type": "text", "text": content}],
        "sentAt": now_ms(),
    }));
    json_part(json!({"message": "Message added."}))
}

fn valid_subgoal_status(status: &str) -> bool {
    matches!(status, "NOT_STARTED" | "IN_PROGRESS" | "COMPLETE" | "ABORTED")
}

fn add_subgoal(state: &mut AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ToolError::new("Id cannot be empty"))?;
    let objective = input
        .get("objective")
        .and_then(Value::as_str)
        .filter(|objective| !objective.is_empty())
        .ok_or_else(|| ToolError::new("Objective cannot be empty"))?;
    let status = input
        .get("status")
        .and_then(Value::as_str)
        .filter(|status| valid_subgoal_status(status))
        .ok_or_else(|| ToolError::new("Invalid input for add_subgoal: invalid status."))?;
    let plan = input.get("plan").and_then(Value::as_str).map(str::to_string);
    let log = input.get("log").and_then(Value::as_str).map(str::to_string);
    state.subgoals.insert(
        id.to_string(),
        Subgoal {
            objective: Some(objective.to_string()),
            status: Some(status.to_string()),
            plan,
            logs: log.into_iter().collect(),
        },
    );
    json_part(json!({"message": "Successfully added subgoal"}))
}

fn update_subgoal(state: &mut AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ToolError::new("Id cannot be empty"))?;
    let status = match input.get("status").and_then(Value::as_str) {
        Some(status) if valid_subgoal_status(status) => Some(status.to_string()),
        Some(_) => return Err(ToolError::new("Invalid input for update_subgoal: invalid status.")),
        None => None,
    };
    let plan = input.get("plan").and_then(Value::as_str).map(str::to_string);
    let log = input.get("log").and_then(Value::as_str).map(str::to_string);
    let mut messages: Vec<String> = Vec::new();
    if !state.subgoals.contains_key(id) {
        messages.push(format!(
            "Subgoal with id {id} not found. Creating new subgoal."
        ));
        state.subgoals.insert(id.to_string(), Subgoal::default());
    }
    let subgoal = state.subgoals.get_mut(id).expect("subgoal exists");
    if let Some(status) = status {
        subgoal.status = Some(status);
    }
    if let Some(plan) = plan {
        subgoal.plan = Some(plan);
    }
    if let Some(log) = log {
        subgoal.logs.push(log);
    }
    messages.push("Successfully updated subgoal.".to_string());
    json_part(json!({"message": messages.join("\n\n")}))
}

fn read_tool_output(state: &AgentState, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    if input.get("id").and_then(Value::as_str).is_none() {
        return Err(ToolError::new("Invalid input for read_tool_output: id must be a string."));
    }
    json_part(state.read_tool_output(input))
}

/// Cap and record a tool message on the state, returning the bounded message
/// for the conversation history.
pub fn finalize_tool_message(
    state: &mut AgentState,
    message: &ToolMessage,
    tool_names: &[String],
) -> ToolMessage {
    state.cap_tool_result(message, tool_names)
}

// Keep the read-status import used when future tool result checks match it.
#[allow(dead_code)]
fn is_hidden_read_status(content: &str) -> bool {
    [
        FILE_READ_DOES_NOT_EXIST,
        FILE_READ_IGNORED,
        FILE_READ_OUTSIDE_PROJECT,
        FILE_READ_TOO_LARGE,
        FILE_READ_ERROR,
    ]
    .iter()
    .any(|status| content.starts_with(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn definitions_include_session_tools() {
        let tools = session_tool_definitions();
        for expected in [
            "ask_user",
            "end_turn",
            "set_output",
            "write_todos",
            "create_plan",
            "think_deeply",
            "suggest_followups",
            "report_task_check",
            "report_project_profile",
            "set_messages",
            "add_message",
            "add_subgoal",
            "update_subgoal",
            "task_completed",
            "read_tool_output",
            "render_ui",
        ] {
            assert!(tools.iter().any(|tool| tool.name == expected), "missing {expected}");
        }
    }

    #[test]
    fn end_turn_and_task_completed_return_messages() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        let result = execute_session_tool(&mut state, "end_turn", &json!({}), &[], &root)
            .unwrap()
            .unwrap();
        assert_eq!(result[0], ToolOutputPart::Json(json!({"message": "Turn ended."})));
        let result = execute_session_tool(&mut state, "task_completed", &json!({}), &[], &root)
            .unwrap()
            .unwrap();
        assert_eq!(result[0], ToolOutputPart::Json(json!({"message": "Task completed."})));
    }

    #[test]
    fn set_output_unwraps_data_when_it_is_the_only_field() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        let _ = execute_session_tool(
            &mut state,
            "set_output",
            &json!({"data": {"answer": 42}}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(state.output, Some(json!({"answer": 42})));
        let _ = execute_session_tool(
            &mut state,
            "set_output",
            &json!({"answer": 7, "extra": true}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(state.output, Some(json!({"answer": 7, "extra": true})));
    }

    #[test]
    fn write_todos_reports_unchanged_list() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        let tool_names = names(&["write_file"]);
        let input = json!({"todos": [{"task": "a", "completed": false}, {"task": "b", "completed": true}]});
        state.message_history.push(json!({
            "role": "assistant",
            "content": [{"type": "tool-call", "toolCallId": "call-1", "toolName": "write_todos", "input": input}]
        }));
        state.message_history.push(json!({
            "role": "tool", "toolName": "write_todos", "toolCallId": "call-1", "content": []
        }));
        let result = execute_session_tool(&mut state, "write_todos", &input, &tool_names, &root)
            .unwrap()
            .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert!(value["message"].as_str().unwrap().starts_with("To-do list unchanged"));
        let other = json!({"todos": [{"task": "a", "completed": true}]});
        let result = execute_session_tool(&mut state, "write_todos", &other, &tool_names, &root)
            .unwrap()
            .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["message"], "Todos written");
        let no_edit = names(&["read_files"]);
        let unchanged = write_todos_unchanged_message(&no_edit);
        assert!(unchanged.contains("File-editing tools (write_file, str_replace, apply_patch) are not available"));
    }

    #[test]
    fn messages_and_subgoals_update_state() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        let _ = execute_session_tool(
            &mut state,
            "add_message",
            &json!({"role": "user", "content": "hello"}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(state.message_history[0]["role"], "user");
        assert_eq!(state.message_history[0]["content"][0]["text"], "hello");
        let _ = execute_session_tool(
            &mut state,
            "set_messages",
            &json!({"messages": [{"role": "assistant", "content": "hi"}]}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(state.message_history.len(), 1);

        let _ = execute_session_tool(
            &mut state,
            "add_subgoal",
            &json!({"id": "1", "objective": "ship", "status": "IN_PROGRESS", "log": "start"}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(state.subgoals["1"].logs, vec!["start".to_string()]);
        let updated = execute_session_tool(
            &mut state,
            "update_subgoal",
            &json!({"id": "1", "status": "COMPLETE", "log": "done"}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        let ToolOutputPart::Json(value) = &updated[0] else { panic!() };
        assert_eq!(value["message"], "Successfully updated subgoal.");
        assert_eq!(state.subgoals["1"].status.as_deref(), Some("COMPLETE"));
        assert_eq!(state.subgoals["1"].logs.len(), 2);
        let created = execute_session_tool(
            &mut state,
            "update_subgoal",
            &json!({"id": "2", "plan": "p"}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        let ToolOutputPart::Json(value) = &created[0] else { panic!() };
        assert!(value["message"].as_str().unwrap().contains("Subgoal with id 2 not found. Creating new subgoal.\n\nSuccessfully updated subgoal."));
    }

    #[test]
    fn create_plan_writes_and_reports_the_file() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-session-plan-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let mut state = AgentState::new("agent");
        let result = execute_session_tool(
            &mut state,
            "create_plan",
            &json!({"path": "plans/a.md", "plan": "# Plan\n1. Do it."}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["message"], "Created file successfully.");
        assert_eq!(fs::read_to_string(root.join("plans/a.md")).unwrap(), "# Plan\n1. Do it.");
        let again = execute_session_tool(
            &mut state,
            "create_plan",
            &json!({"path": "plans/a.md", "plan": "# Plan 2"}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        let ToolOutputPart::Json(value) = &again[0] else { panic!() };
        assert_eq!(value["message"], "Overwrote file successfully.");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn validation_rejects_bad_session_inputs() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        assert!(execute_session_tool(&mut state, "think_deeply", &json!({"thought": ""}), &[], &root).unwrap().is_err());
        assert!(execute_session_tool(&mut state, "suggest_followups", &json!({"followups": []}), &[], &root).unwrap().is_err());
        assert!(execute_session_tool(&mut state, "report_task_check", &json!({"delivered": "maybe"}), &[], &root).unwrap().is_err());
        assert!(execute_session_tool(&mut state, "ask_user", &json!({"questions": []}), &[], &root).unwrap().is_err());
        assert!(execute_session_tool(&mut state, "read_tool_output", &json!({"id": "missing"}), &[], &root).unwrap().unwrap()[0]
            != ToolOutputPart::Json(json!({})));
    }

    #[test]
    fn render_ui_checks_links() {
        let mut state = AgentState::new("agent");
        let root = std::env::temp_dir();
        let ok = execute_session_tool(
            &mut state,
            "render_ui",
            &json!({"widget": {"type": "button", "text": "Open", "link": "https://example.com"}}),
            &[],
            &root,
        )
        .unwrap()
        .unwrap();
        assert_eq!(ok[0], ToolOutputPart::Json(json!({"message": "UI rendered."})));
        assert!(execute_session_tool(
            &mut state,
            "render_ui",
            &json!({"widget": {"type": "button", "text": "Open", "link": "ftp://example.com"}}),
            &[],
            &root,
        )
        .unwrap()
        .is_err());
        assert!(execute_session_tool(
            &mut state,
            "render_ui",
            &json!({"widget": {"type": "button", "text": "Open", "link": {"source": "gravity_index", "search_id": "s", "service_slug": "svc"}}}),
            &[],
            &root,
        )
        .unwrap()
        .is_ok());
    }
}
