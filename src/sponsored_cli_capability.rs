//! Read-only CLI capability inspection for sponsored offers.
//! Ported from `cli/src/utils/sponsored-cli-capability.ts`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::sponsored_containment::sponsored_containment_for;
use crate::sponsored_git::GitResult;
use crate::sponsored_git_probe_cache::{
    GitProbes, TrackedFilesCache, shared_tracked_files_cache, sponsored_git_probes,
};
use crate::sponsored_local_execution::{
    SponsoredLocalContainment, sponsored_local_containment_matches_grant, sponsored_local_grant,
    SponsoredFloorGrantFacts,
};
use crate::sponsored_proposal_target::{SponsoredLocalTarget, repo_full_name_from_remote};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityInspection {
    Available,
    Unavailable { reason: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredCliCapabilityResult {
    pub sponsored_capability: Option<Value>,
    pub capability_inspection: CapabilityInspection,
}

fn unavailable(reason: &'static str) -> SponsoredCliCapabilityResult {
    SponsoredCliCapabilityResult {
        sponsored_capability: None,
        capability_inspection: CapabilityInspection::Unavailable { reason },
    }
}

#[derive(Debug, Default, Deserialize)]
struct PackageJson {
    #[serde(rename = "packageManager")]
    package_manager: Option<String>,
    #[serde(default)]
    dependencies: Map<String, Value>,
    #[serde(default, rename = "devDependencies")]
    dev_dependencies: Map<String, Value>,
}

fn package_manager(pkg: &PackageJson, files: &BTreeSet<String>) -> &'static str {
    let declared = pkg
        .package_manager
        .as_deref()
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

fn framework(packages: &Map<String, Value>, manifest: bool, files: &BTreeSet<String>) -> &'static str {
    if packages.contains_key("next") {
        return "nextjs";
    }
    let known_unsupported = ["vue", "svelte", "@angular/core", "solid-js"]
        .iter()
        .any(|name| packages.contains_key(*name));
    let react = packages.contains_key("react") || packages.contains_key("@vitejs/plugin-react");
    let vite = packages.contains_key("vite")
        || files.iter().any(|file| {
            Regex::new(r"^vite\.config\.[cm]?[jt]sx?$")
                .map(|re| re.is_match(file))
                .unwrap_or(false)
        });
    if !known_unsupported && react && vite {
        return "react-vite";
    }
    if known_unsupported {
        return "unsupported";
    }
    let node_server = ["express", "fastify", "koa", "hono"]
        .iter()
        .any(|name| packages.contains_key(*name))
        || ["server.ts", "server.js", "index.ts", "index.js"]
            .iter()
            .any(|file| files.contains(*file));
    if node_server {
        return "nodejs";
    }
    if manifest { "unsupported" } else { "unknown" }
}

fn workspace_id(root: &Path) -> Option<String> {
    let raw = fs::read_to_string(root.join(".freebuff").join("project-id")).ok()?;
    let value = raw.trim().to_lowercase();
    let pattern = Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$").ok()?;
    pattern.is_match(&value).then_some(value)
}

fn linux_release() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|text| text.trim().to_lowercase())
        .unwrap_or_default()
}

fn execution_for(
    platform: &str,
    containment: &SponsoredLocalContainment,
) -> Result<Value, &'static str> {
    if platform == "win32" {
        return Err("windows_no_containment");
    }
    if platform != "darwin" && platform != "linux" {
        return Err("unsupported_platform");
    }
    if containment.is_floor() {
        return Err("containment_probe_failed");
    }
    if !containment.is_available() {
        return Err(match containment.reason() {
            Some("bubblewrap-missing") => "bubblewrap_missing",
            Some("containment-probe-failed") => "containment_probe_failed",
            _ => "unsupported_platform",
        });
    }
    let surface = if platform == "darwin" {
        "cli_macos"
    } else if linux_release().contains("microsoft") {
        "cli_wsl"
    } else {
        "cli_linux"
    };
    let mut out = Map::new();
    out.insert("surface".into(), json!(surface));
    out.insert("status".into(), json!("available"));
    if platform == "linux" {
        out.insert("outboundNetwork".into(), json!(true));
    }
    Ok(Value::Object(out))
}

fn run_git_args(args: &[&str]) -> GitResult {
    let mut command = std::process::Command::new("git");
    command.args(args);
    match command.output() {
        Ok(output) => GitResult {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        },
        Err(error) => GitResult {
            exit_code: -1,
            stdout: String::new(),
            stderr: format!("git could not be run: {error}"),
        },
    }
}

pub fn sponsored_cli_capability(
    root: &Path,
    platform: &str,
    containment: &SponsoredLocalContainment,
) -> SponsoredCliCapabilityResult {
    sponsored_cli_capability_with_cache(root, platform, containment, None)
}

fn sponsored_cli_capability_with_cache(
    root: &Path,
    platform: &str,
    containment: &SponsoredLocalContainment,
    cache: Option<&mut TrackedFilesCache>,
) -> SponsoredCliCapabilityResult {
    let runtime = match execution_for(platform, containment) {
        Ok(runtime) => runtime,
        Err(reason) => return unavailable(reason),
    };
    let GitProbes {
        inside,
        remote,
        tracked,
        head,
    } = sponsored_git_probes(root, &run_git_args, cache);
    if inside.exit_code != 0 || inside.stdout.trim() != "true" {
        return unavailable("no_git_repository");
    }
    if tracked.exit_code != 0 {
        return unavailable("inspection_failed");
    }
    if head.exit_code != 0 || head.stdout.trim().is_empty() {
        return unavailable("no_committed_head");
    }
    let repo_full_name = if remote.exit_code == 0 {
        repo_full_name_from_remote(Some(remote.stdout.trim()))
    } else {
        None
    };
    let local_id = if repo_full_name.is_none() {
        workspace_id(root)
    } else {
        None
    };
    if repo_full_name.is_none() && local_id.is_none() {
        return unavailable("missing_workspace_identity");
    }
    let files: BTreeSet<String> = tracked
        .stdout
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    let manifest_path = root.join("package.json");
    let manifest = manifest_path.exists();
    let pkg = if manifest {
        match fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|text| serde_json::from_str::<PackageJson>(&text).ok())
        {
            Some(pkg) => pkg,
            None => return unavailable("unreadable_package_manifest"),
        }
    } else {
        PackageJson::default()
    };
    let mut packages = pkg.dependencies.clone();
    for (key, value) in &pkg.dev_dependencies {
        packages.entry(key.clone()).or_insert_with(|| value.clone());
    }
    let database_boundary = Regex::new(
        r"(?i)(^|/)(?:supabase/migrations|prisma(?:/migrations|/schema\.prisma)|migrations)(?:/|$)|(^|/)drizzle\.config\.[^/]+$",
    )
    .ok();
    let has_supabase_boundary = packages
        .keys()
        .any(|name| name == "supabase" || name.starts_with("@supabase/"))
        || files.iter().any(|file| file.starts_with("supabase/"));
    let has_committed_database_boundary = database_boundary
        .as_ref()
        .is_some_and(|re| files.iter().any(|file| re.is_match(file)));
    let target = match (repo_full_name, local_id) {
        (Some(repo_full_name), _) => json!({"kind": "repo", "repoFullName": repo_full_name}),
        (None, Some(workspace_id)) => json!({"kind": "workspace", "workspaceId": workspace_id}),
        (None, None) => return unavailable("missing_workspace_identity"),
    };
    let capability = json!({
        "schemaVersion": 2,
        "target": target,
        "framework": framework(&packages, manifest, &files),
        "packageManager": package_manager(&pkg, &files),
        "hasSupabaseBoundary": has_supabase_boundary,
        "hasCommittedDatabaseBoundary": has_committed_database_boundary,
        "hasGitRepository": true,
        "hasCommittedHead": true,
        "execution": runtime,
    });
    SponsoredCliCapabilityResult {
        sponsored_capability: Some(capability),
        capability_inspection: CapabilityInspection::Available,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredCliAvailability {
    pub availability: String,
    pub can_run: bool,
    pub unavailable_copy: Option<String>,
}

pub fn sponsored_cli_availability_with(containment: &SponsoredLocalContainment) -> SponsoredCliAvailability {
    let availability = crate::sponsored_local_execution::sponsored_local_availability(containment, false);
    let reason = crate::sponsored_local_execution::sponsored_local_unavailable_reason(&availability);
    let unavailable_copy = reason.and_then(|reason| {
        crate::sponsored_local_execution::SPONSORED_LOCAL_UNAVAILABLE_COPY
            .iter()
            .find(|(name, _)| *name == reason)
            .map(|(_, copy)| (*copy).to_string())
    });
    SponsoredCliAvailability {
        can_run: availability == "available",
        availability,
        unavailable_copy,
    }
}

pub fn cached_sponsored_cli_capability(root: &Path) -> SponsoredCliCapabilityResult {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let path = std::env::var("PATH").unwrap_or_default();
    let containment = sponsored_containment_for(
        platform,
        &crate::sponsored_containment::ContainmentProbeDeps {
            search_path: &path,
            arch: None,
        },
    );
    let mut cache = shared_tracked_files_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    sponsored_cli_capability_with_cache(root, platform, &containment, Some(&mut cache))
}

pub fn local_target_json(target: &SponsoredLocalTarget) -> Value {
    match target {
        SponsoredLocalTarget::Repo { repo_full_name } => {
            json!({"kind": "repo", "repoFullName": repo_full_name})
        }
        SponsoredLocalTarget::Workspace { workspace_id } => {
            json!({"kind": "workspace", "workspaceId": workspace_id})
        }
    }
}

#[allow(dead_code)]
fn check_grant_matches(containment: &SponsoredLocalContainment) -> bool {
    let facts = SponsoredFloorGrantFacts {
        execution_surface: Some("desktop_windows"),
        containment: Some("floor"),
    };
    let _ = sponsored_local_grant(containment, Some(facts));
    sponsored_local_containment_matches_grant(containment, Some(facts))
}
