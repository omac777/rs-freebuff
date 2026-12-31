//! Proposed-file tools, ported from
//! `packages/agent-runtime/src/tools/handlers/tool/{propose-write-file,propose-str-replace,proposed-content-store}.ts`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::tools::edit::{Replacement, StrReplaceOutcome, process_str_replace, read_optional_file};
use crate::tools::text::{create_bounded_patch, hunk_only};

use super::{ToolError, ToolOutputPart};

pub const PROPOSE_WRITE_FILE_DESCRIPTION: &str = "Propose creating or editing a file without actually applying the changes.\n\nThis tool works identically to write_file but the changes are not written to disk. Instead, it returns the unified diff of what would change. Each call overwrites the previous call.\n\nFormat the `content` parameter with the entire content of the file.\n\nThis tool is to be used in subagents.\n\nExample - Simple file creation:\n<propose_write_file_params_example>\n{\n  \"path\": \"new-file.ts\",\n  \"instructions\": \"Prints Hello, world\",\n  \"content\": \"console.log(\\\"Hello, world!\\\");\"\n}\n</propose_write_file_params_example>\n\nExample - Overwriting a file:\n<propose_write_file_params_example>\n{\n  \"path\": \"foo.ts\",\n  \"instructions\": \"Update foo function\",\n  \"content\": \"function foo() {\\n  doSomethingNew();\\n}\\n\\nfunction bar() {\\n  doSomethingOld();\\n}\\n\"\n}\n</propose_write_file_params_example>";

pub const PROPOSE_STR_REPLACE_DESCRIPTION: &str = "Propose edits to a file without actually applying them. Use this tool when you want to draft changes that will be reviewed before being applied.\n\nThis tool works identically to str_replace but the changes are not written to disk. Instead, it returns the unified diff of what would change. Multiple propose calls on the same file will stack correctly.\n\nExample:\n<propose_str_replace_params_example>\n{\n  \"path\": \"path/to/file\",\n  \"replacements\": [\n    {\n      \"oldString\": \"This is the old string\",\n      \"newString\": \"This is the new string\"\n    },\n    {\n      \"oldString\": \"\\nfoo:\",\n      \"newString\": \"\\nbar:\",\n      \"allowMultiple\": true\n    }\n  ]\n}\n</propose_str_replace_params_example>";

/// Proposed file content by run id and path, so propose calls on the same file
/// stack correctly within one run.
#[derive(Debug, Clone, Default)]
pub struct ProposedContentStore {
    by_run: BTreeMap<String, BTreeMap<String, Option<String>>>,
}

impl ProposedContentStore {
    pub fn get(&self, run_id: &str, path: &str) -> Option<&Option<String>> {
        self.by_run.get(run_id).and_then(|paths| paths.get(path))
    }

    pub fn set(&mut self, run_id: &str, path: &str, content: Option<String>) {
        self.by_run
            .entry(run_id.to_string())
            .or_default()
            .insert(path.to_string(), content);
    }

    /// Drop all proposed content for a run when the run completes.
    pub fn clear_for_run(&mut self, run_id: &str) {
        self.by_run.remove(run_id);
    }

    pub fn clear_all(&mut self) {
        self.by_run.clear();
    }

    /// Proposed content if set, else the file on disk (`None` if no file).
    fn proposed_or_disk(
        &self,
        run_id: &str,
        project_root: &Path,
        path: &str,
    ) -> Option<String> {
        if let Some(proposed) = self.get(run_id, path) {
            return proposed.clone();
        }
        read_optional_file(project_root, path)
    }
}

fn json_part(value: Value) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(value)]
}

fn invalid(tool: &str, message: &str) -> ToolError {
    ToolError::new(format!("Invalid parameters for {tool}: {message}"))
}

fn strip_hunk_header(path: &str, old: &str, new: &str) -> String {
    let patch = create_bounded_patch(path, old, new);
    hunk_only(&patch).unwrap_or(patch)
}

pub fn propose_write_file(
    store: &mut ProposedContentStore,
    run_id: &str,
    project_root: &Path,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let content = input
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("propose_write_file", "content must be a string."))?;
    if let Some(instructions) = input.get("instructions")
        && !instructions.is_null()
        && !instructions.is_string()
    {
        return Err(invalid(
            "propose_write_file",
            "instructions must be a string.",
        ));
    }

    let initial_content = store.proposed_or_disk(run_id, project_root, path);
    // Normalize content: remove a leading newline if present.
    let new_content = content.strip_prefix('\n').unwrap_or(content).to_string();
    store.set(run_id, path, Some(new_content.clone()));

    let old_content = initial_content.clone().unwrap_or_default();
    let patch = strip_hunk_header(path, &old_content, &new_content);
    let is_new_file = initial_content.is_none();
    let message = if is_new_file {
        format!("Proposed new file {path}")
    } else {
        format!("Proposed changes to {path}")
    };

    Ok(json_part(json!({
        "file": path,
        "message": message,
        "unifiedDiff": patch,
    })))
}

fn parse_replacements(input: &Value) -> Result<Vec<Replacement>, ToolError> {
    let Some(raw_replacements) = input.get("replacements").and_then(Value::as_array) else {
        return Err(invalid(
            "propose_str_replace",
            "replacements must be an array.",
        ));
    };
    if raw_replacements.is_empty() {
        return Err(ToolError::new("Replacements cannot be empty"));
    }
    let mut replacements = Vec::new();
    for raw in raw_replacements {
        let object = raw.as_object().ok_or_else(|| {
            invalid(
                "propose_str_replace",
                "each replacement must be an object.",
            )
        })?;
        let old_string = object
            .get("oldString")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("propose_str_replace", "oldString must be a string."))?;
        if old_string.is_empty() {
            return Err(ToolError::new("oldString cannot be empty"));
        }
        let new_string = object
            .get("newString")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let allow_multiple = object
            .get("allowMultiple")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        replacements.push(Replacement {
            old_string: old_string.to_string(),
            new_string,
            allow_multiple,
        });
    }
    Ok(replacements)
}

pub fn propose_str_replace(
    store: &mut ProposedContentStore,
    run_id: &str,
    project_root: &Path,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let replacements = parse_replacements(input)?;

    let latest_content = store.proposed_or_disk(run_id, project_root, path);
    let outcome = process_str_replace(path, &replacements, latest_content.as_deref());

    match outcome {
        StrReplaceOutcome::Error { error, .. } => {
            store.set(run_id, path, None);
            Ok(json_part(json!({
                "file": path,
                "errorMessage": error,
            })))
        }
        StrReplaceOutcome::Success(success) => {
            store.set(run_id, path, Some(success.content.clone()));
            let message = if success.messages.is_empty() {
                "Proposed string replacement".to_string()
            } else {
                success.messages.join("\n\n")
            };
            Ok(json_part(json!({
                "file": path,
                "message": message,
                "unifiedDiff": success.patch,
            })))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_project(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-propose-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn propose_write_file_diffs_against_disk_and_stacks_in_the_store() {
        let dir = temp_project("write");
        fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        let mut store = ProposedContentStore::default();
        let parts = propose_write_file(
            &mut store,
            "run-1",
            &dir,
            &json!({"path": "a.txt", "content": "one\nthree\n"}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert_eq!(value["file"], "a.txt");
        assert_eq!(value["message"], "Proposed changes to a.txt");
        assert!(value["unifiedDiff"].as_str().unwrap().starts_with("@@"));
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "one\ntwo\n");
        let parts = propose_write_file(
            &mut store,
            "run-1",
            &dir,
            &json!({"path": "new.txt", "content": "\nhello\n"}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert_eq!(value["message"], "Proposed new file new.txt");
        assert!(value["unifiedDiff"].as_str().unwrap().contains("+hello"));
        assert!(!dir.join("new.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn propose_str_replace_stacks_and_reports_errors() {
        let dir = temp_project("replace");
        fs::write(dir.join("a.txt"), "alpha\nbeta\n").unwrap();
        let mut store = ProposedContentStore::default();
        let parts = propose_str_replace(
            &mut store,
            "run-1",
            &dir,
            &json!({"path": "a.txt", "replacements": [{"oldString": "beta", "newString": "gamma"}]}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert_eq!(value["message"], "Proposed string replacement");
        assert!(value["unifiedDiff"].as_str().unwrap().contains("+gamma"));
        let parts = propose_str_replace(
            &mut store,
            "run-1",
            &dir,
            &json!({"path": "a.txt", "replacements": [{"oldString": "gamma", "newString": "delta"}]}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert!(value["unifiedDiff"].as_str().unwrap().contains("+delta"));
        assert!(!value["unifiedDiff"].as_str().unwrap().contains("beta"));
        let parts = propose_str_replace(
            &mut store,
            "run-1",
            &dir,
            &json!({"path": "a.txt", "replacements": [{"oldString": "missing", "newString": "x"}]}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else {
            panic!("expected json");
        };
        assert!(value["errorMessage"].as_str().unwrap().contains("was not found in the file"));
        assert_eq!(store.get("run-1", "a.txt"), Some(&None));
        let _ = fs::remove_dir_all(&dir);
    }
}
