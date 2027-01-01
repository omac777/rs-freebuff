//! Foreign preload detection for the shipped binary.
//!
//! Port of `cli/src/utils/preload-guard.ts`.

const BUNDLE_PREFIX: &str = "/$bunfs/";
const PRELOAD_FLAGS: [&str; 3] = ["--preload", "-r", "--require"];

pub const REFUSE_FOREIGN_PRELOAD: bool = false;

fn foreign_path(candidate: Option<&str>) -> Option<String> {
    let trimmed = candidate?.trim();
    if trimmed.is_empty() || trimmed.starts_with(BUNDLE_PREFIX) {
        return None;
    }
    Some(trimmed.to_string())
}

/// The first injected preload path, or None.
pub fn foreign_preload_from(
    exec_argv: &[String],
    loaded_modules: Option<&[String]>,
    cwd: Option<&str>,
) -> Option<String> {
    let mut index = 0usize;
    while index < exec_argv.len() {
        let arg = &exec_argv[index];
        if PRELOAD_FLAGS.contains(&arg.as_str()) {
            if let Some(next) = foreign_path(exec_argv.get(index + 1).map(String::as_str)) {
                return Some(next);
            }
            index += 1;
            continue;
        }
        for flag in PRELOAD_FLAGS {
            let prefix = format!("{flag}=");
            if let Some(value) = arg.strip_prefix(&prefix)
                && let Some(value) = foreign_path(Some(value))
            {
                return Some(value);
            }
        }
        index += 1;
    }
    let cwd = cwd.map(|cwd| cwd.trim_end_matches('/'));
    for module_path in loaded_modules.unwrap_or(&[]) {
        if let Some(cwd) = cwd
            && (module_path == cwd || module_path.starts_with(&format!("{cwd}/")))
        {
            continue;
        }
        if let Some(foreign) = foreign_path(Some(module_path)) {
            return Some(foreign);
        }
    }
    None
}

/// One line for stderr that names the path without suggesting evasion.
pub fn describe_foreign_preload(preload_path: &str) -> String {
    format!(
        "freebuff warning: code was injected into this process before it began ({preload_path}).\nIt has already run; the CLI continues."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_foreign_preloads() {
        let argv = vec![
            "--preload".to_string(),
            "/tmp/hook.js".to_string(),
        ];
        assert_eq!(
            foreign_preload_from(&argv, None, None).as_deref(),
            Some("/tmp/hook.js")
        );
        let argv = vec!["--require=/$bunfs/module.js".to_string()];
        assert_eq!(foreign_preload_from(&argv, None, None), None);
        let modules = vec!["/repo/setup.js".to_string(), "/opt/hook.js".to_string()];
        assert_eq!(
            foreign_preload_from(&[], Some(&modules), Some("/repo/")).as_deref(),
            Some("/opt/hook.js")
        );
    }
}
