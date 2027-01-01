//! Linux runtime roots and Nix store path handling for sponsored runs.
//! Ported from `sdk/src/tools/sponsored-linux-runtime.ts`.

pub use crate::sponsored_containment::SPONSORED_LINUX_RUNTIME_ROOTS;

pub fn find_bubblewrap() -> Option<String> {
    crate::sponsored_containment::find_bubblewrap()
}

fn is_nix_store_path(value: &str) -> bool {
    value.starts_with("/nix/store/")
        && !value.contains("//")
        && !value.split('/').any(|segment| segment == ".." || segment == ".")
}

pub fn sponsored_linux_runtime_path_with<F>(value: &str, realpath: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    if !value.starts_with('/') {
        return value.to_string();
    }
    match realpath(value) {
        Some(resolved) if is_nix_store_path(&resolved) => resolved,
        _ => value.to_string(),
    }
}

pub fn sponsored_linux_runtime_path(value: &str) -> String {
    sponsored_linux_runtime_path_with(value, |path| {
        std::fs::canonicalize(path)
            .ok()
            .map(|path| path.to_string_lossy().to_string())
    })
}

pub fn sponsored_linux_search_path_with<F>(value: &str, realpath: &F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    value
        .split(':')
        .map(|entry| sponsored_linux_runtime_path_with(entry, realpath))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn sponsored_linux_search_path(value: &str) -> String {
    sponsored_linux_search_path_with(value, &|path| {
        std::fs::canonicalize(path)
            .ok()
            .map(|path| path.to_string_lossy().to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nix_paths_resolve_others_stay() {
        let realpath = |path: &str| match path {
            "/home/u/.nix-profile/bin/python" => Some("/nix/store/abc-python/bin/python".to_string()),
            "/usr/bin/node" => Some("/usr/bin/node".to_string()),
            _ => None,
        };
        assert_eq!(
            sponsored_linux_runtime_path_with("/home/u/.nix-profile/bin/python", realpath),
            "/nix/store/abc-python/bin/python"
        );
        assert_eq!(sponsored_linux_runtime_path_with("/usr/bin/node", realpath), "/usr/bin/node");
        assert_eq!(sponsored_linux_runtime_path_with("relative", realpath), "relative");
        assert_eq!(
            sponsored_linux_search_path_with("/usr/bin:/home/u/.nix-profile/bin", &realpath),
            "/usr/bin:/nix/store/abc-python/bin/python"
        );
    }
}
