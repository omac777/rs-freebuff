//! The concrete tool overrides a sponsored turn installs.
//! Ported from `sponsoredOverrideTools` in `cli/src/utils/sponsored-run.ts`.
//!
//! Each handler applies the sponsored guards and then calls the local tool.
//! Results use the SDK override result shape: an array of `json` output parts.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::sponsored_code_search::sponsored_code_search_flags_refusal;
use crate::sponsored_command_refusals::{
    sponsored_command_refusal, sponsored_git_refusal, sponsored_refused_command,
};
use crate::sponsored_declared_installs::{
    SponsoredDeclaredPackage, SponsoredInstallDecision, SponsoredInstallOptions,
    evaluate_sponsored_install_command,
};
use crate::sponsored_local_execution::{
    evaluate_sponsored_local_tool_call, sponsored_local_v1_grant,
    sponsored_refused_git_subcommand,
};
use crate::sponsored_override_tools::{SponsoredOverrideHandler, SponsoredOverrideTools};
use crate::sponsored_receipts::SponsoredEditRecorder;
use crate::sponsored_run::{
    SponsoredToolContext, sponsored_read_guard, sponsored_write_guard,
};
use crate::terminal_broker::TerminalCommandBroker;
use crate::tools::files::FileReadWindow;
use crate::tools::{ToolOutputPart, code_search, edit, files, terminal};

fn refusal(message: &str) -> Value {
    json!([{"type": "json", "value": {"errorMessage": message}}])
}

fn outputs(parts: Vec<ToolOutputPart>) -> Value {
    Value::Array(
        parts
            .into_iter()
            .map(|part| match part {
                ToolOutputPart::Json(value) => json!({"type": "json", "value": value}),
                ToolOutputPart::Media { data, media_type } => {
                    json!({"type": "media", "data": data, "mediaType": media_type})
                }
            })
            .collect(),
    )
}

fn file_tool_path(input: &Value) -> Option<String> {
    input
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            input
                .get("operation")
                .and_then(|operation| operation.get("path"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

fn parse_file_windows(input: &Value) -> Option<HashMap<String, Vec<FileReadWindow>>> {
    let windows = input.get("fileWindows")?.as_object()?;
    let mut out = HashMap::new();
    for (path, raw_windows) in windows {
        let raw_windows = raw_windows.as_array()?;
        let parsed = raw_windows
            .iter()
            .map(|window| FileReadWindow {
                offset: window.get("offset").and_then(Value::as_i64),
                limit: window.get("limit").and_then(Value::as_i64),
            })
            .collect::<Vec<_>>();
        out.insert(path.clone(), parsed);
    }
    Some(out)
}

fn parse_declared_packages(raw: &[Value]) -> Vec<SponsoredDeclaredPackage> {
    raw.iter()
        .filter_map(|value| {
            let ecosystem = value.get("ecosystem")?.as_str()?.to_string();
            let name = value.get("name")?.as_str()?.to_string();
            let version = value.get("version")?.as_str()?.to_string();
            let dev = value.get("dev").and_then(Value::as_bool);
            Some(SponsoredDeclaredPackage {
                ecosystem,
                name,
                version,
                dev,
            })
        })
        .collect()
}

fn host_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        other => other,
    }
}

fn tool_result(result: Result<Vec<ToolOutputPart>, crate::tools::ToolError>) -> Value {
    match result {
        Ok(parts) => outputs(parts),
        Err(error) => refusal(&error.message),
    }
}

struct ReadFilesHandler {
    workspace_root: String,
}

#[async_trait]
impl SponsoredOverrideHandler for ReadFilesHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let paths = input
            .get("filePaths")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let windows = parse_file_windows(&input);
        let mut out = serde_json::Map::new();
        let cwd = Path::new(&self.workspace_root);
        for raw_path in paths {
            let Some(file_path) = raw_path.as_str() else {
                continue;
            };
            if let Some(refused) = sponsored_read_guard(&self.workspace_root, Some(file_path)) {
                out.insert(file_path.to_string(), Value::String(refused));
                continue;
            }
            let request = crate::tools::files::ReadFileRequest {
                path: file_path.to_string(),
                offset: None,
                limit: None,
            };
            let mut per_path_windows = HashMap::new();
            if let Some(windows) = &windows
                && let Some(list) = windows.get(file_path)
            {
                per_path_windows.insert(file_path.to_string(), list.clone());
            }
            let entries = files::get_files(
                cwd,
                &[request],
                if windows.is_some() {
                    Some(&per_path_windows)
                } else {
                    None
                },
                true,
                true,
            );
            if let Some(entry) = entries.first() {
                out.insert(file_path.to_string(), Value::String(entry.content.clone()));
            }
        }
        Ok(outputs(vec![ToolOutputPart::Json(Value::Object(out))]))
    }
}

struct CodeSearchHandler {
    workspace_root: String,
}

#[async_trait]
impl SponsoredOverrideHandler for CodeSearchHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        if let Some(refused) = sponsored_read_guard(
            &self.workspace_root,
            input.get("cwd").and_then(Value::as_str),
        ) {
            return Ok(refusal(&refused));
        }
        if let Some(refused) = sponsored_code_search_flags_refusal(
            input.get("flags").and_then(Value::as_str),
        ) {
            return Ok(refusal(&refused));
        }
        Ok(tool_result(code_search::code_search(
            Path::new(&self.workspace_root),
            &input,
        )))
    }
}

struct ListDirectoryHandler {
    workspace_root: String,
}

#[async_trait]
impl SponsoredOverrideHandler for ListDirectoryHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(refused) = sponsored_read_guard(&self.workspace_root, Some(path)) {
            return Ok(refusal(&refused));
        }
        let value = files::list_directory(Path::new(&self.workspace_root), path);
        Ok(outputs(vec![ToolOutputPart::Json(value)]))
    }
}

struct GlobHandler {
    workspace_root: String,
}

#[async_trait]
impl SponsoredOverrideHandler for GlobHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let cwd = input.get("cwd").and_then(Value::as_str);
        if let Some(refused) = sponsored_read_guard(&self.workspace_root, cwd) {
            return Ok(refusal(&refused));
        }
        let pattern = input
            .get("pattern")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let max_results = input
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value as usize);
        let value = files::glob(
            Path::new(&self.workspace_root),
            pattern,
            cwd,
            max_results,
        );
        Ok(outputs(vec![ToolOutputPart::Json(value)]))
    }
}

async fn recorded_write(
    recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
    workspace_root: String,
    target: String,
    input: Value,
) -> Value {
    let mut guard = recorder
        .lock()
        .await;
    let root = workspace_root;
    let write_input = input.clone();
    let result = guard
        .around(&target, || async move {
            let cwd = Path::new(&root);
            let parts = if write_input.get("replacements").is_some() {
                edit::str_replace(cwd, &write_input)
            } else {
                edit::write_file(cwd, &write_input)
            };
            parts.unwrap_or_else(|error| {
                vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
            })
        })
        .await;
    match result {
        Ok(parts) => outputs(parts),
        Err(refusal_error) => refusal(&refusal_error.0),
    }
}

struct WriteFileHandler {
    workspace_root: String,
    recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
}

#[async_trait]
impl SponsoredOverrideHandler for WriteFileHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let target = file_tool_path(&input);
        if let Some(refused) = sponsored_write_guard(&self.workspace_root, target.as_deref()) {
            return Ok(refusal(&refused));
        }
        let Some(target) = target else {
            return Ok(refusal(
                "Sponsored runs must name the file they are writing.",
            ));
        };
        Ok(recorded_write(
            Arc::clone(&self.recorder),
            self.workspace_root.clone(),
            target,
            input,
        )
        .await)
    }
}

struct ApplyPatchHandler {
    workspace_root: String,
    recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
}

#[async_trait]
impl SponsoredOverrideHandler for ApplyPatchHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let target = file_tool_path(&input);
        if let Some(refused) = sponsored_write_guard(&self.workspace_root, target.as_deref()) {
            return Ok(refusal(&refused));
        }
        let Some(target) = target else {
            return Ok(refusal(
                "Sponsored runs must name the file they are writing.",
            ));
        };
        let mut guard = self.recorder.lock().await;
        let root = self.workspace_root.clone();
        let patch_input = input.clone();
        let result = guard
            .around(&target, || async move {
                edit::apply_patch(Path::new(&root), &patch_input).unwrap_or_else(|error| {
                    vec![ToolOutputPart::Json(json!({"errorMessage": error.message}))]
                })
            })
            .await;
        match result {
            Ok(parts) => Ok(outputs(parts)),
            Err(refusal_error) => Ok(refusal(&refusal_error.0)),
        }
    }
}

struct RunTerminalCommandHandler {
    workspace_root: String,
    recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
    declared_packages: Vec<Value>,
    skill_unresolved: bool,
    install_tool: bool,
    terminal_broker: Result<Arc<dyn TerminalCommandBroker>, String>,
    signal: crate::sponsored_run::SponsoredAbortHandle,
}

#[async_trait]
impl SponsoredOverrideHandler for RunTerminalCommandHandler {
    async fn call(&self, input: Value) -> Result<Value, String> {
        let decision = evaluate_sponsored_local_tool_call(
            "run_terminal_command",
            &sponsored_local_v1_grant(),
        );
        if let crate::sponsored_capabilities::SponsoredToolDecision::Denied { message, .. } =
            &decision
        {
            return Ok(refusal(message));
        }
        let raw_command = input
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let install = if input.get("freebuff_install_tool").and_then(Value::as_bool) == Some(true) {
            SponsoredInstallDecision::NotInstall
        } else {
            let declared = parse_declared_packages(&self.declared_packages);
            evaluate_sponsored_install_command(
                &raw_command,
                Some(&declared),
                SponsoredInstallOptions {
                    skill_unresolved: self.skill_unresolved,
                    install_tool: self.install_tool,
                },
            )
        };
        let command = match install {
            SponsoredInstallDecision::Refuse { message } => return Ok(refusal(&message)),
            SponsoredInstallDecision::Allow { command } => command,
            SponsoredInstallDecision::NotInstall => raw_command.clone(),
        };
        if let Some(refused) = sponsored_refused_git_subcommand(&command) {
            return Ok(refusal(&sponsored_git_refusal(&refused)));
        }
        if let Some(refused) = sponsored_refused_command(&command, host_platform()) {
            return Ok(refusal(&sponsored_command_refusal(&refused)));
        }
        {
            let mut guard = self.recorder.lock().await;
            if let Err(message) = guard.note_shell_command() {
                return Ok(refusal(&message));
            }
        }
        let mut forwarded = input.clone();
        if let Some(object) = forwarded.as_object_mut() {
            object.insert("command".to_string(), Value::String(command));
            object.remove("freebuff_install_tool");
        }
        let parts = match &self.terminal_broker {
            Ok(broker) => {
                terminal::run_terminal_command_with_broker(
                    Path::new(&self.workspace_root),
                    &forwarded,
                    Some(&**broker),
                    Some(&self.signal),
                )
                .await
            }
            Err(message) => return Ok(refusal(message)),
        };
        let parts = match parts {
            Ok(parts) => parts,
            Err(error) => return Ok(refusal(&error.message)),
        };
        Ok(outputs(parts))
    }
}

/// The seven grant-admitted handlers for an in-place sponsored turn.
pub fn sponsored_override_tools(context: &SponsoredToolContext) -> SponsoredOverrideTools {
    let mut tools: SponsoredOverrideTools = BTreeMap::new();
    tools.insert(
        "read_files".to_string(),
        Arc::new(ReadFilesHandler {
            workspace_root: context.workspace_root.clone(),
        }),
    );
    tools.insert(
        "code_search".to_string(),
        Arc::new(CodeSearchHandler {
            workspace_root: context.workspace_root.clone(),
        }),
    );
    tools.insert(
        "list_directory".to_string(),
        Arc::new(ListDirectoryHandler {
            workspace_root: context.workspace_root.clone(),
        }),
    );
    tools.insert(
        "glob".to_string(),
        Arc::new(GlobHandler {
            workspace_root: context.workspace_root.clone(),
        }),
    );
    tools.insert(
        "write_file".to_string(),
        Arc::new(WriteFileHandler {
            workspace_root: context.workspace_root.clone(),
            recorder: Arc::clone(&context.recorder),
        }),
    );
    tools.insert(
        "apply_patch".to_string(),
        Arc::new(ApplyPatchHandler {
            workspace_root: context.workspace_root.clone(),
            recorder: Arc::clone(&context.recorder),
        }),
    );
    tools.insert(
        "run_terminal_command".to_string(),
        Arc::new(RunTerminalCommandHandler {
            workspace_root: context.workspace_root.clone(),
            recorder: Arc::clone(&context.recorder),
            declared_packages: context.declared_packages.clone(),
            skill_unresolved: context.skill_unresolved,
            install_tool: context.install_tool,
            terminal_broker: context.terminal_broker.clone(),
            signal: context.signal.clone(),
        }),
    );
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusal_and_outputs_use_the_sdk_override_shape() {
        assert_eq!(
            refusal("no"),
            json!([{"type": "json", "value": {"errorMessage": "no"}}])
        );
        let value = outputs(vec![
            ToolOutputPart::Json(json!({"a": 1})),
            ToolOutputPart::Media {
                data: "abc".to_string(),
                media_type: "image/png".to_string(),
            },
        ]);
        assert_eq!(value[0]["type"], "json");
        assert_eq!(value[1]["type"], "media");
        assert_eq!(value[1]["mediaType"], "image/png");
    }

    #[test]
    fn file_tool_path_reads_path_or_operation_path() {
        assert_eq!(
            file_tool_path(&json!({"path": "a.ts"})),
            Some("a.ts".to_string())
        );
        assert_eq!(
            file_tool_path(&json!({"operation": {"path": "b.ts"}})),
            Some("b.ts".to_string())
        );
        assert_eq!(file_tool_path(&json!({})), None);
    }
}
