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
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()?;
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
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header("old", "new")
        .to_string()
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
            return Ok(crate::unified_diff("", &content));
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
                return Ok(crate::unified_diff("", &content));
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
}
