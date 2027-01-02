//! The browser workspace's side of the agentic offer route: the `web` client.
//! Ported from `common/src/ads/web-agentic-offer.ts`.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::sponsored_capability::{
    CloudWorktreeCapability, SponsoredCapability, SponsoredCapabilityExecution,
};
use crate::sponsored_environment_warning::SponsoredRuntime;
use crate::sponsored_execution_surface::SPONSORED_CLOUD_EXECUTION_SURFACE;
use crate::sponsored_proposal_target::SponsoredLocalTarget;
use crate::sponsored_skill_fit::{
    MAX_REPO_FACT_MANIFESTS, SPONSORED_FIT_READ_NAMES, SponsoredRepoFacts, sponsored_repo_facts,
};
use crate::sponsored_skill_fit_format::SPONSORED_FIT_FILE_NAMES;

pub const WEB_AGENTIC_PRODUCT_UA_PREFIX: &str = "Freebuff-Cloud/";

static UUID_V5_LIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .expect("uuid pattern valid")
});

const SECTION: &str = "@@freebuff-capability:";
const MAX_FILES: usize = 20_000;
const MAX_MANIFEST_BYTES: usize = 200_000;
const GIT_STEP_TIMEOUT_S: usize = 3;
/// Each fit file is printed up to this many bytes.
const MAX_FIT_FILE_BYTES: usize = 64_000;
/// More fit paths than this marks the listing incomplete.
const MAX_FIT_PATHS: usize = 2_000;
/// Room for every section at its cap.
pub const WEB_CAPABILITY_OUTPUT_LIMIT: usize = 4_000_000;

fn fit_basename_pattern(names: &[&str]) -> String {
    let alternatives: Vec<String> = names
        .iter()
        .map(|name| name.replace('.', "\\.").replace('*', "[^/]*"))
        .collect();
    format!("(^|/)({})$", alternatives.join("|"))
}

static FIT_NAME_PATTERN: LazyLock<String> =
    LazyLock::new(|| fit_basename_pattern(&SPONSORED_FIT_READ_NAMES));
static FIT_FILE_PATTERN: LazyLock<String> =
    LazyLock::new(|| fit_basename_pattern(&SPONSORED_FIT_FILE_NAMES));

/// The one read-only command the worker runs in the chat's worktree.
pub fn web_capability_command() -> String {
    let name_pattern = &*FIT_NAME_PATTERN;
    let file_pattern = &*FIT_FILE_PATTERN;
    let lines = [
        format!(
            "T=; command -v timeout >/dev/null 2>&1 && T='timeout -k 1 {GIT_STEP_TIMEOUT_S}'"
        ),
        format!("printf '%s\\n' '{SECTION}inside'"),
        "$T git rev-parse --is-inside-work-tree 2>/dev/null".to_string(),
        format!("printf '%s\\n' '{SECTION}head'"),
        "$T git rev-parse --verify --quiet 'HEAD^{commit}' 2>/dev/null".to_string(),
        format!("printf '%s\\n' '{SECTION}runtimes'"),
        "for c in node npx bun python3 python; do command -v \"$c\" >/dev/null 2>&1 && printf \"%s\\n\" \"$c\"; done".to_string(),
        format!("printf '%s\\n' '{SECTION}manifest'"),
        format!("head -c {MAX_MANIFEST_BYTES} package.json 2>/dev/null"),
        format!("printf '\\n%s\\n' '{SECTION}fitpaths'"),
        format!(
            "$T git ls-files -co --exclude-standard 2>/dev/null | grep -E '{name_pattern}' | grep -vE '(^|/)node_modules/' | head -n {MAX_FIT_PATHS}"
        ),
        format!("printf '\\n%s\\n' '{SECTION}fitpathsdone'"),
        format!(
            "$T git ls-files -co --exclude-standard 2>/dev/null | grep -E '{file_pattern}' | grep -vE '(^|/)node_modules/' | awk -F/ '{{ print NF \"\\t\" $0 }}' | sort -n -k1,1 | cut -f2- | head -n {MAX_REPO_FACT_MANIFESTS} | while IFS= read -r f; do printf '\\n%s%s\\n' '{SECTION}fit:' \"$f\"; head -c {MAX_FIT_FILE_BYTES} \"$f\" 2>/dev/null; done"
        ),
        format!("printf '\\n%s\\n' '{SECTION}files'"),
        format!("$T git ls-files 2>/dev/null | head -n {MAX_FILES}"),
        "true".to_string(),
    ];
    lines.join("; ")
}

pub static WEB_CAPABILITY_COMMAND: LazyLock<String> = LazyLock::new(web_capability_command);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebWorktreeFacts {
    pub inside_work_tree: bool,
    pub head: Option<String>,
    pub files: Vec<String>,
    pub runtimes: Vec<SponsoredRuntime>,
    /// `package.json`'s text, or None when the worktree has none.
    pub manifest: Option<String>,
    /// The fit files the command printed, by repo-relative path (capped text).
    pub fit_files: HashMap<String, String>,
    /// Every fit-file path, tracked or untracked and not ignored, as the run's
    /// preflight lists files; None when the listing did not finish.
    pub fit_paths: Option<Vec<String>>,
}

fn section_insert(
    sections: &mut Vec<(String, Vec<String>)>,
    name: String,
    lines: Vec<String>,
) {
    if let Some(entry) = sections.iter_mut().find(|(key, _)| *key == name) {
        entry.1 = lines;
    } else {
        sections.push((name, lines));
    }
}

fn section_lines<'a>(
    sections: &'a [(String, Vec<String>)],
    name: &str,
) -> Vec<&'a str> {
    sections
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, lines)| {
            lines
                .iter()
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Parse {@link WEB_CAPABILITY_COMMAND}'s output.
pub fn parse_web_worktree_facts(output: &str) -> WebWorktreeFacts {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<String> = None;
    for line in output.split('\n') {
        if let Some(rest) = line.strip_prefix(SECTION) {
            let name = rest.trim().to_string();
            section_insert(&mut sections, name.clone(), Vec::new());
            current = Some(name);
        } else if let Some(name) = &current
            && let Some(entry) = sections.iter_mut().find(|(key, _)| key == name)
        {
            entry.1.push(line.to_string());
        }
    }
    let mut runtimes: Vec<SponsoredRuntime> = Vec::new();
    for name in section_lines(&sections, "runtimes") {
        let runtime = match name {
            "node" => Some(SponsoredRuntime::Node),
            "npx" => Some(SponsoredRuntime::Npx),
            "bun" => Some(SponsoredRuntime::Bun),
            "python3" | "python" => Some(SponsoredRuntime::Python),
            _ => None,
        };
        if let Some(runtime) = runtime
            && !runtimes.contains(&runtime)
        {
            runtimes.push(runtime);
        }
    }
    let manifest_text = sections
        .iter()
        .find(|(key, _)| key == "manifest")
        .map(|(_, lines)| lines.join("\n"))
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    let mut fit_files: HashMap<String, String> = HashMap::new();
    for (name, body) in &sections {
        if let Some(path) = name.strip_prefix("fit:")
            && !path.is_empty()
        {
            fit_files.insert(path.to_string(), body.join("\n"));
        }
    }
    let fit_path_lines: Vec<String> = section_lines(&sections, "fitpaths")
        .into_iter()
        .map(str::to_string)
        .collect();
    let fit_paths = if sections.iter().any(|(key, _)| key == "fitpathsdone")
        && fit_path_lines.len() < MAX_FIT_PATHS
    {
        Some(fit_path_lines)
    } else {
        None
    };
    WebWorktreeFacts {
        inside_work_tree: section_lines(&sections, "inside").first().copied() == Some("true"),
        head: section_lines(&sections, "head")
            .first()
            .map(|head| (*head).to_string()),
        files: section_lines(&sections, "files")
            .into_iter()
            .map(str::to_string)
            .collect(),
        runtimes,
        manifest: (!manifest_text.is_empty()).then_some(manifest_text),
        fit_files,
        fit_paths,
    }
}

/// The worktree's fit facts for the offer route's `repoFacts`.
pub fn web_worktree_repo_facts(facts: &WebWorktreeFacts) -> Option<SponsoredRepoFacts> {
    if !facts.inside_work_tree {
        return None;
    }
    let paths = facts.fit_paths.clone().unwrap_or_else(|| facts.files.clone());
    let complete = facts.fit_paths.is_some();
    let fit_files = &facts.fit_files;
    let read = |path: &str| fit_files.get(path).cloned();
    Some(sponsored_repo_facts(&paths, complete, &read))
}

static DATABASE_BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(^|/)(?:supabase/migrations|prisma(?:/migrations|/schema\.prisma)|migrations)(?:/|$)|(^|/)drizzle\.config\.[^/]+$",
    )
    .expect("database boundary pattern valid")
});

fn has(packages: &serde_json::Map<String, Value>, name: &str) -> bool {
    packages.contains_key(name)
}

fn package_manager(package_manager: Option<&str>, files: &BTreeSet<String>) -> &'static str {
    let declared = package_manager
        .and_then(|value| value.split('@').next())
        .unwrap_or("");
    match declared {
        "bun" => return "bun",
        "npm" => return "npm",
        "pnpm" => return "pnpm",
        "yarn" => return "yarn",
        _ => {}
    }
    if files.contains("bun.lock") || files.contains("bun.lockb") {
        return "bun";
    }
    if files.contains("pnpm-lock.yaml") {
        return "pnpm";
    }
    if files.contains("yarn.lock") {
        return "yarn";
    }
    if files.contains("package-lock.json") || files.contains("npm-shrinkwrap.json") {
        "npm"
    } else {
        "unknown"
    }
}

fn framework(
    packages: &serde_json::Map<String, Value>,
    manifest: bool,
    files: &BTreeSet<String>,
) -> &'static str {
    if has(packages, "next") {
        return "nextjs";
    }
    let known_unsupported = ["vue", "svelte", "@angular/core", "solid-js"]
        .iter()
        .any(|name| has(packages, name));
    let react = has(packages, "react") || has(packages, "@vitejs/plugin-react");
    let vite_file = files.iter().any(|file| {
        Regex::new(r"^vite\.config\.[cm]?[jt]sx?$")
            .map(|re| re.is_match(file))
            .unwrap_or(false)
    });
    if !known_unsupported && react && (has(packages, "vite") || vite_file) {
        return "react-vite";
    }
    if known_unsupported {
        return "unsupported";
    }
    let node_server = ["express", "fastify", "koa", "hono"]
        .iter()
        .any(|name| has(packages, name))
        || ["server.ts", "server.js", "index.ts", "index.js"]
            .iter()
            .any(|file| files.contains(*file));
    if node_server {
        return "nodejs";
    }
    if manifest { "unsupported" } else { "unknown" }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebLocalCapability {
    pub schema_version: u8,
    pub repo_full_name: String,
    pub framework: String,
    pub package_manager: String,
    pub has_supabase_boundary: bool,
    pub has_committed_database_boundary: bool,
    pub has_git_repository: bool,
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebCapability {
    pub cloud_capability: Option<CloudWorktreeCapability>,
    pub local_capability: Option<WebLocalCapability>,
    pub capability_inspection: Value,
}

/// The offer's workspace key for a browser-workspace PROJECT.
pub fn cloud_project_workspace_id(project_id: &str) -> String {
    if UUID_V5_LIKE.is_match(project_id) {
        return project_id.to_lowercase();
    }
    let digest = Sha256::digest(format!("freebuff-cloud-project:{project_id}").as_bytes());
    let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 has 16 bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// The capability of one chat's worktree, keyed to its project.
pub fn web_worktree_capability(
    facts: &WebWorktreeFacts,
    workspace_id: &str,
) -> WebCapability {
    let unavailable = |reason: &'static str| WebCapability {
        cloud_capability: None,
        local_capability: None,
        capability_inspection: serde_json::json!({
            "status": "unavailable",
            "reason": reason
        }),
    };
    if !facts.inside_work_tree {
        return unavailable("no_git_repository");
    }
    let Some(head) = facts.head.as_deref().filter(|head| !head.is_empty()) else {
        return unavailable("no_committed_head");
    };
    let _ = head;
    let file_set: BTreeSet<String> = facts.files.iter().cloned().collect();
    let mut dependencies = serde_json::Map::new();
    let mut package_manager_declared: Option<String> = None;
    if let Some(manifest) = &facts.manifest {
        let parsed: Value = match serde_json::from_str(manifest) {
            Ok(value) => value,
            Err(_) => return unavailable("unreadable_package_manifest"),
        };
        let Some(object) = parsed.as_object() else {
            return unavailable("unreadable_package_manifest");
        };
        if let Some(declared) = object.get("packageManager").and_then(Value::as_str) {
            package_manager_declared = Some(declared.to_string());
        }
        let mut packages = serde_json::Map::new();
        if let Some(deps) = object.get("dependencies").and_then(Value::as_object) {
            for (key, value) in deps {
                packages.insert(key.clone(), value.clone());
            }
        }
        if let Some(deps) = object.get("devDependencies").and_then(Value::as_object) {
            for (key, value) in deps {
                packages.insert(key.clone(), value.clone());
            }
        }
        dependencies = packages;
    }
    let has_supabase_boundary = dependencies
        .keys()
        .any(|name| name == "supabase" || name.starts_with("@supabase/"))
        || file_set.iter().any(|file| file.starts_with("supabase/"));
    let has_committed_database_boundary = file_set
        .iter()
        .any(|file| DATABASE_BOUNDARY.is_match(file));
    let framework_value = framework(
        &dependencies,
        facts.manifest.is_some(),
        &file_set,
    );
    let package_manager_value =
        package_manager(package_manager_declared.as_deref(), &file_set);
    let cloud_capability = CloudWorktreeCapability {
        schema_version: 2,
        target: SponsoredLocalTarget::Workspace {
            workspace_id: workspace_id.to_string(),
        },
        framework: framework_value.to_string(),
        package_manager: package_manager_value.to_string(),
        has_supabase_boundary,
        has_committed_database_boundary,
        has_committed_auth_boundary: None,
        has_committed_storage_boundary: None,
        has_git_repository: true,
        has_committed_head: true,
        available_runtimes: Some(
            facts
                .runtimes
                .iter()
                .map(|runtime| runtime.as_str().to_string())
                .collect(),
        ),
    };
    let local_framework = match framework_value {
        "nextjs" => "nextjs",
        "unknown" => "unknown",
        _ => "unsupported",
    };
    let local_capability = WebLocalCapability {
        schema_version: 1,
        repo_full_name: String::new(),
        framework: local_framework.to_string(),
        package_manager: package_manager_value.to_string(),
        has_supabase_boundary,
        has_committed_database_boundary,
        has_git_repository: true,
        workspace_id: workspace_id.to_string(),
    };
    WebCapability {
        cloud_capability: Some(cloud_capability),
        local_capability: Some(local_capability),
        capability_inspection: serde_json::json!({ "status": "available" }),
    }
}

/// The capability the offer route reads for a `web` request: the worktree
/// facts with the server-assigned `cloud_linux` execution.
pub fn cloud_sponsored_capability(facts: CloudWorktreeCapability) -> SponsoredCapability {
    SponsoredCapability {
        schema_version: facts.schema_version,
        target: facts.target,
        framework: facts.framework,
        package_manager: facts.package_manager,
        has_supabase_boundary: facts.has_supabase_boundary,
        has_committed_database_boundary: facts.has_committed_database_boundary,
        has_committed_auth_boundary: facts.has_committed_auth_boundary,
        has_committed_storage_boundary: facts.has_committed_storage_boundary,
        has_git_repository: facts.has_git_repository,
        has_committed_head: facts.has_committed_head,
        available_runtimes: facts.available_runtimes,
        execution: SponsoredCapabilityExecution {
            surface: SPONSORED_CLOUD_EXECUTION_SURFACE.to_string(),
            status: "available".to_string(),
            reason: None,
            outbound_network: Some(true),
            native_desktop_tools: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_fit_paths() {
        let output = [
            "@@freebuff-capability:inside\ntrue",
            "@@freebuff-capability:head\nabc123",
            "@@freebuff-capability:runtimes\nnode\npython3\npython",
            "@@freebuff-capability:manifest\n{\"packageManager\":\"pnpm\"}",
            "@@freebuff-capability:fitpaths\npackage.json",
            "@@freebuff-capability:fit:package.json\n{\"dependencies\":{}}",
            "@@freebuff-capability:fitpathsdone\n",
            "@@freebuff-capability:files\npackage.json\nsrc/index.ts",
        ]
        .join("\n");
        let facts = parse_web_worktree_facts(&output);
        assert!(facts.inside_work_tree);
        assert_eq!(facts.head.as_deref(), Some("abc123"));
        assert_eq!(
            facts.runtimes,
            vec![SponsoredRuntime::Node, SponsoredRuntime::Python]
        );
        assert_eq!(facts.files.len(), 2);
        assert_eq!(facts.fit_paths, Some(vec!["package.json".to_string()]));
        assert_eq!(
            facts.fit_files.get("package.json").map(String::as_str),
            Some("{\"dependencies\":{}}")
        );
    }

    #[test]
    fn workspace_ids_are_stable_and_uuid_shaped() {
        let existing = "00000000-0000-4000-8000-00000000000A";
        assert_eq!(cloud_project_workspace_id(existing), existing.to_lowercase());
        let generated = cloud_project_workspace_id("my project");
        assert!(UUID_V5_LIKE.is_match(&generated));
        assert_eq!(generated, cloud_project_workspace_id("my project"));
        assert_ne!(generated, cloud_project_workspace_id("other project"));
    }

    #[test]
    fn capability_detects_framework_and_boundary() {
        let facts = WebWorktreeFacts {
            inside_work_tree: true,
            head: Some("abc".to_string()),
            files: vec![
                "package.json".to_string(),
                "vite.config.ts".to_string(),
                "supabase/migrations/001.sql".to_string(),
            ],
            runtimes: vec![SponsoredRuntime::Node],
            manifest: Some(
                "{\"dependencies\":{\"react\":\"1\",\"vite\":\"1\"}}".to_string(),
            ),
            fit_files: HashMap::new(),
            fit_paths: Some(vec!["package.json".to_string()]),
        };
        let capability = web_worktree_capability(&facts, "00000000-0000-4000-8000-000000000001");
        assert_eq!(capability.capability_inspection["status"], "available");
        let cloud = capability.cloud_capability.expect("cloud");
        assert_eq!(cloud.framework, "react-vite");
        assert_eq!(cloud.package_manager, "unknown");
        assert!(cloud.has_committed_database_boundary);
        let local = capability.local_capability.expect("local");
        assert_eq!(local.repo_full_name, "");
        assert_eq!(local.framework, "unsupported");
        let sponsored = cloud_sponsored_capability(cloud);
        assert_eq!(sponsored.execution.surface, "cloud_linux");
        assert_eq!(sponsored.execution.outbound_network, Some(true));

        let mut no_manifest = facts.clone();
        no_manifest.manifest = None;
        no_manifest.inside_work_tree = false;
        let unavailable = web_worktree_capability(&no_manifest, "id");
        assert_eq!(unavailable.capability_inspection["reason"], "no_git_repository");
        assert!(unavailable.cloud_capability.is_none());
    }
}
