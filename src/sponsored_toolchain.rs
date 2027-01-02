//! The user's own Node toolchain, made readable to a sponsored run.
//! Ported from `sdk/src/tools/sponsored-toolchain.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// The commands whose real paths are resolved and granted.
pub const SPONSORED_TOOLCHAIN_COMMANDS: &[&str] = &["node", "npx", "npm", "pnpm", "bun"];

/// Paths under the home folder a grant may never be, contain, or sit inside.
const HOME_SECRET_PATHS: &[&str] = &[
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".docker",
    ".config",
    ".netrc",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".pypirc",
    ".git-credentials",
    ".gitconfig",
    ".password-store",
    ".vault-token",
    ".terraform.d",
    ".local/share/keyrings",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".gem/credentials",
    ".m2",
    ".gradle",
    "Library",
];

/// Toolchain folders inside a secret path that are allowed.
const HOME_SECRET_EXCEPTIONS: &[&str] = &["Library/pnpm"];

/// Files whose presence at a grant's top level refuses the whole grant.
const ROOT_CREDENTIAL_FILES: &[&str] = &[
    ".npmrc",
    ".netrc",
    ".env",
    ".git-credentials",
    ".pypirc",
    ".yarnrc.yml",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredToolchainSkipReason {
    Missing,
    OutsideHome,
    HomeOrAncestor,
    SecretLocation,
    CredentialFile,
}

impl SponsoredToolchainSkipReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::OutsideHome => "outside_home",
            Self::HomeOrAncestor => "home_or_ancestor",
            Self::SecretLocation => "secret_location",
            Self::CredentialFile => "credential_file",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredToolchainSkip {
    pub path: String,
    pub reason: SponsoredToolchainSkipReason,
}

pub type SponsoredToolchainLog<'a> = &'a dyn Fn(&SponsoredToolchainSkip);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SponsoredToolchainReadRoots {
    /// Absolute, deduplicated, sorted.
    pub roots: Vec<String>,
    /// What was considered and refused, for the log.
    pub skipped: Vec<SponsoredToolchainSkip>,
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_lexical(path)
    } else if let Ok(cwd) = std::env::current_dir() {
        normalize_lexical(&cwd.join(path))
    } else {
        normalize_lexical(path)
    }
}

fn relative_between(from: &Path, to: &Path) -> PathBuf {
    let from = normalize_lexical(from);
    let to = normalize_lexical(to);
    let from_parts: Vec<Component<'_>> = from.components().collect();
    let to_parts: Vec<Component<'_>> = to.components().collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from_parts.len() {
        out.push(OsStr::new(".."));
    }
    for part in to_parts.iter().skip(common) {
        out.push(part.as_os_str());
    }
    out
}

fn is_inside(child: &str, parent: &str) -> bool {
    let relative = relative_between(Path::new(parent), Path::new(child));
    if relative.as_os_str().is_empty() {
        return true;
    }
    !relative.starts_with("..") && !relative.is_absolute()
}

fn realpath_or_null(target: &str) -> Option<String> {
    fs::canonicalize(target)
        .ok()
        .map(|path| path.to_string_lossy().to_string())
}

fn is_directory(target: &str) -> bool {
    fs::metadata(target)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

fn which_on_path(command: &str, entries: &[String]) -> Option<String> {
    for entry in entries {
        let candidate = Path::new(entry).join(command);
        let Ok(metadata) = fs::metadata(&candidate) else {
            continue;
        };
        if metadata.is_file() && metadata.permissions().mode() & 0o111 != 0 {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    None
}

fn install_folders(real_dir: &str) -> Vec<String> {
    let marker = format!("{}lib{}node_modules", std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
    let nested = format!("{marker}{}", std::path::MAIN_SEPARATOR);
    let parent_dir = Path::new(real_dir)
        .parent()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let prefix = if let Some(index) = real_dir.find(&nested) {
        Some(real_dir[..index].to_string())
    } else if real_dir.ends_with(&marker) {
        Some(real_dir[..real_dir.len() - marker.len()].to_string())
    } else if Path::new(real_dir)
        .file_name()
        .is_some_and(|name| name == "bin")
        && is_directory(
            &Path::new(&parent_dir)
                .join("lib")
                .join("node_modules")
                .to_string_lossy(),
        )
    {
        Some(parent_dir)
    } else {
        None
    };
    let Some(prefix) = prefix else {
        return vec![real_dir.to_string()];
    };
    [
        Path::new(&prefix).join("bin"),
        Path::new(&prefix).join("lib"),
    ]
    .into_iter()
    .filter(|path| is_directory(&path.to_string_lossy()))
    .map(|path| path.to_string_lossy().to_string())
    .collect()
}

/// `target` with every directory above its deepest symlink component resolved,
/// and that component and everything below kept as spelled.
fn through_last_link(target: &str) -> String {
    let original = PathBuf::from(target);
    let mut at = original.clone();
    while let Some(parent) = at.parent().map(Path::to_path_buf) {
        if at == parent {
            break;
        }
        let is_link = fs::symlink_metadata(&at)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link {
            at = parent;
            continue;
        }
        let Some(parent_real) = realpath_or_null(&parent.to_string_lossy()) else {
            return target.to_string();
        };
        let Some(name) = at.file_name() else {
            return target.to_string();
        };
        let rest = relative_between(&at, &original);
        return Path::new(&parent_real)
            .join(name)
            .join(rest)
            .to_string_lossy()
            .to_string();
    }
    target.to_string()
}

fn refusal(candidate: &str, home: &str) -> Option<SponsoredToolchainSkipReason> {
    if !is_directory(candidate) {
        return Some(SponsoredToolchainSkipReason::Missing);
    }
    if !is_inside(candidate, home) {
        return Some(SponsoredToolchainSkipReason::OutsideHome);
    }
    if is_inside(home, candidate) {
        return Some(SponsoredToolchainSkipReason::HomeOrAncestor);
    }
    for secret in HOME_SECRET_PATHS {
        let secret_path = Path::new(home).join(secret).to_string_lossy().to_string();
        if is_inside(&secret_path, candidate) {
            return Some(SponsoredToolchainSkipReason::SecretLocation);
        }
        if is_inside(candidate, &secret_path)
            && !HOME_SECRET_EXCEPTIONS.iter().any(|exception| {
                is_inside(candidate, &Path::new(home).join(exception).to_string_lossy())
            })
        {
            return Some(SponsoredToolchainSkipReason::SecretLocation);
        }
    }
    for name in ROOT_CREDENTIAL_FILES {
        if fs::symlink_metadata(Path::new(candidate).join(name)).is_ok() {
            return Some(SponsoredToolchainSkipReason::CredentialFile);
        }
    }
    None
}

struct ToolchainState<'a> {
    roots: BTreeSet<String>,
    skipped: Vec<SponsoredToolchainSkip>,
    seen: BTreeSet<String>,
    log: Option<SponsoredToolchainLog<'a>>,
}

impl ToolchainState<'_> {
    fn consider(&mut self, candidate: String, against_home: &str) {
        let key = format!("{against_home}\0{candidate}");
        if !self.seen.insert(key) {
            return;
        }
        let reason = refusal(&candidate, against_home);
        match reason {
            None => {
                self.roots.insert(candidate);
            }
            Some(SponsoredToolchainSkipReason::OutsideHome) => {}
            Some(reason) => {
                let skip = SponsoredToolchainSkip {
                    path: candidate,
                    reason,
                };
                if let Some(log) = self.log {
                    log(&skip);
                }
                self.skipped.push(skip);
            }
        }
    }

    fn skip_missing(&mut self, entry: String) {
        let key = format!("missing\0{entry}");
        if !self.seen.insert(key) {
            return;
        }
        let skip = SponsoredToolchainSkip {
            path: entry,
            reason: SponsoredToolchainSkipReason::Missing,
        };
        if let Some(log) = self.log {
            log(&skip);
        }
        self.skipped.push(skip);
    }

    fn grant_directory(&mut self, entry: String, lexical_home: &str, real_home: &str) {
        let Some(real) = realpath_or_null(&entry) else {
            if is_inside(&entry, lexical_home) || is_inside(&entry, real_home) {
                self.skip_missing(entry);
            }
            return;
        };
        let folders = install_folders(&real);
        for folder in &folders {
            self.consider(folder.clone(), real_home);
        }
        if real != entry && is_inside(&entry, lexical_home) {
            for folder in &folders {
                if refusal(folder, real_home).is_some() {
                    continue;
                }
                let relative = relative_between(Path::new(&real), Path::new(folder));
                let spelling = Path::new(&entry)
                    .join(&relative)
                    .to_string_lossy()
                    .to_string();
                self.consider(spelling.clone(), lexical_home);
                let linked = through_last_link(&spelling);
                if linked != spelling && is_inside(&linked, real_home) {
                    self.consider(linked, real_home);
                }
            }
        }
    }
}

/// The read roots for the user's own toolchain. Never panics: a toolchain that
/// cannot be granted leaves the run as contained as it was before.
pub fn sponsored_toolchain_read_roots(
    env: &BTreeMap<String, String>,
    home: &str,
    log: Option<SponsoredToolchainLog<'_>>,
) -> SponsoredToolchainReadRoots {
    let Some(real_home) = realpath_or_null(home) else {
        return SponsoredToolchainReadRoots::default();
    };
    if !Path::new(home).is_absolute() {
        return SponsoredToolchainReadRoots::default();
    }
    let lexical_home = resolve_path(Path::new(home)).to_string_lossy().to_string();
    let mut state = ToolchainState {
        roots: BTreeSet::new(),
        skipped: Vec::new(),
        seen: BTreeSet::new(),
        log,
    };

    let entries: Vec<String> = env
        .get("PATH")
        .map(String::as_str)
        .unwrap_or("")
        .split(':')
        .filter(|entry| !entry.is_empty() && Path::new(entry).is_absolute())
        .map(|entry| resolve_path(Path::new(entry)).to_string_lossy().to_string())
        .collect();

    for entry in &entries {
        if is_inside(entry, &lexical_home) || is_inside(entry, &real_home) {
            state.grant_directory(entry.clone(), &lexical_home, &real_home);
        }
    }
    for command in SPONSORED_TOOLCHAIN_COMMANDS {
        let Some(found) = which_on_path(command, &entries) else {
            continue;
        };
        let Some(real) = realpath_or_null(&found) else {
            continue;
        };
        if let Some(parent) = Path::new(&real).parent() {
            state.grant_directory(
                parent.to_string_lossy().to_string(),
                &lexical_home,
                &real_home,
            );
        }
    }
    let ToolchainState { roots, skipped, .. } = state;

    let sorted: Vec<String> = roots.into_iter().collect();
    let covered: Vec<String> = sorted
        .iter()
        .filter(|root| {
            !sorted
                .iter()
                .any(|other| other != *root && is_inside(root, other))
        })
        .cloned()
        .collect();
    SponsoredToolchainReadRoots {
        roots: covered,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_reason_names() {
        assert_eq!(SponsoredToolchainSkipReason::Missing.as_str(), "missing");
        assert_eq!(
            SponsoredToolchainSkipReason::SecretLocation.as_str(),
            "secret_location"
        );
    }

    #[test]
    fn empty_home_returns_no_roots() {
        // Compile-only test: a missing home must not panic.
        let roots = sponsored_toolchain_read_roots(&BTreeMap::new(), "/nonexistent-home-xyz", None);
        assert!(roots.roots.is_empty());
    }
}
