//! Sponsored code-search flag allowlist and fixed ripgrep argv.
//! Ported from `sdk/src/tools/sponsored-sandbox.ts`.

use std::fs;
use std::path::Path;

use crate::tools::code_search::{INCLUDED_HIDDEN_DIRS, parse_code_search_flags};

const SPONSORED_SEARCH_BOOLEAN_FLAGS: &[&str] = &[
    "-i",
    "--ignore-case",
    "-s",
    "--case-sensitive",
    "-S",
    "--smart-case",
    "-F",
    "--fixed-strings",
    "-w",
    "--word-regexp",
    "-x",
    "--line-regexp",
    "-U",
    "--multiline",
    "--multiline-dotall",
];
const SPONSORED_SEARCH_TEXT_FLAGS: &[&str] = &["-g", "--glob", "-t", "--type", "-T", "--type-not"];
const SPONSORED_SEARCH_NUMBER_FLAGS: &[&str] = &[
    "-A",
    "--after-context",
    "-B",
    "--before-context",
    "-C",
    "--context",
    "-m",
    "--max-count",
];

/// What `codeSearch` puts ahead of the caller's flags, in this order.
const SPONSORED_RIPGREP_HEAD: &[&str] = &["--no-config", "-n", "--json"];

/// Appended after the caller's flags, so ripgrep's last-flag-wins parsing makes
/// them unconditional.
const SPONSORED_RIPGREP_FIXED: &[&str] = &["--no-follow", "--no-ignore-parent", "--no-ignore-global"];

/// Sponsored search accepts only formatting and match-selection options.
pub fn sponsored_code_search_flags_refusal(flags: Option<&str>) -> Option<String> {
    let flags = flags?;
    if flags.trim().is_empty() {
        return None;
    }
    let Some(tokens) = parse_code_search_flags(Some(flags)) else {
        return Some("Sponsored code search flags contain an unterminated quote.".to_string());
    };
    sponsored_code_search_flag_tokens_refusal(&tokens)
}

fn valid_type_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '.' | '-'))
}

/// The same allowlist, over flags already split into argv entries.
fn sponsored_code_search_flag_tokens_refusal(tokens: &[String]) -> Option<String> {
    let mut index = 0usize;
    while index < tokens.len() {
        let flag = tokens[index].clone();
        if SPONSORED_SEARCH_BOOLEAN_FLAGS.contains(&flag.as_str()) {
            index += 1;
            continue;
        }
        index += 1;
        let value = tokens.get(index);
        let Some(value) = value.filter(|value| !value.starts_with('-')) else {
            return Some(format!("Sponsored code search flag {flag} is unsupported."));
        };
        if SPONSORED_SEARCH_TEXT_FLAGS.contains(&flag.as_str()) {
            if matches!(flag.as_str(), "-t" | "--type" | "-T" | "--type-not")
                && !valid_type_name(value)
            {
                return Some(format!(
                    "Sponsored code search flag {flag} has an invalid type name."
                ));
            }
            index += 1;
            continue;
        }
        if SPONSORED_SEARCH_NUMBER_FLAGS.contains(&flag.as_str())
            && !value.is_empty()
            && value.chars().all(|ch| ch.is_ascii_digit())
        {
            index += 1;
            continue;
        }
        return Some(format!("Sponsored code search flag {flag} is unsupported."));
    }
    None
}

fn refuse() -> String {
    "Sponsored code search only runs ripgrep with the arguments it builds itself.".to_string()
}

/// The exact ripgrep argv a sponsored search may run, rebuilt from the request.
/// `cwd` must already have been checked against the worktree.
pub fn sponsored_ripgrep_args(
    args: &[String],
    cwd: &str,
    platform: &str,
) -> Result<Vec<String>, String> {
    if args.len() < SPONSORED_RIPGREP_HEAD.len()
        || !SPONSORED_RIPGREP_HEAD
            .iter()
            .enumerate()
            .all(|(index, flag)| args[index] == *flag)
    {
        return Err(refuse());
    }
    let Some(separator) = args
        .iter()
        .enumerate()
        .skip(SPONSORED_RIPGREP_HEAD.len())
        .find(|(_, arg)| arg.as_str() == "--")
        .map(|(index, _)| index)
    else {
        return Err(refuse());
    };
    if separator + 1 >= args.len() {
        return Err(refuse());
    }
    let flags = &args[SPONSORED_RIPGREP_HEAD.len()..separator];
    if let Some(refusal) = sponsored_code_search_flag_tokens_refusal(flags) {
        return Err(refusal);
    }
    let pattern = args[separator + 1].clone();
    let mut search_paths: Vec<String> = Vec::new();
    for search_path in &args[separator + 2..] {
        if search_path == "." {
            search_paths.push(search_path.clone());
            continue;
        }
        if !INCLUDED_HIDDEN_DIRS.contains(&search_path.as_str()) {
            return Err(refuse());
        }
        let target = Path::new(cwd).join(search_path);
        let Ok(stat) = fs::symlink_metadata(&target) else {
            continue;
        };
        if !stat.is_dir() || stat.file_type().is_symlink() {
            continue;
        }
        // Windows reparse points are not all reported by lstat; without the
        // native final-path check, drop the path instead of searching a link.
        if platform == "win32" {
            continue;
        }
        search_paths.push(search_path.clone());
    }
    if search_paths.is_empty() {
        return Err(refuse());
    }
    let mut out: Vec<String> = Vec::new();
    out.extend(SPONSORED_RIPGREP_HEAD.iter().map(|flag| (*flag).to_string()));
    out.extend(flags.iter().cloned());
    out.extend(SPONSORED_RIPGREP_FIXED.iter().map(|flag| (*flag).to_string()));
    out.push("--".to_string());
    out.push(pattern);
    out.extend(search_paths);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn flags_allowlist_and_type_checks() {
        assert_eq!(sponsored_code_search_flags_refusal(None), None);
        assert_eq!(sponsored_code_search_flags_refusal(Some("  ")), None);
        assert_eq!(
            sponsored_code_search_flags_refusal(Some("-i -g '*.ts' -C 2")),
            None
        );
        assert_eq!(
            sponsored_code_search_flags_refusal(Some("-g 'unterminated")),
            Some("Sponsored code search flags contain an unterminated quote.".to_string())
        );
        assert_eq!(
            sponsored_code_search_flags_refusal(Some("-t bad/type")),
            Some("Sponsored code search flag -t has an invalid type name.".to_string())
        );
        assert_eq!(
            sponsored_code_search_flags_refusal(Some("--pre cat")),
            Some("Sponsored code search flag --pre is unsupported.".to_string())
        );
    }

    #[test]
    fn ripgrep_args_add_fixed_flags_and_refuse_bad_shapes() {
        // Compile-only: uses paths that need not exist.
        let args = strings(&[
            "--no-config",
            "-n",
            "--json",
            "-i",
            "-g",
            "*.ts",
            "--",
            "-x",
            ".",
            ".github",
        ]);
        let built = sponsored_ripgrep_args(&args, "/nonexistent-worktree", "linux");
        // `.github` does not exist, so the search has no paths and is refused.
        assert!(built.is_err());
        let bad = strings(&[
            "--no-config",
            "-n",
            "--json",
            "--pre",
            "cat",
            "--",
            "x",
            ".",
        ]);
        assert_eq!(
            sponsored_ripgrep_args(&bad, "/nonexistent-worktree", "linux"),
            Err("Sponsored code search flag --pre is unsupported.".to_string())
        );
        let no_separator = strings(&["--no-config", "-n", "--json", "x", "."]);
        assert_eq!(
            sponsored_ripgrep_args(&no_separator, "/nonexistent-worktree", "linux"),
            Err("Sponsored code search only runs ripgrep with the arguments it builds itself."
                .to_string())
        );
    }
}
