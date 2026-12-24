//! Shared application services (§6.1): one workspace, one event bus, one
//! persisted store, one policy engine. The UI and agents are surfaces over
//! this object.

pub mod acp;
pub mod intelligence;
pub mod provider;
pub mod scheduler;
pub mod test_explorer;
pub mod verification;

use std::path::Path;
use std::sync::Arc;

use anuket_agent::{
    Agent, SubscriptionRunOutcome, SubscriptionRunRequest, combined_diff,
};
use anuket_editor::DocumentService;
use anuket_events::{Event, EventBus, EventKind};
use anuket_git::GitService;
use anuket_models::{
    ChatMessage, EchoProvider, ModelProvider, RunGuardrails, SubscriptionConfig, SubscriptionKind,
};
use anuket_policy::{PermissionProfile, PolicyEngine};
use anuket_project::Project;
use anuket_storage::{
    CompactionRow, PendingApprovalRow, RunReviewRow, SessionRow, Storage, TaskRow,
    ToolExecutionRow, UsageSummary, WorkspaceChangeRow,
};
use anuket_tools::ToolExecutor;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use provider::{build_provider, demo_provider};

/// Everything the UI / CLI needs to rehydrate a session after a restart.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub session: Option<SessionRow>,
    pub task: Option<TaskRow>,
    pub events: Vec<Event>,
    pub messages: Vec<ChatMessage>,
    pub pending_approval: Option<PendingApprovalRow>,
    pub workspace_changes: Vec<WorkspaceChangeRow>,
    /// Per-tool execution records including the diff each write produced.
    pub tool_executions: Vec<ToolExecutionRow>,
    /// Token usage aggregated for the session.
    pub usage: UsageSummary,
    /// Persisted history-compaction records.
    pub compactions: Vec<CompactionRow>,
    /// Most recent end-of-run review for the session's task.
    pub run_review: Option<RunReviewRow>,
    /// Combined unified diff of every write in the session (the review diff).
    pub combined_diff: String,
}

impl Default for SessionView {
    /// Empty view used when the desktop shell opens without a persisted session.
    fn default() -> Self {
        Self {
            session: None,
            task: None,
            events: Vec::new(),
            messages: Vec::new(),
            pending_approval: None,
            workspace_changes: Vec::new(),
            tool_executions: Vec::new(),
            usage: UsageSummary::default(),
            compactions: Vec::new(),
            run_review: None,
            combined_diff: String::new(),
        }
    }
}

pub struct AppCore {
    pub storage: Arc<Storage>,
    pub events: Arc<EventBus>,
    pub editor: DocumentService,
    pub project: Option<Project>,
    pub policy: PolicyEngine,
    pub tools: Option<Arc<ToolExecutor>>,
}

impl AppCore {
    pub fn new(storage: Storage, events: EventBus) -> Self {
        Self {
            storage: Arc::new(storage),
            events: Arc::new(events),
            editor: DocumentService::new(),
            project: None,
            policy: PolicyEngine::new(PermissionProfile::default()),
            tools: None,
        }
    }

    fn emit_app_event(&self, kind: EventKind) {
        // App-level (project) events are keyed to the nil session.
        let event = Event::now(kind);
        if let Err(err) = self.storage.append_event(Uuid::nil(), &event) {
            tracing::warn!(error = %err, "failed to persist app event");
        }
        self.events.publish(event);
    }

    pub fn project_id(&self) -> Option<Uuid> {
        self.project.as_ref().map(|p| p.id)
    }

    /// Open a real repository: project + main workspace + git + tools.
    pub fn open_project(&mut self, root: &Path) -> anyhow::Result<()> {
        self.open_project_with_sandbox(root, None)
    }

    /// Like [`AppCore::open_project`], optionally confining agent `run_command`
    /// tool executions to the given OS sandbox policy.
    pub fn open_project_with_sandbox(
        &mut self,
        root: &Path,
        sandbox: Option<anuket_platform::sandbox::SandboxPolicy>,
    ) -> anyhow::Result<()> {
        let mut project = Project::open(root)?;
        let root_str = project.root.to_string_lossy().into_owned();
        // Reuse persisted ids for a previously opened root so tasks and
        // workspace diffs remain attached across restarts.
        if let Some(existing) = self.storage.find_project_by_root(&root_str)? {
            project.id = existing;
        }
        if let Some(workspace_id) = self.storage.find_workspace(project.id)? {
            project.main_workspace.id = workspace_id;
        }
        let git = GitService::open(project.root.clone());
        let tools = ToolExecutor::new(
            project.main_workspace.clone(),
            self.policy.clone(),
            self.editor.clone(),
            git,
        )
        .with_sandbox(sandbox);
        let workspace_id = project.main_workspace.id;
        let profile = format!("{:?}", project.main_workspace.permission_profile).to_lowercase();

        self.storage
            .upsert_project(project.id, &project.name, &root_str)?;
        self.storage
            .upsert_workspace(workspace_id, project.id, &root_str, &profile)?;

        self.project = Some(project);
        self.tools = Some(Arc::new(tools));

        self.emit_app_event(EventKind::WorkspaceCreated { workspace_id });
        self.emit_app_event(EventKind::ProjectOpened { root: root_str });
        Ok(())
    }

    fn require_tools(&self) -> anyhow::Result<Arc<ToolExecutor>> {
        self.tools
            .clone()
            .ok_or_else(|| anyhow::anyhow!("open a project before creating an agent"))
    }

    /// Create an agent bound to the current project and the shared services,
    /// using the deterministic echo provider.
    pub fn new_agent(&self) -> anyhow::Result<Agent> {
        self.new_agent_with(Arc::new(EchoProvider))
    }

    /// Create an agent with an explicit model provider (default guardrails).
    pub fn new_agent_with(&self, model: Arc<dyn ModelProvider>) -> anyhow::Result<Agent> {
        self.new_agent_with_guardrails(model, RunGuardrails::default())
    }

    /// Create an agent with an explicit model provider and resolved guardrails
    /// (per-provider call/tool/time/token budgets and history limits).
    pub fn new_agent_with_guardrails(
        &self,
        model: Arc<dyn ModelProvider>,
        guardrails: RunGuardrails,
    ) -> anyhow::Result<Agent> {
        let tools = self.require_tools()?;
        let mut agent = Agent::new(
            self.policy.clone(),
            tools,
            model,
            self.events.clone(),
            self.storage.clone(),
        )
        .with_guardrails(guardrails);
        if let Some(project_id) = self.project_id() {
            agent = agent.with_project_id(project_id);
        }
        Ok(agent)
    }

    /// Rehydrate an agent (conversation, pending approval) from SQLite.
    pub fn restore_agent(
        &self,
        session_id: Uuid,
        model: Arc<dyn ModelProvider>,
    ) -> anyhow::Result<Agent> {
        self.restore_agent_with_guardrails(session_id, model, RunGuardrails::default())
    }

    /// Rehydrate an agent with explicit guardrails (e.g. from provider config).
    pub fn restore_agent_with_guardrails(
        &self,
        session_id: Uuid,
        model: Arc<dyn ModelProvider>,
        guardrails: RunGuardrails,
    ) -> anyhow::Result<Agent> {
        let tools = self.require_tools()?;
        let mut agent = Agent::restore(
            session_id,
            self.policy.clone(),
            tools,
            model,
            self.events.clone(),
            self.storage.clone(),
        )?
        .with_guardrails(guardrails);
        if let Some(project_id) = self.project_id() {
            agent = agent.with_project_id(project_id);
        }
        Ok(agent)
    }

    /// Combined unified diff of every write performed in a session.
    pub fn combined_diff_for_session(&self, session_id: Uuid) -> anyhow::Result<String> {
        combined_diff(&self.storage, session_id)
    }

    /// Most recent persisted review for a task.
    pub fn latest_run_review(&self, task_id: Uuid) -> anyhow::Result<Option<RunReviewRow>> {
        self.storage.latest_run_review(task_id)
    }

    /// Run a subscription CLI (official headless/ACP mode) for one prompt inside
    /// a durable task/session, reusing the shared workspace root, event bus and
    /// storage. Guardrails come from `[subscription]` / `--subscription-*`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_subscription(
        &self,
        config: &SubscriptionConfig,
        kind: SubscriptionKind,
        title: &str,
        prompt: &str,
        allow_tool_writes: bool,
        task_id: Option<Uuid>,
        session_id: Option<Uuid>,
        cancel: CancellationToken,
    ) -> anyhow::Result<SubscriptionRunOutcome> {
        let tools = self.require_tools()?;
        let request = SubscriptionRunRequest {
            config,
            kind,
            cwd: &tools.workspace.root,
            title,
            prompt,
            allow_tool_writes,
            project_id: self.project_id(),
            task_id,
            session_id,
            events: &self.events,
            storage: &self.storage,
            cancel,
        };
        anuket_agent::run_subscription_task(request).await
    }

    /// Load the persisted view of a session for restart recovery / UI rebuild.
    pub fn recover_session(&self, session_id: Uuid) -> anyhow::Result<SessionView> {
        let session = self.storage.load_session(session_id)?;
        let events = self.storage.load_events(session_id)?;
        let messages = self.storage.load_messages(session_id)?;
        let pending_approval = self.storage.load_pending_approval(session_id)?;
        let task_id = session.as_ref().and_then(|s| s.task_id);
        let task = match task_id {
            Some(task_id) => self
                .storage
                .list_tasks()?
                .into_iter()
                .find(|task| task.id == task_id),
            None => None,
        };
        let workspace_changes = match self.tools.as_ref().map(|tools| tools.workspace.id) {
            Some(workspace_id) => self.storage.load_workspace_changes(workspace_id)?,
            None => Vec::new(),
        };
        let tool_executions = self.storage.load_tool_executions(session_id)?;
        let usage = self.storage.load_usage_summary(session_id)?;
        let compactions = self.storage.load_compactions(session_id)?;
        let run_review = match task.as_ref().map(|task| task.id) {
            Some(task_id) => self.storage.latest_run_review(task_id)?,
            None => None,
        };
        let combined_diff = combined_diff(&self.storage, session_id).unwrap_or_default();
        Ok(SessionView {
            session,
            task,
            events,
            messages,
            pending_approval,
            workspace_changes,
            tool_executions,
            usage,
            compactions,
            run_review,
            combined_diff,
        })
    }
}
