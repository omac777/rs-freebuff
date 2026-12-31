//! System prompt sections, ported from
//! `packages/agent-runtime/src/system-prompt/{prompts,search-system-prompt}.ts`.

use crate::file_context::ProjectFileContext;
use crate::project_file_tree::{
    flatten_tree, get_last_read_file_paths, truncate_file_tree_based_on_token_budget,
};
use crate::token_counter::count_tokens;

const COMPACT_PROMPT: &str = "User has typed \"compact\". Summarize the current conversation and prepare it to replace the existing message history.\n\n1. Summarize the entire conversation up to this point (excluding this 'compact' command).\n2. The summary should be detailed and must capture the key decisions, analysis, changes, and outcomes.";

const EXPORT_PROMPT: &str = "User has typed \"export\". Export the current conversation. (It's ok to proceed even if in \"Ask\" mode because of user change to \"Export\" mode).\n\n1. Summarize the entire conversation up to this point from the message history (excluding this 'export' command) into a new file.\n2. The summary MUST be in Markdown format.\n3. The summary MUST include:\n   - All key decisions made during the conversation.\n   - All significant file changes. If you have access to write_file blocks from our history, reproduce their paths and content accurately. If you only have diffs or descriptions of changes, summarize those.\n   - The reasoning behind those decisions and changes.\n4. Use the 'write_file' tool to save this Markdown summary to a new file with a generated name starting with the prefix 'codebuff-export-' like 'codebuff-export-topic-of-conversation.md' in the project root directory.\n\nWrite file tool format:\n\n<write_file>\n<path>codebuff-export-file-name.md</path>\n<content>\n[Insert markdown content here]\n</content>\n</write_file>";

const INIT_PROMPT: &str = "User has typed \"init\". Help them set up project knowledge files for better results.\n\n1. Ensure there is a `knowledge.md` file in the project root. If it does not exist, create it.\n2. Fill `knowledge.md` with concise, high-signal information about this repo:\n   - What this project is and where key code lives\n   - Commands to run (install/dev/test/lint/build) based on package/tooling files\n   - Notable conventions, constraints, and \"gotchas\"\n3. Prefer reading existing docs (e.g. README, package.json, scripts) before writing.\n4. Use the `write_file` tool to create/update `knowledge.md`. Do not mention any deprecated configuration files.";

/// System prompts injected for locale slash commands.
pub fn additional_system_prompt(prompt: &str) -> Option<&'static str> {
    match prompt {
        "/init" | "init" => Some(INIT_PROMPT),
        "/export" | "export" => Some(EXPORT_PROMPT),
        "/compact" | "compact" => Some(COMPACT_PROMPT),
        _ => None,
    }
}

/// True when `prompt` is the compact command AND receives its summarize prompt.
pub fn is_compact_command_prompt(prompt: Option<&str>) -> bool {
    matches!(prompt, Some("/compact" | "compact"))
}

const WINDOWS_NOTE: &str = "Note: terminal commands run in Git Bash on Windows, not cmd.exe or PowerShell.\n- Use POSIX syntax — `ls`, `mv`, `rm`, `cp`, `grep` — never `dir`, `move`, `del`, `copy` or `findstr`. Write paths with forward slashes: bash treats `\\` as an escape, so `C:\\Users\\me` becomes `C:Usersme`.\n- When a Windows-only task needs PowerShell, write the script to a `.ps1` file and run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File script.ps1`. A short command with no quotes inside it can go in single quotes: `powershell.exe -NoProfile -Command 'Get-Process node'`. Never put PowerShell in bash double quotes: bash replaces `$_`, `$env:NAME` and backticks before PowerShell sees them.\n- Git Bash turns an argument that starts with `/` into a Windows path, so native switches such as `/nologo` break. Run such a command as `MSYS2_ARG_CONV_EXCL='*' tool /switch`, or from a `.cmd` or `.ps1` file.\n- Write a script longer than a few lines (Python, SQL, PowerShell) to a file and run the file, not through a heredoc or a `-c` one-liner.";

const POWERSHELL_NOTE: &str = "Note: terminal commands run in Windows PowerShell 5.1, not bash or cmd.exe.\n- `&&` and `||` do not exist here. Chain with `;` and check the last native command with `if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`.\n- Environment variables are `$env:NAME` (`$env:NODE_ENV = 'test'`), not `NAME=value cmd` or `export`.\n- Remove with `Remove-Item -Recurse -Force path`, not `rm -rf`. Discard output with `> $null` or `2> $null`, never `/dev/null`.\n- Native tools (`git`, `node`, `npm`, `npx`) work as usual; quote arguments with single quotes.";

pub fn get_project_file_tree_prompt(
    file_context: &ProjectFileContext,
    file_tree_token_budget: usize,
    mode: &str,
) -> String {
    let truncated = truncate_file_tree_based_on_token_budget(
        &file_context.file_tree,
        &file_context.file_token_scores,
        file_tree_token_budget,
    );
    let truncation_note = match truncated.truncation_level {
        "none" => "",
        "unimportant-files" => {
            "\nNote: Unimportant files (like build artifacts and cache files) have been removed from the file tree."
        }
        "tokens" => {
            "\nNote: Selected function, class, and variable names in source files have been removed from the file tree to fit within token limits."
        }
        _ => "\nNote: The file tree has been truncated to show a subset of files to fit within token limits.",
    };
    let mode_note = if mode == "agent" {
        "\nThe project file tree below can be ignored unless you need to know what files are in the project.\n"
    } else {
        ""
    };
    format!(
        "\n# Project file tree\n\nAs Buffy, you have access to all the files in the project.\n\nThe following is the path to the project on the user's computer. It is also the current working directory for terminal commands:\n<project_path>\n{}\n</project_path>\n\nWithin this project directory, here is the file tree.\nNote that the file tree:\n- Is cached from the start of this conversation. Files created after the start of this conversation will not appear.\n- Excludes files that are .gitignored.\n{mode_note}\n<project_file_tree>\n{}\n</project_file_tree>\n{truncation_note}\n",
        file_context.project_root, truncated.printed_tree
    )
    .trim()
    .to_string()
}

fn create_markdown_file_block(path: &str, content: &str) -> String {
    format!("```{path}\n{content}\n```")
}

pub fn get_system_info_prompt(file_context: &ProjectFileContext) -> String {
    let flattened_nodes = flatten_tree(&file_context.file_tree);
    let last_read_file_paths = get_last_read_file_paths(&flattened_nodes, 20);
    let shell_note = if file_context.system_info.shell == "powershell" {
        format!("{POWERSHELL_NOTE}\n")
    } else if file_context.system_info.platform == "win32" {
        format!("{WINDOWS_NOTE}\n")
    } else {
        String::new()
    };
    let shell_config_block = if file_context.shell_config_files.is_empty() {
        String::new()
    } else {
        let blocks = file_context
            .shell_config_files
            .iter()
            .map(|(path, content)| create_markdown_file_block(path, content))
            .collect::<Vec<_>>()
            .join("\n");
        format!("<user_shell_config_files>\n{blocks}\n</user_shell_config_files>\n\n")
    };
    let chrome = if file_context.system_info.chrome_available {
        "installed"
    } else {
        "not found"
    };
    format!(
        "\n# System Info\n\nOperating System: {}\n{shell_note}\nShell: {}\nChrome: {chrome}\n\n{shell_config_block}Files read most recently (OS atime, at the start of this conversation):\n<recently_read_file_paths_most_recent_first>\n{}\n</recently_read_file_paths_most_recent_first>\n",
        file_context.system_info.platform,
        file_context.system_info.shell,
        last_read_file_paths.join("\n")
    )
    .trim()
    .to_string()
}

pub fn get_git_changes_prompt(file_context: &ProjectFileContext) -> String {
    let git_changes = &file_context.git_changes;
    let changed_files = git_changes.changed_files.clone().unwrap_or_default();
    let git_available = git_changes
        .git_available
        .unwrap_or(git_changes.changed_files.is_some());
    if !git_available {
        return String::new();
    }
    let changed_file_count = git_changes.changed_file_count.unwrap_or(changed_files.len());
    let scan_truncated = git_changes.changed_file_scan_truncated.unwrap_or(false);
    let count_label = if scan_truncated {
        format!("at least {changed_file_count}")
    } else {
        format!("{changed_file_count}")
    };
    let changed_files_label = if changed_files.len() < changed_file_count || scan_truncated {
        format!("showing {} of {count_label}", changed_files.len())
    } else {
        format!("{changed_file_count}")
    };
    let files = if changed_files.is_empty() {
        "(none)".to_string()
    } else {
        changed_files.join("\n")
    };
    format!(
        "\nFiles with uncommitted changes when the conversation started ({changed_files_label}):\n<changed_file_paths>\n{files}\n</changed_file_paths>\n"
    )
    .trim()
    .to_string()
}

pub fn get_search_system_prompt(file_context: &ProjectFileContext, messages_tokens: usize) -> String {
    let max_tokens: i64 = 500_000;
    let max_files_tokens: i64 = 100_000;
    let misc_tokens: i64 = 10_000;
    let system_prompt_token_budget =
        max_tokens - messages_tokens as i64 - misc_tokens;
    let git_changes_prompt = get_git_changes_prompt(file_context);
    let git_tokens = count_tokens(&git_changes_prompt) as i64;
    let raw_budget = system_prompt_token_budget - max_files_tokens - git_tokens;
    let file_tree_token_budget = (raw_budget.div_euclid(20_000)) * 20_000;
    let budget = file_tree_token_budget.max(0) as usize;
    let project_file_tree_prompt =
        get_project_file_tree_prompt(file_context, budget, "search");
    let system_info_prompt = get_system_info_prompt(file_context);
    [project_file_tree_prompt, system_info_prompt, git_changes_prompt]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_context::GitChanges;
    use crate::project_file_tree::{FileNodeKind, FileTreeNode};

    fn test_context() -> ProjectFileContext {
        ProjectFileContext {
            project_root: "/tmp/project".into(),
            file_tree: vec![FileTreeNode {
                name: "src".into(),
                kind: FileNodeKind::Directory,
                file_path: "src".into(),
                last_read_time: None,
                children: vec![FileTreeNode {
                    name: "main.rs".into(),
                    kind: FileNodeKind::File,
                    file_path: "src/main.rs".into(),
                    last_read_time: Some(10.0),
                    children: vec![],
                }],
            }],
            system_info: crate::file_context::SystemInfo {
                platform: "linux".into(),
                shell: "bash".into(),
                ..crate::file_context::SystemInfo::default()
            },
            ..ProjectFileContext::default()
        }
    }

    #[test]
    fn file_tree_prompt_includes_the_tree_and_mode_note() {
        let context = test_context();
        let agent = get_project_file_tree_prompt(&context, 1000, "agent");
        assert!(agent.starts_with("# Project file tree"));
        assert!(agent.contains("<project_path>\n/tmp/project\n</project_path>"));
        assert!(agent.contains("<project_file_tree>\nsrc/\n main.rs\n</project_file_tree>"));
        assert!(agent.contains("The project file tree below can be ignored"));
        let search = get_project_file_tree_prompt(&context, 1000, "search");
        assert!(!search.contains("can be ignored"));
    }

    #[test]
    fn system_info_lists_recent_files_and_shell_config() {
        let mut context = test_context();
        context
            .shell_config_files
            .insert("~/.bashrc".into(), "export X=1".into());
        let prompt = get_system_info_prompt(&context);
        assert!(prompt.contains("Operating System: linux"));
        assert!(prompt.contains("Shell: bash"));
        assert!(prompt.contains("Chrome: not found"));
        assert!(prompt.contains("<recently_read_file_paths_most_recent_first>\nsrc/main.rs"));
        assert!(prompt.contains("```~/.bashrc\nexport X=1\n```"));
    }

    #[test]
    fn git_changes_prompt_reports_counts_and_files() {
        let context = test_context();
        assert_eq!(get_git_changes_prompt(&context), "");
        let mut context = context;
        context.git_changes = GitChanges {
            git_available: Some(true),
            changed_files: Some(vec!["a.rs".into(), "b.rs".into()]),
            changed_file_count: Some(5),
            changed_file_scan_truncated: Some(false),
            ..GitChanges::default()
        };
        let prompt = get_git_changes_prompt(&context);
        assert!(prompt.contains("(showing 2 of 5):"));
        assert!(prompt.contains("<changed_file_paths>\na.rs\nb.rs\n</changed_file_paths>"));
        context.git_changes.changed_files = Some(vec![]);
        context.git_changes.changed_file_count = Some(0);
        assert!(get_git_changes_prompt(&context).contains("(none)"));
    }

    #[test]
    fn slash_prompts_and_search_prompt_work() {
        assert!(additional_system_prompt("compact").unwrap().contains("Summarize the current conversation"));
        assert!(additional_system_prompt("/init").unwrap().contains("knowledge.md"));
        assert!(additional_system_prompt("nope").is_none());
        assert!(is_compact_command_prompt(Some("compact")));
        assert!(!is_compact_command_prompt(Some("/Compact")));
        let context = test_context();
        let prompt = get_search_system_prompt(&context, 1000);
        assert!(prompt.contains("# Project file tree"));
        assert!(prompt.contains("# System Info"));
    }
}
