//! How a sponsored file tool tells, on Windows, that a path names what it
//! appears to name. Ported from `sdk/src/tools/sponsored-windows-paths.ts`.
//!
//! Win32 strips a trailing dot or space from a component, resolves 8.3 short
//! names, reads `name::$DATA` as `name`, and follows reparse points that
//! `lstat` does not report as links. These helpers compare a spelling with
//! where Windows itself resolves it.

use std::fs;
use std::io;
use std::path::Path;

/// A component Win32 would reinterpret rather than open as spelled.
pub fn sponsored_windows_segment_refusal(segment: &str) -> Option<&'static str> {
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Some(
            "A sponsored run may not name a path whose component ends in a dot or a space, which Windows strips.",
        );
    }
    if segment.contains(':') {
        return Some("A sponsored run may not name a Windows alternate data stream.");
    }
    if has_short_name_marker(segment) {
        return Some(
            "A sponsored run may not name a Windows 8.3 short name, which can alias another file.",
        );
    }
    None
}

fn has_short_name_marker(segment: &str) -> bool {
    let mut chars = segment.chars().peekable();
    while let Some(current) = chars.next() {
        if current == '~' && chars.peek().is_some_and(char::is_ascii_digit) {
            return true;
        }
    }
    false
}

/// Strip the `\\?\` prefix Windows APIs may add, so two spellings compare.
pub fn without_verbatim_prefix(target: &str) -> String {
    if let Some(rest) = target.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = target.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        target.to_string()
    }
}

/// Where Windows itself says `target` is: every link, junction and mount
/// point followed and every short name expanded.
pub fn windows_native_path(target: &Path) -> io::Result<String> {
    let resolved = fs::canonicalize(target)?;
    Ok(without_verbatim_prefix(&resolved.to_string_lossy()))
}

/// NTFS compares names case-insensitively, so the comparison does too.
pub fn same_windows_path(a: &str, b: &str) -> bool {
    normalize_windows_path(a) == normalize_windows_path(b)
}

fn normalize_windows_path(value: &str) -> String {
    let value = without_verbatim_prefix(value);
    let (prefix, rest) = split_windows_root(&value);
    let absolute = rest.starts_with('\\') || rest.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut out = String::from(prefix);
    if absolute && !out.ends_with('\\') {
        out.push('\\');
    }
    out.push_str(&parts.join("\\"));
    out.trim_end_matches(['\\', '/']).to_lowercase()
}

fn split_windows_root(value: &str) -> (&str, &str) {
    if let Some(rest) = value.strip_prefix(r"\\") {
        return (r"\\", rest);
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return (&value[..2], &value[2..]);
    }
    ("", value)
}

fn win32_separated(value: &str) -> String {
    value.replace('/', "\\")
}

fn win32_dirname(value: &str) -> Option<String> {
    let path = win32_separated(value);
    let trimmed = path.trim_end_matches('\\');
    let (prefix, rest) = split_windows_root(trimmed);
    if rest.is_empty() {
        return None;
    }
    match rest.rfind('\\') {
        Some(index) => {
            let parent = &rest[..index];
            if parent.is_empty() {
                Some(format!("{prefix}\\"))
            } else {
                Some(format!("{prefix}{parent}"))
            }
        }
        None => Some(".".to_string()),
    }
}

fn win32_basename(value: &str) -> String {
    let path = win32_separated(value);
    let trimmed = path.trim_end_matches('\\');
    let (_, rest) = split_windows_root(trimmed);
    match rest.rfind('\\') {
        Some(index) => rest[index + 1..].to_string(),
        None => rest.to_string(),
    }
}

fn win32_join(base: &str, tail: &[String]) -> String {
    let mut joined = win32_separated(base);
    for part in tail {
        if joined.ends_with('\\') {
            joined.push_str(part);
        } else {
            joined.push('\\');
            joined.push_str(part);
        }
    }
    joined
}

fn win32_components(value: &str) -> (String, bool, Vec<String>) {
    let path = win32_separated(value);
    let (prefix, rest) = split_windows_root(&path);
    let absolute = rest.starts_with('\\');
    let mut parts: Vec<String> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    (prefix.to_lowercase(), absolute, parts)
}

fn win32_relative(from: &str, to: &str) -> Option<String> {
    let (from_prefix, from_absolute, from_parts) = win32_components(from);
    let (to_prefix, to_absolute, to_parts) = win32_components(to);
    if from_prefix != to_prefix || from_absolute != to_absolute {
        return None;
    }
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common].to_lowercase() == to_parts[common].to_lowercase()
    {
        common += 1;
    }
    let mut out: Vec<String> = Vec::new();
    for _ in common..from_parts.len() {
        out.push("..".to_string());
    }
    out.extend(to_parts[common..].iter().cloned());
    Some(out.join("\\"))
}

/// `target`, relative to `native_root`, as Windows resolves it: the deepest
/// existing ancestor through `windows_native_path`, then the part that does
/// not exist yet put back. None when that lands outside the root.
pub fn windows_native_relative(native_root: &str, target: &str) -> Option<String> {
    let mut tail: Vec<String> = Vec::new();
    let mut existing = win32_separated(target);
    loop {
        if fs::symlink_metadata(&existing).is_ok() {
            break;
        }
        let parent = win32_dirname(&existing)?;
        if parent == existing {
            return None;
        }
        tail.insert(0, win32_basename(&existing));
        existing = parent;
    }
    let resolved = win32_join(&windows_native_path(Path::new(&existing)).ok()?, &tail);
    let relative = win32_relative(native_root, &resolved)?;
    if relative.starts_with("..") || Path::new(&relative).is_absolute() {
        return None;
    }
    Some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_refusals_name_the_windows_rule() {
        assert!(sponsored_windows_segment_refusal("name.").is_some());
        assert!(sponsored_windows_segment_refusal("name ").is_some());
        assert!(sponsored_windows_segment_refusal("name::$DATA").is_some());
        assert!(sponsored_windows_segment_refusal("GITHUB~1").is_some());
        assert!(sponsored_windows_segment_refusal("normal.txt").is_none());
        assert!(sponsored_windows_segment_refusal("~1~").is_none());
    }

    #[test]
    fn verbatim_prefixes_are_stripped() {
        assert_eq!(without_verbatim_prefix(r"\\?\C:\work"), r"C:\work");
        assert_eq!(without_verbatim_prefix(r"\\?\UNC\host\share"), r"\\host\share");
        assert_eq!(without_verbatim_prefix(r"C:\work"), r"C:\work");
    }

    #[test]
    fn windows_paths_compare_case_and_separators() {
        assert!(same_windows_path(r"C:\Work\Dir\", "c:/work/dir"));
        assert!(!same_windows_path(r"C:\Work", r"C:\Work\Other"));
        assert!(same_windows_path(r"\\?\C:\Work", r"c:\work"));
    }

    #[test]
    fn native_relative_keeps_missing_tail_inside_root() {
        let root = std::env::temp_dir();
        let root_native = windows_native_path(&root).expect("native root");
        let existing = root.join("a-new-file.txt");
        let relative = windows_native_relative(&root_native, &existing.to_string_lossy());
        assert!(relative.is_some());
        assert!(win32_dirname("/").is_none());
        assert_eq!(win32_basename(r"C:\work\file.txt"), "file.txt");
    }

    #[test]
    fn native_relative_refuses_outside_roots() {
        // Different Windows drive prefixes never resolve to a relative path.
        assert!(win32_relative(r"C:\work", r"D:\work\file").is_none());
        assert_eq!(
            win32_relative(r"C:\work", r"C:\work\sub\file").as_deref(),
            Some(r"sub\file")
        );
        assert_eq!(
            win32_relative(r"C:\work\sub", r"C:\work\file").as_deref(),
            Some(r"..\file")
        );
    }
}
