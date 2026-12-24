//! Live workspace watch state for incremental symbol-index refresh.
//!
//! Wraps [`anuket_project::intelligence::WorkspaceWatcher`] with UI-facing
//! scheduling (poll interval throttling, busy suppression, enable/disable),
//! status reporting and counters. Kept free of GPUI types so the scheduling
//! rules are unit-testable without the desktop feature; the shell drives
//! [`IndexWatchState::tick`] from its periodic poller and applies the returned
//! delta to the cached [`anuket_project::intelligence::ProjectIndex`].

use anuket_project::intelligence::{IndexUpdate, WatchDelta, WorkspaceWatcher};

/// Default delay between workspace snapshot polls.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 2_000;
/// Deltas larger than this many changed paths trigger a full rebuild instead
/// of an incremental patch (keeps in-place patching cheap and predictable).
pub const DEFAULT_MAX_INCREMENTAL_CHANGES: usize = 48;

/// Shell-owned watcher state for live index refresh.
#[derive(Debug, Clone)]
pub struct IndexWatchState {
    root: String,
    enabled: bool,
    interval_ms: u64,
    max_incremental: usize,
    watcher: Option<WorkspaceWatcher>,
    tracked_files: usize,
    last_poll_ms: Option<u64>,
    last_update_ms: Option<u64>,
    last_summary: Option<String>,
    last_error: Option<String>,
    poll_count: u64,
    update_count: u64,
    rebuild_count: u64,
}

impl Default for IndexWatchState {
    fn default() -> Self {
        Self::new()
    }
}

impl IndexWatchState {
    pub fn new() -> Self {
        Self {
            root: String::new(),
            enabled: true,
            interval_ms: DEFAULT_POLL_INTERVAL_MS,
            max_incremental: DEFAULT_MAX_INCREMENTAL_CHANGES,
            watcher: None,
            tracked_files: 0,
            last_poll_ms: None,
            last_update_ms: None,
            last_summary: None,
            last_error: None,
            poll_count: 0,
            update_count: 0,
            rebuild_count: 0,
        }
    }

    pub fn with_enabled(enabled: bool) -> Self {
        let mut state = Self::new();
        state.enabled = enabled;
        state
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Enable or disable periodic polling. An existing baseline is retained so
    /// changes made while paused are reported once polling resumes.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Flip the enabled flag and return the new value.
    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        self.enabled
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn interval_ms(&self) -> u64 {
        self.interval_ms
    }

    pub fn max_incremental(&self) -> usize {
        self.max_incremental
    }

    /// True when polling is enabled and a baseline watcher exists.
    pub fn is_watching(&self) -> bool {
        self.enabled && self.watcher.is_some()
    }

    pub fn tracked_files(&self) -> usize {
        self.tracked_files
    }

    pub fn last_update_ms(&self) -> Option<u64> {
        self.last_update_ms
    }

    pub fn last_summary(&self) -> Option<&str> {
        self.last_summary.as_deref()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn poll_count(&self) -> u64 {
        self.poll_count
    }

    pub fn update_count(&self) -> u64 {
        self.update_count
    }

    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    /// Bind the watcher to a workspace root. Returns true when the root
    /// changed and cached state was reset. The baseline is created lazily by
    /// [`IndexWatchState::rebase`] so binding alone does not scan the tree.
    pub fn sync_root(&mut self, root: &str) -> bool {
        if self.root == root {
            return false;
        }
        self.root = root.to_string();
        self.watcher = None;
        self.tracked_files = 0;
        self.last_poll_ms = None;
        self.last_update_ms = None;
        self.last_summary = None;
        self.last_error = None;
        self.poll_count = 0;
        self.update_count = 0;
        self.rebuild_count = 0;
        true
    }

    fn ensure_watcher(&mut self) -> bool {
        if self.watcher.is_some() {
            return true;
        }
        if self.root.trim().is_empty() {
            return false;
        }
        let watcher = WorkspaceWatcher::new(&self.root);
        self.tracked_files = watcher.tracked_files();
        self.watcher = Some(watcher);
        true
    }

    /// Snapshot the workspace now and make it the comparison baseline. Called
    /// when a full index build starts so the baseline matches what the worker
    /// is about to read.
    pub fn rebase(&mut self) {
        if !self.ensure_watcher() {
            return;
        }
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.rebase();
            self.tracked_files = watcher.tracked_files();
        }
    }

    /// Bind the watcher to `root` and snapshot the current workspace as its
    /// baseline. Called when a full index build is dispatched.
    pub fn prepare_for_build(&mut self, root: &str) {
        self.sync_root(root);
        self.rebase();
    }

    /// Clear the poll timer so the next [`IndexWatchState::tick`] scans
    /// immediately (manual "check now").
    pub fn request_poll(&mut self) {
        self.last_poll_ms = None;
    }

    /// Poll when enabled, not suppressed by `busy`, and the interval elapsed.
    /// Returns the observed delta (possibly empty) or `None` when skipped.
    pub fn tick(&mut self, now_ms: u64, busy: bool) -> Option<WatchDelta> {
        if !self.enabled || busy {
            return None;
        }
        if self.watcher.is_none() {
            return None;
        }
        if let Some(last) = self.last_poll_ms {
            if now_ms.saturating_sub(last) < self.interval_ms {
                return None;
            }
        }
        self.last_poll_ms = Some(now_ms);
        self.poll_count = self.poll_count.saturating_add(1);
        let watcher = self.watcher.as_mut()?;
        let delta = watcher.poll();
        self.tracked_files = watcher.tracked_files();
        self.last_error = None;
        Some(delta)
    }

    /// True when the delta is too large to patch incrementally and the caller
    /// should fall back to a full background rebuild.
    pub fn requires_full_rebuild(&self, delta: &WatchDelta) -> bool {
        delta.total() > self.max_incremental
    }

    /// Record a successful incremental patch.
    pub fn record_applied(&mut self, delta: &WatchDelta, update: &IndexUpdate, now_ms: u64) {
        self.update_count = self.update_count.saturating_add(1);
        self.last_update_ms = Some(now_ms);
        self.last_error = None;
        self.last_summary = Some(format!(
            "{} · {} file(s) · {} symbol(s)",
            if delta.total() == 0 {
                "no changes".to_string()
            } else {
                format!(
                    "incremental ({})",
                    delta.summary()
                )
            },
            update.files_indexed,
            update.symbols
        ));
    }

    /// Record that a delta was handled by a full rebuild instead of a patch.
    pub fn record_rebuild(&mut self, delta: &WatchDelta, now_ms: u64) {
        self.rebuild_count = self.rebuild_count.saturating_add(1);
        self.last_update_ms = Some(now_ms);
        self.last_error = None;
        self.last_summary = Some(format!(
            "full rebuild ({} change(s))",
            delta.total()
        ));
    }

    /// Record a watcher or incremental-apply failure for status display.
    pub fn record_error(&mut self, error: impl Into<String>) {
        self.last_error = Some(error.into());
    }

    /// Compact status line for tooltips, chips and toolbar badges.
    pub fn status_label(&self) -> String {
        if !self.enabled {
            return "live index refresh paused".to_string();
        }
        if let Some(err) = &self.last_error {
            return format!("live index error: {err}");
        }
        if self.watcher.is_none() {
            return "live index refresh idle".to_string();
        }
        if let Some(summary) = &self.last_summary {
            return format!("live index · {summary}");
        }
        format!(
            "live index · watching {} file(s) · every {:.1}s",
            self.tracked_files,
            self.interval_ms as f64 / 1000.0
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_repo(tag: &str) -> PathBuf {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "anuket-index-watch-{}-{tag}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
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

    fn root_str(dir: &Path) -> String {
        dir.to_string_lossy().to_string()
    }

    fn update_for(files: usize, symbols: usize) -> IndexUpdate {
        IndexUpdate {
            added: 0,
            modified: 1,
            removed: 0,
            files_indexed: files,
            symbols,
            edges: symbols.saturating_mul(2),
        }
    }

    #[test]
    fn defaults_toggle_and_idle_before_sync() {
        let mut state = IndexWatchState::new();
        assert!(state.enabled());
        assert_eq!(state.interval_ms(), DEFAULT_POLL_INTERVAL_MS);
        assert_eq!(state.max_incremental(), DEFAULT_MAX_INCREMENTAL_CHANGES);
        assert!(!state.is_watching());
        assert_eq!(state.tick(1_000, false), None);
        assert_eq!(state.status_label(), "live index refresh idle");

        state.set_enabled(false);
        assert!(!state.enabled());
        assert_eq!(state.status_label(), "live index refresh paused");
        assert!(state.toggle());
        assert!(state.enabled());
        assert!(!IndexWatchState::with_enabled(false).enabled());
    }

    #[test]
    fn sync_root_creates_baseline_lazily_and_resets_on_change() {
        let root = temp_repo("sync");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        write_file(&root, "README.md", "# Demo\n");
        let root_s = root_str(&root);

        let mut state = IndexWatchState::new();
        assert!(state.sync_root(&root_s));
        assert_eq!(state.tracked_files(), 0, "binding alone must not scan");
        assert!(!state.is_watching());

        state.rebase();
        assert_eq!(state.tracked_files(), 2);
        assert!(state.watcher.is_some());
        assert!(state.is_watching());
        assert!(!state.sync_root(&root_s), "same root is a no-op");

        let other = temp_repo("sync-other");
        assert!(state.sync_root(&root_str(&other)));
        assert_eq!(state.tracked_files(), 0);
        assert!(!state.is_watching());
        assert_eq!(state.poll_count(), 0);

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn empty_root_stays_idle() {
        let mut state = IndexWatchState::new();
        assert!(state.sync_root("  "));
        state.rebase();
        assert!(!state.is_watching());
        assert_eq!(state.tracked_files(), 0);
        assert_eq!(state.tick(10_000, false), None);
    }

    #[test]
    fn tick_respects_interval_and_busy_flag() {
        let root = temp_repo("interval");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        let mut state = IndexWatchState::new();
        state.sync_root(&root_str(&root));
        state.rebase();

        // First tick polls immediately.
        let first = state.tick(1_000, false).expect("first tick");
        assert!(first.is_empty());
        assert_eq!(state.poll_count(), 1);
        assert_eq!(state.last_poll_ms, Some(1_000));

        // Within the interval: skipped.
        assert!(state.tick(1_100, false).is_none());
        assert!(state.tick(1_000 + DEFAULT_POLL_INTERVAL_MS - 1, false).is_none());
        // Due but busy: skipped.
        assert!(state.tick(1_000 + DEFAULT_POLL_INTERVAL_MS, true).is_none());
        // Due and idle: polls again.
        let second = state
            .tick(1_000 + DEFAULT_POLL_INTERVAL_MS, false)
            .expect("second tick");
        assert!(second.is_empty());
        assert_eq!(state.poll_count(), 2);
        assert_eq!(state.last_poll_ms, Some(1_000 + DEFAULT_POLL_INTERVAL_MS));

        // Manual request_poll clears the timer.
        state.request_poll();
        assert!(state
            .tick(1_000 + DEFAULT_POLL_INTERVAL_MS + 10, false)
            .is_some());
        assert_eq!(state.poll_count(), 3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tick_detects_changes_and_records_apply_stats() {
        let root = temp_repo("delta");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        let mut state = IndexWatchState::new();
        state.sync_root(&root_str(&root));
        state.rebase();
        assert!(state.tick(1_000, false).expect("baseline tick").is_empty());

        write_file(&root, "src/lib.rs", "pub fn a() { 1 }\n");
        write_file(&root, "src/new.rs", "pub fn fresh() {}\n");
        let now = 1_000 + DEFAULT_POLL_INTERVAL_MS;
        let delta = state.tick(now, false).expect("delta tick");
        assert_eq!(delta.added, vec!["src/new.rs"]);
        assert_eq!(delta.modified, vec!["src/lib.rs"]);
        assert!(!state.requires_full_rebuild(&delta));

        let update = update_for(2, 5);
        state.record_applied(&delta, &update, now);
        assert_eq!(state.update_count(), 1);
        assert_eq!(state.last_update_ms(), Some(now));
        let summary = state.last_summary().expect("summary");
        assert!(summary.contains("incremental"), "summary: {summary}");
        assert!(summary.contains("1 added, 1 modified"), "summary: {summary}");
        assert!(summary.contains("2 file(s) · 5 symbol(s)"), "summary: {summary}");
        assert!(state.status_label().starts_with("live index · "));
        assert!(state.last_error().is_none());

        // No further changes on the next poll.
        let quiet = state
            .tick(now + DEFAULT_POLL_INTERVAL_MS, false)
            .expect("quiet tick");
        assert!(quiet.is_empty());

        // Pausing suppresses polls; resuming catches changes made while paused.
        state.set_enabled(false);
        write_file(&root, "src/paused.rs", "pub fn later() {}\n");
        let skipped = now + DEFAULT_POLL_INTERVAL_MS * 3;
        assert!(state.tick(skipped, false).is_none());
        assert!(state.toggle());
        let resumed = state.tick(skipped, false).expect("resumed tick");
        assert_eq!(resumed.added, vec!["src/paused.rs"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn large_deltas_require_full_rebuild_and_errors_are_reported() {
        let mut state = IndexWatchState::new();
        let mut delta = WatchDelta::default();
        for idx in 0..=DEFAULT_MAX_INCREMENTAL_CHANGES {
            delta.added.push(format!("src/file_{idx}.rs"));
        }
        assert!(state.requires_full_rebuild(&delta));
        state.record_rebuild(&delta, 5_000);
        assert_eq!(state.rebuild_count(), 1);
        assert_eq!(state.last_update_ms(), Some(5_000));
        let summary = state.last_summary().expect("rebuild summary");
        assert!(summary.contains("full rebuild"), "summary: {summary}");
        assert!(summary.contains(&format!("{} change(s)", DEFAULT_MAX_INCREMENTAL_CHANGES + 1)));

        state.record_error("disk read failed");
        assert_eq!(state.last_error(), Some("disk read failed"));
        assert!(state.status_label().contains("disk read failed"));
    }
}
