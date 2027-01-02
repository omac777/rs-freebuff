//! A Node.js build the CLI installs for a sponsored run with no Node.
//! Ported from `sdk/src/tools/sponsored-managed-node.ts`.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use async_trait::async_trait;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

/// The Node.js release installed. An LTS line.
pub const SPONSORED_MANAGED_NODE_VERSION: &str = "v24.21.0";

/// `SHASUMS256.txt` of `SPONSORED_MANAGED_NODE_VERSION` for the four builds.
const SPONSORED_MANAGED_NODE_SHA256: &[(&str, &str)] = &[
    (
        "darwin-arm64",
        "bed7eea5325e1108f32ce5228ddd6a5f0f08a499ee42aa7442aea583702f6057",
    ),
    (
        "darwin-x64",
        "1462cb3b3046b815cf8ea436d3da450ec1a9f11dac7e5a46b0ada5305d7e8097",
    ),
    (
        "linux-arm64",
        "724282c3b43aec998aa9527380465b45d229e021b58035f5f4f63095eabfe5d5",
    ),
    (
        "linux-x64",
        "6e1db87ef58b8819e5d5402eff1536491b18edd8eb7bee5ef7897876e88dc5ff",
    ),
];

/// The archive is ~53 MB; anything far past that is not the release.
const SPONSORED_MANAGED_NODE_MAX_BYTES: usize = 96 * 1024 * 1024;
pub const SPONSORED_MANAGED_NODE_TIMEOUT_MS: u64 = 180_000;
const VERIFIED_MARKER: &str = ".freebuff-verified";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredManagedNode {
    /// Grant read-only (additional read roots).
    pub root: String,
    /// Append to the run's PATH, after the user's own entries.
    pub bin_dir: String,
}

pub fn sponsored_managed_node_target(platform: &str, arch: &str) -> Option<String> {
    let target = format!("{platform}-{arch}");
    SPONSORED_MANAGED_NODE_SHA256
        .iter()
        .find(|(name, _)| *name == target)
        .map(|(name, _)| (*name).to_string())
}

fn expected_sha(target: &str) -> Option<&'static str> {
    SPONSORED_MANAGED_NODE_SHA256
        .iter()
        .find(|(name, _)| *name == target)
        .map(|(_, sha)| *sha)
}

/// `~/.freebuff/toolchains`, where every managed toolchain lives.
pub fn sponsored_toolchains_dir(home: &str) -> String {
    Path::new(home)
        .join(".freebuff")
        .join("toolchains")
        .to_string_lossy()
        .to_string()
}

fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn node_dir_name(target: &str) -> String {
    format!("node-{SPONSORED_MANAGED_NODE_VERSION}-{target}")
}

fn managed_node_at(root: &str) -> SponsoredManagedNode {
    SponsoredManagedNode {
        root: root.to_string(),
        bin_dir: Path::new(root).join("bin").to_string_lossy().to_string(),
    }
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn default_target_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        other => other,
    }
}

fn default_target_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// The managed Node already on this machine, or none. Never downloads.
pub fn installed_sponsored_managed_node(
    base_dir: Option<&str>,
    platform: Option<&str>,
    arch: Option<&str>,
) -> Option<SponsoredManagedNode> {
    let base_dir = base_dir
        .map(str::to_string)
        .unwrap_or_else(|| sponsored_toolchains_dir(&home_dir()));
    let platform = platform.unwrap_or_else(|| default_target_platform());
    let arch = arch.unwrap_or_else(|| default_target_arch());
    let target = sponsored_managed_node_target(platform, arch)?;
    let expected = expected_sha(&target)?;
    let root = Path::new(&base_dir).join(node_dir_name(&target));
    let marker = fs::read_to_string(root.join(VERIFIED_MARKER)).ok()?;
    if marker.trim() != expected {
        return None;
    }
    if !is_executable_file(&root.join("bin").join("node")) {
        return None;
    }
    Some(managed_node_at(&root.to_string_lossy()))
}

#[derive(Debug, Clone)]
pub struct SponsoredManagedNodeDownload {
    pub status: u16,
    pub body: Vec<u8>,
}

#[async_trait]
pub trait SponsoredManagedNodeDeps: Send + Sync {
    async fn fetch(&self, url: &str) -> Result<SponsoredManagedNodeDownload, String>;
    async fn extract(&self, archive: &str, dir: &str) -> Result<(), String>;
    fn log(&self, _message: &str, _data: Option<&serde_json::Value>) {}
}

pub async fn extract_sponsored_managed_node_archive(
    archive: &str,
    dir: &str,
) -> Result<(), String> {
    let output = tokio::process::Command::new("tar")
        .args(["-xzf", archive, "-C", dir, "--strip-components=1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "tar exited {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        ))
    }
}

pub struct DefaultSponsoredManagedNodeDeps {
    client: reqwest::Client,
}

impl Default for DefaultSponsoredManagedNodeDeps {
    fn default() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl SponsoredManagedNodeDeps for DefaultSponsoredManagedNodeDeps {
    async fn fetch(&self, url: &str) -> Result<SponsoredManagedNodeDownload, String> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| error.to_string())?;
            if body.len() + chunk.len() > SPONSORED_MANAGED_NODE_MAX_BYTES {
                return Err("download is larger than the release".to_string());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(SponsoredManagedNodeDownload { status, body })
    }

    async fn extract(&self, archive: &str, dir: &str) -> Result<(), String> {
        extract_sponsored_managed_node_archive(archive, dir).await
    }
}

/// One install per target: concurrent runs share the lock.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn target_lock(key: &str) -> Arc<Mutex<()>> {
    let mut map = IN_FLIGHT.lock().await;
    Arc::clone(
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

#[derive(Default)]
pub struct SponsoredManagedNodeOptions<'a> {
    pub base_dir: Option<&'a str>,
    pub platform: Option<&'a str>,
    pub arch: Option<&'a str>,
    pub timeout_ms: Option<u64>,
}

/// The managed Node, installing it first if missing. Never fails: `None` means
/// the run goes ahead without it.
pub async fn ensure_sponsored_managed_node(
    options: SponsoredManagedNodeOptions<'_>,
    deps: &dyn SponsoredManagedNodeDeps,
) -> Option<SponsoredManagedNode> {
    let base_dir = options
        .base_dir
        .map(str::to_string)
        .unwrap_or_else(|| sponsored_toolchains_dir(&home_dir()));
    let platform = options.platform.unwrap_or_else(|| default_target_platform());
    let arch = options.arch.unwrap_or_else(|| default_target_arch());
    if let Some(installed) =
        installed_sponsored_managed_node(Some(&base_dir), Some(platform), Some(arch))
    {
        return Some(installed);
    }
    let target = sponsored_managed_node_target(platform, arch)?;
    let key = Path::new(&base_dir).join(&target).to_string_lossy().to_string();
    let lock = target_lock(&key).await;
    let _guard = lock.lock().await;
    // Another run may have finished the install while we waited.
    if let Some(installed) =
        installed_sponsored_managed_node(Some(&base_dir), Some(platform), Some(arch))
    {
        return Some(installed);
    }
    install_managed_node(
        &base_dir,
        &target,
        options.timeout_ms.unwrap_or(SPONSORED_MANAGED_NODE_TIMEOUT_MS),
        deps,
    )
    .await
}

async fn install_inner(
    base_dir: &str,
    target: &str,
    timeout_ms: u64,
    deps: &dyn SponsoredManagedNodeDeps,
    archive: &str,
    staging: &str,
) -> Result<(SponsoredManagedNode, usize, u128), String> {
    let expected = expected_sha(target).ok_or_else(|| "unknown target".to_string())?;
    let name = node_dir_name(target);
    let url = format!("https://nodejs.org/dist/{SPONSORED_MANAGED_NODE_VERSION}/{name}.tar.gz");
    let root = Path::new(base_dir).join(&name);
    let started = Instant::now();
    fs::create_dir_all(base_dir).map_err(|error| error.to_string())?;
    let download = tokio::time::timeout(
        std::time::Duration::from_millis(timeout_ms),
        deps.fetch(&url),
    )
    .await
    .map_err(|_| "download timed out".to_string())?
    ?;
    if !(200..300).contains(&download.status) {
        return Err(format!("download answered {}", download.status));
    }
    let bytes = download.body.len();
    if bytes > SPONSORED_MANAGED_NODE_MAX_BYTES {
        return Err("download is larger than the release".to_string());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(archive)
        .map_err(|error| error.to_string())?;
    file.write_all(&download.body)
        .map_err(|error| error.to_string())?;
    let actual = format!("{:x}", Sha256::digest(&download.body));
    if actual != expected {
        return Err(format!("checksum mismatch ({}…)", &actual[..12.min(actual.len())]));
    }
    fs::create_dir_all(staging).map_err(|error| error.to_string())?;
    deps.extract(archive, staging).await?;
    if !is_executable_file(&Path::new(staging).join("bin").join("node")) {
        return Err("node binary missing after extract".to_string());
    }
    fs::write(Path::new(staging).join(VERIFIED_MARKER), expected)
        .map_err(|error| error.to_string())?;
    // A folder left by an earlier, unmarked attempt is not ours to trust.
    let _ = fs::remove_dir_all(&root);
    fs::rename(staging, &root).map_err(|error| error.to_string())?;
    let elapsed = started.elapsed().as_millis();
    deps.log(
        "[sponsored] installed managed Node",
        Some(&serde_json::json!({
            "version": SPONSORED_MANAGED_NODE_VERSION,
            "target": target,
            "bytes": bytes,
            "ms": elapsed,
        })),
    );
    Ok((managed_node_at(&root.to_string_lossy()), bytes, elapsed))
}

async fn install_managed_node(
    base_dir: &str,
    target: &str,
    timeout_ms: u64,
    deps: &dyn SponsoredManagedNodeDeps,
) -> Option<SponsoredManagedNode> {
    let name = node_dir_name(target);
    let archive = Path::new(base_dir)
        .join(format!(".{name}.{}.tar.gz", uuid::Uuid::new_v4()))
        .to_string_lossy()
        .to_string();
    let staging = Path::new(base_dir)
        .join(format!(".{name}.{}", uuid::Uuid::new_v4()))
        .to_string_lossy()
        .to_string();
    let result = install_inner(base_dir, target, timeout_ms, deps, &archive, &staging).await;
    let installed = match result {
        Ok((installed, _, _)) => Some(installed),
        Err(error) => {
            deps.log(
                "[sponsored] managed Node not installed",
                Some(&serde_json::json!({
                    "version": SPONSORED_MANAGED_NODE_VERSION,
                    "target": target,
                    "error": error,
                })),
            );
            None
        }
    };
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&staging);
    installed
}

/// Map a platform and arch name to the managed Node target key, if any.
pub fn managed_node_targets() -> BTreeMap<&'static str, &'static str> {
    SPONSORED_MANAGED_NODE_SHA256
        .iter()
        .copied()
        .collect::<BTreeMap<_, _>>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_targets_are_fixed() {
        assert_eq!(sponsored_managed_node_target("darwin", "arm64").as_deref(), Some("darwin-arm64"));
        assert_eq!(sponsored_managed_node_target("linux", "x64").as_deref(), Some("linux-x64"));
        assert_eq!(sponsored_managed_node_target("win32", "x64"), None);
        assert_eq!(sponsored_managed_node_target("linux", "ia32"), None);
        assert_eq!(managed_node_targets().len(), 4);
    }
}
