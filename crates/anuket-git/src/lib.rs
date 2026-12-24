//! Git operations (§19.11).
//!
//! Default build uses the native `git` CLI. Enabling the `libgit2` feature
//! swaps the read paths (`is_repo`, `changed_files`, `file_diff`) to the
//! in-process `git2` binding while keeping the same struct API; `unified_diff`
//! uses `similar` for the review surface in both builds.

use std::path::PathBuf;
use std::process::Command;

mod studio;
pub use studio::*;
mod worktree;
pub use worktree::*;

pub struct GitService {
    root: PathBuf,
}

impl GitService {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn git(&self, args: &[&str]) -> anyhow::Result<String> {
        let (ok, stdout, stderr) = self.git_output(args)?;
        if !ok {
            anyhow::bail!("git {:?} failed: {}", args, stderr);
        }
        Ok(stdout)
    }

    /// Run git capturing success, stdout and stderr without failing on a
    /// non-zero exit code.
    pub(crate) fn git_output(&self, args: &[&str]) -> anyhow::Result<(bool, String, String)> {
        self.git_env_output(args, &[])
    }

    /// Like [`Self::git_output`] but with extra environment variables.
    pub(crate) fn git_env_output(
        &self,
        args: &[&str],
        envs: &[(&str, &str)],
    ) -> anyhow::Result<(bool, String, String)> {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(&self.root);
        for (key, value) in envs {
            cmd.env(key, value);
        }
        let out = cmd.output()?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    /// Run git with `input` piped to stdin (used for `git apply`).
    pub(crate) fn git_with_input(
        &self,
        args: &[&str],
        input: &str,
    ) -> anyhow::Result<(bool, String, String)> {
        use std::io::Write;
        use std::process::Stdio;

        let mut child = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        let out = child.wait_with_output()?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    pub fn is_repo(&self) -> bool {
        #[cfg(feature = "libgit2")]
        {
            libgit2_backend::is_repo(&self.root)
        }
        #[cfg(not(feature = "libgit2"))]
        {
            Command::new("git")
                .args(["rev-parse", "--is-inside-work-tree"])
                .current_dir(&self.root)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
    }

    /// Changed files from `git status --porcelain` (or libgit2 statuses).
    pub fn changed_files(&self) -> anyhow::Result<Vec<String>> {
        #[cfg(feature = "libgit2")]
        {
            libgit2_backend::changed_files(&self.root)
        }
        #[cfg(not(feature = "libgit2"))]
        {
            let out = self.git(&["status", "--porcelain"])?;
            Ok(out
                .lines()
                .filter_map(|line| {
                    let trimmed = line.trim_start();
                    if trimmed.is_empty() {
                        return None;
                    }
                    trimmed.split_once(' ').map(|(_, p)| p.trim().to_string())
                })
                .collect())
        }
    }

    /// Unified diff for a single file.
    pub fn file_diff(&self, relative: &str) -> anyhow::Result<String> {
        #[cfg(feature = "libgit2")]
        {
            libgit2_backend::file_diff(&self.root, relative)
        }
        #[cfg(not(feature = "libgit2"))]
        {
            self.git(&["diff", "--", relative])
        }
    }
}

/// Line-level unified diff helper using `similar` (for the review surface).
pub fn unified_diff(old: &str, new: &str) -> String {
    unified_diff_named(old, new, "old", "new")
}

/// Kind of change for a single line in the new text of a line diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineDiffKind {
    Added,
    Modified,
    Deleted,
}

/// Like [`unified_diff`] but with explicit old/new header paths so callers can
/// render real file names (e.g. `--- /dev/null` / `+++ b/path` for new files).
pub fn unified_diff_named(old: &str, new: &str, old_name: &str, new_name: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header(old_name, new_name)
        .to_string()
}

/// Normalize CRLF and lone CR line endings so files checked out with different
/// newline styles never produce a full-file diff.
fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Compute per-line gutter marks mapping 0-based rows in `new` to their change
/// kind relative to `old`. Untracked/new files can pass an empty `old` to mark
/// every line as added. Pure deletions are anchored on the line immediately
/// above the deletion point (clamped to row 0) so a marker appears where lines
/// were removed.
pub fn diff_line_marks(old: &str, new: &str) -> Vec<(usize, LineDiffKind)> {
    use std::collections::BTreeMap;

    let old = normalize_newlines(old);
    let new = normalize_newlines(new);
    let diff = similar::TextDiff::from_lines(old.as_ref(), new.as_ref());
    let mut marks: BTreeMap<usize, LineDiffKind> = BTreeMap::new();
    let mut mark = |row: usize, kind: LineDiffKind| {
        marks
            .entry(row)
            .and_modify(|existing| {
                // Content changes win over a deletion anchored on the same row.
                if kind != LineDiffKind::Deleted {
                    *existing = kind;
                }
            })
            .or_insert(kind);
    };
    for op in diff.ops() {
        match *op {
            similar::DiffOp::Equal { .. } => {}
            similar::DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for offset in 0..new_len {
                    mark(new_index + offset, LineDiffKind::Added);
                }
            }
            similar::DiffOp::Replace {
                new_index, new_len, ..
            } => {
                for offset in 0..new_len {
                    mark(new_index + offset, LineDiffKind::Modified);
                }
            }
            similar::DiffOp::Delete {
                new_index, old_len, ..
            } => {
                if old_len > 0 {
                    mark(new_index.saturating_sub(1), LineDiffKind::Deleted);
                }
            }
        }
    }
    marks.into_iter().collect()
}

#[cfg(feature = "libgit2")]
mod libgit2_backend {
    use std::path::Path;

    use git2::{DiffOptions, Patch, Repository, Status, StatusOptions};

    pub fn repo_for(root: &Path) -> anyhow::Result<Repository> {
        Ok(Repository::discover(root)?)
    }

    pub fn is_repo(root: &Path) -> bool {
        Repository::discover(root).is_ok()
    }

    pub fn changed_files(root: &Path) -> anyhow::Result<Vec<String>> {
        let repo = repo_for(root)?;
        let workdir = repo.workdir().unwrap_or(root);
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .include_ignored(false)
            .renames_head_to_index(true);
        let statuses = repo.statuses(Some(&mut opts))?;
        let mut out = Vec::new();
        for entry in statuses.iter() {
            if let Ok(path) = entry.path() {
                let _ = workdir;
                out.push(path.replace('\\', "/"));
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    pub fn file_diff(root: &Path, relative: &str) -> anyhow::Result<String> {
        let repo = repo_for(root)?;
        let status = repo.status_file(Path::new(relative))?;
        if status.contains(Status::WT_NEW) {
            let content = std::fs::read_to_string(root.join(relative)).unwrap_or_default();
            return Ok(crate::unified_diff_named(
                "",
                &content,
                "/dev/null",
                &format!("b/{relative}"),
            ));
        }

        let tree = match repo.head() {
            Ok(head) => Some(head.peel_to_tree()?),
            Err(err) if err.code() == git2::ErrorCode::UnbornBranch => None,
            Err(err) => return Err(err.into()),
        };

        let mut opts = DiffOptions::new();
        opts.pathspec(relative)
            .context_lines(3)
            .include_untracked(true);
        let diff = repo.diff_tree_to_workdir_with_index(tree.as_ref(), Some(&mut opts))?;
        let mut out = String::new();
        for idx in 0..diff.deltas().len() {
            if let Some(mut patch) = Patch::from_diff(&diff, idx)? {
                let buf = patch.to_buf()?;
                out.push_str(&String::from_utf8_lossy(&buf));
            }
        }
        if out.is_empty() && status.contains(Status::INDEX_NEW) {
            let content = std::fs::read_to_string(root.join(relative)).unwrap_or_default();
            if !content.is_empty() {
                return Ok(crate::unified_diff_named(
                    "",
                    &content,
                    "/dev/null",
                    &format!("b/{relative}"),
                ));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_diff_shows_added_and_removed_lines() {
        let diff = unified_diff("alpha\nbeta\n", "alpha\ngamma\n");
        assert!(diff.contains("-beta"));
        assert!(diff.contains("+gamma"));
    }

    #[test]
    fn diff_line_marks_tracks_added_modified_and_deleted() {
        // Added line in the middle.
        let marks = diff_line_marks("a\nb\n", "a\nx\nb\n");
        assert_eq!(marks, vec![(1, LineDiffKind::Added)]);
        // Modified line.
        let marks = diff_line_marks("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(marks, vec![(1, LineDiffKind::Modified)]);
        // Deleted line anchors on the row above the deletion.
        let marks = diff_line_marks("a\nb\nc\n", "a\nc\n");
        assert_eq!(marks, vec![(0, LineDiffKind::Deleted)]);
    }

    #[test]
    fn diff_line_marks_treats_empty_baseline_as_untracked() {
        let marks = diff_line_marks("", "one\ntwo\n");
        assert_eq!(
            marks,
            vec![(0, LineDiffKind::Added), (1, LineDiffKind::Added)]
        );
    }

    #[test]
    fn diff_line_marks_ignores_line_ending_only_differences() {
        let marks = diff_line_marks("alpha\r\nbeta\r\n", "alpha\nbeta\n");
        assert!(marks.is_empty());
        let marks = diff_line_marks("alpha\r\nbeta\r\n", "alpha\r\nbeta\r\ngamma\r\n");
        assert_eq!(marks, vec![(2, LineDiffKind::Added)]);
    }
}
