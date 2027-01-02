//! `install_package`: a sponsored run's one way to add a package.
//! Ported from `common/src/ads/sponsored-install-tool.ts`.
//!
//! Validate the model's input, detect how the project installs, ask the
//! server's resolver, and run the canonical scripts-off command through the
//! caller's sandboxed exec.

use std::collections::HashSet;
use std::sync::LazyLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};

use crate::sponsored_declared_installs::{
    EXACT_SEMVER, NPM_PACKAGE_NAME, SPONSORED_DECLARED_PACKAGES_MAX, SponsoredNpmPackageManager,
    canonical_install, sponsored_install_subdir,
};
use crate::sponsored_skill::{PYPI_EXACT_VERSION, PYPI_PACKAGE_NAME, normalize_pypi_name};

pub const SPONSORED_INSTALL_TOOL_NAME: &str = "install_package";

pub const SPONSORED_INSTALL_TOOL_DESCRIPTION: &str = "Install packages this integration needs into the project. Use it instead of running npm, pnpm, bun, pip or uv install commands in the shell, which are refused. Give the ecosystem (npm or pypi), the package name, and the exact version when the procedure pins one (otherwise Freebuff picks one). To add several packages of one ecosystem, list them all in packages instead of name, each with its exact version when the procedure pins one: they install together in one step, which is much faster than one call each. Set dev true for development-only dependencies, and dir to the repository-relative subfolder that holds the package manifest when it is not the root; both apply to every package of the call. Install scripts never run and Python installs use wheels only. The answer says what was installed, or why not, for each package.";

/// Seconds an install may take before it is stopped.
pub const SPONSORED_INSTALL_TIMEOUT_SECONDS: u64 = 180;

/// Seconds one install of several packages may take.
pub const SPONSORED_INSTALL_LIST_TIMEOUT_SECONDS: u64 = 270;

/// The time limit of an install of `packages` packages.
pub fn sponsored_install_timeout_seconds(packages: usize) -> u64 {
    if packages > 1 {
        SPONSORED_INSTALL_LIST_TIMEOUT_SECONDS
    } else {
        SPONSORED_INSTALL_TIMEOUT_SECONDS
    }
}

/// The most packages one call may name: as many as a skill may declare.
pub const SPONSORED_INSTALL_MAX_PACKAGES: usize = SPONSORED_DECLARED_PACKAGES_MAX;

/// How much of a failed install's output goes back to the model.
pub const SPONSORED_INSTALL_OUTPUT_TAIL: usize = 1_500;

const PACKAGE_NAME_DESCRIPTION: &str =
    "The package name exactly as published, e.g. @acme/sdk or requests.";
const PACKAGE_VERSION_DESCRIPTION: &str =
    "An exact version such as 1.2.3 when the procedure pins one; omit to let Freebuff choose.";

/// The tool's JSON schema, matching the wire schema's bounds.
pub fn sponsored_install_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ecosystem": {
                "type": "string",
                "enum": ["npm", "pypi"],
                "description": "npm for JavaScript/TypeScript packages, pypi for Python."
            },
            "name": {
                "type": "string",
                "minLength": 1,
                "maxLength": 214,
                "description": PACKAGE_NAME_DESCRIPTION
            },
            "version": {
                "type": "string",
                "minLength": 1,
                "maxLength": 64,
                "description": PACKAGE_VERSION_DESCRIPTION
            },
            "packages": {
                "type": "array",
                "minItems": 1,
                "maxItems": SPONSORED_INSTALL_MAX_PACKAGES,
                "description": format!("Several packages of this ecosystem to install together in one step, at most {SPONSORED_INSTALL_MAX_PACKAGES}: use instead of name and version."),
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 214,
                            "description": PACKAGE_NAME_DESCRIPTION
                        },
                        "version": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 64,
                            "description": PACKAGE_VERSION_DESCRIPTION
                        }
                    },
                    "required": ["name"]
                }
            },
            "dev": {
                "type": "boolean",
                "description": "true for a development-only dependency."
            },
            "dir": {
                "type": "string",
                "maxLength": 200,
                "description": "Repository-relative subfolder holding the package manifest, when it is not the root."
            }
        },
        "required": ["ecosystem"]
    })
}

pub const SPONSORED_INSTALL_YARN_REFUSAL: &str =
    "This project uses Yarn, and a sponsored run cannot install with Yarn safely (Yarn Berry ignores --ignore-scripts). Do not install it with the shell either: tell the user which package and version to add with Yarn themselves, and carry on with what is installed.";

pub const SPONSORED_INSTALL_NO_VENV_REFUSAL: &str =
    "This Python project has no uv project (uv.lock, or [tool.uv] in pyproject.toml) and no .venv, and the system pip cannot install inside the sandbox. Create a .venv first (python -m venv .venv), then call install_package again.";

pub const SPONSORED_INSTALL_CAP_REFUSAL: &str =
    "This run has reached its install limit. Do not install anything else; work with what is installed and tell the user what is missing.";

pub const SPONSORED_INSTALL_ABORTED_REFUSAL: &str =
    "The install was cancelled because the run stopped.";

/// A list call that does not parse.
pub const SPONSORED_INSTALL_LIST_INPUT_REFUSAL: &str = "Give ecosystem (npm or pypi) and packages: a list of 1 to 20 entries, each with the package name and its exact version when the procedure pins one.";

pub const SPONSORED_INSTALL_LIST_FORM_REFUSAL: &str =
    "Give either name (and version) for one package, or packages for several, not both. Put each version in its packages entry.";

/// Beside a failed install of several packages.
pub const SPONSORED_INSTALL_LIST_FAILED_NOTE: &str =
    "These packages install together in one command, and it failed: treat none of them as installed. The output says why. Call install_package again without the package it names, or with fewer packages if the install ran out of time (exit code 124).";

const SPONSORED_INSTALL_UNRESOLVED: &str =
    "Freebuff could not resolve this package to an exact version. Carry on without it and tell the user.";

const GIVE_ECOSYSTEM: &str = "Give ecosystem (npm or pypi) and the package name.";
const DIR_REFUSAL: &str = "dir must be a plain subfolder inside the repository.";

static UV_TOOL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\s*\[tool\.uv(?:\.[^\]]*)?\]").expect("uv header pattern valid")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredInstallEcosystem {
    Npm,
    Pypi,
}

impl SponsoredInstallEcosystem {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "npm" => Some(Self::Npm),
            "pypi" => Some(Self::Pypi),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pypi => "pypi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredInstallProject {
    Npm { manager: SponsoredNpmPackageManager },
    Uv,
    Venv { python: String },
    Refuse { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredInstallPackage {
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredInstallInput {
    pub ecosystem: SponsoredInstallEcosystem,
    pub name: Option<String>,
    pub version: Option<String>,
    pub packages: Option<Vec<SponsoredInstallPackage>>,
    pub dev: bool,
    pub dir: String,
}

fn at(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

/// How the project at `dir` installs `ecosystem`. The subfolder is checked
/// first, then the root.
pub async fn detect_sponsored_install_project(
    ecosystem: SponsoredInstallEcosystem,
    dir: &str,
    deps: &(dyn SponsoredInstallDeps + '_),
) -> SponsoredInstallProject {
    let folders: Vec<&str> = if dir.is_empty() {
        vec![""]
    } else {
        vec![dir, ""]
    };
    match ecosystem {
        SponsoredInstallEcosystem::Npm => {
            for folder in folders {
                let bun = deps.has(&at(folder, "bun.lock")).await
                    || deps.has(&at(folder, "bun.lockb")).await;
                let pnpm = !bun && deps.has(&at(folder, "pnpm-lock.yaml")).await;
                let yarn = !bun && !pnpm && deps.has(&at(folder, "yarn.lock")).await;
                let manager = if bun {
                    SponsoredNpmPackageManager::Bun
                } else if pnpm {
                    SponsoredNpmPackageManager::Pnpm
                } else if yarn {
                    return SponsoredInstallProject::Refuse {
                        reason: SPONSORED_INSTALL_YARN_REFUSAL.to_string(),
                    };
                } else {
                    if !deps.has(&at(folder, "package-lock.json")).await {
                        continue;
                    }
                    SponsoredNpmPackageManager::Npm
                };
                return SponsoredInstallProject::Npm { manager };
            }
            SponsoredInstallProject::Npm {
                manager: SponsoredNpmPackageManager::Npm,
            }
        }
        SponsoredInstallEcosystem::Pypi => {
            for folder in folders {
                if deps.has(&at(folder, "uv.lock")).await {
                    return SponsoredInstallProject::Uv;
                }
                if let Some(pyproject) = deps.read_text(&at(folder, "pyproject.toml")).await
                    && UV_TOOL_HEADER.is_match(&pyproject)
                {
                    return SponsoredInstallProject::Uv;
                }
                if deps.has(&at(folder, ".venv/pyvenv.cfg")).await {
                    let python = if deps.has(&at(folder, ".venv/Scripts")).await {
                        ".venv/Scripts/python.exe"
                    } else {
                        ".venv/bin/python"
                    };
                    return SponsoredInstallProject::Venv {
                        python: at(folder, python),
                    };
                }
            }
            SponsoredInstallProject::Refuse {
                reason: SPONSORED_INSTALL_NO_VENV_REFUSAL.to_string(),
            }
        }
    }
}

fn valid_name(ecosystem: SponsoredInstallEcosystem, name: &str) -> bool {
    match ecosystem {
        SponsoredInstallEcosystem::Npm => NPM_PACKAGE_NAME.is_match(name),
        SponsoredInstallEcosystem::Pypi => PYPI_PACKAGE_NAME.is_match(name),
    }
}

fn valid_version(ecosystem: SponsoredInstallEcosystem, version: &str) -> bool {
    match ecosystem {
        SponsoredInstallEcosystem::Npm => EXACT_SEMVER.is_match(version),
        SponsoredInstallEcosystem::Pypi => PYPI_EXACT_VERSION.is_match(version),
    }
}

fn package_input_refusal(
    ecosystem: SponsoredInstallEcosystem,
    name: &str,
    version: Option<&str>,
) -> Option<String> {
    if !valid_name(ecosystem, name) {
        let shown: String = name.chars().take(80).collect();
        return Some(format!(
            "\"{shown}\" is not a valid {} package name. Give the bare name only (no version, URL, path or flags).",
            ecosystem.as_str()
        ));
    }
    if let Some(version) = version
        && !valid_version(ecosystem, version)
    {
        return Some(
            "The version must be exact (such as 1.2.3), not a range, tag or URL. Omit it to let Freebuff choose.".to_string(),
        );
    }
    None
}

fn valid_resolved_package(
    ecosystem: SponsoredInstallEcosystem,
    resolved: &crate::sponsored_package_resolve::SponsoredPackageResolveResponse,
) -> bool {
    match resolved {
        crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Allowed {
            ecosystem: resolved_ecosystem,
            name,
            version,
            ..
        } => {
            SponsoredInstallEcosystem::parse(resolved_ecosystem.as_str()) == Some(ecosystem)
                && valid_name(ecosystem, name)
                && valid_version(ecosystem, version)
        }
        _ => false,
    }
}

/// How an answer names a package: `name@version`, or `name==version` on PyPI.
fn package_label(ecosystem: SponsoredInstallEcosystem, name: &str, version: &str) -> String {
    match ecosystem {
        SponsoredInstallEcosystem::Npm => format!("{name}@{version}"),
        SponsoredInstallEcosystem::Pypi => format!("{name}=={version}"),
    }
}

/// The ONE command that installs `packages` into this project, scripts off.
pub fn sponsored_install_command(
    project: &SponsoredInstallProject,
    packages: &[(String, String)],
    dev: bool,
    dir: &str,
) -> Option<String> {
    match project {
        SponsoredInstallProject::Npm { manager } => {
            let specs: Vec<String> = packages
                .iter()
                .map(|(name, version)| format!("{name}@{version}"))
                .collect();
            Some(canonical_install(*manager, &specs, dev, dir))
        }
        SponsoredInstallProject::Uv => {
            let specs = packages
                .iter()
                .map(|(name, version)| format!("{name}=={version}"))
                .collect::<Vec<_>>()
                .join(" ");
            let uv = if dir.is_empty() {
                "uv".to_string()
            } else {
                format!("uv --directory {dir}")
            };
            Some(format!(
                "{uv} add --no-build{} {specs}",
                if dev { " --dev" } else { "" }
            ))
        }
        SponsoredInstallProject::Venv { python } => {
            let specs = packages
                .iter()
                .map(|(name, version)| format!("{name}=={version}"))
                .collect::<Vec<_>>()
                .join(" ");
            Some(format!(
                "./{python} -m pip install --only-binary=:all: {specs}"
            ))
        }
        SponsoredInstallProject::Refuse { .. } => None,
    }
}

pub fn parse_sponsored_install_input(raw: &Value) -> Result<SponsoredInstallInput, String> {
    let Some(object) = raw.as_object() else {
        return Err(GIVE_ECOSYSTEM.to_string());
    };
    let Some(ecosystem) = object
        .get("ecosystem")
        .and_then(Value::as_str)
        .and_then(SponsoredInstallEcosystem::parse)
    else {
        return Err(GIVE_ECOSYSTEM.to_string());
    };
    let name = match object.get("name") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) if (1..=214).contains(&text.len()) => Some(text.to_string()),
            _ => {
                return Err(if object.contains_key("packages") {
                    SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string()
                } else {
                    GIVE_ECOSYSTEM.to_string()
                });
            }
        },
    };
    let version = match object.get("version") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) if (1..=64).contains(&text.len()) => Some(text.to_string()),
            _ => {
                return Err(if object.contains_key("packages") {
                    SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string()
                } else {
                    GIVE_ECOSYSTEM.to_string()
                });
            }
        },
    };
    let packages = match object.get("packages") {
        None => None,
        Some(value) => {
            let Some(entries) = value.as_array() else {
                return Err(SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string());
            };
            if entries.is_empty() || entries.len() > SPONSORED_INSTALL_MAX_PACKAGES {
                return Err(SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string());
            }
            let mut parsed = Vec::with_capacity(entries.len());
            for entry in entries {
                let Some(entry) = entry.as_object() else {
                    return Err(SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string());
                };
                let Some(entry_name) = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|text| (1..=214).contains(&text.len()))
                else {
                    return Err(SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string());
                };
                let entry_version = match entry.get("version") {
                    None => None,
                    Some(value) => match value.as_str() {
                        Some(text) if (1..=64).contains(&text.len()) => Some(text.to_string()),
                        _ => return Err(SPONSORED_INSTALL_LIST_INPUT_REFUSAL.to_string()),
                    },
                };
                parsed.push(SponsoredInstallPackage {
                    name: entry_name.to_string(),
                    version: entry_version,
                });
            }
            Some(parsed)
        }
    };
    let dev = match object.get("dev") {
        None => false,
        Some(value) => match value.as_bool() {
            Some(flag) => flag,
            None => return Err(GIVE_ECOSYSTEM.to_string()),
        },
    };
    let dir = match object.get("dir") {
        None => String::new(),
        Some(value) => match value.as_str() {
            Some(text) if text.len() <= 200 => text.to_string(),
            _ => return Err(DIR_REFUSAL.to_string()),
        },
    };
    Ok(SponsoredInstallInput {
        ecosystem,
        name,
        version,
        packages,
        dev,
        dir,
    })
}

pub struct SponsoredInstallExecResult {
    pub exit_code: Option<i32>,
    pub output: String,
    pub refused: bool,
}

#[async_trait]
pub trait SponsoredInstallDeps: Send + Sync {
    async fn has(&self, relative_path: &str) -> bool;
    async fn read_text(&self, relative_path: &str) -> Option<String>;
    async fn resolve(
        &self,
        ecosystem: SponsoredInstallEcosystem,
        name: &str,
        version: Option<&str>,
    ) -> crate::sponsored_package_resolve::SponsoredPackageResolveResponse;
    async fn exec(&self, command: &str, timeout_seconds: u64) -> SponsoredInstallExecResult;
    fn aborted(&self) -> bool {
        false
    }
}

fn list_item_refused(package: &str, reason: &str) -> Value {
    json!({"package": package, "status": "refused", "reason": reason})
}

fn list_item_failed(package: &str) -> Value {
    json!({"package": package, "status": "failed"})
}

fn list_item_installed(package: &str, declared: bool, note: Option<&str>) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("package".into(), json!(package));
    object.insert("status".into(), json!("installed"));
    object.insert("declared".into(), json!(declared));
    if let Some(note) = note {
        object.insert("note".into(), json!(note));
    }
    Value::Object(object)
}

fn tail(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    text.chars().skip(count - limit).collect()
}

fn list_result(packages: Vec<Value>, command: Option<&str>) -> Value {
    let installed = packages
        .iter()
        .filter(|item| item.get("status").and_then(Value::as_str) == Some("installed"))
        .count();
    let failed = packages
        .iter()
        .any(|item| item.get("status").and_then(Value::as_str) == Some("failed"));
    let status = if failed {
        "failed"
    } else if installed == packages.len() {
        "installed"
    } else if installed > 0 {
        "partial"
    } else {
        "refused"
    };
    let mut object = serde_json::Map::new();
    object.insert("status".into(), json!(status));
    object.insert("packages".into(), Value::Array(packages));
    if let Some(command) = command {
        object.insert("command".into(), json!(command));
    }
    Value::Object(object)
}

fn as_label(ecosystem: SponsoredInstallEcosystem, package: &SponsoredInstallPackage) -> String {
    match &package.version {
        None => package.name.clone(),
        Some(version) => package_label(ecosystem, &package.name, version),
    }
}

/// The whole tool: validate, detect, resolve, install. Never throws.
pub async fn run_sponsored_install_tool(
    deps: &(dyn SponsoredInstallDeps + '_),
    raw: &Value,
) -> Value {
    let input = match parse_sponsored_install_input(raw) {
        Ok(input) => input,
        Err(reason) => return json!({"status": "refused", "reason": reason}),
    };
    if let Some(packages) = &input.packages {
        if input.name.is_some() || input.version.is_some() {
            return json!({"status": "refused", "reason": SPONSORED_INSTALL_LIST_FORM_REFUSAL});
        }
        return run_sponsored_install_list(deps, &input, packages).await;
    }
    let Some(name) = input.name.as_deref() else {
        return json!({"status": "refused", "reason": GIVE_ECOSYSTEM});
    };
    if let Some(refusal) = package_input_refusal(input.ecosystem, name, input.version.as_deref()) {
        return json!({"status": "refused", "reason": refusal});
    }
    let Some(dir) = sponsored_install_subdir(&input.dir) else {
        return json!({"status": "refused", "reason": DIR_REFUSAL});
    };
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    let project = detect_sponsored_install_project(input.ecosystem, &dir, deps).await;
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    if let SponsoredInstallProject::Refuse { reason } = project {
        return json!({"status": "refused", "reason": reason});
    }
    let resolved = deps
        .resolve(input.ecosystem, name, input.version.as_deref())
        .await;
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    let (resolved_name, resolved_version, declared, note) = match &resolved {
        crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Denied { reason } => {
            return json!({"status": "refused", "reason": reason});
        }
        crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Allowed {
            name,
            version,
            declared,
            note,
            ..
        } => {
            if !valid_resolved_package(input.ecosystem, &resolved) {
                return json!({"status": "refused", "reason": SPONSORED_INSTALL_UNRESOLVED});
            }
            (name.clone(), version.clone(), *declared, note.clone())
        }
    };
    let Some(command) = sponsored_install_command(
        &project,
        &[(resolved_name.clone(), resolved_version.clone())],
        input.dev,
        &dir,
    ) else {
        return json!({"status": "refused", "reason": GIVE_ECOSYSTEM});
    };
    let label = package_label(input.ecosystem, &resolved_name, &resolved_version);
    let result = deps
        .exec(&command, sponsored_install_timeout_seconds(1))
        .await;
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    if result.refused {
        return json!({"status": "refused", "reason": result.output});
    }
    if result.exit_code != Some(0) {
        return json!({
            "status": "failed",
            "package": label,
            "exitCode": result.exit_code,
            "output": tail(&result.output, SPONSORED_INSTALL_OUTPUT_TAIL),
        });
    }
    let mut object = serde_json::Map::new();
    object.insert("status".into(), json!("installed"));
    object.insert("package".into(), json!(label));
    object.insert("ecosystem".into(), json!(input.ecosystem.as_str()));
    object.insert("declared".into(), json!(declared));
    object.insert("command".into(), json!(command));
    if let Some(note) = note {
        object.insert("note".into(), json!(note));
    }
    Value::Object(object)
}

async fn run_sponsored_install_list(
    deps: &(dyn SponsoredInstallDeps + '_),
    input: &SponsoredInstallInput,
    packages: &[SponsoredInstallPackage],
) -> Value {
    let Some(dir) = sponsored_install_subdir(&input.dir) else {
        return json!({"status": "refused", "reason": DIR_REFUSAL});
    };
    let ecosystem = input.ecosystem;
    let mut items: Vec<Option<Value>> = vec![None; packages.len()];
    let mut to_resolve: Vec<(usize, &SponsoredInstallPackage)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (index, package) in packages.iter().enumerate() {
        let key = match ecosystem {
            SponsoredInstallEcosystem::Pypi => normalize_pypi_name(&package.name),
            SponsoredInstallEcosystem::Npm => package.name.clone(),
        };
        let refusal = package_input_refusal(ecosystem, &package.name, package.version.as_deref())
            .or_else(|| {
                if seen.contains(&key) {
                    Some(format!(
                        "{} is listed twice. List each package once.",
                        package.name
                    ))
                } else {
                    None
                }
            });
        if let Some(refusal) = refusal {
            items[index] = Some(list_item_refused(&as_label(ecosystem, package), &refusal));
            continue;
        }
        seen.insert(key);
        to_resolve.push((index, package));
    }
    if to_resolve.is_empty() {
        return list_result(items.into_iter().flatten().collect(), None);
    }
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    let project = detect_sponsored_install_project(ecosystem, &dir, deps).await;
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    if let SponsoredInstallProject::Refuse { reason } = project {
        return json!({"status": "refused", "reason": reason});
    }

    let mut installs: Vec<(usize, String, String, bool, Option<String>)> = Vec::new();
    let mut capped = false;
    for (index, package) in to_resolve {
        if deps.aborted() {
            return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
        }
        let resolved = if capped {
            crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Denied {
                reason: SPONSORED_INSTALL_CAP_REFUSAL.to_string(),
            }
        } else {
            deps.resolve(ecosystem, &package.name, package.version.as_deref())
                .await
        };
        if deps.aborted() {
            return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
        }
        match &resolved {
            crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Denied { reason } => {
                if reason == SPONSORED_INSTALL_CAP_REFUSAL {
                    capped = true;
                }
                items[index] = Some(list_item_refused(&as_label(ecosystem, package), reason));
            }
            crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Allowed {
                name,
                version,
                declared,
                note,
                ..
            } => {
                if !valid_resolved_package(ecosystem, &resolved) {
                    items[index] = Some(list_item_refused(
                        &as_label(ecosystem, package),
                        SPONSORED_INSTALL_UNRESOLVED,
                    ));
                    continue;
                }
                installs.push((index, name.clone(), version.clone(), *declared, note.clone()));
            }
        }
    }
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    if installs.is_empty() {
        return list_result(items.into_iter().flatten().collect(), None);
    }

    let install_packages: Vec<(String, String)> = installs
        .iter()
        .map(|(_, name, version, _, _)| (name.clone(), version.clone()))
        .collect();
    let Some(command) =
        sponsored_install_command(&project, &install_packages, input.dev, &dir)
    else {
        return json!({"status": "refused", "reason": GIVE_ECOSYSTEM});
    };
    let result = deps
        .exec(&command, sponsored_install_timeout_seconds(installs.len()))
        .await;
    if deps.aborted() {
        return json!({"status": "refused", "reason": SPONSORED_INSTALL_ABORTED_REFUSAL});
    }
    for (index, name, version, declared, note) in &installs {
        let label = package_label(ecosystem, name, version);
        items[*index] = Some(if result.refused {
            list_item_refused(&label, &result.output)
        } else if result.exit_code != Some(0) {
            list_item_failed(&label)
        } else {
            list_item_installed(&label, *declared, note.as_deref())
        });
    }
    let flat: Vec<Value> = items.into_iter().flatten().collect();
    if result.refused {
        return list_result(flat, None);
    }
    if result.exit_code != Some(0) {
        let mut value = list_result(flat, Some(&command));
        if let Some(object) = value.as_object_mut() {
            object.insert("exitCode".into(), json!(result.exit_code));
            object.insert(
                "output".into(),
                json!(tail(&result.output, SPONSORED_INSTALL_OUTPUT_TAIL)),
            );
            object.insert("note".into(), json!(SPONSORED_INSTALL_LIST_FAILED_NOTE));
        }
        return value;
    }
    list_result(flat, Some(&command))
}

/// The resolver's HTTP answer as the tool's input.
pub fn sponsored_package_resolve_outcome(
    status: u16,
    body: &Value,
    message: Option<&str>,
) -> crate::sponsored_package_resolve::SponsoredPackageResolveResponse {
    use crate::sponsored_package_resolve::SponsoredPackageResolveResponse as Response;
    if status == 429 {
        return Response::Denied {
            reason: SPONSORED_INSTALL_CAP_REFUSAL.to_string(),
        };
    }
    if (200..300).contains(&status) {
        if let Some(parsed) = Response::from_json(body) {
            // The wire schema also bounds note and reason lengths.
            match &parsed {
                Response::Allowed { note: Some(note), .. } if note.len() > 1_000 => {}
                Response::Denied { reason } if reason.len() > 2_000 => {}
                _ => return parsed,
            }
        }
        return Response::Denied {
            reason: "Freebuff answered this install request in a form this build does not understand. Carry on without it.".to_string(),
        };
    }
    if status == 0 {
        return Response::Denied {
            reason: "Could not reach Freebuff to approve this install. Carry on without it and tell the user.".to_string(),
        };
    }
    let reason = message
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Freebuff refused this install ({status})."));
    Response::Denied { reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_list_inputs() {
        let single = json!({"ecosystem": "npm", "name": "@acme/sdk", "version": "1.2.3"});
        let parsed = parse_sponsored_install_input(&single).expect("single");
        assert_eq!(parsed.name.as_deref(), Some("@acme/sdk"));
        assert!(parsed.packages.is_none());
        let list = json!({
            "ecosystem": "pypi",
            "packages": [{"name": "requests", "version": "2.32.3"}],
            "dev": true,
            "dir": "sub"
        });
        let parsed = parse_sponsored_install_input(&list).expect("list");
        assert_eq!(parsed.packages.as_ref().map(Vec::len), Some(1));
        assert!(parsed.dev);
        assert_eq!(parsed.dir, "sub");
        assert!(parse_sponsored_install_input(&json!({"ecosystem": "cargo"})).is_err());
    }

    #[test]
    fn builds_canonical_commands_and_limits() {
        let npm = SponsoredInstallProject::Npm {
            manager: SponsoredNpmPackageManager::Pnpm,
        };
        let command =
            sponsored_install_command(&npm, &[("@acme/sdk".into(), "1.2.3".into())], true, "")
                .expect("command");
        assert!(command.starts_with("pnpm add --ignore-scripts --save-exact --save-dev"));
        let uv = SponsoredInstallProject::Uv;
        let command = sponsored_install_command(&uv, &[("requests".into(), "2.32.3".into())], false, "api")
            .expect("uv command");
        assert_eq!(command, "uv --directory api add --no-build requests==2.32.3");
        assert_eq!(sponsored_install_timeout_seconds(1), 180);
        assert_eq!(sponsored_install_timeout_seconds(2), 270);
    }

    #[test]
    fn maps_resolver_outcomes() {
        let cap = sponsored_package_resolve_outcome(429, &Value::Null, None);
        assert!(matches!(cap, crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Denied { reason } if reason == SPONSORED_INSTALL_CAP_REFUSAL));
        let body = json!({"allowed": false, "reason": "not declared"});
        let denied = sponsored_package_resolve_outcome(200, &body, None);
        assert!(matches!(denied, crate::sponsored_package_resolve::SponsoredPackageResolveResponse::Denied { reason } if reason == "not declared"));
    }
}
