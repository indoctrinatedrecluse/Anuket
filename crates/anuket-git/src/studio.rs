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

    /// Case-insensitive free-text match against subject, body, author, email,
    /// hashes and refs. An empty query matches every commit.
    pub fn matches_query(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        [
            self.subject.as_str(),
            self.body.as_str(),
            self.author.as_str(),
            self.email.as_str(),
            self.sha.as_str(),
            self.short_sha.as_str(),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&needle))
            || self
                .refs
                .iter()
                .any(|entry| entry.to_lowercase().contains(&needle))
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

impl GraphRow {
    /// Lane index of a parent edge, if this row records one for `parent`.
    pub fn parent_lane(&self, parent: &str) -> Option<usize> {
        self.edges
            .iter()
            .find(|edge| edge.parent == parent)
            .map(|edge| edge.to_lane)
    }
}

/// Number of lanes a computed graph touches (0 when the history is empty).
pub fn graph_lane_count(rows: &[GraphRow]) -> usize {
    rows.iter().fold(0usize, |max, row| {
        let edges = row
            .edges
            .iter()
            .map(|edge| edge.from_lane.max(edge.to_lane) + 1)
            .max()
            .unwrap_or(0);
        max.max(row.lane + 1).max(row.lanes.len()).max(edges)
    })
}

/// Parent SHAs still expected on open lanes below the last rendered row.
/// Non-empty means the history window ends before every lane reached a root,
/// so older commits exist beyond the requested limit.
pub fn graph_open_lanes(rows: &[GraphRow]) -> Vec<String> {
    let Some(last) = rows.last() else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for slot in &last.lanes {
        if let Some(sha) = slot {
            if !out.iter().any(|existing| existing == sha) {
                out.push(sha.clone());
            }
        }
    }
    out
}

/// Whether the graph continues below the last row (open parent lanes).
pub fn graph_is_truncated(rows: &[GraphRow]) -> bool {
    rows.last()
        .map(|row| row.lanes.iter().any(Option::is_some))
        .unwrap_or(false)
}

/// Count merge commits in a history slice.
pub fn merge_count(commits: &[CommitInfo]) -> usize {
    commits.iter().filter(|commit| commit.is_merge()).count()
}

/// Filter a newest-first history slice by free-text query and/or merges-only.
pub fn filter_commits(commits: &[CommitInfo], query: &str, merges_only: bool) -> Vec<CommitInfo> {
    commits
        .iter()
        .filter(|commit| (!merges_only || commit.is_merge()) && commit.matches_query(query))
        .cloned()
        .collect()
}

/// Filter a history slice and recompute graph lanes over the visible subset.
pub fn filter_graph(
    commits: &[CommitInfo],
    query: &str,
    merges_only: bool,
) -> (Vec<CommitInfo>, Vec<GraphRow>) {
    let filtered = filter_commits(commits, query, merges_only);
    let rows = compute_graph(&filtered);
    (filtered, rows)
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

// ------------------------------------------------------------ hunk staging

/// A single unified-diff hunk. `lines` holds the raw hunk body lines
/// (without trailing `\n`) so callers can render or selectively apply them;
/// `raw` is the exact text needed to feed the hunk back to `git apply`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffHunk {
    pub index: usize,
    pub header: String,
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<String>,
    pub raw: String,
}

/// A parsed unified diff for one file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileDiff {
    pub header: String,
    pub hunks: Vec<DiffHunk>,
    pub binary: bool,
}

fn parse_hunk_range(token: &str) -> Option<(u32, u32)> {
    let mut parts = token.split(',');
    let start = parts.next()?.parse().ok()?;
    let len = match parts.next() {
        Some(text) => text.parse().ok()?,
        None => 1,
    };
    Some((start, len))
}

fn parse_hunk_header_line(line: &str) -> Option<(u32, u32, u32, u32)> {
    let line = line.trim_end_matches('\r');
    let rest = line.strip_prefix("@@ -")?;
    let (old, tail) = rest.split_once(" +")?;
    let new_part = tail.split(" @@").next()?;
    let (old_start, old_len) = parse_hunk_range(old)?;
    let (new_start, new_len) = parse_hunk_range(new_part)?;
    Some((old_start, old_len, new_start, new_len))
}

/// Parse a single-file unified diff into its header and hunks.
pub fn parse_file_diff(diff: &str) -> FileDiff {
    let mut result = FileDiff {
        binary: diff.contains("GIT binary patch") || diff.contains("Binary files "),
        ..Default::default()
    };
    if diff.trim().is_empty() {
        return result;
    }
    if result.binary {
        result.header = diff.to_string();
        return result;
    }
    let lines: Vec<&str> = diff.split('\n').collect();
    let mut idx = 0usize;
    let mut header_lines: Vec<&str> = Vec::new();
    while idx < lines.len() && !lines[idx].starts_with("@@") {
        header_lines.push(lines[idx]);
        idx += 1;
    }
    result.header = header_lines.join("\n");
    while idx < lines.len() {
        if !lines[idx].starts_with("@@") {
            idx += 1;
            continue;
        }
        let header = lines[idx].to_string();
        let Some((old_start, old_len, new_start, new_len)) = parse_hunk_header_line(&header) else {
            idx += 1;
            continue;
        };
        idx += 1;
        let mut added = 0usize;
        let mut removed = 0usize;
        let mut hunk_lines: Vec<String> = Vec::new();
        while idx < lines.len() {
            let line = lines[idx];
            if line.starts_with("@@") || line.starts_with("diff --git ") {
                break;
            }
            if line.starts_with('+') && !line.starts_with("+++") {
                added += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                removed += 1;
            }
            hunk_lines.push(line.to_string());
            idx += 1;
        }
        // `split('\n')` produces an empty tail element for a trailing newline;
        // drop it so the reconstructed raw hunk ends with a single newline.
        while matches!(hunk_lines.last(), Some(line) if line.is_empty()) {
            hunk_lines.pop();
        }
        let mut raw = String::new();
        raw.push_str(&header);
        raw.push('\n');
        for line in &hunk_lines {
            raw.push_str(line);
            raw.push('\n');
        }
        result.hunks.push(DiffHunk {
            index: result.hunks.len(),
            header: header.trim_end_matches('\r').to_string(),
            old_start,
            old_len,
            new_start,
            new_len,
            added,
            removed,
            lines: hunk_lines,
            raw,
        });
    }
    result
}

/// Build a partial hunk containing only the selected change lines. Unselected
/// added lines are dropped; unselected removed lines become context so the
/// remaining selection still applies cleanly against the index.
fn build_partial_hunk(hunk: &DiffHunk, selected: &[usize]) -> anyhow::Result<String> {
    use std::collections::HashSet;

    if selected.is_empty() {
        anyhow::bail!("no lines selected in this hunk");
    }
    if hunk.lines.iter().any(|line| line.starts_with('\\')) {
        anyhow::bail!(
            "file has no trailing newline; stage the whole hunk instead of individual lines"
        );
    }
    let selected_set: HashSet<usize> = selected.iter().copied().collect();
    let mut out_lines: Vec<String> = Vec::new();
    let mut old_len = 0u32;
    let mut new_len = 0u32;
    let mut kept_changes = 0usize;
    for (line_idx, line) in hunk.lines.iter().enumerate() {
        let Some(prefix) = line.chars().next() else {
            continue;
        };
        match prefix {
            '+' => {
                if selected_set.contains(&line_idx) {
                    out_lines.push(line.clone());
                    new_len += 1;
                    kept_changes += 1;
                }
            }
            '-' => {
                if selected_set.contains(&line_idx) {
                    out_lines.push(line.clone());
                    old_len += 1;
                    kept_changes += 1;
                } else {
                    let mut context = String::with_capacity(line.len());
                    context.push(' ');
                    context.push_str(&line[1..]);
                    out_lines.push(context);
                    old_len += 1;
                    new_len += 1;
                }
            }
            _ => {
                out_lines.push(line.clone());
                old_len += 1;
                new_len += 1;
            }
        }
    }
    if kept_changes == 0 {
        anyhow::bail!("no changed lines selected in this hunk");
    }
    let mut patch = String::new();
    patch.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        hunk.old_start, old_len, hunk.new_start, new_len
    ));
    for line in out_lines {
        patch.push_str(&line);
        patch.push('\n');
    }
    Ok(patch)
}

// -------------------------------------------------------- conflicts / sync

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictChoice {
    Ours,
    Theirs,
}

fn first_non_empty<'a>(first: &'a str, second: &'a str) -> &'a str {
    let first = first.trim();
    if !first.is_empty() {
        first
    } else {
        second.trim()
    }
}

// ------------------------------------------------------------ pull requests

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GhAuthor {
    #[serde(default)]
    pub login: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequestInfo {
    pub number: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub author: Option<GhAuthor>,
    #[serde(rename = "headRefName", default)]
    pub head_ref: String,
    #[serde(rename = "baseRefName", default)]
    pub base_ref: String,
    #[serde(default)]
    pub url: String,
    #[serde(rename = "isDraft", default)]
    pub is_draft: bool,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: String,
    #[serde(default)]
    pub additions: usize,
    #[serde(default)]
    pub deletions: usize,
}

impl PullRequestInfo {
    pub fn author_login(&self) -> &str {
        self.author
            .as_ref()
            .map(|author| author.login.as_str())
            .unwrap_or("")
    }

    pub fn state_label(&self) -> String {
        if self.is_draft {
            "draft".to_string()
        } else if self.state.is_empty() {
            "open".to_string()
        } else {
            self.state.to_lowercase()
        }
    }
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

    /// Amend the current HEAD commit. An empty/`None` message keeps the
    /// existing commit message (`--no-edit`).
    pub fn amend_commit(&self, message: Option<&str>, stage_all: bool) -> anyhow::Result<CommitInfo> {
        if stage_all {
            self.stage_all()?;
        }
        let message = message.map(str::trim).filter(|m| !m.is_empty());
        let mut args = vec!["commit", "--amend"];
        match message {
            Some(message) => {
                args.push("-m");
                args.push(message);
            }
            None => args.push("--no-edit"),
        }
        let (ok, _stdout, stderr) = self.git_output(&args)?;
        if !ok {
            let detail = stderr.trim();
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    "git commit --amend failed".to_string()
                } else {
                    detail.to_string()
                }
            );
        }
        self.head_commit()
    }

    /// Squash the last `count` commits into a single commit via a soft reset.
    pub fn squash_last(&self, count: usize, message: Option<&str>) -> anyhow::Result<CommitInfo> {
        if count < 2 {
            anyhow::bail!("squash needs at least 2 commits");
        }
        let (ok, count_text, _) = self.git_output(&["rev-list", "--count", "HEAD"])?;
        let total: usize = count_text.trim().parse().unwrap_or(0);
        if !ok || total < count + 1 {
            anyhow::bail!(
                "need at least {} commits to squash the last {count}",
                count + 1
            );
        }
        let target = format!("HEAD~{count}");
        let combined = match message.map(str::trim).filter(|m| !m.is_empty()) {
            Some(message) => message.to_string(),
            None => {
                let scope = format!("-{count}");
                let out = self.git(&["log", &scope, "--format=%s"])?;
                out.lines().rev().collect::<Vec<_>>().join("; ")
            }
        };
        self.git(&["reset", "--soft", &target])?;
        self.commit(&combined, false)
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

    /// Rebase the current branch onto `onto`. Conflicts leave the repository in
    /// rebasing state and are surfaced as an error so the UI can offer
    /// continue/abort controls.
    pub fn rebase_branch(&self, onto: &str) -> anyhow::Result<String> {
        let onto = onto.trim();
        if onto.is_empty() {
            anyhow::bail!("rebase target is empty");
        }
        let envs = [("GIT_EDITOR", ":"), ("GIT_SEQUENCE_EDITOR", ":")];
        let (ok, stdout, stderr) = self.git_env_output(&["rebase", onto], &envs)?;
        if !ok {
            let detail = first_non_empty(&stderr, &stdout);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("git rebase {onto} failed")
                } else {
                    detail.to_string()
                }
            );
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
        Ok(if out.trim().is_empty() {
            format!("Rebased onto {onto}")
        } else {
            out.trim().to_string()
        })
    }

    /// Abort whichever merge/rebase/cherry-pick/revert is in progress.
    pub fn abort_operation(&self) -> anyhow::Result<()> {
        let Some(operation) = self.in_progress_operation() else {
            anyhow::bail!("no merge, rebase, cherry-pick or revert is in progress");
        };
        match operation.as_str() {
            "MERGING" => {
                self.git(&["merge", "--abort"])?;
            }
            "REBASING" => {
                self.git(&["rebase", "--abort"])?;
            }
            "CHERRY-PICKING" => {
                self.git(&["cherry-pick", "--abort"])?;
            }
            "REVERTING" => {
                self.git(&["revert", "--abort"])?;
            }
            other => anyhow::bail!("cannot abort an in-progress {other} operation"),
        }
        Ok(())
    }

    /// Continue the in-progress operation after conflicts have been resolved.
    pub fn continue_operation(&self) -> anyhow::Result<String> {
        let Some(operation) = self.in_progress_operation() else {
            anyhow::bail!("no merge, rebase, cherry-pick or revert is in progress");
        };
        let envs = [("GIT_EDITOR", ":"), ("GIT_SEQUENCE_EDITOR", ":")];
        let args: &[&str] = match operation.as_str() {
            "MERGING" => &["commit", "--no-edit"],
            "REBASING" => &["rebase", "--continue"],
            "CHERRY-PICKING" => &["cherry-pick", "--continue"],
            "REVERTING" => &["revert", "--continue"],
            other => anyhow::bail!("cannot continue an in-progress {other} operation"),
        };
        let (ok, stdout, stderr) = self.git_env_output(args, &envs)?;
        if !ok {
            let detail = first_non_empty(&stderr, &stdout);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("could not continue {operation}")
                } else {
                    detail.to_string()
                }
            );
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
        Ok(if out.trim().is_empty() {
            format!("continued {operation}")
        } else {
            out.trim().to_string()
        })
    }

    /// Resolve a conflicted file by taking the current branch (`Ours`) or the
    /// incoming side (`Theirs`) and staging the result.
    pub fn resolve_conflict(&self, path: &str, choice: ConflictChoice) -> anyhow::Result<()> {
        let status = self.status()?;
        if !status
            .entries
            .iter()
            .any(|entry| entry.path == path && entry.conflicted)
        {
            anyhow::bail!("`{path}` is not a conflicted file");
        }
        let flag = match choice {
            ConflictChoice::Ours => "--ours",
            ConflictChoice::Theirs => "--theirs",
        };
        let (ok, _stdout, stderr) = self.git_output(&["checkout", flag, "--", path])?;
        if !ok {
            // A modify/delete conflict has no content on one side; removing the
            // path resolves in favour of the side that deleted it.
            let (removed, _out, rm_stderr) = self.git_output(&["rm", "-f", "--", path])?;
            if !removed {
                let detail = first_non_empty(&stderr, &rm_stderr);
                anyhow::bail!(
                    "{}",
                    if detail.is_empty() {
                        "conflict resolution failed".to_string()
                    } else {
                        detail.to_string()
                    }
                );
            }
            return Ok(());
        }
        self.git(&["add", "--", path])?;
        Ok(())
    }

    /// Mark a conflicted file as resolved without changing its contents.
    pub fn mark_resolved(&self, path: &str) -> anyhow::Result<()> {
        self.git(&["add", "--", path])?;
        Ok(())
    }

    pub fn cherry_pick(&self, rev: &str) -> anyhow::Result<String> {
        let rev = rev.trim();
        if rev.is_empty() {
            anyhow::bail!("no commit specified");
        }
        let envs = [("GIT_EDITOR", ":")];
        let (ok, stdout, stderr) = self.git_env_output(&["cherry-pick", rev], &envs)?;
        if !ok {
            let detail = first_non_empty(&stderr, &stdout);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("git cherry-pick {rev} failed")
                } else {
                    detail.to_string()
                }
            );
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
        Ok(out.trim().to_string())
    }

    pub fn revert_commit(&self, rev: &str) -> anyhow::Result<String> {
        let rev = rev.trim();
        if rev.is_empty() {
            anyhow::bail!("no commit specified");
        }
        let envs = [("GIT_EDITOR", ":")];
        let (ok, stdout, stderr) = self.git_env_output(&["revert", "--no-edit", rev], &envs)?;
        if !ok {
            let detail = first_non_empty(&stderr, &stdout);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("git revert {rev} failed")
                } else {
                    detail.to_string()
                }
            );
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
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

    /// Unified diff of a stash entry (including untracked files when supported).
    pub fn stash_diff(&self, index: usize) -> anyhow::Result<String> {
        let stash = format!("stash@{{{index}}}");
        let (ok, stdout, stderr) = self.git_output(&[
            "stash",
            "show",
            "-p",
            "--include-untracked",
            &stash,
        ])?;
        if ok {
            return Ok(stdout);
        }
        let (ok2, stdout2, stderr2) = self.git_output(&["stash", "show", "-p", &stash])?;
        if !ok2 {
            let detail = first_non_empty(&stderr2, &stderr);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("could not read {stash}")
                } else {
                    detail.to_string()
                }
            );
        }
        Ok(stdout2)
    }

    // ----------------------------------------------------------- hunk staging

    fn ensure_unified_diff(&self, path: &str, diff: &str) -> anyhow::Result<FileDiff> {
        let parsed = parse_file_diff(diff);
        if parsed.binary {
            anyhow::bail!("`{path}` is binary and cannot be partially staged");
        }
        if parsed.hunks.is_empty() {
            anyhow::bail!("`{path}` has no textual changes");
        }
        Ok(parsed)
    }

    fn apply_index_patch(&self, patch: &str, reverse: bool, action: &str) -> anyhow::Result<()> {
        let mut args = vec!["apply", "--cached", "--recount", "--whitespace=nowarn"];
        if reverse {
            args.push("--reverse");
        }
        args.push("-");
        let (ok, _stdout, stderr) = self.git_with_input(&args, patch)?;
        if !ok {
            let detail = stderr.trim();
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("git apply failed while trying to {action}")
                } else {
                    detail.to_string()
                }
            );
        }
        Ok(())
    }

    fn patch_for_hunks(diff: &FileDiff, hunks: &[String]) -> String {
        let mut patch = String::new();
        let header = diff.header.trim_end_matches('\n');
        if !header.is_empty() {
            patch.push_str(header);
            patch.push('\n');
        }
        for hunk in hunks {
            patch.push_str(hunk);
            if !hunk.ends_with('\n') {
                patch.push('\n');
            }
        }
        patch
    }

    /// Stage a single working-tree hunk into the index.
    pub fn stage_hunk(&self, path: &str, hunk_index: usize) -> anyhow::Result<()> {
        let diff = self.diff_for(path, false)?;
        let parsed = self.ensure_unified_diff(path, &diff)?;
        let hunk = parsed
            .hunks
            .get(hunk_index)
            .ok_or_else(|| anyhow::anyhow!("hunk {hunk_index} does not exist for `{path}`"))?;
        let patch = Self::patch_for_hunks(&parsed, std::slice::from_ref(&hunk.raw));
        self.apply_index_patch(&patch, false, "stage hunk")
    }

    /// Unstage a single staged hunk back into the working tree.
    pub fn unstage_hunk(&self, path: &str, hunk_index: usize) -> anyhow::Result<()> {
        let diff = self.diff_for(path, true)?;
        let parsed = self.ensure_unified_diff(path, &diff)?;
        let hunk = parsed
            .hunks
            .get(hunk_index)
            .ok_or_else(|| anyhow::anyhow!("hunk {hunk_index} does not exist for `{path}`"))?;
        let patch = Self::patch_for_hunks(&parsed, std::slice::from_ref(&hunk.raw));
        self.apply_index_patch(&patch, true, "unstage hunk")
    }

    /// Stage only the selected change lines of a working-tree hunk.
    pub fn stage_lines(
        &self,
        path: &str,
        hunk_index: usize,
        line_indices: &[usize],
    ) -> anyhow::Result<()> {
        let diff = self.diff_for(path, false)?;
        let parsed = self.ensure_unified_diff(path, &diff)?;
        let hunk = parsed
            .hunks
            .get(hunk_index)
            .ok_or_else(|| anyhow::anyhow!("hunk {hunk_index} does not exist for `{path}`"))?;
        let partial = build_partial_hunk(hunk, line_indices)?;
        let patch = Self::patch_for_hunks(&parsed, &[partial]);
        self.apply_index_patch(&patch, false, "stage selected lines")
    }

    /// Unstage only the selected change lines of a staged hunk.
    pub fn unstage_lines(
        &self,
        path: &str,
        hunk_index: usize,
        line_indices: &[usize],
    ) -> anyhow::Result<()> {
        let diff = self.diff_for(path, true)?;
        let parsed = self.ensure_unified_diff(path, &diff)?;
        let hunk = parsed
            .hunks
            .get(hunk_index)
            .ok_or_else(|| anyhow::anyhow!("hunk {hunk_index} does not exist for `{path}`"))?;
        let partial = build_partial_hunk(hunk, line_indices)?;
        let patch = Self::patch_for_hunks(&parsed, &[partial]);
        self.apply_index_patch(&patch, true, "unstage selected lines")
    }

    // ------------------------------------------------------------- remotes

    fn git_network(&self, args: &[&str], label: &str) -> anyhow::Result<String> {
        let envs = [("GIT_TERMINAL_PROMPT", "0")];
        let (ok, stdout, stderr) = self.git_env_output(args, &envs)?;
        if !ok {
            let detail = first_non_empty(&stderr, &stdout);
            anyhow::bail!(
                "{}",
                if detail.is_empty() {
                    format!("git {label} failed")
                } else {
                    detail.to_string()
                }
            );
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
        Ok(out.trim().to_string())
    }

    pub fn fetch(&self, remote: Option<&str>) -> anyhow::Result<String> {
        let mut args = vec!["fetch", "--prune"];
        if let Some(remote) = remote.map(str::trim).filter(|r| !r.is_empty()) {
            args.push(remote);
        }
        self.git_network(&args, "fetch")
    }

    pub fn pull(&self) -> anyhow::Result<String> {
        self.git_network(&["pull", "--no-edit"], "pull")
    }

    /// Push the current branch, setting its upstream on first push.
    pub fn push(&self) -> anyhow::Result<String> {
        let status = self.status()?;
        if status.detached {
            anyhow::bail!("cannot push a detached HEAD");
        }
        let branch = status
            .branch
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no current branch to push"))?;
        if status.upstream.is_some() {
            self.git_network(&["push"], "push")
        } else {
            let remote = self
                .remotes()?
                .first()
                .map(|remote| remote.name.clone())
                .unwrap_or_else(|| "origin".to_string());
            let args = ["push", "-u", remote.as_str(), branch.as_str()];
            self.git_network(&args, "push")
        }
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
            let content = match fs::read(&full) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(_) => return Ok(format!("Binary files /dev/null and b/{path} differ\n")),
                },
                Err(_) => return Ok(format!("Binary files /dev/null and b/{path} differ\n")),
            };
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

    // -------------------------------------------------------- pull requests

    pub fn pr_list(&self, limit: usize) -> anyhow::Result<Vec<PullRequestInfo>> {
        let limit = limit.clamp(1, 100).to_string();
        let (ok, stdout, stderr) = self.git_output_external(
            "gh",
            &[
                "pr",
                "list",
                "--state",
                "all",
                "--limit",
                &limit,
                "--json",
                "number,title,state,author,headRefName,baseRefName,url,isDraft,updatedAt,additions,deletions",
            ],
        )?;
        if !ok {
            anyhow::bail!("{}", first_non_empty(&stderr, &stdout));
        }
        let prs: Vec<PullRequestInfo> = serde_json::from_str(stdout.trim())?;
        Ok(prs)
    }

    pub fn pr_create(
        &self,
        title: &str,
        body: &str,
        base: Option<&str>,
        head: Option<&str>,
        draft: bool,
    ) -> anyhow::Result<String> {
        let title = title.trim();
        if title.is_empty() {
            anyhow::bail!("pull request title is empty");
        }
        let mut args: Vec<&str> = vec!["pr", "create", "--title", title, "--body", body];
        if let Some(base) = base.map(str::trim).filter(|b| !b.is_empty()) {
            args.push("--base");
            args.push(base);
        }
        if let Some(head) = head.map(str::trim).filter(|h| !h.is_empty()) {
            args.push("--head");
            args.push(head);
        }
        if draft {
            args.push("--draft");
        }
        let (ok, stdout, stderr) = self.git_output_external("gh", &args)?;
        if !ok {
            anyhow::bail!("{}", first_non_empty(&stderr, &stdout));
        }
        let url = stdout
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("");
        Ok(if url.is_empty() {
            "pull request created".to_string()
        } else {
            url.to_string()
        })
    }

    pub fn pr_checkout(&self, number: u64) -> anyhow::Result<String> {
        let number = number.to_string();
        let (ok, stdout, stderr) = self.git_output_external("gh", &["pr", "checkout", &number])?;
        if !ok {
            anyhow::bail!("{}", first_non_empty(&stderr, &stdout));
        }
        let out = format!("{}\n{}", stdout.trim(), stderr.trim());
        Ok(out.trim().to_string())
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

    fn sample_commit(sha: &str, parents: &[&str], subject: &str, author: &str, refs: &[&str]) -> CommitInfo {
        CommitInfo {
            sha: sha.into(),
            short_sha: sha.chars().take(7).collect(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: author.into(),
            subject: subject.into(),
            refs: refs.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn graph_helpers_linear_history() {
        let commits = vec![
            sample_commit("ccccccc", &["bbbbbbb"], "third", "Ada", &["HEAD -> main"]),
            sample_commit("bbbbbbb", &["aaaaaaa"], "second", "Ada", &[]),
            sample_commit("aaaaaaa", &[], "root", "Grace", &["tag: v1"]),
        ];
        let rows = compute_graph(&commits);
        assert_eq!(graph_lane_count(&rows), 1);
        assert!(rows.iter().all(|row| row.lane == 0));
        assert!(graph_open_lanes(&rows).is_empty());
        assert!(!graph_is_truncated(&rows));
        assert_eq!(merge_count(&commits), 0);
        assert_eq!(rows[0].parent_lane("bbbbbbb"), Some(0));
        assert_eq!(rows[0].parent_lane("missing"), None);
    }

    #[test]
    fn graph_helpers_octopus_merge_and_truncation() {
        let commits = vec![
            sample_commit("m", &["a", "b", "c"], "octopus", "Ada", &[]),
            sample_commit("a", &["base"], "a work", "Ada", &[]),
            sample_commit("b", &["base"], "b work", "Ada", &[]),
            sample_commit("c", &["base"], "c work", "Ada", &[]),
            sample_commit("base", &[], "base", "Ada", &[]),
        ];
        let rows = compute_graph(&commits);
        assert_eq!(rows[0].edges.len(), 3);
        assert_eq!(graph_lane_count(&rows), 3);
        assert_eq!(rows[0].parent_lane("a"), Some(0));
        assert_eq!(rows[0].parent_lane("b"), Some(1));
        assert_eq!(rows[0].parent_lane("c"), Some(2));
        assert!(!graph_is_truncated(&rows));

        // A truncated window leaves parents unresolved below the last row.
        let windowed = compute_graph(&commits[..4]);
        assert!(graph_is_truncated(&windowed));
        let open = graph_open_lanes(&windowed);
        assert_eq!(open, vec!["base".to_string()]);
    }

    #[test]
    fn graph_helpers_shallow_missing_parent() {
        // Shallow clones reference parents that are absent from the log.
        let commits = vec![
            sample_commit("tip", &["outside"], "shallow tip", "Ada", &[]),
            sample_commit("next", &["outside"], "second shallow", "Ada", &[]),
        ];
        let rows = compute_graph(&commits);
        assert_eq!(rows.len(), 2);
        assert!(graph_is_truncated(&rows));
        assert_eq!(graph_open_lanes(&rows), vec!["outside".to_string()]);
        assert!(graph_lane_count(&rows) <= 2);
    }

    #[test]
    fn filter_commits_and_graph_over_subset() {
        let commits = vec![
            sample_commit("m", &["a", "b"], "Merge feature/login", "Ada", &["HEAD -> main"]),
            sample_commit("a", &["base"], "Fix crash in parser", "Grace", &[]),
            sample_commit("b", &["base"], "Add login form", "Ada", &[]),
            sample_commit("base", &[], "Initial import", "Grace", &["tag: v0.1"]),
        ];
        assert_eq!(merge_count(&commits), 1);

        let logins = filter_commits(&commits, "login", false);
        assert_eq!(logins.len(), 2);
        assert_eq!(logins[0].sha, "m");
        assert_eq!(logins[1].sha, "b");

        // Author, short sha and refs are searchable too.
        assert_eq!(filter_commits(&commits, "grace", false).len(), 2);
        assert_eq!(filter_commits(&commits, "v0.1", false).len(), 1);
        assert_eq!(filter_commits(&commits, "add login", false).len(), 1);
        assert_eq!(filter_commits(&commits, "", true).len(), 1);
        assert_eq!(filter_commits(&commits, "", true)[0].sha, "m");
        assert!(filter_commits(&commits, "no such text", false).is_empty());

        let (filtered, rows) = filter_graph(&commits, "login", false);
        assert_eq!(filtered.len(), 2);
        assert_eq!(rows.len(), 2);
        // Lanes are recomputed over the visible subset: the merge opens a
        // second lane for its branch parent, and the omitted root stays open.
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[1].lane, 1);
        assert!(graph_is_truncated(&rows));
        let (linear, linear_rows) = filter_graph(&commits, "grace", false);
        assert_eq!(linear.len(), 2);
        assert!(linear_rows.iter().all(|row| row.lane == 0));
        assert!(!graph_is_truncated(&linear_rows));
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

    #[test]
    fn parses_file_diff_hunks_headers_and_counts() {
        let diff = "diff --git a/a.txt b/a.txt\nindex 1111111..2222222 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n line1\n-old\n+new\n line3\n@@ -10,2 +10,3 @@\n line10\n+added\n line11\n";
        let parsed = parse_file_diff(diff);
        assert!(!parsed.binary);
        assert!(parsed.header.starts_with("diff --git a/a.txt b/a.txt"));
        assert_eq!(parsed.hunks.len(), 2);
        let first = &parsed.hunks[0];
        assert_eq!(first.header, "@@ -1,3 +1,3 @@");
        assert_eq!((first.old_start, first.old_len), (1, 3));
        assert_eq!((first.new_start, first.new_len), (1, 3));
        assert_eq!((first.added, first.removed), (1, 1));
        assert_eq!(first.lines.len(), 4);
        assert!(first.raw.ends_with(" line3\n"));
        let second = &parsed.hunks[1];
        assert_eq!(second.index, 1);
        assert_eq!((second.old_start, second.old_len), (10, 2));
        assert_eq!((second.new_start, second.new_len), (10, 3));
        assert_eq!((second.added, second.removed), (1, 0));
    }

    #[test]
    fn stages_and_unstages_hunks_by_index() {
        let (root, service) = temp_repo("hunks");
        let base = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\n";
        fs::write(root.join("file.txt"), base).unwrap();
        service.stage_all().unwrap();
        service.commit("base", false).unwrap();

        let edited = "l1\nL2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nL14\nl15\n";
        fs::write(root.join("file.txt"), edited).unwrap();
        let diff = service.diff_for("file.txt", false).unwrap();
        assert_eq!(parse_file_diff(&diff).hunks.len(), 2);

        service.stage_hunk("file.txt", 0).unwrap();
        let staged = service.diff_for("file.txt", true).unwrap();
        assert!(staged.contains("+L2"), "{staged}");
        assert!(!staged.contains("+L14"), "{staged}");
        let unstaged = service.diff_for("file.txt", false).unwrap();
        assert!(!unstaged.contains("+L2"), "{unstaged}");
        assert!(unstaged.contains("+L14"), "{unstaged}");
        let entry = service
            .status()
            .unwrap()
            .entries
            .into_iter()
            .find(|entry| entry.path == "file.txt")
            .unwrap();
        assert!(entry.staged() && entry.unstaged());

        let staged_parsed = parse_file_diff(&staged);
        assert_eq!(staged_parsed.hunks.len(), 1);
        service.unstage_hunk("file.txt", 0).unwrap();
        assert!(service.diff_for("file.txt", true).unwrap().trim().is_empty());

        let diff = service.diff_for("file.txt", false).unwrap();
        assert_eq!(parse_file_diff(&diff).hunks.len(), 2);
        service.stage_hunk("file.txt", 1).unwrap();
        let staged = service.diff_for("file.txt", true).unwrap();
        assert!(staged.contains("+L14"), "{staged}");
        assert!(!staged.contains("+L2"), "{staged}");
        service.unstage(&["file.txt".into()]).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stages_and_unstages_selected_lines_including_untracked_files() {
        let (root, service) = temp_repo("lines");
        fs::write(root.join("file.txt"), "a\nb\nc\n").unwrap();
        service.stage_all().unwrap();
        service.commit("base", false).unwrap();

        fs::write(root.join("file.txt"), "a\nB1\nB2\nc\n").unwrap();
        let diff = service.diff_for("file.txt", false).unwrap();
        let parsed = parse_file_diff(&diff);
        assert_eq!(parsed.hunks.len(), 1);
        let add_b1 = parsed.hunks[0]
            .lines
            .iter()
            .position(|line| line == "+B1")
            .unwrap();
        service.stage_lines("file.txt", 0, &[add_b1]).unwrap();
        let staged = service.diff_for("file.txt", true).unwrap();
        assert!(staged.contains("+B1"), "{staged}");
        assert!(!staged.contains("+B2"), "{staged}");
        assert!(!staged.contains("-b"), "{staged}");

        let staged_parsed = parse_file_diff(&staged);
        let staged_add = staged_parsed.hunks[0]
            .lines
            .iter()
            .position(|line| line == "+B1")
            .unwrap();
        service
            .unstage_lines("file.txt", 0, &[staged_add])
            .unwrap();
        assert!(service.diff_for("file.txt", true).unwrap().trim().is_empty());

        fs::write(root.join("new.txt"), "x\ny\nz\n").unwrap();
        let diff = service.diff_for("new.txt", false).unwrap();
        let parsed = parse_file_diff(&diff);
        assert_eq!(parsed.hunks.len(), 1);
        let add_y = parsed.hunks[0]
            .lines
            .iter()
            .position(|line| line == "+y")
            .unwrap();
        service.stage_lines("new.txt", 0, &[add_y]).unwrap();
        let (ok, content, _) = service.git_output(&["show", ":new.txt"]).unwrap();
        assert!(ok);
        assert_eq!(content, "y\n");
        let staged = service.diff_for("new.txt", true).unwrap();
        assert!(staged.contains("+y"), "{staged}");
        assert!(!staged.contains("+x"), "{staged}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn amends_and_squashes_commits() {
        let (root, service) = temp_repo("amend");
        fs::write(root.join("a.txt"), "one\n").unwrap();
        service.commit("first", true).unwrap();
        fs::write(root.join("a.txt"), "two\n").unwrap();
        service.stage_all().unwrap();
        let amended = service.amend_commit(Some("first amended"), false).unwrap();
        assert_eq!(amended.subject, "first amended");
        assert_eq!(service.log(10).unwrap().len(), 1);

        fs::write(root.join("a.txt"), "three\n").unwrap();
        service.stage_all().unwrap();
        let amended = service.amend_commit(None, false).unwrap();
        assert_eq!(amended.subject, "first amended");
        assert_eq!(service.log(10).unwrap().len(), 1);

        fs::write(root.join("b.txt"), "b1\n").unwrap();
        service.commit("second", true).unwrap();
        fs::write(root.join("b.txt"), "b2\n").unwrap();
        service.commit("third", true).unwrap();
        assert_eq!(service.log(10).unwrap().len(), 3);
        let squashed = service.squash_last(2, None).unwrap();
        assert!(squashed.subject.contains("second"), "{}", squashed.subject);
        assert!(squashed.subject.contains("third"), "{}", squashed.subject);
        assert_eq!(service.log(10).unwrap().len(), 2);
        assert!(service.status().unwrap().is_clean());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_rebase_conflicts_and_aborts_and_continues_merges() {
        let (root, service) = temp_repo("conflicts");
        fs::write(root.join("conflict.txt"), "line\n").unwrap();
        service.commit("base", true).unwrap();
        service.create_branch("feature", true).unwrap();
        fs::write(root.join("conflict.txt"), "feature\n").unwrap();
        service.commit("feature change", true).unwrap();
        service.checkout_branch("main").unwrap();
        fs::write(root.join("conflict.txt"), "main\n").unwrap();
        service.commit("main change", true).unwrap();

        let err = service.rebase_branch("feature").unwrap_err().to_string();
        assert!(!err.is_empty());
        let status = service.status().unwrap();
        assert_eq!(status.operation.as_deref(), Some("REBASING"));
        assert!(status
            .entries
            .iter()
            .any(|entry| entry.path == "conflict.txt" && entry.conflicted));
        service
            .resolve_conflict("conflict.txt", ConflictChoice::Ours)
            .unwrap();
        assert!(!service
            .status()
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.conflicted));
        service.continue_operation().unwrap();
        let status = service.status().unwrap();
        assert!(status.operation.is_none());
        assert_eq!(
            fs::read_to_string(root.join("conflict.txt"))
                .unwrap()
                .trim(),
            "feature"
        );

        // Merge conflict + abort.
        service.checkout_branch("feature").unwrap();
        fs::write(root.join("conflict.txt"), "feature2\n").unwrap();
        service.commit("feature2", true).unwrap();
        service.checkout_branch("main").unwrap();
        fs::write(root.join("conflict.txt"), "main2\n").unwrap();
        service.commit("main2", true).unwrap();
        assert!(service.merge_branch("feature").is_err());
        assert_eq!(
            service.status().unwrap().operation.as_deref(),
            Some("MERGING")
        );
        service.abort_operation().unwrap();
        let status = service.status().unwrap();
        assert!(status.operation.is_none());
        assert_eq!(
            fs::read_to_string(root.join("conflict.txt"))
                .unwrap()
                .trim(),
            "main2"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stash_diff_push_pull_fetch_and_pr_json() {
        let (root, service) = temp_repo("sync");
        fs::write(root.join("a.txt"), "alpha\n").unwrap();
        service.commit("base", true).unwrap();

        let bare = root
            .parent()
            .unwrap()
            .join(format!("anuket-bare-{}.git", uuid::Uuid::new_v4()));
        let status = std::process::Command::new("git")
            .args(["init", "--bare", bare.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(status.status.success());
        service
            .git(&["remote", "add", "origin", bare.to_str().unwrap()])
            .unwrap();
        service.push().unwrap();
        assert!(service.status().unwrap().upstream.is_some());
        service.fetch(None).unwrap();
        service.pull().unwrap();

        fs::write(root.join("a.txt"), "wip\n").unwrap();
        service.stash_push(Some("wip stash"), false).unwrap();
        let diff = service.stash_diff(0).unwrap();
        assert!(diff.contains("+wip"), "{diff}");
        service.stash_pop(0).unwrap();

        let json = r#"[{"number":7,"title":"Add thing","state":"OPEN","author":{"login":"octo"},"headRefName":"feat","baseRefName":"main","url":"https://github.com/x/y/pull/7","isDraft":false,"updatedAt":"2026-01-02T03:04:05Z","additions":12,"deletions":3}]"#;
        let prs: Vec<PullRequestInfo> = serde_json::from_str(json).unwrap();
        assert_eq!(prs[0].number, 7);
        assert_eq!(prs[0].author_login(), "octo");
        assert_eq!(prs[0].state_label(), "open");
        assert_eq!(prs[0].additions, 12);
        let draft: PullRequestInfo = serde_json::from_str(
            r#"{"number":8,"title":"Draft","state":"OPEN","isDraft":true,"author":null}"#,
        )
        .unwrap();
        assert_eq!(draft.state_label(), "draft");
        assert_eq!(draft.author_login(), "");

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&bare);
    }
}
