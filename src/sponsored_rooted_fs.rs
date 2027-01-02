//! A filesystem capability rooted at one sponsored worktree.
//! Ported from `sdk/src/tools/sponsored-rooted-filesystem.ts`.
//!
//! The workspace is pinned by an open directory handle (`/proc/self/fd/<fd>`
//! on Linux, `/.vol/<dev>/<ino>` on macOS), so every operation resolves from
//! that handle and cannot follow a symlink swapped in after the check.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::sponsored_capabilities::{
    SponsoredPathDecision, evaluate_sponsored_write_path,
};
use crate::sponsored_run::contain_sponsored_path;
use crate::sponsored_windows_paths::{
    same_windows_path, sponsored_windows_segment_refusal, windows_native_path,
    windows_native_relative,
};

const READ_LIMIT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredFsVerb {
    ReadFiles,
    Write,
}

impl SponsoredFsVerb {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadFiles => "read files",
            Self::Write => "write",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredFsError {
    pub code: Option<String>,
    pub message: String,
}

impl SponsoredFsError {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    fn coded(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            message: message.into(),
        }
    }
}

impl fmt::Display for SponsoredFsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SponsoredFsError {}

pub type SponsoredRaceWindow = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredDirectoryPinning {
    ProcFd,
    Volfs,
    Lstat,
}

impl SponsoredDirectoryPinning {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProcFd => "proc-fd",
            Self::Volfs => "volfs",
            Self::Lstat => "lstat",
        }
    }
}

pub fn sponsored_directory_pinning(platform: &str) -> Option<SponsoredDirectoryPinning> {
    match platform {
        "linux" => Some(SponsoredDirectoryPinning::ProcFd),
        "darwin" => Some(SponsoredDirectoryPinning::Volfs),
        "win32" => Some(SponsoredDirectoryPinning::Lstat),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredFileLayerSupport {
    Available {
        pinning: SponsoredDirectoryPinning,
    },
    Unavailable {
        reason: &'static str,
    },
}

impl SponsoredFileLayerSupport {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }
}

fn current_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        other => other,
    }
}

fn code_of(error: &io::Error) -> Option<&'static str> {
    let raw = error.raw_os_error()?;
    if raw == libc::ENOENT {
        Some("ENOENT")
    } else if raw == libc::EEXIST {
        Some("EEXIST")
    } else if raw == libc::ENOTDIR {
        Some("ENOTDIR")
    } else if raw == libc::ELOOP {
        Some("ELOOP")
    } else if raw == libc::EACCES {
        Some("EACCES")
    } else if raw == libc::EPERM {
        Some("EPERM")
    } else if raw == libc::EISDIR {
        Some("EISDIR")
    } else if raw == libc::EINVAL {
        Some("EINVAL")
    } else if raw == libc::EFBIG {
        Some("EFBIG")
    } else if raw == libc::ENOTSUP || raw == libc::EOPNOTSUPP {
        Some("ENOTSUP")
    } else if raw == libc::EBUSY {
        Some("EBUSY")
    } else {
        None
    }
}

fn from_io(error: io::Error) -> SponsoredFsError {
    match code_of(&error) {
        Some(code) => SponsoredFsError::coded(code, format!("{code}: {}", error)),
        None => SponsoredFsError::plain(error.to_string()),
    }
}

fn symlink_refusal(verb: SponsoredFsVerb) -> SponsoredFsError {
    SponsoredFsError::coded(
        "ELOOP",
        format!(
            "A sponsored run may not {} through a symlink in its worktree.",
            verb.as_str()
        ),
    )
}

fn redirect_refusal(verb: SponsoredFsVerb) -> SponsoredFsError {
    SponsoredFsError::coded(
        "ELOOP",
        format!(
            "A sponsored run may not {} through a symlink, junction or mount point in its worktree.",
            verb.as_str()
        ),
    )
}

fn unsupported() -> SponsoredFsError {
    SponsoredFsError::coded(
        "ENOTSUP",
        "A sponsored run cannot use its file tools on this folder's filesystem: it cannot address a directory by identity, which is what keeps these tools inside the worktree.",
    )
}

fn join_windows_child(parent: &str, name: &str) -> String {
    if parent.ends_with('\\') {
        format!("{parent}{name}")
    } else {
        format!("{parent}\\{name}")
    }
}

fn staging_name() -> String {
    format!(".sponsored-write-{}.tmp", uuid::Uuid::new_v4())
}

fn rooted_path(
    workspace_root: &str,
    requested: Option<&str>,
    verb: SponsoredFsVerb,
    allow_missing: bool,
) -> Result<String, SponsoredFsError> {
    let Some(requested) = requested else {
        return Err(SponsoredFsError::plain(format!(
            "A sponsored run must name the path it wants to {}.",
            verb.as_str()
        )));
    };
    let root = fs::canonicalize(workspace_root).map_err(|_| {
        SponsoredFsError::plain(
            "A sponsored run could not safely resolve a path before it tried to read files.",
        )
    })?;
    let resolved = contain_sponsored_path(workspace_root, requested, verb.as_str())
        .map_err(SponsoredFsError::plain)?;
    let resolved_path = PathBuf::from(&resolved);
    let relative = resolved_path
        .strip_prefix(&root)
        .map_err(|_| SponsoredFsError::plain("A sponsored run may only name paths inside its worktree."))?;
    let mut current = root;
    for segment in relative.components() {
        let Component::Normal(name) = segment else {
            continue;
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(stat) => {
                if stat.file_type().is_symlink() {
                    return Err(symlink_refusal(verb));
                }
            }
            Err(error) => {
                if code_of(&error) == Some("ENOENT") && allow_missing {
                    break;
                }
                return Err(from_io(error));
            }
        }
    }
    Ok(resolved)
}

fn path_relative(root: &Path, target: &Path) -> PathBuf {
    target.strip_prefix(root).unwrap_or(target).to_path_buf()
}

fn segments(canonical_root: &str, resolved: &str) -> Result<Vec<String>, SponsoredFsError> {
    let relative = path_relative(Path::new(canonical_root), Path::new(resolved));
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_string_lossy().to_string();
        if name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.contains('\0') {
            return Err(SponsoredFsError::plain(
                "A sponsored run may only name paths inside its worktree.",
            ));
        }
        parts.push(name);
    }
    Ok(parts)
}

struct DirectoryAnchor {
    logical: String,
    self_path: String,
    child_prefix: String,
    native: Option<String>,
    _handle: Option<File>,
}

impl DirectoryAnchor {
    fn child(&self, name: &str) -> String {
        format!("{}{}", self.child_prefix, name)
    }
}

pub struct SponsoredRootedFileSystem {
    workspace_root: String,
    canonical_root: String,
    native_root: Option<String>,
    pinning: SponsoredDirectoryPinning,
    root_identity: (u64, u64),
    proven_pins: Mutex<BTreeSet<String>>,
    race_window: Option<SponsoredRaceWindow>,
}

fn dir_flags() -> i32 {
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW
}

fn leaf_flags() -> i32 {
    libc::O_NOFOLLOW | libc::O_NONBLOCK
}

impl SponsoredRootedFileSystem {
    pub fn new(workspace_root: &str) -> Result<Self, SponsoredFsError> {
        Self::with_race_window(workspace_root, None)
    }

    pub fn with_race_window(
        workspace_root: &str,
        race_window: Option<SponsoredRaceWindow>,
    ) -> Result<Self, SponsoredFsError> {
        let platform = current_platform();
        let pinning = sponsored_directory_pinning(platform).ok_or_else(|| {
            SponsoredFsError::plain(format!(
                "A sponsored run's file tools cannot pin a directory on {platform}, so they will not run."
            ))
        })?;
        let canonical_root = fs::canonicalize(workspace_root)
            .map_err(|_| SponsoredFsError::plain("A sponsored run requires a worktree directory."))?
            .to_string_lossy()
            .to_string();
        let root_stat = fs::metadata(&canonical_root).map_err(from_io)?;
        if !root_stat.is_dir() {
            return Err(SponsoredFsError::plain(
                "A sponsored run requires a worktree directory.",
            ));
        }
        let root_identity = (root_stat.dev(), root_stat.ino());
        let native_root = if pinning == SponsoredDirectoryPinning::Lstat {
            Some(windows_native_path(Path::new(&canonical_root)).map_err(|_| {
                SponsoredFsError::plain("A sponsored run requires a worktree directory.")
            })?)
        } else {
            None
        };
        Ok(Self {
            workspace_root: workspace_root.to_string(),
            canonical_root,
            native_root,
            pinning,
            root_identity,
            proven_pins: Mutex::new(BTreeSet::new()),
            race_window,
        })
    }

    fn race(&self, phase: &str, path: &str) {
        if let Some(window) = &self.race_window {
            window(phase, path);
        }
    }

    fn assert_windows_in_place(
        &self,
        target: &str,
        expected: &str,
        verb: SponsoredFsVerb,
        logical: &str,
    ) -> Result<(), SponsoredFsError> {
        let actual = windows_native_path(Path::new(target))
            .map_err(|error| self.logical_error(&error, verb, logical))?;
        if !same_windows_path(&actual, expected) {
            return Err(redirect_refusal(verb));
        }
        Ok(())
    }

    fn assert_windows_spelling(&self, target: &str) -> Result<(), SponsoredFsError> {
        let relative = path_relative(Path::new(&self.canonical_root), Path::new(target));
        let relative = relative.to_string_lossy();
        if relative.starts_with("..") || Path::new(relative.as_ref()).is_absolute() {
            return Ok(());
        }
        for part in relative.split(['/', '\\']).filter(|part| !part.is_empty()) {
            if let Some(refusal) = sponsored_windows_segment_refusal(part) {
                return Err(SponsoredFsError::coded("EINVAL", refusal));
            }
        }
        Ok(())
    }

    fn rename_in_directory(
        &self,
        from: &str,
        to: &str,
        logical: &str,
    ) -> Result<(), SponsoredFsError> {
        let mut attempt: u32 = 0;
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let transient = self.pinning == SponsoredDirectoryPinning::Lstat
                        && matches!(code_of(&error), Some("EPERM" | "EACCES" | "EBUSY"));
                    if !transient || attempt >= 4 {
                        return Err(self.logical_error(&error, SponsoredFsVerb::Write, logical));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(
                        25 * u64::from(attempt + 1),
                    ));
                    attempt += 1;
                }
            }
        }
    }

    fn logical_error(&self, error: &io::Error, verb: SponsoredFsVerb, logical: &str) -> SponsoredFsError {
        match code_of(error) {
            Some("ELOOP") => symlink_refusal(verb),
            None => SponsoredFsError::plain(error.to_string()),
            Some(code) => SponsoredFsError::coded(
                code,
                format!("{code}: could not {} '{logical}'", verb.as_str()),
            ),
        }
    }

    fn pin_path(&self, fd: i32, identity: (u64, u64)) -> String {
        match self.pinning {
            SponsoredDirectoryPinning::ProcFd => format!("/proc/self/fd/{fd}"),
            _ => format!("/.vol/{}/{}", identity.0, identity.1),
        }
    }

    fn pinned_anchor(
        &self,
        handle: File,
        logical: &str,
        expected: Option<(u64, u64)>,
    ) -> Result<DirectoryAnchor, SponsoredFsError> {
        use std::os::unix::io::AsRawFd;
        let opened = handle.metadata().map_err(from_io)?;
        if !opened.is_dir() {
            return Err(SponsoredFsError::coded(
                "ENOTDIR",
                format!("ENOTDIR: '{logical}' is not a directory"),
            ));
        }
        let identity = (opened.dev(), opened.ino());
        if let Some(expected) = expected
            && identity != expected
        {
            return Err(SponsoredFsError::plain(
                "A sponsored run’s worktree was replaced while it ran.",
            ));
        }
        let self_path = self.pin_path(handle.as_raw_fd(), identity);
        let proof_key = match self.pinning {
            SponsoredDirectoryPinning::ProcFd => "proc".to_string(),
            _ => format!("vol:{}", identity.0),
        };
        let need_proof = self
            .proven_pins
            .lock()
            .map(|pins| !pins.contains(&proof_key))
            .unwrap_or(true);
        if need_proof {
            let named = fs::metadata(&self_path).ok();
            let matches = named
                .as_ref()
                .map(|stat| (stat.dev(), stat.ino()) == identity)
                .unwrap_or(false);
            if !matches {
                return Err(unsupported());
            }
            if let Ok(mut pins) = self.proven_pins.lock() {
                pins.insert(proof_key);
            }
        }
        Ok(DirectoryAnchor {
            logical: logical.to_string(),
            self_path: self_path.clone(),
            child_prefix: format!("{self_path}/"),
            native: None,
            _handle: Some(handle),
        })
    }

    fn path_anchor(&self, directory: &str, native: Option<String>) -> DirectoryAnchor {
        DirectoryAnchor {
            logical: directory.to_string(),
            self_path: directory.to_string(),
            child_prefix: format!("{directory}/"),
            native,
            _handle: None,
        }
    }

    fn open_root(&self, verb: SponsoredFsVerb) -> Result<DirectoryAnchor, SponsoredFsError> {
        if self.pinning == SponsoredDirectoryPinning::Lstat {
            let stat = fs::symlink_metadata(&self.canonical_root).map_err(from_io)?;
            if stat.file_type().is_symlink() {
                return Err(symlink_refusal(verb));
            }
            if (stat.dev(), stat.ino()) != self.root_identity {
                return Err(SponsoredFsError::plain(
                    "A sponsored run’s worktree was replaced while it ran.",
                ));
            }
            let native_root = self.native_root.as_deref().ok_or_else(|| {
                SponsoredFsError::plain("A sponsored run requires a worktree directory.")
            })?;
            self.assert_windows_in_place(
                &self.canonical_root,
                native_root,
                verb,
                &self.canonical_root,
            )?;
            return Ok(self.path_anchor(&self.canonical_root, Some(native_root.to_string())));
        }
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags(dir_flags())
            .open(&self.canonical_root)
            .map_err(|error| self.logical_error(&error, verb, &self.canonical_root))?;
        self.pinned_anchor(handle, &self.canonical_root, Some(self.root_identity))
    }

    fn descend(
        &self,
        parent: &DirectoryAnchor,
        name: &str,
        create: bool,
        verb: SponsoredFsVerb,
    ) -> Result<DirectoryAnchor, SponsoredFsError> {
        let logical = format!("{}/{}", parent.logical, name);
        let target = parent.child(name);
        if create
            && let Err(error) = fs::create_dir(&target)
            && code_of(&error) != Some("EEXIST")
        {
            return Err(self.logical_error(&error, verb, &logical));
        }
        if self.pinning == SponsoredDirectoryPinning::Lstat {
            let stat = fs::symlink_metadata(&target)
                .map_err(|error| self.logical_error(&error, verb, &logical))?;
            if stat.file_type().is_symlink() {
                return Err(symlink_refusal(verb));
            }
            if !stat.is_dir() {
                return Err(SponsoredFsError::coded(
                    "ENOTDIR",
                    format!("ENOTDIR: '{logical}' is not a directory"),
                ));
            }
            let native = parent.native.as_deref().map(|native| join_windows_child(native, name));
            let Some(native) = native else {
                return Err(SponsoredFsError::plain(
                    "A sponsored run requires a worktree directory.",
                ));
            };
            self.assert_windows_in_place(&target, &native, verb, &logical)?;
            return Ok(self.path_anchor(&target, Some(native)));
        }
        let handle = match OpenOptions::new()
            .read(true)
            .custom_flags(dir_flags())
            .open(&target)
        {
            Ok(handle) => handle,
            Err(error) => {
                if code_of(&error) == Some("ENOTDIR")
                    && fs::symlink_metadata(&target)
                        .map(|stat| stat.file_type().is_symlink())
                        .unwrap_or(false)
                {
                    return Err(symlink_refusal(verb));
                }
                return Err(self.logical_error(&error, verb, &logical));
            }
        };
        self.pinned_anchor(handle, &logical, None)
    }

    fn with_directory<T>(
        &self,
        parts: &[String],
        create: bool,
        verb: SponsoredFsVerb,
        operation: impl FnOnce(&DirectoryAnchor) -> Result<T, SponsoredFsError>,
    ) -> Result<T, SponsoredFsError> {
        let mut anchor = self.open_root(verb)?;
        self.race("pinned", &anchor.logical);
        for part in parts {
            let next = self.descend(&anchor, part, create, verb)?;
            anchor = next;
            self.race("pinned", &anchor.logical);
        }
        let result = operation(&anchor);
        drop(anchor);
        result
    }

    fn open_leaf(
        &self,
        anchor: &DirectoryAnchor,
        leaf: &str,
        read: bool,
        write_new: bool,
        verb: SponsoredFsVerb,
        mode: Option<u32>,
    ) -> Result<File, SponsoredFsError> {
        let logical = format!("{}/{}", anchor.logical, leaf);
        if self.pinning == SponsoredDirectoryPinning::Lstat
            && let Ok(stat) = fs::symlink_metadata(anchor.child(leaf))
        {
            if stat.file_type().is_symlink() {
                return Err(symlink_refusal(verb));
            }
            if let Some(native) = anchor.native.as_deref() {
                let expected = join_windows_child(native, leaf);
                self.assert_windows_in_place(&anchor.child(leaf), &expected, verb, &logical)?;
            }
        }
        let mut options = OpenOptions::new();
        if read {
            options.read(true);
        }
        if write_new {
            options.write(true).create_new(true);
        }
        if let Some(mode) = mode {
            options.mode(mode);
        }
        options.custom_flags(leaf_flags());
        let _ = &anchor.native;
        options
            .open(anchor.child(leaf))
            .map_err(|error| self.logical_error(&error, verb, &logical))
    }

    fn lstat_leaf(
        &self,
        anchor: &DirectoryAnchor,
        leaf: &str,
        verb: SponsoredFsVerb,
    ) -> Result<fs::Metadata, SponsoredFsError> {
        let logical = format!("{}/{}", anchor.logical, leaf);
        let stat = fs::symlink_metadata(anchor.child(leaf))
            .map_err(|error| self.logical_error(&error, verb, &logical))?;
        if stat.file_type().is_symlink() {
            return Err(symlink_refusal(verb));
        }
        if self.pinning == SponsoredDirectoryPinning::Lstat
            && let Some(native) = anchor.native.as_deref()
        {
            let expected = join_windows_child(native, leaf);
            self.assert_windows_in_place(&anchor.child(leaf), &expected, verb, &logical)?;
        }
        Ok(stat)
    }

    fn assert_writable_class(&self, resolved: &str) -> Result<(), SponsoredFsError> {
        let relative = path_relative(Path::new(&self.canonical_root), Path::new(resolved));
        if relative.as_os_str().is_empty() {
            return Ok(());
        }
        let mut candidates = vec![relative.to_string_lossy().replace('\\', "/")];
        if self.pinning == SponsoredDirectoryPinning::Lstat {
            let Some(native_root) = self.native_root.as_deref() else {
                return Err(redirect_refusal(SponsoredFsVerb::Write));
            };
            let Some(native) = windows_native_relative(native_root, resolved) else {
                return Err(redirect_refusal(SponsoredFsVerb::Write));
            };
            if !native.is_empty() {
                candidates.push(native.replace('\\', "/"));
            }
        }
        for candidate in candidates {
            if let SponsoredPathDecision::Denied { message, .. } =
                evaluate_sponsored_write_path(Some(&candidate), &self.canonical_root)
            {
                return Err(SponsoredFsError::coded("EACCES", message));
            }
        }
        Ok(())
    }

    fn checked(
        &self,
        requested: Option<&str>,
        verb: SponsoredFsVerb,
        allow_missing: bool,
    ) -> Result<String, SponsoredFsError> {
        if self.pinning == SponsoredDirectoryPinning::Lstat
            && let Some(requested) = requested
        {
            let spelled = Path::new(&self.canonical_root).join(requested);
            self.assert_windows_spelling(&spelled.to_string_lossy())?;
        }
        let resolved = rooted_path(&self.workspace_root, requested, verb, allow_missing)?;
        if self.pinning == SponsoredDirectoryPinning::Lstat {
            self.assert_windows_spelling(&resolved)?;
        }
        self.race("checked", &resolved);
        Ok(resolved)
    }

    pub fn mkdir(&self, requested: Option<&str>, recursive: bool) -> Result<(), SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::Write, true)?;
        self.assert_writable_class(&resolved)?;
        let parts = segments(&self.canonical_root, &resolved)?;
        if !recursive {
            let mut parent_parts = parts.clone();
            let Some(leaf) = parent_parts.pop() else {
                return Ok(());
            };
            self.with_directory(&parent_parts, false, SponsoredFsVerb::Write, |anchor| {
                let target = anchor.child(&leaf);
                fs::create_dir(&target)
                    .map_err(|error| self.logical_error(&error, SponsoredFsVerb::Write, &resolved))
            })?;
        } else {
            self.with_directory(&parts, true, SponsoredFsVerb::Write, |_| Ok(()))?;
        }
        Ok(())
    }

    pub fn read_dir(&self, requested: Option<&str>) -> Result<Vec<SponsoredDirEntry>, SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::ReadFiles, false)?;
        let parts = segments(&self.canonical_root, &resolved)?;
        let entries = self.with_directory(
            &parts,
            false,
            SponsoredFsVerb::ReadFiles,
            |anchor| {
                let read = fs::read_dir(&anchor.self_path).map_err(|error| {
                    self.logical_error(&error, SponsoredFsVerb::ReadFiles, &resolved)
                })?;
                let mut out = Vec::new();
                for entry in read {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            return Err(self.logical_error(
                                &error,
                                SponsoredFsVerb::ReadFiles,
                                &resolved,
                            ));
                        }
                    };
                    let name = entry.file_name().to_string_lossy().to_string();
                    let file_type = entry.file_type().ok();
                    out.push(SponsoredDirEntry {
                        name,
                        path: resolved.clone(),
                        is_dir: file_type.as_ref().is_some_and(|kind| kind.is_dir()),
                        is_file: file_type.as_ref().is_some_and(|kind| kind.is_file()),
                        is_symlink: file_type.as_ref().is_some_and(|kind| kind.is_symlink()),
                        is_block_device: file_type
                            .as_ref()
                            .is_some_and(|kind| kind.is_block_device()),
                        is_char_device: file_type
                            .as_ref()
                            .is_some_and(|kind| kind.is_char_device()),
                        is_fifo: file_type.as_ref().is_some_and(|kind| kind.is_fifo()),
                        is_socket: file_type.as_ref().is_some_and(|kind| kind.is_socket()),
                    });
                }
                Ok(out)
            },
        )?;
        Ok(entries)
    }

    pub fn read_file(&self, requested: Option<&str>) -> Result<Vec<u8>, SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::ReadFiles, false)?;
        let mut parts = segments(&self.canonical_root, &resolved)?;
        let Some(leaf) = parts.pop() else {
            return Err(SponsoredFsError::coded(
                "EISDIR",
                "EISDIR: a sponsored run cannot read a directory as a file",
            ));
        };
        self.with_directory(&parts, false, SponsoredFsVerb::ReadFiles, |anchor| {
            let mut file = self.open_leaf(
                anchor,
                &leaf,
                true,
                false,
                SponsoredFsVerb::ReadFiles,
                None,
            )?;
            let stat = file.metadata().map_err(from_io)?;
            if stat.is_dir() {
                return Err(SponsoredFsError::coded(
                    "EISDIR",
                    format!("EISDIR: '{resolved}' is a directory"),
                ));
            }
            if !stat.is_file() {
                return Err(SponsoredFsError::coded(
                    "EINVAL",
                    "A sponsored run may only read regular files in its worktree.",
                ));
            }
            let mut output = Vec::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = file.read(&mut buffer).map_err(from_io)?;
                if count == 0 {
                    break;
                }
                if output.len() + count > READ_LIMIT_BYTES {
                    return Err(SponsoredFsError::coded(
                        "EFBIG",
                        "A sponsored run may not read a file larger than 16 MiB.",
                    ));
                }
                output.extend_from_slice(&buffer[..count]);
            }
            Ok(output)
        })
    }

    pub fn stat(&self, requested: Option<&str>) -> Result<SponsoredFileStat, SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::ReadFiles, false)?;
        let mut parts = segments(&self.canonical_root, &resolved)?;
        let leaf = parts.pop();
        self.with_directory(&parts, false, SponsoredFsVerb::ReadFiles, |anchor| {
            let metadata = match &leaf {
                Some(leaf) => self.lstat_leaf(anchor, leaf, SponsoredFsVerb::ReadFiles)?,
                None => {
                    if self.pinning == SponsoredDirectoryPinning::Lstat {
                        fs::symlink_metadata(&anchor.self_path).map_err(from_io)?
                    } else {
                        fs::metadata(&anchor.self_path).map_err(from_io)?
                    }
                }
            };
            Ok(SponsoredFileStat {
                is_directory: metadata.is_dir(),
                is_file: metadata.is_file(),
                is_symlink: metadata.file_type().is_symlink(),
                mode: metadata.permissions().mode(),
                len: metadata.len(),
                dev: metadata.dev(),
                ino: metadata.ino(),
            })
        })
    }

    pub fn unlink(&self, requested: Option<&str>) -> Result<(), SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::Write, false)?;
        self.assert_writable_class(&resolved)?;
        let mut parts = segments(&self.canonical_root, &resolved)?;
        let Some(leaf) = parts.pop() else {
            return Err(SponsoredFsError::plain(
                "A sponsored run cannot remove its worktree root.",
            ));
        };
        self.with_directory(&parts, false, SponsoredFsVerb::Write, |anchor| {
            self.lstat_leaf(anchor, &leaf, SponsoredFsVerb::Write)?;
            fs::remove_file(anchor.child(&leaf))
                .map_err(|error| self.logical_error(&error, SponsoredFsVerb::Write, &resolved))
        })
    }

    pub fn write_file(&self, requested: Option<&str>, data: &[u8]) -> Result<(), SponsoredFsError> {
        let resolved = self.checked(requested, SponsoredFsVerb::Write, true)?;
        self.assert_writable_class(&resolved)?;
        let mut parts = segments(&self.canonical_root, &resolved)?;
        let Some(leaf) = parts.pop() else {
            return Err(SponsoredFsError::plain(
                "A sponsored run cannot replace its worktree root.",
            ));
        };
        self.with_directory(&parts, true, SponsoredFsVerb::Write, |anchor| {
            let existing = match self.lstat_leaf(anchor, &leaf, SponsoredFsVerb::Write) {
                Ok(stat) => Some(stat),
                Err(error) if error.code.as_deref() == Some("ENOENT") => None,
                Err(error) => return Err(error),
            };
            if let Some(stat) = &existing {
                if stat.is_dir() {
                    return Err(SponsoredFsError::coded(
                        "EISDIR",
                        format!("EISDIR: '{resolved}' is a directory"),
                    ));
                }
                if !stat.is_file() {
                    return Err(SponsoredFsError::coded(
                        "EINVAL",
                        "A sponsored run may only write regular files in its worktree.",
                    ));
                }
            }
            let mode = existing
                .as_ref()
                .map(|stat| stat.permissions().mode() & 0o777)
                .unwrap_or(0o666);
            let staged = staging_name();
            let mut file = self.open_leaf(
                anchor,
                &staged,
                false,
                true,
                SponsoredFsVerb::Write,
                Some(mode),
            )?;
            let write_result = {
                if existing.is_some() {
                    let _ = file.set_permissions(fs::Permissions::from_mode(mode));
                }
                file.write_all(data).map_err(from_io)
            };
            drop(file);
            if let Err(error) = write_result {
                let _ = fs::remove_file(anchor.child(&staged));
                return Err(error);
            }
            if let Err(error) = self.rename_in_directory(
                &anchor.child(&staged),
                &anchor.child(&leaf),
                &resolved,
            ) {
                let _ = fs::remove_file(anchor.child(&staged));
                return Err(error);
            }
            Ok(())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredDirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub is_block_device: bool,
    pub is_char_device: bool,
    pub is_fifo: bool,
    pub is_socket: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredFileStat {
    pub is_directory: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub mode: u32,
    pub len: u64,
    pub dev: u64,
    pub ino: u64,
}

/// Whether the sponsored file tools can work in `workspace_root` on this host.
pub fn probe_sponsored_file_layer(
    workspace_root: &str,
    platform: &str,
) -> SponsoredFileLayerSupport {
    let Some(pinning) = sponsored_directory_pinning(platform) else {
        return SponsoredFileLayerSupport::Unavailable {
            reason: "no-pin-mechanism",
        };
    };
    let Ok(root) = fs::canonicalize(workspace_root) else {
        return SponsoredFileLayerSupport::Unavailable {
            reason: "worktree-unreadable",
        };
    };
    if pinning == SponsoredDirectoryPinning::Lstat {
        if windows_native_path(&root).is_err() {
            return SponsoredFileLayerSupport::Unavailable {
                reason: "worktree-unreadable",
            };
        }
        return SponsoredFileLayerSupport::Available { pinning };
    }
    let Ok(handle) = OpenOptions::new()
        .read(true)
        .custom_flags(dir_flags())
        .open(&root)
    else {
        return SponsoredFileLayerSupport::Unavailable {
            reason: "worktree-unreadable",
        };
    };
    let Ok(opened) = handle.metadata() else {
        return SponsoredFileLayerSupport::Unavailable {
            reason: "worktree-unreadable",
        };
    };
    let identity = (opened.dev(), opened.ino());
    let pin_path = match pinning {
        SponsoredDirectoryPinning::ProcFd => {
            use std::os::unix::io::AsRawFd;
            format!("/proc/self/fd/{}", handle.as_raw_fd())
        }
        _ => format!("/.vol/{}/{}", identity.0, identity.1),
    };
    match fs::metadata(&pin_path) {
        Ok(named) if (named.dev(), named.ino()) == identity => {
            SponsoredFileLayerSupport::Available { pinning }
        }
        _ => SponsoredFileLayerSupport::Unavailable {
            reason: "volume-cannot-pin",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinning_is_per_platform() {
        assert_eq!(sponsored_directory_pinning("linux"), Some(SponsoredDirectoryPinning::ProcFd));
        assert_eq!(sponsored_directory_pinning("darwin"), Some(SponsoredDirectoryPinning::Volfs));
        assert_eq!(sponsored_directory_pinning("win32"), Some(SponsoredDirectoryPinning::Lstat));
        assert_eq!(sponsored_directory_pinning("freebsd"), None);
        assert_eq!(
            probe_sponsored_file_layer("/tmp/does-not-exist", "freebsd"),
            SponsoredFileLayerSupport::Unavailable {
                reason: "no-pin-mechanism"
            }
        );
    }
}
