//! The capability probe's git questions, with `ls-files` remembered.
//! Ported from `cli/src/utils/sponsored-git-probe-cache.ts`.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sponsored_git::GitResult;

pub const TRACKED_TTL_MS: u64 = 10 * 60_000;
const RACY_MS: u64 = 2_000;
const MAX_ROOTS: usize = 16;

pub type NowFn = Box<dyn Fn() -> u64 + Send + Sync>;

#[derive(Debug, Clone)]
pub struct GitProbes {
    pub inside: GitResult,
    pub remote: GitResult,
    pub tracked: GitResult,
    pub head: GitResult,
}

#[derive(Debug, Clone)]
struct Tracked {
    index_key: String,
    at: u64,
    result: GitResult,
}

#[derive(Debug)]
struct Entry {
    index_path: PathBuf,
    tracked: Option<Tracked>,
}

pub struct TrackedFilesCache {
    ttl_ms: u64,
    now: NowFn,
    roots: HashMap<PathBuf, Entry>,
    order: VecDeque<PathBuf>,
}

pub fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl TrackedFilesCache {
    pub fn new(ttl_ms: u64, now: NowFn) -> Self {
        Self {
            ttl_ms,
            now,
            roots: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn default_cache() -> Self {
        Self::new(TRACKED_TTL_MS, Box::new(current_time_millis))
    }

    pub fn now_millis(&self) -> u64 {
        (self.now)()
    }

    pub fn index_path(&self, root: &Path) -> Option<PathBuf> {
        self.roots.get(root).map(|entry| entry.index_path.clone())
    }

    fn drop_root(&mut self, root: &Path) {
        self.roots.remove(root);
        self.order.retain(|key| key != root);
    }

    fn upsert(&mut self, root: &Path, index_path: &Path) -> &mut Entry {
        self.order.retain(|key| key != root);
        self.order.push_back(root.to_path_buf());
        if !self.roots.contains_key(root) {
            self.roots.insert(
                root.to_path_buf(),
                Entry {
                    index_path: index_path.to_path_buf(),
                    tracked: None,
                },
            );
        }
        let entry = self.roots.get_mut(root).expect("root entry");
        if entry.index_path != index_path {
            entry.index_path = index_path.to_path_buf();
            entry.tracked = None;
        }
        while self.roots.len() > MAX_ROOTS {
            if let Some(oldest) = self.order.pop_front() {
                self.roots.remove(&oldest);
            } else {
                break;
            }
        }
        self.roots.get_mut(root).expect("root entry")
    }

    pub fn remember_index_path(&mut self, root: &Path, path: Option<&Path>) {
        match path {
            None => self.drop_root(root),
            Some(path) => {
                self.upsert(root, path);
            }
        }
    }

    pub fn tracked(
        &mut self,
        root: &Path,
        index_path: &Path,
        index_key: &str,
        run: impl FnOnce() -> GitResult,
    ) -> (GitResult, bool) {
        let ttl = self.ttl_ms;
        let now = (self.now)();
        self.upsert(root, index_path);
        if let Some(entry) = self.roots.get_mut(root)
            && let Some(kept) = &entry.tracked
        {
            if kept.index_key == index_key && now.saturating_sub(kept.at) < ttl {
                return (kept.result.clone(), true);
            }
            entry.tracked = None;
        }
        let result = run();
        if result.exit_code == 0 {
            let at = (self.now)();
            if let Some(entry) = self.roots.get_mut(root) {
                entry.tracked = Some(Tracked {
                    index_key: index_key.to_string(),
                    at,
                    result: result.clone(),
                });
            }
        }
        (result, false)
    }
}

pub fn shared_tracked_files_cache() -> &'static Mutex<TrackedFilesCache> {
    static SHARED: OnceLock<Mutex<TrackedFilesCache>> = OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(TrackedFilesCache::default_cache()))
}

fn resolve_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// The index file's identity, or null when it is missing or too new to trust.
pub fn index_key(path: &Path, now: u64) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (mtime_ms, ctime_ms, inode, size) = {
        use std::os::unix::fs::MetadataExt;
        let mtime_ms = metadata.mtime() as u64 * 1000 + metadata.mtime_nsec() as u64 / 1_000_000;
        let ctime_ms = metadata.ctime() as u64 * 1000 + metadata.ctime_nsec() as u64 / 1_000_000;
        (mtime_ms, ctime_ms, metadata.ino(), metadata.size())
    };
    #[cfg(not(unix))]
    let (mtime_ms, ctime_ms, inode, size) = {
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let created = metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(modified);
        (modified, created, 0u64, metadata.len())
    };
    let newest = mtime_ms.max(ctime_ms);
    if now < newest || now - newest < RACY_MS {
        return None;
    }
    Some(format!("{inode}:{size}:{mtime_ms}:{ctime_ms}"))
}

/// Read the four capability probe answers, caching `ls-files` by index key.
pub fn sponsored_git_probes(
    root_input: &Path,
    git: &dyn Fn(&[&str]) -> GitResult,
    mut cache: Option<&mut TrackedFilesCache>,
) -> GitProbes {
    let root = resolve_path(root_input);
    let root_str = root.to_string_lossy().to_string();
    let ls_files = || git(&["-C", &root_str, "ls-files"]);

    let mut keyed_path: Option<PathBuf> = None;
    let mut keyed_hit = false;
    let mut keyed_result: Option<GitResult> = None;
    if let Some(cache_ref) = cache.as_deref_mut() {
        let path = cache_ref
            .index_path(&root)
            .unwrap_or_else(|| root.join(".git").join("index"));
        let key = index_key(&path, cache_ref.now_millis());
        if let Some(key) = key {
            let (result, hit) = cache_ref.tracked(&root, &path, &key, ls_files);
            keyed_hit = hit;
            keyed_result = Some(result);
        }
        keyed_path = Some(path);
    }

    let mut inside_args: Vec<&str> = vec!["-C", &root_str, "rev-parse", "--is-inside-work-tree"];
    if cache.is_some() {
        inside_args.extend(["--git-path", "index"]);
    }
    let located = git(&inside_args);
    let remote = git(&["-C", &root_str, "remote", "get-url", "origin"]);
    let tracked = keyed_result.unwrap_or_else(ls_files);
    let head = git(&[
        "-C",
        &root_str,
        "rev-parse",
        "--verify",
        "--quiet",
        "HEAD^{commit}",
    ]);

    let mut lines = located.stdout.split('\n');
    let work_tree = lines.next().unwrap_or("");
    let git_path = lines.next();
    let inside = GitResult {
        exit_code: located.exit_code,
        stdout: format!("{work_tree}\n"),
        stderr: located.stderr.clone(),
    };
    let mut probes = GitProbes {
        inside,
        remote,
        tracked,
        head,
    };
    let Some(cache_ref) = cache else {
        return probes;
    };
    let inside_ok = located.exit_code == 0 && work_tree.trim() == "true";
    if !inside_ok {
        if located.exit_code == 0 || located.exit_code == 128 {
            cache_ref.remember_index_path(&root, None);
        }
        return probes;
    }
    let named = git_path
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|path| {
            let candidate = Path::new(path);
            if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                root.join(candidate)
            }
        });
    cache_ref.remember_index_path(&root, named.as_deref());
    if keyed_hit && named != keyed_path {
        let fresh = named
            .as_ref()
            .and_then(|path| {
                let key = index_key(path, cache_ref.now_millis())?;
                Some(cache_ref.tracked(&root, path, &key, ls_files).0)
            })
            .unwrap_or_else(ls_files);
        probes.tracked = fresh;
    }
    probes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn tracked_files_are_reused_until_index_changes() {
        let clock = Arc::new(AtomicU64::new(10_000));
        let now_clock = Arc::clone(&clock);
        let mut cache = TrackedFilesCache::new(1_000, Box::new(move || now_clock.load(Ordering::SeqCst)));
        let root = Path::new("/tmp/project");
        let index = root.join(".git").join("index");
        let clean = GitResult {
            exit_code: 0,
            stdout: "a\n".into(),
            stderr: String::new(),
        };
        let (_, hit) = cache.tracked(root, &index, "k1", || clean.clone());
        assert!(!hit);
        let (_, hit) = cache.tracked(root, &index, "k1", || clean.clone());
        assert!(hit);
        let (_, hit) = cache.tracked(root, &index, "k2", || clean.clone());
        assert!(!hit);
        clock.store(11_000, Ordering::SeqCst);
        let (_, hit) = cache.tracked(root, &index, "k2", || clean.clone());
        assert!(!hit);
    }

    #[test]
    fn missing_index_has_no_key() {
        assert!(index_key(Path::new("/nonexistent/freebuff-index-key"), 10_000).is_none());
    }
}
