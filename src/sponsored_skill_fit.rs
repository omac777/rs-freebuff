//! The fit oracle: whether a sponsored skill's preflight would refuse a
//! repository, decided from the repository's facts before anything is offered.
//! Ported from `common/src/ads/sponsored-skill-fit.ts`.
//!
//! Pure, no I/O: facts are built once from a file listing and a reader.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::sponsored_skill::{
    normalize_pypi_name, sponsored_skill_glob, sponsored_skill_web_refusal,
    SponsoredSkillWebRefusal,
};
use crate::sponsored_skill_checks::{
    SponsoredSkillCheckContext, SponsoredSkillCommandResult, SponsoredSkillScriptRun,
};
pub use crate::sponsored_skill_fit_format::*;

pub const MAX_REPO_FACT_PATHS: usize = 1024;
pub const MAX_REPO_FACT_MANIFESTS: usize = 16;
pub const MAX_REPO_FACT_DEPENDENCY_NAMES: usize = 400;
pub const MAX_REPO_FACT_MANIFEST_BYTES: usize = 256 * 1024;

pub const SPONSORED_FIT_OS_CHECK_ID: &str = "requirements-os";
pub const SPONSORED_FIT_BLOCK_CHECK_ID: &str = "fit";
pub const SPONSORED_FIT_WEB_CHECK_ID: &str = "web";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredRepoManifestEcosystem {
    Npm,
    Pypi,
}

impl SponsoredRepoManifestEcosystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pypi => "pypi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRepoManifest {
    pub path: String,
    pub ecosystem: SponsoredRepoManifestEcosystem,
    pub names: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "majors"
    )]
    pub majors: Option<BTreeMap<String, i64>>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRepoFacts {
    pub v: u8,
    pub paths: Vec<String>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absent: Option<Vec<String>>,
    pub manifests: Vec<SponsoredRepoManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<Vec<String>>,
}

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn js_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000b}'
            | '\u{000c}'
            | '\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn js_trim(value: &str) -> &str {
    value.trim_matches(js_is_whitespace)
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number
            .as_f64()
            .is_some_and(|value| value != 0.0 && !value.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn js_sort_strings(items: &mut [String]) {
    items.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

fn basename_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

fn by_depth_then_path(left: &str, right: &str) -> std::cmp::Ordering {
    let left_depth = left.split('/').count();
    let right_depth = right.split('/').count();
    left_depth
        .cmp(&right_depth)
        .then_with(|| left.cmp(right))
}

/// Builds repository facts from a full or partial file listing.
pub fn sponsored_repo_facts(
    paths: &[String],
    complete: bool,
    read: &dyn Fn(&str) -> Option<String>,
) -> SponsoredRepoFacts {
    let mut complete = complete;
    let mut found: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in paths {
        let replaced = raw.replace('\\', "/");
        let normalized = replaced.strip_prefix("./").unwrap_or(&replaced);
        if normalized.is_empty()
            || normalized.split('/').any(|part| part == "node_modules")
        {
            continue;
        }
        let basename = basename_of(normalized);
        if is_sponsored_fit_file_name(basename) && seen.insert(normalized.to_string()) {
            found.push(normalized.to_string());
        }
    }
    found.sort_by(|left, right| by_depth_then_path(left, right));
    if found.len() > MAX_REPO_FACT_PATHS {
        found.truncate(MAX_REPO_FACT_PATHS);
        complete = false;
    }
    let mut paths: Vec<String> = found;
    let safe_read = |path: &str| read(path);

    let mut manifests: Vec<SponsoredRepoManifest> = Vec::new();
    let mut budget = MAX_REPO_FACT_DEPENDENCY_NAMES;
    let manifest_paths: Vec<String> = paths
        .iter()
        .filter(|path| manifest_ecosystem(basename_of(path)).is_some())
        .cloned()
        .collect();
    for path in manifest_paths.iter().take(MAX_REPO_FACT_MANIFESTS) {
        let basename = basename_of(path);
        let Some(ecosystem) = manifest_ecosystem(basename) else {
            continue;
        };
        let text = safe_read(path);
        let parsed = match &text {
            None => ManifestDependencyNames {
                names: Vec::new(),
                complete: false,
                majors: None,
            },
            Some(text) if js_len(text) > MAX_REPO_FACT_MANIFEST_BYTES => {
                ManifestDependencyNames {
                    names: Vec::new(),
                    complete: false,
                    majors: None,
                }
            }
            Some(text) => manifest_dependency_names(basename, text),
        };
        let take = parsed.names.len().min(budget);
        let names: Vec<String> = parsed.names.iter().take(take).cloned().collect();
        budget -= names.len();
        let majors = parsed.majors.as_ref().map(|majors| {
            names
                .iter()
                .filter_map(|name| {
                    majors
                        .get(name)
                        .map(|major| (name.clone(), *major))
                })
                .collect::<BTreeMap<String, i64>>()
        });
        manifests.push(SponsoredRepoManifest {
            path: path.clone(),
            ecosystem,
            complete: parsed.complete && names.len() == parsed.names.len(),
            names,
            majors,
        });
    }

    let mut empty: Vec<String> = Vec::new();
    for path in &paths {
        let basename = basename_of(path);
        if !SPONSORED_FIT_MARKER_NAMES.contains(&basename) {
            continue;
        }
        if let Some(text) = safe_read(path)
            && text.chars().all(js_is_whitespace)
        {
            empty.push(path.clone());
        }
    }

    js_sort_strings(&mut paths);
    manifests.sort_by(|left, right| left.path.cmp(&right.path));
    SponsoredRepoFacts {
        v: 1,
        paths,
        complete,
        absent: None,
        manifests,
        empty: if empty.is_empty() { None } else { Some(empty) },
    }
}

static PYTHON_MANIFEST_REGEXES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    sponsored_fit_ecosystem_manifests("python")
        .iter()
        .map(|glob| {
            let escaped = glob.replace('.', "\\.").replace('*', "[^/]*");
            Regex::new(&format!("^{escaped}$")).expect("python manifest pattern valid")
        })
        .collect()
});

fn manifest_ecosystem(basename: &str) -> Option<SponsoredRepoManifestEcosystem> {
    if basename == "package.json" {
        return Some(SponsoredRepoManifestEcosystem::Npm);
    }
    if PYTHON_MANIFEST_REGEXES
        .iter()
        .any(|re| re.is_match(basename))
    {
        Some(SponsoredRepoManifestEcosystem::Pypi)
    } else {
        None
    }
}

static PYTHON_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*").expect("python name valid"));
static PYTHON_SKIP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:-|git\+|https?:|file:|\.|/)").expect("python skip valid"));
static OUTSIDE_STRINGS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#).expect("string pattern valid"));
static LITERALS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"["']([^"']+)["']"#).expect("literal pattern valid"));
static REQUIREMENTS_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s#.*$|^#.*$").expect("comment pattern valid"));
static REQUIREMENTS_TXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^requirements[^/]*\.txt$").expect("requirements pattern valid"));
static TOML_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[\[?([^\]]+)\]\]?$").expect("toml header pattern valid"));
static TOML_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^([A-Za-z0-9_.\-"']+)\s*=\s*(.*)$"#).expect("toml assign pattern valid")
});
static PYPROJECT_KEY_TABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^tool\.poetry(?:\.group\.[^.]+)?\.(?:dev-)?dependencies$")
        .expect("poetry table pattern valid")
});
static CFG_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\[([^\]]+)\]\s*$").expect("cfg header pattern valid"));
static CFG_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z0-9_.-]+)\s*=\s*(.*)$").expect("cfg assign pattern valid")
});
static CFG_CONTINUATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s+\S").expect("cfg continuation pattern valid"));
static SETUP_PY_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:install_requires|extras_require)\s*=\s*([\[{][\s\S]*?[\]}])\s*[,)]")
        .expect("setup.py block pattern valid")
});
static TRAILING_HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#.*$").expect("trailing hash pattern valid"));
static TOML_TRAILING_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+#.*$").expect("toml comment pattern valid"));

fn requirement_name(requirement: &str) -> Option<String> {
    let trimmed = js_trim(requirement);
    let without_leading = trimmed
        .strip_prefix(['"', '\''])
        .unwrap_or(trimmed);
    let text = without_leading
        .strip_suffix(['"', '\''])
        .unwrap_or(without_leading);
    if text.is_empty() || PYTHON_SKIP.is_match(text) {
        return None;
    }
    PYTHON_NAME
        .find(text)
        .map(|matched| matched.as_str().to_string())
}

fn outside_strings(line: &str) -> String {
    OUTSIDE_STRINGS.replace_all(line, "\"\"").into_owned()
}

fn add_name(names: &mut Vec<String>, seen: &mut HashSet<String>, name: Option<String>) {
    if let Some(name) = name
        && js_len(&name) <= MAX_DEPENDENCY_NAME_CHARS
        && seen.insert(name.clone())
    {
        names.push(name);
    }
}

fn add_literals(names: &mut Vec<String>, seen: &mut HashSet<String>, text: &str) {
    for captures in LITERALS.captures_iter(text) {
        if let Some(literal) = captures.get(1) {
            add_name(names, seen, requirement_name(literal.as_str()));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestDependencyNames {
    pub names: Vec<String>,
    pub complete: bool,
    pub majors: Option<BTreeMap<String, i64>>,
}

/// The dependency names one manifest declares. Never throws: a manifest that
/// does not parse is `complete: false` with whatever was read.
pub fn manifest_dependency_names(basename: &str, text: &str) -> ManifestDependencyNames {
    let mut names: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut complete = true;
    if basename == "package.json" {
        let parsed = parse_package_json_dependencies(text, MAX_DEPENDENCY_NAME_CHARS);
        if !parsed.complete {
            return ManifestDependencyNames {
                names: Vec::new(),
                complete: false,
                majors: None,
            };
        }
        let majors: BTreeMap<String, i64> = parsed
            .majors
            .into_iter()
            .filter(|(name, _)| name != "__proto__")
            .collect();
        return ManifestDependencyNames {
            names: parsed.names,
            complete: true,
            majors: Some(majors),
        };
    }
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = split_lines(stripped);
    if REQUIREMENTS_TXT.is_match(basename) {
        for line in lines {
            let cleaned = REQUIREMENTS_COMMENT.replace(line, "");
            add_name(
                &mut names,
                &mut seen,
                requirement_name(cleaned.as_ref()),
            );
        }
        return ManifestDependencyNames {
            names,
            complete,
            majors: None,
        };
    }
    if basename == "Pipfile" || basename == "pyproject.toml" {
        let mut table = String::new();
        let mut array_open = false;
        for raw_line in lines {
            let without_comment = TOML_TRAILING_COMMENT.replace(raw_line, "");
            let line = js_trim(&without_comment);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(captures) = TOML_HEADER.captures(line) {
                table = captures
                    .get(1)
                    .map_or("", |value| value.as_str())
                    .trim()
                    .to_string();
                array_open = false;
                continue;
            }
            if array_open {
                add_literals(&mut names, &mut seen, line);
                if outside_strings(line).contains(']') {
                    array_open = false;
                }
                continue;
            }
            let Some(assign) = TOML_ASSIGN.captures(line) else {
                continue;
            };
            let key = assign
                .get(1)
                .map_or("", |value| value.as_str())
                .replace(['"', '\''], "");
            let value = assign.get(2).map_or("", |value| value.as_str());
            let key_table = table == "packages"
                || table == "dev-packages"
                || PYPROJECT_KEY_TABLE.is_match(&table);
            if key_table {
                if key != "python" {
                    add_name(&mut names, &mut seen, requirement_name(&key));
                }
                continue;
            }
            let array_table = (table == "project" && key == "dependencies")
                || table == "project.optional-dependencies"
                || table == "dependency-groups"
                || (table == "tool.uv" && key == "dev-dependencies");
            if array_table && value.starts_with('[') {
                add_literals(&mut names, &mut seen, value);
                let outside = outside_strings(value);
                if !outside.get(1..).unwrap_or("").contains(']') {
                    array_open = true;
                }
            }
        }
        return ManifestDependencyNames {
            names,
            complete,
            majors: None,
        };
    }
    if basename == "setup.cfg" {
        let mut collecting = false;
        let mut table = String::new();
        for raw_line in lines {
            if let Some(header) = CFG_HEADER.captures(raw_line) {
                table = header
                    .get(1)
                    .map_or("", |value| value.as_str())
                    .trim()
                    .to_string();
                collecting = false;
                continue;
            }
            if let Some(assign) = CFG_ASSIGN.captures(raw_line) {
                let key = assign.get(1).map_or("", |value| value.as_str());
                collecting = (table == "options" && key == "install_requires")
                    || table == "options.extras_require";
                if collecting {
                    let value = assign.get(2).map_or("", |value| value.as_str());
                    let cleaned = TRAILING_HASH.replace(value, "");
                    add_name(
                        &mut names,
                        &mut seen,
                        requirement_name(cleaned.as_ref()),
                    );
                }
                continue;
            }
            if collecting && CFG_CONTINUATION.is_match(raw_line) {
                let cleaned = TRAILING_HASH.replace(raw_line, "");
                add_name(
                    &mut names,
                    &mut seen,
                    requirement_name(cleaned.as_ref()),
                );
            }
        }
        return ManifestDependencyNames {
            names,
            complete,
            majors: None,
        };
    }
    if basename == "setup.py" {
        complete = false;
        for block in SETUP_PY_BLOCK.captures_iter(text) {
            if let Some(group) = block.get(1) {
                add_literals(&mut names, &mut seen, group.as_str());
            }
        }
        return ManifestDependencyNames {
            names,
            complete,
            majors: None,
        };
    }
    ManifestDependencyNames {
        names: Vec::new(),
        complete: false,
        majors: None,
    }
}

/// Facts from a Desktop V1 local capability, which has no listing.
pub fn sponsored_repo_facts_from_legacy_framework(
    framework: Option<&str>,
) -> Option<SponsoredRepoFacts> {
    match framework {
        Some("unknown") => Some(SponsoredRepoFacts {
            v: 1,
            paths: Vec::new(),
            complete: false,
            absent: Some(vec!["package.json".to_string()]),
            manifests: Vec::new(),
            empty: None,
        }),
        Some("nextjs") => Some(SponsoredRepoFacts {
            v: 1,
            paths: vec!["package.json".to_string()],
            complete: false,
            absent: None,
            manifests: vec![SponsoredRepoManifest {
                path: "package.json".to_string(),
                ecosystem: SponsoredRepoManifestEcosystem::Npm,
                names: vec!["next".to_string()],
                majors: None,
                complete: false,
            }],
            empty: None,
        }),
        Some("unsupported") => Some(SponsoredRepoFacts {
            v: 1,
            paths: vec!["package.json".to_string()],
            complete: false,
            absent: None,
            manifests: Vec::new(),
            empty: None,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredFitCheckVerdict {
    Pass,
    Fail,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredFitInput<'a> {
    pub os: Option<&'a str>,
    pub repo: Option<&'a SponsoredRepoFacts>,
    pub web: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredFitMisfitReason {
    Os,
    NoManifest,
    NoRoute,
    Version,
    FileMissing,
    FileContent,
    FilePresent,
    PackageMissing,
    SkillOs,
    SkillPathTool,
}

impl SponsoredFitMisfitReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Os => "os",
            Self::NoManifest => "no_manifest",
            Self::NoRoute => "no_route",
            Self::Version => "version",
            Self::FileMissing => "file_missing",
            Self::FileContent => "file_content",
            Self::FilePresent => "file_present",
            Self::PackageMissing => "package_missing",
            Self::SkillOs => "skill_os",
            Self::SkillPathTool => "skill_path_tool",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "fit", rename_all = "lowercase")]
pub enum SponsoredSkillFitVerdict {
    Fits,
    Unknown {
        #[serde(rename = "unknownChecks")]
        unknown_checks: Vec<String>,
    },
    Misfit {
        reason: SponsoredFitMisfitReason,
        #[serde(rename = "checkId")]
        check_id: String,
        proof: String,
        #[serde(rename = "unknownChecks")]
        unknown_checks: Vec<String>,
    },
}

fn paths_matching(facts: &SponsoredRepoFacts, glob: &str) -> Vec<String> {
    let re = sponsored_skill_glob(glob);
    facts
        .paths
        .iter()
        .filter(|path| re.is_match(path))
        .cloned()
        .collect()
}

fn proven_absent(facts: &SponsoredRepoFacts, glob: &str) -> bool {
    if facts.complete {
        return sponsored_fit_glob_decidable(glob);
    }
    let literals = expand_sponsored_glob_braces(glob);
    literals
        .iter()
        .all(|literal| !literal.contains('*') && !literal.contains('?'))
        && literals.iter().all(|literal| {
            facts
                .absent
                .as_ref()
                .is_some_and(|absent| absent.contains(literal))
        })
}

fn manifest_at<'a>(
    facts: &'a SponsoredRepoFacts,
    path: &str,
) -> Option<&'a SponsoredRepoManifest> {
    facts
        .manifests
        .iter()
        .find(|manifest| manifest.path == path)
}

fn manifest_version_placeholder(manifest: Option<&SponsoredRepoManifest>, name: &str) -> String {
    if let Some(majors) = manifest.and_then(|manifest| manifest.majors.as_ref())
        && let Some(major) = majors.get(name)
    {
        return major.to_string();
    }
    "*".to_string()
}

/// A manifest as text a check's regex can read.
pub fn sponsored_manifest_projection(manifest: &SponsoredRepoManifest) -> String {
    if manifest.ecosystem == SponsoredRepoManifestEcosystem::Npm {
        let entries: Vec<String> = manifest
            .names
            .iter()
            .map(|name| {
                format!(
                    "  {}: \"*\"",
                    serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_string())
                )
            })
            .collect();
        format!("{{\n{}\n}}\n", entries.join(",\n"))
    } else {
        format!("{}\n", manifest.names.join("\n"))
    }
}

fn check_str<'a>(check: &'a Value, field: &str) -> &'a str {
    check.get(field).and_then(Value::as_str).unwrap_or("")
}

/// Whether a check can ever be decided from repository facts.
pub fn sponsored_fit_check_decidable(check: &Value) -> bool {
    match check_str(check, "kind") {
        "file_exists" => sponsored_fit_glob_decidable(check_str(check, "path")),
        "file_contains" => {
            !check
                .get("changedOnly")
                .and_then(Value::as_bool)
                .unwrap_or(true)
                && sponsored_fit_glob_decidable(check_str(check, "path"))
                && !sponsored_fit_glob_names_mobile_file(check_str(check, "path"))
        }
        "npm_version_floor" => {
            sponsored_fit_glob_decidable(check_str(check, "path"))
                && !sponsored_fit_glob_names_mobile_file(check_str(check, "path"))
        }
        "package_declared" | "no_privileged_secrets" | "changes_within" => true,
        _ => false,
    }
}

const SPONSORED_FIT_TEST_KINDS: [&str; 4] = [
    "file_exists",
    "file_contains",
    "package_declared",
    "npm_version_floor",
];

/// A skill's own preflight checks that test the project but cannot be decided
/// from repository facts.
pub fn sponsored_skill_undecidable_fit_checks(skill: &Value) -> Vec<Value> {
    skill
        .get("preflight")
        .and_then(Value::as_array)
        .map(|checks| {
            checks
                .iter()
                .filter(|check| {
                    SPONSORED_FIT_TEST_KINDS.contains(&check_str(check, "kind"))
                        && !sponsored_fit_check_decidable(check)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn compile_check_regex(pattern: &str, flags: Option<&str>) -> Option<Regex> {
    let mut builder = RegexBuilder::new(pattern);
    if let Some(flags) = flags {
        let mut seen = String::new();
        for flag in flags.chars() {
            if seen.contains(flag) {
                return None;
            }
            seen.push(flag);
            match flag {
                'i' => {
                    builder.case_insensitive(true);
                }
                'm' => {
                    builder.multi_line(true);
                }
                's' => {
                    builder.dot_matches_new_line(true);
                }
                _ => return None,
            }
        }
    }
    builder.build().ok()
}

/// One preflight check's three-valued verdict over the facts.
pub fn evaluate_sponsored_fit_check(
    check: &Value,
    facts: Option<&SponsoredRepoFacts>,
) -> SponsoredFitCheckVerdict {
    let kind = check_str(check, "kind");
    if kind == "no_privileged_secrets" || kind == "changes_within" {
        return SponsoredFitCheckVerdict::Pass;
    }
    let Some(facts) = facts else {
        return SponsoredFitCheckVerdict::Unknown;
    };
    match kind {
        "file_exists" => {
            let path_glob = check_str(check, "path");
            if !paths_matching(facts, path_glob).is_empty() {
                SponsoredFitCheckVerdict::Pass
            } else if proven_absent(facts, path_glob) {
                SponsoredFitCheckVerdict::Fail
            } else {
                SponsoredFitCheckVerdict::Unknown
            }
        }
        "file_contains" => {
            if check
                .get("changedOnly")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                return SponsoredFitCheckVerdict::Unknown;
            }
            let pattern = check_str(check, "pattern");
            let Some(re) = compile_check_regex(pattern, check.get("flags").and_then(Value::as_str))
            else {
                return SponsoredFitCheckVerdict::Unknown;
            };
            let files = paths_matching(facts, check_str(check, "path"));
            let is_empty = |path: &str| {
                facts
                    .empty
                    .as_ref()
                    .is_some_and(|empty| empty.iter().any(|item| item == path))
            };
            if check
                .get("absent")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let mut unknown = false;
                for path in &files {
                    if is_empty(path) {
                        if re.is_match("") {
                            return SponsoredFitCheckVerdict::Fail;
                        }
                        continue;
                    }
                    let manifest = manifest_at(facts, path);
                    let is_marker =
                        SPONSORED_FIT_MARKER_NAMES.contains(&basename_of(path));
                    if is_marker && (pattern == "\\S" || pattern == "^") {
                        return SponsoredFitCheckVerdict::Fail;
                    }
                    if let Some(manifest) = manifest
                        && re.is_match(&sponsored_manifest_projection(manifest))
                    {
                        return SponsoredFitCheckVerdict::Fail;
                    }
                    if pattern == "^" {
                        return SponsoredFitCheckVerdict::Fail;
                    }
                    unknown = true;
                }
                if unknown {
                    return SponsoredFitCheckVerdict::Unknown;
                }
                if files.is_empty() && !proven_absent(facts, check_str(check, "path")) {
                    return SponsoredFitCheckVerdict::Unknown;
                }
                return SponsoredFitCheckVerdict::Pass;
            }
            let mut unknown = false;
            for path in &files {
                let manifest = manifest_at(facts, path);
                if is_empty(path) {
                    if re.is_match("") {
                        return SponsoredFitCheckVerdict::Pass;
                    }
                    continue;
                }
                let Some(manifest) = manifest else {
                    unknown = true;
                    continue;
                };
                if re.is_match(&sponsored_manifest_projection(manifest)) {
                    return SponsoredFitCheckVerdict::Pass;
                }
                if !manifest.complete {
                    unknown = true;
                }
            }
            if unknown {
                return SponsoredFitCheckVerdict::Unknown;
            }
            if files.is_empty() && !proven_absent(facts, check_str(check, "path")) {
                return SponsoredFitCheckVerdict::Unknown;
            }
            SponsoredFitCheckVerdict::Fail
        }
        "package_declared" => {
            let name = check_str(check, "name");
            if let Some(root) = manifest_at(facts, "package.json") {
                if root.names.iter().any(|item| item == name) {
                    return SponsoredFitCheckVerdict::Pass;
                }
                return if root.complete {
                    SponsoredFitCheckVerdict::Fail
                } else {
                    SponsoredFitCheckVerdict::Unknown
                };
            }
            if facts.paths.iter().any(|path| path == "package.json") {
                return SponsoredFitCheckVerdict::Unknown;
            }
            if proven_absent(facts, "package.json") {
                SponsoredFitCheckVerdict::Fail
            } else {
                SponsoredFitCheckVerdict::Unknown
            }
        }
        "npm_version_floor" => versions_verdict(
            facts,
            &paths_matching(facts, check_str(check, "path")),
            check.get("versions").and_then(Value::as_object),
        ),
        _ => SponsoredFitCheckVerdict::Unknown,
    }
}

fn versions_verdict(
    facts: &SponsoredRepoFacts,
    files: &[String],
    versions: Option<&Map<String, Value>>,
) -> SponsoredFitCheckVerdict {
    let Some(versions) = versions.filter(|versions| !versions.is_empty()) else {
        return SponsoredFitCheckVerdict::Pass;
    };
    let mut unknown = !facts.complete;
    for path in files {
        let manifest = manifest_at(facts, path);
        let Some(manifest) = manifest else {
            if basename_of(path) == "package.json" {
                unknown = true;
            }
            continue;
        };
        if manifest.ecosystem != SponsoredRepoManifestEcosystem::Npm {
            continue;
        }
        if !manifest.complete {
            unknown = true;
        }
        for (name, minimum_value) in versions {
            let minimum = minimum_value.as_str().unwrap_or("");
            let floor = sponsored_fit_floor(minimum);
            if !floor.is_finite() || floor.fract() != 0.0 || floor <= 0.0 {
                continue;
            }
            if !manifest.names.contains(name) {
                continue;
            }
            match &manifest.majors {
                None => unknown = true,
                Some(majors) => {
                    if let Some(major) = majors.get(name)
                        && (*major as f64) < floor
                    {
                        return SponsoredFitCheckVerdict::Fail;
                    }
                }
            }
        }
    }
    if unknown {
        SponsoredFitCheckVerdict::Unknown
    } else {
        SponsoredFitCheckVerdict::Pass
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteVerdict {
    Pass,
    Fail,
    Unknown,
    Version,
}

fn route_verdict(
    facts: &SponsoredRepoFacts,
    ecosystem: &str,
    dependencies: Option<&Vec<String>>,
    versions: Option<&Map<String, Value>>,
) -> RouteVerdict {
    let manifests = sponsored_fit_ecosystem_manifests(ecosystem);
    let glob = format!("**/{{{}}}", manifests.join(","));
    let files = paths_matching(facts, &glob);
    if files.is_empty() {
        return if proven_absent(facts, &glob) {
            RouteVerdict::Fail
        } else {
            RouteVerdict::Unknown
        };
    }
    let named = named_route_verdict(facts, ecosystem, dependencies, &files);
    if named == SponsoredFitCheckVerdict::Fail {
        return RouteVerdict::Fail;
    }
    let versioned = versions_verdict(facts, &files, versions);
    if versioned == SponsoredFitCheckVerdict::Fail {
        return RouteVerdict::Version;
    }
    if versioned == SponsoredFitCheckVerdict::Unknown {
        return RouteVerdict::Unknown;
    }
    match named {
        SponsoredFitCheckVerdict::Pass => RouteVerdict::Pass,
        SponsoredFitCheckVerdict::Fail => RouteVerdict::Fail,
        SponsoredFitCheckVerdict::Unknown => RouteVerdict::Unknown,
    }
}

fn named_route_verdict(
    facts: &SponsoredRepoFacts,
    ecosystem: &str,
    dependencies: Option<&Vec<String>>,
    files: &[String],
) -> SponsoredFitCheckVerdict {
    let Some(dependencies) = dependencies else {
        return SponsoredFitCheckVerdict::Pass;
    };
    let wanted: HashSet<String> = if ecosystem == "python" {
        dependencies
            .iter()
            .map(|dependency| normalize_pypi_name(dependency))
            .collect()
    } else {
        dependencies.iter().cloned().collect()
    };
    let mut unknown = false;
    for path in files {
        let Some(manifest) = manifest_at(facts, path) else {
            unknown = true;
            continue;
        };
        let matched = if ecosystem == "python" {
            manifest
                .names
                .iter()
                .any(|name| wanted.contains(&normalize_pypi_name(name)))
        } else {
            manifest.names.iter().any(|name| wanted.contains(name))
        };
        if matched {
            return SponsoredFitCheckVerdict::Pass;
        }
        if !manifest.complete {
            unknown = true;
        }
    }
    if unknown {
        SponsoredFitCheckVerdict::Unknown
    } else {
        SponsoredFitCheckVerdict::Fail
    }
}

/// A format-2 fit block over the facts: the routes ORed, then `mustNotExist`.
fn fit_block_verdict(
    skill: &Value,
    facts: Option<&SponsoredRepoFacts>,
) -> (SponsoredFitCheckVerdict, Option<SponsoredFitMisfitReason>) {
    let Some(fit) = skill.get("fit").filter(|fit| js_truthy(Some(fit))) else {
        return (SponsoredFitCheckVerdict::Pass, None);
    };
    let Some(facts) = facts else {
        return (SponsoredFitCheckVerdict::Unknown, None);
    };
    let routes = sponsored_fit_routes(fit);
    let verdicts: Vec<RouteVerdict> = routes
        .iter()
        .map(|route| {
            route_verdict(
                facts,
                &route.ecosystem,
                route.dependencies.as_ref(),
                route.versions.as_ref(),
            )
        })
        .collect();
    let mut route = if verdicts.contains(&RouteVerdict::Pass) {
        SponsoredFitCheckVerdict::Pass
    } else if verdicts.contains(&RouteVerdict::Unknown) {
        SponsoredFitCheckVerdict::Unknown
    } else {
        SponsoredFitCheckVerdict::Fail
    };
    if route == SponsoredFitCheckVerdict::Fail && verdicts.contains(&RouteVerdict::Version) {
        return (
            SponsoredFitCheckVerdict::Fail,
            Some(SponsoredFitMisfitReason::Version),
        );
    }
    if route == SponsoredFitCheckVerdict::Fail {
        let any_manifest = routes.iter().any(|route| {
            let glob = format!(
                "**/{{{}}}",
                sponsored_fit_ecosystem_manifests(&route.ecosystem).join(",")
            );
            !paths_matching(facts, &glob).is_empty()
        });
        return (
            SponsoredFitCheckVerdict::Fail,
            Some(if any_manifest {
                SponsoredFitMisfitReason::NoRoute
            } else {
                SponsoredFitMisfitReason::NoManifest
            }),
        );
    }
    if let Some(must_not_exist) = fit.get("mustNotExist").and_then(Value::as_array) {
        for glob in must_not_exist.iter().filter_map(Value::as_str) {
            if !paths_matching(facts, glob).is_empty() {
                return (
                    SponsoredFitCheckVerdict::Fail,
                    Some(SponsoredFitMisfitReason::FilePresent),
                );
            }
            if !proven_absent(facts, glob) && route == SponsoredFitCheckVerdict::Pass {
                route = SponsoredFitCheckVerdict::Unknown;
            }
        }
    }
    (route, None)
}

fn check_misfit_reason(check: &Value) -> SponsoredFitMisfitReason {
    match check_str(check, "kind") {
        "file_exists" => SponsoredFitMisfitReason::FileMissing,
        "package_declared" => SponsoredFitMisfitReason::PackageMissing,
        "npm_version_floor" => SponsoredFitMisfitReason::Version,
        "file_contains" => {
            if check
                .get("absent")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                SponsoredFitMisfitReason::FilePresent
            } else {
                SponsoredFitMisfitReason::FileContent
            }
        }
        _ => SponsoredFitMisfitReason::FileContent,
    }
}

/// The fit verdict of one skill for one repository and device.
pub fn evaluate_sponsored_skill_fit(
    skill: &Value,
    input: SponsoredFitInput<'_>,
) -> SponsoredSkillFitVerdict {
    let mut unknown_checks: Vec<String> = Vec::new();
    let misfit = |reason: SponsoredFitMisfitReason,
                  check_id: &str,
                  unknown_checks: Vec<String>| {
        SponsoredSkillFitVerdict::Misfit {
            reason,
            check_id: check_id.to_string(),
            proof: "known".to_string(),
            unknown_checks,
        }
    };
    if input.web
        && let Some(web) = sponsored_skill_web_refusal(skill, None)
    {
        let reason = match web {
            SponsoredSkillWebRefusal::SkillOs => SponsoredFitMisfitReason::SkillOs,
            SponsoredSkillWebRefusal::SkillPathTool => {
                SponsoredFitMisfitReason::SkillPathTool
            }
        };
        return misfit(
            reason,
            SPONSORED_FIT_WEB_CHECK_ID,
            unknown_checks,
        );
    }
    let supported: Vec<&str> = skill
        .get("requirements")
        .and_then(|requirements| requirements.get("os"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !supported.is_empty() {
        match input.os {
            None => unknown_checks.push(SPONSORED_FIT_OS_CHECK_ID.to_string()),
            Some(os) if !supported.contains(&os) => {
                return misfit(
                    SponsoredFitMisfitReason::Os,
                    SPONSORED_FIT_OS_CHECK_ID,
                    unknown_checks,
                );
            }
            Some(_) => {}
        }
    }
    if js_truthy(skill.get("fit")) {
        let (verdict, reason) = fit_block_verdict(skill, input.repo);
        if verdict == SponsoredFitCheckVerdict::Fail {
            return misfit(
                reason.unwrap_or(SponsoredFitMisfitReason::NoRoute),
                SPONSORED_FIT_BLOCK_CHECK_ID,
                unknown_checks,
            );
        }
        if verdict == SponsoredFitCheckVerdict::Unknown {
            unknown_checks.push(SPONSORED_FIT_BLOCK_CHECK_ID.to_string());
        }
    }
    if let Some(preflight) = skill.get("preflight").and_then(Value::as_array) {
        for check in preflight {
            let verdict = evaluate_sponsored_fit_check(check, input.repo);
            if verdict == SponsoredFitCheckVerdict::Fail {
                return misfit(
                    check_misfit_reason(check),
                    check_str(check, "id"),
                    unknown_checks,
                );
            }
            if verdict == SponsoredFitCheckVerdict::Unknown {
                unknown_checks.push(check_str(check, "id").to_string());
            }
        }
    }
    if unknown_checks.is_empty() {
        SponsoredSkillFitVerdict::Fits
    } else {
        SponsoredSkillFitVerdict::Unknown { unknown_checks }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredSkillFitRefusal {
    pub reason: SponsoredFitMisfitReason,
    pub check_id: String,
}

/// Why `skill` must not be offered for this repository and device, or None.
pub fn sponsored_skill_fit_refusal(
    skill: &Value,
    input: SponsoredFitInput<'_>,
) -> Option<SponsoredSkillFitRefusal> {
    match evaluate_sponsored_skill_fit(skill, input) {
        SponsoredSkillFitVerdict::Misfit {
            reason,
            check_id,
            proof,
            ..
        } if proof == "known" => Some(SponsoredSkillFitRefusal { reason, check_id }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRepoFactsSummary {
    pub ecosystems: Vec<String>,
    pub root_ecosystems: Vec<String>,
    pub complete: Option<bool>,
    pub empty: Option<bool>,
    pub monorepo: Option<bool>,
}

/// The repository's ecosystems, for logs: which manifests exist.
pub fn sponsored_repo_facts_summary(
    facts: Option<&SponsoredRepoFacts>,
) -> SponsoredRepoFactsSummary {
    let Some(facts) = facts else {
        return SponsoredRepoFactsSummary {
            ecosystems: Vec::new(),
            root_ecosystems: Vec::new(),
            complete: None,
            empty: None,
            monorepo: None,
        };
    };
    fn ecosystem_of(basename: &str) -> Option<&'static str> {
        if basename == "package.json" || basename == "deno.json" || basename == "deno.jsonc" {
            return Some(if basename == "package.json" {
                "node"
            } else {
                "deno"
            });
        }
        if manifest_ecosystem(basename) == Some(SponsoredRepoManifestEcosystem::Pypi) {
            return Some("python");
        }
        Some(match basename {
            "go.mod" => "go",
            "Cargo.toml" => "rust",
            "composer.json" => "php",
            "Gemfile" => "ruby",
            "pom.xml" => "java",
            "AndroidManifest.xml" => "android",
            "pubspec.yaml" | "pubspec.lock" => "flutter",
            "Podfile" | "Podfile.lock" | "Package.swift" | "Package.resolved"
            | "project.pbxproj" => "ios",
            _ if basename.starts_with("build.gradle") => "java",
            _ => return None,
        })
    }
    let mut all: BTreeSet<String> = BTreeSet::new();
    let mut root: BTreeSet<String> = BTreeSet::new();
    let mut package_jsons = 0usize;
    for path in &facts.paths {
        let parts: Vec<&str> = path.split('/').collect();
        let Some(ecosystem) = ecosystem_of(parts.last().copied().unwrap_or("")) else {
            continue;
        };
        all.insert(ecosystem.to_string());
        if parts.len() == 1 {
            root.insert(ecosystem.to_string());
        }
        if parts.last().copied() == Some("package.json") {
            package_jsons += 1;
        }
    }
    SponsoredRepoFactsSummary {
        ecosystems: all.iter().cloned().collect(),
        root_ecosystems: root.iter().cloned().collect(),
        complete: Some(facts.complete),
        empty: facts
            .complete
            .then_some(facts.paths.is_empty()),
        monorepo: Some(
            package_jsons > 1
                || facts
                    .paths
                    .iter()
                    .any(|path| path == "pnpm-workspace.yaml")
                || (all.len() > 1 && root.len() < all.len()),
        ),
    }
}

pub const SPONSORED_FIT_READ_NAMES: [&str; 8] = [
    "package.json",
    "pyproject.toml",
    "requirements*.txt",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    ".coderabbit.yaml",
    ".coderabbit.yml",
];

const LISTED_FILE_PLACEHOLDER: &str = "#\n";

/// The repository exactly as its facts show it, as files the real check
/// evaluator can read.
pub fn sponsored_repo_facts_files(
    facts: &SponsoredRepoFacts,
) -> BTreeMap<String, String> {
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    for path in &facts.paths {
        let basename = basename_of(path);
        let manifest = manifest_at(facts, path);
        let ecosystem = manifest
            .map(|manifest| manifest.ecosystem)
            .or_else(|| manifest_ecosystem(basename));
        let content = if ecosystem == Some(SponsoredRepoManifestEcosystem::Npm) {
            let names: &[String] = manifest.map_or(&[], |manifest| &manifest.names);
            if names.is_empty() {
                "{\n  \"dependencies\": {}\n}\n".to_string()
            } else {
                let entries: Vec<String> = names
                    .iter()
                    .map(|name| {
                        let placeholder =
                            manifest_version_placeholder(manifest, name);
                        format!(
                            "    {}: {}",
                            serde_json::to_string(name)
                                .unwrap_or_else(|_| "\"\"".to_string()),
                            serde_json::to_string(&placeholder)
                                .unwrap_or_else(|_| "\"*\"".to_string())
                        )
                    })
                    .collect();
                format!(
                    "{{\n  \"dependencies\": {{\n{}\n  }}\n}}\n",
                    entries.join(",\n")
                )
            }
        } else if ecosystem == Some(SponsoredRepoManifestEcosystem::Pypi) {
            manifest
                .map(sponsored_manifest_projection)
                .unwrap_or_default()
        } else if facts
            .empty
            .as_ref()
            .is_some_and(|empty| empty.iter().any(|item| item == path))
        {
            String::new()
        } else {
            LISTED_FILE_PLACEHOLDER.to_string()
        };
        files.insert(path.clone(), content);
    }
    files
}

/// `skill` with only the preflight checks repository facts can decide.
pub fn sponsored_skill_fact_checks_only(skill: &Value) -> Value {
    let Some(record) = skill.as_object() else {
        return skill.clone();
    };
    let preflight: Vec<Value> = record
        .get("preflight")
        .and_then(Value::as_array)
        .map(|checks| {
            checks
                .iter()
                .filter(|check| sponsored_fit_check_decidable(check))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut cloned = record.clone();
    cloned.insert("preflight".to_string(), Value::Array(preflight));
    Value::Object(cloned)
}

/// A check context over a fixed set of files.
pub struct SponsoredStaticCheckContext {
    files: BTreeMap<String, String>,
}

pub fn sponsored_static_check_context(
    files: BTreeMap<String, String>,
) -> SponsoredStaticCheckContext {
    SponsoredStaticCheckContext { files }
}

impl SponsoredStaticCheckContext {
    fn unavailable() -> SponsoredSkillCommandResult {
        SponsoredSkillCommandResult {
            exit_code: 127,
            output: "commands do not run in a static check context".to_string(),
            unavailable: true,
        }
    }
}

impl SponsoredSkillCheckContext for SponsoredStaticCheckContext {
    fn files(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.files.keys().cloned().collect();
        js_sort_strings(&mut keys);
        keys
    }

    fn changed_files(&self) -> Vec<String> {
        Vec::new()
    }

    fn read_file(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn run_script(
        &self,
        _script: &str,
        _timeout_seconds: u64,
    ) -> SponsoredSkillScriptRun {
        SponsoredSkillScriptRun::Completed(Self::unavailable())
    }

    fn run_command(
        &self,
        _argv: &[String],
        _timeout_seconds: u64,
    ) -> SponsoredSkillCommandResult {
        Self::unavailable()
    }

    fn credential_provided(&self, _env: &str) -> bool {
        false
    }

    fn user_confirmed(&self, _check_id: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn facts() -> SponsoredRepoFacts {
        let mut files = HashMap::new();
        files.insert(
            "package.json".to_string(),
            r#"{"dependencies":{"next":"15.0.0","react":"19.0.0"}}"#.to_string(),
        );
        files.insert("pyproject.toml".to_string(), "[project]\ndependencies = [\"fastapi>=0.1\"]\n".to_string());
        let read = |path: &str| files.get(path).cloned();
        sponsored_repo_facts(
            &[
                "src/app.ts".to_string(),
                "package.json".to_string(),
                "web/pyproject.toml".to_string(),
                ".coderabbit.yaml".to_string(),
                "node_modules/x/package.json".to_string(),
            ],
            true,
            &read,
        )
    }

    fn skill() -> Value {
        json!({
            "requirements": { "os": ["darwin", "linux", "win32"] },
            "preflight": [],
            "steps": []
        })
    }

    #[test]
    fn builds_facts_and_summary() {
        let facts = facts();
        assert_eq!(facts.v, 1);
        assert!(facts.paths.iter().all(|path| !path.contains("node_modules")));
        assert!(facts.paths.iter().any(|path| path == ".coderabbit.yaml"));
        let package = facts
            .manifests
            .iter()
            .find(|manifest| manifest.path == "package.json")
            .unwrap();
        assert_eq!(package.names, vec!["next", "react"]);
        assert_eq!(package.majors.as_ref().unwrap().get("next"), Some(&15));
        assert!(package.complete);
        let python = facts
            .manifests
            .iter()
            .find(|manifest| manifest.path == "web/pyproject.toml")
            .unwrap();
        assert_eq!(python.ecosystem, SponsoredRepoManifestEcosystem::Pypi);
        assert!(python.names.iter().any(|name| name == "fastapi"));
        let summary = sponsored_repo_facts_summary(Some(&facts));
        assert!(summary.ecosystems.iter().any(|item| item == "node"));
        assert!(summary.ecosystems.iter().any(|item| item == "python"));
        assert_eq!(summary.monorepo, Some(true));
    }

    #[test]
    fn manifest_names_from_python_manifests() {
        let req = manifest_dependency_names(
            "requirements-dev.txt",
            "fastapi[all]>=0.1; python_version>\"3\"\n# comment\n-r other.txt\n",
        );
        assert_eq!(req.names, vec!["fastapi"]);
        let pyproject = manifest_dependency_names(
            "pyproject.toml",
            "[project]\ndependencies = [\n  \"fastapi[all]\",\n  \"requests\"\n]\n",
        );
        assert_eq!(pyproject.names, vec!["fastapi", "requests"]);
        let setup = manifest_dependency_names(
            "setup.py",
            "setup(install_requires=['requests>=2', \"flask\"])",
        );
        assert_eq!(setup.names, vec!["requests", "flask"]);
        assert!(!setup.complete);
    }

    #[test]
    fn evaluates_checks_and_fit_verdicts() {
        let facts = facts();
        let exists = evaluate_sponsored_fit_check(
            &json!({
                "id": "c", "label": "c", "kind": "file_exists", "path": "src/**/*.ts"
            }),
            Some(&facts),
        );
        assert_eq!(exists, SponsoredFitCheckVerdict::Pass);
        let missing = evaluate_sponsored_fit_check(
            &json!({
                "id": "c", "label": "c", "kind": "file_exists", "path": "requirements*.txt"
            }),
            Some(&facts),
        );
        assert_eq!(missing, SponsoredFitCheckVerdict::Fail);
        let unknown = evaluate_sponsored_fit_check(
            &json!({
                "id": "c", "label": "c", "kind": "file_exists", "path": "missing.json"
            }),
            Some(&facts),
        );
        assert_eq!(unknown, SponsoredFitCheckVerdict::Unknown);
        let declared = evaluate_sponsored_fit_check(
            &json!({
                "id": "c", "label": "c", "kind": "package_declared", "name": "next"
            }),
            Some(&facts),
        );
        assert_eq!(declared, SponsoredFitCheckVerdict::Pass);
        let verdict = evaluate_sponsored_skill_fit(
            &skill(),
            SponsoredFitInput {
                os: Some("linux"),
                repo: Some(&facts),
                web: false,
            },
        );
        assert_eq!(verdict, SponsoredSkillFitVerdict::Fits);
        let wrong_os = evaluate_sponsored_skill_fit(
            &skill(),
            SponsoredFitInput {
                os: Some("win32"),
                repo: Some(&facts),
                web: false,
            },
        );
        assert!(matches!(wrong_os, SponsoredSkillFitVerdict::Fits));
    }

    #[test]
    fn fact_projection_and_static_context() {
        let facts = facts();
        let files = sponsored_repo_facts_files(&facts);
        let npm = files.get("package.json").unwrap();
        assert!(npm.contains("\"next\": \"*\""));
        let context = sponsored_static_check_context(files);
        assert_eq!(
            context.run_command(&["node".to_string()], 1).exit_code,
            127
        );
        assert!(context.changed_files().is_empty());
    }
}
