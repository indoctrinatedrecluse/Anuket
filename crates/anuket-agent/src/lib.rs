//! First-party agent loop (§19.7).
//!
//! Owns the state machine, tool dispatch, approval gate, cancellation, and
//! event emission; codex-rs is the reference, not a dependency. The model
//! provider sits behind the `ModelProvider` trait and every tool call goes
//! through the policy-gated `ToolExecutor`.
//!
//! Durable state: every event is appended to the session event log, every
//! conversation message is persisted in `messages`, and a pending approval
//! (with the exact tool call) survives process restarts so `Agent::restore`
//! can resume without losing state.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anuket_events::{Event, EventBus, EventKind};
use anuket_models::{
    ChatMessage, ModelError, ModelProvider, ModelRequest, ModelStreamEvent, RunGuardrails,
    ToolCallRequest,
};
use anuket_policy::{Decision, PolicyEngine};
use anuket_storage::{CompactionRow, PendingApprovalRow, RunReviewRow, Storage};
use anuket_tools::{ToolCall, ToolExecutor, ToolOutcome};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub mod history;
pub mod review;
pub mod subscription;

pub use review::{combine_diffs, combined_diff};
pub use subscription::{SubscriptionRunOutcome, SubscriptionRunRequest, run_subscription_task};

pub const DEFAULT_MAX_STEPS: usize = 16;
/// Reasoning text above this many characters is truncated in the emitted
/// `ModelReasoning` event (the full text is still persisted on the message).
pub const MAX_REASONING_EVENT_CHARS: usize = 12_000;
/// Consecutive identical tool calls that trigger the runaway-loop guard.
pub const LOOP_DETECTION_REPEAT: usize = 4;

#[derive(Debug, Default, Clone)]
struct StreamedOutput {
    reasoning: String,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Idle,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
    Cancelled,
    /// Auto-stopped by a guardrail (budget, wall-clock, loop detection).
    Stopped,
}

/// A policy-gated tool call waiting for a human decision.
#[derive(Debug, Clone)]
pub struct PendingToolCall {
    /// Internal (event/approval) id.
    pub call_id: Uuid,
    /// Provider-issued id the tool result must answer.
    pub model_call_id: String,
    pub tool_name: String,
    pub call: ToolCall,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub enum AgentRun {
    Completed {
        task_id: Uuid,
        session_id: Uuid,
        text: String,
    },
    AwaitingApproval {
        task_id: Option<Uuid>,
        session_id: Uuid,
        call_id: Uuid,
        tool: String,
        call: ToolCall,
        reason: String,
    },
    Cancelled {
        session_id: Uuid,
    },
    /// The run auto-stopped because a guardrail limit was hit or a runaway
    /// loop was detected.
    Stopped {
        task_id: Option<Uuid>,
        session_id: Uuid,
        reason: String,
    },
    Failed {
        session_id: Uuid,
        error: String,
    },
}

pub struct Agent {
    pub id: Uuid,
    pub session_id: Uuid,
    pub task_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub state: AgentState,
    pub policy: PolicyEngine,
    pub tools: Arc<ToolExecutor>,
    pub model: Arc<dyn ModelProvider>,
    pub events: Arc<EventBus>,
    pub storage: Arc<Storage>,
    pub messages: Vec<ChatMessage>,
    pending: Option<PendingToolCall>,
    max_steps: usize,
    guardrails: RunGuardrails,
    model_calls: usize,
    tool_calls: usize,
    tokens_used: u64,
    run_started: Option<Instant>,
    warned: HashSet<String>,
    guardrail_notes: Vec<String>,
    last_signature: Option<String>,
    repeated_calls: usize,
    last_compacted_len: usize,
    last_review: Option<RunReviewRow>,
}

impl Agent {
    pub fn new(
        policy: PolicyEngine,
        tools: Arc<ToolExecutor>,
        model: Arc<dyn ModelProvider>,
        events: Arc<EventBus>,
        storage: Arc<Storage>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            task_id: None,
            project_id: None,
            state: AgentState::Idle,
            policy,
            tools,
            model,
            events,
            storage,
            messages: Vec::new(),
            pending: None,
            max_steps: DEFAULT_MAX_STEPS,
            guardrails: RunGuardrails::default(),
            model_calls: 0,
            tool_calls: 0,
            tokens_used: 0,
            run_started: None,
            warned: HashSet::new(),
            guardrail_notes: Vec::new(),
            last_signature: None,
            repeated_calls: 0,
            last_compacted_len: 0,
            last_review: None,
        }
    }

    /// Rehydrate a session from SQLite: conversation history, session/task
    /// metadata, and any pending approval recorded before the restart.
    pub fn restore(
        session_id: Uuid,
        policy: PolicyEngine,
        tools: Arc<ToolExecutor>,
        model: Arc<dyn ModelProvider>,
        events: Arc<EventBus>,
        storage: Arc<Storage>,
    ) -> anyhow::Result<Self> {
        let messages = storage.load_messages(session_id)?;
        let session = storage.load_session(session_id)?;
        let pending = match storage.load_pending_approval(session_id)? {
            Some(row) => Some(Self::pending_from_row(&row)?),
            None => None,
        };
        let state = if pending.is_some() {
            AgentState::AwaitingApproval
        } else {
            AgentState::Idle
        };
        Ok(Self {
            id: session
                .as_ref()
                .and_then(|s| s.agent_id)
                .unwrap_or_else(Uuid::new_v4),
            session_id,
            task_id: session.as_ref().and_then(|s| s.task_id),
            project_id: None,
            state,
            policy,
            tools,
            model,
            events,
            storage,
            messages,
            pending,
            max_steps: DEFAULT_MAX_STEPS,
            guardrails: RunGuardrails::default(),
            model_calls: 0,
            tool_calls: 0,
            tokens_used: 0,
            run_started: None,
            warned: HashSet::new(),
            guardrail_notes: Vec::new(),
            last_signature: None,
            repeated_calls: 0,
            last_compacted_len: 0,
            last_review: None,
        })
    }

    fn pending_from_row(row: &PendingApprovalRow) -> anyhow::Result<PendingToolCall> {
        let call: ToolCall = serde_json::from_str(&row.arguments)?;
        Ok(PendingToolCall {
            call_id: row.call_id,
            model_call_id: row.model_call_id.clone(),
            tool_name: row.tool.clone(),
            call,
            reason: row.reason.clone(),
        })
    }

    pub fn with_project_id(mut self, project_id: Uuid) -> Self {
        self.project_id = Some(project_id);
        self
    }

    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// Apply resolved usage-safety guardrails (call/tool/time/token budgets
    /// and history limits).
    pub fn with_guardrails(mut self, guardrails: RunGuardrails) -> Self {
        self.guardrails = guardrails;
        self
    }

    pub fn guardrails(&self) -> RunGuardrails {
        self.guardrails
    }

    /// Review recorded for the most recent finished run, if any.
    pub fn last_review(&self) -> Option<&RunReviewRow> {
        self.last_review.as_ref()
    }

    pub fn pending(&self) -> Option<&PendingToolCall> {
        self.pending.as_ref()
    }

    fn begin_run(&mut self) {
        self.model_calls = 0;
        self.tool_calls = 0;
        self.tokens_used = 0;
        self.run_started = Some(Instant::now());
        self.warned.clear();
        self.guardrail_notes.clear();
        self.last_signature = None;
        self.repeated_calls = 0;
        self.last_compacted_len = 0;
    }

    /// Resuming after an approval pause restarts the active wall-clock budget
    /// so human think time does not count against the guardrail.
    fn resume_clock(&mut self) {
        if self.run_started.is_none() || self.state == AgentState::AwaitingApproval {
            self.run_started = Some(Instant::now());
        }
    }

    fn remaining_run_time(&self) -> Duration {
        let budget = Duration::from_secs(self.guardrails.max_run_seconds.max(1));
        self.run_started
            .map(|started| budget.saturating_sub(started.elapsed()))
            .unwrap_or(budget)
    }

    fn warn_guardrail(&mut self, kind: &str, message: String) {
        if !self.warned.insert(kind.to_string()) {
            return;
        }
        self.guardrail_notes.push(format!("warning: {kind}: {message}"));
        self.emit(EventKind::GuardrailTriggered {
            session_id: self.session_id,
            level: "warning".into(),
            kind: kind.to_string(),
            message,
        });
    }

    /// Emit a warning at 75% of a budget (once per kind). Returns true when the
    /// wall-clock budget is already exhausted.
    fn check_wall_clock(&mut self) -> bool {
        let budget_secs = self.guardrails.max_run_seconds.max(1);
        let Some(started) = self.run_started else {
            return false;
        };
        let elapsed = started.elapsed();
        if elapsed >= Duration::from_secs(budget_secs) {
            return true;
        }
        if elapsed.as_millis() as u64 * 4 >= budget_secs * 750 {
            self.warn_guardrail(
                "run_seconds",
                format!(
                    "run has used {:.0}% of its {budget_secs}s time budget",
                    elapsed.as_secs_f64() / budget_secs as f64 * 100.0
                ),
            );
        }
        false
    }

    fn emit(&self, kind: EventKind) {
        let event = Event::now(kind);
        if let Err(err) = self.storage.append_event(self.session_id, &event) {
            tracing::warn!(error = %err, "failed to persist event");
        }
        self.events.publish(event);
    }

    /// Snapshot the workspace before a run starts so the whole run can be
    /// rolled back to this point later.
    fn capture_run_checkpoint(&mut self, label: &str) {
        let title: String = label
            .lines()
            .next()
            .unwrap_or("run")
            .chars()
            .take(60)
            .collect();
        let label = format!("Before run: {title}");
        match self
            .tools
            .checkpoint_workspace(&label, "run", Some(&self.session_id.to_string()))
        {
            Ok(meta) => self.emit(EventKind::CheckpointCreated {
                checkpoint_id: meta.id,
                label: meta.label,
                kind: meta.kind,
                files: meta.files.len(),
            }),
            Err(err) => tracing::warn!(error = %err, "failed to capture run checkpoint"),
        }
    }

    /// Snapshot the target file of a mutating tool call before it executes.
    fn capture_edit_checkpoint(&mut self, call: &ToolCall, call_id: Uuid) {
        let session = self.session_id.to_string();
        match self
            .tools
            .checkpoint_before_call(call, Some(&session), &call_id.to_string())
        {
            Ok(Some(meta)) => self.emit(EventKind::CheckpointCreated {
                checkpoint_id: meta.id,
                label: meta.label,
                kind: meta.kind,
                files: meta.files.len(),
            }),
            Ok(None) => {}
            Err(err) => tracing::warn!(error = %err, "failed to capture edit checkpoint"),
        }
    }

    fn persist_message(&mut self, message: ChatMessage) {
        if let Err(err) = self.storage.append_next_message(self.session_id, &message) {
            tracing::warn!(error = %err, "failed to persist message");
        }
        self.messages.push(message);
    }

    fn system_prompt(&self) -> String {
        let editor_context = self.tools.editor_context_summary();
        let mut prompt = format!(
            "You are Anuket, an autonomous coding agent working inside the workspace at {root}. \
             Use the provided tools to inspect and modify files and to run commands. \
             Paths are workspace-relative. Prefer small, verifiable changes. \
             The workspace permission profile is {profile:?}: high-risk operations pause for human approval.\n\n\
             Tools: read_file, write_file, list_files, search_files, edit_file, get_editor_context, \
             run_command, git_status, git_diff. Prefer search_files + read_file to orient yourself, \
             edit_file for targeted edits to existing files, and get_editor_context to see what the \
             user currently has open (including unsaved buffers and excerpts).",
            root = self.tools.workspace.root.display(),
            profile = self.policy.profile(),
        );
        if !editor_context.trim().is_empty() {
            prompt.push_str("\n\n## Editor state (from the editor's open documents)\n");
            prompt.push_str(&editor_context);
        }
        prompt
    }

    /// Start a new task and drive the loop until completion, cancellation, or
    /// an approval gate.
    pub async fn run_task(
        &mut self,
        title: &str,
        prompt: &str,
        cancel: CancellationToken,
    ) -> anyhow::Result<AgentRun> {
        self.begin_run();
        self.state = AgentState::Running;
        let task_id = Uuid::new_v4();
        self.task_id = Some(task_id);
        self.storage
            .create_task(task_id, self.project_id, title, "running")?;
        self.storage
            .create_session(self.session_id, Some(task_id), Some(self.id), "running")?;

        self.emit(EventKind::TaskCreated {
            task_id,
            title: title.to_string(),
        });
        self.emit(EventKind::AgentStarted {
            agent_id: self.id,
            session_id: self.session_id,
        });

        self.capture_run_checkpoint(title);

        self.persist_message(ChatMessage::user(prompt));
        self.emit(EventKind::UserMessageAdded {
            session_id: self.session_id,
            text: prompt.to_string(),
        });

        self.drive(cancel).await
    }

    /// Continue the existing task/session with a follow-up prompt. Conversation
    /// history and usage accounting carry over; per-run budgets reset.
    pub async fn continue_with(
        &mut self,
        prompt: &str,
        cancel: CancellationToken,
    ) -> anyhow::Result<AgentRun> {
        self.begin_run();
        self.state = AgentState::Running;
        let task_id = match self.task_id {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4();
                self.task_id = Some(id);
                let title = prompt.lines().next().unwrap_or("follow-up").chars().take(80).collect::<String>();
                self.storage
                    .create_task(id, self.project_id, &title, "running")?;
                self.emit(EventKind::TaskCreated {
                    task_id: id,
                    title,
                });
                id
            }
        };
        let _ = self.storage.set_task_status(task_id, "running");
        if self.storage.load_session(self.session_id)?.is_none() {
            self.storage
                .create_session(self.session_id, Some(task_id), Some(self.id), "running")?;
            self.emit(EventKind::AgentStarted {
                agent_id: self.id,
                session_id: self.session_id,
            });
        } else {
            let _ = self.storage.set_session_status(self.session_id, "running");
        }

        self.capture_run_checkpoint(prompt);

        self.persist_message(ChatMessage::user(prompt));
        self.emit(EventKind::UserMessageAdded {
            session_id: self.session_id,
            text: prompt.to_string(),
        });

        self.drive(cancel).await
    }

    /// Approve a pending tool call, execute it, and resume the loop from the
    /// saved conversation state.
    pub async fn approve(
        &mut self,
        call_id: Uuid,
        cancel: CancellationToken,
    ) -> anyhow::Result<AgentRun> {
        let pending = self.take_pending(call_id)?;
        self.storage.record_approval(call_id, "approved", None)?;
        self.emit(EventKind::ApprovalGranted { call_id });
        self.storage.clear_pending_approval(call_id)?;
        self.state = AgentState::Running;
        self.resume_clock();
        let _ = self.storage.set_session_status(self.session_id, "running");

        if cancel.is_cancelled() {
            return self.finish_cancelled();
        }

        if self.tool_calls >= self.guardrails.max_tool_calls as usize {
            return self.finish_stopped(
                "tool_calls",
                &format!(
                    "tool call budget reached ({} calls)",
                    self.guardrails.max_tool_calls
                ),
            );
        }
        self.tool_calls += 1;
        let max_tools = self.guardrails.max_tool_calls as usize;
        if self.tool_calls * 4 >= max_tools * 3 && self.tool_calls < max_tools {
            self.warn_guardrail(
                "tool_calls",
                format!("{} of {max_tools} tool calls used", self.tool_calls),
            );
        }

        // Capture a per-edit checkpoint before executing an approved write so
        // the single file change can be rolled back from the checkpoint list.
        if matches!(
            pending.call,
            ToolCall::WriteFile { .. } | ToolCall::EditFile { .. }
        ) {
            self.capture_edit_checkpoint(&pending.call, call_id);
        }

        let tools = self.tools.clone();
        let execute_cancel = cancel.child_token();
        let outcome = {
            let fut = tools.execute_approved(&pending.call, &execute_cancel);
            tokio::pin!(fut);
            let sleep = tokio::time::sleep(self.remaining_run_time());
            tokio::pin!(sleep);
            tokio::select! {
                result = &mut fut => Some(result),
                _ = cancel.cancelled() => {
                    execute_cancel.cancel();
                    None
                }
                _ = &mut sleep => {
                    execute_cancel.cancel();
                    return self.finish_stopped(
                        "run_seconds",
                        &format!(
                            "tool call exceeded the {}s run time budget",
                            self.guardrails.max_run_seconds
                        ),
                    );
                }
            }
        };
        match outcome {
            None => return self.finish_cancelled(),
            Some(Ok(outcome)) => self.record_tool_outcome(&pending, outcome),
            Some(Err(err)) => self.record_tool_failure(&pending, &format!("tool error: {err}")),
        }
        self.drive(cancel).await
    }

    /// Deny a pending tool call; the model receives the denial and the run
    /// resumes.
    pub async fn deny(
        &mut self,
        call_id: Uuid,
        reason: Option<&str>,
        cancel: CancellationToken,
    ) -> anyhow::Result<AgentRun> {
        let pending = self.take_pending(call_id)?;
        self.storage.record_approval(call_id, "denied", reason)?;
        self.emit(EventKind::ApprovalDenied { call_id });
        self.storage.clear_pending_approval(call_id)?;
        let text = match reason {
            Some(reason) => format!("denied by user: {reason}"),
            None => "denied by user".to_string(),
        };
        self.record_tool_denied(&pending, &text);
        self.state = AgentState::Running;
        self.resume_clock();
        let _ = self.storage.set_session_status(self.session_id, "running");
        self.drive(cancel).await
    }

    fn take_pending(&mut self, call_id: Uuid) -> anyhow::Result<PendingToolCall> {
        match &self.pending {
            Some(pending) if pending.call_id == call_id => {
                Ok(self.pending.take().expect("pending checked above"))
            }
            Some(pending) => anyhow::bail!(
                "call {} is pending approval, not {}",
                pending.call_id,
                call_id
            ),
            None => anyhow::bail!("no pending approval for call {call_id}"),
        }
    }

    async fn drive(&mut self, cancel: CancellationToken) -> anyhow::Result<AgentRun> {
        let model_cap = self
            .max_steps
            .min(self.guardrails.max_model_calls.max(1) as usize);
        for _step in 0..model_cap {
            if cancel.is_cancelled() {
                return self.finish_cancelled();
            }
            if self.check_wall_clock() {
                return self.finish_stopped(
                    "run_seconds",
                    &format!(
                        "run exceeded the {}s time budget",
                        self.guardrails.max_run_seconds
                    ),
                );
            }
            if self.model_calls >= self.guardrails.max_model_calls as usize {
                return self.finish_stopped(
                    "model_calls",
                    &format!(
                        "model call budget reached ({} calls)",
                        self.guardrails.max_model_calls
                    ),
                );
            }
            if self.tokens_used >= self.guardrails.max_total_tokens {
                return self.finish_stopped(
                    "tokens",
                    &format!(
                        "token budget reached ({} tokens)",
                        self.guardrails.max_total_tokens
                    ),
                );
            }

            // Bounded context window: the full history stays in SQLite, only
            // the guardrail-sized window plus a summary is sent to the model.
            let base_system = self.system_prompt();
            let plan = history::build_context(&base_system, &self.messages, &self.guardrails);
            self.record_compaction(&plan);
            let prompt_chars = plan.system.chars().count()
                + plan.messages.iter().map(history::message_chars).sum::<usize>();
            let request = ModelRequest {
                model: None,
                system: Some(plan.system),
                messages: plan.messages,
                tools: ToolCall::schemas(),
                temperature: None,
                max_tokens: None,
            };

            self.model_calls += 1;
            let max_models = self.guardrails.max_model_calls as usize;
            if self.model_calls * 4 >= max_models * 3 && self.model_calls < max_models {
                self.warn_guardrail(
                    "model_calls",
                    format!("{} of {max_models} model calls used", self.model_calls),
                );
            }

            let model = self.model.clone();
            let streamed = Arc::new(Mutex::new(StreamedOutput::default()));
            let sink_state = streamed.clone();
            let sink = move |event: ModelStreamEvent| {
                if let Ok(mut acc) = sink_state.lock() {
                    match event {
                        ModelStreamEvent::ReasoningDelta(delta) => acc.reasoning.push_str(&delta),
                        ModelStreamEvent::TextDelta(delta) => acc.text.push_str(&delta),
                    }
                }
            };
            let call_cancel = cancel.child_token();
            let remaining = self.remaining_run_time();
            let response = {
                let fut = model.complete_streaming(request, call_cancel.clone(), &sink);
                tokio::pin!(fut);
                let sleep = tokio::time::sleep(remaining);
                tokio::pin!(sleep);
                tokio::select! {
                    result = &mut fut => result,
                    _ = cancel.cancelled() => {
                        call_cancel.cancel();
                        return self.finish_cancelled();
                    }
                    _ = &mut sleep => {
                        call_cancel.cancel();
                        return self.finish_stopped(
                            "run_seconds",
                            &format!(
                                "model call exceeded the {}s run time budget",
                                self.guardrails.max_run_seconds
                            ),
                        );
                    }
                }
            };
            let streamed = streamed.lock().map(|guard| guard.clone()).unwrap_or_default();

            let response = match response {
                Ok(response) => response,
                Err(ModelError::Cancelled) => {
                    if cancel.is_cancelled() || self.remaining_run_time().is_zero() {
                        if self.remaining_run_time().is_zero() {
                            return self.finish_stopped(
                                "run_seconds",
                                &format!(
                                    "model call exceeded the {}s run time budget",
                                    self.guardrails.max_run_seconds
                                ),
                            );
                        }
                        return self.finish_cancelled();
                    }
                    return self.finish_stopped("run_seconds", "model call was cancelled");
                }
                Err(err) => return self.finish_failed(&err.to_string()),
            };

            let reasoning = response
                .reasoning
                .clone()
                .filter(|text| !text.trim().is_empty())
                .or_else(|| {
                    if streamed.reasoning.trim().is_empty() {
                        None
                    } else {
                        Some(streamed.reasoning.clone())
                    }
                });
            let text = if response.text.is_empty() && !streamed.text.is_empty() {
                streamed.text.clone()
            } else {
                response.text.clone()
            };

            if let Some(reasoning_text) = reasoning.as_deref() {
                let truncated = reasoning_text.chars().count() > MAX_REASONING_EVENT_CHARS;
                let shown: String = reasoning_text
                    .chars()
                    .take(MAX_REASONING_EVENT_CHARS)
                    .collect();
                self.emit(EventKind::ModelReasoning {
                    session_id: self.session_id,
                    model: response.model.clone(),
                    text: shown,
                    truncated,
                });
            }
            self.emit(EventKind::ModelResponded {
                session_id: self.session_id,
                model: response.model.clone(),
                text: text.clone(),
                tool_calls: response.tool_calls.len(),
            });

            let output_chars = text.chars().count()
                + reasoning
                    .as_deref()
                    .map(|r| r.chars().count())
                    .unwrap_or(0)
                + response
                    .tool_calls
                    .iter()
                    .map(|call| call.name.len() + call.arguments.to_string().len())
                    .sum::<usize>();
            self.account_usage(&response.model, response.usage.as_ref(), prompt_chars, output_chars);

            let tool_calls = response.tool_calls.clone();
            self.persist_message(
                ChatMessage::assistant(text.clone(), tool_calls.clone())
                    .with_reasoning(reasoning.clone()),
            );

            if self.tokens_used >= self.guardrails.max_total_tokens {
                return self.finish_stopped(
                    "tokens",
                    &format!(
                        "token budget reached ({} of {} tokens)",
                        self.tokens_used, self.guardrails.max_total_tokens
                    ),
                );
            }

            if tool_calls.is_empty() {
                return self.finish_completed(&text);
            }

            for request in &tool_calls {
                if cancel.is_cancelled() {
                    return self.finish_cancelled();
                }
                if self.check_wall_clock() {
                    return self.finish_stopped(
                        "run_seconds",
                        &format!(
                            "run exceeded the {}s time budget",
                            self.guardrails.max_run_seconds
                        ),
                    );
                }
                if let Some(run) = self.handle_tool_call(request, &cancel).await? {
                    return Ok(run);
                }
            }
        }

        if self.model_calls >= self.guardrails.max_model_calls as usize {
            self.finish_stopped(
                "model_calls",
                &format!(
                    "model call budget reached ({} calls)",
                    self.guardrails.max_model_calls
                ),
            )
        } else {
            self.finish_stopped(
                "max_steps",
                &format!("maximum agent steps reached ({model_cap}); stopping"),
            )
        }
    }

    /// Returns `Ok(Some(run))` when paused for approval or stopped by a
    /// guardrail, `Ok(None)` when the call finished and the loop should continue.
    async fn handle_tool_call(
        &mut self,
        request: &ToolCallRequest,
        cancel: &CancellationToken,
    ) -> anyhow::Result<Option<AgentRun>> {
        // Runaway-loop guard: repeated identical calls stop the run.
        let signature = format!("{}:{}", request.name, request.arguments);
        if self.last_signature.as_deref() == Some(signature.as_str()) {
            self.repeated_calls += 1;
        } else {
            self.last_signature = Some(signature);
            self.repeated_calls = 1;
        }
        if self.repeated_calls >= LOOP_DETECTION_REPEAT {
            let reason = format!(
                "repeated identical tool call `{}` {} times in a row; stopping to avoid a runaway loop",
                request.name, self.repeated_calls
            );
            return self.finish_stopped("loop_detected", &reason).map(Some);
        }

        let call_id = Uuid::new_v4();
        let call = match ToolCall::from_function(&request.name, &request.arguments) {
            Ok(call) => call,
            Err(err) => {
                // Invalid model tool call: surface the error to the model
                // instead of failing the whole run.
                self.emit(EventKind::ToolCallRequested {
                    call_id,
                    tool: request.name.clone(),
                    summary: format!("invalid arguments: {err}"),
                    arguments: Some(request.arguments.clone()),
                });
                self.emit(EventKind::ToolCallCompleted { call_id, ok: false });
                self.persist_message(ChatMessage::tool_result(
                    request.id.clone(),
                    request.name.clone(),
                    format!("invalid tool call: {err}"),
                ));
                return Ok(None);
            }
        };

        if self.tool_calls >= self.guardrails.max_tool_calls as usize {
            return self
                .finish_stopped(
                    "tool_calls",
                    &format!(
                        "tool call budget reached ({} calls)",
                        self.guardrails.max_tool_calls
                    ),
                )
                .map(Some);
        }
        self.tool_calls += 1;
        let max_tools = self.guardrails.max_tool_calls as usize;
        if self.tool_calls * 4 >= max_tools * 3 && self.tool_calls < max_tools {
            self.warn_guardrail(
                "tool_calls",
                format!("{} of {max_tools} tool calls used", self.tool_calls),
            );
        }

        self.emit(EventKind::ToolCallRequested {
            call_id,
            tool: call.name().to_string(),
            summary: call.summary(),
            arguments: Some(call.to_arguments()),
        });

        // Capture a per-edit checkpoint before an auto-approved write so the
        // single file change can be rolled back individually.
        if matches!(
            call,
            ToolCall::WriteFile { .. } | ToolCall::EditFile { .. }
        ) && self.policy.decide(call.capability(), call.risk()) == Decision::Allow
        {
            self.capture_edit_checkpoint(&call, call_id);
        }

        let tools = self.tools.clone();
        let execute_cancel = cancel.child_token();
        let outcome = {
            let fut = tools.execute(&call, &execute_cancel);
            tokio::pin!(fut);
            let sleep = tokio::time::sleep(self.remaining_run_time());
            tokio::pin!(sleep);
            tokio::select! {
                result = &mut fut => result?,
                _ = cancel.cancelled() => {
                    execute_cancel.cancel();
                    return self.finish_cancelled().map(Some);
                }
                _ = &mut sleep => {
                    execute_cancel.cancel();
                    return self
                        .finish_stopped(
                            "run_seconds",
                            &format!(
                                "tool call exceeded the {}s run time budget",
                                self.guardrails.max_run_seconds
                            ),
                        )
                        .map(Some);
                }
            }
        };
        if let Some(reason) = outcome.needs_approval {
            let tool_name = call.name().to_string();
            let row = PendingApprovalRow {
                call_id,
                session_id: self.session_id,
                model_call_id: request.id.clone(),
                tool: tool_name.clone(),
                arguments: serde_json::to_string(&call)?,
                reason: reason.clone(),
                created_at_ms: now_ms(),
            };
            self.storage.save_pending_approval(&row)?;
            self.emit(EventKind::ApprovalRequired {
                call_id,
                reason: reason.clone(),
                tool: tool_name.clone(),
                arguments: Some(call.to_arguments()),
            });
            self.pending = Some(PendingToolCall {
                call_id,
                model_call_id: request.id.clone(),
                tool_name: tool_name.clone(),
                call: call.clone(),
                reason: reason.clone(),
            });
            self.state = AgentState::AwaitingApproval;
            let _ = self.storage.set_session_status(self.session_id, "awaiting_approval");
            return Ok(Some(AgentRun::AwaitingApproval {
                task_id: self.task_id,
                session_id: self.session_id,
                call_id,
                tool: tool_name,
                call,
                reason,
            }));
        }

        let pending = PendingToolCall {
            call_id,
            model_call_id: request.id.clone(),
            tool_name: call.name().to_string(),
            reason: String::new(),
            call,
        };
        self.record_tool_outcome(&pending, outcome);
        Ok(None)
    }

    fn record_tool_outcome(&mut self, pending: &PendingToolCall, outcome: ToolOutcome) {
        let ok = outcome.ok;
        let files: Vec<String> = outcome
            .file_changes
            .iter()
            .map(|change| change.path.clone())
            .collect();
        let combined = combine_diffs(
            outcome
                .file_changes
                .iter()
                .map(|change| change.diff.clone()),
        );
        if let Err(err) = self.storage.record_tool_execution_with_diff(
            pending.call_id,
            self.session_id,
            &pending.tool_name,
            ok,
            &outcome.output,
            combined.as_deref(),
            &files,
        ) {
            tracing::warn!(error = %err, "failed to record tool execution");
        }
        for change in &outcome.file_changes {
            if let Err(err) = self.storage.record_workspace_change(
                Some(self.tools.workspace.id),
                &change.path,
                "modified",
                Some(&change.diff),
            ) {
                tracing::warn!(error = %err, "failed to record workspace change");
            }
            self.emit(EventKind::FileChanged {
                path: change.path.clone(),
                diff: Some(change.diff.clone()),
            });
        }
        self.emit(EventKind::ToolCallCompleted {
            call_id: pending.call_id,
            ok,
        });
        let content = if outcome.output.is_empty() {
            if ok {
                "(ok)".to_string()
            } else {
                "(failed)".to_string()
            }
        } else {
            outcome.output
        };
        self.persist_message(ChatMessage::tool_result(
            pending.model_call_id.clone(),
            pending.tool_name.clone(),
            content,
        ));
    }

    fn record_tool_failure(&mut self, pending: &PendingToolCall, error: &str) {
        let _ = self.storage.record_tool_execution(
            pending.call_id,
            self.session_id,
            &pending.tool_name,
            false,
            error,
        );
        self.emit(EventKind::ToolCallCompleted {
            call_id: pending.call_id,
            ok: false,
        });
        self.persist_message(ChatMessage::tool_result(
            pending.model_call_id.clone(),
            pending.tool_name.clone(),
            error.to_string(),
        ));
    }

    fn record_tool_denied(&mut self, pending: &PendingToolCall, text: &str) {
        let _ = self.storage.record_tool_execution(
            pending.call_id,
            self.session_id,
            &pending.tool_name,
            false,
            text,
        );
        self.emit(EventKind::ToolCallCompleted {
            call_id: pending.call_id,
            ok: false,
        });
        self.persist_message(ChatMessage::tool_result(
            pending.model_call_id.clone(),
            pending.tool_name.clone(),
            text.to_string(),
        ));
    }

    fn record_compaction(&mut self, plan: &history::ContextPlan) {
        let Some(info) = &plan.compaction else { return };
        if info.messages_before == self.last_compacted_len {
            return;
        }
        self.last_compacted_len = info.messages_before;
        let row = CompactionRow {
            session_id: self.session_id,
            messages_before: info.messages_before,
            messages_after: info.messages_after,
            summary: info.summary.clone(),
            created_at_ms: 0,
        };
        if let Err(err) = self.storage.record_compaction(&row) {
            tracing::warn!(error = %err, "failed to record history compaction");
        }
        self.emit(EventKind::HistoryCompacted {
            session_id: self.session_id,
            messages_before: info.messages_before,
            messages_after: info.messages_after,
            summary_chars: info.summary.chars().count(),
        });
    }

    fn account_usage(
        &mut self,
        model: &str,
        usage: Option<&anuket_models::ModelUsage>,
        prompt_chars: usize,
        output_chars: usize,
    ) {
        let reported = usage.filter(|u| {
            u.input_tokens.is_some() || u.output_tokens.is_some() || u.total_tokens.is_some()
        });
        let (input, output, total, estimated) = match reported {
            Some(u) => {
                let input = u.input_tokens;
                let output = u.output_tokens;
                let total = u.total_tokens.or_else(|| match (input, output) {
                    (Some(i), Some(o)) => Some(i + o),
                    _ => None,
                });
                (input, output, total, false)
            }
            None => {
                let input = history::estimate_tokens(prompt_chars) as u64;
                let output = history::estimate_tokens(output_chars) as u64;
                (Some(input), Some(output), Some(input + output), true)
            }
        };
        let tokens = total.unwrap_or_else(|| input.unwrap_or(0) + output.unwrap_or(0));
        self.tokens_used = self.tokens_used.saturating_add(tokens);
        if let Err(err) = self.storage.record_usage(
            self.session_id,
            model,
            input,
            output,
            total,
            estimated,
        ) {
            tracing::warn!(error = %err, "failed to record model usage");
        }
        self.emit(EventKind::UsageRecorded {
            session_id: self.session_id,
            model: model.to_string(),
            input_tokens: input,
            output_tokens: output,
            total_tokens: total,
            estimated,
        });
        let limit = self.guardrails.max_total_tokens;
        if limit > 0
            && self.tokens_used.saturating_mul(4) >= limit.saturating_mul(3)
            && self.tokens_used < limit
        {
            self.warn_guardrail(
                "tokens",
                format!("{} of {limit} token budget used", self.tokens_used),
            );
        }
    }

    fn finalize_review(&mut self, outcome: &str) -> Option<RunReviewRow> {
        let task_id = self.task_id?;
        let duration_ms = self
            .run_started
            .map(|started| started.elapsed().as_millis() as u64)
            .unwrap_or(0);
        match review::build_run_review(
            &self.storage,
            self.session_id,
            task_id,
            outcome,
            duration_ms,
            &self.guardrail_notes,
        ) {
            Ok(row) => {
                if let Err(err) = self.storage.record_run_review(&row) {
                    tracing::warn!(error = %err, "failed to persist run review");
                }
                self.emit(EventKind::ReviewCompleted {
                    task_id,
                    passed: row.passed,
                    summary: row.summary.clone(),
                });
                self.last_review = Some(row.clone());
                Some(row)
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to build run review");
                None
            }
        }
    }

    fn finish_completed(&mut self, text: &str) -> anyhow::Result<AgentRun> {
        let _ = self.finalize_review("completed");
        let task_id = self.task_id.unwrap_or_else(Uuid::new_v4);
        if let Some(task_id) = self.task_id {
            let _ = self.storage.set_task_status(task_id, "completed");
        }
        self.state = AgentState::Completed;
        let _ = self.storage.set_session_status(self.session_id, "completed");
        self.emit(EventKind::AgentTaskCompleted { task_id });
        Ok(AgentRun::Completed {
            task_id,
            session_id: self.session_id,
            text: text.to_string(),
        })
    }

    fn finish_failed(&mut self, error: &str) -> anyhow::Result<AgentRun> {
        let _ = self.finalize_review("failed");
        self.state = AgentState::Failed;
        if let Some(task_id) = self.task_id {
            let _ = self.storage.set_task_status(task_id, "failed");
        }
        let _ = self.storage.set_session_status(self.session_id, "failed");
        self.emit(EventKind::AgentFailed {
            session_id: self.session_id,
            error: error.to_string(),
        });
        Ok(AgentRun::Failed {
            session_id: self.session_id,
            error: error.to_string(),
        })
    }

    fn finish_cancelled(&mut self) -> anyhow::Result<AgentRun> {
        let _ = self.finalize_review("cancelled");
        self.state = AgentState::Cancelled;
        if let Some(task_id) = self.task_id {
            let _ = self.storage.set_task_status(task_id, "cancelled");
        }
        let _ = self.storage.set_session_status(self.session_id, "cancelled");
        self.emit(EventKind::AgentCancelled {
            session_id: self.session_id,
        });
        Ok(AgentRun::Cancelled {
            session_id: self.session_id,
        })
    }

    /// Auto-stop: a guardrail limit was hit or a runaway loop was detected.
    fn finish_stopped(&mut self, kind: &str, reason: &str) -> anyhow::Result<AgentRun> {
        self.guardrail_notes.push(format!("limit: {kind}: {reason}"));
        self.emit(EventKind::GuardrailTriggered {
            session_id: self.session_id,
            level: "limit".into(),
            kind: kind.to_string(),
            message: reason.to_string(),
        });
        let _ = self.finalize_review("stopped");
        self.state = AgentState::Stopped;
        if let Some(task_id) = self.task_id {
            let _ = self.storage.set_task_status(task_id, "stopped");
        }
        let _ = self.storage.set_session_status(self.session_id, "stopped");
        self.emit(EventKind::AgentStopped {
            session_id: self.session_id,
            reason: reason.to_string(),
        });
        Ok(AgentRun::Stopped {
            task_id: self.task_id,
            session_id: self.session_id,
            reason: reason.to_string(),
        })
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use anuket_editor::DocumentService;
    use anuket_git::GitService;
    use anuket_models::{ModelCapabilities, ModelResponse, ScriptedProvider};
    use anuket_policy::PermissionProfile;
    use anuket_workspace::Workspace;
    use serde_json::json;

    struct Harness {
        root: PathBuf,
        storage: Arc<Storage>,
        events: Arc<EventBus>,
        tools: Arc<ToolExecutor>,
        policy: PolicyEngine,
    }

    impl Harness {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("anuket-agent-test-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let workspace = Workspace::new(root.clone(), PermissionProfile::Supervised);
            let policy = PolicyEngine::new(PermissionProfile::Supervised);
            let tools = ToolExecutor::new(
                workspace,
                policy.clone(),
                DocumentService::new(),
                GitService::open(root.clone()),
            );
            Self {
                root,
                storage: Arc::new(Storage::in_memory().unwrap()),
                events: Arc::new(EventBus::new(64)),
                tools: Arc::new(tools),
                policy,
            }
        }

        fn agent(&self, model: Arc<dyn ModelProvider>) -> Agent {
            Agent::new(
                self.policy.clone(),
                self.tools.clone(),
                model,
                self.events.clone(),
                self.storage.clone(),
            )
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn tool_call_response(id: &str, name: &str, arguments: serde_json::Value) -> ModelResponse {
        ModelResponse {
            model: "scripted".into(),
            text: String::new(),
            tool_calls: vec![ToolCallRequest {
                id: id.to_string(),
                name: name.to_string(),
                arguments,
            }],
            finish_reason: None,
            usage: None,
            reasoning: None,
        }
    }

    #[tokio::test]
    async fn multi_step_tool_loop_completes_and_persists() {
        let harness = Harness::new();
        std::fs::write(harness.root.join("hello.txt"), "hello world").unwrap();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "read_file", json!({"path": "hello.txt"})),
            ModelResponse::text("scripted", "read it successfully"),
        ]));
        let mut agent = harness.agent(provider.clone());

        let run = agent
            .run_task("read hello", "Read hello.txt", CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Completed { text, .. } => assert_eq!(text, "read it successfully"),
            other => panic!("unexpected run: {other:?}"),
        }

        // Conversation: user, assistant(tool call), tool result, assistant final.
        let messages = harness.storage.load_messages(agent.session_id).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[2].role, anuket_models::Role::Tool);
        assert!(messages[2].content.contains("hello world"));

        // Second model request must carry the tool result.
        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].messages.len(), 3);
        assert_eq!(requests[0].tools.len(), ToolCall::schemas().len());

        let events = harness.storage.load_events(agent.session_id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.kind.type_name()).collect();
        assert!(names.contains(&"TaskCreated"));
        assert!(names.contains(&"AgentStarted"));
        assert!(names.contains(&"ToolCallRequested"));
        assert!(names.contains(&"ToolCallCompleted"));
        assert!(names.contains(&"AgentTaskCompleted"));

        let task = harness.storage.list_tasks().unwrap();
        assert_eq!(task.len(), 1);
        assert_eq!(task[0].status, "completed");
    }

    #[tokio::test]
    async fn high_risk_call_pauses_then_resumes_on_approval() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "run_command", json!({"program": "git", "args": ["push"]})),
            ModelResponse::text("scripted", "done after approval"),
        ]));
        let mut agent = harness.agent(provider);

        let run = agent
            .run_task("push", "Push the branch", CancellationToken::new())
            .await
            .unwrap();
        let call_id = match run {
            AgentRun::AwaitingApproval { call_id, tool, .. } => {
                assert_eq!(tool, "run_command");
                call_id
            }
            other => panic!("expected approval gate, got {other:?}"),
        };
        assert_eq!(agent.state, AgentState::AwaitingApproval);
        assert!(harness.storage.load_pending_approval(agent.session_id).unwrap().is_some());

        let run = agent
            .approve(call_id, CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Completed { text, .. } => assert_eq!(text, "done after approval"),
            other => panic!("unexpected run: {other:?}"),
        }
        assert!(harness.storage.load_pending_approval(agent.session_id).unwrap().is_none());

        let events = harness.storage.load_events(agent.session_id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.kind.type_name()).collect();
        assert!(names.contains(&"ApprovalRequired"));
        assert!(names.contains(&"ApprovalGranted"));
        assert!(names.contains(&"AgentTaskCompleted"));
    }

    #[tokio::test]
    async fn deny_returns_control_to_model() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "run_command", json!({"program": "git", "args": ["push"]})),
            ModelResponse::text("scripted", "understood, not pushing"),
        ]));
        let mut agent = harness.agent(provider);

        let run = agent
            .run_task("push", "Push the branch", CancellationToken::new())
            .await
            .unwrap();
        let call_id = match run {
            AgentRun::AwaitingApproval { call_id, .. } => call_id,
            other => panic!("expected approval gate, got {other:?}"),
        };

        let run = agent
            .deny(call_id, Some("no pushes today"), CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Completed { text, .. } => assert_eq!(text, "understood, not pushing"),
            other => panic!("unexpected run: {other:?}"),
        }
        let messages = harness.storage.load_messages(agent.session_id).unwrap();
        assert!(messages.last().is_some());
        assert!(messages.iter().any(|m| m.content.contains("denied by user: no pushes today")));
    }

    #[tokio::test]
    async fn restore_resumes_pending_approval_after_restart() {
        let harness = Harness::new();
        // run_command (High risk) triggers the approval gate under Supervised.
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "run_command", json!({"program": "git", "args": ["push"]})),
            ModelResponse::text("scripted", "resumed after restart"),
        ]));
        let mut agent = harness.agent(provider);
        let run = agent
            .run_task("push", "Push the branch", CancellationToken::new())
            .await
            .unwrap();
        let call_id = match run {
            AgentRun::AwaitingApproval { call_id, .. } => call_id,
            other => panic!("expected approval gate, got {other:?}"),
        };
        let session_id = agent.session_id;
        drop(agent);

        // Fresh process: rebuild the agent from SQLite only.
        let resumed_provider = Arc::new(ScriptedProvider::new([ModelResponse::text(
            "scripted",
            "resumed after restart",
        )]));
        let mut restored = Agent::restore(
            session_id,
            harness.policy.clone(),
            harness.tools.clone(),
            resumed_provider,
            harness.events.clone(),
            harness.storage.clone(),
        )
        .unwrap();
        assert_eq!(restored.state, AgentState::AwaitingApproval);
        assert_eq!(restored.pending().map(|p| p.call_id), Some(call_id));
        assert!(!restored.messages.is_empty());

        let run = restored
            .approve(call_id, CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Completed { text, .. } => assert_eq!(text, "resumed after restart"),
            other => panic!("unexpected run: {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancelled_token_stops_before_model_call() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([ModelResponse::text("scripted", "never")]));
        let mut agent = harness.agent(provider.clone());
        let cancel = CancellationToken::new();
        cancel.cancel();

        let run = agent
            .run_task("cancel me", "do nothing", cancel)
            .await
            .unwrap();
        assert!(matches!(run, AgentRun::Cancelled { .. }));
        assert_eq!(agent.state, AgentState::Cancelled);
        assert!(provider.requests().is_empty());
    }

    #[tokio::test]
    async fn invalid_tool_call_is_reported_to_model_without_failing_run() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "write_file", json!({"path": "missing-content"})),
            ModelResponse::text("scripted", "recovered"),
        ]));
        let mut agent = harness.agent(provider);
        let run = agent
            .run_task("bad call", "write", CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Completed { text, .. } => assert_eq!(text, "recovered"),
            other => panic!("unexpected run: {other:?}"),
        }
        let messages = harness.storage.load_messages(agent.session_id).unwrap();
        assert!(messages.iter().any(|m| m.content.contains("invalid tool call")));
    }

    fn guardrails(max_messages: usize, max_chars: usize) -> RunGuardrails {
        RunGuardrails {
            rate_limit_rpm: 0,
            max_model_calls: 24,
            max_tool_calls: 60,
            max_run_seconds: 600,
            max_total_tokens: 200_000,
            history_max_messages: max_messages,
            history_max_chars: max_chars,
        }
    }

    struct StreamingProvider {
        response: ModelResponse,
        reasoning_chunks: Vec<String>,
    }

    #[async_trait::async_trait]
    impl ModelProvider for StreamingProvider {
        async fn complete(
            &self,
            _request: ModelRequest,
            _cancel: CancellationToken,
        ) -> Result<ModelResponse, ModelError> {
            Ok(self.response.clone())
        }

        async fn complete_streaming(
            &self,
            _request: ModelRequest,
            _cancel: CancellationToken,
            sink: &(dyn Fn(ModelStreamEvent) + Send + Sync),
        ) -> Result<ModelResponse, ModelError> {
            for chunk in &self.reasoning_chunks {
                sink(ModelStreamEvent::ReasoningDelta(chunk.clone()));
            }
            Ok(self.response.clone())
        }

        async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
            Ok(ModelCapabilities {
                streaming: true,
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn streams_reasoning_records_usage_and_writes_review() {
        let harness = Harness::new();
        let provider = Arc::new(StreamingProvider {
            response: ModelResponse::text("streamy", "final answer"),
            reasoning_chunks: vec!["think ".into(), "carefully".into()],
        });
        let mut agent = harness.agent(provider);
        let run = agent
            .run_task("reason", "Explain", CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(run, AgentRun::Completed { .. }));

        // Streamed reasoning is attached to the persisted assistant message.
        let messages = harness.storage.load_messages(agent.session_id).unwrap();
        let assistant = messages
            .iter()
            .find(|m| m.role == anuket_models::Role::Assistant)
            .unwrap();
        assert_eq!(assistant.reasoning.as_deref(), Some("think carefully"));

        let events = harness.storage.load_events(agent.session_id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.kind.type_name()).collect();
        assert!(names.contains(&"ModelReasoning"), "{names:?}");
        assert!(names.contains(&"UsageRecorded"), "{names:?}");
        assert!(names.contains(&"ReviewCompleted"), "{names:?}");

        let usage = harness.storage.load_usage_summary(agent.session_id).unwrap();
        assert_eq!(usage.requests, 1);
        assert_eq!(usage.estimated_requests, 1);
        assert!(usage.total_tokens > 0);

        let review = agent.last_review().expect("review recorded");
        assert!(review.passed);
        assert_eq!(review.model_calls, 1);
        assert!(review.total_tokens > 0);
        let stored = harness.storage.latest_run_review(review.task_id).unwrap().unwrap();
        assert_eq!(stored.summary, review.summary);
    }

    #[tokio::test]
    async fn guardrail_stops_when_model_call_budget_is_reached() {
        let harness = Harness::new();
        std::fs::write(harness.root.join("one.txt"), "one").unwrap();
        std::fs::write(harness.root.join("two.txt"), "two").unwrap();
        std::fs::write(harness.root.join("three.txt"), "three").unwrap();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("call_1", "read_file", json!({"path": "one.txt"})),
            tool_call_response("call_2", "read_file", json!({"path": "two.txt"})),
            tool_call_response("call_3", "read_file", json!({"path": "three.txt"})),
            ModelResponse::text("scripted", "never reached"),
        ]));
        let limits = RunGuardrails {
            max_model_calls: 2,
            ..guardrails(48, 120_000)
        };
        let mut agent = harness.agent(provider).with_guardrails(limits);
        let run = agent
            .run_task("budget", "Loop", CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Stopped { reason, .. } => {
                assert!(reason.contains("model call budget"), "{reason}");
            }
            other => panic!("expected stopped, got {other:?}"),
        }
        assert_eq!(agent.state, AgentState::Stopped);
        let events = harness.storage.load_events(agent.session_id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.kind.type_name()).collect();
        assert!(names.contains(&"GuardrailTriggered"));
        assert!(names.contains(&"AgentStopped"));
        assert!(names.contains(&"ReviewCompleted"));
        let review = agent.last_review().unwrap();
        assert!(!review.passed);
        assert_eq!(review.outcome, "stopped");
    }

    #[tokio::test]
    async fn repeated_identical_tool_calls_trigger_loop_guard() {
        let harness = Harness::new();
        let responses: Vec<ModelResponse> = (1..=6)
            .map(|index| {
                tool_call_response(
                    &format!("call_{index}"),
                    "list_files",
                    json!({"path": "."}),
                )
            })
            .collect();
        let provider = Arc::new(ScriptedProvider::new(responses));
        let mut agent = harness.agent(provider);
        let run = agent
            .run_task("loop", "Keep listing", CancellationToken::new())
            .await
            .unwrap();
        match run {
            AgentRun::Stopped { reason, .. } => {
                assert!(reason.contains("repeated identical tool call"), "{reason}");
            }
            other => panic!("expected stopped, got {other:?}"),
        }
        let events = harness.storage.load_events(agent.session_id).unwrap();
        let loop_level = events.iter().find_map(|event| match &event.kind {
            EventKind::GuardrailTriggered { kind, level, .. } if kind == "loop_detected" => {
                Some(level.clone())
            }
            _ => None,
        });
        assert_eq!(loop_level.as_deref(), Some("limit"));
        // The repeated call was stopped before executing a fourth time.
        let executions = harness.storage.load_tool_executions(agent.session_id).unwrap();
        assert_eq!(executions.len(), 3);
    }

    #[tokio::test]
    async fn history_is_compacted_within_limits() {
        let harness = Harness::new();
        std::fs::write(harness.root.join("a.txt"), "alpha").unwrap();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response("c1", "read_file", json!({"path": "a.txt"})),
            tool_call_response("c2", "read_file", json!({"path": "a.txt"})),
            tool_call_response("c3", "read_file", json!({"path": "a.txt"})),
            ModelResponse::text("scripted", "done"),
        ]));
        let mut agent = harness
            .agent(provider.clone())
            .with_guardrails(guardrails(4, 20_000));
        let run = agent
            .run_task("compact", "Read a.txt repeatedly", CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(run, AgentRun::Completed { .. }));

        let requests = provider.requests();
        assert_eq!(requests.len(), 4);
        let last = requests.last().unwrap();
        assert!(last.messages.len() <= 4, "kept {}", last.messages.len());
        let system = last.system.as_deref().unwrap_or_default();
        assert!(system.contains("Earlier conversation summary"), "{system}");
        assert!(system.contains("Read a.txt repeatedly"));

        let events = harness.storage.load_events(agent.session_id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.kind.type_name()).collect();
        assert!(names.contains(&"HistoryCompacted"), "{names:?}");
        let compactions = harness.storage.load_compactions(agent.session_id).unwrap();
        assert!(!compactions.is_empty());
        assert!(compactions.iter().any(|row| row.messages_before == 7));
    }

    #[tokio::test]
    async fn write_tool_records_per_tool_diff_and_combined_diff() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([
            tool_call_response(
                "w1",
                "write_file",
                json!({"path": "notes/hello.txt", "content": "hello diff world\n"}),
            ),
            ModelResponse::text("scripted", "wrote it"),
        ]));
        let mut agent = harness.agent(provider);
        let run = agent
            .run_task("write", "Write notes/hello.txt", CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(run, AgentRun::Completed { .. }));

        let executions = harness.storage.load_tool_executions(agent.session_id).unwrap();
        assert_eq!(executions.len(), 1);
        let execution = &executions[0];
        assert!(execution.ok);
        assert_eq!(execution.tool, "write_file");
        assert_eq!(execution.files, vec!["notes/hello.txt".to_string()]);
        let diff = execution.diff.as_deref().expect("per-tool diff stored");
        assert!(diff.contains("+hello diff world"), "{diff}");

        let combined = combined_diff(&harness.storage, agent.session_id).unwrap();
        assert!(combined.contains("+hello diff world"), "{combined}");

        let events = harness.storage.load_events(agent.session_id).unwrap();
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            EventKind::FileChanged { path, diff: Some(diff) }
                if path == "notes/hello.txt" && diff.contains("+hello diff world")
        )));
        let review = agent.last_review().unwrap();
        assert_eq!(review.files_changed, 1);
        assert_eq!(review.tools_ok, 1);
        assert!(review.passed);
    }

    #[tokio::test]
    async fn continue_with_reuses_session_task_and_history() {
        let harness = Harness::new();
        let provider = Arc::new(ScriptedProvider::new([
            ModelResponse::text("scripted", "first answer"),
            ModelResponse::text("scripted", "second answer"),
        ]));
        let mut agent = harness.agent(provider.clone());
        let first = agent
            .run_task("chat", "hello", CancellationToken::new())
            .await
            .unwrap();
        let (task_id, session_id) = match first {
            AgentRun::Completed {
                task_id,
                session_id,
                ..
            } => (task_id, session_id),
            other => panic!("unexpected run: {other:?}"),
        };
        let second = agent
            .continue_with("follow up", CancellationToken::new())
            .await
            .unwrap();
        match second {
            AgentRun::Completed {
                task_id: continued_task,
                session_id: continued_session,
                text,
            } => {
                assert_eq!(continued_task, task_id);
                assert_eq!(continued_session, session_id);
                assert_eq!(text, "second answer");
            }
            other => panic!("unexpected run: {other:?}"),
        }
        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .messages
            .iter()
            .any(|m| m.role == anuket_models::Role::User && m.content == "hello"));
        let messages = harness.storage.load_messages(session_id).unwrap();
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.role == anuket_models::Role::User)
                .count(),
            2
        );
        let reviews = harness.storage.load_run_reviews(task_id).unwrap();
        assert_eq!(reviews.len(), 2);
    }
}
