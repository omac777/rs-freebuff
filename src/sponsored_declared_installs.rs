//! Installs a sponsored run MAY make: the exact packages its skill declares.
//! Ported from `common/src/ads/sponsored-declared-installs.ts`.
//!
//! A run whose skill declares nothing is refused every install. Otherwise an
//! install command is allowed only if it names nothing but the skill's
//! declared packages, at their declared exact versions, as one plain command.
//! The harness never runs the model's spelling: it runs the canonical command
//! built here, which always carries `--ignore-scripts` and pins the exact
//! version. PyPI installs accept pip and uv with wheels only (`--only-binary`
//! or `--no-build`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::sponsored_command_refusals::sponsored_install_invocation;
use crate::sponsored_local_execution::{
    SPONSORED_LOCAL_INSTALL_REFUSAL, SPONSORED_LOCAL_INSTALL_TOOL_REFUSAL,
};
use crate::sponsored_skill::{
    PYPI_EXACT_VERSION, PYPI_PACKAGE_NAME, normalize_pypi_name,
};
use crate::sponsored_skill_registry::sponsored_skill_for_procedure_sha256;

/// One package a skill may install. `version` is an exact semver (npm) or an
/// exact PEP 440 release (pypi).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredDeclaredPackage {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    /// Saved as a dev dependency even when the command does not say so
    /// (npm; pypi under `uv add`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev: Option<bool>,
}

/// The packages a run may install, from the procedure it was granted.
/// Empty for a legacy free-text procedure, so every install is refused.
pub fn sponsored_declared_packages_for_procedure_sha256(
    procedure_sha256: Option<&str>,
) -> Vec<SponsoredDeclaredPackage> {
    let Some(skill) = sponsored_skill_for_procedure_sha256(procedure_sha256) else {
        return Vec::new();
    };
    match skill.get("packages") {
        Some(packages) => parse_sponsored_declared_packages(packages).unwrap_or_default(),
        None => Vec::new(),
    }
}

/// A skill declaring more than this is a skill that should be split.
pub const SPONSORED_DECLARED_PACKAGES_MAX: usize = 20;

pub static NPM_PACKAGE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:@[a-z0-9-~][a-z0-9-._~]*/)?[a-z0-9-~][a-z0-9-._~]*$")
        .expect("npm package name pattern valid")
});

/// An exact semver: no range, no tag, no `v` prefix.
pub static EXACT_SEMVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$")
        .expect("exact semver pattern valid")
});

/// Validates a skill's declared package list. Throws on anything malformed
/// rather than dropping it, so a bad skill fails where it is written.
pub fn parse_sponsored_declared_packages(
    raw: &Value,
) -> Result<Vec<SponsoredDeclaredPackage>, String> {
    let Some(entries) = raw.as_array() else {
        return Err("Declared packages must be a list.".to_string());
    };
    if entries.len() > SPONSORED_DECLARED_PACKAGES_MAX {
        return Err(format!(
            "A skill may declare at most {SPONSORED_DECLARED_PACKAGES_MAX} packages."
        ));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let empty = serde_json::Map::new();
        let value = entry.as_object().unwrap_or(&empty);
        let ecosystem = value.get("ecosystem");
        let name = value.get("name");
        let version = value.get("version");
        let dev = value.get("dev");
        if ecosystem == Some(&Value::String("pypi".to_string())) {
            let name = name.and_then(Value::as_str);
            if !name.is_some_and(|name| PYPI_PACKAGE_NAME.is_match(name)) {
                return Err(format!("Declared package {index}: invalid PyPI name."));
            }
            let name = name.expect("validated name");
            let version = version.and_then(Value::as_str);
            if !version.is_some_and(|version| PYPI_EXACT_VERSION.is_match(version)) {
                return Err(format!(
                    "Declared package {name}: version must be an exact PEP 440 release such as 2.32.3, not a range, extra or URL."
                ));
            }
            let version = version.expect("validated version");
            let key = format!("pypi:{}", normalize_pypi_name(name));
            if seen.contains(&key) {
                return Err(format!("Declared package {name} is listed twice."));
            }
            if let Some(dev) = dev
                && !dev.is_boolean()
            {
                return Err(format!(
                    "Declared package {name}: dev must be true or false."
                ));
            }
            seen.insert(key);
            out.push(SponsoredDeclaredPackage {
                ecosystem: "pypi".to_string(),
                name: name.to_string(),
                version: version.to_string(),
                dev: if dev.and_then(Value::as_bool) == Some(true) {
                    Some(true)
                } else {
                    None
                },
            });
            continue;
        }
        if ecosystem != Some(&Value::String("npm".to_string())) {
            return Err(format!(
                "Declared package {index}: ecosystem must be \"npm\" or \"pypi\"."
            ));
        }
        let name = name.and_then(Value::as_str);
        if !name.is_some_and(|name| NPM_PACKAGE_NAME.is_match(name)) {
            return Err(format!("Declared package {index}: invalid npm name."));
        }
        let name = name.expect("validated name");
        let version = version.and_then(Value::as_str);
        if !version.is_some_and(|version| EXACT_SEMVER.is_match(version)) {
            return Err(format!(
                "Declared package {name}: version must be an exact semver such as 1.2.3, not a range or tag."
            ));
        }
        let version = version.expect("validated version");
        if seen.contains(&format!("npm:{name}")) {
            return Err(format!("Declared package {name} is listed twice."));
        }
        if let Some(dev) = dev
            && !dev.is_boolean()
        {
            return Err(format!(
                "Declared package {name}: dev must be true or false."
            ));
        }
        seen.insert(format!("npm:{name}"));
        out.push(SponsoredDeclaredPackage {
            ecosystem: "npm".to_string(),
            name: name.to_string(),
            version: version.to_string(),
            dev: if dev.and_then(Value::as_bool) == Some(true) {
                Some(true)
            } else {
                None
            },
        });
    }
    Ok(out)
}

/// What the harness does with a command in a sponsored run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SponsoredInstallDecision {
    /// Not an install at all: run the command as given.
    NotInstall,
    /// Run `command` (the canonical spelling) instead of the model's.
    Allow { command: String },
    Refuse { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredNpmPackageManager {
    Npm,
    Pnpm,
    Bun,
}

impl SponsoredNpmPackageManager {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
        }
    }
}

fn install_subcommands(manager: SponsoredNpmPackageManager) -> &'static [&'static str] {
    match manager {
        SponsoredNpmPackageManager::Npm => &["install", "i", "add"],
        SponsoredNpmPackageManager::Pnpm => &["add", "install", "i"],
        SponsoredNpmPackageManager::Bun => &["add", "install", "i"],
    }
}

const DEV_FLAGS: [&str; 3] = ["-D", "--save-dev", "--dev"];
/// Flags the canonical command always carries, so they are accepted and dropped.
const IMPLIED_FLAGS: [&str; 4] = ["-E", "--save-exact", "--exact", "--ignore-scripts"];

/// Anything a shell would treat as more than one plain command.
static SHELL_METACHARACTERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[;&|<>`$(){}\n\r'"\\*?]"#).expect("shell metacharacter pattern valid")
});

/// Each manager's own "run in this folder" flag.
pub fn dir_flags(manager: SponsoredNpmPackageManager) -> &'static [&'static str] {
    match manager {
        SponsoredNpmPackageManager::Npm => &["--prefix"],
        SponsoredNpmPackageManager::Pnpm => &["--dir", "-C"],
        SponsoredNpmPackageManager::Bun => &["--cwd"],
    }
}

static LEADING_CD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)^\s*cd\s+(\S+)\s*(?:&&|;)\s*(.*)$").expect("leading cd pattern valid")
});

static SUBDIR_SEGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9._@+-]+$").expect("subdir segment pattern valid")
});

static SUBDIR_ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([\\/~]|[A-Za-z]:)").expect("subdir escape pattern valid")
});

/// `dir` as a relative path inside the project, `/`-separated, or `None` when
/// it could leave it (absolute, home, a drive, `..`) or is not a plain name.
/// `""` is the project root.
pub fn sponsored_install_subdir(dir: &str) -> Option<String> {
    if SUBDIR_ESCAPE.is_match(dir) {
        return None;
    }
    let segments: Vec<&str> = dir
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    if segments.iter().any(|segment| {
        *segment == ".."
            || !SUBDIR_SEGMENT.is_match(segment)
    }) {
        return None;
    }
    Some(segments.join("/"))
}

/// The one spelling of an npm-ecosystem install the harness runs: scripts
/// skipped, exact version saved. `specs` must already be validated.
pub fn canonical_install(
    manager: SponsoredNpmPackageManager,
    specs: &[String],
    dev: bool,
    dir: &str,
) -> String {
    let mut parts: Vec<String> = match manager {
        SponsoredNpmPackageManager::Npm => vec![
            "npm".into(),
            "install".into(),
            "--ignore-scripts".into(),
            "--save-exact".into(),
        ],
        SponsoredNpmPackageManager::Pnpm => vec![
            "pnpm".into(),
            "add".into(),
            "--ignore-scripts".into(),
            "--save-exact".into(),
        ],
        SponsoredNpmPackageManager::Bun => vec![
            "bun".into(),
            "add".into(),
            "--ignore-scripts".into(),
            "--exact".into(),
        ],
    };
    if dev {
        parts.push(
            if manager == SponsoredNpmPackageManager::Bun {
                "--dev"
            } else {
                "--save-dev"
            }
            .to_string(),
        );
    }
    if !dir.is_empty() {
        parts.push(dir_flags(manager)[0].to_string());
        parts.push(dir.to_string());
    }
    parts.extend(specs.iter().cloned());
    parts.join(" ")
}

/// The refusal for a run whose skill this build could not load: the pinned
/// packages exist, this build just does not know them.
pub const SPONSORED_SKILL_UNRESOLVED_INSTALL_REFUSAL: &str =
    "Refusing this install: this Freebuff build could not load the skill's list of pinned packages, so it cannot install them. Declare the pinned version in the package manifest, write the code against it, and tell the user to update Freebuff and run the procedure's pinned install command themselves.";

const REFUSAL_PREFIX: &str =
    "Refusing this install: a sponsored run may install only the packages its skill declares, at the declared versions, as one plain command (a leading `cd <subfolder> &&` is fine; no other chaining or quoting).";

fn pypi_spec(pkg: &SponsoredDeclaredPackage) -> String {
    format!("{}=={}", pkg.name, pkg.version)
}

fn declared_refusal(declared: &[SponsoredDeclaredPackage]) -> String {
    let npm: Vec<&SponsoredDeclaredPackage> = declared
        .iter()
        .filter(|pkg| pkg.ecosystem == "npm")
        .collect();
    let pypi: Vec<&SponsoredDeclaredPackage> = declared
        .iter()
        .filter(|pkg| pkg.ecosystem == "pypi")
        .collect();
    let mut message = REFUSAL_PREFIX.to_string();
    if !npm.is_empty() {
        let specs = npm
            .iter()
            .map(|pkg| format!("{}@{}", pkg.name, pkg.version))
            .collect::<Vec<_>>()
            .join(" ");
        message += &format!(
            " Allowed: `npm install {specs}` (or `pnpm add` / `bun add`, optionally with --save-dev). Scripts are always skipped."
        );
    }
    if !pypi.is_empty() {
        let specs = pypi
            .iter()
            .map(|pkg| pypi_spec(pkg))
            .collect::<Vec<_>>()
            .join(" ");
        message += &format!(
            " Allowed for Python, wheels only: `pip install --only-binary=:all: {specs}` (or `python -m pip install` / `py -m pip install` with the same flag, `uv pip install --no-build {specs}`, or `uv add --no-build {specs}`)."
        );
    }
    format!("{message} Anything else, work with what the repository already has.")
}

/// The refusal for a pip/uv install that did not ask for wheels only.
pub fn sponsored_wheel_only_refusal(canonical: &str) -> String {
    format!(
        "Refusing this install: a sponsored run installs Python packages from wheels only, because building a source distribution runs the package's own setup code (the same reason npm install scripts are skipped). Run exactly: `{canonical}`. If the package has no wheel for this machine it cannot be installed here; report it as something the user must install."
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SponsoredInstallOptions {
    pub skill_unresolved: bool,
    pub install_tool: bool,
}

/// What the harness does with `command` in a sponsored run.
/// Pure, and the only install decision a surface makes.
pub fn evaluate_sponsored_install_command(
    command: &str,
    declared: Option<&[SponsoredDeclaredPackage]>,
    options: SponsoredInstallOptions,
) -> SponsoredInstallDecision {
    if !sponsored_install_invocation(command) {
        return SponsoredInstallDecision::NotInstall;
    }
    if declared.is_none_or(|list| list.is_empty()) {
        let message = if options.install_tool {
            SPONSORED_LOCAL_INSTALL_TOOL_REFUSAL
        } else if options.skill_unresolved {
            SPONSORED_SKILL_UNRESOLVED_INSTALL_REFUSAL
        } else {
            SPONSORED_LOCAL_INSTALL_REFUSAL
        };
        return SponsoredInstallDecision::Refuse {
            message: message.to_string(),
        };
    }
    let declared = declared.unwrap_or(&[]);
    let refuse = || SponsoredInstallDecision::Refuse {
        message: if options.install_tool {
            SPONSORED_LOCAL_INSTALL_TOOL_REFUSAL.to_string()
        } else {
            declared_refusal(declared)
        },
    };

    let mut dir = String::new();
    let stripped;
    let mut command = command;
    if let Some(cd) = LEADING_CD.captures(command) {
        let Some(next_dir) = sponsored_install_subdir(&cd[1]) else {
            return refuse();
        };
        dir = next_dir;
        stripped = cd.get(2).map_or(String::new(), |m| m.as_str().to_string());
        command = &stripped;
    }
    if SHELL_METACHARACTERS.is_match(command) {
        return refuse();
    }

    let tokens: Vec<&str> = command.split_whitespace().collect();
    let pypi: Vec<SponsoredDeclaredPackage> = declared
        .iter()
        .filter(|pkg| pkg.ecosystem == "pypi")
        .cloned()
        .collect();
    let python = evaluate_python_install(&tokens, &dir, &pypi);
    match python {
        PythonInstall::NotPython => {}
        PythonInstall::OtherRefusal => return refuse(),
        PythonInstall::Decision(decision) => {
            if matches!(decision, SponsoredInstallDecision::Refuse { .. })
                && options.install_tool
            {
                return refuse();
            }
            return decision;
        }
    }

    let manager = match tokens.first().copied() {
        Some("npm") => SponsoredNpmPackageManager::Npm,
        Some("pnpm") => SponsoredNpmPackageManager::Pnpm,
        Some("bun") => SponsoredNpmPackageManager::Bun,
        _ => return refuse(),
    };
    if !tokens
        .get(1)
        .is_some_and(|sub| install_subcommands(manager).contains(sub))
    {
        return refuse();
    }

    let mut by_name: HashMap<&str, &SponsoredDeclaredPackage> = HashMap::new();
    for pkg in declared.iter().filter(|pkg| pkg.ecosystem == "npm") {
        by_name.insert(&pkg.name, pkg);
    }
    let mut specs: Vec<String> = Vec::new();
    let mut matched: Vec<&SponsoredDeclaredPackage> = Vec::new();
    let mut dev = false;
    let rest = &tokens[2.min(tokens.len())..];
    let flags = dir_flags(manager);
    let mut index = 0;
    while index < rest.len() {
        let token = rest[index];
        if flags.contains(&token) {
            // One folder: a `cd` and a flag together, or two flags, is refused.
            let flag_dir = sponsored_install_subdir(rest.get(index + 1).copied().unwrap_or("/"));
            if !dir.is_empty() || flag_dir.is_none() {
                return refuse();
            }
            dir = flag_dir.expect("checked");
            index += 2;
            continue;
        }
        if DEV_FLAGS.contains(&token) {
            dev = true;
            index += 1;
            continue;
        }
        if IMPLIED_FLAGS.contains(&token) {
            index += 1;
            continue;
        }
        if token.starts_with('-') {
            return refuse();
        }
        // `@scope/name@1.2.3`: the version separator is the LAST `@` past index 0.
        let at = token.rfind('@');
        let (name, version) = match at {
            Some(at) if at > 0 => (&token[..at], Some(&token[at + 1..])),
            _ => (token, None),
        };
        let Some(pkg) = by_name.get(name).copied() else {
            return refuse();
        };
        if version.is_some_and(|version| version != pkg.version) {
            return refuse();
        }
        specs.push(format!("{}@{}", pkg.name, pkg.version));
        matched.push(pkg);
        index += 1;
    }
    // A bare `npm install` installs the repository's whole tree.
    if specs.is_empty() {
        return refuse();
    }
    // Declared dev packages land in devDependencies without the flag.
    if matched.iter().all(|pkg| pkg.dev == Some(true)) {
        dev = true;
    }
    SponsoredInstallDecision::Allow {
        command: canonical_install(manager, &specs, dev, &dir),
    }
}

// ------------------------------------------------------------------ PyPI

static PIP_EXECUTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^pip3?(?:\.exe)?$").expect("pip pattern valid"));
static PYTHON_EXECUTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^python3?(?:\.exe)?$").expect("python pattern valid"));
static PY_LAUNCHER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^py(?:\.exe)?$").expect("py pattern valid"));

/// uv's own "run in this folder" flags; the canonical command uses the first.
const UV_DIR_FLAGS: [&str; 2] = ["--directory", "--project"];

fn python_launcher(token: &str, executable: &Regex, cd: &str) -> Option<String> {
    let slash = token.rfind('/');
    let base = match slash {
        Some(slash) => &token[slash + 1..],
        None => token,
    };
    if !executable.is_match(base) {
        return None;
    }
    let Some(slash) = slash else {
        return Some(base.to_string());
    };
    let folder = sponsored_install_subdir(&token[..slash])?;
    if folder.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if !cd.is_empty() {
        parts.push(cd);
    }
    parts.push(&folder);
    parts.push(base);
    Some(parts.join("/"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PythonInstaller {
    Pip,
    UvPip,
    UvAdd,
}

enum PythonInstall {
    NotPython,
    /// A refusal that uses the caller's declared-packages message.
    OtherRefusal,
    Decision(SponsoredInstallDecision),
}

fn evaluate_python_install(
    tokens: &[&str],
    dir: &str,
    declared: &[SponsoredDeclaredPackage],
) -> PythonInstall {
    let mut dir = dir.to_string();
    let first = tokens.first().copied().unwrap_or("");
    let installer: PythonInstaller;
    let launcher: String;
    let rest: Vec<&str>;
    if first == "uv" {
        let options = &tokens[1.min(tokens.len())..];
        let positional: Vec<&str> = options
            .iter()
            .enumerate()
            .filter(|(index, token)| {
                let previous = if *index == 0 {
                    ""
                } else {
                    options[index - 1]
                };
                !token.starts_with('-')
                    && !UV_DIR_FLAGS.contains(&previous)
                    && !(previous == "--only-binary" && **token == ":all:")
            })
            .map(|(_, token)| *token)
            .collect();
        if positional.first() == Some(&"add") {
            installer = PythonInstaller::UvAdd;
        } else if positional.first() == Some(&"pip") && positional.get(1) == Some(&"install") {
            installer = PythonInstaller::UvPip;
        } else {
            return PythonInstall::OtherRefusal;
        }
        launcher = "uv".to_string();
        let sub: &[&str] = if installer == PythonInstaller::UvAdd {
            &["add"]
        } else {
            &["pip", "install"]
        };
        rest = remove_subcommand(options, sub);
    } else {
        let pip = python_launcher(first, &PIP_EXECUTABLE, &dir);
        let python = python_launcher(first, &PYTHON_EXECUTABLE, &dir)
            .or_else(|| PY_LAUNCHER.is_match(first).then(|| first.to_string()));
        if let Some(pip) = pip {
            if tokens.get(1) != Some(&"install") {
                return PythonInstall::OtherRefusal;
            }
            launcher = pip;
            rest = tokens[2.min(tokens.len())..].to_vec();
        } else if let Some(python) = python {
            if tokens.get(1) != Some(&"-m") || tokens.get(2) != Some(&"pip") {
                return PythonInstall::NotPython;
            }
            if tokens.get(3) != Some(&"install") {
                return PythonInstall::OtherRefusal;
            }
            launcher = format!("{python} -m pip");
            rest = tokens[4.min(tokens.len())..].to_vec();
        } else {
            return PythonInstall::NotPython;
        }
        installer = PythonInstaller::Pip;
    }

    let mut by_name: HashMap<String, &SponsoredDeclaredPackage> = HashMap::new();
    for pkg in declared {
        by_name.insert(normalize_pypi_name(&pkg.name), pkg);
    }
    let mut matched: Vec<&SponsoredDeclaredPackage> = Vec::new();
    let mut wheel_only = false;
    let mut dev = false;
    let mut index = 0;
    while index < rest.len() {
        let token = rest[index];
        if installer != PythonInstaller::Pip && UV_DIR_FLAGS.contains(&token) {
            let flag_dir = sponsored_install_subdir(rest.get(index + 1).copied().unwrap_or("/"));
            if !dir.is_empty() || flag_dir.is_none() {
                return PythonInstall::OtherRefusal;
            }
            dir = flag_dir.expect("checked");
            index += 2;
            continue;
        }
        if token == "--only-binary" && rest.get(index + 1) == Some(&":all:") {
            wheel_only = true;
            index += 2;
            continue;
        }
        if token == "--only-binary=:all:" || token == "--no-build" {
            wheel_only = true;
            index += 1;
            continue;
        }
        if installer == PythonInstaller::UvAdd && token == "--dev" {
            dev = true;
            index += 1;
            continue;
        }
        if token.starts_with('-') {
            return PythonInstall::OtherRefusal;
        }
        let eq = token.find("==");
        let (name, version) = match eq {
            Some(eq) if eq > 0 => (&token[..eq], Some(&token[eq + 2..])),
            _ => (token, None),
        };
        if !PYPI_PACKAGE_NAME.is_match(name) {
            return PythonInstall::OtherRefusal;
        }
        let Some(pkg) = by_name.get(&normalize_pypi_name(name)).copied() else {
            return PythonInstall::OtherRefusal;
        };
        if version.is_some_and(|version| version != pkg.version) {
            return PythonInstall::OtherRefusal;
        }
        if matched.contains(&pkg) {
            return PythonInstall::OtherRefusal;
        }
        matched.push(pkg);
        index += 1;
    }
    // A bare `pip install` / `uv add` names nothing declared.
    if matched.is_empty() {
        return PythonInstall::OtherRefusal;
    }
    if installer == PythonInstaller::UvAdd && matched.iter().all(|pkg| pkg.dev == Some(true)) {
        dev = true;
    }
    let specs = matched
        .iter()
        .map(|pkg| pypi_spec(pkg))
        .collect::<Vec<_>>()
        .join(" ");
    let uv = if dir.is_empty() {
        "uv".to_string()
    } else {
        format!("uv --directory {dir}")
    };
    let canonical = match installer {
        PythonInstaller::Pip => {
            format!("{launcher} install --only-binary=:all: {specs}")
        }
        PythonInstaller::UvPip => format!("{uv} pip install --no-build {specs}"),
        PythonInstaller::UvAdd => format!(
            "{uv} add --no-build{} {specs}",
            if dev { " --dev" } else { "" }
        ),
    };
    if !wheel_only {
        return PythonInstall::Decision(SponsoredInstallDecision::Refuse {
            message: sponsored_wheel_only_refusal(&canonical),
        });
    }
    PythonInstall::Decision(SponsoredInstallDecision::Allow { command: canonical })
}

/// `rest` without the subcommand words, in order (uv options may sit between them).
fn remove_subcommand<'a>(rest: &[&'a str], words: &[&str]) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = Vec::new();
    let mut next = 0;
    for (index, token) in rest.iter().copied().enumerate() {
        let previous = if index == 0 { "" } else { rest[index - 1] };
        let is_value = UV_DIR_FLAGS.contains(&previous)
            || (previous == "--only-binary" && token == ":all:");
        if next < words.len() && !token.starts_with('-') && !is_value {
            if token != words[next] {
                out.push(token);
                out.extend_from_slice(&rest[index + 1..]);
                return out;
            }
            next += 1;
            continue;
        }
        out.push(token);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn npm(name: &str, version: &str) -> SponsoredDeclaredPackage {
        SponsoredDeclaredPackage {
            ecosystem: "npm".into(),
            name: name.into(),
            version: version.into(),
            dev: None,
        }
    }

    fn pypi(name: &str, version: &str) -> SponsoredDeclaredPackage {
        SponsoredDeclaredPackage {
            ecosystem: "pypi".into(),
            name: name.into(),
            version: version.into(),
            dev: None,
        }
    }

    #[test]
    fn parses_declared_packages_and_errors() {
        let parsed = parse_sponsored_declared_packages(&json!([
            {"ecosystem": "npm", "name": "@acme/sdk", "version": "1.2.3", "dev": true},
            {"ecosystem": "pypi", "name": "Foo_Bar", "version": "2.32.3"}
        ]))
        .expect("valid");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].dev, Some(true));
        assert_eq!(parsed[1].dev, None);
        assert_eq!(
            parse_sponsored_declared_packages(&json!({})),
            Err("Declared packages must be a list.".into())
        );
        assert_eq!(
            parse_sponsored_declared_packages(&json!([{"ecosystem": "cargo"}]))
                .unwrap_err(),
            "Declared package 0: ecosystem must be \"npm\" or \"pypi\"."
        );
        assert!(parse_sponsored_declared_packages(&json!([
            {"ecosystem": "npm", "name": "Acme", "version": "1.0.0"}
        ]))
        .is_err());
        assert!(parse_sponsored_declared_packages(&json!([
            {"ecosystem": "npm", "name": "acme", "version": "^1.0.0"}
        ]))
        .is_err());
        assert!(parse_sponsored_declared_packages(&json!([
            {"ecosystem": "pypi", "name": "Foo_Bar", "version": "1.0"},
            {"ecosystem": "pypi", "name": "foo-bar", "version": "1.0"}
        ]))
        .is_err());
        assert!(parse_sponsored_declared_packages(&json!([
            {"ecosystem": "npm", "name": "acme", "version": "1.0.0", "dev": "yes"}
        ]))
        .is_err());
    }

    #[test]
    fn subdir_and_canonical_install() {
        assert_eq!(sponsored_install_subdir("api/sub"), Some("api/sub".into()));
        assert_eq!(sponsored_install_subdir("./api//sub"), Some("api/sub".into()));
        assert_eq!(sponsored_install_subdir(""), Some(String::new()));
        assert_eq!(sponsored_install_subdir("../x"), None);
        assert_eq!(sponsored_install_subdir("/abs"), None);
        assert_eq!(sponsored_install_subdir("C:foo"), None);
        assert_eq!(sponsored_install_subdir("a b"), None);
        assert_eq!(
            canonical_install(
                SponsoredNpmPackageManager::Npm,
                &["acme@1.0.0".into()],
                true,
                "api"
            ),
            "npm install --ignore-scripts --save-exact --save-dev --prefix api acme@1.0.0"
        );
        assert_eq!(
            canonical_install(
                SponsoredNpmPackageManager::Bun,
                &["acme@1.0.0".into()],
                false,
                ""
            ),
            "bun add --ignore-scripts --exact acme@1.0.0"
        );
    }

    #[test]
    fn evaluates_npm_installs() {
        assert_eq!(
            evaluate_sponsored_install_command(
                "npm run build",
                Some(&[npm("acme", "1.0.0")]),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::NotInstall
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "npm install x",
                Some(&[]),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse {
                message: SPONSORED_LOCAL_INSTALL_REFUSAL.into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "npm install x",
                Some(&[]),
                SponsoredInstallOptions {
                    install_tool: true,
                    skill_unresolved: false
                }
            ),
            SponsoredInstallDecision::Refuse {
                message: SPONSORED_LOCAL_INSTALL_TOOL_REFUSAL.into()
            }
        );
        let declared = [npm("acme", "1.0.0")];
        assert_eq!(
            evaluate_sponsored_install_command(
                "npm install acme",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command: "npm install --ignore-scripts --save-exact acme@1.0.0".into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "npm install -D acme@1.0.0",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command:
                    "npm install --ignore-scripts --save-exact --save-dev acme@1.0.0"
                        .into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "cd api && npm install acme",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command:
                    "npm install --ignore-scripts --save-exact --prefix api acme@1.0.0"
                        .into()
            }
        );
        assert!(matches!(
            evaluate_sponsored_install_command(
                "npm install acme evil",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
        assert!(matches!(
            evaluate_sponsored_install_command(
                "npm install acme@1.0.1",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
        assert!(matches!(
            evaluate_sponsored_install_command(
                "npm install",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
        assert!(matches!(
            evaluate_sponsored_install_command(
                "npm install acme && rm -rf /",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
        assert!(matches!(
            evaluate_sponsored_install_command(
                "yarn add acme@1.0.0",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
    }

    #[test]
    fn evaluates_python_installs_and_wheel_only_rule() {
        let declared = [pypi("Foo_Bar", "2.32.3")];
        let refused = evaluate_sponsored_install_command(
            "pip install foo-bar",
            Some(&declared),
            SponsoredInstallOptions::default(),
        );
        match refused {
            SponsoredInstallDecision::Refuse { message } => {
                assert!(message.contains(
                    "`pip install --only-binary=:all: Foo_Bar==2.32.3`"
                ));
            }
            other => panic!("expected refuse, got {other:?}"),
        }
        assert_eq!(
            evaluate_sponsored_install_command(
                "pip install --only-binary :all: foo-bar==2.32.3",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command: "pip install --only-binary=:all: Foo_Bar==2.32.3".into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "uv add --no-build --dev foo-bar",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command: "uv add --no-build --dev Foo_Bar==2.32.3".into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                ".venv/bin/pip install --only-binary=:all: foo-bar",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command:
                    ".venv/bin/pip install --only-binary=:all: Foo_Bar==2.32.3".into()
            }
        );
        assert_eq!(
            evaluate_sponsored_install_command(
                "uv pip install --no-build foo-bar",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Allow {
                command: "uv pip install --no-build Foo_Bar==2.32.3".into()
            }
        );
        assert!(matches!(
            evaluate_sponsored_install_command(
                "pip install requests",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse { .. }
        ));
        assert_eq!(
            evaluate_sponsored_install_command(
                "cargo add serde",
                Some(&declared),
                SponsoredInstallOptions::default()
            ),
            SponsoredInstallDecision::Refuse {
                message: declared_refusal(&declared)
            }
        );
    }
}
