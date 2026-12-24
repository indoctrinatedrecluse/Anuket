//! Bridge between the Phase 1 agentic core and the anuket-ui view model.
//!
//! Builds a `UiModel` from persisted tasks/sessions/events/tool executions,
//! the workspace scanner and on-disk files so the GPUI shell renders real
//! project/session data without synthetic placeholder content.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anuket_core::{AppCore, SessionView};
use anuket_events::{Event, EventKind};
use anuket_git::GitService;
use anuket_ide::{
    ActionKind, ContextHandoff, Diagnostic, ExtensionManager, NotificationCategory,
    NotificationCenter, NotificationDraft, NotificationLevel, SdkSnapshot,
    diagnostics::check_document,
    sdk::detect as detect_sdk,
};
use anuket_models::{
    CapabilityManifest, ChatMessage, IdeBridgeMode, ProviderKind, RISK_NOTICE_VERSION,
    SubscriptionKind, SubscriptionMode, ToolSchemaFormat, WireProtocol,
};
use anuket_storage::{
    CompactionRow, PendingApprovalRow, RunReviewRow, SessionRow, Storage, TaskRow, ToolExecutionRow,
    UsageSummary, WorkspaceChangeRow,
};
use anuket_tools::{ToolCall, preview_tool_call};
use anuket_ui::{
    ActivityItem, AgentSummary, CapabilityBadges, ChangedFile, CheckpointView, ChecklistItem,
    GuardrailNotice, MessageView, OpenDocument, PendingApprovalView, ProviderOption,
    ReasoningTurn, ReviewFile, RunReviewView, SubscriptionOption, TaskSummary, TimelineEntry,
    ToolRun, Tone, UiModel, UsageView, activity_from_event, intelligence::scan_project, minimized,
};
use uuid::Uuid;

/// Session-level artifacts attached to each task summary.
#[derive(Default)]
struct TaskExtras {
    usage: UsageSummary,
    compactions: Vec<CompactionRow>,
    run_review: Option<RunReviewRow>,
    combined_diff: String,
}

/// Build the full shell model for the currently open project + session.
pub fn build_ui_model(
    core: &AppCore,
    view: &SessionView,
    provider_label: &str,
    model_label: &str,
    prompt_hint: &str,
    recovered: bool,
) -> UiModel {
    let mut model = UiModel::default();

    let (root, project_name) = match core.project.as_ref() {
        Some(project) => (project.root.clone(), project.name.clone()),
        None => (
            std::env::current_dir().unwrap_or_default(),
            "workspace".to_string(),
        ),
    };
    model.project_name = project_name;
    model.project_root = anuket_core::verification::plain_path(&root)
        .display()
        .to_string();
    model.provider = provider_label.to_string();
    model.model = model_label.to_string();
    model.branch = read_git_branch(&root);
    model.recovered = recovered;

    // Project scan -> intelligence surface + explorer.
    let scan = scan_project(&root);
    model.explorer = scan.explorer.clone();
    let initial_file = scan
        .selected_file
        .clone()
        .or_else(|| {
            model
                .explorer
                .iter()
                .find(|entry| !entry.is_dir && is_previewable(&entry.relative))
                .map(|entry| entry.relative.clone())
        })
        .unwrap_or_default();
    if !initial_file.is_empty() {
        model.open_document = read_document(&root, &initial_file);
    }
    model.scan = scan;

    model.activity_feed = view.events.clone();
    model.activity_items = view.events.iter().map(activity_from_event).collect();
    model.pending_approval = view
        .pending_approval
        .as_ref()
        .map(|pending| build_pending_approval(core, pending));

    // ---- persisted tasks + per-task sessions ----
    let sessions = core.storage.list_sessions().unwrap_or_default();
    let mut latest_by_task: HashMap<Uuid, SessionRow> = HashMap::new();
    for session in &sessions {
        let Some(task_id) = session.task_id else {
            continue;
        };
        let replace = latest_by_task
            .get(&task_id)
            .map(|existing| session.created_at_ms >= existing.created_at_ms)
            .unwrap_or(true);
        if replace {
            latest_by_task.insert(task_id, session.clone());
        }
    }

    let project_id = core.project.as_ref().map(|project| project.id);
    let mut task_rows: Vec<TaskRow> = core
        .storage
        .list_tasks()
        .unwrap_or_default()
        .into_iter()
        .filter(|task| match project_id {
            Some(pid) => task.project_id == pid || task.project_id.is_nil(),
            None => true,
        })
        .collect();
    // The session being displayed always appears, even if it predates the
    // current project id reuse or the task row was never persisted.
    if let Some(task) = &view.task {
        if !task_rows.iter().any(|row| row.id == task.id) {
            task_rows.push(task.clone());
        }
    }
    task_rows.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.title.cmp(&b.title))
    });

    let current_session_id = view.session.as_ref().map(|session| session.id);
    let current_task_id = view
        .task
        .as_ref()
        .map(|task| task.id)
        .or_else(|| view.session.as_ref().and_then(|session| session.task_id));
    let current_executions = current_session_id
        .map(|session_id| {
            core.storage
                .load_tool_executions(session_id)
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let current_extras = TaskExtras {
        usage: view.usage.clone(),
        compactions: view.compactions.clone(),
        run_review: view.run_review.clone(),
        combined_diff: view.combined_diff.clone(),
    };

    let mut tasks: Vec<TaskSummary> = Vec::new();
    for task in task_rows {
        let is_current = Some(task.id) == current_task_id;
        let session = if is_current {
            view.session
                .clone()
                .or_else(|| latest_by_task.get(&task.id).cloned())
        } else {
            latest_by_task.get(&task.id).cloned()
        };
        let (events, messages, executions, changes, extras) = if is_current {
            (
                view.events.clone(),
                view.messages.clone(),
                current_executions.clone(),
                view.workspace_changes.clone(),
                TaskExtras {
                    usage: current_extras.usage.clone(),
                    compactions: current_extras.compactions.clone(),
                    run_review: current_extras.run_review.clone(),
                    combined_diff: current_extras.combined_diff.clone(),
                },
            )
        } else if let Some(session) = &session {
            let extras = TaskExtras {
                usage: core
                    .storage
                    .load_usage_summary(session.id)
                    .unwrap_or_default(),
                compactions: core
                    .storage
                    .load_compactions(session.id)
                    .unwrap_or_default(),
                run_review: core.storage.latest_run_review(task.id).unwrap_or(None),
                combined_diff: anuket_agent::combined_diff(&core.storage, session.id)
                    .unwrap_or_default(),
            };
            (
                core.storage.load_events(session.id).unwrap_or_default(),
                core.storage.load_messages(session.id).unwrap_or_default(),
                core.storage
                    .load_tool_executions(session.id)
                    .unwrap_or_default(),
                Vec::new(),
                extras,
            )
        } else {
            (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                TaskExtras::default(),
            )
        };
        let hint = if is_current { prompt_hint } else { "" };
        tasks.push(build_task_summary(
            task.title,
            &task.status,
            is_current,
            session,
            events,
            messages,
            executions,
            changes,
            hint,
            extras,
        ));
    }

    if !tasks.iter().any(|task| task.current) {
        let title = view
            .task
            .as_ref()
            .map(|task| task.title.clone())
            .unwrap_or_else(|| "Workspace session".to_string());
        // A shell opened without any session yet is idle, not running.
        let task_status = view
            .task
            .as_ref()
            .map(|task| task.status.clone())
            .or_else(|| view.session.as_ref().map(|session| session.status.clone()))
            .unwrap_or_else(|| "idle".to_string());
        tasks.insert(
            0,
            build_task_summary(
                title,
                &task_status,
                true,
                view.session.clone(),
                view.events.clone(),
                view.messages.clone(),
                current_executions.clone(),
                view.workspace_changes.clone(),
                prompt_hint,
                TaskExtras {
                    usage: current_extras.usage.clone(),
                    compactions: current_extras.compactions.clone(),
                    run_review: current_extras.run_review.clone(),
                    combined_diff: current_extras.combined_diff.clone(),
                },
            ),
        );
    }
    // Current task first, otherwise keep the newest-first persisted order.
    tasks.sort_by(|a, b| b.current.cmp(&a.current));

    let current = tasks
        .iter()
        .find(|task| task.current)
        .cloned()
        .unwrap_or_default();
    model.session_status = current.session_status.clone();
    model.session_label = current.session_label.clone();
    model.user_prompt = current.prompt.clone();
    model.assistant_summary = current.assistant_summary.clone();
    model.checklist = current.checklist.clone();
    model.review_files = current.review_files.clone();
    model.changed_files = current.changed_files.clone();
    model.tool_runs = current.tool_runs.clone();
    model.duration = current.duration.clone();
    model.activity_items = current.activity_items.clone();
    model.reasoning_turns = current.reasoning_turns.clone();
    model.guardrails = current.guardrails.clone();
    model.guardrail_banner = current
        .guardrails
        .last()
        .map(|notice| format!("{}: {}", notice.kind, notice.message));
    model.usage = current.usage.clone();
    model.compactions = current.compactions.clone();
    model.run_review = current.run_review.clone();
    model.combined_diff = current.combined_diff.clone();
    model.transcript = current.transcript.clone();
    model.timeline = current.timeline.clone();
    model.checkpoints = build_checkpoints(&root);
    model.byok_providers = provider_options(provider_label);
    model.subscriptions = subscription_options(&core.storage, provider_label);
    model.tasks = tasks;

    model.agents = build_agents(&model);
    wire_ide_state(&root, &mut model, view, provider_label, model_label);

    model
}

/// Project the pending approval into the shell view, simulating the tool call
/// against the live workspace so the user sees the exact diff before approving.
fn build_pending_approval(core: &AppCore, pending: &PendingApprovalRow) -> PendingApprovalView {
    let mut view = PendingApprovalView {
        tool: pending.tool.clone(),
        reason: pending.reason.clone(),
        call_preview: truncate(&pending.arguments, 140),
        call_id: pending.call_id.to_string(),
        arguments: String::new(),
        target_files: Vec::new(),
        proposed_diff: String::new(),
        additions: 0,
        deletions: 0,
        preview_note: None,
    };
    let call = match serde_json::from_str::<ToolCall>(&pending.arguments) {
        Ok(call) => call,
        Err(error) => {
            view.arguments = pending.arguments.clone();
            view.preview_note = Some(format!("could not parse pending tool arguments: {error}"));
            return view;
        }
    };
    view.arguments =
        serde_json::to_string_pretty(&call.to_arguments()).unwrap_or_else(|_| pending.arguments.clone());
    view.target_files = call_target_files(&call);
    let Some(tools) = core.tools.as_ref() else {
        view.preview_note = Some("workspace tools are unavailable".to_string());
        return view;
    };
    match preview_tool_call(&tools.workspace, &tools.editor, &call) {
        Ok(Some(proposal)) => {
            view.target_files = vec![proposal.path.clone()];
            view.proposed_diff = proposal.diff;
            view.additions = proposal.additions;
            view.deletions = proposal.deletions;
            view.preview_note = proposal.note;
        }
        Ok(None) => {
            view.preview_note = Some(non_write_note(&call));
        }
        Err(error) => {
            view.preview_note = Some(format!("preview unavailable: {error}"));
        }
    }
    view
}

/// Files or command targets a pending call points at (used when no diff can
/// be simulated).
fn call_target_files(call: &ToolCall) -> Vec<String> {
    match call {
        ToolCall::WriteFile { path, .. } | ToolCall::EditFile { path, .. } => vec![path.clone()],
        ToolCall::RunCommand { program, args } => {
            if args.is_empty() {
                vec![program.clone()]
            } else {
                vec![format!("{program} {}", args.join(" "))]
            }
        }
        _ => Vec::new(),
    }
}

fn non_write_note(call: &ToolCall) -> String {
    match call {
        ToolCall::RunCommand { program, args } => {
            if args.is_empty() {
                format!("will run `{program}` in the workspace root")
            } else {
                format!("will run `{program} {}` in the workspace root", args.join(" "))
            }
        }
        other => format!("{} does not modify files — no diff to preview", other.name()),
    }
}

/// Captured checkpoints for the open project, newest first.
fn build_checkpoints(root: &Path) -> Vec<CheckpointView> {
    anuket_tools::CheckpointStore::new(root)
        .list()
        .into_iter()
        .map(|meta| CheckpointView {
            id: meta.id,
            label: meta.label,
            kind: meta.kind,
            created_at: clock(meta.created_at_ms),
            time_ms: meta.created_at_ms,
            files: meta.files.len(),
            truncated: meta.truncated,
        })
        .collect()
}

/// Flatten a model-layer capability manifest into render-ready UI badges.
fn capability_badges(manifest: &CapabilityManifest) -> CapabilityBadges {
    CapabilityBadges {
        family: manifest.family.clone(),
        streaming: manifest.streaming,
        tool_calling: manifest.tool_calling,
        cancellation: manifest.cancellation,
        context_window: manifest.context_window,
        permission_requests: manifest.permission_requests,
        session_resume: manifest.session_resume,
        parallel_execution: manifest.parallel_execution,
        ide_bridge: match manifest.ide_bridge {
            IdeBridgeMode::NativePush => "push",
            IdeBridgeMode::ToolPull => "pull",
            IdeBridgeMode::ContextInjection => "context",
            IdeBridgeMode::None => "none",
        }
        .to_string(),
        tool_schema_format: match manifest.tool_schema_format {
            ToolSchemaFormat::JsonSchema => "json-schema",
            ToolSchemaFormat::JsonRpcMcp => "mcp",
            ToolSchemaFormat::PromptXml => "prompt-xml",
            ToolSchemaFormat::None => "none",
        }
        .to_string(),
    }
}

fn provider_options(active_provider: &str) -> Vec<ProviderOption> {
    ProviderKind::ALL
        .iter()
        .map(|kind| {
            let preset = kind.preset();
            ProviderOption {
                id: kind.as_str().to_string(),
                label: preset.label.to_string(),
                protocol: wire_label(preset.protocol).to_string(),
                endpoint: preset
                    .base_url
                    .unwrap_or("(required via --base-url)")
                    .to_string(),
                default_model: preset
                    .default_model
                    .unwrap_or("(required via --model)")
                    .to_string(),
                local: preset.local,
                requires_key: preset.requires_api_key,
                tool_calling: preset.tool_calling,
                capabilities: capability_badges(&CapabilityManifest::for_provider(preset)),
                active: active_provider == kind.as_str(),
            }
        })
        .collect()
}

fn wire_label(protocol: WireProtocol) -> &'static str {
    match protocol {
        WireProtocol::Echo => "echo",
        WireProtocol::Demo => "demo",
        WireProtocol::OpenAi => "openai",
        WireProtocol::Ollama => "ollama",
        WireProtocol::Anthropic => "anthropic",
        WireProtocol::Gemini => "gemini",
    }
}

fn subscription_options(storage: &Storage, active_provider: &str) -> Vec<SubscriptionOption> {
    SubscriptionKind::ALL
        .iter()
        .map(|kind| {
            let preset = kind.preset();
            let ack = storage
                .load_subscription_ack(kind.ack_key())
                .ok()
                .flatten();
            let accepted = ack
                .map(|version| version >= RISK_NOTICE_VERSION)
                .unwrap_or(false);
            let ack_status = match ack {
                Some(version) if accepted => format!("accepted (v{version})"),
                Some(version) => format!("stale (v{version} -> v{RISK_NOTICE_VERSION})"),
                None => "not accepted".to_string(),
            };
            // Same default-mode rule the CLI applies: ACP when the preset
            // supports it, otherwise headless print mode.
            let mode = if preset.supports_acp {
                SubscriptionMode::Acp
            } else {
                SubscriptionMode::Headless
            };
            SubscriptionOption {
                id: kind.as_str().to_string(),
                label: preset.label.to_string(),
                risk_level: preset.risk.as_str().to_string(),
                risk_label: preset.risk.label().to_string(),
                risk_notice: preset.risk_notice.to_string(),
                install_hint: preset.install_hint.to_string(),
                auth_hint: preset.auth_hint.to_string(),
                commands: preset.commands.join(", "),
                mode: mode.as_str().to_string(),
                capabilities: capability_badges(&CapabilityManifest::for_subscription(preset, mode)),
                ack_status,
                ack_accepted: accepted,
                active: active_provider == format!("subscription:{}", kind.as_str()),
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_task_summary(
    title: String,
    task_status: &str,
    current: bool,
    session: Option<SessionRow>,
    events: Vec<Event>,
    messages: Vec<ChatMessage>,
    executions: Vec<ToolExecutionRow>,
    workspace_changes: Vec<WorkspaceChangeRow>,
    prompt_hint: &str,
    extras: TaskExtras,
) -> TaskSummary {
    let effective_status = session
        .as_ref()
        .map(|session| session.status.clone())
        .filter(|status| !status.trim().is_empty())
        .unwrap_or_else(|| task_status.to_string());
    let session_status = if effective_status.trim().is_empty() {
        "idle".to_string()
    } else {
        effective_status
    };
    let session_label = session
        .as_ref()
        .map(|session| short_session_label(session.id))
        .unwrap_or_else(|| "no session".to_string());

    let tool_runs = build_tool_runs(&events, &executions);
    let mut review_files = review_files_from_events(&events);
    if review_files.is_empty() && !workspace_changes.is_empty() {
        review_files = review_files_from_changes(&workspace_changes);
    }
    let changed_files: Vec<ChangedFile> = review_files
        .iter()
        .map(|file| ChangedFile {
            path: file.path.clone(),
            additions: file.additions,
            deletions: file.deletions,
        })
        .collect();

    let prompt = messages
        .iter()
        .find(|message| role_is(&message.role, "User"))
        .map(|message| message.content.clone())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| prompt_hint.to_string());
    let assistant_summary = messages
        .iter()
        .rev()
        .find(|message| role_is(&message.role, "Assistant") && !message.content.trim().is_empty())
        .map(|message| message.content.clone())
        .unwrap_or_default();

    let activity_items: Vec<ActivityItem> = events.iter().map(activity_from_event).collect();
    let checklist = build_checklist(
        &tool_runs,
        &session_status,
        &changed_files,
        &assistant_summary,
        session.is_some(),
    );
    let duration = format_duration(&events);
    let state = state_for(&session_status).to_string();
    let reasoning_turns = build_reasoning_turns(&messages, &events);
    let guardrails = build_guardrails(&events);
    let usage = UsageView {
        requests: extras.usage.requests,
        input_tokens: extras.usage.input_tokens,
        output_tokens: extras.usage.output_tokens,
        total_tokens: extras.usage.total_tokens,
        estimated_requests: extras.usage.estimated_requests,
    };
    let compactions = build_compactions(&extras.compactions, &events);
    let run_review = extras.run_review.as_ref().map(run_review_view);
    let transcript = build_transcript(&messages);
    let timeline = build_timeline(&events, &tool_runs);

    TaskSummary {
        title,
        state,
        detail: session_status.clone(),
        current,
        session_label,
        session_status,
        prompt,
        assistant_summary,
        checklist,
        review_files,
        changed_files,
        activity_items,
        tool_runs,
        duration,
        reasoning_turns,
        guardrails,
        usage,
        compactions,
        run_review,
        combined_diff: extras.combined_diff,
        transcript,
        timeline,
    }
}

fn run_review_view(row: &RunReviewRow) -> RunReviewView {
    RunReviewView {
        passed: row.passed,
        outcome: row.outcome.clone(),
        summary: row.summary.clone(),
        files_changed: row.files_changed,
        tools_ok: row.tools_ok,
        tools_failed: row.tools_failed,
        approvals_denied: row.approvals_denied,
        model_calls: row.model_calls,
        total_tokens: row.total_tokens,
        duration_ms: row.duration_ms,
        guardrails: row.guardrails.clone(),
    }
}

fn build_reasoning_turns(messages: &[ChatMessage], events: &[Event]) -> Vec<ReasoningTurn> {
    let event_models: Vec<String> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ModelReasoning { model, .. } => Some(model.clone()),
            _ => None,
        })
        .collect();
    let mut turns: Vec<ReasoningTurn> = Vec::new();
    for message in messages {
        let Some(text) = message
            .reasoning
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        else {
            continue;
        };
        let chars = text.chars().count();
        let model = event_models
            .get(turns.len())
            .cloned()
            .unwrap_or_else(|| "model".to_string());
        turns.push(ReasoningTurn {
            model,
            preview: minimized(text, 140),
            chars,
            truncated: chars > 140,
        });
    }
    if turns.is_empty() {
        for event in events {
            if let EventKind::ModelReasoning {
                model,
                text,
                truncated,
                ..
            } = &event.kind
            {
                if text.trim().is_empty() {
                    continue;
                }
                turns.push(ReasoningTurn {
                    model: model.clone(),
                    preview: minimized(text, 140),
                    chars: text.chars().count(),
                    truncated: *truncated,
                });
            }
        }
    }
    turns
}

fn build_guardrails(events: &[Event]) -> Vec<GuardrailNotice> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::GuardrailTriggered {
                level,
                kind,
                message,
                ..
            } => Some(GuardrailNotice {
                level: level.clone(),
                kind: kind.clone(),
                message: message.clone(),
                time: clock(event.ts_ms),
            }),
            EventKind::AgentStopped { reason, .. } => Some(GuardrailNotice {
                level: "limit".to_string(),
                kind: "stopped".to_string(),
                message: reason.clone(),
                time: clock(event.ts_ms),
            }),
            _ => None,
        })
        .collect()
}

fn build_compactions(rows: &[CompactionRow], events: &[Event]) -> Vec<String> {
    if !rows.is_empty() {
        return rows
            .iter()
            .map(|row| {
                format!(
                    "{} -> {} messages (summary {} chars)",
                    row.messages_before,
                    row.messages_after,
                    row.summary.chars().count()
                )
            })
            .collect();
    }
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::HistoryCompacted {
                messages_before,
                messages_after,
                summary_chars,
                ..
            } => Some(format!(
                "{messages_before} -> {messages_after} messages (summary {summary_chars} chars)"
            )),
            _ => None,
        })
        .collect()
}

fn build_transcript(messages: &[ChatMessage]) -> Vec<MessageView> {
    let skip = messages.len().saturating_sub(80);
    messages
        .iter()
        .skip(skip)
        .filter(|message| !message.content.trim().is_empty())
        .map(|message| MessageView {
            role: format!("{:?}", message.role).to_lowercase(),
            text: truncate(&message.content, 600),
        })
        .collect()
}

fn clock(ts_ms: i64) -> String {
    let total_secs = ts_ms.div_euclid(1000);
    let secs = total_secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

fn timeline_entry(
    event: &Event,
    title: String,
    detail: String,
    tone: Tone,
    call_id: Option<String>,
) -> TimelineEntry {
    TimelineEntry {
        time: clock(event.ts_ms),
        ts_ms: event.ts_ms,
        kind: event.kind.type_name().to_string(),
        title,
        detail,
        tone,
        call_id,
        duration_ms: None,
    }
}

/// `+A -D` badge for a tool call that produced a diff.
fn run_diff_badge(tool_runs: &[ToolRun], call_id: &Uuid) -> Option<String> {
    let id = call_id.to_string();
    let run = tool_runs.iter().find(|run| run.call_id == id)?;
    let diff = run.diff.as_deref()?;
    if diff.trim().is_empty() {
        return None;
    }
    let (additions, deletions) = diff_stats(diff);
    Some(format!("+{additions} -{deletions}"))
}

/// Chronological execution trace built from persisted events. Tool requests are
/// paired with their completions to attach outcome and duration; low-signal
/// bookkeeping events (usage, diagnostics, builds) are omitted.
fn build_timeline(events: &[Event], tool_runs: &[ToolRun]) -> Vec<TimelineEntry> {
    let mut entries: Vec<TimelineEntry> = Vec::new();
    // call_id -> (index in `entries`, request timestamp)
    let mut tool_entries: HashMap<Uuid, (usize, i64)> = HashMap::new();
    for event in events {
        match &event.kind {
            EventKind::TaskCreated { title, .. } => entries.push(timeline_entry(
                event,
                "Task created".to_string(),
                title.clone(),
                Tone::Info,
                None,
            )),
            EventKind::AgentStarted { .. } => entries.push(timeline_entry(
                event,
                "Agent started".to_string(),
                "run started".to_string(),
                Tone::Accent,
                None,
            )),
            EventKind::UserMessageAdded { text, .. } => entries.push(timeline_entry(
                event,
                "Prompt sent".to_string(),
                minimized(text, 140),
                Tone::Info,
                None,
            )),
            EventKind::ModelResponded {
                model,
                text,
                tool_calls,
                ..
            } => {
                let detail = if *tool_calls > 0 {
                    format!("{model} · requested {tool_calls} tool call(s)")
                } else if text.trim().is_empty() {
                    model.clone()
                } else {
                    format!("{model} · {}", minimized(text, 140))
                };
                entries.push(timeline_entry(
                    event,
                    "Model responded".to_string(),
                    detail,
                    Tone::Success,
                    None,
                ));
            }
            EventKind::ModelReasoning { model, text, .. } => entries.push(timeline_entry(
                event,
                "Reasoning".to_string(),
                format!("{model} · {} chars", text.chars().count()),
                Tone::Neutral,
                None,
            )),
            EventKind::ToolCallRequested {
                call_id,
                tool,
                summary,
                ..
            } => {
                tool_entries.insert(*call_id, (entries.len(), event.ts_ms));
                entries.push(timeline_entry(
                    event,
                    format!("Tool · {tool}"),
                    summary.clone(),
                    Tone::Accent,
                    Some(call_id.to_string()),
                ));
            }
            EventKind::ApprovalRequired {
                tool,
                reason,
                call_id,
                ..
            } => entries.push(timeline_entry(
                event,
                format!("Approval required · {tool}"),
                reason.clone(),
                Tone::Warning,
                Some(call_id.to_string()),
            )),
            EventKind::ApprovalGranted { call_id } => {
                let id = call_id.to_string();
                if let Some(entry) = entries
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.call_id.as_deref() == Some(id.as_str()))
                {
                    entry.detail = format!("approved · {}", entry.detail);
                }
                entries.push(timeline_entry(
                    event,
                    "Approval granted".to_string(),
                    String::new(),
                    Tone::Success,
                    Some(id),
                ));
            }
            EventKind::ApprovalDenied { call_id } => entries.push(timeline_entry(
                event,
                "Approval denied".to_string(),
                String::new(),
                Tone::Danger,
                Some(call_id.to_string()),
            )),
            EventKind::ToolCallCompleted { call_id, ok } => {
                if let Some(&(index, requested_at)) = tool_entries.get(call_id) {
                    if let Some(entry) = entries.get_mut(index) {
                        entry.tone = if *ok { Tone::Success } else { Tone::Danger };
                        entry.duration_ms = Some((event.ts_ms - requested_at).max(0));
                        if *ok {
                            if let Some(badge) = run_diff_badge(tool_runs, call_id) {
                                if !entry.detail.is_empty() {
                                    entry.detail.push_str(" · ");
                                }
                                entry.detail.push_str(&badge);
                            }
                        } else if !entry.detail.starts_with("failed") {
                            entry.detail = if entry.detail.is_empty() {
                                "failed".to_string()
                            } else {
                                format!("failed · {}", entry.detail)
                            };
                        }
                    }
                } else {
                    entries.push(timeline_entry(
                        event,
                        "Tool completed".to_string(),
                        if *ok { "ok" } else { "failed" }.to_string(),
                        if *ok { Tone::Success } else { Tone::Danger },
                        Some(call_id.to_string()),
                    ));
                }
            }
            EventKind::FileChanged { path, diff } => {
                let detail = match diff {
                    Some(diff) if !diff.trim().is_empty() => {
                        let (additions, deletions) = diff_stats(diff);
                        format!("+{additions} -{deletions} · {} diff lines", diff.lines().count())
                    }
                    _ => "no diff captured".to_string(),
                };
                entries.push(timeline_entry(
                    event,
                    format!("File changed · {path}"),
                    detail,
                    Tone::Warning,
                    None,
                ));
            }
            EventKind::HistoryCompacted {
                messages_before,
                messages_after,
                summary_chars,
                ..
            } => entries.push(timeline_entry(
                event,
                "History compacted".to_string(),
                format!("{messages_before} -> {messages_after} messages (summary {summary_chars} chars)"),
                Tone::Info,
                None,
            )),
            EventKind::GuardrailTriggered {
                level,
                kind,
                message,
                ..
            } => {
                let tone = if level.eq_ignore_ascii_case("limit") {
                    Tone::Danger
                } else {
                    Tone::Warning
                };
                entries.push(timeline_entry(
                    event,
                    format!("Guardrail {level} · {kind}"),
                    message.clone(),
                    tone,
                    None,
                ));
            }
            EventKind::AgentStopped { reason, .. } => entries.push(timeline_entry(
                event,
                "Agent stopped by guardrail".to_string(),
                reason.clone(),
                Tone::Danger,
                None,
            )),
            EventKind::AgentCancelled { .. } => entries.push(timeline_entry(
                event,
                "Run cancelled".to_string(),
                "cancelled by user".to_string(),
                Tone::Warning,
                None,
            )),
            EventKind::ReviewCompleted {
                passed, summary, ..
            } => entries.push(timeline_entry(
                event,
                if *passed {
                    "Review passed".to_string()
                } else {
                    "Changes requested".to_string()
                },
                if summary.trim().is_empty() {
                    String::new()
                } else {
                    minimized(summary, 140)
                },
                if *passed { Tone::Success } else { Tone::Warning },
                None,
            )),
            EventKind::TaskIntegrated { .. } => entries.push(timeline_entry(
                event,
                "Task integrated".to_string(),
                String::new(),
                Tone::Success,
                None,
            )),
            EventKind::AgentTaskCompleted { .. } => entries.push(timeline_entry(
                event,
                "Task completed".to_string(),
                String::new(),
                Tone::Success,
                None,
            )),
            EventKind::AgentFailed { error, .. } => entries.push(timeline_entry(
                event,
                "Agent failed".to_string(),
                error.clone(),
                Tone::Danger,
                None,
            )),
            EventKind::CheckpointCreated {
                label,
                kind,
                files,
                ..
            } => entries.push(timeline_entry(
                event,
                format!("Checkpoint saved · {kind}"),
                format!("{label} · {files} file(s)"),
                Tone::Info,
                None,
            )),
            EventKind::CheckpointRestored {
                label,
                restored,
                removed,
                ..
            } => entries.push(timeline_entry(
                event,
                "Checkpoint restored".to_string(),
                format!("{label} · {restored} restored, {removed} removed"),
                Tone::Warning,
                None,
            )),
            EventKind::ProjectOpened { .. }
            | EventKind::WorkspaceCreated { .. }
            | EventKind::UsageRecorded { .. }
            | EventKind::DiagnosticsUpdated { .. }
            | EventKind::BuildCompleted { .. } => {}
        }
    }
    entries
}

fn build_agents(model: &UiModel) -> Vec<AgentSummary> {
    let status = model.session_status.as_str();
    let progress = agent_progress(status, &model.tool_runs);
    let alpha_status = match status {
        "completed" | "Completed" => "COMPLETE",
        "awaiting_approval" => "WAITING",
        "running" => "RUNNING",
        "failed" | "cancelled" => "FAILED",
        _ => "IDLE",
    };
    let activity_log = model
        .activity_items
        .iter()
        .rev()
        .take(12)
        .map(|item| format!("[{}] {}: {}", item.kind, item.title, truncate(&item.detail, 90)))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    let suggestion = diff_snippet(&model.review_files);
    let current_title = model
        .tasks
        .iter()
        .find(|task| task.current)
        .map(|task| task.title.clone())
        .unwrap_or_else(|| "Workspace task".to_string());

    let alpha = AgentSummary {
        name: "Agent Alpha".to_string(),
        role: "(Workspace Session)".to_string(),
        status: alpha_status.to_string(),
        progress,
        task: current_title,
        log: activity_log.clone(),
        query: model.user_prompt.clone(),
        suggestion: suggestion.clone(),
        changed_files: model.changed_files.clone(),
    };

    // Beta projects the real tool runner: every tool call and its persisted
    // execution outcome for this session.
    let total_tools = model.tool_runs.len();
    let failed_tools = model
        .tool_runs
        .iter()
        .filter(|run| run.ok == Some(false))
        .count();
    let pending_tools = model
        .tool_runs
        .iter()
        .filter(|run| run.ok.is_none())
        .count();
    let beta_status = if total_tools == 0 {
        "IDLE"
    } else if pending_tools > 0 {
        "WAITING"
    } else if failed_tools > 0 {
        "FAILED"
    } else {
        "COMPLETE"
    };
    let beta_progress = if total_tools == 0 {
        0
    } else if pending_tools > 0 {
        (((total_tools - pending_tools) * 100 / total_tools) as u8).min(95)
    } else if failed_tools > 0 {
        0
    } else {
        100
    };
    let beta_task = match model.tool_runs.last() {
        Some(run) => format!("{total_tools} tool call(s) · last {}", run.tool),
        None => "No tool executions recorded".to_string(),
    };
    let beta = AgentSummary {
        name: "Agent Beta".to_string(),
        role: "(Tool Runner)".to_string(),
        status: beta_status.to_string(),
        progress: beta_progress,
        task: beta_task,
        log: tool_log_lines(&model.tool_runs),
        query: model.user_prompt.clone(),
        suggestion: String::new(),
        changed_files: Vec::new(),
    };

    // Gamma covers the change-review view over real captured diffs.
    let review_count = model.review_files.len();
    let gamma_status = if review_count == 0 {
        "IDLE"
    } else {
        match status {
            "completed" | "Completed" => "COMPLETE",
            "awaiting_approval" => "WAITING",
            "failed" | "cancelled" => "FAILED",
            _ => "RUNNING",
        }
    };
    let gamma_progress = if review_count == 0 {
        0
    } else if status == "completed" {
        100
    } else {
        progress
    };
    let gamma_task = if review_count == 0 {
        "No workspace changes to review".to_string()
    } else {
        format!("{review_count} file(s) to review")
    };
    let gamma = AgentSummary {
        name: "Agent Gamma".to_string(),
        role: "(Change Review)".to_string(),
        status: gamma_status.to_string(),
        progress: gamma_progress,
        task: gamma_task,
        log: activity_log.clone(),
        query: model.user_prompt.clone(),
        suggestion,
        changed_files: model.changed_files.clone(),
    };

    // Zeta lists persisted tasks that are queued (not the current session and
    // not in a terminal state) — no invented queue entries.
    let queued: Vec<&TaskSummary> = model
        .tasks
        .iter()
        .filter(|task| {
            !task.current
                && !matches!(task.state.as_str(), "Completed" | "Failed" | "Cancelled")
        })
        .collect();
    let zeta_status = if queued.is_empty() { "IDLE" } else { "QUEUED" };
    let zeta_task = queued
        .first()
        .map(|task| task.title.clone())
        .unwrap_or_else(|| "No queued tasks".to_string());
    let zeta_log = queued
        .iter()
        .enumerate()
        .map(|(index, task)| {
            format!(
                "[QUEUED] {}. {} · {}",
                index + 1,
                truncate(&task.title, 60),
                task.state
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let zeta = AgentSummary {
        name: "Agent Zeta".to_string(),
        role: "(Task Queue)".to_string(),
        status: zeta_status.to_string(),
        progress: 0,
        task: zeta_task,
        log: zeta_log,
        query: String::new(),
        suggestion: String::new(),
        changed_files: Vec::new(),
    };

    vec![alpha, beta, gamma, zeta]
}

fn agent_progress(status: &str, runs: &[ToolRun]) -> u8 {
    if matches!(status, "completed" | "Completed") {
        return 100;
    }
    let total = runs.len();
    let settled = runs
        .iter()
        .filter(|run| run.ok.is_some())
        .count();
    if total > 0 {
        let pct = (settled * 100 / total) as u8;
        if settled == total {
            return match status {
                "failed" | "cancelled" => pct,
                _ => pct.min(95),
            };
        }
        return pct.max(5);
    }
    match status {
        "running" => 35,
        "awaiting_approval" => 20,
        _ => 0,
    }
}

fn build_tool_runs(events: &[Event], executions: &[ToolExecutionRow]) -> Vec<ToolRun> {
    let exec_by_id: HashMap<String, &ToolExecutionRow> = executions
        .iter()
        .map(|execution| (execution.call_id.to_string(), execution))
        .collect();
    let mut runs: Vec<ToolRun> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();

    for event in events {
        match &event.kind {
            EventKind::ToolCallRequested {
                call_id,
                tool,
                summary,
                ..
            } => {
                let key = call_id.to_string();
                if let Some(&position) = index.get(&key) {
                    if runs[position].summary.trim().is_empty() {
                        runs[position].summary = summary.clone();
                    }
                    if runs[position].tool.trim().is_empty() || runs[position].tool == "tool" {
                        runs[position].tool = tool.clone();
                    }
                } else {
                    let execution = exec_by_id.get(&key);
                    index.insert(key.clone(), runs.len());
                    runs.push(ToolRun {
                        call_id: key,
                        tool: tool.clone(),
                        summary: summary.clone(),
                        ok: execution.map(|execution| execution.ok),
                        output: execution
                            .map(|execution| execution.output.clone())
                            .unwrap_or_default(),
                        diff: execution.and_then(|execution| execution.diff.clone()),
                        files: execution
                            .map(|execution| execution.files.clone())
                            .unwrap_or_default(),
                    });
                }
            }
            EventKind::ToolCallCompleted { call_id, ok } => {
                let key = call_id.to_string();
                if let Some(&position) = index.get(&key) {
                    runs[position].ok = Some(*ok);
                } else {
                    let execution = exec_by_id.get(&key);
                    index.insert(key.clone(), runs.len());
                    runs.push(ToolRun {
                        call_id: key,
                        tool: execution
                            .map(|execution| execution.tool.clone())
                            .unwrap_or_else(|| "tool".to_string()),
                        summary: String::new(),
                        ok: Some(*ok),
                        output: execution
                            .map(|execution| execution.output.clone())
                            .unwrap_or_default(),
                        diff: execution.and_then(|execution| execution.diff.clone()),
                        files: execution
                            .map(|execution| execution.files.clone())
                            .unwrap_or_default(),
                    });
                }
            }
            _ => {}
        }
    }

    for execution in executions {
        let key = execution.call_id.to_string();
        if let Some(&position) = index.get(&key) {
            if runs[position].output.is_empty() {
                runs[position].output = execution.output.clone();
            }
            if runs[position].tool.trim().is_empty() || runs[position].tool == "tool" {
                runs[position].tool = execution.tool.clone();
            }
            if runs[position].diff.is_none() {
                runs[position].diff = execution.diff.clone();
            }
            if runs[position].files.is_empty() {
                runs[position].files = execution.files.clone();
            }
        } else {
            index.insert(key.clone(), runs.len());
            runs.push(ToolRun {
                call_id: key,
                tool: execution.tool.clone(),
                summary: String::new(),
                ok: Some(execution.ok),
                output: execution.output.clone(),
                diff: execution.diff.clone(),
                files: execution.files.clone(),
            });
        }
    }

    runs
}

fn build_checklist(
    tool_runs: &[ToolRun],
    session_status: &str,
    changed_files: &[ChangedFile],
    assistant_summary: &str,
    has_session: bool,
) -> Vec<ChecklistItem> {
    if !has_session {
        return Vec::new();
    }
    let mut items: Vec<ChecklistItem> = Vec::new();
    for run in tool_runs {
        let title = checklist_title(&run.tool);
        let files = if is_write_tool(&run.tool) {
            let mut matched: Vec<ChangedFile> = changed_files
                .iter()
                .filter(|file| {
                    run.files.iter().any(|path| path == &file.path)
                        || run.summary.contains(&file.path)
                })
                .cloned()
                .collect();
            if matched.is_empty() && !run.files.is_empty() {
                let (additions, deletions) = run
                    .diff
                    .as_deref()
                    .map(diff_stats)
                    .unwrap_or((0, 0));
                matched = run
                    .files
                    .iter()
                    .map(|path| ChangedFile {
                        path: path.clone(),
                        additions,
                        deletions,
                    })
                    .collect();
            }
            if matched.is_empty() {
                changed_files.iter().take(2).cloned().collect()
            } else {
                matched
            }
        } else {
            Vec::new()
        };
        let mut detail = if !run.summary.trim().is_empty() {
            run.summary.clone()
        } else if !run.output.trim().is_empty() {
            run.output
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        } else {
            "No tool output captured.".to_string()
        };
        let done = run.ok == Some(true);
        let failed = run.ok == Some(false);
        if run.ok.is_none() {
            let prefix = if session_status == "awaiting_approval" {
                "Awaiting approval"
            } else {
                "Pending"
            };
            detail = format!("{prefix} · {detail}");
        } else if failed {
            detail = format!("Failed · {detail}");
        }
        items.push(ChecklistItem {
            title,
            tool: run.tool.clone(),
            call_id: run.call_id.clone(),
            detail: truncate(&detail, 160),
            done,
            failed,
            files,
            diff: run.diff.clone(),
        });
    }
    if !changed_files.is_empty() && !items.iter().any(|item| !item.files.is_empty()) {
        items.push(ChecklistItem {
            title: "Apply workspace edits".to_string(),
            tool: String::new(),
            call_id: String::new(),
            detail: format!(
                "{} file(s) updated through the policy-gated editor tools.",
                changed_files.len()
            ),
            done: matches!(session_status, "completed" | "Completed"),
            failed: false,
            files: changed_files.to_vec(),
            diff: None,
        });
    }
    let final_done = matches!(session_status, "completed" | "Completed")
        || !assistant_summary.trim().is_empty();
    let has_signal = !tool_runs.is_empty()
        || final_done
        || matches!(session_status, "awaiting_approval" | "failed" | "cancelled")
        || !changed_files.is_empty();
    if has_signal {
        let detail = if assistant_summary.trim().is_empty() {
            match session_status {
                "awaiting_approval" => {
                    "Waiting for approval before the agent can finish.".to_string()
                }
                "running" => "Agent loop is still running.".to_string(),
                "failed" => "Agent failed before producing a summary.".to_string(),
                "cancelled" => "Session was cancelled before producing a summary.".to_string(),
                _ => "Awaiting model summary.".to_string(),
            }
        } else {
            assistant_summary.to_string()
        };
        items.push(ChecklistItem {
            title: "Summarize the outcome".to_string(),
            tool: String::new(),
            call_id: String::new(),
            detail: truncate(&detail, 160),
            done: final_done,
            failed: matches!(session_status, "failed" | "cancelled") && !final_done,
            files: Vec::new(),
            diff: None,
        });
    }
    items
}

fn review_files_from_events(events: &[Event]) -> Vec<ReviewFile> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut files: Vec<ReviewFile> = Vec::new();
    for event in events {
        let EventKind::FileChanged { path, diff } = &event.kind else {
            continue;
        };
        let diff = diff.clone().unwrap_or_default();
        if let Some(&position) = index.get(path) {
            if diff.trim().is_empty() {
                continue;
            }
            let (additions, deletions) = diff_stats(&diff);
            files[position] = ReviewFile {
                path: path.clone(),
                additions,
                deletions,
                diff,
            };
        } else {
            let (additions, deletions) = diff_stats(&diff);
            index.insert(path.clone(), files.len());
            files.push(ReviewFile {
                path: path.clone(),
                additions,
                deletions,
                diff,
            });
        }
    }
    files
}

fn review_files_from_changes(changes: &[WorkspaceChangeRow]) -> Vec<ReviewFile> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut files: Vec<ReviewFile> = Vec::new();
    for change in changes {
        let diff = change.diff.clone().unwrap_or_default();
        if let Some(&position) = index.get(&change.path) {
            if diff.trim().is_empty() {
                continue;
            }
            let (additions, deletions) = diff_stats(&diff);
            files[position] = ReviewFile {
                path: change.path.clone(),
                additions,
                deletions,
                diff,
            };
        } else {
            let (additions, deletions) = diff_stats(&diff);
            index.insert(change.path.clone(), files.len());
            files.push(ReviewFile {
                path: change.path.clone(),
                additions,
                deletions,
                diff,
            });
        }
    }
    files
}

fn state_for(status: &str) -> &'static str {
    match status {
        "completed" | "Completed" => "Completed",
        "awaiting_approval" => "Waiting for approval",
        "running" => "In progress...",
        "failed" => "Failed",
        "cancelled" => "Cancelled",
        _ => "Waiting for action",
    }
}

fn checklist_title(tool: &str) -> String {
    match tool {
        "list_files" | "list_dir" | "glob" => "List workspace files".to_string(),
        "read_file" | "read" => "Read file".to_string(),
        "write_file" | "write" | "create_file" | "edit_file" => "Write file".to_string(),
        "run_command" | "run_terminal" | "shell" => "Run command".to_string(),
        "git_status" => "Check git status".to_string(),
        "git_diff" | "diff" => "Inspect file diff".to_string(),
        other => format!("Call {other}"),
    }
}

fn is_write_tool(tool: &str) -> bool {
    matches!(tool, "write_file" | "write" | "create_file" | "edit_file")
}

fn tool_log_lines(runs: &[ToolRun]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for run in runs {
        let state = match run.ok {
            Some(true) => "ok",
            Some(false) => "failed",
            None => "pending",
        };
        let summary = if run.summary.trim().is_empty() {
            let first = run.output.lines().next().unwrap_or("").trim();
            if first.is_empty() {
                "no summary".to_string()
            } else {
                truncate(first, 80)
            }
        } else {
            truncate(&run.summary, 80)
        };
        lines.push(format!("[{state}] {} · {}", run.tool, summary));
        if !run.output.trim().is_empty() {
            for line in run.output.lines().take(2) {
                let line = line.trim();
                if !line.is_empty() {
                    lines.push(format!("    {line}"));
                }
            }
        }
        if run.ok.is_none() {
            lines.push("    (awaiting approval)".to_string());
        }
    }
    lines.join("\n")
}

fn diff_snippet(files: &[ReviewFile]) -> String {
    files
        .iter()
        .find_map(|file| {
            let snippet: Vec<&str> = file
                .diff
                .lines()
                .filter(|line| {
                    (line.starts_with('+') && !line.starts_with("+++"))
                        || (line.starts_with('-') && !line.starts_with("---"))
                })
                .take(5)
                .collect();
            if snippet.is_empty() {
                None
            } else {
                Some(snippet.join("\n"))
            }
        })
        .unwrap_or_default()
}

fn format_duration(events: &[Event]) -> String {
    if events.is_empty() {
        return "—".to_string();
    }
    let first = events.iter().map(|event| event.ts_ms).min().unwrap_or(0);
    let last = events.iter().map(|event| event.ts_ms).max().unwrap_or(0);
    let ms = (last - first).max(0);
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let secs = ms / 1000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn short_session_label(session_id: Uuid) -> String {
    let id = session_id.to_string();
    let short = id.split('-').next().unwrap_or("session").to_string();
    format!("session {short}")
}

fn role_is(role: &anuket_models::Role, expected: &str) -> bool {
    format!("{role:?}").eq_ignore_ascii_case(expected)
}

fn read_document(root: &Path, relative: &str) -> Option<OpenDocument> {
    let path = root.join(relative);
    let text = fs::read_to_string(&path).ok()?;
    let capped: String = text.lines().take(450).collect::<Vec<_>>().join("\n");
    Some(OpenDocument {
        path: relative.to_string(),
        language: language_for(relative).to_string(),
        text: capped,
    })
}

fn is_previewable(relative: &str) -> bool {
    let ext = relative.rsplit('.').next().unwrap_or("");
    matches!(
        ext,
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "toml" | "md" | "json" | "css" | "html" | "sql"
    )
}

fn language_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "toml" => "toml",
        "md" => "markdown",
        "json" => "json",
        "css" => "css",
        "html" => "html",
        "sql" => "sql",
        _ => "text",
    }
}

fn read_git_branch(root: &Path) -> String {
    let head = root.join(".git").join("HEAD");
    if let Ok(text) = fs::read_to_string(head) {
        if let Some(reference) = text.trim().strip_prefix("ref: ") {
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                return branch.to_string();
            }
        }
        return "detached".to_string();
    }
    "main".to_string()
}

// ---------------------------------------------------------------------------
// Phase 2: shared IDE state (context handoff, notifications, diagnostics, SDK)
// ---------------------------------------------------------------------------

/// How long a probed SDK snapshot is reused before PATH is scanned again.
const SDK_CACHE_TTL: Duration = Duration::from_secs(30);

/// Cached SDK snapshot for `root`.
///
/// `sdk::detect` launches version probes for every toolchain on PATH, so the
/// shell must not re-run it on every view-model refresh (the controller
/// republishes the model every 350 ms while a run is active). The IDE shell
/// keeps its explicit "redetect SDK" action for an on-demand fresh scan.
fn cached_sdk(root: &Path) -> SdkSnapshot {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Instant, SdkSnapshot)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((at, snapshot)) = guard.get(root) {
            if at.elapsed() < SDK_CACHE_TTL {
                return snapshot.clone();
            }
        }
    }
    let snapshot = detect_sdk(root);
    if let Ok(mut guard) = cache.lock() {
        // Keep the cache bounded when many temporary roots are opened.
        if guard.len() >= 16 {
            guard.retain(|_, (at, _)| at.elapsed() < SDK_CACHE_TTL);
        }
        guard.insert(root.to_path_buf(), (Instant::now(), snapshot.clone()));
    }
    snapshot
}

/// Populate the shared IDE state (context handoff, notifications, extension
/// catalog, SDK snapshot and IDE focus plan) on top of the session projection.
fn wire_ide_state(
    root: &Path,
    model: &mut UiModel,
    view: &SessionView,
    provider_label: &str,
    model_label: &str,
) {
    let extensions = ExtensionManager::load(root);
    let sdk = cached_sdk(root);

    let mut handoff = ContextHandoff::load(root);
    handoff.set_surface(model.active.slug());
    if let Some(session) = &view.session {
        handoff.set_agent_session(&session.id.to_string(), Some(provider_label), Some(model_label));
    }
    let changed_files: Vec<String> = {
        let mut files = Vec::new();
        for file in &model.review_files {
            if !files.contains(&file.path) {
                files.push(file.path.clone());
            }
        }
        for file in &model.changed_files {
            if !files.contains(&file.path) {
                files.push(file.path.clone());
            }
        }
        files
    };
    let excerpt = model.assistant_summary.trim();
    if !model.user_prompt.trim().is_empty() || !changed_files.is_empty() {
        handoff.record_agent_turn(
            model.user_prompt.trim(),
            (!excerpt.is_empty()).then_some(excerpt),
            changed_files,
        );
    }
    handoff.set_agent_running(model.session_status.eq_ignore_ascii_case("running"));
    handoff.set_pending_approval(
        model
            .pending_approval
            .as_ref()
            .map(|pending| format!("{} — {}", pending.tool, pending.reason)),
    );

    // Ensure the IDE has an active target without clobbering a persisted IDE
    // session's editor state.
    if handoff.editor.active_path.is_none() {
        let active = handoff
            .agent
            .changed_files
            .iter()
            .find(|path| root.join(path.as_str()).is_file())
            .cloned()
            .or_else(|| {
                model
                    .open_document
                    .as_ref()
                    .filter(|doc| root.join(&doc.path).is_file())
                    .map(|doc| doc.path.clone())
            });
        if let Some(path) = active {
            let mut open_files = handoff.editor.open_files.clone();
            if !open_files.iter().any(|p| p == &path) {
                open_files.push(path.clone());
            }
            let dirty = handoff.editor.dirty_files.clone();
            handoff.capture_editor(Some(path), 1, 0, None, open_files, dirty);
        }
    }
    if let Some(active) = handoff.editor.active_path.clone() {
        handoff.language_id = Some(extensions.resolve_file(&active, None).language_id);
    }

    // Fast built-in diagnostics for the active/open/changed files.
    let analyzed = workspace_files_to_check(&handoff);
    let diagnostics = collect_workspace_diagnostics(root, &analyzed);
    let mut merged: Vec<Diagnostic> = handoff
        .diagnostics
        .iter()
        .filter(|diag| !analyzed.iter().any(|path| path == &diag.path))
        .cloned()
        .collect();
    merged.extend(diagnostics);
    merged.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.col.cmp(&b.col))
    });
    merged.truncate(400);
    handoff.update_diagnostics(merged);

    // Git branch + working-tree summary via the Git Studio backend.
    let git = GitService::open(root);
    if git.is_repo() {
        if let Ok(status) = git.status() {
            let branch = if status.detached {
                "HEAD (detached)".to_string()
            } else {
                status.branch.clone().unwrap_or_else(|| model.branch.clone())
            };
            handoff.set_git(Some(branch.clone()), Some(status.summary()));
            model.branch = branch;
        }
    } else if handoff.branch.is_none() && !model.branch.is_empty() {
        handoff.set_git(Some(model.branch.clone()), None);
    }
    let _ = handoff.save(root);

    model.ide_focus = handoff.plan_ide_focus();
    model.ide_handoff = handoff;
    model.extensions = extensions;
    model.sdk = sdk;

    let mut center = NotificationCenter::load(root);
    seed_notifications(&mut center, model, view);
    model.notifications = center;
}

fn workspace_files_to_check(handoff: &ContextHandoff) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut push = |path: &str| {
        if !path.is_empty() && files.len() < 16 && !files.iter().any(|p| p == path) {
            files.push(path.to_string());
        }
    };
    if let Some(active) = &handoff.editor.active_path {
        push(active);
    }
    for path in &handoff.editor.open_files {
        push(path);
    }
    for path in &handoff.agent.changed_files {
        push(path);
    }
    for path in &handoff.ide_changed_files {
        push(path);
    }
    files
}

fn collect_workspace_diagnostics(root: &Path, files: &[String]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for relative in files {
        let path = root.join(relative);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 200_000 {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let mut found = check_document(relative, &text, false);
        found.truncate(60);
        out.extend(found);
    }
    out
}

fn has_notification(center: &NotificationCenter, key: &str) -> bool {
    center
        .items()
        .iter()
        .any(|item| item.dedupe_key.as_deref() == Some(key))
}

fn push_if_new_or_changed(center: &mut NotificationCenter, draft: NotificationDraft, body: &str) {
    let key = draft.dedupe_key.clone();
    let unchanged = key
        .as_deref()
        .map(|key| {
            center.items().iter().any(|item| {
                !item.dismissed
                    && item.dedupe_key.as_deref() == Some(key)
                    && item.body == body
                    && item.level == draft.level
            })
        })
        .unwrap_or(false);
    if !unchanged {
        center.push(draft);
    }
}

fn missing_manifest_tools(sdk: &SdkSnapshot) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    for manifest in &sdk.manifests {
        for tool in &manifest.tools {
            let tool_id = match tool.as_str() {
                "mvn" => "maven",
                other => other,
            };
            if !sdk.has_tool(tool_id) && !missing.iter().any(|m| m == tool) {
                missing.push(tool.clone());
            }
        }
    }
    missing.sort();
    missing
}

fn seed_notifications(center: &mut NotificationCenter, model: &UiModel, view: &SessionView) {
    let session_id = view
        .session
        .as_ref()
        .map(|session| session.id.to_string())
        .unwrap_or_else(|| "workspace".to_string());

    // Pending approval always refreshes so the bell stays actionable.
    if let Some(pending) = &model.pending_approval {
        center.push(
            NotificationDraft::approval_needed(&pending.tool, &pending.reason)
                .link("anuket://agent/approval"),
        );
    }

    // Session outcome notifications are recorded once per session.
    match model.session_status.as_str() {
        "failed" => {
            let key = format!("session-failed-{session_id}");
            if !has_notification(center, &key) {
                let body = model
                    .activity_items
                    .iter()
                    .rev()
                    .find(|item| item.kind == "AgentFailed")
                    .map(|item| item.detail.clone())
                    .unwrap_or_else(|| "Agent run failed before completing.".to_string());
                center.push(
                    NotificationDraft::new(
                        NotificationLevel::Error,
                        NotificationCategory::Agent,
                        "Agent run failed",
                    )
                    .body(body)
                    .source("agent")
                    .dedupe(&key)
                    .link(&format!("anuket://session/{session_id}"))
                    .action(ActionKind::OpenSurface, "Open Task Review", "review")
                    .action(ActionKind::OpenSurface, "Open Terminal", "terminal"),
                );
            }
        }
        "completed" | "Completed" => {
            let key = format!("session-completed-{session_id}");
            if !has_notification(center, &key) {
                let body = if model.assistant_summary.trim().is_empty() {
                    format!("Session {} completed.", model.session_label)
                } else {
                    truncate(&model.assistant_summary, 240)
                };
                center.push(
                    NotificationDraft::new(
                        NotificationLevel::Success,
                        NotificationCategory::Agent,
                        "Agent run completed",
                    )
                    .body(body)
                    .source("agent")
                    .dedupe(&key)
                    .link(&format!("anuket://session/{session_id}"))
                    .action(ActionKind::OpenSurface, "Open Task Review", "review"),
                );
            }
        }
        "cancelled" => {
            let key = format!("session-cancelled-{session_id}");
            if !has_notification(center, &key) {
                center.push(
                    NotificationDraft::new(
                        NotificationLevel::Warning,
                        NotificationCategory::Agent,
                        "Agent run cancelled",
                    )
                    .body(format!("Session {} was cancelled by the user.", model.session_label))
                    .source("agent")
                    .dedupe(&key)
                    .link(&format!("anuket://session/{session_id}"))
                    .action(ActionKind::OpenSurface, "Open Task Review", "review"),
                );
            }
        }
        _ => {}
    }

    if model.recovered && view.session.is_some() {
        let key = format!("session-recovered-{session_id}");
        if !has_notification(center, &key) {
            center.push(
                NotificationDraft::new(
                    NotificationLevel::Info,
                    NotificationCategory::Session,
                    "Session recovered",
                )
                .body(format!(
                    "Restored {} with {} message(s) and {} event(s).",
                    model.session_label,
                    view.messages.len(),
                    view.events.len()
                ))
                .source("recovery")
                .dedupe(&key)
                .link(&format!("anuket://session/{session_id}"))
                .action(ActionKind::OpenSurface, "Open Task Review", "review"),
            );
        }
    }

    let counts = model.ide_handoff.diagnostic_counts();
    if counts.errors > 0 || counts.warnings > 0 {
        let body = format!(
            "{} error(s), {} warning(s), {} hint(s) across open files.",
            counts.errors, counts.warnings, counts.hints
        );
        let draft = NotificationDraft::new(
            if counts.errors > 0 {
                NotificationLevel::Error
            } else {
                NotificationLevel::Warning
            },
            NotificationCategory::Diagnostic,
            "Problems detected in the workspace",
        )
        .body(body.clone())
        .source("diagnostics")
        .dedupe("workspace-problems")
        .action(ActionKind::OpenSurface, "Open Problems", "ide:problems")
        .action(ActionKind::OpenSurface, "Open IDE", "ide");
        push_if_new_or_changed(center, draft, &body);
    }

    let missing = missing_manifest_tools(&model.sdk);
    if !missing.is_empty() {
        let body = format!(
            "Not found on PATH: {}. Install them to build, lint and run checks.",
            missing.join(", ")
        );
        let draft = NotificationDraft::new(
            NotificationLevel::Warning,
            NotificationCategory::Sdk,
            "Recommended toolchains missing",
        )
        .body(body.clone())
        .source("sdk-detector")
        .dedupe("sdk-missing-tools")
        .action(ActionKind::OpenSurface, "Open SDK & Extensions", "ide:sdk");
        push_if_new_or_changed(center, draft, &body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_diagnostics_use_builtin_lexing() {
        let root = std::env::temp_dir().join(format!("anuket-vm-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn broken( {\n    let x = 1;\n").unwrap();
        let diagnostics = collect_workspace_diagnostics(&root, &["src/lib.rs".to_string()]);
        assert!(
            diagnostics.iter().any(|d| d.code.as_deref() == Some("unclosed-bracket")),
            "{diagnostics:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_diagnostics_include_tree_sitter_errors() {
        let root = std::env::temp_dir().join(format!("anuket-vm-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn main() {\n    let x = 1\n}\n").unwrap();
        let diagnostics = collect_workspace_diagnostics(&root, &["src/lib.rs".to_string()]);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.source == "tree-sitter" && d.line == 2),
            "{diagnostics:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_manifest_tools_maps_mvn_to_maven() {
        use anuket_ide::ManifestInfo;
        let sdk = SdkSnapshot {
            manifests: vec![ManifestInfo {
                path: "pom.xml".into(),
                ecosystem: "Maven".into(),
                tools: vec!["mvn".into(), "java".into()],
                frameworks: vec![],
            }],
            ..Default::default()
        };
        let missing = missing_manifest_tools(&sdk);
        assert!(missing.contains(&"mvn".to_string()));
        assert!(missing.contains(&"java".to_string()));
    }
}

pub fn diff_stats(diff: &str) -> (u32, u32) {
    let mut additions = 0;
    let mut deletions = 0;
    for line in diff.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deletions += 1;
        }
    }
    (additions, deletions)
}

fn truncate(value: &str, max: usize) -> String {
    let cleaned: String = value.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    if cleaned.chars().count() <= max {
        cleaned
    } else {
        let mut out: String = cleaned.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Fold a finished/continued agent run back into the shared context handoff so
/// the IDE opens the agent's changed files and pending approvals.
pub fn sync_handoff_after_run(
    root: &Path,
    view: &SessionView,
    provider_label: &str,
    model_label: &str,
    task_prompt: &str,
) {
    let mut handoff = ContextHandoff::load(root);
    handoff.set_surface("agent");
    if let Some(session) = &view.session {
        handoff.set_agent_session(&session.id.to_string(), Some(provider_label), Some(model_label));
    }
    let last_assistant = view
        .messages
        .iter()
        .rev()
        .find(|message| {
            format!("{:?}", message.role) == "Assistant" && !message.content.trim().is_empty()
        })
        .map(|message| message.content.clone());
    let mut changed_files: Vec<String> = view
        .workspace_changes
        .iter()
        .map(|change| change.path.replace('\\', "/"))
        .collect();
    changed_files.sort();
    changed_files.dedup();
    let task = if task_prompt.trim().is_empty() {
        handoff.agent.last_task.clone().unwrap_or_default()
    } else {
        task_prompt.trim().to_string()
    };
    if !task.is_empty() || !changed_files.is_empty() || last_assistant.is_some() {
        handoff.record_agent_turn(&task, last_assistant.as_deref(), changed_files);
    }
    let running = view
        .session
        .as_ref()
        .map(|session| session.status.eq_ignore_ascii_case("running"))
        .unwrap_or(false);
    handoff.set_agent_running(running);
    handoff.set_pending_approval(
        view.pending_approval
            .as_ref()
            .map(|pending| format!("{} — {}", pending.tool, pending.reason)),
    );
    let git = GitService::open(root);
    if git.is_repo() {
        if let Ok(status) = git.status() {
            let branch = if status.detached {
                "HEAD (detached)".to_string()
            } else {
                status.branch.clone().unwrap_or_else(|| "main".to_string())
            };
            handoff.set_git(Some(branch), Some(status.summary()));
        }
    }
    let _ = handoff.save(root);
}
