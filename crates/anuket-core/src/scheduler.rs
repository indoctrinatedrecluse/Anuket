//! Parallel agent scheduler with git worktree isolation.
//!
//! [`Scheduler`] is a pure dependency / priority / concurrency state machine.
//! [`run_parallel`] drives it with real agents: every task runs in its own git
//! worktree (`.anuket/worktrees/<task>` on branch `anuket/task-<id>`) so
//! concurrent writers never touch the same working tree. When the project is
//! not a git repository (or has no commits yet) tasks fall back to the shared
//! project root.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use anuket_agent::{Agent, AgentRun};
use anuket_editor::DocumentService;
use anuket_events::EventBus;
use anuket_git::GitService;
use anuket_models::{ModelProvider, RunGuardrails};
use anuket_policy::PolicyEngine;
use anuket_storage::Storage;
use anuket_tools::ToolExecutor;
use anuket_workspace::Workspace;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Default maximum number of concurrently running tasks.
pub const DEFAULT_MAX_PARALLEL: usize = 4;
/// Directory (relative to the project root) holding task worktrees.
pub const DEFAULT_WORKTREE_DIR: &str = ".anuket/worktrees";
/// Pattern added to `.git/info/exclude` so the worktree directory is ignored.
pub const EXCLUDE_PATTERN: &str = ".anuket/";
/// Default branch prefix for task worktrees.
pub const DEFAULT_BRANCH_PREFIX: &str = "anuket/task-";
/// Default path (relative to the project root) for the task board file.
pub const DEFAULT_TASKS_FILE: &str = ".anuket/tasks.toml";

/// On-disk task graph format shared by `anuket run --tasks <file>` and the
/// desktop Orchestrator surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TasksFile {
    #[serde(default)]
    pub tasks: Vec<TaskFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskFileEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<usize>,
}

fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

impl TaskFileEntry {
    /// Convert the on-disk entry into a runnable task spec. A missing or blank
    /// title falls back to the task id.
    pub fn into_spec(self) -> TaskSpec {
        let mut spec = TaskSpec::new(self.id, self.prompt);
        if let Some(title) = self.title {
            if !title.trim().is_empty() {
                spec.title = title;
            }
        }
        spec.depends_on = self.depends_on;
        spec.priority = self.priority;
        spec.max_steps = self.max_steps;
        spec
    }
}

impl From<&TaskSpec> for TaskFileEntry {
    fn from(spec: &TaskSpec) -> Self {
        let title = if spec.title.trim().is_empty() || spec.title == spec.id {
            None
        } else {
            Some(spec.title.clone())
        };
        Self {
            id: spec.id.clone(),
            title,
            prompt: spec.prompt.clone(),
            depends_on: spec.depends_on.clone(),
            priority: spec.priority,
            max_steps: spec.max_steps,
        }
    }
}

/// Parse a TOML task graph into task specs.
pub fn parse_tasks_toml(text: &str) -> anyhow::Result<Vec<TaskSpec>> {
    let file: TasksFile = toml::from_str(text).context("parse tasks TOML")?;
    specs_from_file(file, "tasks file")
}

fn specs_from_file(file: TasksFile, label: &str) -> anyhow::Result<Vec<TaskSpec>> {
    if file.tasks.is_empty() {
        anyhow::bail!("{label} defines no [[tasks]] entries");
    }
    Ok(file.tasks.into_iter().map(TaskFileEntry::into_spec).collect())
}

/// Load and parse a task graph file from disk.
pub fn load_tasks_file(path: &Path) -> anyhow::Result<Vec<TaskSpec>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read tasks file {}", path.display()))?;
    let file: TasksFile = toml::from_str(&text)
        .with_context(|| format!("parse tasks file {}", path.display()))?;
    specs_from_file(file, &format!("tasks file {}", path.display()))
}

/// Render task specs as canonical TOML (default fields omitted).
pub fn render_tasks_toml(tasks: &[TaskSpec]) -> anyhow::Result<String> {
    let file = TasksFile {
        tasks: tasks.iter().map(TaskFileEntry::from).collect(),
    };
    let mut text = toml::to_string_pretty(&file).context("render tasks TOML")?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// Write task specs to disk, creating parent directories as needed.
pub fn save_tasks_file(path: &Path, tasks: &[TaskSpec]) -> anyhow::Result<()> {
    let text = render_tasks_toml(tasks)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create tasks directory {}", parent.display()))?;
        }
    }
    std::fs::write(path, text)
        .with_context(|| format!("write tasks file {}", path.display()))?;
    Ok(())
}

/// Default task board path for a project root.
pub fn default_tasks_path(project_root: &Path) -> PathBuf {
    project_root.join(DEFAULT_TASKS_FILE)
}

/// One unit of parallel work: an agent task scheduled into its own worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSpec {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub depends_on: Vec<String>,
    /// Higher priority tasks are dispatched first.
    pub priority: i32,
    pub max_steps: Option<usize>,
}

impl TaskSpec {
    pub fn new(id: impl Into<String>, prompt: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            title: id.clone(),
            id,
            prompt: prompt.into(),
            depends_on: Vec::new(),
            priority: 0,
            max_steps: None,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn with_depends_on(mut self, deps: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.depends_on = deps.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = Some(max_steps);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Pending => "pending",
            TaskState::Running => "running",
            TaskState::Succeeded => "succeeded",
            TaskState::Failed => "failed",
            TaskState::Skipped => "skipped",
            TaskState::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskState::Succeeded | TaskState::Failed | TaskState::Skipped | TaskState::Cancelled
        )
    }
}

#[derive(Debug, Clone)]
pub struct ScheduledTask {
    pub spec: TaskSpec,
    pub state: TaskState,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SchedulerProgress {
    pub total: usize,
    pub pending: usize,
    pub running: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerConfig {
    pub max_parallel: usize,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_parallel: DEFAULT_MAX_PARALLEL,
        }
    }
}

/// Pure dependency / priority / concurrency state machine for task graphs.
pub struct Scheduler {
    tasks: Vec<ScheduledTask>,
    index: HashMap<String, usize>,
    max_parallel: usize,
}

impl Scheduler {
    /// Validate the task graph (non-empty ids/prompts, unique ids, known
    /// dependencies, no cycles) and build a scheduler with everything pending.
    pub fn new(specs: Vec<TaskSpec>, config: SchedulerConfig) -> anyhow::Result<Self> {
        if config.max_parallel == 0 {
            anyhow::bail!("scheduler max_parallel must be at least 1");
        }
        let mut index: HashMap<String, usize> = HashMap::new();
        for (i, spec) in specs.iter().enumerate() {
            if spec.id.trim().is_empty() {
                anyhow::bail!("task at index {i} has an empty id");
            }
            if spec.prompt.trim().is_empty() {
                anyhow::bail!("task '{}' has an empty prompt", spec.id);
            }
            if index.insert(spec.id.clone(), i).is_some() {
                anyhow::bail!("duplicate task id '{}'", spec.id);
            }
        }
        for spec in &specs {
            for dep in &spec.depends_on {
                if dep == &spec.id {
                    anyhow::bail!("task '{}' depends on itself", spec.id);
                }
                if !index.contains_key(dep) {
                    anyhow::bail!("task '{}' depends on unknown task '{dep}'", spec.id);
                }
            }
        }
        // Kahn's algorithm: if not every task can be peeled off, a cycle exists.
        let mut in_degree: HashMap<&str, usize> = specs
            .iter()
            .map(|spec| (spec.id.as_str(), spec.depends_on.len()))
            .collect();
        let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
        for spec in &specs {
            for dep in &spec.depends_on {
                dependents
                    .entry(dep.as_str())
                    .or_default()
                    .push(spec.id.as_str());
            }
        }
        let mut queue: Vec<&str> = in_degree
            .iter()
            .filter(|(_, degree)| **degree == 0)
            .map(|(id, _)| *id)
            .collect();
        let mut visited = 0usize;
        while let Some(id) = queue.pop() {
            visited += 1;
            if let Some(next) = dependents.get(id) {
                for &dependent in next {
                    if let Some(degree) = in_degree.get_mut(dependent) {
                        *degree = degree.saturating_sub(1);
                        if *degree == 0 {
                            queue.push(dependent);
                        }
                    }
                }
            }
        }
        if visited != specs.len() {
            let mut cyclic: Vec<&str> = in_degree
                .iter()
                .filter(|(_, degree)| **degree > 0)
                .map(|(id, _)| *id)
                .collect();
            cyclic.sort_unstable();
            anyhow::bail!(
                "task dependency cycle detected among: {}",
                cyclic.join(", ")
            );
        }
        let tasks = specs
            .into_iter()
            .map(|spec| ScheduledTask {
                spec,
                state: TaskState::Pending,
                error: None,
            })
            .collect();
        Ok(Self {
            tasks,
            index,
            max_parallel: config.max_parallel,
        })
    }

    pub fn max_parallel(&self) -> usize {
        self.max_parallel
    }

    pub fn tasks(&self) -> &[ScheduledTask] {
        &self.tasks
    }

    pub fn task(&self, id: &str) -> Option<&ScheduledTask> {
        self.index.get(id).map(|&i| &self.tasks[i])
    }

    pub fn running_ids(&self) -> Vec<String> {
        self.tasks
            .iter()
            .filter(|task| task.state == TaskState::Running)
            .map(|task| task.spec.id.clone())
            .collect()
    }

    pub fn is_finished(&self) -> bool {
        self.tasks.iter().all(|task| task.state.is_terminal())
    }

    pub fn progress(&self) -> SchedulerProgress {
        let mut progress = SchedulerProgress {
            total: self.tasks.len(),
            ..SchedulerProgress::default()
        };
        for task in &self.tasks {
            match task.state {
                TaskState::Pending => progress.pending += 1,
                TaskState::Running => progress.running += 1,
                TaskState::Succeeded => progress.succeeded += 1,
                TaskState::Failed => progress.failed += 1,
                TaskState::Skipped => progress.skipped += 1,
                TaskState::Cancelled => progress.cancelled += 1,
            }
        }
        progress
    }

    /// Mark up to the free concurrency slots' worth of ready tasks as running
    /// and return their specs. Ready means every dependency has succeeded;
    /// ties are broken by priority (descending) then declaration order.
    pub fn take_runnable(&mut self) -> Vec<TaskSpec> {
        let running = self
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Running)
            .count();
        let slots = self.max_parallel.saturating_sub(running);
        if slots == 0 {
            return Vec::new();
        }
        let mut ready: Vec<usize> = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                task.state == TaskState::Pending
                    && task.spec.depends_on.iter().all(|dep| {
                        self.index
                            .get(dep)
                            .map(|&i| self.tasks[i].state == TaskState::Succeeded)
                            .unwrap_or(false)
                    })
            })
            .map(|(i, _)| i)
            .collect();
        ready.sort_by(|&a, &b| {
            self.tasks[b]
                .spec
                .priority
                .cmp(&self.tasks[a].spec.priority)
                .then(a.cmp(&b))
        });
        let mut out = Vec::new();
        for i in ready.into_iter().take(slots) {
            self.tasks[i].state = TaskState::Running;
            out.push(self.tasks[i].spec.clone());
        }
        out
    }

    pub fn mark_succeeded(&mut self, id: &str) {
        if let Some(&i) = self.index.get(id) {
            self.tasks[i].state = TaskState::Succeeded;
            self.tasks[i].error = None;
        }
    }

    /// Mark a task failed and transitively skip everything that depends on it.
    pub fn mark_failed(&mut self, id: &str, error: impl Into<String>) {
        let Some(&i) = self.index.get(id) else {
            return;
        };
        self.tasks[i].state = TaskState::Failed;
        self.tasks[i].error = Some(error.into());
        self.skip_dependents(id, "failed");
    }

    /// Mark a task cancelled and transitively skip everything that depends on it.
    pub fn mark_cancelled(&mut self, id: &str) {
        let Some(&i) = self.index.get(id) else {
            return;
        };
        self.tasks[i].state = TaskState::Cancelled;
        if self.tasks[i].error.is_none() {
            self.tasks[i].error = Some("cancelled".to_string());
        }
        self.skip_dependents(id, "cancelled");
    }

    fn skip_dependents(&mut self, blocked_id: &str, reason: &str) {
        let mut queue = vec![blocked_id.to_string()];
        while let Some(blocked) = queue.pop() {
            let dependents: Vec<usize> = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, task)| {
                    task.state == TaskState::Pending
                        && task.spec.depends_on.iter().any(|dep| dep == &blocked)
                })
                .map(|(i, _)| i)
                .collect();
            for i in dependents {
                self.tasks[i].state = TaskState::Skipped;
                self.tasks[i].error = Some(format!("skipped: dependency '{blocked}' {reason}"));
                queue.push(self.tasks[i].spec.id.clone());
            }
        }
    }

    /// Skip pending tasks whose dependencies can no longer succeed. Returns
    /// the number of tasks newly skipped.
    pub fn reconcile_blocked(&mut self) -> usize {
        let mut changed = 0usize;
        loop {
            let mut progressed = false;
            for i in 0..self.tasks.len() {
                if self.tasks[i].state != TaskState::Pending {
                    continue;
                }
                let blocker = self.tasks[i].spec.depends_on.iter().find_map(|dep| {
                    let idx = *self.index.get(dep)?;
                    let state = self.tasks[idx].state;
                    matches!(
                        state,
                        TaskState::Failed | TaskState::Skipped | TaskState::Cancelled
                    )
                    .then(|| (dep.clone(), state))
                });
                if let Some((dep, state)) = blocker {
                    let reason = if state == TaskState::Cancelled {
                        "cancelled"
                    } else {
                        "failed"
                    };
                    self.tasks[i].state = TaskState::Skipped;
                    self.tasks[i].error = Some(format!("skipped: dependency '{dep}' {reason}"));
                    changed += 1;
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        changed
    }

    /// Cancel every task that has not started yet.
    pub fn cancel_pending(&mut self) {
        for task in &mut self.tasks {
            if task.state == TaskState::Pending {
                task.state = TaskState::Cancelled;
                if task.error.is_none() {
                    task.error = Some("cancelled before start".to_string());
                }
            }
        }
    }
}

/// Lowercase ASCII slug suitable for worktree directory and branch names.
pub fn sanitize_task_id(id: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() {
            pending_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed
    }
}

/// Map task ids to unique sanitized slugs (collisions get `-2`, `-3`, ...).
pub fn unique_task_slugs(tasks: &[TaskSpec]) -> HashMap<String, String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut out = HashMap::new();
    for task in tasks {
        let base = sanitize_task_id(&task.id);
        let mut slug = base.clone();
        let mut n = 2usize;
        while !used.insert(slug.clone()) {
            slug = format!("{base}-{n}");
            n += 1;
        }
        out.insert(task.id.clone(), slug);
    }
    out
}

/// Builds a fresh model provider for one task (so scripted/test providers do
/// not share a response queue between tasks).
pub type ProviderFactory =
    Arc<dyn Fn(&TaskSpec) -> anyhow::Result<Arc<dyn ModelProvider>> + Send + Sync>;

/// Everything `run_parallel` needs to execute a task graph.
pub struct ParallelRunRequest {
    pub project_root: PathBuf,
    pub project_id: Option<Uuid>,
    pub tasks: Vec<TaskSpec>,
    pub config: SchedulerConfig,
    pub provider: ProviderFactory,
    pub policy: PolicyEngine,
    pub editor: DocumentService,
    pub events: Arc<EventBus>,
    pub storage: Arc<Storage>,
    pub guardrails: RunGuardrails,
    /// Grant approval-gated tool calls instead of denying them.
    pub auto_approve: bool,
    pub cancel: CancellationToken,
    /// Overrides the default `<project_root>/.anuket/worktrees` directory.
    pub worktree_root: Option<PathBuf>,
    pub branch_prefix: String,
    /// Remove each task's worktree and branch after collecting its changes.
    pub cleanup_worktrees: bool,
    /// Optional progress sink invoked whenever the run state changes.
    pub on_update: Option<ParallelUpdateSink>,
}

impl ParallelRunRequest {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_root: impl Into<PathBuf>,
        tasks: Vec<TaskSpec>,
        provider: ProviderFactory,
        policy: PolicyEngine,
        editor: DocumentService,
        events: Arc<EventBus>,
        storage: Arc<Storage>,
        guardrails: RunGuardrails,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            project_id: None,
            tasks,
            config: SchedulerConfig::default(),
            provider,
            policy,
            editor,
            events,
            storage,
            guardrails,
            auto_approve: false,
            cancel: CancellationToken::new(),
            worktree_root: None,
            branch_prefix: DEFAULT_BRANCH_PREFIX.to_string(),
            cleanup_worktrees: false,
            on_update: None,
        }
    }

    pub fn with_config(mut self, config: SchedulerConfig) -> Self {
        self.config = config;
        self
    }

    pub fn with_project_id(mut self, project_id: Uuid) -> Self {
        self.project_id = Some(project_id);
        self
    }

    pub fn with_auto_approve(mut self, auto_approve: bool) -> Self {
        self.auto_approve = auto_approve;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn with_worktree_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.worktree_root = Some(root.into());
        self
    }

    pub fn with_branch_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.branch_prefix = prefix.into();
        self
    }

    pub fn with_cleanup_worktrees(mut self, cleanup: bool) -> Self {
        self.cleanup_worktrees = cleanup;
        self
    }

    pub fn with_update_sink(mut self, sink: ParallelUpdateSink) -> Self {
        self.on_update = Some(sink);
        self
    }
}

/// Live progress snapshot emitted by [`run_parallel`] through a
/// [`ParallelUpdateSink`].
#[derive(Debug, Clone)]
pub struct ParallelRunSnapshot {
    pub run_id: Uuid,
    /// Scheduler state per task, in declaration order.
    pub tasks: Vec<ScheduledTask>,
    /// Outcomes collected so far (one per task, in declaration order; tasks
    /// that have not finished yet carry a best-effort placeholder).
    pub outcomes: Vec<TaskOutcome>,
    pub progress: SchedulerProgress,
    /// True while the scheduler loop is still running.
    pub running: bool,
}

/// Callback invoked by [`run_parallel`] whenever the scheduler state changes.
pub type ParallelUpdateSink = Arc<dyn Fn(ParallelRunSnapshot) + Send + Sync>;

/// Result of one scheduled task.
#[derive(Debug, Clone)]
pub struct TaskOutcome {
    pub id: String,
    pub title: String,
    pub state: TaskState,
    pub session_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub text: String,
    pub error: Option<String>,
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
    /// True when the task ran inside its own worktree.
    pub isolated: bool,
    pub changed_files: Vec<String>,
}

impl TaskOutcome {
    fn from_scheduled(task: &ScheduledTask) -> Self {
        Self {
            id: task.spec.id.clone(),
            title: task.spec.title.clone(),
            state: task.state,
            session_id: None,
            task_id: None,
            text: String::new(),
            error: task.error.clone(),
            worktree: None,
            branch: None,
            isolated: false,
            changed_files: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ParallelRunReport {
    /// One outcome per task, in the order tasks were declared.
    pub outcomes: Vec<TaskOutcome>,
    pub elapsed_ms: u64,
}

impl ParallelRunReport {
    pub fn count(&self, state: TaskState) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| outcome.state == state)
            .count()
    }

    pub fn succeeded(&self) -> usize {
        self.count(TaskState::Succeeded)
    }

    pub fn failed(&self) -> usize {
        self.count(TaskState::Failed)
    }

    pub fn skipped(&self) -> usize {
        self.count(TaskState::Skipped)
    }

    pub fn cancelled(&self) -> usize {
        self.count(TaskState::Cancelled)
    }

    /// True when every task succeeded.
    pub fn is_success(&self) -> bool {
        !self.outcomes.is_empty()
            && self
                .outcomes
                .iter()
                .all(|outcome| outcome.state == TaskState::Succeeded)
    }

    pub fn outcome(&self, id: &str) -> Option<&TaskOutcome> {
        self.outcomes.iter().find(|outcome| outcome.id == id)
    }
}

struct WorkerContext {
    project_root: PathBuf,
    project_id: Option<Uuid>,
    policy: PolicyEngine,
    editor: DocumentService,
    events: Arc<EventBus>,
    storage: Arc<Storage>,
    guardrails: RunGuardrails,
    auto_approve: bool,
    cancel: CancellationToken,
    use_worktrees: bool,
    worktree_root: PathBuf,
    branch_prefix: String,
    cleanup_worktrees: bool,
}

/// Execute a task graph with up to `config.max_parallel` agents at once,
/// isolating each task in its own git worktree when possible.
pub async fn run_parallel(request: ParallelRunRequest) -> anyhow::Result<ParallelRunReport> {
    let started = Instant::now();
    let mut scheduler = Scheduler::new(request.tasks.clone(), request.config)?;
    let slugs = unique_task_slugs(&request.tasks);
    let run_id = Uuid::new_v4();
    let sink = request.on_update.clone();
    let emit = |scheduler: &Scheduler, outcomes: &HashMap<String, TaskOutcome>, running: bool| {
        if let Some(sink) = sink.as_ref() {
            let snapshot = ParallelRunSnapshot {
                run_id,
                tasks: scheduler.tasks().to_vec(),
                outcomes: scheduler
                    .tasks()
                    .iter()
                    .map(|task| {
                        outcomes
                            .get(&task.spec.id)
                            .cloned()
                            .unwrap_or_else(|| TaskOutcome::from_scheduled(task))
                    })
                    .collect(),
                progress: scheduler.progress(),
                running,
            };
            sink(snapshot);
        }
    };

    let git = GitService::open(&request.project_root);
    let use_worktrees = git.is_repo() && git.head_exists();
    if use_worktrees {
        if let Err(err) = git.ensure_exclude(EXCLUDE_PATTERN) {
            tracing::warn!(error = %err, "failed to update .git/info/exclude for worktrees");
        }
    } else {
        tracing::info!(
            root = %request.project_root.display(),
            "parallel tasks share the project root (not a git repository or no commits yet)"
        );
    }

    let worktree_root = request
        .worktree_root
        .clone()
        .unwrap_or_else(|| request.project_root.join(".anuket").join("worktrees"));
    let ctx = Arc::new(WorkerContext {
        project_root: request.project_root.clone(),
        project_id: request.project_id,
        policy: request.policy.clone(),
        editor: request.editor.clone(),
        events: request.events.clone(),
        storage: request.storage.clone(),
        guardrails: request.guardrails,
        auto_approve: request.auto_approve,
        cancel: request.cancel.clone(),
        use_worktrees,
        worktree_root,
        branch_prefix: request.branch_prefix.clone(),
        cleanup_worktrees: request.cleanup_worktrees,
    });

    let mut join_set: JoinSet<(String, TaskOutcome)> = JoinSet::new();
    let mut outcomes: HashMap<String, TaskOutcome> = HashMap::new();
    emit(&scheduler, &outcomes, true);

    loop {
        if request.cancel.is_cancelled() {
            let before = scheduler.progress();
            scheduler.cancel_pending();
            if scheduler.progress() != before {
                emit(&scheduler, &outcomes, true);
            }
        }
        for spec in scheduler.take_runnable() {
            let provider = match (request.provider)(&spec) {
                Ok(provider) => provider,
                Err(err) => {
                    let outcome = TaskOutcome {
                        id: spec.id.clone(),
                        title: spec.title.clone(),
                        state: TaskState::Failed,
                        session_id: None,
                        task_id: None,
                        text: String::new(),
                        error: Some(format!("provider setup failed: {err:#}")),
                        worktree: None,
                        branch: None,
                        isolated: false,
                        changed_files: Vec::new(),
                    };
                    scheduler.mark_failed(
                        &spec.id,
                        outcome.error.clone().unwrap_or_else(|| "provider setup failed".into()),
                    );
                    outcomes.insert(spec.id.clone(), outcome);
                    continue;
                }
            };
            let ctx = ctx.clone();
            let slug = slugs
                .get(&spec.id)
                .cloned()
                .unwrap_or_else(|| sanitize_task_id(&spec.id));
            let task_id = spec.id.clone();
            join_set.spawn(async move {
                let outcome = run_task_worker(ctx, spec, slug, provider).await;
                (task_id, outcome)
            });
        }
        emit(&scheduler, &outcomes, true);

        if join_set.is_empty() {
            // Workers that panicked never reported back; fail anything the
            // scheduler still believes is running before giving up.
            for id in scheduler.running_ids() {
                scheduler.mark_failed(&id, "worker terminated without reporting an outcome");
            }
            scheduler.reconcile_blocked();
            if scheduler.is_finished() {
                break;
            }
            // Anything still pending cannot become runnable (no worker left).
            let stuck: Vec<String> = scheduler
                .tasks()
                .iter()
                .filter(|task| task.state == TaskState::Pending)
                .map(|task| task.spec.id.clone())
                .collect();
            for id in stuck {
                scheduler.mark_failed(&id, "scheduler stalled: task could not be dispatched");
            }
            break;
        }

        match join_set.join_next().await {
            Some(Ok((id, outcome))) => {
                match outcome.state {
                    TaskState::Succeeded => scheduler.mark_succeeded(&id),
                    TaskState::Failed => scheduler.mark_failed(
                        &id,
                        outcome
                            .error
                            .clone()
                            .unwrap_or_else(|| "task failed".to_string()),
                    ),
                    TaskState::Cancelled => scheduler.mark_cancelled(&id),
                    _ => {}
                }
                outcomes.insert(id, outcome);
            }
            Some(Err(err)) => {
                tracing::warn!(error = %err, "parallel worker task panicked");
            }
            None => {}
        }
        emit(&scheduler, &outcomes, true);
    }
    emit(&scheduler, &outcomes, false);

    let outcomes = scheduler
        .tasks()
        .iter()
        .map(|task| {
            outcomes
                .remove(&task.spec.id)
                .unwrap_or_else(|| TaskOutcome::from_scheduled(task))
        })
        .collect();
    Ok(ParallelRunReport {
        outcomes,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

async fn run_task_worker(
    ctx: Arc<WorkerContext>,
    spec: TaskSpec,
    slug: String,
    provider: Arc<dyn ModelProvider>,
) -> TaskOutcome {
    let mut outcome = TaskOutcome {
        id: spec.id.clone(),
        title: spec.title.clone(),
        state: TaskState::Running,
        session_id: None,
        task_id: None,
        text: String::new(),
        error: None,
        worktree: None,
        branch: None,
        isolated: false,
        changed_files: Vec::new(),
    };

    // Isolate the task in its own git worktree; fall back to the shared root
    // when the project is not a git repository with a commit.
    let mut branch: Option<String> = None;
    let root = if ctx.use_worktrees {
        let path = ctx.worktree_root.join(&slug);
        let branch_name = format!("{}{}", ctx.branch_prefix, slug);
        let repo_root = ctx.project_root.clone();
        let wt_path = path.clone();
        let wt_branch = branch_name.clone();
        let prepared = tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
            let git = GitService::open(&repo_root);
            if wt_path.exists() {
                let _ = git.worktree_remove(&wt_path, true);
                if wt_path.exists() {
                    std::fs::remove_dir_all(&wt_path)?;
                }
            }
            let added = git.worktree_add(&wt_path, Some(&wt_branch), None)?;
            Ok(added.path)
        })
        .await;
        match prepared {
            Ok(Ok(added_path)) => {
                outcome.worktree = Some(added_path.clone());
                outcome.branch = Some(branch_name.clone());
                outcome.isolated = true;
                branch = Some(branch_name);
                added_path
            }
            Ok(Err(err)) => {
                outcome.state = TaskState::Failed;
                outcome.error = Some(format!("failed to create worktree: {err:#}"));
                return outcome;
            }
            Err(err) => {
                outcome.state = TaskState::Failed;
                outcome.error = Some(format!("worktree setup task failed: {err}"));
                return outcome;
            }
        }
    } else {
        ctx.project_root.clone()
    };

    let workspace = Workspace::new(root.clone(), ctx.policy.profile());
    let tools = Arc::new(ToolExecutor::new(
        workspace,
        ctx.policy.clone(),
        ctx.editor.clone(),
        GitService::open(root.clone()),
    ));
    let mut agent = Agent::new(
        ctx.policy.clone(),
        tools,
        provider,
        ctx.events.clone(),
        ctx.storage.clone(),
    )
    .with_guardrails(ctx.guardrails);
    if let Some(project_id) = ctx.project_id {
        agent = agent.with_project_id(project_id);
    }
    if let Some(max_steps) = spec.max_steps {
        agent = agent.with_max_steps(max_steps);
    }
    outcome.session_id = Some(agent.session_id);

    // Seed a worktree-scoped intelligence snapshot so this agent's bridge
    // queries and diagnostic subscriptions stay isolated from sibling tasks.
    let exec_ctx = anuket_ide::bridge::ExecutionContext {
        workspace_root: crate::verification::plain_path(&ctx.project_root)
            .display()
            .to_string(),
        worktree_path: Some(crate::verification::plain_path(&root).display().to_string()),
        branch: branch.clone(),
        build_id: None,
        agent_id: Some(spec.id.clone()),
        session_id: Some(agent.session_id.to_string()),
    };
    let _subscription = anuket_ide::bridge::EventSubscription::for_execution(exec_ctx.clone());
    let mut scoped_snap = anuket_ide::bridge::IdeIntelligenceSnapshot::load(&root);
    scoped_snap.execution = exec_ctx;
    if let Some(ref b) = branch {
        scoped_snap.vcs.branch = Some(b.clone());
    }
    let _ = scoped_snap.save(&root);

    let title = if spec.title.trim().is_empty() {
        spec.id.as_str()
    } else {
        spec.title.as_str()
    };
    let cancel = ctx.cancel.child_token();
    let mut run = match agent.run_task(title, &spec.prompt, cancel.clone()).await {
        Ok(run) => run,
        Err(err) => {
            if ctx.cancel.is_cancelled() {
                outcome.state = TaskState::Cancelled;
                outcome.error = Some("cancelled".to_string());
            } else {
                outcome.state = TaskState::Failed;
                outcome.error = Some(format!("agent run failed: {err:#}"));
            }
            finish_worker(&ctx, &mut outcome, root, branch).await;
            return outcome;
        }
    };
    outcome.task_id = agent.task_id;

    // Resolve approval gates headlessly: approve when requested, otherwise
    // deny so the agent continues without the gated call.
    for _ in 0..64 {
        let (call_id, tool) = match &run {
            AgentRun::AwaitingApproval { call_id, tool, .. } => (*call_id, tool.clone()),
            _ => break,
        };
        let next = if ctx.auto_approve {
            agent.approve(call_id, cancel.clone()).await
        } else {
            tracing::info!(
                task = %spec.id,
                %tool,
                "denying approval-gated tool call in parallel run"
            );
            agent
                .deny(call_id, Some("parallel run: approval required"), cancel.clone())
                .await
        };
        match next {
            Ok(next_run) => run = next_run,
            Err(err) => {
                outcome.state = TaskState::Failed;
                outcome.error = Some(format!("approval handling failed for '{tool}': {err:#}"));
                finish_worker(&ctx, &mut outcome, root, branch).await;
                return outcome;
            }
        }
    }

    match run {
        AgentRun::Completed {
            task_id,
            session_id,
            text,
        } => {
            outcome.state = TaskState::Succeeded;
            outcome.task_id = Some(task_id);
            outcome.session_id = Some(session_id);
            outcome.text = text;
        }
        AgentRun::AwaitingApproval { .. } => {
            outcome.state = TaskState::Failed;
            outcome.error = Some("still awaiting approval after repeated prompts".to_string());
        }
        AgentRun::Cancelled { session_id } => {
            outcome.state = TaskState::Cancelled;
            outcome.session_id = Some(session_id);
            outcome.error = Some("cancelled".to_string());
        }
        AgentRun::Stopped {
            task_id,
            session_id,
            reason,
        } => {
            outcome.state = TaskState::Failed;
            outcome.task_id = task_id;
            outcome.session_id = Some(session_id);
            outcome.error = Some(format!("stopped: {reason}"));
        }
        AgentRun::Failed {
            session_id,
            error,
        } => {
            outcome.state = TaskState::Failed;
            outcome.session_id = Some(session_id);
            outcome.error = Some(error);
        }
    }
    finish_worker(&ctx, &mut outcome, root, branch).await;
    outcome
}

/// Collect changed files from an isolated worktree and optionally remove the
/// worktree + branch afterwards.
async fn finish_worker(
    ctx: &WorkerContext,
    outcome: &mut TaskOutcome,
    root: PathBuf,
    branch: Option<String>,
) {
    if !outcome.isolated {
        return;
    }
    let git = GitService::open(&root);
    match tokio::task::spawn_blocking(move || git.changed_files_recursive()).await {
        Ok(Ok(files)) => outcome.changed_files = files,
        Ok(Err(err)) => {
            tracing::warn!(task = %outcome.id, error = %err, "failed to list worktree changes");
        }
        Err(err) => {
            tracing::warn!(task = %outcome.id, error = %err, "worktree status task failed");
        }
    }
    if !ctx.cleanup_worktrees {
        return;
    }
    let Some(path) = outcome.worktree.clone() else {
        return;
    };
    let repo_root = ctx.project_root.clone();
    let cleanup = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let git = GitService::open(&repo_root);
        git.worktree_remove(&path, true)?;
        if let Some(branch) = branch {
            let _ = git.delete_branch(&branch, true);
        }
        Ok(())
    })
    .await;
    match cleanup {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(task = %outcome.id, error = %err, "failed to clean up worktree");
        }
        Err(err) => {
            tracing::warn!(task = %outcome.id, error = %err, "worktree cleanup task failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_models::{ModelResponse, ScriptedProvider, ToolCallRequest};
    use anuket_policy::PermissionProfile;
    use std::path::Path;

    fn spec(id: &str) -> TaskSpec {
        TaskSpec::new(id, format!("work on {id}"))
    }

    #[test]
    fn scheduler_validates_ids_and_dependencies() {
        let cfg = SchedulerConfig { max_parallel: 2 };
        assert!(Scheduler::new(vec![spec("a"), spec("a")], cfg).is_err());
        assert!(Scheduler::new(vec![TaskSpec::new(" ", "prompt")], cfg).is_err());
        assert!(Scheduler::new(vec![TaskSpec::new("a", "   ")], cfg).is_err());
        assert!(Scheduler::new(vec![spec("a").with_depends_on(["missing"])], cfg).is_err());
        assert!(Scheduler::new(vec![spec("a").with_depends_on(["a"])], cfg).is_err());
        let cycle = vec![
            spec("a").with_depends_on(["b"]),
            spec("b").with_depends_on(["a"]),
        ];
        let err = Scheduler::new(cycle, cfg).err().unwrap().to_string();
        assert!(err.contains("cycle"), "{err}");
        assert!(Scheduler::new(vec![spec("a")], SchedulerConfig { max_parallel: 0 }).is_err());
    }

    #[test]
    fn scheduler_dispatches_by_priority_and_respects_slots() {
        let mut scheduler = Scheduler::new(
            vec![
                spec("low").with_priority(1),
                spec("high").with_priority(5),
                spec("mid").with_priority(3),
                spec("after-high").with_depends_on(["high"]).with_priority(2),
            ],
            SchedulerConfig { max_parallel: 2 },
        )
        .unwrap();
        let first = scheduler.take_runnable();
        let ids: Vec<&str> = first.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, vec!["high", "mid"]);
        assert!(scheduler.take_runnable().is_empty(), "all slots are busy");
        let progress = scheduler.progress();
        assert_eq!((progress.running, progress.pending), (2, 2));

        scheduler.mark_succeeded("high");
        let next = scheduler.take_runnable();
        let ids: Vec<&str> = next.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, vec!["after-high"]);
        scheduler.mark_succeeded("after-high");
        scheduler.mark_succeeded("mid");
        let last = scheduler.take_runnable();
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].id, "low");
        scheduler.mark_succeeded("low");
        assert!(scheduler.is_finished());
        let progress = scheduler.progress();
        assert_eq!(progress.succeeded, 4);
        assert_eq!(progress.total, 4);
    }

    #[test]
    fn scheduler_skips_dependents_of_failed_and_cancelled_tasks() {
        let mut scheduler = Scheduler::new(
            vec![
                spec("a"),
                spec("b").with_depends_on(["a"]),
                spec("c").with_depends_on(["b"]),
                spec("d"),
                spec("e").with_depends_on(["d"]),
            ],
            SchedulerConfig { max_parallel: 2 },
        )
        .unwrap();
        let first = scheduler.take_runnable();
        let ids: Vec<&str> = first.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "d"]);

        scheduler.mark_failed("a", "boom");
        assert_eq!(scheduler.task("a").unwrap().state, TaskState::Failed);
        assert_eq!(scheduler.task("b").unwrap().state, TaskState::Skipped);
        assert_eq!(scheduler.task("c").unwrap().state, TaskState::Skipped);
        let skipped = scheduler.task("c").unwrap().error.clone().unwrap();
        assert!(skipped.contains("dependency 'b' failed"), "{skipped}");
        assert!(scheduler.take_runnable().is_empty());

        scheduler.mark_cancelled("d");
        assert_eq!(scheduler.task("e").unwrap().state, TaskState::Skipped);
        assert!(scheduler.is_finished());
        let progress = scheduler.progress();
        assert_eq!(
            (progress.failed, progress.cancelled, progress.skipped),
            (1, 1, 3)
        );
    }

    #[test]
    fn scheduler_cancel_pending_cancels_unstarted_tasks() {
        let mut scheduler = Scheduler::new(
            vec![spec("a"), spec("b"), spec("c")],
            SchedulerConfig { max_parallel: 1 },
        )
        .unwrap();
        assert_eq!(scheduler.take_runnable().len(), 1);
        scheduler.cancel_pending();
        let states: Vec<TaskState> = scheduler.tasks().iter().map(|task| task.state).collect();
        assert_eq!(
            states,
            vec![
                TaskState::Running,
                TaskState::Cancelled,
                TaskState::Cancelled
            ]
        );
        assert!(!scheduler.is_finished());
        scheduler.mark_succeeded("a");
        assert!(scheduler.is_finished());
    }

    #[test]
    fn sanitizes_and_deduplicates_task_slugs() {
        assert_eq!(sanitize_task_id("Fix Login Bug!"), "fix-login-bug");
        assert_eq!(sanitize_task_id("a/b:c"), "a-b-c");
        assert_eq!(sanitize_task_id("///"), "task");
        let tasks = vec![spec("a b"), spec("a-b"), spec("a_b")];
        let slugs = unique_task_slugs(&tasks);
        assert_eq!(slugs["a b"], "a-b");
        assert_eq!(slugs["a-b"], "a-b-2");
        assert_eq!(slugs["a_b"], "a-b-3");
    }

    /// Compare through the OS resolver: a temp directory can be spelled with
    /// short (8.3) components on Windows runners, and git resolves them.
    fn resolved(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    fn init_git_repo(root: &Path) {
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .expect("git must be available");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-b", "main"]);
        run(&["config", "user.email", "anuket@example.test"]);
        run(&["config", "user.name", "Anuket Test"]);
        std::fs::write(root.join("README.md"), "base\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-m", "initial"]);
    }

    fn write_provider(path: String, content: String) -> Arc<dyn ModelProvider> {
        Arc::new(ScriptedProvider::new([
            ModelResponse {
                model: "test".to_string(),
                text: String::new(),
                tool_calls: vec![ToolCallRequest {
                    id: "write_1".to_string(),
                    name: "write_file".to_string(),
                    arguments: serde_json::json!({ "path": path, "content": content }),
                }],
                ..ModelResponse::default()
            },
            ModelResponse::text("test", "done"),
        ]))
    }

    fn test_request(root: &Path, tasks: Vec<TaskSpec>) -> ParallelRunRequest {
        let db_path = std::env::temp_dir().join(format!("anuket-sched-{}.db", Uuid::new_v4()));
        let storage = Arc::new(Storage::open(&db_path).expect("open storage"));
        let events = Arc::new(EventBus::new(128));
        let factory: ProviderFactory = Arc::new(|spec: &TaskSpec| {
            Ok(write_provider(
                format!("out/{}.txt", spec.id),
                format!("written by {}\n", spec.id),
            ))
        });
        ParallelRunRequest::new(
            root,
            tasks,
            factory,
            PolicyEngine::new(PermissionProfile::Supervised),
            DocumentService::new(),
            events,
            storage,
            RunGuardrails::default(),
        )
    }

    #[tokio::test]
    async fn parallel_run_isolates_task_writes_in_worktrees() {
        let root = std::env::temp_dir().join(format!("anuket-sched-repo-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        init_git_repo(&root);

        let request = test_request(
            &root,
            vec![
                spec("alpha").with_title("Alpha task"),
                spec("beta").with_title("Beta task"),
            ],
        )
        .with_config(SchedulerConfig { max_parallel: 2 });
        let report = run_parallel(request).await.unwrap();
        assert_eq!(report.outcomes.len(), 2);
        assert!(report.is_success(), "{:?}", report.outcomes);
        assert_eq!(report.succeeded(), 2);

        for outcome in &report.outcomes {
            assert_eq!(outcome.state, TaskState::Succeeded, "{outcome:?}");
            assert!(outcome.isolated, "{outcome:?}");
            assert!(outcome.session_id.is_some());
            assert!(outcome.task_id.is_some());
            let worktree = outcome.worktree.as_ref().expect("worktree path");
            let expected = resolved(&root.join(".anuket").join("worktrees"));
            assert!(
                resolved(worktree).starts_with(&expected),
                "worktree {} is not under {}",
                worktree.display(),
                expected.display()
            );
            let expected_branch = format!("anuket/task-{}", outcome.id);
            assert_eq!(outcome.branch.as_deref(), Some(expected_branch.as_str()));
            let written = format!("out/{}.txt", outcome.id);
            assert_eq!(
                std::fs::read_to_string(worktree.join(&written)).unwrap(),
                format!("written by {}\n", outcome.id)
            );
            assert!(
                outcome.changed_files.iter().any(|file| file == &written),
                "{:?}",
                outcome.changed_files
            );
        }
        assert!(
            !root.join("out").exists(),
            "task writes must stay inside their worktrees"
        );
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap_or_default();
        assert!(exclude.contains(".anuket/"), "{exclude}");
        assert_eq!(GitService::open(&root).worktree_list().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parallel_run_cleanup_removes_worktree_and_branch() {
        let root = std::env::temp_dir().join(format!("anuket-sched-clean-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        init_git_repo(&root);

        let request = test_request(&root, vec![spec("temp")])
            .with_config(SchedulerConfig { max_parallel: 2 })
            .with_cleanup_worktrees(true);
        let report = run_parallel(request).await.unwrap();
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.state, TaskState::Succeeded, "{outcome:?}");
        let worktree = outcome.worktree.as_ref().expect("worktree path");
        assert!(!worktree.exists(), "worktree should be removed");
        assert_eq!(outcome.changed_files, vec!["out/temp.txt".to_string()]);
        let git = GitService::open(&root);
        let branches = git.branches().unwrap();
        assert!(
            !branches.iter().any(|branch| branch.name == "anuket/task-temp"),
            "{branches:?}"
        );
        assert_eq!(git.worktree_list().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parallel_run_falls_back_to_shared_root_without_git() {
        let root = std::env::temp_dir().join(format!("anuket-sched-plain-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let request = test_request(&root, vec![spec("solo")]);
        let report = run_parallel(request).await.unwrap();
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.state, TaskState::Succeeded, "{outcome:?}");
        assert!(!outcome.isolated);
        assert!(outcome.worktree.is_none());
        assert!(outcome.changed_files.is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("out/solo.txt")).unwrap(),
            "written by solo\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parallel_run_skips_dependents_when_provider_setup_fails() {
        let root = std::env::temp_dir().join(format!("anuket-sched-fail-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let mut request = test_request(
            &root,
            vec![
                spec("bad"),
                spec("child").with_depends_on(["bad"]),
                spec("other"),
            ],
        );
        request.provider = Arc::new(|spec: &TaskSpec| {
            if spec.id == "bad" {
                anyhow::bail!("no provider for bad");
            }
            Ok(write_provider(
                format!("out/{}.txt", spec.id),
                "ok\n".to_string(),
            ))
        });
        let report = run_parallel(request).await.unwrap();
        let bad = report.outcome("bad").unwrap();
        assert_eq!(bad.state, TaskState::Failed);
        assert!(
            bad.error.as_deref().unwrap().contains("provider setup failed"),
            "{:?}",
            bad.error
        );
        let child = report.outcome("child").unwrap();
        assert_eq!(child.state, TaskState::Skipped);
        assert!(
            child.error.as_deref().unwrap().contains("dependency 'bad' failed"),
            "{:?}",
            child.error
        );
        assert_eq!(report.outcome("other").unwrap().state, TaskState::Succeeded);
        assert!(!root.join("out/bad.txt").exists());
        assert!(root.join("out/other.txt").is_file());
        assert!(!report.is_success());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn task_file_round_trips_through_toml() {
        let tasks = vec![
            spec("base").with_title("Base task"),
            TaskSpec::new("child", "build on base")
                .with_title("Child task")
                .with_depends_on(["base"])
                .with_priority(7)
                .with_max_steps(12),
        ];
        let text = render_tasks_toml(&tasks).unwrap();
        assert!(text.contains("[[tasks]]"), "{text}");
        assert!(text.contains("depends_on"), "{text}");
        assert!(text.contains("max_steps = 12"), "{text}");
        // Defaults must be omitted from the rendered file.
        assert!(!text.contains("priority = 0"), "{text}");
        assert!(!text.contains("max_steps = 0"), "{text}");
        // A task whose title equals its id does not repeat the title.
        assert_eq!(text.matches("title =").count(), 2, "{text}");

        let parsed = parse_tasks_toml(&text).unwrap();
        assert_eq!(parsed, tasks);

        let minimal = TaskSpec::new("solo", "do it");
        let solo = render_tasks_toml(&[minimal.clone()]).unwrap();
        assert!(!solo.contains("title"), "{solo}");
        assert!(!solo.contains("depends_on"), "{solo}");
        assert!(!solo.contains("priority"), "{solo}");
        assert_eq!(parse_tasks_toml(&solo).unwrap(), vec![minimal]);
    }

    #[test]
    fn task_file_rejects_empty_and_invalid_documents() {
        let err = parse_tasks_toml("").unwrap_err().to_string();
        assert!(err.contains("no [[tasks]] entries"), "{err}");
        let err = parse_tasks_toml("tasks = []").unwrap_err().to_string();
        assert!(err.contains("no [[tasks]] entries"), "{err}");
        assert!(parse_tasks_toml("[[tasks]]\nid = \"a\"").is_err());
        assert!(parse_tasks_toml("not toml = [").is_err());
    }

    #[test]
    fn task_file_saves_and_loads_from_disk() {
        let dir = std::env::temp_dir().join(format!("anuket-tasks-{}", Uuid::new_v4()));
        let path = default_tasks_path(&dir);
        assert_eq!(path, dir.join(".anuket").join("tasks.toml"));
        assert!(load_tasks_file(&path).is_err());

        let tasks = vec![
            TaskSpec::new("a", "first").with_title("First"),
            spec("b").with_depends_on(["a"]),
        ];
        save_tasks_file(&path, &tasks).unwrap();
        assert!(path.is_file());
        let loaded = load_tasks_file(&path).unwrap();
        assert_eq!(loaded, tasks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn parallel_run_emits_progress_snapshots() {
        let root = std::env::temp_dir().join(format!("anuket-sched-snap-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let snapshots: Arc<std::sync::Mutex<Vec<ParallelRunSnapshot>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let collected = snapshots.clone();
        let request = test_request(
            &root,
            vec![spec("one"), spec("two")],
        )
        .with_config(SchedulerConfig { max_parallel: 2 })
        .with_update_sink(Arc::new(move |snapshot| {
            collected.lock().unwrap().push(snapshot);
        }));
        let report = run_parallel(request).await.unwrap();
        assert!(report.is_success(), "{:?}", report.outcomes);

        let snapshots = snapshots.lock().unwrap();
        assert!(snapshots.len() >= 4, "expected several snapshots, got {}", snapshots.len());
        let first = &snapshots[0];
        assert!(first.running);
        assert_eq!((first.progress.total, first.progress.pending), (2, 2));
        assert_eq!(first.outcomes.len(), 2);
        assert!(snapshots.iter().all(|snap| snap.run_id == first.run_id));
        let last = snapshots.last().unwrap();
        assert!(!last.running);
        assert_eq!(last.progress.succeeded, 2);
        assert_eq!(last.progress.pending, 0);
        assert_eq!(last.tasks.len(), 2);
        assert!(last.outcomes.iter().all(|outcome| outcome.state == TaskState::Succeeded));
        // States must move forward across snapshots (never regress from a
        // terminal state back to pending/running).
        let rank = |state: TaskState| match state {
            TaskState::Pending => 0,
            TaskState::Running => 1,
            _ => 2,
        };
        for pair in snapshots.windows(2) {
            for (a, b) in pair[0].outcomes.iter().zip(pair[1].outcomes.iter()) {
                assert!(rank(b.state) >= rank(a.state), "{} -> {}", a.state.as_str(), b.state.as_str());
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
