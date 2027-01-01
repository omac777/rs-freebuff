//! THE structured `fit` block of a sponsored skill (`format: 2`).
//! Ported from `common/src/ads/sponsored-skill-fit-format.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};

const MOBILE_FIT_ECOSYSTEMS: [&str; 3] = ["android", "flutter", "ios"];

pub const SPONSORED_FIT_ROUTE_ECOSYSTEMS: [&str; 5] =
    ["node", "python", "android", "flutter", "ios"];

pub fn is_mobile_fit_ecosystem(ecosystem: &str) -> bool {
    MOBILE_FIT_ECOSYSTEMS.contains(&ecosystem)
}

pub const SPONSORED_NODE_FRAMEWORKS: [&str; 12] = [
    "next",
    "express",
    "fastify",
    "hono",
    "koa",
    "nestjs",
    "vite-react",
    "remix",
    "sveltekit",
    "astro",
    "expo",
    "nuxt",
];

pub const SPONSORED_PYTHON_FRAMEWORKS: [&str; 10] = [
    "fastapi",
    "flask",
    "django",
    "starlette",
    "litestar",
    "sanic",
    "aiohttp",
    "quart",
    "streamlit",
    "gradio",
];

fn node_framework_deps(framework: &str) -> Option<&'static [&'static str]> {
    Some(match framework {
        "next" => &["next"],
        "express" => &["express"],
        "fastify" => &["fastify"],
        "hono" => &["hono"],
        "koa" => &["koa"],
        "nestjs" => &["@nestjs/core"],
        "vite-react" => &["@vitejs/plugin-react", "@vitejs/plugin-react-swc"],
        "remix" => &["@remix-run/react", "@remix-run/node", "@remix-run/dev"],
        "sveltekit" => &["@sveltejs/kit"],
        "astro" => &["astro"],
        "expo" => &["expo"],
        "nuxt" => &["nuxt"],
        _ => return None,
    })
}

fn python_framework_deps(framework: &str) -> Option<&'static [&'static str]> {
    Some(match framework {
        "fastapi" => &["fastapi"],
        "flask" => &["flask"],
        "django" => &["django"],
        "starlette" => &["starlette"],
        "litestar" => &["litestar"],
        "sanic" => &["sanic"],
        "aiohttp" => &["aiohttp"],
        "quart" => &["quart"],
        "streamlit" => &["streamlit"],
        "gradio" => &["gradio"],
        _ => return None,
    })
}

fn framework_deps(ecosystem: &str, framework: &str) -> Option<&'static [&'static str]> {
    match ecosystem {
        "node" => node_framework_deps(framework),
        "python" => python_framework_deps(framework),
        _ => None,
    }
}

/// Known framework names for an ecosystem, in table order.
fn known_frameworks(ecosystem: &str) -> &'static [&'static str] {
    match ecosystem {
        "node" => &SPONSORED_NODE_FRAMEWORKS,
        "python" => &SPONSORED_PYTHON_FRAMEWORKS,
        _ => &[],
    }
}

fn ecosystem_manifests(ecosystem: &str) -> &'static [&'static str] {
    match ecosystem {
        "node" => &["package.json"],
        "python" => &[
            "pyproject.toml",
            "requirements*.txt",
            "setup.py",
            "setup.cfg",
            "Pipfile",
        ],
        "android" => &["AndroidManifest.xml"],
        "flutter" => &["pubspec.yaml"],
        "ios" => &["project.pbxproj", "Podfile"],
        _ => &[],
    }
}

/// The manifest basenames a fit route ecosystem knows.
pub fn sponsored_fit_ecosystem_manifests(ecosystem: &str) -> &'static [&'static str] {
    ecosystem_manifests(ecosystem)
}

const SPONSORED_FIT_MOBILE_NAMES: [&str; 11] = [
    "AndroidManifest.xml",
    "settings.gradle",
    "settings.gradle.kts",
    "libs.versions.toml",
    "pubspec.yaml",
    "pubspec.lock",
    "Podfile",
    "Podfile.lock",
    "Package.swift",
    "Package.resolved",
    "project.pbxproj",
];

/// The CLOSED set of basenames the fit oracle knows for a repository's listing.
pub const SPONSORED_FIT_FILE_NAMES: [&str; 38] = [
    "package.json",
    "pyproject.toml",
    "requirements*.txt",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "uv.lock",
    "poetry.lock",
    "Pipfile.lock",
    "deno.json",
    "deno.jsonc",
    "go.mod",
    "Cargo.toml",
    "composer.json",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "AndroidManifest.xml",
    "settings.gradle",
    "settings.gradle.kts",
    "libs.versions.toml",
    "pubspec.yaml",
    "pubspec.lock",
    "Podfile",
    "Podfile.lock",
    "Package.swift",
    "Package.resolved",
    "project.pbxproj",
    ".coderabbit.yaml",
    ".coderabbit.yml",
];

/// The fit files whose content the facts carry as dependency names.
pub const SPONSORED_FIT_MANIFEST_NAMES: [&str; 6] = [
    "package.json",
    "pyproject.toml",
    "requirements*.txt",
    "setup.py",
    "setup.cfg",
    "Pipfile",
];

/// The marker files whose facts say whether they are empty.
pub const SPONSORED_FIT_MARKER_NAMES: [&str; 2] = [".coderabbit.yaml", ".coderabbit.yml"];

pub const MAX_FIT_ROUTE_DEPENDENCIES: usize = 40;
pub const MAX_FIT_MUST_NOT_EXIST: usize = 8;

pub struct SponsoredFitCheckIds {
    pub manifest: &'static str,
    pub route: &'static str,
    pub versions: &'static str,
    pub must_not_exist: &'static str,
}

pub const SPONSORED_FIT_CHECK_IDS: SponsoredFitCheckIds = SponsoredFitCheckIds {
    manifest: "fit-manifest",
    route: "fit-route",
    versions: "fit-versions",
    must_not_exist: "fit-must-not-exist",
};

pub const MAX_REPO_FACT_MAJOR: i64 = 1_000_000;
pub const MAX_DEPENDENCY_NAME_CHARS: usize = 214;

pub const NPM_DEPENDENCY_SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

static MIN_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^>=([1-9][0-9]{0,2})$").expect("minimum version pattern valid")
});
static PLAIN_NPM_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:[\^~=v]\s*)?(0|[1-9][0-9]*)(?:\.(?:[0-9]+|[xX*])){0,2}\s*$")
        .expect("plain npm version pattern valid")
});
static NPM_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*$")
        .expect("npm name pattern valid")
});
static PYPI_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Za-z0-9]|[A-Za-z0-9][A-Za-z0-9._-]{0,98}[A-Za-z0-9])$")
        .expect("pypi name pattern valid")
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredSkillParseError {
    pub path: String,
    pub message: String,
}

fn push_error(
    errors: &mut Vec<SponsoredSkillParseError>,
    path: impl Into<String>,
    message: impl Into<String>,
) {
    errors.push(SponsoredSkillParseError {
        path: path.into(),
        message: message.into(),
    });
}

fn is_record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn is_integer_number(number: f64) -> bool {
    number.is_finite() && number.fract() == 0.0
}

/// The major of a package.json range that is one plain version, else null.
pub fn plain_npm_major(range: &str) -> Option<i64> {
    let captures = PLAIN_NPM_VERSION.captures(range)?;
    let major = captures.get(1)?.as_str();
    let parsed = major.parse::<i64>().ok()?;
    if parsed <= MAX_REPO_FACT_MAJOR {
        Some(parsed)
    } else {
        None
    }
}



/// A route's `versions` minimum (`>=19`) as its major.
pub fn sponsored_fit_floor(minimum: &str) -> f64 {
    match MIN_VERSION.captures(minimum) {
        Some(captures) => captures
            .get(1)
            .and_then(|value| value.as_str().parse::<f64>().ok())
            .unwrap_or(f64::NAN),
        None => f64::NAN,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageJsonDependencies {
    pub names: Vec<String>,
    pub majors: HashMap<String, i64>,
    pub complete: bool,
}

/// Parses a `package.json` across all dependency sections.
pub fn parse_package_json_dependencies(
    text: &str,
    max_name_chars: usize,
) -> PackageJsonDependencies {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return PackageJsonDependencies::default();
    };
    let Some(root) = parsed.as_object() else {
        return PackageJsonDependencies::default();
    };
    let mut names: Vec<String> = Vec::new();
    let mut majors: HashMap<String, i64> = HashMap::new();
    for field in NPM_DEPENDENCY_SECTIONS {
        let Some(deps) = root.get(field).and_then(Value::as_object) else {
            continue;
        };
        for (key, range) in deps {
            if key.is_empty() || js_len(key) > max_name_chars {
                continue;
            }
            if !names.contains(key) {
                names.push(key.clone());
            }
            let major = range.as_str().and_then(plain_npm_major);
            if let Some(major) = major {
                majors
                    .entry(key.clone())
                    .and_modify(|prev| *prev = (*prev).min(major))
                    .or_insert(major);
            }
        }
    }
    PackageJsonDependencies {
        names,
        majors,
        complete: true,
    }
}

/// Expands `{a,b}` alternation (nested too) into every literal alternative.
pub fn expand_sponsored_glob_braces(glob: &str) -> Vec<String> {
    let chars: Vec<char> = glob.chars().collect();
    let Some(open) = chars.iter().position(|c| *c == '{') else {
        return vec![glob.to_string()];
    };
    let mut depth = 0i32;
    let mut close: Option<usize> = None;
    let mut commas: Vec<usize> = Vec::new();
    for (i, ch) in chars.iter().enumerate().skip(open) {
        if *ch == '{' {
            depth += 1;
        } else if *ch == '}' {
            depth -= 1;
            if depth == 0 {
                close = Some(i);
                break;
            }
        } else if *ch == ',' && depth == 1 {
            commas.push(i);
        }
    }
    let Some(close) = close else {
        return vec![glob.to_string()];
    };
    let head: String = chars[..open].iter().collect();
    let tail: String = chars[close + 1..].iter().collect();
    let mut bounds = vec![open];
    bounds.extend(commas);
    bounds.push(close);
    let mut out = Vec::new();
    for i in 0..bounds.len().saturating_sub(1) {
        let part: String = chars[bounds[i] + 1..bounds[i + 1]].iter().collect();
        let next = format!("{head}{part}{tail}");
        out.extend(expand_sponsored_glob_braces(&next));
    }
    out
}

fn escape_glob_regex(glob: &str) -> String {
    let mut source = String::new();
    for ch in glob.chars() {
        match ch {
            '*' => source.push_str("[^/]*"),
            '?' => source.push_str("[^/]"),
            _ => source.push_str(&regex::escape(&ch.to_string())),
        }
    }
    format!("^{source}$")
}

static FIT_NAME_REGEXES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    SPONSORED_FIT_FILE_NAMES
        .iter()
        .map(|name| {
            Regex::new(&escape_glob_regex(name)).expect("fit file name pattern valid")
        })
        .collect()
});

/// Whether a concrete basename is a fit file (listed in repository facts).
pub fn is_sponsored_fit_file_name(basename: &str) -> bool {
    FIT_NAME_REGEXES.iter().any(|re| re.is_match(basename))
}

fn basename_of(glob: &str) -> &str {
    glob.rsplit('/').next().unwrap_or("")
}

/// Whether every path `glob` can match has a fit-file basename.
pub fn sponsored_fit_glob_decidable(glob: &str) -> bool {
    expand_sponsored_glob_braces(glob).into_iter().all(|alternative| {
        let basename = basename_of(&alternative);
        if basename.is_empty() || basename.contains("**") {
            return false;
        }
        if SPONSORED_FIT_FILE_NAMES.contains(&basename) {
            return true;
        }
        !basename.contains('*') && !basename.contains('?') && is_sponsored_fit_file_name(basename)
    })
}

/// Whether `glob` can match a mobile build file, which facts list but never read.
pub fn sponsored_fit_glob_names_mobile_file(glob: &str) -> bool {
    expand_sponsored_glob_braces(glob)
        .into_iter()
        .any(|alternative| SPONSORED_FIT_MOBILE_NAMES.contains(&basename_of(&alternative)))
}

fn valid_route_glob(glob: Option<&Value>, mobile_names: bool) -> bool {
    let Some(glob) = glob.and_then(Value::as_str) else {
        return false;
    };
    let len = js_len(glob);
    len > 0
        && len <= 200
        && !glob.starts_with('/')
        && !glob.split('/').any(|segment| segment == "..")
        && sponsored_fit_glob_decidable(glob)
        && (mobile_names || !sponsored_fit_glob_names_mobile_file(glob))
}

/// Validates a `fit` block, pushing every problem.
pub fn parse_sponsored_skill_fit(
    errors: &mut Vec<SponsoredSkillParseError>,
    value: Option<&Value>,
    requirements_os: Option<&[String]>,
) {
    const ALL: [&str; 3] = ["darwin", "linux", "win32"];
    let Some(record) = value.and_then(is_record) else {
        push_error(errors, "fit", "format 2 needs a fit object");
        return;
    };
    for key in record.keys() {
        if !["os", "routes", "mustNotExist"].contains(&key.as_str()) {
            push_error(errors, format!("fit.{key}"), "is not a fit field");
        }
    }
    if let Some(os_value) = record.get("os") {
        let valid = match os_value.as_array() {
            Some(items) => {
                let mut names: Vec<&str> = Vec::new();
                let mut ok = !items.is_empty();
                for item in items {
                    match item.as_str() {
                        Some(name) if ALL.contains(&name) => names.push(name),
                        _ => {
                            ok = false;
                        }
                    }
                }
                let unique: HashSet<&str> = names.iter().copied().collect();
                ok && unique.len() == items.len()
            }
            None => false,
        };
        if !valid {
            push_error(
                errors,
                "fit.os",
                "must be a non-empty list of darwin, linux, win32",
            );
        }
    }
    if let Some(requirements_os) = requirements_os {
        let mut want: Vec<String> = match record.get("os").and_then(Value::as_array) {
            Some(items) => items
                .iter()
                .map(|item| item.as_str().unwrap_or("").to_string())
                .collect(),
            None => ALL.iter().map(|name| (*name).to_string()).collect(),
        };
        want.sort();
        let mut got: Vec<String> = requirements_os.to_vec();
        got.sort();
        if want.join(",") != got.join(",") {
            push_error(
                errors,
                "requirements.os",
                format!("must equal fit.os ({})", want.join(", ")),
            );
        }
    }
    let routes = record.get("routes");
    let routes_record = routes.and_then(is_record);
    let route_count = routes_record.map_or(0, |map| map.len());
    if route_count == 0 {
        push_error(
            errors,
            "fit.routes",
            format!(
                "must declare at least one of {}",
                SPONSORED_FIT_ROUTE_ECOSYSTEMS.join(", ")
            ),
        );
    } else if let Some(routes_record) = routes_record {
        let has_mobile = routes_record
            .keys()
            .any(|ecosystem| is_mobile_fit_ecosystem(ecosystem));
        for (ecosystem, route) in routes_record {
            let at = format!("fit.routes.{ecosystem}");
            if !SPONSORED_FIT_ROUTE_ECOSYSTEMS.contains(&ecosystem.as_str()) {
                push_error(
                    errors,
                    &at,
                    format!(
                        "unknown ecosystem; one of {}",
                        SPONSORED_FIT_ROUTE_ECOSYSTEMS.join(", ")
                    ),
                );
                continue;
            }
            let Some(route_record) = is_record(route) else {
                push_error(errors, &at, "must be an object");
                continue;
            };
            if is_mobile_fit_ecosystem(ecosystem) {
                if route_count != 1 {
                    push_error(
                        errors,
                        &at,
                        "a mobile route must be the fit block's only route",
                    );
                }
                for key in route_record.keys() {
                    push_error(
                        errors,
                        format!("{at}.{key}"),
                        "mobile routes accept no fields",
                    );
                }
                continue;
            }
            for key in route_record.keys() {
                if !["frameworks", "anyDependency", "versions"].contains(&key.as_str()) {
                    push_error(errors, format!("{at}.{key}"), "is not a route field");
                }
            }
            if let Some(versions) = route_record.get("versions") {
                let entries = versions.as_object().map(|map| map.iter().collect::<Vec<_>>());
                let node_only = ecosystem == "node" && route_count == 1;
                let valid = node_only
                    && entries.as_ref().is_some_and(|entries| {
                        !entries.is_empty()
                            && entries.len() <= MAX_FIT_ROUTE_DEPENDENCIES
                            && entries.iter().all(|(name, minimum)| {
                                NPM_NAME.is_match(name)
                                    && minimum
                                        .as_str()
                                        .is_some_and(|minimum| MIN_VERSION.is_match(minimum))
                            })
                    });
                if !valid {
                    push_error(
                        errors,
                        format!("{at}.versions"),
                        format!(
                            "node-only fit block: 1-{MAX_FIT_ROUTE_DEPENDENCIES} npm names, each with a minimum major as \">=N\" (1-999)"
                        ),
                    );
                }
            }
            let known = known_frameworks(ecosystem);
            if let Some(frameworks) = route_record.get("frameworks") {
                let valid = frameworks.as_array().is_some_and(|items| {
                    let mut seen: HashSet<&str> = HashSet::new();
                    let all_known = items.iter().all(|item| match item.as_str() {
                        Some(name) if known.contains(&name) => seen.insert(name),
                        _ => false,
                    });
                    all_known && seen.len() == items.len()
                });
                if !valid {
                    push_error(
                        errors,
                        format!("{at}.frameworks"),
                        format!("must be distinct names from {}", known.join(", ")),
                    );
                }
            }
            if let Some(any) = route_record.get("anyDependency") {
                let name_re = if ecosystem == "node" {
                    &NPM_NAME
                } else {
                    &PYPI_NAME
                };
                let valid = any.as_array().is_some_and(|items| {
                    if items.len() > MAX_FIT_ROUTE_DEPENDENCIES {
                        return false;
                    }
                    let mut seen: HashSet<&str> = HashSet::new();
                    let all_valid = items.iter().all(|item| match item.as_str() {
                        Some(name) if name_re.is_match(name) => seen.insert(name),
                        _ => false,
                    });
                    all_valid && seen.len() == items.len()
                });
                if !valid {
                    push_error(
                        errors,
                        format!("{at}.anyDependency"),
                        format!(
                            "must be at most {MAX_FIT_ROUTE_DEPENDENCIES} distinct {} package names",
                            if ecosystem == "node" { "npm" } else { "PyPI" }
                        ),
                    );
                }
            }
        }
        let _ = has_mobile;
    }
    if let Some(must_not_exist) = record.get("mustNotExist") {
        let mobile_names = routes_record.is_some_and(|map| {
            map.keys()
                .any(|ecosystem| is_mobile_fit_ecosystem(ecosystem))
        });
        let valid = must_not_exist.as_array().is_some_and(|items| {
            !items.is_empty()
                && items.len() <= MAX_FIT_MUST_NOT_EXIST
                && items
                    .iter()
                    .all(|glob| valid_route_glob(Some(glob), mobile_names))
        });
        if !valid {
            push_error(
                errors,
                "fit.mustNotExist",
                format!(
                    "must be 1-{MAX_FIT_MUST_NOT_EXIST} repo-relative globs over fit file names ({} …)",
                    SPONSORED_FIT_MARKER_NAMES.join(", ")
                ),
            );
        }
    }
}

/// The fit vocabulary as one line per ecosystem, for an authoring prompt.
pub fn sponsored_fit_vocabulary_text() -> String {
    SPONSORED_FIT_ROUTE_ECOSYSTEMS
        .iter()
        .map(|ecosystem| {
            let known = known_frameworks(ecosystem);
            let frameworks: Vec<String> = known
                .iter()
                .map(|name| {
                    let deps = framework_deps(ecosystem, name).unwrap_or(&[]);
                    if deps.len() == 1 && deps[0] == *name {
                        (*name).to_string()
                    } else {
                        format!("{name} ({})", deps.join(" or "))
                    }
                })
                .collect();
            let manifests = ecosystem_manifests(ecosystem).join(", ");
            if frameworks.is_empty() {
                format!("{ecosystem} (manifests {manifests}; no frameworks yet)")
            } else {
                format!(
                    "{ecosystem} (manifests {manifests}): {}",
                    frameworks.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(_) => true,
    }
}

/// The `requirements` a fit block implies, filled into a draft.
pub fn requirements_for_fit(
    fit: &Value,
    requirements: Option<&Value>,
    node_frameworks: &[String],
) -> Value {
    let mut out: Map<String, Value> = requirements
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let os: Vec<Value> = match fit.get("os").and_then(Value::as_array) {
        Some(items) => items.clone(),
        None => ["darwin", "linux", "win32"]
            .iter()
            .map(|name| Value::String((*name).to_string()))
            .collect(),
    };
    let routes = fit.get("routes").and_then(Value::as_object);
    let has_mobile = routes.is_some_and(|map| {
        map.keys()
            .any(|ecosystem| is_mobile_fit_ecosystem(ecosystem))
    });
    out.insert("os".to_string(), Value::Array(os));
    if has_mobile {
        out.insert("runtimes".to_string(), json!([]));
        out.insert("packageManagers".to_string(), json!([]));
        out.insert("frameworks".to_string(), json!([]));
        return Value::Object(out);
    }
    let mut runtimes: Vec<Value> = requirements
        .and_then(|requirements| requirements.get("runtimes"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    fn has_runtime(runtimes: &[Value], name: &str) -> bool {
        runtimes.iter().any(|runtime| {
            runtime
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|value| value == name)
        })
    }
    let has_node_route = routes.is_some_and(|map| js_truthy(map.get("node")));
    let has_python_route = routes.is_some_and(|map| js_truthy(map.get("python")));
    if has_node_route && !has_runtime(&runtimes, "node") {
        runtimes.push(json!({"name": "node"}));
    }
    if has_python_route && !has_runtime(&runtimes, "python") {
        runtimes.push(json!({"name": "python"}));
    }
    out.insert("runtimes".to_string(), Value::Array(runtimes));
    out.insert(
        "frameworks".to_string(),
        if has_node_route {
            Value::Array(
                node_frameworks
                    .iter()
                    .map(|name| Value::String(name.clone()))
                    .collect(),
            )
        } else {
            json!([])
        },
    );
    Value::Object(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredFitRouteResolution {
    pub ecosystem: String,
    pub dependencies: Option<Vec<String>>,
    pub versions: Option<Map<String, Value>>,
}

/// The routes a fit block declares, in a fixed order.
pub fn sponsored_fit_routes(fit: &Value) -> Vec<SponsoredFitRouteResolution> {
    let routes = fit.get("routes").and_then(Value::as_object);
    let mut out: Vec<SponsoredFitRouteResolution> = Vec::new();
    for ecosystem in SPONSORED_FIT_ROUTE_ECOSYSTEMS {
        let route = routes.and_then(|map| map.get(ecosystem));
        let Some(route) = route.filter(|route| js_truthy(Some(route))) else {
            continue;
        };
        let route_record = route.as_object();
        let mut deps: Vec<String> = Vec::new();
        if let Some(frameworks) = route_record
            .and_then(|record| record.get("frameworks"))
            .and_then(Value::as_array)
        {
            for name in frameworks.iter().filter_map(Value::as_str) {
                for dep in framework_deps(ecosystem, name).unwrap_or(&[]) {
                    if !deps.iter().any(|item| item == dep) {
                        deps.push((*dep).to_string());
                    }
                }
            }
        }
        if let Some(any) = route_record
            .and_then(|record| record.get("anyDependency"))
            .and_then(Value::as_array)
        {
            for name in any.iter().filter_map(Value::as_str) {
                if !deps.iter().any(|item| item == name) {
                    deps.push(name.to_string());
                }
            }
        }
        let versions = route_record
            .and_then(|record| record.get("versions"))
            .and_then(Value::as_object)
            .cloned();
        out.push(SponsoredFitRouteResolution {
            ecosystem: ecosystem.to_string(),
            dependencies: if deps.is_empty() { None } else { Some(deps) },
            versions,
        });
    }
    out
}

fn escape_regex(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ".*+?^${}()|[]\\/".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A PyPI name as a regex: `-`, `_` and `.` interchangeable (PEP 503).
fn pypi_name_regex(name: &str) -> String {
    name.split(['-', '_', '.'])
        .filter(|part| !part.is_empty())
        .map(escape_regex)
        .collect::<Vec<_>>()
        .join("[-_.]")
}

/// Start of the file, whatever the `m` flag says.
const FILE_START: &str = r"(?<![\s\S])";
/// At a line start, in a file that is not a JSON object (so never package.json).
const PYTHON_LINE: &str = r#"^(?<=(?<![\s\S])(?!\s*\{)[\s\S]*)[ \t]*["']?"#;
/// After a Python requirement's name: a version, extra, marker, comment, separator or the end of the line.
const PYTHON_NAME_END: &str = r#"["']?(?=[ \t]*(?:[<>=!~;\[\],#@]|$))"#;

fn route_pattern(route: &SponsoredFitRouteResolution) -> String {
    if route.ecosystem == "node" {
        return match &route.dependencies {
            Some(deps) => {
                let pattern: Vec<String> = deps.iter().map(|dep| escape_regex(dep)).collect();
                format!("\"(?:{})\"\\s*:", pattern.join("|"))
            }
            None => format!("{FILE_START}\\s*\\{{"),
        };
    }
    if is_mobile_fit_ecosystem(&route.ecosystem) {
        panic!("mobile fit routes do not match dependencies");
    }
    match &route.dependencies {
        Some(deps) => {
            let pattern: Vec<String> = deps.iter().map(|dep| pypi_name_regex(dep)).collect();
            format!(
                "{PYTHON_LINE}(?:{}){PYTHON_NAME_END}",
                pattern.join("|")
            )
        }
        None => format!("{FILE_START}(?!\\s*\\{{)"),
    }
}

/// Each declared route's manifest basenames, one brace glob for every depth.
pub fn sponsored_fit_manifest_glob(fit: &Value) -> String {
    let names: Vec<&str> = sponsored_fit_routes(fit)
        .iter()
        .flat_map(|route| ecosystem_manifests(&route.ecosystem).iter().copied())
        .collect();
    format!("**/{{{}}}", names.join(","))
}

fn route_label(ecosystem: &str) -> &'static str {
    match ecosystem {
        "node" => "a package.json",
        "python" => "a Python manifest",
        "android" => "an Android app (AndroidManifest.xml)",
        "flutter" => "a Flutter pubspec.yaml",
        _ => "an Xcode project or Podfile",
    }
}

/// THE fit block as preflight checks.
pub fn compile_sponsored_skill_fit(fit: &Value) -> Vec<Value> {
    let routes = sponsored_fit_routes(fit);
    let path = sponsored_fit_manifest_glob(fit);
    let ecosystems: Vec<&str> = routes
        .iter()
        .map(|route| route_label(&route.ecosystem))
        .collect();
    let mut checks: Vec<Value> = vec![json!({
        "id": SPONSORED_FIT_CHECK_IDS.manifest,
        "label": format!("the project has {}", ecosystems.join(" or ")),
        "kind": "file_exists",
        "path": path,
    })];
    if routes.iter().any(|route| route.dependencies.is_some()) {
        let label = routes
            .iter()
            .map(|route| match &route.dependencies {
                Some(deps) => {
                    let listed = deps
                        .iter()
                        .take(4)
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    if deps.len() > 4 {
                        format!("{listed} …")
                    } else {
                        listed
                    }
                }
                None => format!("any {} project", route.ecosystem),
            })
            .collect::<Vec<_>>()
            .join(" or ");
        let pattern = routes
            .iter()
            .map(route_pattern)
            .collect::<Vec<_>>()
            .join("|");
        checks.push(json!({
            "id": SPONSORED_FIT_CHECK_IDS.route,
            "label": format!("the project uses {label}"),
            "kind": "file_contains",
            "path": path,
            "pattern": pattern,
            "flags": "im",
            "changedOnly": false,
        }));
    }
    let node_versions = fit
        .get("routes")
        .and_then(|routes| routes.get("node"))
        .and_then(|node| node.get("versions"))
        .and_then(Value::as_object);
    if let Some(node_versions) = node_versions
        && !node_versions.is_empty()
    {
        let mut valid: Vec<(&String, &Value)> = Vec::new();
        for (name, minimum) in node_versions {
            let floor = minimum
                .as_str()
                .map(sponsored_fit_floor)
                .unwrap_or(f64::NAN);
            if is_integer_number(floor) && floor > 0.0 {
                valid.push((name, minimum));
            }
        }
        if !valid.is_empty() {
            let label = valid
                .iter()
                .map(|(name, minimum)| {
                    let text = minimum.as_str().unwrap_or("");
                    format!("{name} {} or later", &text[2.min(text.len())..])
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut versions = Map::new();
            for (name, minimum) in &valid {
                versions.insert((*name).clone(), (*minimum).clone());
            }
            let manifests = ecosystem_manifests("node").join(",");
            checks.push(json!({
                "id": SPONSORED_FIT_CHECK_IDS.versions,
                "label": format!("the project uses {label}"),
                "kind": "npm_version_floor",
                "path": format!("**/{{{manifests}}}"),
                "versions": Value::Object(versions),
            }));
        }
    }
    if let Some(must_not_exist) = fit
        .get("mustNotExist")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        let names: Vec<&str> = must_not_exist
            .iter()
            .map(|item| item.as_str().unwrap_or(""))
            .collect();
        let check_path = if names.len() == 1 {
            names[0].to_string()
        } else {
            format!("{{{}}}", names.join(","))
        };
        checks.push(json!({
            "id": SPONSORED_FIT_CHECK_IDS.must_not_exist,
            "label": format!("the project has no {} yet", names.join(" or ")),
            "kind": "file_contains",
            "path": check_path,
            "pattern": "^",
            "absent": true,
            "changedOnly": false,
        }));
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_versions_and_floors() {
        assert_eq!(plain_npm_major("18.3.1"), Some(18));
        assert_eq!(plain_npm_major("^18.2.0"), Some(18));
        assert_eq!(plain_npm_major("~18"), Some(18));
        assert_eq!(plain_npm_major("18.x"), Some(18));
        assert_eq!(plain_npm_major("v19.0.0"), Some(19));
        for bad in [">=18", "^18 || ^19", "*", "latest", "workspace:*", "01.2.3"] {
            assert_eq!(plain_npm_major(bad), None, "{bad}");
        }
        assert_eq!(sponsored_fit_floor(">=19"), 19.0);
        assert!(sponsored_fit_floor("^19").is_nan());
    }

    #[test]
    fn package_json_dependencies_are_parsed_and_minimised() {
        let text = "\u{feff}{\"dependencies\":{\"next\":\"^15.1.0\",\"react\":\"18.2.0\"},\"devDependencies\":{\"react\":\"~17.0.0\",\"@acme/sdk\":\"^2.0.0\"},\"overrides\":{\"next\":\"1.0.0\"},\"peerDependencies\":{\"react\":\"latest\"}}";
        let parsed = parse_package_json_dependencies(text, MAX_DEPENDENCY_NAME_CHARS);
        assert!(parsed.complete);
        assert_eq!(parsed.names, vec!["next", "react", "@acme/sdk"]);
        assert_eq!(parsed.majors.get("next"), Some(&15));
        assert_eq!(parsed.majors.get("react"), Some(&17));
        assert_eq!(parsed.majors.get("@acme/sdk"), Some(&2));
        let bad = parse_package_json_dependencies("[1,2]", MAX_DEPENDENCY_NAME_CHARS);
        assert!(!bad.complete);
        assert!(bad.names.is_empty());
        let max = parse_package_json_dependencies(
            "{\"dependencies\":{\"abcdefgh\":\"1.0.0\"}}",
            4,
        );
        assert!(max.names.is_empty());
    }

    #[test]
    fn braces_expand_and_globs_are_decidable() {
        assert_eq!(
            expand_sponsored_glob_braces("**/{a,b{x,y},c}/z"),
            vec!["**/a/z", "**/bx/z", "**/by/z", "**/c/z"]
        );
        assert_eq!(expand_sponsored_glob_braces("**/{a,b"), vec!["**/{a,b"]);
        assert!(is_sponsored_fit_file_name("requirements-dev.txt"));
        assert!(is_sponsored_fit_file_name(".coderabbit.yaml"));
        assert!(!is_sponsored_fit_file_name("README.md"));
        assert!(sponsored_fit_glob_decidable(
            "{.coderabbit.yaml,package.json}"
        ));
        assert!(!sponsored_fit_glob_decidable("**/*.{ts,js}"));
        assert!(!sponsored_fit_glob_decidable("**/{a,b"));
        assert!(sponsored_fit_glob_names_mobile_file("{pubspec.yaml,x}"));
        assert!(!sponsored_fit_glob_names_mobile_file("package.json"));
    }

    #[test]
    fn fit_validation_reports_each_problem() {
        let mut errors = Vec::new();
        parse_sponsored_skill_fit(&mut errors, None, None);
        assert_eq!(errors[0].path, "fit");
        let fit = json!({
            "os": ["linux", "linux"],
            "routes": {
                "node": {
                    "frameworks": ["next", "next"],
                    "anyDependency": ["Bad Name"],
                    "versions": {"next": "15", "react": ">=19"},
                    "extra": true
                },
                "android": {"x": 1}
            },
            "mustNotExist": ["package.json", "src/readme.md"],
            "other": 1
        });
        let mut errors = Vec::new();
        parse_sponsored_skill_fit(&mut errors, Some(&fit), Some(&["darwin".to_string()]));
        let paths: Vec<&str> = errors.iter().map(|error| error.path.as_str()).collect();
        assert!(paths.contains(&"fit.other"));
        assert!(paths.contains(&"fit.os"));
        assert!(paths.contains(&"requirements.os"));
        assert!(paths.contains(&"fit.routes.node.extra"));
        assert!(paths.contains(&"fit.routes.node.frameworks"));
        assert!(paths.contains(&"fit.routes.node.anyDependency"));
        assert!(paths.contains(&"fit.routes.node.versions"));
        assert!(paths.contains(&"fit.routes.android"));
        assert!(paths.contains(&"fit.mustNotExist"));

        let good_fit = json!({
            "os": ["linux"],
            "routes": {"node": {"frameworks": ["next"], "anyDependency": ["openai"], "versions": {"next": ">=15", "react": ">=19"}}},
            "mustNotExist": [".coderabbit.yaml"]
        });
        let mut errors = Vec::new();
        parse_sponsored_skill_fit(&mut errors, Some(&good_fit), Some(&["linux".to_string()]));
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn vocabulary_text_lists_routes_and_frameworks() {
        let text = sponsored_fit_vocabulary_text();
        assert!(text.starts_with("node (manifests package.json): next (next), express (express)"));
        assert!(text.contains("android (manifests AndroidManifest.xml; no frameworks yet)"));
        assert!(text.contains("vite-react (@vitejs/plugin-react or @vitejs/plugin-react-swc)"));
    }

    #[test]
    fn requirements_fill_os_runtimes_and_frameworks() {
        let fit = json!({"routes": {"node": {}, "python": {}}});
        let requirements = json!({"runtimes": [{"name": "node"}], "packageManagers": ["npm"]});
        let out = requirements_for_fit(
            &fit,
            Some(&requirements),
            &["nextjs".to_string(), "react-vite".to_string()],
        );
        assert_eq!(out["os"], json!(["darwin", "linux", "win32"]));
        assert_eq!(out["runtimes"], json!([{"name": "node"}, {"name": "python"}]));
        assert_eq!(
            out["frameworks"],
            json!(["nextjs", "react-vite"])
        );
        assert_eq!(out["packageManagers"], json!(["npm"]));
        let mobile = json!({"routes": {"android": {}}, "os": ["linux"]});
        let out = requirements_for_fit(
            &mobile,
            Some(&requirements),
            &["nextjs".to_string()],
        );
        assert_eq!(out["os"], json!(["linux"]));
        assert_eq!(out["runtimes"], json!([]));
        assert_eq!(out["frameworks"], json!([]));
        assert_eq!(out["packageManagers"], json!([]));
        let no_node = json!({"routes": {"python": {}}});
        let out = requirements_for_fit(&no_node, None, &["nextjs".to_string()]);
        assert_eq!(out["runtimes"], json!([{"name": "python"}]));
        assert_eq!(out["frameworks"], json!([]));
    }

    #[test]
    fn routes_and_manifest_globs_resolve_in_order() {
        let fit = json!({
            "routes": {
                "python": {"frameworks": ["fastapi"], "anyDependency": ["openai"]},
                "node": {"frameworks": ["remix", "next"], "versions": {"next": ">=15"}}
            }
        });
        let routes = sponsored_fit_routes(&fit);
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0].ecosystem, "node");
        assert_eq!(
            routes[0].dependencies,
            Some(vec![
                "@remix-run/react".to_string(),
                "@remix-run/node".to_string(),
                "@remix-run/dev".to_string(),
                "next".to_string()
            ])
        );
        assert_eq!(
            routes[0].versions.as_ref().and_then(|map| map.get("next")),
            Some(&json!(">=15"))
        );
        assert_eq!(routes[1].ecosystem, "python");
        assert_eq!(
            routes[1].dependencies,
            Some(vec!["fastapi".to_string(), "openai".to_string()])
        );
        assert_eq!(
            sponsored_fit_manifest_glob(&fit),
            "**/{package.json,pyproject.toml,requirements*.txt,setup.py,setup.cfg,Pipfile}"
        );
    }

    #[test]
    fn compiles_manifest_route_versions_and_markers() {
        let fit = json!({
            "routes": {"node": {"frameworks": ["next"], "versions": {"next": ">=15", "react": ">=19"}}},
            "mustNotExist": [".coderabbit.yaml"]
        });
        let checks = compile_sponsored_skill_fit(&fit);
        assert_eq!(checks.len(), 4);
        assert_eq!(checks[0]["id"], "fit-manifest");
        assert_eq!(checks[0]["label"], "the project has a package.json");
        assert_eq!(checks[0]["kind"], "file_exists");
        assert_eq!(checks[1]["id"], "fit-route");
        assert_eq!(checks[1]["label"], "the project uses next");
        assert_eq!(checks[1]["kind"], "file_contains");
        assert_eq!(checks[1]["pattern"], "\"(?:next)\"\\s*:");
        assert_eq!(checks[1]["flags"], "im");
        assert_eq!(checks[1]["changedOnly"], false);
        assert_eq!(checks[2]["id"], "fit-versions");
        assert_eq!(checks[2]["label"], "the project uses next 15 or later, react 19 or later");
        assert_eq!(checks[2]["kind"], "npm_version_floor");
        assert_eq!(checks[2]["versions"], json!({"next": ">=15", "react": ">=19"}));
        assert_eq!(checks[3]["id"], "fit-must-not-exist");
        assert_eq!(checks[3]["label"], "the project has no .coderabbit.yaml yet");
        assert_eq!(checks[3]["path"], ".coderabbit.yaml");
        assert_eq!(checks[3]["pattern"], "^");
        assert_eq!(checks[3]["absent"], true);

        let python = json!({"routes": {"python": {"frameworks": ["fastapi"]}}});
        let checks = compile_sponsored_skill_fit(&python);
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0]["label"], "the project has a Python manifest");
        assert!(checks[1]["pattern"]
            .as_str()
            .is_some_and(|pattern| pattern.contains("(?:(fastapi))")));
        let empty_route = json!({"routes": {"node": {}}});
        let checks = compile_sponsored_skill_fit(&empty_route);
        assert_eq!(checks.len(), 1);
        let markers = json!({"routes": {"node": {}}, "mustNotExist": [".coderabbit.yaml", ".coderabbit.yml"]});
        let checks = compile_sponsored_skill_fit(&markers);
        assert_eq!(checks[1]["path"], "{.coderabbit.yaml,.coderabbit.yml}");
        assert_eq!(checks[1]["label"], "the project has no .coderabbit.yaml or .coderabbit.yml yet");
    }
}
