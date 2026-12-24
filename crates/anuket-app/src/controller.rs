//! Live agent controller for the desktop shell.
//!
//! Owns the `AppCore` on a dedicated worker thread with its own Tokio runtime
//! and translates shell commands (`ShellCommand`) into real agent runs
//! (`run_task`, `continue_with`, `approve`, `deny`) while publishing refreshed
//! view models (`ShellUpdate::Model`) whenever the shared event bus fires.

use std::future::Future;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anuket_agent::{Agent, AgentRun};
use anuket_core::scheduler::{
    self, ParallelRunReport, ParallelRunRequest, ParallelRunSnapshot, Scheduler, SchedulerConfig,
    TaskOutcome, TaskSpec,
};
use anuket_core::test_explorer::{self, TestCaseDef, TestDiscovery};
use anuket_core::verification::{self, DEFAULT_TEST_TIMEOUT_SECS, TestFramework, TestRunner};
use anuket_core::{AppCore, SessionView, build_provider};
use anuket_events::{Event, EventKind};
use anuket_models::ProviderConfig;
use anuket_ui::{
    ShellCommand, ShellController, ShellUpdate, TaskBoardItem, TaskBoardSpec, TaskBoardView,
    TestCaseView, TestExplorerView, TestRunSelector, TestRunnerView,
};
use anyhow::{Context, Result};
use tokio::sync::broadcast;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::viewmodel;

/// How often the controller refreshes the view model while a run is active.
const REFRESH_INTERVAL: Duration = Duration::from_millis(350);

/// Handle held by the GPUI shell: commands go in, updates come out.
pub struct LiveController {
    commands: UnboundedSender<ShellCommand>,
    updates: Mutex<Receiver<ShellUpdate>>,
}

impl LiveController {
    /// Start the controller worker on its own thread. The `AppCore` is moved
    /// into the worker so the shell UI thread never touches storage/agents.
    pub fn spawn(
        core: AppCore,
        initial_session: Option<Uuid>,
        provider: ProviderConfig,
        provider_label: String,
        model_label: String,
        recovered: bool,
    ) -> Result<Arc<LiveController>> {
        let (command_tx, command_rx) = unbounded_channel();
        let (update_tx, update_rx) = std::sync::mpsc::channel();
        let worker = Worker {
            core,
            session_id: initial_session,
            provider_config: provider,
            provider_label,
            model_label,
            recovered,
            updates: update_tx,
            agent: None,
            board: Arc::new(Mutex::new(TaskBoardView::default())),
            board_cancel: None,
            board_task: None,
            tests: Arc::new(Mutex::new(TestExplorerView::default())),
            test_cancel: None,
            test_task: None,
            test_discovery: None,
        };
        std::thread::Builder::new()
            .name("anuket-agent-controller".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::error!(%error, "failed to start the agent controller runtime");
                        return;
                    }
                };
                runtime.block_on(worker.run(command_rx));
            })
            .context("failed to spawn the agent controller thread")?;
        Ok(Arc::new(LiveController {
            commands: command_tx,
            updates: Mutex::new(update_rx),
        }))
    }
}

impl ShellController for LiveController {
    fn dispatch(&self, command: ShellCommand) {
        if self.commands.send(command).is_err() {
            tracing::warn!("agent controller thread is no longer running");
        }
    }

    fn drain_updates(&self) -> Vec<ShellUpdate> {
        let mut drained = Vec::new();
        if let Ok(receiver) = self.updates.lock() {
            while let Ok(update) = receiver.try_recv() {
                drained.push(update);
            }
        }
        drained
    }
}

struct Worker {
    core: AppCore,
    session_id: Option<Uuid>,
    provider_config: ProviderConfig,
    provider_label: String,
    model_label: String,
    recovered: bool,
    updates: Sender<ShellUpdate>,
    agent: Option<Agent>,
    /// Shared Orchestrator task board state (also written by the background
    /// parallel-run task's progress sink).
    board: Arc<Mutex<TaskBoardView>>,
    board_cancel: Option<CancellationToken>,
    board_task: Option<tokio::task::JoinHandle<()>>,
    /// Shared Test Explorer state (also written by the background test run).
    tests: Arc<Mutex<TestExplorerView>>,
    test_cancel: Option<CancellationToken>,
    test_task: Option<tokio::task::JoinHandle<()>>,
    /// Last discovery result (runner commands + case definitions) used to
    /// schedule test runs against the exact runners found on disk.
    test_discovery: Option<TestDiscovery>,
}

impl Worker {
    async fn run(mut self, mut commands: UnboundedReceiver<ShellCommand>) {
        self.refresh_board(false);
        let mut events = self.core.events.subscribe();
        while let Some(command) = commands.recv().await {
            match command {
                ShellCommand::SendPrompt(prompt) => {
                    self.handle_prompt(prompt, &mut commands, &mut events).await;
                }
                ShellCommand::ApprovePending => {
                    self.handle_decision(true, &mut commands, &mut events).await;
                }
                ShellCommand::DenyPending => {
                    self.handle_decision(false, &mut commands, &mut events).await;
                }
                ShellCommand::CancelRun => self.status("No run is in progress."),
                ShellCommand::CreateCheckpoint(label) => self.create_checkpoint(label),
                ShellCommand::RestoreCheckpoint(id) => self.restore_checkpoint(&id),
                ShellCommand::RefreshTaskBoard => self.refresh_board(true),
                ShellCommand::SaveTaskBoard(specs) => {
                    self.save_board(specs, true);
                }
                ShellCommand::StartParallelRun {
                    tasks,
                    max_parallel,
                    auto_approve,
                } => self.start_parallel_run(tasks, max_parallel, auto_approve),
                ShellCommand::CancelParallelRun => self.cancel_parallel_run(),
                ShellCommand::RefreshTests => self.refresh_tests(true),
                ShellCommand::RunTests(selector) => self.run_tests(selector),
                ShellCommand::CancelTests => self.cancel_tests(),
            }
            // Flush any trailing events before going idle again.
            let _ = drain_events(&mut events);
        }
    }

    fn ensure_agent(&mut self) -> Result<()> {
        if self.agent.is_some() {
            return Ok(());
        }
        let model = build_provider(&self.provider_config)?;
        let guardrails = self.provider_config.guardrails();
        let agent = match self.session_id {
            Some(session_id) => {
                self.core
                    .restore_agent_with_guardrails(session_id, model, guardrails)?
            }
            None => self.core.new_agent_with_guardrails(model, guardrails)?,
        };
        self.session_id = Some(agent.session_id);
        self.agent = Some(agent);
        Ok(())
    }

    async fn handle_prompt(
        &mut self,
        prompt: String,
        commands: &mut UnboundedReceiver<ShellCommand>,
        events: &mut broadcast::Receiver<Event>,
    ) {
        let fresh = self.agent.is_none() && self.session_id.is_none();
        if let Err(error) = self.ensure_agent() {
            self.status(format!("Provider unavailable: {error:#}"));
            return;
        }
        if self
            .agent
            .as_ref()
            .is_some_and(|agent| agent.pending().is_some())
        {
            self.status("Approve or deny the pending tool call before sending another prompt.");
            return;
        }
        let Some(mut agent) = self.agent.take() else {
            self.status("Agent is unavailable.");
            return;
        };
        let cancel = CancellationToken::new();
        let title = task_title(&prompt);
        let task_prompt = prompt.clone();
        let prompt = self.prompt_with_bridge_context(&prompt);
        let result = {
            let future = async {
                if fresh {
                    agent.run_task(&title, &prompt, cancel.clone()).await
                } else {
                    agent.continue_with(&prompt, cancel.clone()).await
                }
            };
            self.drive(future, &cancel, commands, events).await
        };
        self.finish_run(agent, result, &task_prompt);
    }

    async fn handle_decision(
        &mut self,
        approve: bool,
        commands: &mut UnboundedReceiver<ShellCommand>,
        events: &mut broadcast::Receiver<Event>,
    ) {
        if let Err(error) = self.ensure_agent() {
            self.status(format!("Provider unavailable: {error:#}"));
            return;
        }
        let Some(mut agent) = self.agent.take() else {
            self.status("Agent is unavailable.");
            return;
        };
        let Some(call_id) = agent.pending().map(|pending| pending.call_id) else {
            self.agent = Some(agent);
            self.status("No pending approval.");
            return;
        };
        let cancel = CancellationToken::new();
        let result = {
            let future = async {
                if approve {
                    agent.approve(call_id, cancel.clone()).await
                } else {
                    agent
                        .deny(call_id, Some("denied in desktop shell"), cancel.clone())
                        .await
                }
            };
            self.drive(future, &cancel, commands, events).await
        };
        self.finish_run(agent, result, "");
    }

    /// Drive a run future to completion while staying responsive to shell
    /// commands (cancel) and streaming refreshed view models on new events.
    async fn drive<F>(
        &mut self,
        future: F,
        cancel: &CancellationToken,
        commands: &mut UnboundedReceiver<ShellCommand>,
        events: &mut broadcast::Receiver<Event>,
    ) -> Result<AgentRun>
    where
        F: Future<Output = Result<AgentRun>>,
    {
        let mut future = std::pin::pin!(future);
        let mut ticker = tokio::time::interval(REFRESH_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                result = &mut future => return result,
                command = commands.recv() => match command {
                    Some(ShellCommand::CancelRun) => {
                        if !cancel.is_cancelled() {
                            cancel.cancel();
                            self.status("Cancelling the run…");
                        }
                    }
                    Some(_) => {
                        self.status("Wait for the current run to finish, or cancel it first.");
                    }
                    None => {
                        cancel.cancel();
                        return future.await;
                    }
                },
                _ = ticker.tick() => {
                    if drain_events(events) {
                        self.publish_model();
                    }
                }
            }
        }
    }

    fn finish_run(&mut self, agent: Agent, result: Result<AgentRun>, task_prompt: &str) {
        self.agent = Some(agent);
        match result {
            Ok(run) => {
                let (session_id, status) = match &run {
                    AgentRun::Completed {
                        session_id, text, ..
                    } => (
                        *session_id,
                        format!("Run completed: {}", summarize(text, 100)),
                    ),
                    AgentRun::AwaitingApproval {
                        session_id,
                        tool,
                        reason,
                        ..
                    } => (
                        *session_id,
                        format!("Approval required for {tool} — {reason}"),
                    ),
                    AgentRun::Cancelled { session_id } => {
                        (*session_id, "Run cancelled.".to_string())
                    }
                    AgentRun::Stopped {
                        session_id, reason, ..
                    } => (
                        *session_id,
                        format!("Stopped by guardrail: {reason}"),
                    ),
                    AgentRun::Failed { session_id, error } => {
                        (*session_id, format!("Run failed: {error}"))
                    }
                };
                self.session_id = Some(session_id);
                self.status(status);
            }
            Err(error) => {
                // A run that threw instead of returning a terminal `AgentRun`
                // would leave the persisted session mid-flight, so the shell
                // keeps showing an agent that never finishes. Record the
                // terminal state and publish the failure like the agent does.
                if let Some(agent) = self.agent.as_ref() {
                    let _ = self
                        .core
                        .storage
                        .set_session_status(agent.session_id, "failed");
                    if let Some(task_id) = agent.task_id {
                        let _ = self.core.storage.set_task_status(task_id, "failed");
                    }
                    let event = Event::now(EventKind::AgentFailed {
                        session_id: agent.session_id,
                        error: format!("{error:#}"),
                    });
                    let _ = self.core.storage.append_event(agent.session_id, &event);
                    self.core.events.publish(event);
                }
                self.status(format!("Agent error: {error:#}"));
            }
        }
        let view = self.recover_view();
        self.publish_view(&view);
        self.sync_handoff(&view, task_prompt);
    }

    fn status(&self, text: impl Into<String>) {
        let _ = self.updates.send(ShellUpdate::Status(text.into()));
    }

    /// Append a compact `<ide_intelligence>` block describing fresh workspace
    /// diagnostics so models without the IDE tool bridge still see them.
    fn prompt_with_bridge_context(&self, prompt: &str) -> String {
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            return prompt.to_string();
        };
        let snap = anuket_ide::bridge::IdeIntelligenceSnapshot::load(&root);
        let active = snap.editor.active_path.clone();
        match budgeted_bridge_context(&root, active.as_deref(), 12) {
            Some(context) => format!("{prompt}\n\n{context}"),
            None => prompt.to_string(),
        }
    }

    fn recover_view(&self) -> SessionView {
        match self.session_id {
            Some(session_id) => self
                .core
                .recover_session(session_id)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "controller failed to recover session {session_id}");
                    SessionView::default()
                }),
            None => SessionView::default(),
        }
    }

    fn publish_model(&self) {
        let view = self.recover_view();
        self.publish_view(&view);
    }

    fn publish_view(&self, view: &SessionView) {
        let prompt = first_user_prompt(view);
        let mut model = viewmodel::build_ui_model(
            &self.core,
            view,
            &self.provider_label,
            &self.model_label,
            &prompt,
            self.recovered,
        );
        if let Ok(board) = self.board.lock() {
            model.task_board = board.clone();
        }
        if let Ok(tests) = self.tests.lock() {
            model.test_explorer = tests.clone();
        }
        let _ = self.updates.send(ShellUpdate::Model(Box::new(model)));
    }

    // ------------------------------------------------------------------
    // Orchestrator task board + parallel runs
    // ------------------------------------------------------------------

    fn board_running(&self) -> bool {
        self.board.lock().map(|view| view.running).unwrap_or(false)
    }

    fn send_board(&self) {
        if let Ok(view) = self.board.lock() {
            let _ = self.updates.send(ShellUpdate::TaskBoard(Box::new(view.clone())));
        }
    }

    /// Reload `.anuket/tasks.toml` into the board. Keeps the live run state
    /// untouched while a parallel run is in progress.
    fn refresh_board(&mut self, report_status: bool) {
        if self.board_running() {
            if report_status {
                self.status("A parallel run is in progress; cancel it before reloading.");
            }
            return;
        }
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            if let Ok(mut view) = self.board.lock() {
                view.tasks_file = scheduler::DEFAULT_TASKS_FILE.to_string();
                view.loaded = true;
                view.load_error = Some("No workspace is open.".to_string());
            }
            self.send_board();
            if report_status {
                self.status("No workspace is open; cannot load the task board.");
            }
            return;
        };
        let path = scheduler::default_tasks_path(&root);
        let display = display_tasks_path(&root, &path);
        let (items, load_error) = if !path.exists() {
            (Vec::new(), None)
        } else {
            match scheduler::load_tasks_file(&path) {
                Ok(specs) => (
                    specs.iter().map(|spec| board_item_from_task(spec)).collect(),
                    None,
                ),
                Err(error) => (Vec::new(), Some(format!("{error:#}"))),
            }
        };
        if let Ok(mut view) = self.board.lock() {
            view.tasks_file = display;
            view.items = items;
            view.load_error = load_error.clone();
            view.loaded = true;
            view.elapsed_ms = None;
        }
        self.send_board();
        if report_status {
            if let Some(error) = load_error {
                self.status(format!("Task board load failed: {error}"));
            } else {
                self.status("Task board reloaded from .anuket/tasks.toml.");
            }
        }
    }

    /// Validate and persist an edited task graph. Returns true on success.
    fn save_board(&mut self, specs: Vec<TaskBoardSpec>, report_status: bool) -> bool {
        if self.board_running() {
            self.status("Cancel the running parallel task first.");
            return false;
        }
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            self.status("No workspace is open; cannot save the task board.");
            return false;
        };
        let tasks: Vec<TaskSpec> = specs.iter().map(spec_from_board).collect();
        if let Err(error) = Scheduler::new(tasks.clone(), SchedulerConfig::default()) {
            self.status(format!("Task board invalid: {error:#}"));
            return false;
        }
        let path = scheduler::default_tasks_path(&root);
        if let Err(error) = scheduler::save_tasks_file(&path, &tasks) {
            self.status(format!("Failed to save task board: {error:#}"));
            return false;
        }
        if let Ok(mut view) = self.board.lock() {
            view.tasks_file = display_tasks_path(&root, &path);
            view.items = specs.iter().map(board_item_from_spec).collect();
            view.loaded = true;
            view.load_error = None;
            view.elapsed_ms = None;
            view.last_summary = None;
        }
        self.send_board();
        if report_status {
            self.status(format!(
                "Task board saved: {} task(s) in .anuket/tasks.toml.",
                specs.len()
            ));
        }
        true
    }

    /// Launch a worktree-isolated parallel run of the task graph on the
    /// worker's runtime. Progress updates stream to the shell through the
    /// `ShellUpdate::TaskBoard` channel.
    fn start_parallel_run(
        &mut self,
        tasks: Vec<TaskBoardSpec>,
        max_parallel: usize,
        auto_approve: bool,
    ) {
        if self.board_running() {
            self.status("A parallel run is already in progress.");
            return;
        }
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            self.status("No workspace is open; cannot start a parallel run.");
            return;
        };
        let max_parallel = max_parallel.clamp(1, 16);
        let specs: Vec<TaskSpec> = tasks.iter().map(spec_from_board).collect();
        let config = SchedulerConfig { max_parallel };
        if let Err(error) = Scheduler::new(specs.clone(), config) {
            self.status(format!("Task board invalid: {error:#}"));
            return;
        }
        let path = scheduler::default_tasks_path(&root);
        if let Err(error) = scheduler::save_tasks_file(&path, &specs) {
            self.status(format!("Failed to save task board: {error:#}"));
            return;
        }
        if let Ok(mut view) = self.board.lock() {
            view.tasks_file = display_tasks_path(&root, &path);
            view.items = specs.iter().map(|spec| board_item_from_task(spec)).collect();
            view.max_parallel = max_parallel;
            view.auto_approve = auto_approve;
            view.elapsed_ms = None;
            view.last_summary = None;
            view.load_error = None;
            view.loaded = true;
            view.running = true;
        }
        self.send_board();

        let provider_config = self.provider_config.clone();
        let factory: scheduler::ProviderFactory = Arc::new(move |_spec: &TaskSpec| {
            let model = build_provider(&provider_config)?;
            Ok(model)
        });
        let cancel = CancellationToken::new();
        self.board_cancel = Some(cancel.clone());
        let mut request = ParallelRunRequest::new(
            root.clone(),
            specs.clone(),
            factory,
            self.core.policy.clone(),
            self.core.editor.clone(),
            self.core.events.clone(),
            self.core.storage.clone(),
            self.provider_config.guardrails(),
        )
        .with_config(config)
        .with_auto_approve(auto_approve)
        .with_cancel(cancel);
        if let Some(project_id) = self.core.project_id() {
            request = request.with_project_id(project_id);
        }
        let board = self.board.clone();
        let updates = self.updates.clone();
        let sink_board = board.clone();
        let sink_updates = updates.clone();
        request = request.with_update_sink(Arc::new(move |snapshot| {
            if let Ok(mut view) = sink_board.lock() {
                apply_snapshot(&mut view, &snapshot);
                let _ = sink_updates.send(ShellUpdate::TaskBoard(Box::new(view.clone())));
            }
        }));

        let task_count = specs.len();
        let handle = tokio::spawn(async move {
            let result = scheduler::run_parallel(request).await;
            let mut view = board.lock().unwrap();
            view.running = false;
            let status = match result {
                Ok(report) => {
                    apply_report(&mut view, &specs, &report);
                    format!("Parallel run finished: {}", report_summary(&report))
                }
                Err(error) => {
                    let message = format!("Parallel run failed: {error:#}");
                    view.last_summary = Some(message.clone());
                    message
                }
            };
            let _ = updates.send(ShellUpdate::Status(status));
            let _ = updates.send(ShellUpdate::TaskBoard(Box::new(view.clone())));
        });
        self.board_task = Some(handle);
        self.status(format!(
            "Parallel run started: {task_count} task(s), up to {max_parallel} at once."
        ));
    }

    fn cancel_parallel_run(&mut self) {
        if !self.board_running() {
            self.status("No parallel run is in progress.");
            return;
        }
        if let Some(cancel) = self.board_cancel.as_ref() {
            cancel.cancel();
            self.status("Cancelling parallel run…");
        }
    }

    // ------------------------------------------------------------------
    // Test Explorer discovery + test runs
    // ------------------------------------------------------------------

    fn tests_running(&self) -> bool {
        self.tests.lock().map(|view| view.running).unwrap_or(false)
    }

    fn send_tests(&self) {
        if let Ok(view) = self.tests.lock() {
            let _ = self.updates.send(ShellUpdate::Tests(Box::new(view.clone())));
        }
    }

    /// Detect runners and statically discover test cases for the workspace.
    /// Existing per-case statuses (and runner console output) are preserved
    /// for cases/runners that still exist after rediscovery.
    fn refresh_tests(&mut self, report_status: bool) {
        if self.tests_running() {
            if report_status {
                self.status("A test run is in progress; cancel it before rediscovering.");
            }
            return;
        }
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            if let Ok(mut view) = self.tests.lock() {
                view.loaded = true;
                view.error = Some("No workspace is open.".to_string());
                view.runners.clear();
                view.cases.clear();
                view.running = false;
                view.active_runner = None;
            }
            self.test_discovery = None;
            self.send_tests();
            if report_status {
                self.status("No workspace is open; cannot discover tests.");
            }
            return;
        };
        let discovery = test_explorer::discover_tests(&root);
        let runner_count = discovery.runners.len();
        let case_count = discovery.cases.len();
        let truncated = discovery.truncated;
        if let Ok(mut view) = self.tests.lock() {
            let previous_cases = view.cases.clone();
            let previous_runners = view.runners.clone();
            view.runners = discovery
                .runners
                .iter()
                .map(|runner| {
                    let mut next = runner_view_from(runner);
                    if let Some(prev) = previous_runners
                        .iter()
                        .find(|prev| prev.name == runner.name)
                    {
                        next.passed = prev.passed;
                        next.failed = prev.failed;
                        next.ignored = prev.ignored;
                        next.duration_ms = prev.duration_ms;
                        next.success = prev.success;
                        next.output = prev.output.clone();
                    }
                    next
                })
                .collect();
            view.cases = discovery
                .cases
                .iter()
                .map(|def| {
                    let mut next = case_view_from(def);
                    if let Some(prev) = previous_cases.iter().find(|prev| prev.id == def.id) {
                        next.status = prev.status.clone();
                        next.duration_ms = prev.duration_ms;
                        next.message = prev.message.clone();
                    }
                    next
                })
                .collect();
            view.loaded = true;
            view.truncated = truncated;
            view.error = None;
            view.running = false;
            view.active_runner = None;
            view.elapsed_ms = None;
        }
        self.test_discovery = Some(discovery);
        self.send_tests();
        if report_status {
            if runner_count == 0 {
                self.status("No test runners detected in this workspace.");
            } else {
                let suffix = if truncated { " (truncated)" } else { "" };
                self.status(format!(
                    "Discovered {case_count} test case(s) across {runner_count} runner(s){suffix}."
                ));
            }
        }
    }

    /// Run tests selected by `selector` on the worker runtime. Per-runner
    /// progress streams to the shell through `ShellUpdate::Tests`.
    fn run_tests(&mut self, selector: TestRunSelector) {
        if self.tests_running() {
            self.status("A test run is already in progress.");
            return;
        }
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            self.status("No workspace is open; cannot run tests.");
            return;
        };
        let loaded = self.tests.lock().map(|view| view.loaded).unwrap_or(false);
        if !loaded || self.test_discovery.is_none() {
            self.refresh_tests(false);
        }
        let Some(discovery) = self.test_discovery.clone() else {
            self.status("No test runners detected in this workspace.");
            return;
        };
        let jobs: Vec<TestJob> = match &selector {
            TestRunSelector::All => discovery
                .runners
                .iter()
                .map(|runner| TestJob {
                    cases: discovery
                        .cases
                        .iter()
                        .filter(|case| case.runner == runner.name)
                        .cloned()
                        .collect(),
                    runner: runner.clone(),
                    single: None,
                })
                .collect(),
            TestRunSelector::Runner(name) => {
                let Some(runner) = discovery.runners.iter().find(|runner| runner.name == *name)
                else {
                    self.status(format!("Unknown test runner: {name}."));
                    return;
                };
                vec![TestJob {
                    cases: discovery
                        .cases
                        .iter()
                        .filter(|case| case.runner == runner.name)
                        .cloned()
                        .collect(),
                    runner: runner.clone(),
                    single: None,
                }]
            }
            TestRunSelector::Case(id) => {
                let Some(case) = discovery
                    .cases
                    .iter()
                    .find(|case| case.id == *id)
                    .cloned()
                else {
                    self.status(format!("Unknown test case: {id}."));
                    return;
                };
                let Some(runner) = discovery
                    .runners
                    .iter()
                    .find(|runner| runner.name == case.runner)
                else {
                    self.status(format!("Runner '{}' is no longer available.", case.runner));
                    return;
                };
                vec![TestJob {
                    runner: runner.clone(),
                    cases: vec![case.clone()],
                    single: Some(case),
                }]
            }
        };
        if jobs.is_empty() {
            self.status("No test runners detected in this workspace.");
            return;
        }
        let runner_label = jobs
            .iter()
            .map(|job| job.runner.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        if let Ok(mut view) = self.tests.lock() {
            view.running = true;
            view.active_runner = Some(jobs[0].runner.name.clone());
            view.elapsed_ms = None;
            view.last_run = None;
            view.error = None;
            for job in &jobs {
                if let Some(runner) = view.runners.iter_mut().find(|r| r.name == job.runner.name) {
                    runner.running = true;
                    runner.success = None;
                    runner.passed = 0;
                    runner.failed = 0;
                    runner.ignored = 0;
                    runner.duration_ms = None;
                    runner.output.clear();
                }
                for case in &job.cases {
                    if let Some(entry) = view.cases.iter_mut().find(|c| c.id == case.id) {
                        entry.status = "running".to_string();
                        entry.duration_ms = None;
                        entry.message = None;
                    }
                }
            }
        }
        self.send_tests();

        let cancel = CancellationToken::new();
        self.test_cancel = Some(cancel.clone());
        let tests = self.tests.clone();
        let updates = self.updates.clone();
        let started = std::time::Instant::now();
        let spawned_cancel = cancel.clone();
        let handle = tokio::spawn(async move {
            let mut cancelled = false;
            let mut total_passed = 0usize;
            let mut total_failed = 0usize;
            let mut total_ignored = 0usize;
            for job in jobs {
                if spawned_cancel.is_cancelled() {
                    cancelled = true;
                    break;
                }
                if let Ok(mut view) = tests.lock() {
                    view.active_runner = Some(job.runner.name.clone());
                    let _ = updates.send(ShellUpdate::Tests(Box::new(view.clone())));
                }
                let tuned = match &job.single {
                    Some(case) => test_explorer::runner_for_case(&job.runner, case),
                    None => test_explorer::explorer_runner(&job.runner),
                };
                let capture = verification::run_test_runner_capture(
                    &root,
                    &tuned,
                    DEFAULT_TEST_TIMEOUT_SECS,
                    &spawned_cancel,
                )
                .await;
                let summary = capture.summary;
                total_passed += summary.passed;
                total_failed += summary.failed;
                total_ignored += summary.ignored;
                let case_updates = if summary.cancelled {
                    cancelled = true;
                    Vec::new()
                } else {
                    let results = test_explorer::parse_case_results(
                        job.runner.framework(),
                        &capture.output,
                    );
                    test_explorer::apply_results(
                        &job.runner,
                        &job.cases,
                        &results,
                        summary.success,
                    )
                };
                if let Ok(mut view) = tests.lock() {
                    if let Some(runner) = view.runners.iter_mut().find(|r| r.name == job.runner.name)
                    {
                        runner.passed = summary.passed;
                        runner.failed = summary.failed;
                        runner.ignored = summary.ignored;
                        runner.duration_ms = Some(summary.duration_ms);
                        runner.success = (!summary.cancelled).then_some(summary.success);
                        runner.running = false;
                        runner.output = trim_test_output(&capture.output);
                    }
                    for update in case_updates {
                        if let Some(entry) = view.cases.iter_mut().find(|c| c.id == update.id) {
                            entry.status = update.outcome;
                            entry.duration_ms = update.duration_ms;
                            entry.message = update.message;
                        }
                    }
                    let _ = updates.send(ShellUpdate::Tests(Box::new(view.clone())));
                }
                if cancelled {
                    break;
                }
            }
            let elapsed = started.elapsed().as_millis() as u64;
            if let Ok(mut view) = tests.lock() {
                view.running = false;
                view.active_runner = None;
                view.elapsed_ms = Some(elapsed);
                for case in view.cases.iter_mut().filter(|case| case.status == "running") {
                    case.status = "pending".to_string();
                }
                for runner in view.runners.iter_mut().filter(|runner| runner.running) {
                    runner.running = false;
                }
                let seconds = elapsed as f64 / 1000.0;
                let line = if cancelled {
                    format!(
                        "Test run cancelled: {total_passed} passed · {total_failed} failed · {total_ignored} ignored in {seconds:.1}s"
                    )
                } else {
                    format!(
                        "Test run finished: {total_passed} passed · {total_failed} failed · {total_ignored} ignored in {seconds:.1}s"
                    )
                };
                view.last_run = Some(line.clone());
                let _ = updates.send(ShellUpdate::Tests(Box::new(view.clone())));
                let _ = updates.send(ShellUpdate::Status(line));
            }
        });
        self.test_task = Some(handle);
        self.status(format!("Running tests: {runner_label}…"));
    }

    fn cancel_tests(&mut self) {
        if !self.tests_running() {
            self.status("No test run is in progress.");
            return;
        }
        if let Some(cancel) = self.test_cancel.as_ref() {
            cancel.cancel();
            self.status("Cancelling test run…");
        }
    }

    fn sync_handoff(&self, view: &SessionView, task_prompt: &str) {
        let Some(root) = self.core.project.as_ref().map(|project| project.root.clone()) else {
            return;
        };
        viewmodel::sync_handoff_after_run(
            &root,
            view,
            &self.provider_label,
            &self.model_label,
            task_prompt,
        );
    }

    /// Capture a manual workspace checkpoint outside of any agent run.
    fn create_checkpoint(&mut self, label: String) {
        let Some(tools) = self.core.tools.clone() else {
            self.status("No workspace is open; cannot create a checkpoint.");
            return;
        };
        let trimmed = label.trim();
        let label: String = if trimmed.is_empty() {
            "Manual checkpoint".to_string()
        } else {
            trimmed.chars().take(80).collect()
        };
        let session = self.session_id.map(|id| id.to_string());
        match tools.checkpoint_workspace(&label, "manual", session.as_deref()) {
            Ok(meta) => {
                let event = Event::now(EventKind::CheckpointCreated {
                    checkpoint_id: meta.id.clone(),
                    label: meta.label.clone(),
                    kind: meta.kind.clone(),
                    files: meta.files.len(),
                });
                self.append_event(&event);
                self.status(format!(
                    "Checkpoint saved: {} ({} file(s))",
                    meta.label,
                    meta.files.len()
                ));
                self.publish_model();
            }
            Err(error) => self.status(format!("Checkpoint failed: {error:#}")),
        }
    }

    /// Restore a checkpoint, notify the shell to reload open editor tabs and
    /// refresh the view model.
    fn restore_checkpoint(&mut self, id: &str) {
        let Some(tools) = self.core.tools.clone() else {
            self.status("No workspace is open; cannot restore a checkpoint.");
            return;
        };
        match tools.restore_checkpoint(id) {
            Ok(summary) => {
                let mut touched: Vec<String> = summary
                    .restored
                    .iter()
                    .chain(summary.removed.iter())
                    .cloned()
                    .collect();
                touched.sort();
                touched.dedup();
                let event = Event::now(EventKind::CheckpointRestored {
                    checkpoint_id: summary.id.clone(),
                    label: summary.label.clone(),
                    restored: summary.restored.len(),
                    removed: summary.removed.len(),
                });
                self.append_event(&event);
                let _ = self.updates.send(ShellUpdate::ReloadFiles(touched));
                self.status(format!(
                    "Restored checkpoint {}: {} restored, {} removed{}",
                    summary.label,
                    summary.restored.len(),
                    summary.removed.len(),
                    if summary.skipped > 0 {
                        format!(", {} skipped", summary.skipped)
                    } else {
                        String::new()
                    }
                ));
                self.publish_model();
            }
            Err(error) => self.status(format!("Restore failed: {error:#}")),
        }
    }

    /// Persist an event against the active session (when any) and publish it
    /// so the shell feed and view model see it immediately.
    fn append_event(&self, event: &Event) {
        if let Some(session_id) = self.session_id {
            let _ = self.core.storage.append_event(session_id, event);
        }
        self.core.events.publish(event.clone());
    }
}

/// One scheduled test runner invocation.
struct TestJob {
    runner: TestRunner,
    /// Discovered cases this job reports on (all cases for the runner, or the
    /// single selected case).
    cases: Vec<TestCaseDef>,
    single: Option<TestCaseDef>,
}

/// Keep the tail of long runner output so the shell snapshot stays bounded.
fn trim_test_output(text: &str) -> String {
    const MAX_OUTPUT_CHARS: usize = 120_000;
    let total = text.chars().count();
    if total <= MAX_OUTPUT_CHARS {
        return text.to_string();
    }
    let skip = total - MAX_OUTPUT_CHARS;
    let tail: String = text.chars().skip(skip).collect();
    format!("… (earlier output truncated) …\n{tail}")
}

fn framework_label(framework: TestFramework) -> &'static str {
    match framework {
        TestFramework::Cargo => "cargo",
        TestFramework::Pytest => "pytest",
        TestFramework::GoTest => "go test",
        TestFramework::JestVitest => "jest/vitest",
        TestFramework::Generic => "generic",
    }
}

fn runner_view_from(runner: &TestRunner) -> TestRunnerView {
    TestRunnerView {
        name: runner.name.clone(),
        language: runner.language.clone(),
        framework: framework_label(runner.framework()).to_string(),
        source: runner.source.clone(),
        command_line: runner.command_line(),
        ..TestRunnerView::default()
    }
}

fn case_view_from(def: &TestCaseDef) -> TestCaseView {
    TestCaseView {
        id: def.id.clone(),
        runner: def.runner.clone(),
        framework: framework_label(def.framework).to_string(),
        suite: def.suite.clone(),
        name: def.name.clone(),
        file: def.file.clone(),
        line: def.line,
        filter: def.filter.clone(),
        status: "pending".to_string(),
        duration_ms: None,
        message: None,
    }
}

/// Relative display path for the task graph file (forward slashes).
fn display_tasks_path(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// Convert a board-edited spec into a core scheduler task.
fn spec_from_board(spec: &TaskBoardSpec) -> TaskSpec {
    let mut task = TaskSpec::new(spec.id.trim().to_string(), spec.prompt.clone());
    let title = spec.title.trim();
    if !title.is_empty() {
        task.title = title.to_string();
    }
    task.depends_on = spec
        .depends_on
        .iter()
        .map(|dep| dep.trim().to_string())
        .filter(|dep| !dep.is_empty())
        .collect();
    task.priority = spec.priority;
    task.max_steps = spec.max_steps;
    task
}

/// Convert a core scheduler task into a board spec.
fn board_spec_from_task(spec: &TaskSpec) -> TaskBoardSpec {
    TaskBoardSpec {
        id: spec.id.clone(),
        title: spec.title.clone(),
        prompt: spec.prompt.clone(),
        depends_on: spec.depends_on.clone(),
        priority: spec.priority,
        max_steps: spec.max_steps,
    }
}

/// Pending board row for a task that has not been dispatched yet.
fn board_item_from_spec(spec: &TaskBoardSpec) -> TaskBoardItem {
    TaskBoardItem {
        id: spec.id.clone(),
        title: if spec.title.trim().is_empty() {
            spec.id.clone()
        } else {
            spec.title.clone()
        },
        prompt: spec.prompt.clone(),
        depends_on: spec.depends_on.clone(),
        priority: spec.priority,
        max_steps: spec.max_steps,
        state: "pending".to_string(),
        ..TaskBoardItem::default()
    }
}

/// Pending board row derived from a core task spec.
fn board_item_from_task(spec: &TaskSpec) -> TaskBoardItem {
    board_item_from_spec(&board_spec_from_task(spec))
}

fn item_from_outcome(spec: &TaskSpec, outcome: &TaskOutcome) -> TaskBoardItem {
    TaskBoardItem {
        id: outcome.id.clone(),
        title: if spec.title.trim().is_empty() {
            spec.id.clone()
        } else {
            spec.title.clone()
        },
        prompt: spec.prompt.clone(),
        depends_on: spec.depends_on.clone(),
        priority: spec.priority,
        max_steps: spec.max_steps,
        state: outcome.state.as_str().to_string(),
        error: outcome.error.clone(),
        branch: outcome.branch.clone(),
        worktree: outcome.worktree.as_ref().map(|path| path.display().to_string()),
        changed_files: outcome.changed_files.clone(),
        result: outcome.text.clone(),
        session_id: outcome.session_id.map(|id| id.to_string()),
        isolated: outcome.isolated,
    }
}

/// Fold a live scheduler snapshot into the watched board view.
fn apply_snapshot(view: &mut TaskBoardView, snapshot: &ParallelRunSnapshot) {
    view.items = snapshot
        .tasks
        .iter()
        .zip(snapshot.outcomes.iter())
        .map(|(task, outcome)| item_from_outcome(&task.spec, outcome))
        .collect();
    view.running = snapshot.running;
}

fn report_summary(report: &ParallelRunReport) -> String {
    format!(
        "{} succeeded · {} failed · {} skipped · {} cancelled · {:.1}s",
        report.succeeded(),
        report.failed(),
        report.skipped(),
        report.cancelled(),
        report.elapsed_ms as f64 / 1000.0,
    )
}

fn apply_report(view: &mut TaskBoardView, specs: &[TaskSpec], report: &ParallelRunReport) {
    view.items = report
        .outcomes
        .iter()
        .map(|outcome| {
            let spec = specs
                .iter()
                .find(|spec| spec.id == outcome.id)
                .cloned()
                .unwrap_or_else(|| TaskSpec::new(outcome.id.clone(), String::new()));
            item_from_outcome(&spec, outcome)
        })
        .collect();
    view.running = false;
    view.elapsed_ms = Some(report.elapsed_ms);
    view.last_summary = Some(report_summary(report));
}

/// Build a compact, context-budgeted `<ide_intelligence>` block scoped to the
/// workspace's fresh diagnostics only. Returns `None` when there are no fresh
/// errors so normal prompts are never flooded with noise.
pub(crate) fn budgeted_bridge_context(
    root: &std::path::Path,
    active_file: Option<&str>,
    max_diags: usize,
) -> Option<String> {
    let snap = anuket_ide::bridge::IdeIntelligenceSnapshot::load(root);
    if snap.fresh_error_count() == 0 {
        return None;
    }
    let mut scoped = snap.clone();
    scoped.diagnostics = snap
        .select_budgeted(active_file, max_diags)
        .into_iter()
        .filter(|d| !d.stale)
        .collect();
    if scoped.diagnostics.is_empty() {
        return None;
    }
    Some(scoped.to_prompt_context(3_500))
}

/// Drain all pending broadcast events; returns true when at least one arrived.
fn drain_events(events: &mut broadcast::Receiver<Event>) -> bool {
    let mut any = false;
    loop {
        match events.try_recv() {
            Ok(_) => any = true,
            Err(broadcast::error::TryRecvError::Lagged(_)) => any = true,
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                break;
            }
        }
    }
    any
}

fn first_user_prompt(view: &SessionView) -> String {
    view.messages
        .iter()
        .find(|message| format!("{:?}", message.role) == "User")
        .map(|message| message.content.clone())
        .unwrap_or_default()
}

fn task_title(prompt: &str) -> String {
    let line = prompt
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Desktop task");
    summarize(line.trim(), 80)
}

fn summarize(text: &str, max: usize) -> String {
    let flattened: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let flattened = flattened.trim();
    if flattened.chars().count() <= max {
        flattened.to_string()
    } else {
        let mut short: String = flattened.chars().take(max.saturating_sub(1)).collect();
        short.push('…');
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    use anuket_events::EventBus;
    use anuket_models::config::ProviderKind;
    use anuket_storage::Storage;
    use anuket_ui::UiModel;

    fn temp_workspace(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anuket-controller-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("README.md"), "# temp workspace\n").unwrap();
        dir
    }

    fn spawn_controller(root: &Path, config: ProviderConfig) -> Arc<LiveController> {
        let storage = Storage::in_memory().unwrap();
        let mut core = AppCore::new(storage, EventBus::new(256));
        core.open_project(root).unwrap();
        let label = config.kind.as_str().to_string();
        let model = config.effective_model();
        LiveController::spawn(core, None, config, label, model, false).unwrap()
    }

    fn wait_for_model<F>(controller: &LiveController, what: &str, mut predicate: F) -> UiModel
    where
        F: FnMut(&UiModel) -> bool,
    {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut latest: Option<UiModel> = None;
        while Instant::now() < deadline {
            for update in controller.drain_updates() {
                if let ShellUpdate::Model(model) = update {
                    latest = Some(*model);
                }
            }
            if latest.as_ref().is_some_and(|model| predicate(model)) {
                return latest.expect("predicate matched");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!(
            "timed out waiting for {what}; last session_status={:?}",
            latest.as_ref().map(|model| model.session_status.clone())
        );
    }

    #[test]
    fn controller_runs_echo_prompt_and_publishes_model() {
        let root = temp_workspace("echo");
        let controller = spawn_controller(&root, ProviderConfig::default());
        controller.dispatch(ShellCommand::SendPrompt("hello controller".to_string()));
        let model = wait_for_model(&controller, "echo completion", |model| {
            model.session_status.eq_ignore_ascii_case("completed")
                && model
                    .transcript
                    .iter()
                    .any(|message| message.text.contains("hello controller"))
        });
        assert!(
            model
                .transcript
                .iter()
                .any(|message| message.role == "user" && message.text.contains("hello controller")),
            "{:?}",
            model.transcript
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn controller_saves_and_runs_task_board() {
        let root = temp_workspace("board");
        let controller = spawn_controller(&root, ProviderConfig::default());
        let mut observed = Observed::default();

        // Saving a task graph validates and writes `.anuket/tasks.toml`.
        controller.dispatch(ShellCommand::SaveTaskBoard(vec![TaskBoardSpec {
            id: "alpha".to_string(),
            title: "Alpha task".to_string(),
            prompt: "do alpha".to_string(),
            depends_on: Vec::new(),
            priority: 2,
            max_steps: None,
        }]));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            observed.refresh(&controller);
            if observed
                .board
                .as_ref()
                .is_some_and(|board| board.items.len() == 1 && board.items[0].id == "alpha")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let board = observed.board.as_ref().expect("board snapshot");
        assert_eq!(board.tasks_file, ".anuket/tasks.toml");
        assert_eq!(board.items[0].state, "pending");
        assert!(board.loaded);
        let path = root.join(".anuket").join("tasks.toml");
        let saved = fs::read_to_string(&path).expect("tasks file written");
        assert!(saved.contains("[[tasks]]"), "{saved}");
        assert!(saved.contains("alpha"), "{saved}");
        assert!(saved.contains("priority = 2"), "{saved}");

        // An invalid graph (duplicate id) is rejected without touching the file.
        controller.dispatch(ShellCommand::SaveTaskBoard(vec![
            TaskBoardSpec {
                id: "dup".to_string(),
                prompt: "one".to_string(),
                ..TaskBoardSpec::default()
            },
            TaskBoardSpec {
                id: "dup".to_string(),
                prompt: "two".to_string(),
                ..TaskBoardSpec::default()
            },
        ]));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            observed.refresh(&controller);
            if observed
                .statuses
                .iter()
                .any(|status| status.contains("Task board invalid"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            observed
                .statuses
                .iter()
                .any(|status| status.contains("Task board invalid")),
            "statuses: {:?}",
            observed.statuses
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);

        // Running the board executes the task through the provider and streams
        // progress snapshots until the final report lands.
        controller.dispatch(ShellCommand::StartParallelRun {
            tasks: vec![TaskBoardSpec {
                id: "beta".to_string(),
                title: "Beta task".to_string(),
                prompt: "say hello".to_string(),
                depends_on: Vec::new(),
                priority: 0,
                max_steps: None,
            }],
            max_parallel: 3,
            auto_approve: false,
        });
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            observed.refresh(&controller);
            let done = observed.board.as_ref().is_some_and(|board| {
                !board.running
                    && board.items.iter().any(|item| {
                        item.id == "beta" && item.state == "succeeded" && !item.result.is_empty()
                    })
                    && board.last_summary.is_some()
            });
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let board = observed.board.as_ref().expect("board snapshot");
        assert!(!board.running, "{board:?}");
        assert_eq!(board.items.len(), 1, "{board:?}");
        assert_eq!(board.items[0].id, "beta");
        assert_eq!(board.items[0].state, "succeeded", "{board:?}");
        assert_eq!(board.max_parallel, 3);
        assert!(
            board
                .last_summary
                .as_deref()
                .unwrap_or_default()
                .contains("1 succeeded"),
            "{:?}",
            board.last_summary
        );
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("beta"), "{saved}");

        // Model refreshes carry the same board state.
        controller.dispatch(ShellCommand::CreateCheckpoint("after board".to_string()));
        let model = wait_for_model(&controller, "model carries board", |model| {
            model
                .task_board
                .items
                .iter()
                .any(|item| item.id == "beta" && item.state == "succeeded")
        });
        assert_eq!(model.task_board.count("succeeded"), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn controller_discovers_and_runs_tests() {
        let root = temp_workspace("tests");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"tests_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds_numbers() {\n        assert_eq!(super::add(2, 2), 4);\n    }\n}\n",
        )
        .unwrap();
        let controller = spawn_controller(&root, ProviderConfig::default());
        let mut observed = Observed::default();

        // Discovery finds the Rust test case and the cargo runner.
        controller.dispatch(ShellCommand::RefreshTests);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            observed.refresh(&controller);
            if observed
                .tests
                .as_ref()
                .is_some_and(|view| view.loaded && !view.cases.is_empty())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let view = observed.tests.as_ref().expect("tests snapshot");
        let case = view
            .cases
            .iter()
            .find(|case| case.name == "adds_numbers")
            .unwrap_or_else(|| panic!("missing case: {:?}", view.cases));
        let case_id = case.id.clone();
        assert_eq!(case.status, "pending");
        assert_eq!(case.runner, "cargo test");
        assert!(view.runners.iter().any(|runner| runner.name == "cargo test"));

        // Running the single case executes cargo test with a name filter and
        // streams the per-case result plus raw console output back.
        controller.dispatch(ShellCommand::RunTests(TestRunSelector::Case(
            case_id.clone(),
        )));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) {
            observed.refresh(&controller);
            let done = observed.tests.as_ref().is_some_and(|view| {
                !view.running
                    && view.last_run.is_some()
                    && view
                        .case(&case_id)
                        .is_some_and(|case| case.status == "passed")
            });
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let view = observed.tests.as_ref().expect("tests snapshot");
        assert!(!view.running, "{view:?}");
        let runner = view.runner("cargo test").expect("runner");
        let case = view.case(&case_id).expect("case");
        assert_eq!(case.status, "passed", "{case:?}; output: {}", runner.output);
        assert_eq!(runner.success, Some(true), "{runner:?}");
        assert!(!runner.output.is_empty());
        assert!(
            view.last_run
                .as_deref()
                .unwrap_or_default()
                .contains("1 passed"),
            "{:?}",
            view.last_run
        );

        // Model refreshes carry the same test explorer state.
        controller.dispatch(ShellCommand::CreateCheckpoint("after tests".to_string()));
        let model = wait_for_model(&controller, "model carries tests", |model| {
            model
                .test_explorer
                .case(&case_id)
                .is_some_and(|case| case.status == "passed")
        });
        assert_eq!(model.test_explorer.count("passed"), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// Everything the shell side can observe from the controller worker: the
    /// latest view-model snapshot plus the status lines it reported.
    #[derive(Default)]
    struct Observed {
        model: Option<UiModel>,
        statuses: Vec<String>,
        reloads: Vec<Vec<String>>,
        board: Option<anuket_ui::TaskBoardView>,
        tests: Option<anuket_ui::TestExplorerView>,
    }

    impl Observed {
        fn refresh(&mut self, controller: &LiveController) {
            for update in controller.drain_updates() {
                match update {
                    ShellUpdate::Model(model) => self.model = Some(*model),
                    ShellUpdate::Status(text) => {
                        if self.statuses.last().is_none_or(|last| *last != text) {
                            self.statuses.push(text);
                        }
                    }
                    ShellUpdate::ReloadFiles(paths) => self.reloads.push(paths),
                    ShellUpdate::TaskBoard(board) => self.board = Some(*board),
                    ShellUpdate::Tests(tests) => self.tests = Some(*tests),
                }
            }
        }
    }

    /// Session states the runtime reports as finished: nothing more will happen.
    fn terminal_status(status: &str) -> bool {
        matches!(
            status.to_ascii_lowercase().as_str(),
            "completed" | "failed" | "stopped" | "cancelled"
        )
    }

    #[test]
    fn controller_approves_gated_demo_calls_until_completion() {
        let root = temp_workspace("demo");
        let config = ProviderConfig {
            kind: ProviderKind::Demo,
            ..ProviderConfig::default()
        };
        let controller = spawn_controller(&root, config);
        controller.dispatch(ShellCommand::SendPrompt("run the scripted demo".to_string()));

        // Answer every gate the shell shows. The latch is released as soon as
        // the pending approval clears, so the same tool gating twice gets two
        // decisions instead of being swallowed, and any terminal state ends the
        // wait immediately instead of burning the deadline.
        let started = Instant::now();
        let mut observed = Observed::default();
        let mut decision_sent = false;
        while started.elapsed() < Duration::from_secs(60) {
            observed.refresh(&controller);
            let Some(model) = observed.model.as_ref() else {
                std::thread::sleep(Duration::from_millis(25));
                continue;
            };
            if terminal_status(&model.session_status) {
                break;
            }
            match &model.pending_approval {
                Some(_) if !decision_sent => {
                    decision_sent = true;
                    controller.dispatch(ShellCommand::ApprovePending);
                }
                None => decision_sent = false,
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let elapsed = started.elapsed();

        let model = observed.model.expect("model updates published");
        assert!(
            model.session_status.eq_ignore_ascii_case("completed"),
            "status={} pending={:?} after {elapsed:?}; controller said: {:?}; tool runs: {:?}",
            model.session_status,
            model
                .pending_approval
                .as_ref()
                .map(|pending| pending.tool.clone()),
            observed.statuses,
            model
                .tool_runs
                .iter()
                .map(|run| format!("{}={:?}", run.tool, run.ok))
                .collect::<Vec<_>>(),
        );
        assert!(
            model
                .tool_runs
                .iter()
                .any(|run| run.tool == "write_file" && run.ok == Some(true)),
            "{:?}",
            model.tool_runs
        );
        assert!(
            model
                .tool_runs
                .iter()
                .any(|run| run.tool == "run_command" && run.ok == Some(true)),
            "{:?}",
            model.tool_runs
        );
        assert!(root.join("anuket-demo").join("hello.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn controller_creates_and_restores_manual_checkpoint() {
        let root = temp_workspace("checkpoint");
        let controller = spawn_controller(&root, ProviderConfig::default());
        controller.dispatch(ShellCommand::CreateCheckpoint("before refactor".to_string()));
        let model = wait_for_model(&controller, "checkpoint listed", |model| {
            model
                .checkpoints
                .iter()
                .any(|checkpoint| checkpoint.label == "before refactor")
        });
        let checkpoint = model
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.label == "before refactor")
            .expect("checkpoint present")
            .clone();
        assert_eq!(checkpoint.kind, "manual");
        assert!(checkpoint.files >= 1, "{checkpoint:?}");

        // Simulate an agent edit after the checkpoint was captured.
        fs::write(root.join("README.md"), "# modified after checkpoint\n").unwrap();
        controller.dispatch(ShellCommand::RestoreCheckpoint(checkpoint.id.clone()));

        let started = Instant::now();
        let mut observed = Observed::default();
        while started.elapsed() < Duration::from_secs(30) {
            observed.refresh(&controller);
            let restored = observed
                .statuses
                .iter()
                .any(|status| status.starts_with("Restored checkpoint"));
            let reloaded = observed
                .reloads
                .iter()
                .any(|paths| paths.iter().any(|path| path == "README.md"));
            if restored && reloaded {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            observed
                .statuses
                .iter()
                .any(|status| status.starts_with("Restored checkpoint")),
            "statuses: {:?}",
            observed.statuses
        );
        assert!(
            observed
                .reloads
                .iter()
                .any(|paths| paths.iter().any(|path| path == "README.md")),
            "reloads: {:?}",
            observed.reloads
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "# temp workspace\n"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
