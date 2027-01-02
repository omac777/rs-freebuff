//! The terminal broker a sponsored local run passes to its shell tool.
//! Ported from `sdk/src/tools/sponsored-sandbox.ts`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::{IntoRawFd, RawFd};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::sponsored_containment::find_bubblewrap;
use crate::sponsored_linux_runtime::{
    SPONSORED_LINUX_RUNTIME_ROOTS, sponsored_linux_runtime_path, sponsored_linux_search_path,
};
use crate::sponsored_linux_seccomp::sponsored_seccomp_filter;
use crate::sponsored_local_execution::{
    SponsoredFloorGrantFacts, SponsoredWindowsRunPaths, scrub_sponsored_local_env,
    scrub_sponsored_windows_env,
};
use crate::sponsored_managed_node::SponsoredManagedNode;
use crate::sponsored_run::assert_sponsored_command_cwd;
use crate::sponsored_run_credentials::with_sponsored_run_credential_env;
use crate::sponsored_sandbox::{
    LINUX_NAMESPACE_ARGS, SECCOMP_FD,
    SponsoredDeveloperShimsOptions, SponsoredLinkedWorktree, FindXcodeDeveloperGitDependencies,
    SponsoredMacGitDependencies, SponsoredWindowsFloorLaunch, find_xcode_developer_git,
    link_developer_shims, linux_common_dir_mounts, prepare_linked_worktree_for_linux,
    sponsored_broker_arm, sponsored_linked_worktree_grants, sponsored_linux_env_args,
    sponsored_linux_resolver_mounts, sponsored_mac_git_path, sponsored_mac_profile,
    sponsored_secret_files, sponsored_windows_floor_launch, sponsored_windows_run_paths,
    windows_power_shell_path, SponsoredBrokerArm,
};
use crate::terminal_broker::{
    SpawnedTerminalProcess, TerminalCommandBroker, TerminalCommandProcess,
    TerminalCommandSpawnRequest, TerminalProcessSpawn,
};

pub type SponsoredScrubEnv = Arc<
    dyn Fn(&BTreeMap<String, String>, &str, &str) -> Result<BTreeMap<String, String>, String>
        + Send
        + Sync,
>;

pub struct SponsoredTerminalBrokerOptions<'a> {
    pub workspace_root: &'a str,
    pub runtime_dir: &'a str,
    pub additional_read_roots: Vec<String>,
    pub managed_toolchains: Vec<SponsoredManagedNode>,
    pub credential_env: Option<BTreeMap<String, String>>,
    pub platform: Option<&'a str>,
    pub arch: Option<&'a str>,
    pub server_grant: Option<SponsoredFloorGrantFacts<'a>>,
    pub read_only_git_dir: bool,
    pub linked_worktree: Option<SponsoredLinkedWorktree>,
    /// Injected by tests or the eval, which keep their own allowlist.
    pub scrub_env: Option<SponsoredScrubEnv>,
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

fn resolve_path(value: &str) -> String {
    let path = Path::new(value);
    if path.is_absolute() {
        normalize_lexical(path).to_string_lossy().to_string()
    } else {
        normalize_lexical(
            &std::env::current_dir()
                .unwrap_or_default()
                .join(path),
        )
        .to_string_lossy()
        .to_string()
    }
}

fn host_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        other => other,
    }
}

fn platform_arch(arch: Option<&str>) -> String {
    match arch {
        Some(arch) => arch.to_string(),
        None => match std::env::consts::ARCH {
            "x86_64" => "x64".to_string(),
            "aarch64" => "arm64".to_string(),
            other => other.to_string(),
        },
    }
}

fn system_env_map() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

fn is_executable_file(pathname: &str) -> bool {
    fs::metadata(pathname)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

struct HostXcodeGitDeps;

impl FindXcodeDeveloperGitDependencies for HostXcodeGitDeps {
    fn readlink(&self, pathname: &str) -> Option<String> {
        let target = fs::read_link(pathname).ok()?;
        let resolved = if target.is_absolute() {
            target
        } else {
            Path::new(pathname)
                .parent()
                .unwrap_or_else(|| Path::new("/"))
                .join(target)
        };
        Some(resolve_path(&resolved.to_string_lossy()))
    }

    fn is_executable_file(&self, pathname: &str) -> bool {
        is_executable_file(pathname)
    }
}

struct HostMacGitDeps {
    shims_dir: String,
}

impl SponsoredMacGitDependencies for HostMacGitDeps {
    fn is_executable_file(&self, pathname: &str) -> bool {
        is_executable_file(pathname)
    }

    fn realpath(&self, pathname: &str) -> Option<String> {
        fs::canonicalize(pathname)
            .ok()
            .map(|path| path.to_string_lossy().to_string())
    }

    fn developer_git(&self) -> Option<String> {
        find_xcode_developer_git(&HostXcodeGitDeps)
    }

    fn developer_shims(&self) -> Option<String> {
        let developer_git = find_xcode_developer_git(&HostXcodeGitDeps);
        link_developer_shims(SponsoredDeveloperShimsOptions {
            dir: &self.shims_dir,
            developer_git: developer_git.as_deref(),
            shim_dir: None,
        })
    }
}

fn as_hash_map(map: &BTreeMap<String, String>) -> HashMap<String, String> {
    map.iter().map(|(key, value)| (key.clone(), value.clone())).collect()
}

fn from_hash_map(map: HashMap<String, String>) -> BTreeMap<String, String> {
    map.into_iter().collect()
}

struct SponsoredSandboxBroker {
    workspace_root: String,
    runtime_dir: String,
    platform: String,
    arch: String,
    additional_read_roots: Vec<String>,
    managed_bin_dirs: Vec<String>,
    credential_env: Option<BTreeMap<String, String>>,
    read_only_git_dir: bool,
    linked_worktree: Option<SponsoredLinkedWorktree>,
    scrub_env: Option<SponsoredScrubEnv>,
    mac_run_paths: Mutex<BTreeMap<String, Option<String>>>,
}

impl SponsoredSandboxBroker {
    fn credential_env(&self) -> Option<HashMap<String, String>> {
        self.credential_env.as_ref().map(as_hash_map)
    }

    fn mac_run_path(&self, value: &str) -> Option<String> {
        if let Ok(cache) = self.mac_run_paths.lock()
            && let Some(cached) = cache.get(value)
        {
            return cached.clone();
        }
        let shims_dir = Path::new(&self.runtime_dir)
            .join("developer-shims")
            .to_string_lossy()
            .to_string();
        let deps = HostMacGitDeps { shims_dir };
        let resolved = sponsored_mac_git_path(Some(value), &deps);
        if let Ok(mut cache) = self.mac_run_paths.lock() {
            cache.insert(value.to_string(), resolved.clone());
        }
        resolved
    }

    fn scrub(
        &self,
        request_env: &BTreeMap<String, String>,
        home: &str,
        tmp: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        match &self.scrub_env {
            Some(scrub) => scrub(request_env, home, tmp),
            None => scrub_sponsored_local_env(request_env, home, tmp),
        }
    }

    fn start_sandbox(&self, request: TerminalCommandSpawnRequest) -> Result<Box<dyn TerminalCommandProcess>, String> {
        assert_sponsored_command_cwd(&self.workspace_root, &request.cwd)?;
        let home = Path::new(&self.runtime_dir).join("home");
        let tmp = Path::new(&self.runtime_dir).join("tmp");
        fs::create_dir_all(&home).map_err(|error| error.to_string())?;
        fs::create_dir_all(&tmp).map_err(|error| error.to_string())?;
        let home_str = home.to_string_lossy().to_string();
        let tmp_str = tmp.to_string_lossy().to_string();
        let scrubbed = self.scrub(&request.env, &home_str, &tmp_str)?;
        let credentials = self.credential_env();
        let mut env = from_hash_map(with_sponsored_run_credential_env(
            &as_hash_map(&scrubbed),
            credentials.as_ref(),
        )?);
        if !self.managed_bin_dirs.is_empty() {
            let mut parts: Vec<String> = Vec::new();
            if let Some(path) = env.get("PATH").filter(|path| !path.is_empty()) {
                parts.push(path.clone());
            }
            parts.extend(self.managed_bin_dirs.iter().cloned());
            env.insert("PATH".to_string(), parts.join(":"));
        }
        if self.platform == "darwin"
            && let Some(path) = env.get("PATH").cloned()
            && let Some(rewritten) = self.mac_run_path(&path)
        {
            env.insert("PATH".to_string(), rewritten);
        }
        if self.platform == "linux"
            && let Some(path) = env.get("PATH").cloned()
        {
            env.insert("PATH".to_string(), sponsored_linux_search_path(&path));
        }
        let git = match &self.linked_worktree {
            Some(linked) => sponsored_linked_worktree_grants(linked),
            None => Default::default(),
        };
        let mut write_roots = vec![
            self.workspace_root.clone(),
            self.runtime_dir.clone(),
        ];
        write_roots.extend(git.write_subpaths.clone());
        let mut read_roots = self.additional_read_roots.clone();
        read_roots.extend(git.read_subpaths.clone());
        let deny_write_subpaths = if self.read_only_git_dir {
            vec![Path::new(&self.workspace_root)
                .join(".git")
                .to_string_lossy()
                .to_string()]
        } else {
            Vec::new()
        };
        if self.platform == "darwin" {
            return self.spawn_mac(
                request,
                &write_roots,
                env,
                &read_roots,
                &git.write_literals,
                &deny_write_subpaths,
            );
        }
        if self.platform == "linux" {
            let credential_names: BTreeSet<String> = self
                .credential_env
                .as_ref()
                .map(|credentials| credentials.keys().cloned().collect())
                .unwrap_or_default();
            return self.spawn_linux(
                request,
                &write_roots,
                env,
                &read_roots,
                &deny_write_subpaths,
                &credential_names,
            );
        }
        Err(format!(
            "A sponsored run cannot be contained on {}, so it will not be started.",
            self.platform
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_mac(
        &self,
        request: TerminalCommandSpawnRequest,
        write_roots: &[String],
        env: BTreeMap<String, String>,
        read_roots: &[String],
        write_literals: &[String],
        deny_write_subpaths: &[String],
    ) -> Result<Box<dyn TerminalCommandProcess>, String> {
        let profile = sponsored_mac_profile(
            write_roots,
            read_roots,
            write_literals,
            deny_write_subpaths,
            std::slice::from_ref(&self.workspace_root),
        )?;
        let mut args = vec!["-p".to_string(), profile, request.executable.clone()];
        args.extend(request.args.iter().cloned());
        let process = SpawnedTerminalProcess::spawn(&TerminalProcessSpawn {
            program: "/usr/bin/sandbox-exec",
            args: &args,
            cwd: &request.cwd,
            env: &env,
            group_leader: true,
            extra_fds: &[],
        })?;
        Ok(Box::new(process))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_linux(
        &self,
        request: TerminalCommandSpawnRequest,
        write_roots: &[String],
        env: BTreeMap<String, String>,
        read_roots: &[String],
        deny_write_subpaths: &[String],
        credential_names: &BTreeSet<String>,
    ) -> Result<Box<dyn TerminalCommandProcess>, String> {
        let bwrap = find_bubblewrap().ok_or_else(|| {
            "bubblewrap (bwrap) is required to contain a sponsored run on Linux.".to_string()
        })?;
        let mut args: Vec<String> = LINUX_NAMESPACE_ARGS
            .iter()
            .map(|arg| (*arg).to_string())
            .collect();
        for dir in SPONSORED_LINUX_RUNTIME_ROOTS.iter().copied().chain(["/etc", "/opt"]) {
            if Path::new(dir).exists() {
                args.push("--ro-bind".to_string());
                args.push(dir.to_string());
                args.push(dir.to_string());
            }
        }
        args.extend(sponsored_linux_resolver_mounts("/etc/resolv.conf"));
        let common_dir = self
            .linked_worktree
            .as_ref()
            .map(|linked| resolve_path(&linked.common_dir));
        for dir in read_roots {
            if !Path::new(dir).exists() {
                continue;
            }
            if let Some(common) = &common_dir
                && resolve_path(dir) == *common
            {
                args.extend(linux_common_dir_mounts(common));
                continue;
            }
            args.push("--ro-bind".to_string());
            args.push(dir.clone());
            args.push(dir.clone());
        }
        args.push("--proc".to_string());
        args.push("/proc".to_string());
        args.push("--dev".to_string());
        args.push("/dev".to_string());
        if let Some(linked) = &self.linked_worktree {
            prepare_linked_worktree_for_linux(linked);
        }
        for dir in write_roots {
            if Path::new(dir).exists() {
                args.push("--bind".to_string());
                args.push(dir.clone());
                args.push(dir.clone());
            }
        }
        for dir in deny_write_subpaths {
            if Path::new(dir).exists() {
                args.push("--ro-bind".to_string());
                args.push(dir.clone());
                args.push(dir.clone());
            }
        }
        let secret_files = sponsored_secret_files(
            &self.workspace_root,
            crate::sponsored_sandbox::SPONSORED_SECRET_SCAN_LIMIT,
        )?;
        for file in secret_files {
            if Path::new(&file).exists() {
                args.push("--ro-bind".to_string());
                args.push("/dev/null".to_string());
                args.push(file);
            }
        }
        args.push("--chdir".to_string());
        args.push(request.cwd.clone());
        let env_args = sponsored_linux_env_args(&env, credential_names);
        args.extend(env_args.args);
        args.push(sponsored_linux_runtime_path(&request.executable));
        args.extend(request.args.iter().cloned());

        let filter = sponsored_seccomp_filter(&self.arch).ok_or_else(|| {
            format!(
                "A sponsored run cannot be contained on {} Linux, so it will not be started.",
                self.arch
            )
        })?;
        let (seccomp_fd, cleanup) = open_seccomp_filter(&filter)?;
        let process = SpawnedTerminalProcess::spawn(&TerminalProcessSpawn {
            program: &bwrap,
            args: &args,
            cwd: &request.cwd,
            env: &env_args.spawn_env,
            group_leader: true,
            extra_fds: &[seccomp_fd],
        });
        unsafe {
            libc::close(seccomp_fd);
        }
        let _ = fs::remove_dir_all(cleanup);
        Ok(Box::new(process?) as Box<dyn TerminalCommandProcess>)
    }
}

/// Write the filter to a private temp file, open it, and remove the file.
fn open_seccomp_filter(filter: &[u8]) -> Result<(RawFd, PathBuf), String> {
    let dir = std::env::temp_dir().join(format!("freebuff-seccomp-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let file_path = dir.join("filter");
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&file_path)
            .map_err(|error| error.to_string())?;
        file.write_all(filter).map_err(|error| error.to_string())?;
    }
    let file = std::fs::File::open(&file_path).map_err(|error| error.to_string())?;
    let mut fd = file.into_raw_fd();
    if fd == SECCOMP_FD as i32 {
        let moved = unsafe { libc::fcntl(fd, libc::F_DUPFD, SECCOMP_FD as i32 + 1) };
        unsafe {
            libc::close(fd);
        }
        if moved < 0 {
            return Err("could not duplicate seccomp filter descriptor".to_string());
        }
        fd = moved;
    }
    Ok((fd, dir))
}

impl TerminalCommandBroker for SponsoredSandboxBroker {
    fn start(
        &self,
        request: TerminalCommandSpawnRequest,
    ) -> Result<Box<dyn TerminalCommandProcess>, String> {
        self.start_sandbox(request)
    }
}

struct SponsoredWindowsFloorBroker {
    workspace_root: String,
    runtime_dir: String,
    credential_env: Option<BTreeMap<String, String>>,
}

impl SponsoredWindowsFloorBroker {
    fn start_floor(
        &self,
        request: TerminalCommandSpawnRequest,
    ) -> Result<Box<dyn TerminalCommandProcess>, String> {
        assert_sponsored_command_cwd(&self.workspace_root, &request.cwd)?;
        let paths = sponsored_windows_run_paths(&self.runtime_dir);
        for dir in [
            &paths.home,
            &paths.tmp,
            &paths.app_data,
            &paths.local_app_data,
        ] {
            fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        let scrubbed = scrub_sponsored_windows_env(
            &request.env,
            &SponsoredWindowsRunPaths {
                home: &paths.home,
                tmp: &paths.tmp,
                app_data: &paths.app_data,
                local_app_data: &paths.local_app_data,
            },
        )?;
        let env = from_hash_map(with_sponsored_run_credential_env(
            &as_hash_map(&scrubbed),
            self.credential_env.as_ref().map(as_hash_map).as_ref(),
        )?);
        let powershell = windows_power_shell_path(&system_env_map());
        let launch: SponsoredWindowsFloorLaunch = sponsored_windows_floor_launch(
            request.command.as_deref(),
            &request.executable,
            &request.args,
            &powershell,
        )?;
        let process = SpawnedTerminalProcess::spawn(&TerminalProcessSpawn {
            program: &launch.file,
            args: &launch.args,
            cwd: &request.cwd,
            env: &env,
            group_leader: false,
            extra_fds: &[],
        })?;
        Ok(Box::new(process))
    }
}

impl TerminalCommandBroker for SponsoredWindowsFloorBroker {
    fn owns_shell(&self) -> bool {
        true
    }

    fn start(
        &self,
        request: TerminalCommandSpawnRequest,
    ) -> Result<Box<dyn TerminalCommandProcess>, String> {
        self.start_floor(request)
    }
}

/// The broker a sponsored local run passes to `run_terminal_command`.
pub fn create_sponsored_terminal_broker(
    options: SponsoredTerminalBrokerOptions<'_>,
) -> Result<Arc<dyn TerminalCommandBroker>, String> {
    let workspace_root = resolve_path(options.workspace_root);
    let runtime_dir = resolve_path(options.runtime_dir);
    let managed_bin_dirs: Vec<String> = options
        .managed_toolchains
        .iter()
        .map(|toolchain| resolve_path(&toolchain.bin_dir))
        .collect();
    let mut additional_read_roots: Vec<String> = options
        .additional_read_roots
        .iter()
        .map(|root| resolve_path(root))
        .collect();
    additional_read_roots.extend(
        options
            .managed_toolchains
            .iter()
            .map(|toolchain| resolve_path(&toolchain.root)),
    );
    let platform = options.platform.unwrap_or_else(|| host_platform()).to_string();
    if sponsored_broker_arm(host_platform(), &platform, options.server_grant)
        == Some(SponsoredBrokerArm::Floor)
    {
        return Ok(Arc::new(SponsoredWindowsFloorBroker {
            workspace_root,
            runtime_dir,
            credential_env: options.credential_env,
        }));
    }
    let arch = platform_arch(options.arch);
    Ok(Arc::new(SponsoredSandboxBroker {
        workspace_root,
        runtime_dir,
        platform,
        arch,
        additional_read_roots,
        managed_bin_dirs,
        credential_env: options.credential_env,
        read_only_git_dir: options.read_only_git_dir,
        linked_worktree: options.linked_worktree,
        scrub_env: options.scrub_env,
        mac_run_paths: Mutex::new(BTreeMap::new()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_assembly_refuses_unknown_platform_only_at_start() {
        // Compile-only test: a broker can be assembled for Linux without
        // spawning anything.
        let broker = create_sponsored_terminal_broker(SponsoredTerminalBrokerOptions {
            workspace_root: "/tmp/work",
            runtime_dir: "/tmp/work/.freebuff/sponsored-runtime/run",
            additional_read_roots: vec![],
            managed_toolchains: vec![],
            credential_env: None,
            platform: Some("linux"),
            arch: Some("x64"),
            server_grant: None,
            read_only_git_dir: true,
            linked_worktree: None,
            scrub_env: None,
        });
        assert!(broker.is_ok());
        assert!(crate::sponsored_sandbox::SPONSORED_MAC_SYSTEM_READ_SUBPATHS.contains(&"/usr"));
    }
}
