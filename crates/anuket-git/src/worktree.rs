//! Git worktree management for parallel agents.
//!
//! Each parallel task gets its own checkout under
//! `<project>/.anuket/worktrees/<task>` on a dedicated branch so concurrent
//! agents never write to the same working tree. These helpers wrap the native
//! `git worktree` porcelain and parse its machine-readable listing.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::GitService;

/// One entry from `git worktree list --porcelain`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub head: Option<String>,
    /// Short branch name (without `refs/heads/`); `None` when detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Parse the output of `git worktree list --porcelain`.
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeInfo> {
    let mut out = Vec::new();
    let mut current: Option<WorktreeInfo> = None;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            if let Some(info) = current.take() {
                out.push(info);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            if let Some(info) = current.take() {
                out.push(info);
            }
            current = Some(WorktreeInfo {
                path: PathBuf::from(rest.trim()),
                ..WorktreeInfo::default()
            });
            continue;
        }
        let Some(info) = current.as_mut() else {
            continue;
        };
        if let Some(rest) = line.strip_prefix("HEAD ") {
            info.head = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let name = rest.trim();
            info.branch = Some(
                name.strip_prefix("refs/heads/")
                    .unwrap_or(name)
                    .to_string(),
            );
        } else if line == "detached" {
            info.detached = true;
        } else if line == "bare" {
            info.bare = true;
        } else if line == "locked" || line.starts_with("locked ") {
            info.locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            info.prunable = true;
        }
    }
    if let Some(info) = current.take() {
        out.push(info);
    }
    out
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canonical_a = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let canonical_b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    canonical_a == canonical_b
}

/// Git for Windows rejects `\\?\` verbatim paths, so convert them back to
/// plain drive or UNC paths before handing them to the CLI.
fn git_path_arg(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let text = raw.as_ref();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    text.to_string()
}

fn parse_changed_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let path = line[3..].trim();
        // Rename/copy entries report "old -> new"; keep the destination.
        let path = path.rsplit_once(" -> ").map(|(_, new)| new).unwrap_or(path);
        let path = path.trim().trim_matches('"');
        if !path.is_empty() {
            out.push(path.replace('\\', "/"));
        }
    }
    out
}

impl GitService {
    /// List all registered worktrees (the main working tree first).
    pub fn worktree_list(&self) -> anyhow::Result<Vec<WorktreeInfo>> {
        let text = self.git(&["worktree", "list", "--porcelain"])?;
        Ok(parse_worktree_list(&text))
    }

    /// Whether the repository has at least one commit (`HEAD` resolves).
    pub fn head_exists(&self) -> bool {
        matches!(
            self.git_output(&["rev-parse", "--verify", "HEAD"]),
            Ok((true, _, _))
        )
    }

    /// Add a linked worktree at `path`.
    ///
    /// With `branch = Some(name)` the worktree is checked out on that branch
    /// (created from `base`, or `HEAD` when omitted); if the branch already
    /// exists it is attached instead of re-created. With `branch = None` the
    /// worktree is detached at `base` (default `HEAD`).
    ///
    /// The returned [`WorktreeInfo::path`] is always the `path` that was
    /// requested, never git's rendering of it: `git worktree list` reports
    /// resolved paths, which on Windows can differ from the caller's spelling
    /// (expanded 8.3 components, forward slashes), and callers build further
    /// paths from it.
    pub fn worktree_add(
        &self,
        path: &Path,
        branch: Option<&str>,
        base: Option<&str>,
    ) -> anyhow::Result<WorktreeInfo> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path_str = git_path_arg(path);
        let (ok, _, stderr) = match branch {
            Some(branch) => {
                let mut args = vec!["worktree", "add", "-b", branch, &path_str];
                if let Some(base) = base {
                    args.push(base);
                }
                self.git_output(&args)?
            }
            None => {
                let base = base.unwrap_or("HEAD");
                self.git_output(&["worktree", "add", "--detach", &path_str, base])?
            }
        };
        if !ok {
            let existing_branch = branch.is_some() && stderr.contains("already exists");
            if let Some(branch) = branch.filter(|_| existing_branch) {
                // Branch already exists (e.g. left behind by an earlier run):
                // attach a worktree to it instead of creating it again.
                self.git(&["worktree", "add", &path_str, branch])?;
            } else {
                anyhow::bail!("git worktree add failed: {}", stderr.trim());
            }
        }
        // Match on the filesystem identity, then keep the caller's spelling so
        // the path stays a child of the project root it was derived from.
        let list = self.worktree_list().unwrap_or_default();
        let mut info = list
            .into_iter()
            .find(|info| same_path(&info.path, path))
            .unwrap_or_default();
        info.path = path.to_path_buf();
        if info.branch.is_none() {
            info.branch = branch.map(ToOwned::to_owned);
        }
        Ok(info)
    }

    /// Remove a linked worktree. Missing or already-pruned worktrees are not
    /// treated as errors; stale metadata is pruned instead.
    pub fn worktree_remove(&self, path: &Path, force: bool) -> anyhow::Result<()> {
        let path_str = git_path_arg(path);
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&path_str);
        let (ok, _, stderr) = self.git_output(&args)?;
        if ok {
            return Ok(());
        }
        let _ = self.git_output(&["worktree", "prune"]);
        if path.exists() {
            anyhow::bail!("git worktree remove failed: {}", stderr.trim());
        }
        Ok(())
    }

    /// Drop worktree metadata whose directories no longer exist.
    pub fn worktree_prune(&self) -> anyhow::Result<()> {
        self.git(&["worktree", "prune"])?;
        Ok(())
    }

    /// Changed files with untracked directories expanded to individual files
    /// (`git status --porcelain -uall`). Used to report what a task wrote
    /// inside its worktree.
    pub fn changed_files_recursive(&self) -> anyhow::Result<Vec<String>> {
        let (ok, out, stderr) = self.git_output(&["status", "--porcelain", "-uall"])?;
        if !ok {
            anyhow::bail!("git status failed: {}", stderr.trim());
        }
        Ok(parse_changed_paths(&out))
    }

    /// Ensure `pattern` is listed in the repository's local exclude file
    /// (`.git/info/exclude`), so generated directories such as `.anuket/` do
    /// not show up as untracked changes. Returns true when the file changed.
    pub fn ensure_exclude(&self, pattern: &str) -> anyhow::Result<bool> {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            anyhow::bail!("exclude pattern is empty");
        }
        let (ok, out, stderr) = self.git_output(&["rev-parse", "--git-path", "info/exclude"])?;
        if !ok {
            anyhow::bail!("git rev-parse --git-path failed: {}", stderr.trim());
        }
        let raw = out.trim();
        if raw.is_empty() {
            return Ok(false);
        }
        let path = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            self.root.join(raw)
        };
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        if existing.lines().any(|line| line.trim() == pattern) {
            return Ok(false);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(pattern);
        updated.push('\n');
        std::fs::write(&path, updated)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> (PathBuf, GitService) {
        let root = std::env::temp_dir().join(format!("anuket-wt-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let service = GitService::open(&root);
        service.init().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .expect("git must be available");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["config", "user.email", "anuket@example.test"]);
        run(&["config", "user.name", "Anuket Test"]);
        std::fs::write(root.join("README.md"), "base\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-m", "initial"]);
        (root, service)
    }

    #[test]
    fn strips_windows_verbatim_prefix_for_git_arguments() {
        assert_eq!(git_path_arg(Path::new("repo/sub")), "repo/sub");
        #[cfg(windows)]
        {
            assert_eq!(git_path_arg(Path::new(r"\\?\C:\repo\wt")), r"C:\repo\wt");
            assert_eq!(
                git_path_arg(Path::new(r"\\?\UNC\server\share\wt")),
                r"\\server\share\wt"
            );
        }
    }

    #[test]
    fn parses_worktree_list_porcelain() {
        let text = "\
worktree C:/repo
HEAD 0123456789abcdef
branch refs/heads/main

worktree C:/repo/.anuket/worktrees/t1
HEAD fedcba9876543210
branch refs/heads/anuket/task-t1

worktree C:/repo/.anuket/worktrees/t2
HEAD fedcba9876543210
detached
locked maintenance
prunable gitdir file points to non-existent location
";
        let list = parse_worktree_list(text);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].path, PathBuf::from("C:/repo"));
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert!(!list[0].detached);
        assert_eq!(list[1].branch.as_deref(), Some("anuket/task-t1"));
        assert_eq!(list[1].head.as_deref(), Some("fedcba9876543210"));
        assert!(list[2].detached && list[2].locked && list[2].prunable);
        assert!(list[2].branch.is_none());
    }

    #[test]
    fn adds_lists_and_removes_worktree() {
        let (root, service) = temp_repo("lifecycle");
        assert!(service.head_exists());
        let list = service.worktree_list().unwrap();
        assert_eq!(list.len(), 1);

        let wt_path = root.join(".anuket/worktrees/task-one");
        let info = service
            .worktree_add(&wt_path, Some("anuket/task-one"), None)
            .unwrap();
        assert_eq!(info.branch.as_deref(), Some("anuket/task-one"));
        // The reported path is the requested one, so callers can keep joining
        // paths under the project root they started from.
        assert_eq!(info.path, wt_path);
        assert!(wt_path.join("README.md").is_file());
        assert_eq!(service.worktree_list().unwrap().len(), 2);

        // Writes inside the worktree stay out of the main working tree.
        std::fs::write(wt_path.join("README.md"), "changed in worktree\n").unwrap();
        std::fs::write(wt_path.join("new.txt"), "new\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).unwrap(),
            "base\n"
        );
        let wt_service = GitService::open(&wt_path);
        let changed = wt_service.changed_files().unwrap();
        assert!(changed.contains(&"README.md".to_string()), "{changed:?}");
        assert!(changed.contains(&"new.txt".to_string()), "{changed:?}");

        service.worktree_remove(&wt_path, true).unwrap();
        assert!(!wt_path.exists());
        assert_eq!(service.worktree_list().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reattaches_existing_branch_and_keeps_exclude_idempotent() {
        let (root, service) = temp_repo("reattach");
        let first = root.join(".anuket/worktrees/a");
        service.worktree_add(&first, Some("anuket/task-a"), None).unwrap();
        service.worktree_remove(&first, true).unwrap();

        let again = service
            .worktree_add(&first, Some("anuket/task-a"), None)
            .unwrap();
        assert_eq!(again.branch.as_deref(), Some("anuket/task-a"));
        assert!(first.join("README.md").is_file());
        service.worktree_remove(&first, true).unwrap();

        assert!(service.ensure_exclude(".anuket/").unwrap());
        assert!(!service.ensure_exclude(".anuket/").unwrap());
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude.matches(".anuket/").count(), 1, "{exclude}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
