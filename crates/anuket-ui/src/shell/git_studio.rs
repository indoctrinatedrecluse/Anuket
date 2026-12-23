//! Git Studio state, operations and keyboard handling.
//!
//! All data comes from `anuket_git::GitService` (status, staging, commits and
//! graph, branches, tags, stashes, remotes, tree, diffs, workflows and `gh`
//! run inspection). Slow `gh` calls run on worker threads and feed results
//! back through a channel drained by the shell poller.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anuket_git::{
    BranchInfo, CommitDetail, CommitInfo, GitService, GraphRow, RemoteInfo, RepoStatus, StashInfo,
    TagInfo, TreeEntry, WorkflowFile, WorkflowRun, WorkflowRunJob,
};
use anuket_ide::{ActionKind, NotificationCategory, NotificationDraft, NotificationLevel};
use gpui::{Context, KeyDownEvent, ScrollHandle, point, px};

use crate::shell::Shell;
use crate::shell::ide::char_input;
use crate::shell::widgets::truncate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitTab {
    Changes,
    History,
    Branches,
    Stashes,
    Tags,
    Tree,
    Workflows,
}

impl GitTab {
    pub(crate) const ALL: [GitTab; 7] = [
        GitTab::Changes,
        GitTab::History,
        GitTab::Branches,
        GitTab::Stashes,
        GitTab::Tags,
        GitTab::Tree,
        GitTab::Workflows,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            GitTab::Changes => "Changes",
            GitTab::History => "History",
            GitTab::Branches => "Branches",
            GitTab::Stashes => "Stashes",
            GitTab::Tags => "Tags",
            GitTab::Tree => "Tree",
            GitTab::Workflows => "Workflows",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            GitTab::Changes => "changes",
            GitTab::History => "history",
            GitTab::Branches => "branches",
            GitTab::Stashes => "stashes",
            GitTab::Tags => "tags",
            GitTab::Tree => "tree",
            GitTab::Workflows => "workflows",
        }
    }

    pub(crate) fn glyph(self) -> &'static str {
        match self {
            GitTab::Changes => "±",
            GitTab::History => "◈",
            GitTab::Branches => "⑂",
            GitTab::Stashes => "▣",
            GitTab::Tags => "◆",
            GitTab::Tree => "▤",
            GitTab::Workflows => "▶",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitFocus {
    None,
    Message,
    Branch,
    Tag,
    Stash,
    TreeRev,
    TreeFilter,
    TriggerBranch,
}

pub(crate) enum GitJobResult {
    Runs(Result<Vec<WorkflowRun>, String>),
    Jobs(u64, Result<Vec<WorkflowRunJob>, String>),
    Log(u64, bool, Result<String, String>),
    Trigger(String, Result<String, String>),
}

pub(crate) struct GitState {
    pub(crate) tab: GitTab,
    pub(crate) loaded_root: String,
    pub(crate) ready: bool,
    pub(crate) is_repo: bool,
    pub(crate) error: Option<String>,
    pub(crate) flash: Option<String>,
    pub(crate) status: RepoStatus,
    pub(crate) status_loaded: bool,
    pub(crate) status_error: Option<String>,
    pub(crate) selected_entry: Option<(String, bool)>,
    pub(crate) diff_title: String,
    pub(crate) diff_text: String,
    pub(crate) split_diff: bool,
    pub(crate) diff_scroll: ScrollHandle,
    pub(crate) list_scroll: ScrollHandle,
    pub(crate) detail_scroll: ScrollHandle,
    pub(crate) message: String,
    pub(crate) stage_all: bool,
    pub(crate) focus: GitFocus,
    pub(crate) branch_name: String,
    pub(crate) selected_branch: Option<String>,
    pub(crate) tag_name: String,
    pub(crate) stash_message: String,
    pub(crate) stash_include_untracked: bool,
    pub(crate) commits: Vec<CommitInfo>,
    pub(crate) graph: Vec<GraphRow>,
    pub(crate) history_limit: usize,
    pub(crate) history_error: Option<String>,
    pub(crate) selected_commit: Option<String>,
    pub(crate) selected_commit_file: Option<String>,
    pub(crate) commit_detail: Option<CommitDetail>,
    pub(crate) commit_diff: String,
    pub(crate) branches: Vec<BranchInfo>,
    pub(crate) tags: Vec<TagInfo>,
    pub(crate) stashes: Vec<StashInfo>,
    pub(crate) remotes: Vec<RemoteInfo>,
    pub(crate) tree_rev: String,
    pub(crate) tree_filter: String,
    pub(crate) tree_files: Vec<TreeEntry>,
    pub(crate) tree_error: Option<String>,
    pub(crate) workflows: Vec<WorkflowFile>,
    pub(crate) workflow_index: usize,
    pub(crate) gh_available: Option<bool>,
    pub(crate) runs: Vec<WorkflowRun>,
    pub(crate) runs_loaded: bool,
    pub(crate) runs_error: Option<String>,
    pub(crate) selected_run: Option<u64>,
    pub(crate) run_jobs: Vec<WorkflowRunJob>,
    pub(crate) run_log: Option<String>,
    pub(crate) run_log_failed_only: bool,
    pub(crate) trigger_branch: String,
    pub(crate) job_status: Option<String>,
    pub(crate) run_states: HashMap<u64, String>,
    pub(crate) job_tx: Sender<GitJobResult>,
    pub(crate) job_rx: Receiver<GitJobResult>,
}

impl GitState {
    pub(crate) fn new() -> Self {
        let (job_tx, job_rx) = mpsc::channel();
        Self {
            tab: GitTab::Changes,
            loaded_root: String::new(),
            ready: false,
            is_repo: false,
            error: None,
            flash: None,
            status: RepoStatus::default(),
            status_loaded: false,
            status_error: None,
            selected_entry: None,
            diff_title: String::new(),
            diff_text: String::new(),
            split_diff: false,
            diff_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            message: String::new(),
            stage_all: false,
            focus: GitFocus::None,
            branch_name: String::new(),
            selected_branch: None,
            tag_name: String::new(),
            stash_message: String::new(),
            stash_include_untracked: true,
            commits: Vec::new(),
            graph: Vec::new(),
            history_limit: 60,
            history_error: None,
            selected_commit: None,
            selected_commit_file: None,
            commit_detail: None,
            commit_diff: String::new(),
            branches: Vec::new(),
            tags: Vec::new(),
            stashes: Vec::new(),
            remotes: Vec::new(),
            tree_rev: String::new(),
            tree_filter: String::new(),
            tree_files: Vec::new(),
            tree_error: None,
            workflows: Vec::new(),
            workflow_index: 0,
            gh_available: None,
            runs: Vec::new(),
            runs_loaded: false,
            runs_error: None,
            selected_run: None,
            run_jobs: Vec::new(),
            run_log: None,
            run_log_failed_only: false,
            trigger_branch: String::new(),
            job_status: None,
            run_states: HashMap::new(),
            job_tx,
            job_rx,
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

pub(crate) fn git_age(timestamp_secs: i64) -> String {
    if timestamp_secs <= 0 {
        return String::new();
    }
    let now = anuket_ide::sdk::now_ms() / 1000;
    let delta = (now - timestamp_secs).max(0);
    if delta < 60 {
        format!("{delta}s ago")
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3600)
    } else if delta < 86_400 * 30 {
        format!("{}d ago", delta / 86_400)
    } else {
        format!("{}mo ago", delta / (86_400 * 30))
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Render a unix timestamp as `YYYY-MM-DD HH:MM` (UTC).
pub(crate) fn format_unix(timestamp_secs: i64) -> String {
    if timestamp_secs <= 0 {
        return "—".to_string();
    }
    let days = timestamp_secs.div_euclid(86_400);
    let tod = timestamp_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60
    )
}

fn refresh_status(state: &mut GitState, service: &GitService) {
    match service.status() {
        Ok(status) => {
            state.status = status;
            state.status_loaded = true;
            state.status_error = None;
            if let Some((path, staged)) = state.selected_entry.clone() {
                let still = state.status.entries.iter().any(|entry| {
                    entry.path == path
                        && if staged {
                            entry.staged()
                        } else {
                            entry.unstaged() || entry.conflicted
                        }
                });
                if !still {
                    state.selected_entry = None;
                    state.diff_text.clear();
                    state.diff_title.clear();
                }
            }
        }
        Err(err) => {
            state.status_error = Some(err.to_string());
        }
    }
}

fn refresh_history(state: &mut GitState, service: &GitService) {
    match service.log_with_graph(state.history_limit) {
        Ok((commits, graph)) => {
            state.commits = commits;
            state.graph = graph;
            state.history_error = None;
        }
        Err(err) => {
            // Unborn repositories have no commits yet; treat that as empty.
            let message = err.to_string();
            state.commits.clear();
            state.graph.clear();
            state.history_error = if message.contains("does not have any commits")
                || message.contains("bad default revision")
                || message.contains("unknown revision")
            {
                None
            } else {
                Some(message)
            };
        }
    }
    if let Some(sha) = state.selected_commit.clone() {
        if !state.commits.iter().any(|commit| commit.sha == sha) {
            state.selected_commit = None;
            state.selected_commit_file = None;
            state.commit_detail = None;
            state.commit_diff.clear();
        }
    }
}

fn refresh_branches(state: &mut GitState, service: &GitService) {
    state.branches = service.branches().unwrap_or_default();
    state.tags = service.tags().unwrap_or_default();
    state.stashes = service.stashes().unwrap_or_default();
    state.remotes = service.remotes().unwrap_or_default();
    if let Some(name) = state.selected_branch.clone() {
        if !state.branches.iter().any(|branch| branch.name == name) {
            state.selected_branch = None;
        }
    }
}

fn refresh_tree(state: &mut GitState, service: &GitService) {
    let rev = state.tree_rev.trim();
    let rev_arg = if rev.is_empty() { None } else { Some(rev) };
    match service.tree_files(rev_arg) {
        Ok(files) => {
            state.tree_files = files;
            state.tree_error = None;
        }
        Err(err) => {
            state.tree_files.clear();
            state.tree_error = Some(err.to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// Shell operations
// ---------------------------------------------------------------------------

impl Shell {
    fn git_service(&self) -> GitService {
        GitService::open(&self.model.project_root)
    }

    fn git_flash_ok(&mut self, message: &str) {
        self.git.flash = Some(message.to_string());
    }

    fn git_fail(&mut self, action: &str, detail: &str) {
        let message = format!("{action} failed: {detail}");
        self.git.flash = Some(message.clone());
        self.model.push_notification(
            NotificationDraft::new(
                NotificationLevel::Error,
                NotificationCategory::Git,
                &format!("Git {action} failed"),
            )
            .body(message)
            .source("git")
            .dedupe(&format!("git-fail-{action}"))
            .action(ActionKind::OpenSurface, "Open Git Studio", "git"),
        );
    }

    /// Called when switching into the Git Studio surface.
    pub(crate) fn prepare_git_surface(&mut self, cx: &mut Context<Self>) {
        let root = self.model.project_root.clone();
        if !self.git.ready || self.git.loaded_root != root {
            self.git_refresh_all(cx);
        } else if self.git.is_repo {
            let service = self.git_service();
            refresh_status(&mut self.git, &service);
            cx.notify();
        }
    }

    pub(crate) fn git_refresh_all(&mut self, cx: &mut Context<Self>) {
        let root = self.model.project_root.clone();
        self.git.loaded_root = root.clone();
        self.git.ready = true;
        if root.trim().is_empty() {
            self.git.is_repo = false;
            self.git.error = Some("No project root is configured.".to_string());
            cx.notify();
            return;
        }
        let service = GitService::open(&root);
        let is_repo = service.is_repo();
        self.git.is_repo = is_repo;
        if !is_repo {
            self.git.error = None;
            self.git.status = RepoStatus::default();
            self.git.status_loaded = false;
            self.git.selected_entry = None;
            self.git.diff_text.clear();
            self.git.commits.clear();
            self.git.graph.clear();
            self.git.selected_commit = None;
            self.git.commit_detail = None;
            self.git.commit_diff.clear();
            self.git.branches.clear();
            self.git.tags.clear();
            self.git.stashes.clear();
            self.git.remotes.clear();
            self.git.tree_files.clear();
            self.git.workflows.clear();
            self.git.runs.clear();
            self.git.runs_loaded = false;
            self.git.gh_available = None;
            cx.notify();
            return;
        }
        self.git.error = None;
        self.git.gh_available = Some(service.gh_available());
        refresh_status(&mut self.git, &service);
        refresh_history(&mut self.git, &service);
        refresh_branches(&mut self.git, &service);
        refresh_tree(&mut self.git, &service);
        self.git.workflows = service.workflows();
        if self.git.workflow_index >= self.git.workflows.len() {
            self.git.workflow_index = 0;
        }
        cx.notify();
    }

    /// Reload local repository state without probing `gh`.
    fn git_reload(&mut self, cx: &mut Context<Self>) {
        let service = self.git_service();
        if service.is_repo() {
            self.git.is_repo = true;
            refresh_status(&mut self.git, &service);
            refresh_history(&mut self.git, &service);
            refresh_branches(&mut self.git, &service);
            refresh_tree(&mut self.git, &service);
            self.git.workflows = service.workflows();
            if self.git.workflow_index >= self.git.workflows.len() {
                self.git.workflow_index = 0;
            }
            self.refresh_ide_diff_baselines();
        }
        cx.notify();
    }

    pub(crate) fn git_set_tab(&mut self, tab: GitTab, cx: &mut Context<Self>) {
        self.git.tab = tab;
        self.git.focus = GitFocus::None;
        cx.notify();
    }

    pub(crate) fn git_init(&mut self, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.init() {
            Ok(()) => {
                self.git_flash_ok("Initialized empty Git repository");
                self.model.push_notification(
                    NotificationDraft::new(
                        NotificationLevel::Success,
                        NotificationCategory::Git,
                        "Repository initialized",
                    )
                    .body("Created a new git repository in the project root.")
                    .source("git")
                    .dedupe("git-init")
                    .action(ActionKind::OpenSurface, "Open Git Studio", "git"),
                );
            }
            Err(err) => self.git_fail("init", &err.to_string()),
        }
        self.git_refresh_all(cx);
    }

    pub(crate) fn git_select_entry(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        let service = self.git_service();
        self.git.selected_entry = Some((path.clone(), staged));
        self.git.diff_title = format!(
            "{} · {}",
            path,
            if staged { "staged" } else { "working tree" }
        );
        self.git.diff_text = match service.diff_for(&path, staged) {
            Ok(text) => text,
            Err(err) => format!("Could not compute diff: {err}"),
        };
        self.git.diff_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(crate) fn git_stage_path(&mut self, path: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        let result = service.stage(&[path.clone()]);
        match result {
            Ok(()) => self.git_flash_ok(&format!("Staged {path}")),
            Err(err) => self.git_fail("stage", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.stage_all() {
            Ok(()) => self.git_flash_ok("Staged all changes"),
            Err(err) => self.git_fail("stage all", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_unstage_path(&mut self, path: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.unstage(&[path.clone()]) {
            Ok(()) => self.git_flash_ok(&format!("Unstaged {path}")),
            Err(err) => self.git_fail("unstage", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.unstage_all() {
            Ok(()) => self.git_flash_ok("Unstaged all changes"),
            Err(err) => self.git_fail("unstage all", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_discard_path(&mut self, path: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.discard(&[path.clone()]) {
            Ok(()) => {
                self.git_flash_ok(&format!("Discarded changes in {path}"));
                self.git.selected_entry = None;
                self.git.diff_text.clear();
                self.git.diff_title.clear();
            }
            Err(err) => self.git_fail("discard", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_commit(&mut self, cx: &mut Context<Self>) {
        let message = self.git.message.trim().to_string();
        if message.is_empty() {
            self.git.flash = Some("Write a commit message first".to_string());
            self.git.focus = GitFocus::Message;
            cx.notify();
            return;
        }
        let service = self.git_service();
        self.git.focus = GitFocus::None;
        match service.commit(&message, self.git.stage_all) {
            Ok(commit) => {
                self.git.message.clear();
                self.git.selected_entry = None;
                self.git.diff_text.clear();
                self.git.diff_title.clear();
                self.git_flash_ok(&format!(
                    "Committed {} · {}",
                    commit.short_sha,
                    truncate(&commit.subject, 40)
                ));
                self.model.push_notification(
                    NotificationDraft::new(
                        NotificationLevel::Success,
                        NotificationCategory::Git,
                        &format!("Committed {}", commit.short_sha),
                    )
                    .body(message.clone())
                    .source("git")
                    .dedupe(&format!("git-commit-{}", commit.sha))
                    .action(ActionKind::OpenSurface, "Open Git Studio", "git"),
                );
            }
            Err(err) => self.git_fail("commit", &err.to_string()),
        }
        self.git_reload(cx);
    }

    // ------------------------------------------------------------- history

    pub(crate) fn git_select_commit(&mut self, sha: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        self.git.selected_commit = Some(sha.clone());
        self.git.selected_commit_file = None;
        self.git.commit_detail = match service.commit_detail(&sha) {
            Ok(detail) => Some(detail),
            Err(err) => {
                self.git_fail("show commit", &err.to_string());
                None
            }
        };
        self.git.commit_diff = match service.commit_diff(&sha, None) {
            Ok(text) => text,
            Err(err) => format!("Could not load commit diff: {err}"),
        };
        self.git.detail_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(crate) fn git_select_commit_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(sha) = self.git.selected_commit.clone() else {
            return;
        };
        let service = self.git_service();
        self.git.selected_commit_file = Some(path.clone());
        self.git.commit_diff = match service.commit_diff(&sha, Some(&path)) {
            Ok(text) => text,
            Err(err) => format!("Could not load diff for {path}: {err}"),
        };
        self.git.detail_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(crate) fn git_show_full_commit_diff(&mut self, cx: &mut Context<Self>) {
        let Some(sha) = self.git.selected_commit.clone() else {
            return;
        };
        let service = self.git_service();
        self.git.selected_commit_file = None;
        self.git.commit_diff = match service.commit_diff(&sha, None) {
            Ok(text) => text,
            Err(err) => format!("Could not load commit diff: {err}"),
        };
        self.git.detail_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(crate) fn git_load_more_history(&mut self, cx: &mut Context<Self>) {
        self.git.history_limit = (self.git.history_limit + 60).min(600);
        let service = self.git_service();
        refresh_history(&mut self.git, &service);
        cx.notify();
    }

    pub(crate) fn git_browse_commit_tree(&mut self, sha: String, cx: &mut Context<Self>) {
        self.git.tree_rev = sha;
        self.git.tree_filter.clear();
        self.git.tab = GitTab::Tree;
        self.git.focus = GitFocus::None;
        let service = self.git_service();
        refresh_tree(&mut self.git, &service);
        cx.notify();
    }

    // ------------------------------------------------------------ branches

    pub(crate) fn git_select_branch(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.git.selected_branch = name;
        cx.notify();
    }

    pub(crate) fn git_checkout_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.checkout_branch(&name) {
            Ok(()) => {
                self.git_flash_ok(&format!("Checked out {name}"));
                self.git.selected_branch = Some(name);
            }
            Err(err) => self.git_fail("checkout", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_create_branch(&mut self, checkout: bool, cx: &mut Context<Self>) {
        let name = self.git.branch_name.trim().to_string();
        if name.is_empty() {
            self.git.flash = Some("Enter a branch name first".to_string());
            self.git.focus = GitFocus::Branch;
            cx.notify();
            return;
        }
        let service = self.git_service();
        match service.create_branch(&name, checkout) {
            Ok(()) => {
                self.git.branch_name.clear();
                self.git.focus = GitFocus::None;
                self.git.selected_branch = Some(name.clone());
                self.git_flash_ok(&format!(
                    "{} {name}",
                    if checkout {
                        "Created and checked out"
                    } else {
                        "Created"
                    }
                ));
            }
            Err(err) => self.git_fail("branch", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_delete_branch(&mut self, name: String, force: bool, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.delete_branch(&name, force) {
            Ok(()) => {
                self.git_flash_ok(&format!("Deleted branch {name}"));
                if self.git.selected_branch.as_deref() == Some(name.as_str()) {
                    self.git.selected_branch = None;
                }
            }
            Err(err) => {
                let detail = err.to_string();
                self.git_fail(
                    "delete branch",
                    &format!("{detail} (use Force delete for unmerged branches)"),
                );
            }
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_merge_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.merge_branch(&name) {
            Ok(out) => self.git_flash_ok(&format!("Merged {name} · {}", truncate(&out, 60))),
            Err(err) => self.git_fail("merge", &err.to_string()),
        }
        self.git_reload(cx);
    }

    // --------------------------------------------------------------- tags

    pub(crate) fn git_create_tag(&mut self, cx: &mut Context<Self>) {
        let name = self.git.tag_name.trim().to_string();
        if name.is_empty() {
            self.git.flash = Some("Enter a tag name first".to_string());
            self.git.focus = GitFocus::Tag;
            cx.notify();
            return;
        }
        let service = self.git_service();
        match service.create_tag(&name, None) {
            Ok(()) => {
                self.git.tag_name.clear();
                self.git.focus = GitFocus::None;
                self.git_flash_ok(&format!("Created tag {name}"));
            }
            Err(err) => self.git_fail("tag", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_delete_tag(&mut self, name: String, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.delete_tag(&name) {
            Ok(()) => self.git_flash_ok(&format!("Deleted tag {name}")),
            Err(err) => self.git_fail("delete tag", &err.to_string()),
        }
        self.git_reload(cx);
    }

    // ------------------------------------------------------------- stashes

    pub(crate) fn git_stash_push(&mut self, cx: &mut Context<Self>) {
        let message = self.git.stash_message.trim().to_string();
        let message_arg = if message.is_empty() {
            None
        } else {
            Some(message.as_str())
        };
        let service = self.git_service();
        match service.stash_push(message_arg, self.git.stash_include_untracked) {
            Ok(()) => {
                self.git.stash_message.clear();
                self.git.focus = GitFocus::None;
                self.git_flash_ok("Stashed working tree changes");
            }
            Err(err) => self.git_fail("stash", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_stash_pop(&mut self, index: usize, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.stash_pop(index) {
            Ok(()) => self.git_flash_ok(&format!("Popped stash@{{{index}}}")),
            Err(err) => self.git_fail("stash pop", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_stash_apply(&mut self, index: usize, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.stash_apply(index) {
            Ok(()) => self.git_flash_ok(&format!("Applied stash@{{{index}}}")),
            Err(err) => self.git_fail("stash apply", &err.to_string()),
        }
        self.git_reload(cx);
    }

    pub(crate) fn git_stash_drop(&mut self, index: usize, cx: &mut Context<Self>) {
        let service = self.git_service();
        match service.stash_drop(index) {
            Ok(()) => self.git_flash_ok(&format!("Dropped stash@{{{index}}}")),
            Err(err) => self.git_fail("stash drop", &err.to_string()),
        }
        self.git_reload(cx);
    }

    // ---------------------------------------------------------------- tree

    pub(crate) fn git_reload_tree(&mut self, cx: &mut Context<Self>) {
        let service = self.git_service();
        refresh_tree(&mut self.git, &service);
        self.git.focus = GitFocus::None;
        let rev = if self.git.tree_rev.trim().is_empty() {
            "HEAD".to_string()
        } else {
            self.git.tree_rev.trim().to_string()
        };
        if self.git.tree_error.is_none() {
            self.git_flash_ok(&format!(
                "Loaded {} files at {rev}",
                self.git.tree_files.len()
            ));
        }
        cx.notify();
    }

    // ----------------------------------------------------------- workflows

    pub(crate) fn git_set_workflow(&mut self, index: usize, cx: &mut Context<Self>) {
        self.git.workflow_index = index;
        cx.notify();
    }

    pub(crate) fn git_refresh_runs(&mut self, cx: &mut Context<Self>) {
        if !self.git.is_repo {
            return;
        }
        let root = self.model.project_root.clone();
        let tx = self.git.job_tx.clone();
        self.git.job_status = Some("Loading workflow runs…".to_string());
        self.git.runs_error = None;
        thread::spawn(move || {
            let service = GitService::open(root);
            let result = service.workflow_runs(40).map_err(|err| err.to_string());
            let _ = tx.send(GitJobResult::Runs(result));
        });
        cx.notify();
    }

    pub(crate) fn git_select_run(&mut self, run_id: u64, cx: &mut Context<Self>) {
        let root = self.model.project_root.clone();
        let tx = self.git.job_tx.clone();
        self.git.selected_run = Some(run_id);
        self.git.run_jobs.clear();
        self.git.run_log = None;
        self.git.job_status = Some(format!("Loading jobs for run #{run_id}…"));
        thread::spawn(move || {
            let service = GitService::open(root);
            let result = service.workflow_run_jobs(run_id).map_err(|err| err.to_string());
            let _ = tx.send(GitJobResult::Jobs(run_id, result));
        });
        cx.notify();
    }

    pub(crate) fn git_load_run_log(&mut self, failed_only: bool, cx: &mut Context<Self>) {
        let Some(run_id) = self.git.selected_run else {
            return;
        };
        let root = self.model.project_root.clone();
        let tx = self.git.job_tx.clone();
        self.git.run_log_failed_only = failed_only;
        self.git.job_status = Some(if failed_only {
            format!("Loading failed-step log for run #{run_id}…")
        } else {
            format!("Loading log for run #{run_id}…")
        });
        thread::spawn(move || {
            let service = GitService::open(root);
            let result = service
                .workflow_run_log(run_id, failed_only)
                .map_err(|err| err.to_string());
            let _ = tx.send(GitJobResult::Log(run_id, failed_only, result));
        });
        cx.notify();
    }

    pub(crate) fn git_trigger_workflow(&mut self, cx: &mut Context<Self>) {
        let Some(workflow) = self.git.workflows.get(self.git.workflow_index).cloned() else {
            self.git.flash = Some("No workflow file found under .github/workflows".to_string());
            cx.notify();
            return;
        };
        let file = workflow
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&workflow.path)
            .to_string();
        let branch = self.git.trigger_branch.trim().to_string();
        let root = self.model.project_root.clone();
        let tx = self.git.job_tx.clone();
        self.git.job_status = Some(format!("Dispatching {file}…"));
        self.git.focus = GitFocus::None;
        thread::spawn(move || {
            let service = GitService::open(root);
            let branch_arg = if branch.is_empty() {
                None
            } else {
                Some(branch.as_str())
            };
            let result = service
                .trigger_workflow(&file, branch_arg)
                .map_err(|err| err.to_string());
            let _ = tx.send(GitJobResult::Trigger(file, result));
        });
        cx.notify();
    }

    /// Drain asynchronous `gh` job results. Returns true when anything changed.
    pub(crate) fn drain_git_jobs(&mut self) -> bool {
        let mut changed = false;
        loop {
            let result = match self.git.job_rx.try_recv() {
                Ok(result) => result,
                Err(_) => break,
            };
            changed = true;
            match result {
                GitJobResult::Runs(Ok(runs)) => {
                    for run in &runs {
                        let new_state = if run.status == "completed" {
                            "completed".to_string()
                        } else {
                            run.status.clone()
                        };
                        if let Some(prev) = self.git.run_states.get(&run.database_id) {
                            if prev != &new_state && run.status == "completed" {
                                let conclusion = run
                                    .conclusion
                                    .clone()
                                    .unwrap_or_else(|| "completed".to_string());
                                let url = if run.url.trim().is_empty() {
                                    None
                                } else {
                                    Some(run.url.as_str())
                                };
                                let draft = NotificationDraft::workflow_finished(
                                    &run.workflow_name,
                                    &conclusion,
                                    run.database_id,
                                    url,
                                );
                                self.model.push_notification(draft);
                            }
                        }
                    }
                    self.git.run_states = runs
                        .iter()
                        .map(|run| {
                            (
                                run.database_id,
                                if run.status == "completed" {
                                    "completed".to_string()
                                } else {
                                    run.status.clone()
                                },
                            )
                        })
                        .collect();
                    self.git.runs = runs;
                    self.git.runs_loaded = true;
                    self.git.runs_error = None;
                    self.git.job_status = None;
                }
                GitJobResult::Runs(Err(err)) => {
                    self.git.runs_loaded = true;
                    self.git.runs_error = Some(err);
                    self.git.job_status = None;
                }
                GitJobResult::Jobs(run_id, Ok(jobs)) => {
                    if self.git.selected_run == Some(run_id) {
                        self.git.run_jobs = jobs;
                    }
                    self.git.job_status = None;
                }
                GitJobResult::Jobs(_, Err(err)) => {
                    self.git.job_status = Some(format!("Failed to load jobs: {err}"));
                }
                GitJobResult::Log(run_id, failed_only, Ok(text)) => {
                    if self.git.selected_run == Some(run_id)
                        && self.git.run_log_failed_only == failed_only
                    {
                        self.git.run_log = Some(text);
                    }
                    self.git.job_status = None;
                }
                GitJobResult::Log(_, _, Err(err)) => {
                    self.git.job_status = Some(format!("Failed to load log: {err}"));
                }
                GitJobResult::Trigger(file, Ok(message)) => {
                    self.git.job_status = None;
                    self.git_flash_ok(&format!("Triggered {file}: {}", truncate(&message, 50)));
                    self.model.push_notification(
                        NotificationDraft::new(
                            NotificationLevel::Success,
                            NotificationCategory::Workflow,
                            &format!("Dispatched {file}"),
                        )
                        .body(message)
                        .source("github-actions")
                        .dedupe(&format!("workflow-trigger-{file}")),
                    );
                }
                GitJobResult::Trigger(file, Err(err)) => {
                    self.git.job_status = None;
                    self.git_fail("workflow run", &format!("{file}: {err}"));
                }
            }
        }
        changed
    }

    // ------------------------------------------------------------- keyboard

    fn git_append_text(&mut self, text: &str) {
        let target = match self.git.focus {
            GitFocus::Message => &mut self.git.message,
            GitFocus::Branch => &mut self.git.branch_name,
            GitFocus::Tag => &mut self.git.tag_name,
            GitFocus::Stash => &mut self.git.stash_message,
            GitFocus::TreeRev => &mut self.git.tree_rev,
            GitFocus::TreeFilter => &mut self.git.tree_filter,
            GitFocus::TriggerBranch => &mut self.git.trigger_branch,
            GitFocus::None => return,
        };
        target.push_str(text);
    }

    fn git_backspace(&mut self) -> bool {
        let target = match self.git.focus {
            GitFocus::Message => &mut self.git.message,
            GitFocus::Branch => &mut self.git.branch_name,
            GitFocus::Tag => &mut self.git.tag_name,
            GitFocus::Stash => &mut self.git.stash_message,
            GitFocus::TreeRev => &mut self.git.tree_rev,
            GitFocus::TreeFilter => &mut self.git.tree_filter,
            GitFocus::TriggerBranch => &mut self.git.trigger_branch,
            GitFocus::None => return false,
        };
        target.pop().is_some()
    }

    pub(crate) fn handle_git_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return;
        }
        if self.git.focus == GitFocus::None {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let cleaned = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                    self.git_append_text(&cleaned);
                    cx.notify();
                }
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "escape" => {
                self.git.focus = GitFocus::None;
                cx.notify();
            }
            "enter" => match self.git.focus {
                GitFocus::Message => self.git_commit(cx),
                GitFocus::Branch => self.git_create_branch(true, cx),
                GitFocus::Tag => self.git_create_tag(cx),
                GitFocus::Stash => self.git_stash_push(cx),
                GitFocus::TreeRev => self.git_reload_tree(cx),
                GitFocus::TreeFilter | GitFocus::TriggerBranch => {
                    self.git.focus = GitFocus::None;
                    cx.notify();
                }
                GitFocus::None => {}
            },
            "backspace" => {
                if self.git_backspace() {
                    cx.notify();
                }
            }
            "space" => {
                self.git_append_text(" ");
                cx.notify();
            }
            _ => {
                if let Some(text) = char_input(key, event.keystroke.key_char.as_deref(), mods) {
                    self.git_append_text(&text);
                    cx.notify();
                }
            }
        }
    }
}
