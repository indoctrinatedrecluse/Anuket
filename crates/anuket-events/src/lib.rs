//! Durable application events (§7.6 / §8).
//!
//! Every state transition the UI reconstructs from is persisted as one of
//! these records. Events are immutable; the agent loop, tools, orchestrator,
//! and persistence layer all speak this vocabulary.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type TaskId = Uuid;
pub type AgentId = Uuid;
pub type SessionId = Uuid;

/// A timestamped, immutable record of something that happened.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: Uuid,
    pub ts_ms: i64,
    pub kind: EventKind,
}

impl Event {
    pub fn now(kind: EventKind) -> Self {
        let ts_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Self {
            id: Uuid::new_v4(),
            ts_ms,
            kind,
        }
    }
}

/// Application event vocabulary (POC subset of §7.6).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum EventKind {
    ProjectOpened {
        root: String,
    },
    WorkspaceCreated {
        workspace_id: Uuid,
    },
    TaskCreated {
        task_id: TaskId,
        title: String,
    },
    AgentStarted {
        agent_id: AgentId,
        session_id: SessionId,
    },
    UserMessageAdded {
        session_id: SessionId,
        text: String,
    },
    ModelResponded {
        session_id: SessionId,
        model: String,
        text: String,
        tool_calls: usize,
    },
    /// Reasoning/thinking exposed by the model for this turn (streamed and
    /// persisted; the UI renders it minimized).
    ModelReasoning {
        session_id: SessionId,
        model: String,
        text: String,
        #[serde(default)]
        truncated: bool,
    },
    /// Token usage accounted for one model call (`estimated` = client-side
    /// approximation because the provider did not report usage).
    UsageRecorded {
        session_id: SessionId,
        model: String,
        #[serde(default)]
        input_tokens: Option<u64>,
        #[serde(default)]
        output_tokens: Option<u64>,
        #[serde(default)]
        total_tokens: Option<u64>,
        #[serde(default)]
        estimated: bool,
    },
    /// Older conversation turns were folded into a deterministic summary to
    /// keep the context within the configured history limits.
    HistoryCompacted {
        session_id: SessionId,
        messages_before: usize,
        messages_after: usize,
        summary_chars: usize,
    },
    /// A usage-safety guardrail warned (`level = "warning"`) or stopped
    /// (`level = "limit"`) the run.
    GuardrailTriggered {
        session_id: SessionId,
        level: String,
        kind: String,
        message: String,
    },
    /// The run auto-stopped because a guardrail limit was hit or a runaway
    /// tool-call loop was detected.
    AgentStopped {
        session_id: SessionId,
        reason: String,
    },
    /// The user cancelled the run.
    AgentCancelled {
        session_id: SessionId,
    },
    ToolCallRequested {
        call_id: Uuid,
        tool: String,
        summary: String,
        #[serde(default)]
        arguments: Option<serde_json::Value>,
    },
    ApprovalRequired {
        call_id: Uuid,
        reason: String,
        #[serde(default)]
        tool: String,
        #[serde(default)]
        arguments: Option<serde_json::Value>,
    },
    ApprovalGranted {
        call_id: Uuid,
    },
    ApprovalDenied {
        call_id: Uuid,
    },
    ToolCallCompleted {
        call_id: Uuid,
        ok: bool,
    },
    FileChanged {
        path: String,
        #[serde(default)]
        diff: Option<String>,
    },
    ReviewCompleted {
        task_id: TaskId,
        passed: bool,
        #[serde(default)]
        summary: String,
    },
    TaskIntegrated {
        task_id: TaskId,
    },
    AgentTaskCompleted {
        task_id: TaskId,
    },
    AgentFailed {
        session_id: SessionId,
        error: String,
    },
    /// Push update from an IDE diagnostic source (LSP, compiler, CMake, Gradle,
    /// ESLint). Normalized payload stays provider-independent.
    DiagnosticsUpdated {
        source: String,
        #[serde(default)]
        file: Option<String>,
        errors: usize,
        warnings: usize,
        #[serde(default)]
        build_id: Option<String>,
        #[serde(default)]
        payload: serde_json::Value,
    },
    /// Push update emitted when a build/task completes in any integrated build
    /// system, carrying optional worktree/branch execution scope.
    BuildCompleted {
        build_id: String,
        system: String,
        #[serde(default)]
        target: Option<String>,
        ok: bool,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        worktree: Option<String>,
        #[serde(default)]
        branch: Option<String>,
    },
    /// A workspace checkpoint (pre-run / pre-edit / manual snapshot) was
    /// captured so edits can be reviewed or rolled back later.
    CheckpointCreated {
        checkpoint_id: String,
        label: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        files: usize,
    },
    /// The workspace was restored to a previously captured checkpoint.
    CheckpointRestored {
        checkpoint_id: String,
        #[serde(default)]
        label: String,
        restored: usize,
        removed: usize,
    },
}

impl EventKind {
    /// Stable type name used as the queryable `type` column.
    pub fn type_name(&self) -> &'static str {
        match self {
            EventKind::ProjectOpened { .. } => "ProjectOpened",
            EventKind::WorkspaceCreated { .. } => "WorkspaceCreated",
            EventKind::TaskCreated { .. } => "TaskCreated",
            EventKind::AgentStarted { .. } => "AgentStarted",
            EventKind::UserMessageAdded { .. } => "UserMessageAdded",
            EventKind::ModelResponded { .. } => "ModelResponded",
            EventKind::ModelReasoning { .. } => "ModelReasoning",
            EventKind::UsageRecorded { .. } => "UsageRecorded",
            EventKind::HistoryCompacted { .. } => "HistoryCompacted",
            EventKind::GuardrailTriggered { .. } => "GuardrailTriggered",
            EventKind::AgentStopped { .. } => "AgentStopped",
            EventKind::AgentCancelled { .. } => "AgentCancelled",
            EventKind::ToolCallRequested { .. } => "ToolCallRequested",
            EventKind::ApprovalRequired { .. } => "ApprovalRequired",
            EventKind::ApprovalGranted { .. } => "ApprovalGranted",
            EventKind::ApprovalDenied { .. } => "ApprovalDenied",
            EventKind::ToolCallCompleted { .. } => "ToolCallCompleted",
            EventKind::FileChanged { .. } => "FileChanged",
            EventKind::ReviewCompleted { .. } => "ReviewCompleted",
            EventKind::TaskIntegrated { .. } => "TaskIntegrated",
            EventKind::AgentTaskCompleted { .. } => "AgentTaskCompleted",
            EventKind::AgentFailed { .. } => "AgentFailed",
            EventKind::DiagnosticsUpdated { .. } => "DiagnosticsUpdated",
            EventKind::BuildCompleted { .. } => "BuildCompleted",
            EventKind::CheckpointCreated { .. } => "CheckpointCreated",
            EventKind::CheckpointRestored { .. } => "CheckpointRestored",
        }
    }
}

/// Something that can receive published events (the bus, persistence, a test
/// double).
pub trait EventSink: Send + Sync {
    fn publish(&self, event: Event);
}

/// In-process event bus feeding the UI and the persistent activity panel.
#[derive(Clone)]
pub struct EventBus {
    tx: tokio::sync::broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel(capacity.max(1));
        Self { tx }
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// Broadcast an event to all current subscribers (inherent so callers do
    /// not need `EventSink` in scope).
    pub fn publish(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}

impl EventSink for EventBus {
    fn publish(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}
