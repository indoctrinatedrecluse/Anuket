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
use anuket_core::{AppCore, SessionView, build_provider};
use anuket_events::{Event, EventKind};
use anuket_models::ProviderConfig;
use anuket_ui::{ShellCommand, ShellController, ShellUpdate};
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
}

impl Worker {
    async fn run(mut self, mut commands: UnboundedReceiver<ShellCommand>) {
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
        let model = viewmodel::build_ui_model(
            &self.core,
            view,
            &self.provider_label,
            &self.model_label,
            &prompt,
            self.recovered,
        );
        let _ = self.updates.send(ShellUpdate::Model(Box::new(model)));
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

    /// Everything the shell side can observe from the controller worker: the
    /// latest view-model snapshot plus the status lines it reported.
    #[derive(Default)]
    struct Observed {
        model: Option<UiModel>,
        statuses: Vec<String>,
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
}
