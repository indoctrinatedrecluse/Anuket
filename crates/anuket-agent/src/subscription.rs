//! Runner that maps the model crate's subscription CLI adapters (official
//! headless/ACP modes of Antigravity, Qoder, Copilot, Codex) onto Anuket's
//! durable task/session/event vocabulary.
//!
//! The external CLI owns the model loop, so guardrails here focus on what we
//! control: wall-clock budget, tool-call budget observed over ACP, bounded
//! capture, estimated usage accounting, and a deterministic end-of-run review.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use anuket_events::{Event, EventBus, EventKind};
use anuket_models::subscription::{
    SubscriptionConfig, SubscriptionError, SubscriptionEvent, SubscriptionKind,
    SubscriptionOutcome, SubscriptionToolCall, run_subscription,
};
use anuket_models::ChatMessage;
use anuket_storage::{RunReviewRow, Storage};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::review;
use crate::{AgentRun, MAX_REASONING_EVENT_CHARS};

/// Bounded capture for streamed subscription output.
const MAX_SUBSCRIPTION_TEXT_CHARS: usize = 400_000;
const MAX_SUBSCRIPTION_REASONING_CHARS: usize = 40_000;

pub struct SubscriptionRunRequest<'a> {
    pub config: &'a SubscriptionConfig,
    pub kind: SubscriptionKind,
    pub cwd: &'a Path,
    pub title: &'a str,
    pub prompt: &'a str,
    /// When false, ACP permission requests for write-capable tools are denied.
    pub allow_tool_writes: bool,
    pub project_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub events: &'a EventBus,
    pub storage: &'a Storage,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone)]
pub struct SubscriptionRunOutcome {
    pub run: AgentRun,
    pub review: Option<RunReviewRow>,
    /// Present when the CLI returned a final answer.
    pub outcome: Option<SubscriptionOutcome>,
}

fn emit_event(storage: &Storage, events: &EventBus, session_id: Uuid, kind: EventKind) {
    let event = Event::now(kind);
    if let Err(err) = storage.append_event(session_id, &event) {
        tracing::warn!(error = %err, "failed to persist subscription event");
    }
    events.publish(event);
}

fn tool_label(call: &SubscriptionToolCall) -> String {
    let title = call.title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    if let Some(kind) = call.kind.as_deref().filter(|k| !k.trim().is_empty()) {
        return kind.to_string();
    }
    "subscription_tool".to_string()
}

/// Run a subscription CLI for one prompt inside a durable task/session.
///
/// Always emits the same lifecycle events as the BYOK agent loop
/// (TaskCreated, AgentStarted, UserMessageAdded, tool/approval events,
/// reasoning/usage, ReviewCompleted, and a terminal event).
pub async fn run_subscription_task(
    request: SubscriptionRunRequest<'_>,
) -> anyhow::Result<SubscriptionRunOutcome> {
    let started = Instant::now();
    let task_id = request.task_id.unwrap_or_else(Uuid::new_v4);
    let session_id = request.session_id.unwrap_or_else(Uuid::new_v4);
    let agent_id = Uuid::new_v4();
    let guardrails = request.config.guardrails();
    let max_tool_calls = guardrails.max_tool_calls as usize;
    let max_total_tokens = guardrails.max_total_tokens;
    let max_run_seconds = guardrails.max_run_seconds;
    let model_name = request.kind.as_str().to_string();

    let fresh_task = request.task_id.is_none();
    if fresh_task {
        request
            .storage
            .create_task(task_id, request.project_id, request.title, "running")?;
    } else {
        let _ = request.storage.set_task_status(task_id, "running");
    }
    if request.session_id.is_none() || request.storage.load_session(session_id)?.is_none() {
        request
            .storage
            .create_session(session_id, Some(task_id), Some(agent_id), "running")?;
    } else {
        let _ = request.storage.set_session_status(session_id, "running");
    }

    let emit = |kind: EventKind| emit_event(request.storage, request.events, session_id, kind);
    emit(EventKind::TaskCreated {
        task_id,
        title: request.title.to_string(),
    });
    emit(EventKind::AgentStarted {
        agent_id,
        session_id,
    });
    let _ = request
        .storage
        .append_next_message(session_id, &ChatMessage::user(request.prompt));
    emit(EventKind::UserMessageAdded {
        session_id,
        text: request.prompt.to_string(),
    });

    // Guardrail state shared between the event callback and the outer runner.
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut reasoning_overflow = false;
    let mut tool_ids: HashMap<String, Uuid> = HashMap::new();
    // external call id -> (title, diffs, files)
    let mut tool_meta: HashMap<String, (String, Vec<String>, Vec<String>)> = HashMap::new();
    let mut completed: HashSet<String> = HashSet::new();
    let mut tool_call_count = 0usize;
    let mut tool_warned = false;
    let mut guardrail_notes: Vec<String> = Vec::new();
    let mut stop_reason: Option<String> = None;

    let run_cancel = request.cancel.child_token();
    let cancel_flag = run_cancel.clone();
    let storage = request.storage;
    let events = request.events;

    let mut on_event = |event: SubscriptionEvent| match event {
        SubscriptionEvent::TextDelta(delta) => {
            if text.chars().count() < MAX_SUBSCRIPTION_TEXT_CHARS {
                text.push_str(&delta);
            }
        }
        SubscriptionEvent::ReasoningDelta(delta) => {
            if reasoning.chars().count() < MAX_SUBSCRIPTION_REASONING_CHARS {
                reasoning.push_str(&delta);
            } else {
                reasoning_overflow = true;
            }
        }
        SubscriptionEvent::ToolCall(call) => {
            let internal = *tool_ids
                .entry(call.call_id.clone())
                .or_insert_with(Uuid::new_v4);
            let meta = tool_meta
                .entry(call.call_id.clone())
                .or_insert_with(|| (String::new(), Vec::new(), Vec::new()));
            if !call.title.trim().is_empty() {
                meta.0 = call.title.clone();
            }
            tool_call_count += 1;
            if tool_call_count > max_tool_calls {
                if stop_reason.is_none() {
                    let reason = format!(
                        "subscription run exceeded the tool-call budget ({max_tool_calls}); stopping"
                    );
                    guardrail_notes.push(format!("limit: tool_calls: {reason}"));
                    emit_event(
                        storage,
                        events,
                        session_id,
                        EventKind::GuardrailTriggered {
                            session_id,
                            level: "limit".into(),
                            kind: "tool_calls".into(),
                            message: reason.clone(),
                        },
                    );
                    stop_reason = Some(reason);
                    cancel_flag.cancel();
                }
                return;
            }
            if !tool_warned
                && max_tool_calls > 0
                && tool_call_count * 4 >= max_tool_calls * 3
                && tool_call_count < max_tool_calls
            {
                tool_warned = true;
                let message = format!(
                    "{tool_call_count} of {max_tool_calls} subscription tool calls used"
                );
                guardrail_notes.push(format!("warning: tool_calls: {message}"));
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::GuardrailTriggered {
                        session_id,
                        level: "warning".into(),
                        kind: "tool_calls".into(),
                        message,
                    },
                );
            }
            let label = tool_label(&call);
            let summary = if !call.title.trim().is_empty() {
                call.title.clone()
            } else if let Some(path) = call.path.as_deref().filter(|p| !p.trim().is_empty()) {
                format!("{label} {path}")
            } else {
                label.clone()
            };
            emit_event(
                storage,
                events,
                session_id,
                EventKind::ToolCallRequested {
                    call_id: internal,
                    tool: label,
                    summary,
                    arguments: Some(json!({"kind": call.kind, "path": call.path})),
                },
            );
            if let (Some(path), Some(diff)) = (
                call.path.as_deref().filter(|p| !p.trim().is_empty()),
                call.diff.as_deref().filter(|d| !d.trim().is_empty()),
            ) {
                let _ = storage.record_workspace_change(None, path, "modified", Some(diff));
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::FileChanged {
                        path: path.to_string(),
                        diff: Some(diff.to_string()),
                    },
                );
            }
        }
        SubscriptionEvent::ToolCallUpdate(call) => {
            let internal = *tool_ids
                .entry(call.call_id.clone())
                .or_insert_with(Uuid::new_v4);
            let meta = tool_meta
                .entry(call.call_id.clone())
                .or_insert_with(|| (String::new(), Vec::new(), Vec::new()));
            if !call.title.trim().is_empty() {
                meta.0 = call.title.clone();
            }
            if let Some(path) = call.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                if !meta.2.iter().any(|existing| existing == path) {
                    meta.2.push(path.to_string());
                }
            }
            if let Some(diff) = call.diff.as_deref().map(str::trim_end).filter(|d| !d.is_empty()) {
                if meta.1.last().map(String::as_str) != Some(diff) {
                    meta.1.push(diff.to_string());
                }
                if let Some(path) = call.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    let _ = storage.record_workspace_change(None, path, "modified", Some(diff));
                    emit_event(
                        storage,
                        events,
                        session_id,
                        EventKind::FileChanged {
                            path: path.to_string(),
                            diff: Some(diff.to_string()),
                        },
                    );
                }
            }
            let status = call.status.as_deref().unwrap_or("").to_ascii_lowercase();
            let failed_status = matches!(
                status.as_str(),
                "failed" | "error" | "cancelled" | "canceled"
            );
            let terminal = failed_status
                || matches!(status.as_str(), "completed")
                || (status.is_empty() && call.diff.is_some());
            if terminal && !completed.contains(&call.call_id) {
                completed.insert(call.call_id.clone());
                let ok = !failed_status;
                let combined = review::combine_diffs(meta.1.iter().cloned());
                let files = meta.2.clone();
                let title = if meta.0.trim().is_empty() {
                    "subscription_tool".to_string()
                } else {
                    meta.0.clone()
                };
                let output = format!(
                    "subscription tool `{title}` finished with status `{}`",
                    if status.is_empty() { "completed" } else { status.as_str() }
                );
                if let Err(err) = storage.record_tool_execution_with_diff(
                    internal,
                    session_id,
                    &title,
                    ok,
                    &output,
                    combined.as_deref(),
                    &files,
                ) {
                    tracing::warn!(error = %err, "failed to record subscription tool execution");
                }
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::ToolCallCompleted { call_id: internal, ok },
                );
            }
        }
        SubscriptionEvent::Permission {
            call_id,
            title,
            allowed,
        } => {
            let internal = *tool_ids
                .entry(call_id.clone())
                .or_insert_with(Uuid::new_v4);
            emit_event(
                storage,
                events,
                session_id,
                EventKind::ApprovalRequired {
                    call_id: internal,
                    reason: format!("subscription agent requested permission: {title}"),
                    tool: title.clone(),
                    arguments: None,
                },
            );
            if allowed {
                let _ = storage.record_approval(internal, "approved", None);
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::ApprovalGranted { call_id: internal },
                );
            } else {
                let _ = storage.record_approval(
                    internal,
                    "denied",
                    Some("subscription permission request rejected"),
                );
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::ApprovalDenied { call_id: internal },
                );
            }
        }
        SubscriptionEvent::Plan(steps) => {
            tracing::debug!(steps = steps.len(), "subscription agent plan update");
        }
        SubscriptionEvent::Notice(message) => {
            tracing::info!(%message, "subscription agent notice");
        }
    };

    // Enforce the wall-clock budget from the outside; the adapter honours the
    // token we hand it and its child is killed on drop.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(max_run_seconds);
    let warn_at = tokio::time::Instant::now()
        + Duration::from_millis((max_run_seconds.max(1) * 750).max(1));
    let mut warned_time = false;
    let mut timed_out = false;
    let mut user_cancelled = false;
    let mut fut = Box::pin(run_subscription(
        request.config,
        request.kind,
        request.cwd,
        request.prompt,
        request.allow_tool_writes,
        &run_cancel,
        &mut on_event,
    ));
    let result = loop {
        tokio::select! {
            result = fut.as_mut() => break result,
            _ = request.cancel.cancelled() => {
                user_cancelled = true;
                run_cancel.cancel();
                break Err(SubscriptionError::Cancelled);
            }
            _ = tokio::time::sleep_until(warn_at), if !warned_time => {
                warned_time = true;
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::GuardrailTriggered {
                        session_id,
                        level: "warning".into(),
                        kind: "run_seconds".into(),
                        message: format!(
                            "subscription run has used 75% of its {max_run_seconds}s time budget"
                        ),
                    },
                );
            }
            _ = tokio::time::sleep_until(deadline) => {
                timed_out = true;
                run_cancel.cancel();
                break Err(SubscriptionError::Cancelled);
            }
        }
    };
    drop(fut);
    drop(on_event);

    if timed_out && stop_reason.is_none() {
        let reason = format!(
            "subscription run exceeded the {max_run_seconds}s time budget; process terminated"
        );
        guardrail_notes.push(format!("limit: run_seconds: {reason}"));
        emit_event(
            storage,
            events,
            session_id,
            EventKind::GuardrailTriggered {
                session_id,
                level: "limit".into(),
                kind: "run_seconds".into(),
                message: reason.clone(),
            },
        );
        stop_reason = Some(reason);
    }

    let mut failed_error: Option<String> = None;
    let mut outcome_opt: Option<SubscriptionOutcome> = None;
    match result {
        Ok(outcome) => outcome_opt = Some(outcome),
        Err(SubscriptionError::Cancelled) => {}
        Err(err) => failed_error = Some(err.to_string()),
    }

    if failed_error.is_none() && stop_reason.is_none() {
        if let Some(outcome) = outcome_opt.take() {
            let final_reasoning = outcome
                .reasoning
                .clone()
                .filter(|r| !r.trim().is_empty())
                .or_else(|| {
                    if reasoning.trim().is_empty() {
                        None
                    } else {
                        Some(reasoning.clone())
                    }
                });
            if let Some(reasoning_text) = final_reasoning.as_deref() {
                let total = reasoning_text.chars().count();
                let truncated =
                    reasoning_overflow || total > MAX_REASONING_EVENT_CHARS;
                let shown: String = reasoning_text
                    .chars()
                    .take(MAX_REASONING_EVENT_CHARS)
                    .collect();
                emit(EventKind::ModelReasoning {
                    session_id,
                    model: model_name.clone(),
                    text: shown,
                    truncated,
                });
            }
            emit(EventKind::ModelResponded {
                session_id,
                model: model_name.clone(),
                text: outcome.text.clone(),
                tool_calls: completed.len(),
            });
            let assistant = ChatMessage::assistant(outcome.text.clone(), Vec::new())
                .with_reasoning(final_reasoning.clone());
            if let Err(err) = storage.append_next_message(session_id, &assistant) {
                tracing::warn!(error = %err, "failed to persist subscription assistant message");
            }
            let prompt_chars = request.prompt.chars().count();
            let output_chars = outcome.text.chars().count()
                + final_reasoning
                    .as_deref()
                    .map(|r| r.chars().count())
                    .unwrap_or(0);
            let input = crate::history::estimate_tokens(prompt_chars) as u64;
            let output = crate::history::estimate_tokens(output_chars) as u64;
            let total = input + output;
            let _ = storage.record_usage(
                session_id,
                &model_name,
                Some(input),
                Some(output),
                Some(total),
                true,
            );
            emit(EventKind::UsageRecorded {
                session_id,
                model: model_name.clone(),
                input_tokens: Some(input),
                output_tokens: Some(output),
                total_tokens: Some(total),
                estimated: true,
            });
            if total > max_total_tokens {
                let reason = format!(
                    "estimated token budget exceeded ({total} > {max_total_tokens}); stopping"
                );
                guardrail_notes.push(format!("limit: tokens: {reason}"));
                emit(EventKind::GuardrailTriggered {
                    session_id,
                    level: "limit".into(),
                    kind: "tokens".into(),
                    message: reason.clone(),
                });
                stop_reason = Some(reason);
            }
            outcome_opt = Some(outcome);
        }
    } else {
        outcome_opt = None;
    }

    // Close out any tool calls that were still open when the run ended so the
    // UI never leaves an in-progress spinner behind.
    for (external, internal) in &tool_ids {
        if completed.contains(external) {
            continue;
        }
        let meta = tool_meta.get(external);
        let combined = meta.and_then(|m| review::combine_diffs(m.1.iter().cloned()));
        let files = meta.map(|m| m.2.clone()).unwrap_or_default();
        let title = meta
            .map(|m| m.0.clone())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "subscription_tool".to_string());
        let _ = storage.record_tool_execution_with_diff(
            *internal,
            session_id,
            &title,
            true,
            "subscription tool call ended with the run",
            combined.as_deref(),
            &files,
        );
        emit_event(
            storage,
            events,
            session_id,
            EventKind::ToolCallCompleted {
                call_id: *internal,
                ok: true,
            },
        );
        completed.insert(external.clone());
    }

    let duration_ms = started.elapsed().as_millis() as u64;
    let finalize = |outcome: &str| -> Option<RunReviewRow> {
        match review::build_run_review(
            storage,
            session_id,
            task_id,
            outcome,
            duration_ms,
            &guardrail_notes,
        ) {
            Ok(row) => {
                if let Err(err) = storage.record_run_review(&row) {
                    tracing::warn!(error = %err, "failed to persist run review");
                }
                emit_event(
                    storage,
                    events,
                    session_id,
                    EventKind::ReviewCompleted {
                        task_id,
                        passed: row.passed,
                        summary: row.summary.clone(),
                    },
                );
                Some(row)
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to build run review");
                None
            }
        }
    };

    let (run, review_row) = if let Some(error) = failed_error {
        let row = finalize("failed");
        let _ = storage.set_task_status(task_id, "failed");
        let _ = storage.set_session_status(session_id, "failed");
        emit(EventKind::AgentFailed {
            session_id,
            error: error.clone(),
        });
        (
            AgentRun::Failed {
                session_id,
                error,
            },
            row,
        )
    } else if let Some(reason) = stop_reason {
        let row = finalize("stopped");
        let _ = storage.set_task_status(task_id, "stopped");
        let _ = storage.set_session_status(session_id, "stopped");
        emit(EventKind::AgentStopped {
            session_id,
            reason: reason.clone(),
        });
        (
            AgentRun::Stopped {
                task_id: Some(task_id),
                session_id,
                reason,
            },
            row,
        )
    } else if let Some(outcome) = &outcome_opt {
        let row = finalize("completed");
        let _ = storage.set_task_status(task_id, "completed");
        let _ = storage.set_session_status(session_id, "completed");
        emit(EventKind::AgentTaskCompleted { task_id });
        (
            AgentRun::Completed {
                task_id,
                session_id,
                text: outcome.text.clone(),
            },
            row,
        )
    } else {
        let _ = user_cancelled;
        let row = finalize("cancelled");
        let _ = storage.set_task_status(task_id, "cancelled");
        let _ = storage.set_session_status(session_id, "cancelled");
        emit(EventKind::AgentCancelled { session_id });
        (
            AgentRun::Cancelled {
                session_id,
            },
            row,
        )
    };

    Ok(SubscriptionRunOutcome {
        run,
        review: review_row,
        outcome: outcome_opt,
    })
}
