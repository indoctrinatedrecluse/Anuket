//! Rich Git Studio backend: status, staging, commits, branch/tag/stash
//! management, commit graph layout, repository tree, GitHub Actions workflow
//! definitions and live `gh` run inspection.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::GitService;

// ------------------------------------------------------------------ status

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    TypeChanged,
    Conflicted,
}

impl FileStatus {
    pub fn label(&self) -> &'static str {
        match self {
            FileStatus::Modified => "Modified",
            FileStatus::Added => "Added",
            FileStatus::Deleted => "Deleted",
            FileStatus::Renamed => "Renamed",
            FileStatus::Copied => "Copied",
            FileStatus::Untracked => "Untracked",
            FileStatus::TypeChanged => "Type changed",
            FileStatus::Conflicted => "Conflict",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            FileStatus::Modified => "M",
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Renamed => "R",
            FileStatus::Copied => "C",
            FileStatus::Untracked => "U",
            FileStatus::TypeChanged => "T",
            FileStatus::Conflicted => "!",
        }
    }

    pub fn color_key(&self) -> &'static str {
        match self {
            FileStatus::Modified | FileStatus::TypeChanged => "warn",
            FileStatus::Added | FileStatus::Untracked | FileStatus::Copied => "ok",
            FileStatus::Deleted | FileStatus::Conflicted => "bad",
            FileStatus::Renamed => "info",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusEntry {
    pub path: String,
    pub orig_path: Option<String>,
    pub index: Option<FileStatus>,
    pub worktree: Option<FileStatus>,
    pub untracked: bool,
    pub conflicted: bool,
}

impl StatusEntry {
    pub fn staged(&self) -> bool {
        !self.conflicted && self.index.is_some()
    }

    pub fn unstaged(&self) -> bool {
        !self.conflicted && (self.worktree.is_some() || self.untracked)
    }

    /// Short two-character porcelain badge (e.g. `M `, ` M`, `??`, `UU`).
    pub fn badge(&self) -> String {
        if self.untracked {
            return "??".to_string();
        }
        if self.conflicted {
            return "UU".to_string();
        }
        let x = self.index.map(|s| s.glyph()).unwrap_or(" ");
        let y = self.worktree.map(|s| s.glyph()).unwrap_or(" ");
        format!("{x}{y}")
    }
}

fn parse_status_char(c: char) -> Option<FileStatus> {
    match c {
        'M' => Some(FileStatus::Modified),
        'A' => Some(FileStatus::Added),
        'D' => Some(FileStatus::Deleted),
        'R' => Some(FileStatus::Renamed),
        'C' => Some(FileStatus::Copied),
        'T' => Some(FileStatus::TypeChanged),
        'U' => Some(FileStatus::Conflicted),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub detached: bool,
    pub unborn: bool,
    pub head_sha: Option<String>,
    pub head_subject: Option<String>,
    pub operation: Option<String>,
    pub entries: Vec<StatusEntry>,
}

impl RepoStatus {
    pub fn summary(&self) -> String {
        let staged = self.entries.iter().filter(|e| e.staged()).count();
        let unstaged = self.entries.iter().filter(|e| e.unstaged() && !e.untracked).count();
        let untracked = self.entries.iter().filter(|e| e.untracked).count();
        let conflicts = self.entries.iter().filter(|e| e.conflicted).count();
        let mut parts = Vec::new();
        if staged > 0 {
            parts.push(format!("{staged} staged"));
        }
        if unstaged > 0 {
            parts.push(format!("{unstaged} modified"));
        }
        if untracked > 0 {
            parts.push(format!("{untracked} untracked"));
        }
        if conflicts > 0 {
            parts.push(format!("{conflicts} conflicted"));
        }
        if parts.is_empty() {
            "clean".to_string()
        } else {
            parts.join(", ")
        }
    }

    pub fn is_clean(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn has_conflicts(&self) -> bool {
        self.entries.iter().any(|e| e.conflicted)
    }

    pub fn staged_entries(&self) -> Vec<&StatusEntry> {
        self.entries.iter().filter(|e| e.staged()).collect()
    }

    pub fn unstaged_entries(&self) -> Vec<&StatusEntry> {
        self.entries.iter().filter(|e| e.unstaged()).collect()
    }

    pub fn conflicted_entries(&self) -> Vec<&StatusEntry> {
        self.entries.iter().filter(|e| e.conflicted).collect()
    }
}

fn parse_branch_header(rest: &str, status: &mut RepoStatus) {
    let mut head = rest.trim();
    if let Some(idx) = head.find(" [") {
        let bracket = head[idx + 2..].trim_end_matches(']');
        for part in bracket.split(',') {
            let part = part.trim();
            if let Some(n) = part.strip_prefix("ahead ") {
                status.ahead = n.trim().parse().unwrap_or(0);
            }
            if let Some(n) = part.strip_prefix("behind ") {
                status.behind = n.trim().parse().unwrap_or(0);
            }
        }
        head = &head[..idx];
    }
    if let Some(name) = head.strip_prefix("No commits yet on ") {
        status.branch = Some(name.trim().to_string());
        status.unborn = true;
        return;
    }
    if head.starts_with("HEAD (no branch)") || head.starts_with("HEAD detached") {
        status.detached = true;
        return;
    }
    if let Some((local, upstream)) = head.split_once("...") {
        status.branch = Some(local.trim().to_string());
        status.upstream = Some(upstream.trim().to_string());
    } else {
        status.branch = Some(head.trim().to_string());
    }
}

/// Parse `git status --porcelain=v1 -b` output.
pub fn parse_status(text: &str) -> RepoStatus {
    let mut status = RepoStatus::default();
    for raw in text.lines() {
        if let Some(rest) = raw.strip_prefix("## ") {
            parse_branch_header(rest, &mut status);
            continue;
        }
        if raw.len() < 3 {
            continue;
        }
        let chars: Vec<char> = raw.chars().collect();
        let x = chars[0];
        let y = chars[1];
        let path_part: String = chars[3..].iter().collect();
        let path_part = path_part.trim_end_matches('\r');
        if x == '?' && y == '?' {
            status.entries.push(StatusEntry {
                path: path_part.to_string(),
                orig_path: None,
                index: None,
                worktree: Some(FileStatus::Untracked),
                untracked: true,
                conflicted: false,
            });
            continue;
        }
        if x == '!' && y == '!' {
            continue;
        }
        let conflicted = matches!(
            (x, y),
            ('D', 'D') | ('A', 'U') | ('U', 'D') | ('U', 'A') | ('D', 'U') | ('A', 'A') | ('U', 'U')
        );
        let (path, orig_path) = match path_part.split_once(" -> ") {
            Some((old, new)) => (new.trim().to_string(), Some(old.trim().to_string())),
            None => (path_part.to_string(), None),
        };
        status.entries.push(StatusEntry {
            path,
            orig_path,
            index: parse_status_char(x),
            worktree: parse_status_char(y),
            untracked: false,
            conflicted,
        });
    }
    status
}

// ------------------------------------------------------------------ commits

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommitInfo {
    pub sha: String,
    pub short_sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub subject: String,
    pub body: String,
    pub refs: Vec<String>,
}

impl CommitInfo {
    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

const LOG_FORMAT: &str = "%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D%x1f%b%x1e";

fn parse_commit_records(text: &str) -> Vec<CommitInfo> {
    let mut out = Vec::new();
    for record in text.split('\x1e') {
        let record = record.trim_start_matches(['\n', '\r']);
        if record.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.split('\x1f').collect();
        if fields.len() < 8 || fields[0].trim().is_empty() {
            continue;
        }
        let refs = fields[7]
            .split(", ")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        out.push(CommitInfo {
            sha: fields[0].trim().to_string(),
            short_sha: fields[1].trim().to_string(),
            parents: fields[2]
                .split_whitespace()
                .map(|s| s.to_string())
                .collect(),
            author: fields[3].to_string(),
            email: fields[4].to_string(),
            timestamp: fields[5].trim().parse().unwrap_or(0),
            subject: fields[6].to_string(),
            refs,
            body: fields.get(8).map(|s| s.trim().to_string()).unwrap_or_default(),
        });
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from_lane: usize,
    pub to_lane: usize,
    pub parent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphRow {
    pub sha: String,
    pub lane: usize,
    /// Lanes after this commit (each holds the SHA expected next on that lane).
    pub lanes: Vec<Option<String>>,
    pub edges: Vec<GraphEdge>,
}

/// Assign graph lanes for a commit list sorted newest-first.
pub fn compute_graph(commits: &[CommitInfo]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for commit in commits {
        let lane = match lanes
            .iter()
            .position(|slot| slot.as_deref() == Some(commit.sha.as_str()))
        {
            Some(idx) => {
                lanes[idx] = None;
                idx
            }
            None => match lanes.iter().position(Option::is_none) {
                Some(idx) => idx,
                None => {
                    lanes.push(None);
                    lanes.len() - 1
                }
            },
        };
        let mut edges = Vec::new();
        for (idx, parent) in commit.parents.iter().enumerate() {
            let target = if let Some(pos) = lanes
                .iter()
                .position(|slot| slot.as_deref() == Some(parent.as_str()))
            {
                pos
            } else if idx == 0 && lanes[lane].is_none() {
                lanes[lane] = Some(parent.clone());
                lane
            } else if let Some(pos) = lanes.iter().position(Option::is_none) {
                lanes[pos] = Some(parent.clone());
                pos
            } else {
                lanes.push(Some(parent.clone()));
                lanes.len() - 1
            };
            edges.push(GraphEdge {
                from_lane: lane,
                to_lane: target,
                parent: parent.clone(),
            });
        }
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
        rows.push(GraphRow {
            sha: commit.sha.clone(),
            lane,
            lanes: lanes.clone(),
            edges,
        });
    }
    rows
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitDetail {
    pub commit: CommitInfo,
    pub files: Vec<CommitFile>,
    pub additions: usize,
    pub deletions: usize,
}

// ---------------------------------------------------------------- branches

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchInfo {
    pub name: String,
    pub short_sha: String,
    pub upstream: Option<String>,
    pub current: bool,
    pub remote: bool,
    pub subject: String,
    pub timestamp: i64,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagInfo {
    pub name: String,
    pub short_sha: String,
    pub annotated: bool,
    pub message: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StashInfo {
    pub index: usize,
    pub sha: String,
    pub message: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    pub kind: String,
    pub size: u64,
}

// --------------------------------------------------------------- workflows

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub name: String,
    pub uses: Option<String>,
    pub run: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowJob {
    pub id: String,
    pub name: String,
    pub runs_on: Vec<String>,
    pub steps: Vec<WorkflowStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowFile {
    pub path: String,
    pub name: String,
    pub triggers: Vec<String>,
    pub jobs: Vec<WorkflowJob>,
}

fn yaml_get<'a>(node: &'a yaml_rust::Yaml, key: &str) -> Option<&'a yaml_rust::Yaml> {
    node.as_hash()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

fn yaml_string(node: &yaml_rust::Yaml) -> Option<String> {
    match node {
        yaml_rust::Yaml::String(s) => Some(s.clone()),
        yaml_rust::Yaml::Integer(i) => Some(i.to_string()),
        yaml_rust::Yaml::Real(r) => Some(r.clone()),
        yaml_rust::Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Parse a GitHub Actions workflow YAML file.
pub fn parse_workflow(path: &str, text: &str) -> Option<WorkflowFile> {
    let docs = yaml_rust::YamlLoader::load_from_str(text).ok()?;
    let doc = docs.first()?;
    let fallback_name = std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "workflow".to_string());
    let name = yaml_get(doc, "name")
        .and_then(yaml_string)
        .unwrap_or(fallback_name);
    let mut triggers = Vec::new();
    if let Some(on) = yaml_get(doc, "on") {
        match on {
            yaml_rust::Yaml::String(s) => triggers.push(s.clone()),
            yaml_rust::Yaml::Array(items) => {
                triggers.extend(items.iter().filter_map(yaml_string));
            }
            yaml_rust::Yaml::Hash(map) => {
                for (key, _) in map {
                    if let Some(s) = yaml_string(key) {
                        triggers.push(s);
                    }
                }
            }
            _ => {}
        }
    }
    let mut jobs = Vec::new();
    if let Some(jobs_node) = yaml_get(doc, "jobs").and_then(|n| n.as_hash()) {
        for (job_key, job_node) in jobs_node {
            let Some(id) = yaml_string(job_key) else {
                continue;
            };
            let job_name = yaml_get(job_node, "name")
                .and_then(yaml_string)
                .unwrap_or_else(|| id.clone());
            let runs_on = match yaml_get(job_node, "runs-on") {
                Some(yaml_rust::Yaml::String(s)) => vec![s.clone()],
                Some(yaml_rust::Yaml::Array(items)) => {
                    items.iter().filter_map(yaml_string).collect()
                }
                Some(yaml_rust::Yaml::Hash(map)) => map
                    .iter()
                    .filter_map(|(k, v)| {
                        let group = yaml_string(k)?;
                        let values = match v {
                            yaml_rust::Yaml::Array(items) => items
                                .iter()
                                .filter_map(yaml_string)
                                .collect::<Vec<_>>()
                                .join(", "),
                            other => yaml_string(other).unwrap_or_default(),
                        };
                        Some(format!("{group}: {values}"))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let mut steps = Vec::new();
            if let Some(step_nodes) = yaml_get(job_node, "steps").and_then(|n| n.as_vec()) {
                for (idx, step_node) in step_nodes.iter().enumerate() {
                    let uses = yaml_get(step_node, "uses").and_then(yaml_string);
                    let run = yaml_get(step_node, "run").and_then(yaml_string);
                    let step_name = yaml_get(step_node, "name")
                        .and_then(yaml_string)
                        .or_else(|| {
                            uses.as_ref()
                                .map(|u| format!("Run {u}"))
                                .or_else(|| {
                                    run.as_ref().map(|r| {
                                        let first = r.lines().next().unwrap_or("").trim();
                                        let short: String = first.chars().take(48).collect();
                                        format!("Run {short}")
                                    })
                                })
                        })
                        .unwrap_or_else(|| format!("Step {}", idx + 1));
                    steps.push(WorkflowStep {
                        name: step_name,
                        uses,
                        run,
                    });
                }
            }
            jobs.push(WorkflowJob {
                id,
                name: job_name,
                runs_on,
                steps,
            });
        }
    }
    Some(WorkflowFile {
        path: path.to_string(),
        name,
        triggers,
        jobs,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRunStep {
    pub number: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRunJob {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(rename = "startedAt", default)]
    pub started_at: Option<String>,
    #[serde(rename = "completedAt", default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub steps: Vec<WorkflowRunStep>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRun {
    #[serde(rename = "databaseId")]
    pub database_id: u64,
    #[serde(rename = "displayTitle", default)]
    pub display_title: String,
    #[serde(rename = "workflowName", default)]
    pub workflow_name: String,
    #[serde(rename = "headBranch", default)]
    pub head_branch: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(rename = "createdAt", default)]
    pub created_at: String,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: String,
    #[serde(default)]
    pub url: String,
}

impl WorkflowRun {
    /// Normalised state: queued / in_progress / completed outcome.
    pub fn state_label(&self) -> String {
        match self.status.as_str() {
            "completed" => self
                .conclusion
                .clone()
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "completed".to_string()),
            "in_progress" => "in progress".to_string(),
            "queued" | "waiting" | "pending" => "queued".to_string(),
            other => other.to_string(),
        }
    }

    pub fn is_success(&self) -> bool {
        self.status == "completed" && self.conclusion.as_deref() == Some("success")
    }

    pub fn is_failure(&self) -> bool {
        self.status == "completed"
            && matches!(
                self.conclusion.as_deref(),
                Some("failure" | "timed_out" | "cancelled" | "startup_failure")
            )
    }
}

#[derive(Deserialize)]
struct JobsEnvelope {
    #[serde(default)]
    jobs: Vec<WorkflowRunJob>,
}

// ------------------------------------------------------------ GitService API

impl GitService {
    pub fn status(&self) -> anyhow::Result<RepoStatus> {
        let text = self.git(&[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-b",
        ])?;
        let mut status = parse_status(&text);
        status.operation = self.in_progress_operation();
        if let Ok((true, sha, _)) = self.git_output(&["rev-parse", "HEAD"]) {
            status.head_sha = Some(sha.trim().to_string());
        }
        if let Ok((true, subject, _)) = self.git_output(&["log", "-1", "--format=%s"]) {
            let subject = subject.trim();
            if !subject.is_empty() {
                status.head_subject = Some(subject.to_string());
            }
        }
        Ok(status)
    }

    fn in_progress_operation(&self) -> Option<String> {
        let (ok, dir, _) = self.git_output(&["rev-parse", "--git-dir"]).ok()?;
        if !ok {
            return None;
        }
        let dir = dir.trim();
        let git_dir = if std::path::Path::new(dir).is_absolute() {
            PathBuf::from(dir)
        } else {
            self.root.join(dir)
        };
        let markers = [
            ("rebase-merge", "REBASING"),
            ("rebase-apply", "REBASING"),
            ("MERGE_HEAD", "MERGING"),
            ("CHERRY_PICK_HEAD", "CHERRY-PICKING"),
            ("REVERT_HEAD", "REVERTING"),
            ("BISECT_LOG", "BISECTING"),
        ];
        for (marker, label) in markers {
            if git_dir.join(marker).exists() {
                return Some(label.to_string());
            }
        }
        None
    }

    pub fn init(&self) -> anyhow::Result<()> {
        let (ok, _, _) = self.git_output(&["init", "-b", "main"])?;
        if !ok {
            self.git(&["init"])?;
        }
        Ok(())
    }

    pub fn stage(&self, paths: &[String]) -> anyhow::Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = vec!["add", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.git(&args)?;
        Ok(())
    }

    pub fn stage_all(&self) -> anyhow::Result<()> {
        self.git(&["add", "-A"])?;
        Ok(())
    }

    pub fn unstage(&self, paths: &[String]) -> anyhow::Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = vec!["reset", "-q", "HEAD", "--"];
        args.extend(paths.iter().map(String::as_str));
        let (ok, _, _) = self.git_output(&args)?;
        if !ok {
            let mut fallback = vec!["rm", "-r", "--cached", "--ignore-unmatch", "-q", "--"];
            fallback.extend(paths.iter().map(String::as_str));
            self.git(&fallback)?;
        }
        Ok(())
    }

    pub fn unstage_all(&self) -> anyhow::Result<()> {
        let (ok, _, _) = self.git_output(&["reset", "-q", "HEAD"])?;
        if !ok {
            let _ = self.git_output(&["rm", "-r", "--cached", "--ignore-unmatch", "-q", "."])?;
        }
        Ok(())
    }

    /// Discard working-tree changes: tracked files are checked out from HEAD,
    /// untracked files/directories are removed.
    pub fn discard(&self, paths: &[String]) -> anyhow::Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let status = self.status()?;
        for path in paths {
            let entry = status.entries.iter().find(|e| &e.path == path);
            if entry.map(|e| e.untracked).unwrap_or(false) {
                let target = self.root.join(path);
                if target.is_dir() {
                    let _ = fs::remove_dir_all(&target);
                } else {
                    let _ = fs::remove_file(&target);
                }
            } else {
                self.git(&["checkout", "--", path.as_str()])?;
            }
        }
        Ok(())
    }

    pub fn commit(&self, message: &str, stage_all: bool) -> anyhow::Result<CommitInfo> {
        if message.trim().is_empty() {
            anyhow::bail!("commit message is empty");
        }
        if stage_all {
            self.stage_all()?;
        }
        let (ok, _, stderr) = self.git_output(&["commit", "-m", message])?;
        if !ok {
            let detail = stderr.trim();
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    "git commit failed".to_string()
                } else {
                    detail.to_string()
                }
            );
        }
        self.head_commit()
    }

    pub fn head_commit(&self) -> anyhow::Result<CommitInfo> {
        self.log(1)?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("repository has no commits"))
    }

    pub fn log(&self, limit: usize) -> anyhow::Result<Vec<CommitInfo>> {
        let limit = limit.clamp(1, 1000);
        let limit_arg = format!("--max-count={limit}");
        let format_arg = format!("--format={LOG_FORMAT}");
        let text = self.git(&["log", &limit_arg, &format_arg])?;
        Ok(parse_commit_records(&text))
    }

    /// Log plus graph layout rows aligned by index.
    pub fn log_with_graph(&self, limit: usize) -> anyhow::Result<(Vec<CommitInfo>, Vec<GraphRow>)> {
        let commits = self.log(limit)?;
        let graph = compute_graph(&commits);
        Ok((commits, graph))
    }

    pub fn commit_detail(&self, rev: &str) -> anyhow::Result<CommitDetail> {
        let format_arg = format!("--format={LOG_FORMAT}");
        let text = self.git(&["log", "-1", &format_arg, rev])?;
        let commit = parse_commit_records(&text)
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("commit {rev} not found"))?;
        let numstat = self.git(&["show", "--numstat", "--format=", "--no-renames", rev])?;
        let name_status = self.git(&["show", "--name-status", "--format=", rev]).unwrap_or_default();
        let mut status_map = std::collections::HashMap::new();
        for line in name_status.lines() {
            let mut parts = line.split('\t');
            if let (Some(status), Some(path)) = (parts.next(), parts.next()) {
                status_map.insert(path.trim().to_string(), status.trim().to_string());
            }
        }
        let mut files = Vec::new();
        let mut total_add = 0usize;
        let mut total_del = 0usize;
        for line in numstat.lines() {
            let mut parts = line.split('\t');
            let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let binary = add == "-" || del == "-";
            let additions = add.parse().unwrap_or(0);
            let deletions = del.parse().unwrap_or(0);
            total_add += additions;
            total_del += deletions;
            let path = path.trim().to_string();
            let status = status_map.get(&path).cloned().unwrap_or_else(|| "M".to_string());
            files.push(CommitFile {
                path,
                old_path: None,
                status,
                additions,
                deletions,
                binary,
            });
        }
        Ok(CommitDetail {
            commit,
            files,
            additions: total_add,
            deletions: total_del,
        })
    }

    /// Unified diff of a commit, optionally limited to one path.
    pub fn commit_diff(&self, rev: &str, path: Option<&str>) -> anyhow::Result<String> {
        let mut args = vec!["show", "--no-color", "--format=medium", "--patch", rev];
        if let Some(path) = path.filter(|p| !p.trim().is_empty()) {
            args.push("--");
            args.push(path);
        }
        self.git(&args)
    }

    // ------------------------------------------------------------ branches

    pub fn branches(&self) -> anyhow::Result<Vec<BranchInfo>> {
        let text = self.git(&[
            "for-each-ref",
            "refs/heads",
            "refs/remotes",
            "--format=%(refname)%1f%(refname:short)%1f%(objectname:short)%1f%(upstream:short)%1f%(HEAD)%1f%(subject)%1f%(committerdate:unix)",
        ])?;
        let mut out = Vec::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\x1f').collect();
            if fields.len() < 7 {
                continue;
            }
            let full = fields[0].trim();
            let name = fields[1].trim().to_string();
            if full.starts_with("refs/remotes/") && name.ends_with("/HEAD") {
                continue;
            }
            let remote = full.starts_with("refs/remotes/");
            let current = fields[4].trim() == "*";
            let upstream = Some(fields[3].trim().to_string()).filter(|s| !s.is_empty());
            let mut ahead = 0;
            let mut behind = 0;
            if let Some(up) = &upstream {
                if let Ok((true, counts, _)) =
                    self.git_output(&["rev-list", "--left-right", "--count", &format!("{name}...{up}")])
                {
                    let parts: Vec<&str> = counts.split_whitespace().collect();
                    if parts.len() == 2 {
                        ahead = parts[0].parse().unwrap_or(0);
                        behind = parts[1].parse().unwrap_or(0);
                    }
                }
            }
            out.push(BranchInfo {
                name,
                short_sha: fields[2].trim().to_string(),
                upstream,
                current,
                remote,
                subject: fields[5].trim().to_string(),
                timestamp: fields[6].trim().parse().unwrap_or(0),
                ahead,
                behind,
            });
        }
        out.sort_by(|a, b| {
            b.current
                .cmp(&a.current)
                .then_with(|| a.remote.cmp(&b.remote))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    pub fn create_branch(&self, name: &str, checkout: bool) -> anyhow::Result<()> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("branch name is empty");
        }
        if checkout {
            self.git(&["checkout", "-b", name])?;
        } else {
            self.git(&["branch", name])?;
        }
        Ok(())
    }

    pub fn checkout_branch(&self, name: &str) -> anyhow::Result<()> {
        self.git(&["checkout", name])?;
        Ok(())
    }

    pub fn delete_branch(&self, name: &str, force: bool) -> anyhow::Result<()> {
        self.git(&["branch", if force { "-D" } else { "-d" }, name])?;
        Ok(())
    }

    pub fn merge_branch(&self, name: &str) -> anyhow::Result<String> {
        let out = self.git(&["merge", "--no-edit", name])?;
        Ok(out.trim().to_string())
    }

    pub fn tags(&self) -> anyhow::Result<Vec<TagInfo>> {
        let text = self.git(&[
            "for-each-ref",
            "refs/tags",
            "--sort=-creatordate",
            "--format=%(refname:short)%1f%(objectname:short)%1f%(objecttype)%1f%(subject)%1f%(creatordate:unix)",
        ])?;
        let mut out = Vec::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\x1f').collect();
            if fields.len() < 5 {
                continue;
            }
            out.push(TagInfo {
                name: fields[0].trim().to_string(),
                short_sha: fields[1].trim().to_string(),
                annotated: fields[2].trim() == "tag",
                message: fields[3].trim().to_string(),
                timestamp: fields[4].trim().parse().unwrap_or(0),
            });
        }
        Ok(out)
    }

    pub fn create_tag(&self, name: &str, message: Option<&str>) -> anyhow::Result<()> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("tag name is empty");
        }
        match message.filter(|m| !m.trim().is_empty()) {
            Some(message) => {
                self.git(&["tag", "-a", name, "-m", message])?;
            }
            None => {
                self.git(&["tag", name])?;
            }
        }
        Ok(())
    }

    pub fn delete_tag(&self, name: &str) -> anyhow::Result<()> {
        self.git(&["tag", "-d", name])?;
        Ok(())
    }

    pub fn stashes(&self) -> anyhow::Result<Vec<StashInfo>> {
        let text = self.git(&["stash", "list", "--format=%gd%x1f%H%x1f%ct%x1f%gs"])?;
        let mut out = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            let fields: Vec<&str> = line.split('\x1f').collect();
            if fields.len() < 4 {
                continue;
            }
            out.push(StashInfo {
                index: idx,
                sha: fields[1].trim().to_string(),
                message: fields[3].trim().to_string(),
                timestamp: fields[2].trim().parse().unwrap_or(0),
            });
        }
        Ok(out)
    }

    pub fn stash_push(&self, message: Option<&str>, include_untracked: bool) -> anyhow::Result<()> {
        let mut args = vec!["stash", "push"];
        if include_untracked {
            args.push("--include-untracked");
        }
        if let Some(message) = message.filter(|m| !m.trim().is_empty()) {
            args.push("-m");
            args.push(message);
        }
        let out = self.git(&args)?;
        if out.trim().contains("No local changes") {
            anyhow::bail!("no local changes to stash");
        }
        Ok(())
    }

    pub fn stash_pop(&self, index: usize) -> anyhow::Result<()> {
        self.git(&["stash", "pop", &format!("stash@{{{index}}}")])?;
        Ok(())
    }

    pub fn stash_apply(&self, index: usize) -> anyhow::Result<()> {
        self.git(&["stash", "apply", &format!("stash@{{{index}}}")])?;
        Ok(())
    }

    pub fn stash_drop(&self, index: usize) -> anyhow::Result<()> {
        self.git(&["stash", "drop", &format!("stash@{{{index}}}")])?;
        Ok(())
    }

    pub fn remotes(&self) -> anyhow::Result<Vec<RemoteInfo>> {
        let text = self.git(&["remote", "-v"])?;
        let mut out: Vec<RemoteInfo> = Vec::new();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(name), Some(url), Some(kind)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            if kind != "(fetch)" {
                continue;
            }
            if !out.iter().any(|r| r.name == name) {
                out.push(RemoteInfo {
                    name: name.to_string(),
                    url: url.to_string(),
                });
            }
        }
        Ok(out)
    }

    /// Files tracked at `rev` (defaults to HEAD). Empty when HEAD is unborn.
    pub fn tree_files(&self, rev: Option<&str>) -> anyhow::Result<Vec<TreeEntry>> {
        let rev = rev.unwrap_or("HEAD");
        let (ok, text, _) = self.git_output(&["ls-tree", "-r", "-l", rev])?;
        if !ok {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for line in text.lines() {
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let parts: Vec<&str> = meta.split_whitespace().collect();
            if parts.len() < 4 {
                continue;
            }
            out.push(TreeEntry {
                path: path.trim().to_string(),
                kind: parts[1].to_string(),
                size: parts[3].parse().unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Unified diff for a working-tree file (staged or not), including
    /// untracked files rendered against an empty baseline.
    pub fn diff_for(&self, path: &str, staged: bool) -> anyhow::Result<String> {
        if staged {
            return self.git(&["diff", "--cached", "--", path]);
        }
        let (ok, diff, _) = self.git_output(&["diff", "--", path])?;
        if ok && !diff.trim().is_empty() {
            return Ok(diff);
        }
        let status = self.status()?;
        let untracked = status
            .entries
            .iter()
            .any(|e| e.path == path && e.untracked);
        if untracked {
            let full = self.root.join(path);
            let content = fs::read_to_string(&full).unwrap_or_else(|_| "<binary file>".to_string());
            return Ok(crate::unified_diff_named(
                "",
                &content,
                "/dev/null",
                &format!("b/{path}"),
            ));
        }
        Ok(diff)
    }

    // ----------------------------------------------------------- workflows

    pub fn workflows(&self) -> Vec<WorkflowFile> {
        let dir = self.root.join(".github").join("workflows");
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("yml") | Some("yaml")
                )
            })
            .collect();
        files.sort();
        let mut out = Vec::new();
        for path in files {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let relative = path
                .strip_prefix(&self.root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if let Some(workflow) = parse_workflow(&relative, &text) {
                out.push(workflow);
            }
        }
        out
    }

    pub fn gh_available(&self) -> bool {
        self.git_output_external("gh", &["--version"])
            .map(|(ok, _, _)| ok)
            .unwrap_or(false)
    }

    fn git_output_external(&self, program: &str, args: &[&str]) -> anyhow::Result<(bool, String, String)> {
        let out = std::process::Command::new(program)
            .args(args)
            .current_dir(&self.root)
            .output()?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    pub fn workflow_runs(&self, limit: usize) -> anyhow::Result<Vec<WorkflowRun>> {
        let limit = limit.clamp(1, 100);
        let limit_arg = limit.to_string();
        let (ok, stdout, stderr) = self.git_output_external(
            "gh",
            &[
                "run",
                "list",
                "--limit",
                &limit_arg,
                "--json",
                "databaseId,displayTitle,workflowName,headBranch,event,status,conclusion,createdAt,updatedAt,url",
            ],
        )?;
        if !ok {
            anyhow::bail!("{}", stderr.trim());
        }
        let runs: Vec<WorkflowRun> = serde_json::from_str(stdout.trim())?;
        Ok(runs)
    }

    pub fn workflow_run_jobs(&self, run_id: u64) -> anyhow::Result<Vec<WorkflowRunJob>> {
        let id = run_id.to_string();
        let (ok, stdout, stderr) = self.git_output_external("gh", &["run", "view", &id, "--json", "jobs"])?;
        if !ok {
            anyhow::bail!("{}", stderr.trim());
        }
        let envelope: JobsEnvelope = serde_json::from_str(stdout.trim())?;
        Ok(envelope.jobs)
    }

    pub fn workflow_run_log(&self, run_id: u64, failed_only: bool) -> anyhow::Result<String> {
        let id = run_id.to_string();
        let flag = if failed_only { "--log-failed" } else { "--log" };
        let (ok, stdout, stderr) = self.git_output_external("gh", &["run", "view", &id, flag])?;
        if !ok && stdout.trim().is_empty() {
            anyhow::bail!("{}", stderr.trim());
        }
        Ok(stdout)
    }

    pub fn trigger_workflow(&self, workflow: &str, branch: Option<&str>) -> anyhow::Result<String> {
        let mut args = vec!["workflow", "run", workflow];
        if let Some(branch) = branch.filter(|b| !b.trim().is_empty()) {
            args.push("--ref");
            args.push(branch);
        }
        let (ok, stdout, stderr) = self.git_output_external("gh", &args)?;
        if !ok {
            anyhow::bail!("{}", stderr.trim());
        }
        Ok(if stdout.trim().is_empty() {
            "workflow dispatch requested".to_string()
        } else {
            stdout.trim().to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> (PathBuf, GitService) {
        let root = std::env::temp_dir().join(format!("anuket-git-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let service = GitService::open(&root);
        service.init().unwrap();
        service.git(&["config", "user.email", "anuket@example.test"]).unwrap();
        service.git(&["config", "user.name", "Anuket Test"]).unwrap();
        (root, service)
    }

    #[test]
    fn parses_porcelain_status_variants() {
        let text = "## main...origin/main [ahead 2, behind 1]\n M src/lib.rs\nM  src/main.rs\n?? notes.txt\nUU conflict.rs\nR  old.rs -> new.rs\n";
        let status = parse_status(text);
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        assert_eq!(status.entries.len(), 5);
        assert!(status.entries[0].unstaged() && !status.entries[0].staged());
        assert_eq!(status.entries[0].badge(), " M");
        assert!(status.entries[1].staged());
        assert_eq!(status.entries[1].badge(), "M ");
        assert!(status.entries[2].untracked);
        assert!(status.entries[3].conflicted);
        assert_eq!(status.entries[4].orig_path.as_deref(), Some("old.rs"));
        assert_eq!(status.entries[4].path, "new.rs");
        assert_eq!(status.summary(), "2 staged, 1 modified, 1 untracked, 1 conflicted");
        assert!(status.has_conflicts());
    }

    #[test]
    fn commit_graph_assigns_lanes_for_merges() {
        let commits = vec![
            CommitInfo {
                sha: "m".into(),
                parents: vec!["a".into(), "b".into()],
                ..Default::default()
            },
            CommitInfo {
                sha: "a".into(),
                parents: vec!["base".into()],
                ..Default::default()
            },
            CommitInfo {
                sha: "b".into(),
                parents: vec!["base".into()],
                ..Default::default()
            },
            CommitInfo {
                sha: "base".into(),
                parents: vec![],
                ..Default::default()
            },
        ];
        let rows = compute_graph(&commits);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[0].edges.len(), 2);
        assert_eq!(rows[0].edges[0].to_lane, 0);
        assert_eq!(rows[0].edges[1].to_lane, 1);
        assert_eq!(rows[1].lane, 0);
        assert_eq!(rows[2].lane, 1);
        assert_eq!(rows[3].lane, 0);
        assert!(rows.iter().all(|r| r.lanes.len() <= 2));
    }

    #[test]
    fn parses_workflow_yaml_jobs_steps_and_triggers() {
        let yaml = r#"
name: CI
on:
  push:
    branches: [main]
  pull_request:
jobs:
  build:
    name: Build and test
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Run tests
        run: cargo test
  lint:
    runs-on: [self-hosted, linux]
    steps:
      - run: cargo fmt --check
"#;
        let workflow = parse_workflow(".github/workflows/ci.yml", yaml).unwrap();
        assert_eq!(workflow.name, "CI");
        assert_eq!(workflow.triggers, vec!["push", "pull_request"]);
        assert_eq!(workflow.jobs.len(), 2);
        assert_eq!(workflow.jobs[0].id, "build");
        assert_eq!(workflow.jobs[0].runs_on, vec!["ubuntu-latest"]);
        assert_eq!(workflow.jobs[0].steps.len(), 2);
        assert_eq!(workflow.jobs[0].steps[0].uses.as_deref(), Some("actions/checkout@v4"));
        assert!(workflow.jobs[0].steps[0].name.contains("actions/checkout"));
        assert_eq!(workflow.jobs[0].steps[1].name, "Run tests");
        assert_eq!(workflow.jobs[1].runs_on, vec!["self-hosted", "linux"]);
    }

    #[test]
    fn full_repository_lifecycle_stage_commit_branch_merge_tag_stash() {
        let (root, service) = temp_repo("lifecycle");
        assert!(service.is_repo());
        fs::write(root.join("a.txt"), "alpha\n").unwrap();
        let status = service.status().unwrap();
        assert_eq!(status.entries.len(), 1);
        assert!(status.entries[0].untracked);
        assert!(status.unborn);

        service.stage(&["a.txt".into()]).unwrap();
        let status = service.status().unwrap();
        assert_eq!(status.entries[0].index, Some(FileStatus::Added));
        service.unstage(&["a.txt".into()]).unwrap();
        assert!(service.status().unwrap().entries[0].untracked);
        service.stage_all().unwrap();
        let commit = service.commit("initial import", false).unwrap();
        assert_eq!(commit.subject, "initial import");
        assert_eq!(commit.parents.len(), 0);
        assert!(service.status().unwrap().is_clean());

        // Branch + merge.
        service.create_branch("feature", true).unwrap();
        let branches = service.branches().unwrap();
        assert!(branches.iter().any(|b| b.name == "feature" && b.current));
        assert!(branches.iter().any(|b| b.name == "main" && !b.current));
        fs::write(root.join("b.txt"), "beta\n").unwrap();
        service.commit("add b", true).unwrap();
        service.checkout_branch("main").unwrap();
        service.merge_branch("feature").unwrap();
        fs::write(root.join("b.txt"), "beta\ngamma\n").unwrap();
        service.stage_all().unwrap();
        let detail = service.commit_detail("HEAD").unwrap();
        assert_eq!(detail.files.len(), 1);
        assert_eq!(detail.files[0].path, "b.txt");
        assert_eq!(detail.files[0].additions, 1);
        service.commit("tweak b", false).unwrap();

        // History and graph.
        let (commits, graph) = service.log_with_graph(10).unwrap();
        assert_eq!(commits.len(), 3);
        assert_eq!(graph.len(), 3);
        assert!(commits.iter().any(|c| c.subject == "add b"));
        assert_eq!(service.log(1).unwrap()[0].subject, "tweak b");
        let head_detail = service.commit_detail("HEAD").unwrap();
        assert_eq!(head_detail.files.len(), 1);
        assert_eq!(head_detail.files[0].additions, 1);
        let commit_diff = service.commit_diff("HEAD", Some("b.txt")).unwrap();
        assert!(commit_diff.contains("+gamma"), "{commit_diff}");
        let full_diff = service.commit_diff("HEAD", None).unwrap();
        assert!(full_diff.contains("tweak b"), "{full_diff}");

        // Tags, stashes, remotes, tree.
        service.create_tag("v1.0.0", Some("release")).unwrap();
        let tags = service.tags().unwrap();
        assert_eq!(tags[0].name, "v1.0.0");
        assert!(tags[0].annotated);
        assert_eq!(tags[0].message, "release");

        fs::write(root.join("b.txt"), "stashed change\n").unwrap();
        service.stash_push(Some("wip"), true).unwrap();
        assert!(service.status().unwrap().is_clean());
        let stashes = service.stashes().unwrap();
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.contains("wip"));
        service.stash_pop(0).unwrap();
        let restored = fs::read_to_string(root.join("b.txt")).unwrap().replace("\r\n", "\n");
        assert_eq!(restored, "stashed change\n");

        let tree = service.tree_files(None).unwrap();
        let paths: Vec<&str> = tree.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"a.txt") && paths.contains(&"b.txt"));

        // Discard working tree change.
        service.discard(&["b.txt".into()]).unwrap();
        let restored = fs::read_to_string(root.join("b.txt")).unwrap().replace("\r\n", "\n");
        assert_eq!(restored, "beta\ngamma\n");

        // Diffs.
        fs::write(root.join("a.txt"), "alpha\nchanged\n").unwrap();
        let diff = service.diff_for("a.txt", false).unwrap();
        assert!(diff.contains("+changed"), "{diff}");
        fs::write(root.join("new.txt"), "brand new\n").unwrap();
        let diff = service.diff_for("new.txt", false).unwrap();
        assert!(diff.contains("+brand new"), "{diff}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_workflow_files_from_disk_and_parses_gh_json() {
        let (root, service) = temp_repo("workflows");
        fs::create_dir_all(root.join(".github/workflows")).unwrap();
        fs::write(
            root.join(".github/workflows/ci.yml"),
            "name: Build\non: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ok\n",
        )
        .unwrap();
        let workflows = service.workflows();
        assert_eq!(workflows.len(), 1);
        assert_eq!(workflows[0].name, "Build");
        assert_eq!(workflows[0].triggers, vec!["push", "pull_request"]);

        let runs: Vec<WorkflowRun> = serde_json::from_str(
            r#"[{"databaseId":42,"displayTitle":"Fix CI","workflowName":"Build","headBranch":"main","event":"push","status":"completed","conclusion":"success","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:01:00Z","url":"https://example.test/runs/42"}]"#,
        )
        .unwrap();
        assert_eq!(runs[0].database_id, 42);
        assert!(runs[0].is_success());
        assert_eq!(runs[0].state_label(), "success");
        let envelope: JobsEnvelope = serde_json::from_str(
            r#"{"jobs":[{"name":"test","status":"completed","conclusion":"success","steps":[{"number":1,"name":"Run","status":"completed","conclusion":"success"}]}]}"#,
        )
        .unwrap();
        assert_eq!(envelope.jobs.len(), 1);
        assert_eq!(envelope.jobs[0].steps[0].number, 1);
        let _ = fs::remove_dir_all(&root);
    }
}
