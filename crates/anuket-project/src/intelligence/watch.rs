//! File-watch snapshots and change detection for incremental index refresh.
//!
//! Pure `std`: the watcher fingerprints supported workspace files by size and
//! modification time using the same walk rules (skipped directories, hidden
//! entries, extension filter, file/depth limits) as the full indexer. Polling
//! the snapshot yields added/modified/removed deltas that drive incremental
//! updates of [`super::ProjectIndex`] without re-reading untouched files.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::symbols::{self, MAX_DEPTH, MAX_FILE_BYTES, MAX_FILES, SKIP_DIRS};

/// Metadata fingerprint for one supported workspace file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch, when available.
    pub modified_ns: Option<u128>,
}

impl FileStamp {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        let modified_ns = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos());
        Self {
            len: metadata.len(),
            modified_ns,
        }
    }
}

/// Sorted fingerprint map of every supported file in a workspace snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchSnapshot {
    pub files: BTreeMap<String, FileStamp>,
}

impl WatchSnapshot {
    /// Capture the current workspace state (path, size and mtime per file).
    pub fn scan(root: &Path) -> Self {
        let mut files = BTreeMap::new();
        let mut budget = MAX_FILES;
        walk(root, root, 0, &mut budget, &mut files);
        Self { files }
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn contains(&self, relative: &str) -> bool {
        self.files.contains_key(relative)
    }

    pub fn stamp(&self, relative: &str) -> Option<FileStamp> {
        self.files.get(relative).copied()
    }

    /// Diff `self` (baseline) against `next`, listing sorted paths.
    pub fn diff(&self, next: &WatchSnapshot) -> WatchDelta {
        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut removed = Vec::new();
        for (path, stamp) in &next.files {
            match self.files.get(path) {
                None => added.push(path.clone()),
                Some(prev) if prev != stamp => modified.push(path.clone()),
                Some(_) => {}
            }
        }
        for path in self.files.keys() {
            if !next.files.contains_key(path) {
                removed.push(path.clone());
            }
        }
        WatchDelta {
            added,
            modified,
            removed,
        }
    }
}

fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    budget: &mut usize,
    files: &mut BTreeMap<String, FileStamp>,
) {
    if depth > MAX_DEPTH || *budget == 0 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = read_dir.filter_map(|entry| entry.ok()).collect();
    items.sort_by_key(|entry| {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        (
            !is_dir,
            entry.file_name().to_string_lossy().to_ascii_lowercase(),
        )
    });
    for item in items {
        if *budget == 0 {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk(root, &path, depth + 1, budget, files);
        } else if file_type.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if symbols::language_for_ext(&ext).is_none() {
                continue;
            }
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            if metadata.len() > MAX_FILE_BYTES {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(relative, FileStamp::from_metadata(&metadata));
            *budget -= 1;
        }
    }
}

/// Change set between two snapshots: sorted workspace-relative paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchDelta {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub removed: Vec<String>,
}

impl WatchDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.removed.is_empty()
    }

    pub fn total(&self) -> usize {
        self.added.len() + self.modified.len() + self.removed.len()
    }

    /// Every changed path, in add/modify/remove order.
    pub fn changed_paths(&self) -> Vec<&str> {
        self.added
            .iter()
            .chain(self.modified.iter())
            .chain(self.removed.iter())
            .map(String::as_str)
            .collect()
    }

    /// Compact human summary such as `2 modified, 1 added`.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!("{} added", self.added.len()));
        }
        if !self.modified.is_empty() {
            parts.push(format!("{} modified", self.modified.len()));
        }
        if !self.removed.is_empty() {
            parts.push(format!("{} removed", self.removed.len()));
        }
        if parts.is_empty() {
            "no changes".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// Stateful polling watcher: holds the last known workspace snapshot and
/// returns the delta observed on each [`WorkspaceWatcher::poll`].
#[derive(Debug, Clone)]
pub struct WorkspaceWatcher {
    root: PathBuf,
    baseline: WatchSnapshot,
}

impl WorkspaceWatcher {
    /// Fingerprint the workspace once and use it as the comparison baseline.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let baseline = WatchSnapshot::scan(&root);
        Self { root, baseline }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn baseline(&self) -> &WatchSnapshot {
        &self.baseline
    }

    pub fn tracked_files(&self) -> usize {
        self.baseline.len()
    }

    /// Scan the workspace and diff against the previous snapshot. The baseline
    /// advances to the new snapshot so subsequent polls report only new changes.
    pub fn poll(&mut self) -> WatchDelta {
        let next = WatchSnapshot::scan(&self.root);
        let delta = self.baseline.diff(&next);
        self.baseline = next;
        delta
    }

    /// Advance the baseline to the current on-disk state without reporting a delta.
    pub fn rebase(&mut self) {
        self.baseline = WatchSnapshot::scan(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anuket-watch-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).expect("create temp repo");
        dir
    }

    fn write_file(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, content).expect("write test file");
    }

    #[test]
    fn snapshot_scans_supported_files_and_ignores_skipped_entries() {
        let root = temp_repo("scan");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        write_file(&root, "web/app.ts", "export function boot() {}\n");
        write_file(&root, "README.md", "# Demo\n");
        write_file(&root, "target/out.rs", "pub fn ignored() {}\n");
        write_file(&root, "node_modules/pkg/index.js", "function ignored() {}\n");
        write_file(&root, ".hidden/secret.rs", "pub fn hidden() {}\n");
        write_file(&root, ".dotfile.rs", "pub fn dotted() {}\n");
        write_file(&root, "notes.bin", "not supported");

        let snapshot = WatchSnapshot::scan(&root);
        let paths: Vec<&str> = snapshot.files.keys().map(String::as_str).collect();
        assert_eq!(paths, vec!["README.md", "src/lib.rs", "web/app.ts"]);
        assert!(snapshot.contains("src/lib.rs"));
        assert!(snapshot.stamp("src/lib.rs").is_some());
        assert!(!snapshot.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_diff_reports_added_modified_removed() {
        let root = temp_repo("diff");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        write_file(&root, "src/old.rs", "pub fn gone() {}\n");
        let before = WatchSnapshot::scan(&root);

        // Same content and size: unchanged.
        let unchanged = WatchSnapshot::scan(&root);
        assert!(before.diff(&unchanged).is_empty());

        write_file(&root, "src/lib.rs", "pub fn a() { 1 }\n"); // longer -> modified
        write_file(&root, "src/new.rs", "pub fn fresh() {}\n");
        fs::remove_file(root.join("src/old.rs")).expect("remove old file");
        write_file(&root, "src/thing.bin", "ignored");
        let after = WatchSnapshot::scan(&root);

        let delta = before.diff(&after);
        assert_eq!(delta.added, vec!["src/new.rs"]);
        assert_eq!(delta.modified, vec!["src/lib.rs"]);
        assert_eq!(delta.removed, vec!["src/old.rs"]);
        assert_eq!(delta.total(), 3);
        assert_eq!(delta.summary(), "1 added, 1 modified, 1 removed");
        assert_eq!(
            delta.changed_paths(),
            vec!["src/new.rs", "src/lib.rs", "src/old.rs"]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_watcher_polls_and_rebases() {
        let root = temp_repo("poll");
        write_file(&root, "src/lib.rs", "pub fn one() {}\n");
        let mut watcher = WorkspaceWatcher::new(&root);
        assert_eq!(watcher.tracked_files(), 1);

        // Nothing changed yet.
        assert!(watcher.poll().is_empty());

        // First change is reported once.
        write_file(&root, "src/lib.rs", "pub fn one() { 1 }\npub fn two() {}\n");
        let delta = watcher.poll();
        assert_eq!(delta.modified, vec!["src/lib.rs"]);
        assert!(delta.added.is_empty() && delta.removed.is_empty());
        assert!(watcher.poll().is_empty(), "delta must not repeat");

        // A change that arrives without polling is swallowed by rebase.
        write_file(&root, "src/lib.rs", "pub fn rebased() {}\n");
        watcher.rebase();
        assert!(watcher.poll().is_empty());
        assert!(watcher.baseline().contains("src/lib.rs"));

        // Deletions are reported too.
        fs::remove_file(root.join("src/lib.rs")).expect("remove lib");
        let delta = watcher.poll();
        assert_eq!(delta.removed, vec!["src/lib.rs"]);
        assert_eq!(watcher.tracked_files(), 0);

        let _ = fs::remove_dir_all(&root);
    }
}
