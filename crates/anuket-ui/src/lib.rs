//! Native UI shell (visual direction: design reference brief).
//!
//! The crate exposes a GPUI-independent view model (`UiModel`) that the
//! application layer populates from persisted sessions, workspace scans and
//! the event bus. Enabling the `gpui-shell` feature wires the real GPUI
//! renderer over the ten surfaces plus the persistent activity panel,
//! command palette and updater:
//!
//! 1. Development (Oboro-style workspace / explorer / preview / CLI cards)
//! 2. Agent Command Center (multi-agent overview + logs)
//! 3. Project Intelligence (health, stats, dependency graph, blast radius)
//! 4. Task Review (task list, plan/checklist thread, side-by-side diff)
//! 5. IDE (editor, explorer, terminal, extensions, SDK, notifications)
//! 6. Git Studio (changes, history, branches, stashes, tags, tree, workflows)
//! 7. API Client (collections, environments, requests, history)
//! 8. Orchestrator (parallel task board executed in isolated git worktrees)
//! 9. Tests (test explorer: discovery, targeted runs, failures and output)
//! 10. Workspace Health (aggregated score, checks and attention queue)

use std::sync::Arc;

use anuket_events::{Event, EventKind};
use anuket_ide::{
    ActionKind, ContextHandoff, ExtensionManager, IdeFocusPlan, NotificationCenter,
    NotificationCategory, NotificationDraft, NotificationLevel, SdkSnapshot,
};
use serde::{Deserialize, Serialize};

pub mod health;
#[cfg(feature = "gpui-shell")]
pub mod index_watch;
pub mod intelligence;
pub mod prefs;
pub mod theme;

#[cfg(feature = "gpui-shell")]
mod shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    Development,
    AgentCommandCenter,
    ProjectIntelligence,
    TaskReview,
    Ide,
    GitStudio,
    ApiClient,
    TaskBoard,
    TestExplorer,
    WorkspaceHealth,
}

impl Default for Surface {
    fn default() -> Self {
        Surface::Development
    }
}

impl Surface {
    pub const ALL: [Surface; 10] = [
        Surface::Development,
        Surface::AgentCommandCenter,
        Surface::ProjectIntelligence,
        Surface::TaskReview,
        Surface::Ide,
        Surface::GitStudio,
        Surface::ApiClient,
        Surface::TaskBoard,
        Surface::TestExplorer,
        Surface::WorkspaceHealth,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Surface::Development => "Development",
            Surface::AgentCommandCenter => "Command Center",
            Surface::ProjectIntelligence => "Intelligence",
            Surface::TaskReview => "Task Review",
            Surface::Ide => "IDE",
            Surface::GitStudio => "Git Studio",
            Surface::ApiClient => "API Client",
            Surface::TaskBoard => "Orchestrator",
            Surface::TestExplorer => "Tests",
            Surface::WorkspaceHealth => "Health",
        }
    }

    /// Stable identifier persisted in the agent <-> IDE context handoff.
    pub fn slug(self) -> &'static str {
        match self {
            Surface::Development => "development",
            Surface::AgentCommandCenter => "agent",
            Surface::ProjectIntelligence => "intelligence",
            Surface::TaskReview => "review",
            Surface::Ide => "ide",
            Surface::GitStudio => "git",
            Surface::ApiClient => "api",
            Surface::TaskBoard => "orchestrator",
            Surface::TestExplorer => "tests",
            Surface::WorkspaceHealth => "health",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "development" => Some(Surface::Development),
            "agent" | "command" | "command_center" => Some(Surface::AgentCommandCenter),
            "intelligence" => Some(Surface::ProjectIntelligence),
            "review" | "task_review" => Some(Surface::TaskReview),
            "ide" | "editor" => Some(Surface::Ide),
            "git" | "git_studio" | "studio" => Some(Surface::GitStudio),
            "api" | "api_client" | "http" => Some(Surface::ApiClient),
            "orchestrator" | "task_board" | "board" | "parallel" => Some(Surface::TaskBoard),
            "tests" | "test" | "test_explorer" => Some(Surface::TestExplorer),
            "health" | "workspace_health" | "workspace-health" => Some(Surface::WorkspaceHealth),
            _ => None,
        }
    }
}

/// Semantic accent for activity items and badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
}

#[derive(Debug, Clone, Default)]
pub struct ExplorerEntry {
    pub name: String,
    pub relative: String,
    pub depth: usize,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Default)]
pub struct OpenDocument {
    /// Relative path shown in the preview header.
    pub path: String,
    pub language: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Default)]
pub struct ReviewFile {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub diff: String,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityItem {
    pub time: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Default)]
pub struct MessageView {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct ToolRun {
    pub call_id: String,
    pub tool: String,
    pub summary: String,
    /// `None` while a tool call is still awaiting approval or running.
    pub ok: Option<bool>,
    pub output: String,
    /// Unified diff produced by a write-style tool, when any.
    pub diff: Option<String>,
    /// Workspace-relative files touched by this tool call.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ChecklistItem {
    pub title: String,
    /// Underlying tool name (empty for synthesized summary rows).
    pub tool: String,
    /// Call id linking this step back to its recorded tool run.
    pub call_id: String,
    pub detail: String,
    pub done: bool,
    pub failed: bool,
    pub files: Vec<ChangedFile>,
    /// Per-write unified diff produced by this exact tool call.
    pub diff: Option<String>,
}

/// One model reasoning turn surfaced in minimized form.
#[derive(Debug, Clone, Default)]
pub struct ReasoningTurn {
    pub model: String,
    /// Whitespace-collapsed, length-bounded preview.
    pub preview: String,
    /// Full character count before minimization.
    pub chars: usize,
    pub truncated: bool,
}

/// A usage-safety guardrail warning or stop notice.
#[derive(Debug, Clone, Default)]
pub struct GuardrailNotice {
    /// `warning` for approaching a limit, `limit` for an auto-stop.
    pub level: String,
    pub kind: String,
    pub message: String,
    pub time: String,
}

#[derive(Debug, Clone, Default)]
pub struct UsageView {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub estimated_requests: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RunReviewView {
    pub passed: bool,
    pub outcome: String,
    pub summary: String,
    pub files_changed: usize,
    pub tools_ok: usize,
    pub tools_failed: usize,
    pub approvals_denied: usize,
    pub model_calls: usize,
    pub total_tokens: u64,
    pub duration_ms: u64,
    pub guardrails: Vec<String>,
}

/// Flattened, render-ready capability snapshot mirrored from the model
/// layer's capability manifest so the shell crate stays independent of model
/// configuration types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityBadges {
    /// Manifest family (`byok`, `subscription_acp`, `subscription_headless`).
    pub family: String,
    pub streaming: bool,
    pub tool_calling: bool,
    pub cancellation: bool,
    pub context_window: Option<usize>,
    pub permission_requests: bool,
    pub session_resume: bool,
    pub parallel_execution: bool,
    /// `push` | `pull` | `context` | `none`
    pub ide_bridge: String,
    /// `json-schema` | `mcp` | `prompt-xml` | `none`
    pub tool_schema_format: String,
}

impl Default for CapabilityBadges {
    fn default() -> Self {
        Self {
            family: "generic".to_string(),
            streaming: false,
            tool_calling: false,
            cancellation: true,
            context_window: None,
            permission_requests: false,
            session_resume: false,
            parallel_execution: false,
            ide_bridge: "context".to_string(),
            tool_schema_format: "prompt-xml".to_string(),
        }
    }
}

impl CapabilityBadges {
    /// Full bridge badge, e.g. `bridge:push`.
    pub fn bridge_badge(&self) -> String {
        format!("bridge:{}", self.ide_bridge)
    }

    /// Compact matrix cell for the IDE bridge mode.
    pub fn bridge_short(&self) -> &'static str {
        match self.ide_bridge.as_str() {
            "push" => "push",
            "pull" => "pull",
            "context" => "ctx",
            _ => "-",
        }
    }

    /// Full tool-schema wire format badge, e.g. `schema:mcp`.
    pub fn schema_badge(&self) -> String {
        format!("schema:{}", self.tool_schema_format)
    }

    /// Compact matrix cell for the tool-schema wire format.
    pub fn schema_short(&self) -> &'static str {
        match self.tool_schema_format.as_str() {
            "json-schema" => "js",
            "mcp" => "mcp",
            "prompt-xml" => "xml",
            _ => "-",
        }
    }

    /// Short context-window badge when the manifest declares one.
    pub fn context_label(&self) -> Option<String> {
        self.context_window.map(format_context_window)
    }
}

/// Compact human-readable token window label (`128k`, `1.2m`).
pub fn format_context_window(window: usize) -> String {
    if window >= 1_000_000 {
        let millions = window as f64 / 1_000_000.0;
        if (millions.fract()).abs() < 0.05 {
            format!("{millions:.0}m")
        } else {
            format!("{millions:.1}m")
        }
    } else if window >= 1_000 {
        format!("{}k", window / 1_000)
    } else {
        window.to_string()
    }
}

/// One BYOK / local provider shown in the Models panel.
#[derive(Debug, Clone, Default)]
pub struct ProviderOption {
    pub id: String,
    pub label: String,
    pub protocol: String,
    pub endpoint: String,
    pub default_model: String,
    pub local: bool,
    pub requires_key: bool,
    pub tool_calling: bool,
    pub capabilities: CapabilityBadges,
    pub active: bool,
}

/// One account-tied subscription CLI shown in the separate Subscriptions
/// section of the Models panel.
#[derive(Debug, Clone, Default)]
pub struct SubscriptionOption {
    pub id: String,
    pub label: String,
    pub risk_level: String,
    pub risk_label: String,
    pub risk_notice: String,
    pub install_hint: String,
    pub auth_hint: String,
    pub commands: String,
    pub mode: String,
    pub ack_status: String,
    pub ack_accepted: bool,
    pub capabilities: CapabilityBadges,
    pub active: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AgentSummary {
    pub name: String,
    pub role: String,
    pub status: String,
    pub progress: u8,
    pub task: String,
    pub log: String,
    pub query: String,
    pub suggestion: String,
    pub changed_files: Vec<ChangedFile>,
}

#[derive(Debug, Clone, Default)]
pub struct TaskSummary {
    pub title: String,
    pub state: String,
    pub detail: String,
    pub current: bool,
    pub session_label: String,
    pub session_status: String,
    pub prompt: String,
    pub assistant_summary: String,
    pub checklist: Vec<ChecklistItem>,
    pub review_files: Vec<ReviewFile>,
    pub changed_files: Vec<ChangedFile>,
    pub activity_items: Vec<ActivityItem>,
    pub tool_runs: Vec<ToolRun>,
    pub duration: String,
    /// Reasoning turns exposed by the model, minimized for display.
    pub reasoning_turns: Vec<ReasoningTurn>,
    /// Guardrail warnings/stops recorded for this task.
    pub guardrails: Vec<GuardrailNotice>,
    pub usage: UsageView,
    /// Human-readable history compaction records.
    pub compactions: Vec<String>,
    /// End-of-run review for this task, when recorded.
    pub run_review: Option<RunReviewView>,
    /// Combined unified diff of every write in this task's session.
    pub combined_diff: String,
    /// Conversation transcript projected from persisted messages.
    pub transcript: Vec<MessageView>,
    /// Chronological execution trace for this task.
    pub timeline: Vec<TimelineEntry>,
}

/// One entry in the run timeline (chronological execution trace).
#[derive(Debug, Clone, Default)]
pub struct TimelineEntry {
    pub time: String,
    pub ts_ms: i64,
    /// Event type name (`ToolCallRequested`, `ApprovalRequired`, …).
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tone: Tone,
    /// Tool call id for tool entries so the UI can open the matching diff.
    pub call_id: Option<String>,
    /// Elapsed tool duration when both request and completion were recorded.
    pub duration_ms: Option<i64>,
}

/// A captured workspace checkpoint shown in the rollback list.
#[derive(Debug, Clone, Default)]
pub struct CheckpointView {
    pub id: String,
    pub label: String,
    /// `run` | `edit` | `manual`.
    pub kind: String,
    pub created_at: String,
    pub time_ms: i64,
    pub files: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PendingApprovalView {
    pub tool: String,
    pub reason: String,
    pub call_preview: String,
    /// Tool call id when known.
    pub call_id: String,
    /// Pretty-printed JSON arguments of the pending call.
    pub arguments: String,
    /// Workspace-relative files the call would change (diff-first preview).
    pub target_files: Vec<String>,
    /// Unified diff the call would produce (empty when the call is not a file
    /// write or the edit cannot be simulated against current content).
    pub proposed_diff: String,
    pub additions: u32,
    pub deletions: u32,
    /// Explanation shown when no diff could be produced (e.g. ambiguous edit).
    pub preview_note: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LanguageStat {
    pub name: String,
    pub files: usize,
    pub percent: f32,
}

#[derive(Debug, Clone, Default)]
pub struct GraphNode {
    pub id: usize,
    pub label: String,
    pub file: String,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub cluster: usize,
    pub core: bool,
    pub loc: usize,
    pub language: String,
    pub incoming: usize,
    pub outgoing: usize,
    pub affected_nodes: Vec<usize>,
    pub blast_depth: usize,
    pub unused: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ClusterHull {
    pub label: String,
    pub cluster: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Default)]
pub struct FunctionInfo {
    pub name: String,
    pub line: usize,
    pub complexity: u32,
}

/// Deterministic, real-data scan of the workspace used by the Project
/// Intelligence surface (health score, stats, dependency graph, functions).
#[derive(Debug, Clone, Default)]
pub struct ProjectScan {
    pub root: String,
    pub health_score: u8,
    pub total_files: usize,
    pub total_loc: usize,
    pub functions: usize,
    pub links: usize,
    pub unused: usize,
    pub affected: usize,
    pub languages: Vec<LanguageStat>,
    pub explorer: Vec<ExplorerEntry>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub clusters: Vec<ClusterHull>,
    pub selected_file: Option<String>,
    pub selected_functions: Vec<FunctionInfo>,
}

/// One editable task in the Orchestrator task board (mirrors the TOML task
/// file format without depending on core scheduler types).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBoardSpec {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub depends_on: Vec<String>,
    pub priority: i32,
    pub max_steps: Option<usize>,
}

/// One task row with live scheduler state and run outcome details.
#[derive(Debug, Clone, Default)]
pub struct TaskBoardItem {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub depends_on: Vec<String>,
    pub priority: i32,
    pub max_steps: Option<usize>,
    /// `pending` | `running` | `succeeded` | `failed` | `skipped` | `cancelled`
    pub state: String,
    pub error: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub changed_files: Vec<String>,
    pub result: String,
    pub session_id: Option<String>,
    pub isolated: bool,
}

impl TaskBoardItem {
    pub fn spec(&self) -> TaskBoardSpec {
        TaskBoardSpec {
            id: self.id.clone(),
            title: self.title.clone(),
            prompt: self.prompt.clone(),
            depends_on: self.depends_on.clone(),
            priority: self.priority,
            max_steps: self.max_steps,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "succeeded" | "failed" | "skipped" | "cancelled"
        )
    }
}

/// Orchestrator task board view model.
#[derive(Debug, Clone, Default)]
pub struct TaskBoardView {
    /// Display path of the task graph file (`.anuket/tasks.toml`).
    pub tasks_file: String,
    pub running: bool,
    pub max_parallel: usize,
    pub auto_approve: bool,
    pub items: Vec<TaskBoardItem>,
    pub elapsed_ms: Option<u64>,
    /// True once the board has been loaded from disk at least once.
    pub loaded: bool,
    /// Parse / IO error from the last file load, when any.
    pub load_error: Option<String>,
    /// Outcome line from the most recent finished run.
    pub last_summary: Option<String>,
}

impl TaskBoardView {
    pub fn count(&self, state: &str) -> usize {
        self.items.iter().filter(|item| item.state == state).count()
    }

    pub fn total(&self) -> usize {
        self.items.len()
    }

    pub fn specs(&self) -> Vec<TaskBoardSpec> {
        self.items.iter().map(TaskBoardItem::spec).collect()
    }

    pub fn progress_summary(&self) -> String {
        format!(
            "{} done · {} running · {} pending · {} failed · {} skipped",
            self.count("succeeded"),
            self.count("running"),
            self.count("pending"),
            self.count("failed"),
            self.count("skipped") + self.count("cancelled"),
        )
    }
}

/// Selector for a Test Explorer run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestRunSelector {
    /// Run every detected runner.
    All,
    /// Run only the runner with this name.
    Runner(String),
    /// Run only the case with this id.
    Case(String),
}

/// One discovered test case with its latest status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestCaseView {
    pub id: String,
    pub runner: String,
    pub framework: String,
    pub suite: String,
    pub name: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub filter: String,
    /// `pending` | `running` | `passed` | `failed` | `ignored`
    pub status: String,
    pub duration_ms: Option<u64>,
    pub message: Option<String>,
}

impl TestCaseView {
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), "passed" | "failed" | "ignored")
    }
}

/// One detected test runner with latest run stats and console output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRunnerView {
    pub name: String,
    pub language: String,
    pub framework: String,
    pub source: String,
    pub command_line: String,
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub duration_ms: Option<u64>,
    pub success: Option<bool>,
    pub running: bool,
    /// Bounded raw output from the most recent run.
    pub output: String,
}

/// Test Explorer view model (static discovery + live run state).
#[derive(Debug, Clone, Default)]
pub struct TestExplorerView {
    pub runners: Vec<TestRunnerView>,
    pub cases: Vec<TestCaseView>,
    pub running: bool,
    pub active_runner: Option<String>,
    pub elapsed_ms: Option<u64>,
    /// Outcome line from the most recent finished run.
    pub last_run: Option<String>,
    /// Discovery or run error.
    pub error: Option<String>,
    /// True once discovery has run at least once.
    pub loaded: bool,
    /// True when discovery stopped at its case or file budget.
    pub truncated: bool,
}

impl TestExplorerView {
    pub fn count(&self, status: &str) -> usize {
        self.cases.iter().filter(|case| case.status == status).count()
    }

    pub fn total(&self) -> usize {
        self.cases.len()
    }

    pub fn runner(&self, name: &str) -> Option<&TestRunnerView> {
        self.runners.iter().find(|runner| runner.name == name)
    }

    pub fn case(&self, id: &str) -> Option<&TestCaseView> {
        self.cases.iter().find(|case| case.id == id)
    }

    pub fn cases_for_runner(&self, runner: &str) -> impl Iterator<Item = &TestCaseView> {
        self.cases.iter().filter(move |case| case.runner == runner)
    }

    pub fn runner_counts(&self, runner: &str) -> (usize, usize, usize) {
        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut ignored = 0usize;
        for case in self.cases_for_runner(runner) {
            match case.status.as_str() {
                "passed" => passed += 1,
                "failed" => failed += 1,
                "ignored" => ignored += 1,
                _ => {}
            }
        }
        (passed, failed, ignored)
    }

    pub fn progress_summary(&self) -> String {
        format!(
            "{} passed · {} failed · {} ignored · {} pending",
            self.count("passed"),
            self.count("failed"),
            self.count("ignored"),
            self.count("pending"),
        )
    }
}

/// State the shell projects to the screen. The screen is a projection of this
/// state, never the authoritative document itself (§19.3).
#[derive(Debug, Clone, Default)]
pub struct UiModel {
    pub active: Surface,
    pub project_name: String,
    pub project_root: String,
    pub branch: String,
    pub provider: String,
    pub model: String,
    pub session_label: String,
    pub session_status: String,
    pub user_prompt: String,
    pub assistant_summary: String,
    /// Persistent activity panel feed (one shared event-bus subscription).
    pub activity_feed: Vec<Event>,
    pub activity_items: Vec<ActivityItem>,
    pub explorer: Vec<ExplorerEntry>,
    pub open_document: Option<OpenDocument>,
    pub agents: Vec<AgentSummary>,
    pub tasks: Vec<TaskSummary>,
    pub review_files: Vec<ReviewFile>,
    pub checklist: Vec<ChecklistItem>,
    pub pending_approval: Option<PendingApprovalView>,
    pub changed_files: Vec<ChangedFile>,
    pub scan: ProjectScan,
    /// True when the shell was launched from `--recover`.
    pub recovered: bool,
    /// Elapsed wall-clock span of the current session's event stream.
    pub duration: String,
    /// Tool invocations recorded for the current session.
    pub tool_runs: Vec<ToolRun>,
    /// Reasoning turns for the current session (minimized).
    pub reasoning_turns: Vec<ReasoningTurn>,
    /// Guardrail notices for the current session.
    pub guardrails: Vec<GuardrailNotice>,
    /// Single-line banner for the most recent guardrail warning/stop.
    pub guardrail_banner: Option<String>,
    pub usage: UsageView,
    pub compactions: Vec<String>,
    pub run_review: Option<RunReviewView>,
    pub combined_diff: String,
    pub transcript: Vec<MessageView>,
    /// Run timeline (chronological execution trace) for the current session.
    pub timeline: Vec<TimelineEntry>,
    /// Captured workspace checkpoints for the open project, newest first.
    pub checkpoints: Vec<CheckpointView>,
    /// BYOK / local provider catalog (separate from subscriptions).
    pub byok_providers: Vec<ProviderOption>,
    /// Account-tied subscription CLI catalog with risk disclosures.
    pub subscriptions: Vec<SubscriptionOption>,
    /// Shared agentic <-> IDE context handoff snapshot.
    pub ide_handoff: ContextHandoff,
    /// Shared notification center rendered by the bell on every surface.
    pub notifications: NotificationCenter,
    /// Extension catalog + per-workspace enable/override state.
    pub extensions: ExtensionManager,
    /// Compiler/SDK detection snapshot for the workspace.
    pub sdk: SdkSnapshot,
    /// Focus plan produced when switching from the Agent surface into the IDE.
    pub ide_focus: IdeFocusPlan,
    /// Orchestrator task board (`.anuket/tasks.toml` + live parallel run state).
    pub task_board: TaskBoardView,
    /// Test Explorer (discovered cases, per-run statuses and console output).
    pub test_explorer: TestExplorerView,
}

impl UiModel {
    pub fn switch(&mut self, surface: Surface) {
        self.active = surface;
        self.ide_handoff.set_surface(surface.slug());
        self.persist_handoff();
    }

    /// Persist the context handoff to `<project_root>/.anuket/context.json`.
    pub fn persist_handoff(&self) {
        let root = self.project_root.trim();
        if !root.is_empty() {
            let _ = self.ide_handoff.save(std::path::Path::new(root));
        }
    }

    pub fn push_event(&mut self, event: Event) {
        if let Some(draft) = notification_for_event(&event) {
            self.notifications.push(draft);
        }
        self.activity_items.push(activity_from_event(&event));
        self.activity_feed.push(event);
    }

    pub fn push_notification(&mut self, draft: NotificationDraft) -> String {
        self.notifications.push(draft)
    }

    pub fn unread_notifications(&self) -> usize {
        self.notifications.unread_count()
    }

    pub fn changed_file(&self, path: &str) -> Option<&ReviewFile> {
        self.review_files.iter().find(|file| file.path == path)
    }
}

/// Translate important agent/run events into notification drafts so both the
/// agentic surfaces and the IDE receive the same bell notifications.
pub fn notification_for_event(event: &Event) -> Option<NotificationDraft> {
    match &event.kind {
        EventKind::ApprovalRequired { tool, reason, .. } => {
            let action = if tool.trim().is_empty() {
                "tool call"
            } else {
                tool.as_str()
            };
            Some(
                NotificationDraft::approval_needed(action, reason)
                    .link("anuket://agent/approval"),
            )
        }
        EventKind::AgentFailed { session_id, error } => {
            let hint = anuket_ide::suggest_fix_hint(
                NotificationCategory::Agent,
                "Agent run failed",
                error,
            );
            let body = match hint {
                Some(h) => format!("{error}\nTip: {h}"),
                None => error.clone(),
            };
            Some(
                NotificationDraft::new(
                    NotificationLevel::Critical,
                    NotificationCategory::Agent,
                    "Agent run failed",
                )
                .body(body)
                .source("agent")
                .dedupe(&format!("agent-failed-{session_id}"))
                .link(&format!("anuket://session/{session_id}"))
                .action(ActionKind::OpenSurface, "Open Task Review", "review")
                .action(ActionKind::OpenSurface, "Open Terminal", "terminal"),
            )
        }
        EventKind::BuildCompleted {
            build_id,
            system,
            target,
            ok,
            summary,
            ..
        } if !*ok => {
            let label = target.as_deref().unwrap_or(system.as_str());
            let title = format!("Build failed · {label}");
            let hint = anuket_ide::suggest_fix_hint(NotificationCategory::Build, &title, summary);
            let body = match hint {
                Some(h) => format!("{summary}\nTip: {h}"),
                None => summary.clone(),
            };
            Some(
                NotificationDraft::new(NotificationLevel::Error, NotificationCategory::Build, &title)
                    .body(body)
                    .source(system)
                    .dedupe(&format!("build-failed-{system}-{label}"))
                    .link(&format!("anuket://build/{build_id}"))
                    .action(ActionKind::OpenSurface, "Open Problems", "ide")
                    .action(ActionKind::OpenSurface, "Open Task Review", "review"),
            )
        }
        EventKind::DiagnosticsUpdated {
            source,
            file,
            errors,
            warnings,
            ..
        } if *errors > 0 || *warnings > 0 => {
            let target = file.as_deref().unwrap_or("workspace");
            let level = if *errors > 0 {
                NotificationLevel::Error
            } else {
                NotificationLevel::Warning
            };
            let title = format!("Problems · {source}");
            let body = format!("{target}: {errors} error(s), {warnings} warning(s)");
            Some(
                NotificationDraft::new(level, NotificationCategory::Diagnostic, &title)
                    .body(body)
                    .source(source)
                    .dedupe(&format!("diag-{source}-{target}"))
                    .link(&format!("anuket://problems/{target}"))
                    .action(ActionKind::OpenSurface, "Open in IDE", "ide"),
            )
        }
        EventKind::AgentStopped { session_id, reason } => Some(
            NotificationDraft::new(
                NotificationLevel::Warning,
                NotificationCategory::Agent,
                "Agent stopped by guardrail",
            )
            .body(reason.clone())
            .source("guardrails")
            .dedupe(&format!("agent-stopped-{session_id}"))
            .link(&format!("anuket://session/{session_id}"))
            .action(ActionKind::OpenSurface, "Open Task Review", "review"),
        ),
        EventKind::GuardrailTriggered { level, kind, message, .. }
            if level.eq_ignore_ascii_case("limit") =>
        {
            Some(
                NotificationDraft::new(
                    NotificationLevel::Warning,
                    NotificationCategory::Agent,
                    &format!("Guardrail limit hit: {kind}"),
                )
                .body(message.clone())
                .source("guardrails")
                .dedupe(&format!("guardrail-limit-{kind}"))
                .action(ActionKind::OpenSurface, "Open Task Review", "review"),
            )
        }
        EventKind::ReviewCompleted {
            passed, summary, ..
        } => {
            let (level, title) = if *passed {
                (NotificationLevel::Success, "Review passed")
            } else {
                (NotificationLevel::Warning, "Changes requested")
            };
            let body = if summary.trim().is_empty() {
                "Run review completed.".to_string()
            } else {
                summary.clone()
            };
            Some(
                NotificationDraft::new(level, NotificationCategory::Agent, title)
                    .body(body)
                    .source("review")
                    .action(ActionKind::OpenSurface, "Open Task Review", "review"),
            )
        }
        EventKind::AgentTaskCompleted { task_id } => Some(
            NotificationDraft::new(
                NotificationLevel::Success,
                NotificationCategory::Agent,
                "Task completed",
            )
            .source("agent")
            .dedupe(&format!("task-completed-{task_id}"))
            .action(ActionKind::OpenSurface, "Open Task Review", "review"),
        ),
        _ => None,
    }
}

/// Map a durable event onto an activity-panel row (tone/title/detail).
pub fn activity_from_event(event: &Event) -> ActivityItem {
    let time = format_clock(event.ts_ms);
    let kind = event.kind.type_name().to_string();
    let (tone, title, detail) = match &event.kind {
        EventKind::ProjectOpened { root } => {
            (Tone::Accent, "Project opened".to_string(), root.clone())
        }
        EventKind::WorkspaceCreated { workspace_id } => (
            Tone::Neutral,
            "Workspace created".to_string(),
            workspace_id.to_string(),
        ),
        EventKind::TaskCreated { title, .. } => {
            (Tone::Info, "Task created".to_string(), title.clone())
        }
        EventKind::AgentStarted { session_id, .. } => (
            Tone::Accent,
            "Agent started".to_string(),
            format!("session {session_id}"),
        ),
        EventKind::UserMessageAdded { text, .. } => {
            (Tone::Info, "User message".to_string(), text.clone())
        }
        EventKind::ModelResponded {
            model,
            text,
            tool_calls,
            ..
        } => (
            Tone::Success,
            format!("Model responded ({tool_calls} tool calls)"),
            if text.trim().is_empty() {
                model.clone()
            } else {
                text.clone()
            },
        ),
        EventKind::ModelReasoning {
            model,
            text,
            truncated,
            ..
        } => {
            let chars = text.chars().count();
            let suffix = if *truncated { " [truncated]" } else { "" };
            (
                Tone::Neutral,
                "Model reasoning".to_string(),
                format!(
                    "[{model}] {} ({chars} chars){suffix}",
                    minimized(text, 120)
                ),
            )
        }
        EventKind::UsageRecorded {
            model,
            input_tokens,
            output_tokens,
            total_tokens,
            estimated,
            ..
        } => {
            let total = total_tokens
                .or_else(|| Some(input_tokens.unwrap_or(0) + output_tokens.unwrap_or(0)))
                .unwrap_or(0);
            let mut detail = format!("{model}: {total} tokens");
            if let (Some(input), Some(output)) = (input_tokens, output_tokens) {
                detail.push_str(&format!(" (in {input} / out {output})"));
            }
            if *estimated {
                detail.push_str(" · estimated");
            }
            (Tone::Neutral, "Usage recorded".to_string(), detail)
        }
        EventKind::HistoryCompacted {
            messages_before,
            messages_after,
            summary_chars,
            ..
        } => (
            Tone::Info,
            "History compacted".to_string(),
            format!(
                "{messages_before} -> {messages_after} messages (summary {summary_chars} chars)"
            ),
        ),
        EventKind::GuardrailTriggered {
            level,
            kind,
            message,
            ..
        } => {
            let is_limit = level.eq_ignore_ascii_case("limit");
            (
                if is_limit {
                    Tone::Danger
                } else {
                    Tone::Warning
                },
                format!("Guardrail {level}: {kind}"),
                message.clone(),
            )
        }
        EventKind::AgentStopped { reason, .. } => (
            Tone::Danger,
            "Agent stopped by guardrail".to_string(),
            reason.clone(),
        ),
        EventKind::AgentCancelled { .. } => (
            Tone::Warning,
            "Agent cancelled".to_string(),
            "run cancelled by user".to_string(),
        ),
        EventKind::ToolCallRequested { tool, summary, .. } => (
            Tone::Accent,
            format!("Tool requested: {tool}"),
            summary.clone(),
        ),
        EventKind::ApprovalRequired { tool, reason, .. } => (
            Tone::Warning,
            format!("Approval required: {tool}"),
            reason.clone(),
        ),
        EventKind::ApprovalGranted { call_id } => (
            Tone::Success,
            "Approval granted".to_string(),
            call_id.to_string(),
        ),
        EventKind::ApprovalDenied { call_id } => (
            Tone::Danger,
            "Approval denied".to_string(),
            call_id.to_string(),
        ),
        EventKind::ToolCallCompleted { ok, call_id } => (
            if *ok { Tone::Success } else { Tone::Danger },
            format!("Tool completed: {}", if *ok { "ok" } else { "failed" }),
            call_id.to_string(),
        ),
        EventKind::FileChanged { path, diff } => (
            Tone::Warning,
            format!("File changed: {path}"),
            diff.as_ref()
                .map(|diff| format!("{} diff lines", diff.lines().count()))
                .unwrap_or_else(|| "no diff captured".to_string()),
        ),
        EventKind::ReviewCompleted {
            passed, summary, ..
        } => (
            if *passed { Tone::Success } else { Tone::Warning },
            "Review completed".to_string(),
            if !summary.trim().is_empty() {
                summary.clone()
            } else if *passed {
                "passed".to_string()
            } else {
                "changes requested".to_string()
            },
        ),
        EventKind::TaskIntegrated { task_id } => (
            Tone::Success,
            "Task integrated".to_string(),
            task_id.to_string(),
        ),
        EventKind::AgentTaskCompleted { task_id } => (
            Tone::Success,
            "Task completed".to_string(),
            task_id.to_string(),
        ),
        EventKind::AgentFailed { error, .. } => {
            (Tone::Danger, "Agent failed".to_string(), error.clone())
        }
        EventKind::DiagnosticsUpdated {
            source,
            file,
            errors,
            warnings,
            ..
        } => {
            let tone = if *errors > 0 {
                Tone::Danger
            } else if *warnings > 0 {
                Tone::Warning
            } else {
                Tone::Success
            };
            let target = file.as_deref().unwrap_or("workspace");
            (
                tone,
                format!("Diagnostics · {source}"),
                format!("{target}: {errors} error(s), {warnings} warning(s)"),
            )
        }
        EventKind::BuildCompleted {
            system,
            target,
            ok,
            summary,
            ..
        } => {
            let tone = if *ok { Tone::Success } else { Tone::Danger };
            let label = target.as_deref().unwrap_or(system.as_str());
            (
                tone,
                format!("Build {} · {label}", if *ok { "succeeded" } else { "failed" }),
                summary.clone(),
            )
        }
        EventKind::CheckpointCreated {
            checkpoint_id,
            label,
            kind,
            files,
        } => (
            Tone::Info,
            format!("Checkpoint saved · {kind}"),
            format!("{label} ({files} file(s), {checkpoint_id})"),
        ),
        EventKind::CheckpointRestored {
            checkpoint_id,
            label,
            restored,
            removed,
        } => (
            Tone::Warning,
            "Checkpoint restored".to_string(),
            format!("{label}: {restored} restored, {removed} removed ({checkpoint_id})"),
        ),
    };
    ActivityItem {
        time,
        kind,
        title,
        detail,
        tone,
    }
}

fn format_clock(ts_ms: i64) -> String {
    let total_secs = ts_ms.div_euclid(1000);
    let secs = total_secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

/// Collapse whitespace and bound length for minimized reasoning display.
pub fn minimized(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        flat
    } else {
        let mut short: String = flat.chars().take(limit.saturating_sub(3)).collect();
        short.push_str("...");
        short
    }
}

/// Commands the desktop shell sends to the live agent controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellCommand {
    /// Run (or continue) the active session with this prompt.
    SendPrompt(String),
    /// Approve the pending gated tool call and resume the run.
    ApprovePending,
    /// Deny the pending gated tool call and resume the run.
    DenyPending,
    /// Cancel the in-flight run, if any.
    CancelRun,
    /// Capture a manual workspace checkpoint with this label.
    CreateCheckpoint(String),
    /// Restore the workspace to the checkpoint with this id.
    RestoreCheckpoint(String),
    /// Reload the Orchestrator task graph from `.anuket/tasks.toml`.
    RefreshTaskBoard,
    /// Validate and persist an edited task graph to disk.
    SaveTaskBoard(Vec<TaskBoardSpec>),
    /// Start a worktree-isolated parallel run of the task graph.
    StartParallelRun {
        tasks: Vec<TaskBoardSpec>,
        max_parallel: usize,
        auto_approve: bool,
    },
    /// Cancel the in-flight parallel run, if any.
    CancelParallelRun,
    /// Rediscover test runners and cases for the Test Explorer.
    RefreshTests,
    /// Run tests through the Test Explorer engine.
    RunTests(TestRunSelector),
    /// Cancel the in-flight test run, if any.
    CancelTests,
}

/// Messages pushed from the controller thread into the shell UI.
#[derive(Debug, Clone)]
pub enum ShellUpdate {
    /// Full refreshed view model after a state change.
    Model(Box<UiModel>),
    /// Transient controller status or error line for the agent bar.
    Status(String),
    /// Workspace files were rewritten on disk (checkpoint restore); open
    /// editor tabs for these workspace-relative paths should reload.
    ReloadFiles(Vec<String>),
    /// Fresh Orchestrator task board snapshot (file load or parallel run).
    TaskBoard(Box<TaskBoardView>),
    /// Fresh Test Explorer snapshot (discovery or test run progress).
    Tests(Box<TestExplorerView>),
}

/// Bridge between the GPUI shell and the agent runtime. Implemented in the
/// application crate so the UI crate stays independent of storage/agents.
pub trait ShellController: Send + Sync {
    /// Queue a command for the runtime thread.
    fn dispatch(&self, command: ShellCommand);
    /// Non-blocking drain of pending model/status updates.
    fn drain_updates(&self) -> Vec<ShellUpdate>;
}

/// Lifecycle phase of the in-app auto-updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePhase {
    /// No check has run yet.
    Idle,
    /// Querying the release API.
    Checking,
    /// Running build is the latest release.
    UpToDate,
    /// A newer release is available and can be downloaded.
    Available,
    /// Downloading and verifying the update package.
    Downloading,
    /// Silent installer launched; the shell is about to quit so setup can
    /// replace the files and relaunch the new build.
    Installing,
    /// Interactive installer launched (portable copy of the app).
    LaunchedInstaller,
    /// Portable package downloaded and verified (no installer in the release).
    DownloadedPortable,
    /// The last operation failed.
    Error,
}

/// Snapshot of the auto-updater state rendered by the shell (titlebar
/// indicator, updater panel and status-bar version chip).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateState {
    pub phase: UpdatePhase,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub notes: Option<String>,
    pub asset_name: Option<String>,
    /// `"installer"` or `"portable"` once a package has been chosen.
    pub asset_kind: Option<String>,
    pub asset_size: u64,
    pub downloaded_bytes: u64,
    pub install_dir: Option<String>,
    pub installed: bool,
    pub message: Option<String>,
    pub error: Option<String>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            latest_version: None,
            release_url: None,
            published_at: None,
            notes: None,
            asset_name: None,
            asset_kind: None,
            asset_size: 0,
            downloaded_bytes: 0,
            install_dir: None,
            installed: false,
            message: None,
            error: None,
        }
    }
}

impl UpdateState {
    /// Download progress percentage (0 when the total size is unknown).
    pub fn download_percent(&self) -> u8 {
        if self.asset_size == 0 {
            return 0;
        }
        ((self.downloaded_bytes.saturating_mul(100)) / self.asset_size).min(100) as u8
    }

    /// True when the titlebar indicator should visually call for attention.
    pub fn needs_attention(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Available
                | UpdatePhase::LaunchedInstaller
                | UpdatePhase::DownloadedPortable
        )
    }

    /// True while the worker is busy with a network/install operation.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
        )
    }

    /// Compact label shown on the titlebar updater pill.
    pub fn headline(&self) -> String {
        match self.phase {
            UpdatePhase::Idle => "Updates".to_string(),
            UpdatePhase::Checking => "Checking…".to_string(),
            UpdatePhase::UpToDate => "Up to date".to_string(),
            UpdatePhase::Available => match &self.latest_version {
                Some(latest) => format!("Update {latest}"),
                None => "Update available".to_string(),
            },
            UpdatePhase::Downloading => format!("Updating {}%", self.download_percent()),
            UpdatePhase::Installing => "Installing…".to_string(),
            UpdatePhase::LaunchedInstaller => "Installer open".to_string(),
            UpdatePhase::DownloadedPortable => "Update downloaded".to_string(),
            UpdatePhase::Error => "Update error".to_string(),
        }
    }
}

/// Commands the shell sends to the auto-updater worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCommand {
    /// Re-query the release API.
    CheckNow,
    /// Download the update package, verify it and install it.
    DownloadAndInstall,
    /// Open the release page in the browser.
    OpenReleasePage,
    /// Reveal the downloaded package in the file manager.
    OpenDownloadFolder,
}

/// Bridge between the GPUI shell and the auto-updater worker. Implemented in
/// the application crate so the UI crate stays independent of networking.
pub trait UpdateController: Send + Sync {
    /// Queue a command for the updater worker.
    fn dispatch(&self, command: UpdateCommand);
    /// Non-blocking drain of updater state snapshots.
    fn drain_updates(&self) -> Vec<UpdateState>;
}

/// Entry point for the native shell. With `gpui-shell` enabled this opens the
/// GPUI application; otherwise it returns an explanatory error.
#[cfg(feature = "gpui-shell")]
pub fn run_shell(model: UiModel) -> anyhow::Result<()> {
    shell::run(model, None, None)
}

/// Entry point for the native shell with a live agent controller and optional
/// auto-updater attached.
#[cfg(feature = "gpui-shell")]
pub fn run_shell_with(
    model: UiModel,
    controller: Option<Arc<dyn ShellController>>,
    updater: Option<Arc<dyn UpdateController>>,
) -> anyhow::Result<()> {
    shell::run(model, controller, updater)
}

#[cfg(not(feature = "gpui-shell"))]
pub fn run_shell(model: UiModel) -> anyhow::Result<()> {
    let _ = model;
    anyhow::bail!(
        "anuket-ui was built without the gpui-shell feature; rebuild with `--features gpui-shell`"
    )
}

#[cfg(not(feature = "gpui-shell"))]
pub fn run_shell_with(
    model: UiModel,
    controller: Option<Arc<dyn ShellController>>,
    updater: Option<Arc<dyn UpdateController>>,
) -> anyhow::Result<()> {
    let _ = (model, controller, updater);
    anyhow::bail!(
        "anuket-ui was built without the gpui-shell feature; rebuild with `--features gpui-shell`"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn capability_badge_helpers_format_manifest_values() {
        let caps = CapabilityBadges {
            family: "subscription_acp".to_string(),
            streaming: true,
            tool_calling: true,
            cancellation: true,
            context_window: Some(128_000),
            permission_requests: true,
            session_resume: true,
            parallel_execution: true,
            ide_bridge: "push".to_string(),
            tool_schema_format: "mcp".to_string(),
        };
        assert_eq!(caps.bridge_badge(), "bridge:push");
        assert_eq!(caps.bridge_short(), "push");
        assert_eq!(caps.schema_badge(), "schema:mcp");
        assert_eq!(caps.schema_short(), "mcp");
        assert_eq!(caps.context_label().as_deref(), Some("128k"));

        let headless = CapabilityBadges {
            ide_bridge: "context".to_string(),
            tool_schema_format: "prompt-xml".to_string(),
            ..CapabilityBadges::default()
        };
        assert_eq!(headless.bridge_short(), "ctx");
        assert_eq!(headless.schema_short(), "xml");
        assert!(headless.context_label().is_none());
        assert_eq!(format_context_window(1_000_000), "1m");
        assert_eq!(format_context_window(1_200_000), "1.2m");
        assert_eq!(format_context_window(512), "512");
    }

    #[test]
    fn surface_slugs_roundtrip() {
        for surface in Surface::ALL {
            assert_eq!(Surface::from_slug(surface.slug()), Some(surface));
        }
        assert_eq!(Surface::from_slug("unknown"), None);
    }

    #[test]
    fn important_events_create_notifications() {
        let session_id = Uuid::new_v4();
        let failed = Event::now(EventKind::AgentFailed {
            session_id,
            error: "rate limited".into(),
        });
        let draft = notification_for_event(&failed).expect("failure notification");
        assert_eq!(draft.level, NotificationLevel::Critical);
        assert_eq!(draft.category, NotificationCategory::Agent);
        assert!(
            draft
                .dedupe_key
                .as_deref()
                .unwrap_or_default()
                .contains(&session_id.to_string())
        );

        let approval = Event::now(EventKind::ApprovalRequired {
            call_id: Uuid::new_v4(),
            reason: "write outside workspace".into(),
            tool: "write_file".into(),
            arguments: None,
        });
        let draft = notification_for_event(&approval).unwrap();
        assert_eq!(draft.category, NotificationCategory::Approval);
        assert!(draft.title.contains("write_file"));

        let benign = Event::now(EventKind::FileChanged {
            path: "src/lib.rs".into(),
            diff: None,
        });
        assert!(notification_for_event(&benign).is_none());
    }

    #[test]
    fn push_event_and_switch_update_shared_state() {
        let mut model = UiModel::default();
        let approval = Event::now(EventKind::ApprovalRequired {
            call_id: Uuid::new_v4(),
            reason: "needs review".into(),
            tool: "run_command".into(),
            arguments: None,
        });
        model.push_event(approval);
        assert_eq!(model.notifications.active_count(), 1);
        assert_eq!(model.unread_notifications(), 1);
        assert_eq!(model.notifications.unread_by_category()[0].0, NotificationCategory::Approval);
        model.switch(Surface::TaskReview);
        assert_eq!(model.ide_handoff.active_surface, "review");
        // Empty project root means persistence is skipped.
        assert!(model.ide_handoff.updated_at_ms > 0);
    }
}
