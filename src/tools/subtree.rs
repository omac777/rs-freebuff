//! `read_subtree` handler, ported from
//! `packages/agent-runtime/src/tools/handlers/tool/read-subtree.ts`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::project_file_tree::{
    FileNodeKind, FileTreeContext, FileTreeNode, get_all_file_paths,
    truncate_file_tree_based_on_token_budget,
};

use super::{ToolError, ToolOutputPart};

fn json_part(value: Value) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(value)]
}

fn invalid(message: &str) -> ToolError {
    ToolError::new(format!("Invalid parameters for read_subtree: {message}"))
}

fn find_node_by_file_path<'a>(
    nodes: &'a [FileTreeNode],
    target: &str,
) -> Option<&'a FileTreeNode> {
    for node in nodes {
        if node.file_path == target {
            return Some(node);
        }
        if node.kind == FileNodeKind::Directory
            && let Some(found) = find_node_by_file_path(&node.children, target)
        {
            return Some(found);
        }
    }
    None
}

fn build_directory_result_with_budget(
    context: &FileTreeContext,
    dir_nodes: Vec<FileTreeNode>,
    out_path: &str,
    token_budget: usize,
) -> Value {
    let sub_tree = dir_nodes;
    let prefix = if out_path == "." || out_path == "/" || out_path.is_empty() {
        String::new()
    } else {
        out_path.replace('\\', "/")
    };
    let full_prefix = if prefix.is_empty() {
        String::new()
    } else {
        prefix
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map(|(_, head)| head.join("/"))
            .unwrap_or_default()
    };
    let mut remapped: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for (file_path, tokens) in &context.file_token_scores {
        let normalized = file_path.replace('\\', "/");
        if !prefix.is_empty() && !normalized.starts_with(&format!("{prefix}/")) {
            continue;
        }
        let after_parent = if full_prefix.is_empty() {
            Some(normalized.as_str())
        } else {
            normalized.strip_prefix(&format!("{full_prefix}/"))
        };
        if let Some(after_parent) = after_parent
            && !after_parent.starts_with("../")
        {
            remapped.insert(after_parent.to_string(), tokens.clone());
        }
    }
    let truncated =
        truncate_file_tree_based_on_token_budget(&sub_tree, &remapped, token_budget);
    json!({
        "path": out_path,
        "type": "directory",
        "printedTree": truncated.printed_tree,
        "tokenCount": truncated.token_count,
        "truncationLevel": truncated.truncation_level,
    })
}

fn build_file_result(context: &FileTreeContext, file_path: &str) -> Value {
    let mut variables: Vec<(String, f64)> = context
        .file_token_scores
        .get(file_path)
        .map(|tokens| {
            tokens
                .iter()
                .map(|(name, score)| (name.clone(), *score))
                .collect()
        })
        .unwrap_or_default();
    variables.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let variables: Vec<String> = variables.into_iter().map(|(name, _)| name).collect();
    json!({
        "path": file_path,
        "type": "file",
        "variables": variables,
    })
}

pub fn read_subtree(
    context: &FileTreeContext,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let requested: Vec<String> = match input.get("paths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(paths)) => {
            let mut out = Vec::new();
            for path in paths {
                let Some(path) = path.as_str() else {
                    return Err(invalid("paths must contain strings."));
                };
                out.push(path.to_string());
            }
            out
        }
        Some(Value::String(path)) => vec![path.clone()],
        Some(_) => return Err(invalid("paths must be an array of strings.")),
    };
    let max_tokens = match input.get("maxTokens") {
        None | Some(Value::Null) => 4_000usize,
        Some(value) => match value.as_u64() {
            Some(tokens) if tokens >= 1 && tokens <= usize::MAX as u64 => tokens as usize,
            _ => return Err(invalid("maxTokens must be a positive integer.")),
        },
    };
    let token_budget = max_tokens;

    let all_files: BTreeSet<String> = get_all_file_paths(&context.file_tree, "")
        .into_iter()
        .collect();
    let requested = if requested.is_empty() {
        vec![".".to_string()]
    } else {
        requested
    };
    let mut outputs: Vec<Value> = Vec::new();

    for raw_path in requested {
        let p = raw_path.trim_end_matches('/').to_string();
        if p == "." || p == "/" || p.is_empty() {
            outputs.push(build_directory_result_with_budget(
                context,
                context.file_tree.clone(),
                &p,
                token_budget,
            ));
            continue;
        }
        if all_files.contains(&p) {
            outputs.push(build_file_result(context, &p));
            continue;
        }
        match find_node_by_file_path(&context.file_tree, &p) {
            Some(node) if node.kind == FileNodeKind::Directory => {
                outputs.push(build_directory_result_with_budget(
                    context,
                    vec![node.clone()],
                    &p,
                    token_budget,
                ));
            }
            Some(_) => {
                outputs.push(build_file_result(context, &p));
            }
            None => {
                outputs.push(json!({
                    "path": p,
                    "errorMessage": format!("Path not found or ignored: {p}"),
                }));
            }
        }
    }

    Ok(json_part(Value::Array(outputs)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_file_tree::{FileTreeNode, FileNodeKind};

    fn sample_context() -> FileTreeContext {
        let file = |name: &str, path: &str| FileTreeNode {
            name: name.into(),
            kind: FileNodeKind::File,
            file_path: path.into(),
            last_read_time: None,
            children: vec![],
        };
        let mut scores = BTreeMap::new();
        let mut tokens = BTreeMap::new();
        tokens.insert("beta".to_string(), 5.0);
        tokens.insert("alpha".to_string(), 1.0);
        scores.insert("src/main.rs".to_string(), tokens);
        FileTreeContext {
            file_tree: vec![FileTreeNode {
                name: "src".into(),
                kind: FileNodeKind::Directory,
                file_path: "src".into(),
                last_read_time: None,
                children: vec![file("main.rs", "src/main.rs")],
            }],
            file_token_scores: scores,
            token_callers: BTreeMap::new(),
        }
    }

    #[test]
    fn reads_a_directory_tree_and_files_variables() {
        let context = sample_context();
        let parts = read_subtree(
            &context,
            &json!({"paths": ["src/", "src/main.rs", "missing"], "maxTokens": 4000}),
        )
        .unwrap();
        let ToolOutputPart::Json(Value::Array(outputs)) = &parts[0] else {
            panic!("expected json array");
        };
        assert_eq!(outputs[0]["path"], "src");
        assert_eq!(outputs[0]["type"], "directory");
        assert!(outputs[0]["printedTree"].as_str().unwrap().contains("main.rs"));
        assert_eq!(outputs[0]["truncationLevel"], "none");
        assert_eq!(outputs[1]["type"], "file");
        assert_eq!(outputs[1]["variables"], json!(["beta", "alpha"]));
        assert_eq!(outputs[2]["errorMessage"], "Path not found or ignored: missing");
    }

    #[test]
    fn reads_the_whole_tree_when_paths_are_omitted() {
        let context = sample_context();
        let parts = read_subtree(&context, &json!({})).unwrap();
        let ToolOutputPart::Json(Value::Array(outputs)) = &parts[0] else {
            panic!("expected json array");
        };
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0]["path"], ".");
        assert_eq!(outputs[0]["type"], "directory");
        assert!(outputs[0]["printedTree"].as_str().unwrap().contains("src/"));
        assert!(read_subtree(&context, &json!({"maxTokens": 0})).is_err());
        assert!(read_subtree(&context, &json!({"paths": [1]})).is_err());
    }

    #[test]
    fn remaps_token_scores_for_a_subtree() {
        let context = sample_context();
        let parts = read_subtree(&context, &json!({"paths": ["src"]})).unwrap();
        let ToolOutputPart::Json(Value::Array(outputs)) = &parts[0] else {
            panic!("expected json array");
        };
        let tree = outputs[0]["printedTree"].as_str().unwrap();
        assert!(tree.contains("main.rs"));
        assert!(tree.contains("beta alpha") || tree.contains("alpha beta"));
    }
}
