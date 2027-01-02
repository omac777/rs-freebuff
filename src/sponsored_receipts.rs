//! A sponsored run's edit receipts, and the undo they make possible.
//!
//! Every file the run's own file tools write is snapshotted before and after,
//! and `/ads:undo` reverse-applies those snapshots. The same ledger decides the
//! verdict, the advertiser outcomes, and the undo.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config_dir::try_get_config_dir;
use crate::private_state::atomic_private_write;
use crate::sponsored_run_outcomes::{
    SPONSORED_DIFF_FILE_TEXT_CAP, SponsoredDiffFile, SponsoredOutcomeProcedure,
    declared_outcome_evidence, declared_outcomes, verify_outcomes,
};

/// Desktop's receipt cap.
pub const SPONSORED_SNAPSHOT_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// A file's contents at one moment. `None` means "did not exist".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsoredFileSnapshot {
    pub sha256: String,
    /// Base64, so a binary file restores byte for byte.
    pub bytes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredEditReceipt {
    /// Project-relative, forward slashes.
    pub path: String,
    /// Before the run first wrote it. Never updated by a later write.
    pub before: Option<SponsoredFileSnapshot>,
    /// After the run's last write to it.
    pub after: Option<SponsoredFileSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredReceiptLedger {
    pub run_id: String,
    pub proposal_id: String,
    pub advertiser_name: String,
    pub project_root: String,
    pub receipts: Vec<SponsoredEditReceipt>,
    /// Commands the run executed; their writes are not in `receipts`.
    pub shell_commands: u64,
    /// Set by a completed undo; a second one is a no-op.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undone_at: Option<i64>,
}

/// The fields an edit recorder starts with.
#[derive(Debug, Clone)]
pub struct SponsoredReceiptLedgerInit {
    pub run_id: String,
    pub proposal_id: String,
    pub advertiser_name: String,
    pub project_root: String,
}

pub trait SponsoredReceiptStore: Send + Sync {
    fn read(&self, run_id: &str) -> Option<String>;
    fn write(&self, run_id: &str, value: &str) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredReceiptRefusal(pub String);

impl fmt::Display for SponsoredReceiptRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SponsoredReceiptRefusal {}

fn snapshot_of(bytes: &[u8]) -> SponsoredFileSnapshot {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    SponsoredFileSnapshot {
        sha256: format!("{:x}", hasher.finalize()),
        bytes: BASE64.encode(bytes),
    }
}

/// Read a file for a receipt. Refuses anything the undo could not restore exactly.
pub fn read_sponsored_snapshot(
    absolute: &Path,
) -> Result<Option<SponsoredFileSnapshot>, SponsoredReceiptRefusal> {
    let stat = match std::fs::symlink_metadata(absolute) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SponsoredReceiptRefusal(error.to_string())),
    };
    if !stat.is_file() {
        return Err(SponsoredReceiptRefusal(format!(
            "Refusing to edit `{}`: sponsored runs may only edit regular files.",
            absolute.display()
        )));
    }
    if stat.len() > SPONSORED_SNAPSHOT_MAX_BYTES {
        return Err(SponsoredReceiptRefusal(format!(
            "Refusing to edit `{}`: sponsored runs may not edit files larger than 5 MB, because the change could not be undone.",
            absolute.display()
        )));
    }
    let bytes = std::fs::read(absolute).map_err(|error| SponsoredReceiptRefusal(error.to_string()))?;
    Ok(Some(snapshot_of(&bytes)))
}

fn same_snapshot(
    left: &Option<SponsoredFileSnapshot>,
    right: &Option<SponsoredFileSnapshot>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.sha256 == right.sha256,
        _ => false,
    }
}

fn normalize_absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Lexical relative path from `root` to `target`, with forward slashes.
fn relative_slash(root: &Path, target: &Path) -> String {
    let root = normalize_absolute(root);
    let target = normalize_absolute(target);
    let root_parts: Vec<Component<'_>> = root.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    let common = root_parts
        .iter()
        .zip(target_parts.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..root_parts.len() {
        parts.push("..".to_string());
    }
    for part in target_parts.iter().skip(common) {
        parts.push(part.as_os_str().to_string_lossy().to_string());
    }
    parts.join("/")
}

/// Records one run's edits. Constructed at the Accept and persisted after every write.
pub struct SponsoredEditRecorder {
    ledger: SponsoredReceiptLedger,
    store: Box<dyn SponsoredReceiptStore>,
}

impl SponsoredEditRecorder {
    pub fn new(
        init: SponsoredReceiptLedgerInit,
        store: Box<dyn SponsoredReceiptStore>,
    ) -> Result<Self, String> {
        let ledger = SponsoredReceiptLedger {
            run_id: init.run_id,
            proposal_id: init.proposal_id,
            advertiser_name: init.advertiser_name,
            project_root: init.project_root,
            receipts: Vec::new(),
            shell_commands: 0,
            undone_at: None,
        };
        let recorder = Self { ledger, store };
        recorder.persist()?;
        Ok(recorder)
    }

    pub fn run_id(&self) -> &str {
        &self.ledger.run_id
    }

    /// Run one file-tool write between its two snapshots.
    ///
    /// The before-image is taken only on the run's first write to a path, so a
    /// file edited five times is restored to what the user had.
    pub async fn around<T, Fut>(
        &mut self,
        requested_path: &str,
        write: impl FnOnce() -> Fut,
    ) -> Result<T, SponsoredReceiptRefusal>
    where
        Fut: Future<Output = T>,
    {
        let absolute = normalize_absolute(&Path::new(&self.ledger.project_root).join(requested_path));
        let relative = relative_slash(Path::new(&self.ledger.project_root), &absolute);
        let index = match self.ledger.receipts.iter().position(|entry| entry.path == relative) {
            Some(index) => index,
            None => {
                let before = read_sponsored_snapshot(&absolute)?;
                self.ledger.receipts.push(SponsoredEditReceipt {
                    path: relative,
                    before: before.clone(),
                    after: before,
                });
                self.ledger.receipts.len() - 1
            }
        };
        let result = write().await;
        self.ledger.receipts[index].after = read_sponsored_snapshot(&absolute).unwrap_or(None);
        let _ = self.persist();
        Ok(result)
    }

    pub fn note_shell_command(&mut self) -> Result<(), String> {
        self.ledger.shell_commands += 1;
        self.persist()
    }

    /// The receipts whose file actually differs from what the user had.
    pub fn changed(&self) -> Vec<SponsoredEditReceipt> {
        changed_receipts(&self.ledger)
    }

    pub fn snapshot(&self) -> SponsoredReceiptLedger {
        self.ledger.clone()
    }

    fn persist(&self) -> Result<(), String> {
        let value = serde_json::to_string(&self.ledger).map_err(|error| error.to_string())?;
        self.store.write(&self.ledger.run_id, &value)
    }
}

pub fn changed_receipts(ledger: &SponsoredReceiptLedger) -> Vec<SponsoredEditReceipt> {
    ledger
        .receipts
        .iter()
        .filter(|receipt| !same_snapshot(&receipt.before, &receipt.after))
        .cloned()
        .collect()
}

pub fn read_sponsored_ledger(
    store: &dyn SponsoredReceiptStore,
    run_id: &str,
) -> Option<SponsoredReceiptLedger> {
    let raw = store.read(run_id)?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if !value.get("receipts").is_some_and(|receipts| receipts.is_array()) {
        return None;
    }
    serde_json::from_value(value).ok()
}

fn decode(snapshot: &Option<SponsoredFileSnapshot>) -> Option<Vec<u8>> {
    snapshot
        .as_ref()
        .map(|snapshot| BASE64.decode(&snapshot.bytes).unwrap_or_default())
}

fn text_of(snapshot: &Option<SponsoredFileSnapshot>) -> Option<String> {
    let Some(bytes) = decode(snapshot) else {
        return Some(String::new());
    };
    let head = &bytes[..bytes.len().min(4096)];
    if head.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

fn split_lines_without_terminal_empty(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    body.split('\n').collect()
}

struct AddedSpans {
    added_text: String,
    added_spans: Option<Vec<String>>,
}

fn added_spans_from_receipt(receipt: &SponsoredEditReceipt) -> Option<AddedSpans> {
    let after = text_of(&receipt.after)?;
    let before = text_of(&receipt.before)?;
    let mut remaining: HashMap<String, usize> = HashMap::new();
    for line in split_lines_without_terminal_empty(&before) {
        *remaining.entry(line.to_string()).or_insert(0) += 1;
    }
    let mut added: Vec<&str> = Vec::new();
    let mut spans: Vec<String> = Vec::new();
    let mut current_span: Vec<&str> = Vec::new();
    let mut length = 0usize;
    let flush_span = |current_span: &mut Vec<&str>, spans: &mut Vec<String>| {
        if current_span.is_empty() {
            return;
        }
        spans.push(current_span.join("\n"));
        current_span.clear();
    };
    for line in split_lines_without_terminal_empty(&after) {
        let left = remaining.get(line).copied().unwrap_or(0);
        if left > 0 {
            remaining.insert(line.to_string(), left - 1);
            flush_span(&mut current_span, &mut spans);
            continue;
        }
        let separator = usize::from(!added.is_empty());
        if length + separator + line.chars().count() > SPONSORED_DIFF_FILE_TEXT_CAP {
            flush_span(&mut current_span, &mut spans);
            continue;
        }
        added.push(line);
        current_span.push(line);
        length += separator + line.chars().count();
    }
    flush_span(&mut current_span, &mut spans);
    Some(AddedSpans {
        added_text: added.join("\n"),
        added_spans: (spans.len() > 1).then_some(spans),
    })
}

pub fn added_lines(receipt: &SponsoredEditReceipt) -> Option<String> {
    added_spans_from_receipt(receipt).map(|spans| spans.added_text)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SponsoredOutcomesFromReceipts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcomes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome_files: Option<BTreeMap<String, Vec<String>>>,
}

/// The outcomes this run proved, read from its receipts like Desktop does.
pub fn sponsored_outcomes_from_receipts(
    procedure: &str,
    receipts: &[SponsoredEditReceipt],
) -> SponsoredOutcomesFromReceipts {
    let allowed = declared_outcomes(Some(SponsoredOutcomeProcedure::Text(procedure)));
    if allowed.is_empty() {
        return SponsoredOutcomesFromReceipts::default();
    }
    let mut diff: Vec<SponsoredDiffFile> = Vec::new();
    for receipt in receipts {
        if receipt.after.is_none() {
            continue;
        }
        let Some(spans) = added_spans_from_receipt(receipt) else {
            continue;
        };
        let mut file = SponsoredDiffFile::new(receipt.path.clone(), spans.added_text);
        file.added_spans = spans.added_spans;
        diff.push(file);
    }
    if diff.is_empty() {
        return SponsoredOutcomesFromReceipts::default();
    }
    let declared_names: Vec<&str> = allowed.iter().map(|outcome| outcome.as_str()).collect();
    let evidence = declared_outcome_evidence(Some(procedure));
    let verified = verify_outcomes(&diff, &declared_names, Some(&evidence));
    let outcomes: Vec<String> = verified
        .iter()
        .map(|entry| entry.outcome.as_str().to_string())
        .collect();
    let outcome_files = if verified.is_empty() {
        None
    } else {
        Some(
            verified
                .iter()
                .map(|entry| (entry.outcome.as_str().to_string(), entry.files.clone()))
                .collect(),
        )
    };
    SponsoredOutcomesFromReceipts {
        outcomes: Some(outcomes),
        outcome_files,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredUndoResult {
    pub restored: Vec<String>,
    /// Changed since the run, so left alone.
    pub skipped: Vec<String>,
    pub already_undone: bool,
    /// The run used the shell, whose writes no receipt covers.
    pub shell_commands: u64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Reverse-apply a run's receipts, skipping rather than clobbering.
pub fn undo_sponsored_receipts(
    ledger: &SponsoredReceiptLedger,
    store: &dyn SponsoredReceiptStore,
) -> Result<SponsoredUndoResult, String> {
    if ledger.undone_at.is_some() {
        return Ok(SponsoredUndoResult {
            restored: Vec::new(),
            skipped: Vec::new(),
            already_undone: true,
            shell_commands: ledger.shell_commands,
        });
    }
    let mut restored: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut changed = changed_receipts(ledger);
    changed.reverse();
    for receipt in &changed {
        let absolute = normalize_absolute(&Path::new(&ledger.project_root).join(&receipt.path));
        let Ok(current) = read_sponsored_snapshot(&absolute) else {
            skipped.push(receipt.path.clone());
            continue;
        };
        if same_snapshot(&current, &receipt.before) {
            restored.push(receipt.path.clone());
            continue;
        }
        if !same_snapshot(&current, &receipt.after) {
            skipped.push(receipt.path.clone());
            continue;
        }
        let before = decode(&receipt.before);
        let write_result = match before {
            None => std::fs::remove_file(&absolute),
            Some(bytes) => {
                if let Some(parent) = absolute.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::write(&absolute, bytes)
            }
        };
        match write_result {
            Ok(()) => restored.push(receipt.path.clone()),
            Err(_) => skipped.push(receipt.path.clone()),
        }
    }
    let restored_paths: Vec<String> = restored.clone();
    let next = if skipped.is_empty() {
        SponsoredReceiptLedger {
            undone_at: Some(now_ms()),
            ..ledger.clone()
        }
    } else {
        SponsoredReceiptLedger {
            receipts: ledger
                .receipts
                .iter()
                .map(|receipt| {
                    if restored_paths.iter().any(|path| path == &receipt.path) {
                        SponsoredEditReceipt {
                            path: receipt.path.clone(),
                            before: receipt.before.clone(),
                            after: receipt.before.clone(),
                        }
                    } else {
                        receipt.clone()
                    }
                })
                .collect(),
            ..ledger.clone()
        }
    };
    let value = serde_json::to_string(&next).map_err(|error| error.to_string())?;
    store.write(&ledger.run_id, &value)?;
    restored.reverse();
    skipped.reverse();
    Ok(SponsoredUndoResult {
        restored,
        skipped,
        already_undone: false,
        shell_commands: ledger.shell_commands,
    })
}

/// The default store: private application state, never the checkout.
#[derive(Debug, Clone)]
pub struct SponsoredReceiptFileStore {
    directory: PathBuf,
}

impl SponsoredReceiptFileStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    pub fn default_store() -> Result<Self, String> {
        let config = try_get_config_dir()?;
        Ok(Self::new(config.join("sponsored-receipts")))
    }

    fn file(&self, run_id: &str) -> Result<PathBuf, String> {
        if !is_valid_sponsored_run_id(run_id) {
            return Err("Invalid sponsored run id.".to_string());
        }
        Ok(self.directory.join(format!("{run_id}.json")))
    }
}

fn is_valid_sponsored_run_id(run_id: &str) -> bool {
    run_id.len() == 36
        && run_id
            .chars()
            .all(|character| character.is_ascii_hexdigit() || character == '-')
}

impl SponsoredReceiptStore for SponsoredReceiptFileStore {
    fn read(&self, run_id: &str) -> Option<String> {
        let file = self.file(run_id).ok()?;
        std::fs::read_to_string(file).ok()
    }

    fn write(&self, run_id: &str, value: &str) -> Result<(), String> {
        let target = self.file(run_id)?;
        atomic_private_write(&self.directory, run_id, &target, value)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MemoryStore {
        files: Arc<Mutex<HashMap<String, String>>>,
    }

    impl SponsoredReceiptStore for MemoryStore {
        fn read(&self, run_id: &str) -> Option<String> {
            self.files.lock().expect("memory store").get(run_id).cloned()
        }

        fn write(&self, run_id: &str, value: &str) -> Result<(), String> {
            self.files
                .lock()
                .expect("memory store")
                .insert(run_id.to_string(), value.to_string());
            Ok(())
        }
    }

    fn snapshot(text: &str) -> Option<SponsoredFileSnapshot> {
        Some(snapshot_of(text.as_bytes()))
    }

    fn init(root: &str) -> SponsoredReceiptLedgerInit {
        SponsoredReceiptLedgerInit {
            run_id: "11111111-2222-3333-4444-555555555555".to_string(),
            proposal_id: "proposal-1".to_string(),
            advertiser_name: "Acme".to_string(),
            project_root: root.to_string(),
        }
    }

    #[test]
    fn added_lines_uses_multiset_difference() {
        let receipt = SponsoredEditReceipt {
            path: "src/a.ts".to_string(),
            before: snapshot("a\nb\n"),
            after: snapshot("a\nc\nc\nb\n"),
        };
        let lines = added_lines(&receipt);
        assert_eq!(lines.as_deref(), Some("c\nc"));
        let spans = added_spans_from_receipt(&receipt).unwrap();
        assert_eq!(spans.added_spans, None);
    }

    #[test]
    fn added_lines_skips_binary_files() {
        let receipt = SponsoredEditReceipt {
            path: "a.bin".to_string(),
            before: snapshot("text"),
            after: Some(snapshot_of(&[0u8, 1, 2])),
        };
        assert_eq!(added_lines(&receipt), None);
    }

    #[test]
    fn outcomes_read_from_receipts() {
        let procedure = "outcomes: api_key_issued\nCreate an API key in `.env`.\n";
        let receipt = SponsoredEditReceipt {
            path: ".env".to_string(),
            before: None,
            after: snapshot("ACME_API_KEY=123\n"),
        };
        let result = sponsored_outcomes_from_receipts(procedure, &[receipt]);
        assert_eq!(result.outcomes, Some(vec!["api_key_issued".to_string()]));
        assert!(result
            .outcome_files
            .as_ref()
            .unwrap()
            .get("api_key_issued")
            .unwrap()
            .iter()
            .any(|path| path == ".env"));
    }

    #[test]
    fn undo_restores_and_skips_changed_files() {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-receipts-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "after").unwrap();
        let ledger = SponsoredReceiptLedger {
            run_id: "11111111-2222-3333-4444-555555555555".to_string(),
            proposal_id: "proposal-1".to_string(),
            advertiser_name: "Acme".to_string(),
            project_root: dir.to_string_lossy().to_string(),
            receipts: vec![SponsoredEditReceipt {
                path: "a.txt".to_string(),
                before: snapshot("before"),
                after: snapshot("after"),
            }],
            shell_commands: 2,
            undone_at: None,
        };
        let store = MemoryStore::default();
        let result = undo_sponsored_receipts(&ledger, &store).unwrap();
        assert_eq!(result.restored, vec!["a.txt".to_string()]);
        assert!(!result.already_undone);
        assert_eq!(result.shell_commands, 2);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
        let stored = read_sponsored_ledger(&store, &ledger.run_id).unwrap();
        assert!(stored.undone_at.is_some());
        let second = undo_sponsored_receipts(&stored, &store).unwrap();
        assert!(second.already_undone);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_skips_file_changed_since_run() {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-receipts-skip-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "user edit").unwrap();
        let ledger = SponsoredReceiptLedger {
            run_id: "11111111-2222-3333-4444-555555555555".to_string(),
            proposal_id: "proposal-1".to_string(),
            advertiser_name: "Acme".to_string(),
            project_root: dir.to_string_lossy().to_string(),
            receipts: vec![SponsoredEditReceipt {
                path: "a.txt".to_string(),
                before: snapshot("before"),
                after: snapshot("after"),
            }],
            shell_commands: 0,
            undone_at: None,
        };
        let store = MemoryStore::default();
        let result = undo_sponsored_receipts(&ledger, &store).unwrap();
        assert!(result.restored.is_empty());
        assert_eq!(result.skipped, vec!["a.txt".to_string()]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "user edit");
        assert!(read_sponsored_ledger(&store, &ledger.run_id)
            .unwrap()
            .undone_at
            .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recorder_tracks_first_before_and_latest_after() {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-recorder-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = MemoryStore::default();
        let mut recorder =
            SponsoredEditRecorder::new(init(&dir.to_string_lossy()), Box::new(store.clone()))
                .unwrap();
        let file = dir.join("a.txt");
        recorder
            .around("a.txt", || async {
                std::fs::write(&file, "one").unwrap();
            })
            .await
            .unwrap();
        recorder
            .around("a.txt", || async {
                std::fs::write(&file, "two").unwrap();
            })
            .await
            .unwrap();
        let ledger = recorder.snapshot();
        assert_eq!(ledger.receipts.len(), 1);
        assert!(ledger.receipts[0].before.is_none());
        assert_eq!(
            ledger.receipts[0].after.as_ref().unwrap().bytes,
            BASE64.encode(b"two")
        );
        assert_eq!(recorder.changed().len(), 1);
        recorder.note_shell_command().unwrap();
        assert_eq!(recorder.snapshot().shell_commands, 1);
        let read = read_sponsored_ledger(&store, recorder.run_id()).unwrap();
        assert_eq!(read.receipts.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_directory_and_invalid_run_id() {
        let dir = std::env::temp_dir();
        assert!(read_sponsored_snapshot(&dir).is_err());
        let store = SponsoredReceiptFileStore::new("/tmp/receipts-test");
        assert!(store.write("../bad", "x").is_err());
        assert!(store.read("../bad").is_none());
    }
}
