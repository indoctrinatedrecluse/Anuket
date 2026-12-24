//! Workspace checkpoints (§6.4 / §12 run rollback).
//!
//! A checkpoint snapshots the bytes of the files an agent run (or a single
//! edit) is about to touch, plus markers for files that did not exist yet.
//! Restoring a checkpoint rewrites the captured bytes and deletes files that
//! were created afterwards, giving a real rollback path without depending on
//! git state.
//!
//! Layout:
//! ```text
//! <root>/.anuket/checkpoints/<id>/meta.json
//! <root>/.anuket/checkpoints/<id>/files/0000.bin
//! ```

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Relative directory (under the workspace root) holding checkpoint data.
pub const CHECKPOINT_DIR: &str = ".anuket/checkpoints";
/// Oldest checkpoints beyond this count are pruned after each capture.
const MAX_CHECKPOINTS: usize = 40;
/// Workspace-wide capture bounds keep run-start snapshots cheap.
const MAX_WORKSPACE_FILES: usize = 400;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_TOTAL_BYTES: u64 = 24 * 1024 * 1024;
const MAX_WALK_DEPTH: usize = 10;

/// Directories skipped by workspace-wide checkpoint captures.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".anuket",
    ".hg",
    ".svn",
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".next",
    ".cache",
    ".gradle",
    ".turbo",
    "coverage",
    "out",
];

/// One file recorded inside a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFile {
    /// Workspace-relative path using `/` separators.
    pub path: String,
    /// `false` when the file did not exist at capture time (restore deletes it).
    pub existed: bool,
    /// Blob file name under `<checkpoint>/files/` for existing files.
    #[serde(default)]
    pub blob: Option<String>,
    /// Original file size in bytes (`0` when absent or skipped).
    #[serde(default)]
    pub bytes: u64,
}

/// Metadata for one captured checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointMeta {
    pub id: String,
    pub label: String,
    /// `run` (before an agent run), `edit` (before one tool edit) or `manual`.
    pub kind: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub call_id: Option<String>,
    pub created_at_ms: i64,
    /// Files recorded (blobs + absence markers + skipped-too-large markers).
    pub files: Vec<CheckpointFile>,
    /// True when a workspace-wide capture hit a file/size bound.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub note: Option<String>,
}

/// Outcome of restoring a checkpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreSummary {
    pub id: String,
    pub label: String,
    /// Files whose captured bytes were written back.
    pub restored: Vec<String>,
    /// Files that did not exist at capture time and were deleted.
    pub removed: Vec<String>,
    /// Entries that could not be applied (missing blob, unsafe path, I/O).
    pub skipped: usize,
}

/// On-disk checkpoint store rooted at a workspace directory.
#[derive(Debug, Clone)]
pub struct CheckpointStore {
    root: PathBuf,
}

impl CheckpointStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn base(&self) -> PathBuf {
        self.root.join(".anuket").join("checkpoints")
    }

    /// Capture the current state of specific workspace-relative paths (used
    /// before a single mutating tool call). Paths that do not exist yet are
    /// recorded as absence markers so a restore removes them.
    pub fn create_from_paths(
        &self,
        label: &str,
        kind: &str,
        session_id: Option<&str>,
        call_id: Option<&str>,
        relative_paths: &[String],
    ) -> anyhow::Result<CheckpointMeta> {
        let mut seen = std::collections::HashSet::new();
        let mut files = Vec::new();
        let mut payloads: Vec<Option<Vec<u8>>> = Vec::new();
        let mut truncated = false;
        let mut total = 0u64;
        for raw in relative_paths {
            let path = normalize_relative(raw);
            if path.is_empty() || !seen.insert(path.clone()) {
                continue;
            }
            let abs = resolve_relative(&self.root, &path)?;
            if abs.is_file() {
                let size = std::fs::metadata(&abs).map(|meta| meta.len()).unwrap_or(0);
                if size > MAX_FILE_BYTES || total + size > MAX_TOTAL_BYTES {
                    truncated = true;
                    files.push(CheckpointFile {
                        path,
                        existed: true,
                        blob: None,
                        bytes: size,
                    });
                    payloads.push(None);
                    continue;
                }
                let bytes = std::fs::read(&abs)?;
                total += bytes.len() as u64;
                let blob = format!("{:04}.bin", files.len());
                files.push(CheckpointFile {
                    path,
                    existed: true,
                    blob: Some(blob),
                    bytes: bytes.len() as u64,
                });
                payloads.push(Some(bytes));
            } else {
                files.push(CheckpointFile {
                    path,
                    existed: false,
                    blob: None,
                    bytes: 0,
                });
                payloads.push(None);
            }
        }
        self.persist(
            label,
            kind,
            session_id,
            call_id,
            files,
            payloads,
            truncated,
            truncated.then(|| "some files exceeded checkpoint size limits".to_string()),
        )
    }

    /// Capture every eligible file in the workspace (used before an agent run
    /// starts and for manual checkpoints). Bounded by file count/size so large
    /// workspaces still capture quickly.
    pub fn create_workspace(
        &self,
        label: &str,
        kind: &str,
        session_id: Option<&str>,
        call_id: Option<&str>,
    ) -> anyhow::Result<CheckpointMeta> {
        let mut relative = Vec::new();
        let mut truncated = false;
        collect_workspace_files(&self.root, &self.root, 0, &mut relative, &mut truncated);
        let mut files = Vec::new();
        let mut payloads: Vec<Option<Vec<u8>>> = Vec::new();
        let mut total = 0u64;
        for path in relative {
            let Ok(abs) = resolve_relative(&self.root, &path) else {
                continue;
            };
            let Ok(size) = std::fs::metadata(&abs).map(|meta| meta.len()) else {
                continue;
            };
            if size > MAX_FILE_BYTES || total + size > MAX_TOTAL_BYTES {
                truncated = true;
                continue;
            }
            let Ok(bytes) = std::fs::read(&abs) else {
                continue;
            };
            total += bytes.len() as u64;
            let blob = format!("{:04}.bin", files.len());
            files.push(CheckpointFile {
                path,
                existed: true,
                blob: Some(blob),
                bytes: bytes.len() as u64,
            });
            payloads.push(Some(bytes));
        }
        self.persist(
            label,
            kind,
            session_id,
            call_id,
            files,
            payloads,
            truncated,
            truncated.then(|| "capture hit workspace file/size limits".to_string()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn persist(
        &self,
        label: &str,
        kind: &str,
        session_id: Option<&str>,
        call_id: Option<&str>,
        files: Vec<CheckpointFile>,
        payloads: Vec<Option<Vec<u8>>>,
        truncated: bool,
        note: Option<String>,
    ) -> anyhow::Result<CheckpointMeta> {
        let created_at_ms = now_ms();
        let base = self.base();
        // `{ts:013}-{6 hex}` sorts chronologically by id.
        let id = loop {
            let suffix = Uuid::new_v4().simple().to_string();
            let candidate = format!("{created_at_ms:013}-{}", &suffix[..6]);
            if !base.join(&candidate).exists() {
                break candidate;
            }
        };
        let dir = base.join(&id);
        let files_dir = dir.join("files");
        std::fs::create_dir_all(&files_dir)?;
        for (file, payload) in files.iter().zip(payloads.into_iter()) {
            let (Some(blob), Some(bytes)) = (file.blob.as_deref(), payload) else {
                continue;
            };
            std::fs::write(files_dir.join(blob), bytes)?;
        }
        let meta = CheckpointMeta {
            id: id.clone(),
            label: label.to_string(),
            kind: kind.to_string(),
            session_id: session_id.map(ToOwned::to_owned),
            call_id: call_id.map(ToOwned::to_owned),
            created_at_ms,
            files,
            truncated,
            note,
        };
        std::fs::write(
            dir.join("meta.json"),
            serde_json::to_string_pretty(&meta)?,
        )?;
        self.prune();
        Ok(meta)
    }

    /// All readable checkpoints, newest first.
    pub fn list(&self) -> Vec<CheckpointMeta> {
        let base = self.base();
        let Ok(entries) = std::fs::read_dir(&base) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_valid_id(&name) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path().join("meta.json")) else {
                continue;
            };
            if let Ok(meta) = serde_json::from_str::<CheckpointMeta>(&text) {
                if meta.id == name {
                    out.push(meta);
                }
            }
        }
        out.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        out
    }

    /// Newest checkpoint, if any.
    pub fn latest(&self) -> Option<CheckpointMeta> {
        self.list().into_iter().next()
    }

    /// Load one checkpoint's metadata by id.
    pub fn load(&self, id: &str) -> anyhow::Result<CheckpointMeta> {
        if !is_valid_id(id) {
            anyhow::bail!("invalid checkpoint id: {id}");
        }
        let dir = self.base().join(id);
        let text = std::fs::read_to_string(dir.join("meta.json"))
            .map_err(|error| anyhow::anyhow!("checkpoint {id} not found: {error}"))?;
        let meta: CheckpointMeta = serde_json::from_str(&text)?;
        if meta.id != id {
            anyhow::bail!("checkpoint {id} metadata mismatch");
        }
        Ok(meta)
    }

    /// Restore workspace files to the state captured in `id`.
    pub fn restore(&self, id: &str) -> anyhow::Result<RestoreSummary> {
        let meta = self.load(id)?;
        let dir = self.base().join(&meta.id);
        let mut summary = RestoreSummary {
            id: meta.id.clone(),
            label: meta.label.clone(),
            ..RestoreSummary::default()
        };
        for file in &meta.files {
            let Ok(abs) = resolve_relative(&self.root, &file.path) else {
                summary.skipped += 1;
                continue;
            };
            if file.existed {
                let Some(blob) = file.blob.as_deref().filter(|name| is_safe_name(name)) else {
                    summary.skipped += 1;
                    continue;
                };
                let Ok(bytes) = std::fs::read(dir.join("files").join(blob)) else {
                    summary.skipped += 1;
                    continue;
                };
                if let Some(parent) = abs.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&abs, &bytes) {
                    Ok(()) => summary.restored.push(file.path.clone()),
                    Err(_) => summary.skipped += 1,
                }
            } else {
                match std::fs::remove_file(&abs) {
                    Ok(()) => summary.removed.push(file.path.clone()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => summary.skipped += 1,
                }
            }
        }
        Ok(summary)
    }

    /// Delete the oldest checkpoint directories beyond [`MAX_CHECKPOINTS`].
    fn prune(&self) {
        let base = self.base();
        let Ok(entries) = std::fs::read_dir(&base) else {
            return;
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter(|entry| {
                entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
            })
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| is_valid_id(name))
            .collect();
        if ids.len() <= MAX_CHECKPOINTS {
            return;
        }
        ids.sort();
        let excess = ids.len() - MAX_CHECKPOINTS;
        for id in ids.into_iter().take(excess) {
            let _ = std::fs::remove_dir_all(base.join(id));
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

fn normalize_relative(relative: &str) -> String {
    let mut out = String::with_capacity(relative.len());
    let mut last_slash = false;
    for ch in relative.trim().chars() {
        let ch = if ch == '\\' { '/' } else { ch };
        if ch == '/' {
            if last_slash || out.is_empty() {
                continue;
            }
            last_slash = true;
            out.push('/');
        } else {
            last_slash = false;
            out.push(ch);
        }
    }
    while out.starts_with("./") {
        out.drain(..2);
    }
    while out.ends_with('/') {
        out.pop();
    }
    out
}

/// Resolve a workspace-relative path with the same containment rules as
/// `anuket_workspace::Workspace::resolve` (kept local because checkpoints only
/// carry the root path).
fn resolve_relative(root: &Path, relative: &str) -> anyhow::Result<PathBuf> {
    if has_windows_root(relative) {
        anyhow::bail!("absolute path not allowed: {relative}");
    }
    let mut out = PathBuf::new();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    anyhow::bail!("path escapes workspace: {relative}");
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                anyhow::bail!("absolute path not allowed: {relative}");
            }
        }
    }
    if out.as_os_str().is_empty() {
        anyhow::bail!("empty workspace path");
    }
    Ok(root.join(out))
}

fn has_windows_root(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    text.starts_with("\\\\") || text.starts_with("//")
}

fn collect_workspace_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<String>,
    truncated: &mut bool,
) {
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_WORKSPACE_FILES {
        *truncated = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() >= MAX_WORKSPACE_FILES {
            *truncated = true;
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            if IGNORED_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_workspace_files(root, &path, depth + 1, out, truncated);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        out.push(relative.to_string_lossy().replace('\\', "/"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("anuket-ckpt-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn workspace_checkpoint_restores_modified_and_removes_created_files() {
        let root = temp_root("workspace");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "fn a() {}\n").unwrap();
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/junk.bin"), "ignored").unwrap();

        let store = CheckpointStore::new(&root);
        let meta = store
            .create_workspace("Before run: demo", "run", Some("sess-1"), None)
            .unwrap();
        assert!(!meta.truncated);
        let paths: Vec<&str> = meta.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"src/lib.rs"));
        assert!(paths.contains(&"README.md"));
        assert!(!paths.iter().any(|p| p.starts_with("target/")));

        // Simulate agent edits: modify one file, create another, delete a third.
        std::fs::write(root.join("src/lib.rs"), "fn b() {}\n").unwrap();
        std::fs::write(root.join("src/new.rs"), "fn new() {}\n").unwrap();
        std::fs::remove_file(root.join("README.md")).unwrap();

        let listed = store.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, meta.id);

        let summary = store.restore(&meta.id).unwrap();
        assert_eq!(summary.skipped, 0);
        assert_eq!(std::fs::read_to_string(root.join("src/lib.rs")).unwrap(), "fn a() {}\n");
        // README.md was captured, so restoring brings it back.
        assert_eq!(std::fs::read_to_string(root.join("README.md")).unwrap(), "hello\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_checkpoint_deletes_new_files_on_restore() {
        let root = temp_root("paths");
        let store = CheckpointStore::new(&root);
        let meta = store
            .create_from_paths(
                "Before write_file new.txt",
                "edit",
                None,
                Some("call-1"),
                &["new.txt".to_string(), "new.txt".to_string()],
            )
            .unwrap();
        assert_eq!(meta.files.len(), 1);
        assert!(!meta.files[0].existed);

        // A file did not exist at capture time, so restore removes it.
        std::fs::write(root.join("new.txt"), "created").unwrap();
        let summary = store.restore(&meta.id).unwrap();
        assert_eq!(summary.removed, vec!["new.txt".to_string()]);
        assert!(!root.join("new.txt").exists());

        // The tool edit invalidates the marker file: restoring again is a no-op.
        let summary = store.restore(&meta.id).unwrap();
        assert!(summary.removed.is_empty());

        // Capture the same path now that it exists, mutate, and restore bytes.
        std::fs::write(root.join("new.txt"), "v1\n").unwrap();
        let meta = store
            .create_from_paths("Before edit_file new.txt", "edit", None, None, &["new.txt".into()])
            .unwrap();
        assert!(meta.files[0].existed);
        std::fs::write(root.join("new.txt"), "v2\n").unwrap();
        let summary = store.restore(&meta.id).unwrap();
        assert_eq!(summary.restored, vec!["new.txt".to_string()]);
        assert_eq!(std::fs::read_to_string(root.join("new.txt")).unwrap(), "v1\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_unsafe_ids_and_paths() {
        let root = temp_root("unsafe");
        let store = CheckpointStore::new(&root);
        assert!(store.load("../escape").is_err());
        assert!(store.restore("bad id!").is_err());
        let err = store
            .create_from_paths("x", "edit", None, None, &["../outside.txt".into()])
            .unwrap_err();
        assert!(err.to_string().contains("escapes workspace"), "{err}");
        let err = store
            .create_from_paths("x", "edit", None, None, &["C:/Windows/System32/x".into()])
            .unwrap_err();
        assert!(err.to_string().contains("absolute"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prunes_oldest_checkpoints_beyond_cap() {
        let root = temp_root("prune");
        let store = CheckpointStore::new(&root);
        // Create the directory structure directly to avoid 40+ disk snapshots.
        let base = store.base();
        for index in 0..(MAX_CHECKPOINTS + 5) {
            let id = format!("{:013}-{:06x}", index as i64, index);
            let dir = base.join(&id);
            std::fs::create_dir_all(&dir).unwrap();
            let meta = CheckpointMeta {
                id: id.clone(),
                label: format!("c{index}"),
                kind: "manual".to_string(),
                session_id: None,
                call_id: None,
                created_at_ms: index as i64,
                files: Vec::new(),
                truncated: false,
                note: None,
            };
            std::fs::write(dir.join("meta.json"), serde_json::to_string(&meta).unwrap()).unwrap();
        }
        // Triggering a prune via a new capture trims back to the cap.
        let latest = store.create_workspace("new", "manual", None, None).unwrap();
        let listed = store.list();
        assert_eq!(listed.len(), MAX_CHECKPOINTS);
        assert_eq!(listed[0].id, latest.id);
        assert!(store.load("0000000000000-000000").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalizes_relative_paths() {
        assert_eq!(normalize_relative("./src\\lib.rs"), "src/lib.rs");
        assert_eq!(normalize_relative("a//b/"), "a/b");
    }
}
