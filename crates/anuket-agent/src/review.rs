//! End-of-run review and combined-diff assembly.
//!
//! Every run finishes with a deterministic, persisted review built from the
//! durable records (tool executions, approvals, usage) so the UI and CLI can
//! show what happened without asking the model for another (paid) call.

use std::collections::BTreeSet;

use anuket_events::EventKind;
use anuket_storage::{RunReviewRow, Storage};
use uuid::Uuid;

/// Upper bound on a combined diff string handed to the UI/CLI.
pub const MAX_COMBINED_DIFF_CHARS: usize = 400_000;

/// Join unified diffs into one combined diff. Returns `None` when there is
/// nothing to show.
pub fn combine_diffs(diffs: impl IntoIterator<Item = String>) -> Option<String> {
    let mut out = String::new();
    let mut truncated = false;
    for diff in diffs {
        let trimmed = diff.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(trimmed);
        if out.chars().count() >= MAX_COMBINED_DIFF_CHARS {
            out = out.chars().take(MAX_COMBINED_DIFF_CHARS).collect();
            truncated = true;
            break;
        }
    }
    if truncated {
        out.push_str("\n... [combined diff truncated]");
    }
    if out.trim().is_empty() { None } else { Some(out) }
}

/// Combined unified diff of every write-style tool call recorded for a
/// session (the "review run" / combined-diff button).
pub fn combined_diff(storage: &Storage, session_id: Uuid) -> anyhow::Result<String> {
    let rows = storage.load_tool_executions(session_id)?;
    Ok(combine_diffs(rows.into_iter().filter_map(|row| row.diff)).unwrap_or_default())
}

/// Build the review row for a finished run from durable state.
///
/// `outcome` is one of `completed`, `failed`, `cancelled`, or `stopped`.
/// `guardrail_notes` carries any warnings/limits raised during the run.
pub fn build_run_review(
    storage: &Storage,
    session_id: Uuid,
    task_id: Uuid,
    outcome: &str,
    duration_ms: u64,
    guardrail_notes: &[String],
) -> anyhow::Result<RunReviewRow> {
    let executions = storage.load_tool_executions(session_id)?;
    let tools_ok = executions.iter().filter(|row| row.ok).count();
    let tools_failed = executions.iter().filter(|row| !row.ok).count();
    let mut files: BTreeSet<String> = BTreeSet::new();
    for row in &executions {
        for file in &row.files {
            if !file.trim().is_empty() {
                files.insert(file.clone());
            }
        }
    }
    let files_changed = files.len();

    let events = storage.load_events(session_id)?;
    let approvals_denied = events
        .iter()
        .filter(|event| matches!(event.kind, EventKind::ApprovalDenied { .. }))
        .count();
    let approvals_granted = events
        .iter()
        .filter(|event| matches!(event.kind, EventKind::ApprovalGranted { .. }))
        .count();

    let usage = storage.load_usage_summary(session_id)?;
    let model_calls = usage.requests as usize;
    let total_tokens = usage.total_tokens;
    let passed = outcome == "completed" && tools_failed == 0;

    let mut summary = format!(
        "outcome: {outcome}; files changed: {files_changed}; tools ok: {tools_ok}; \
         tools failed: {tools_failed}; approvals: {approvals_granted} granted / \
         {approvals_denied} denied; model calls: {model_calls}; \
         tokens: {total_tokens}"
    );
    if usage.estimated_requests > 0 {
        summary.push_str(&format!(" ({} estimated)", usage.estimated_requests));
    }
    summary.push_str(&format!("; active time: {:.1}s", duration_ms as f64 / 1000.0));
    if !guardrail_notes.is_empty() {
        summary.push_str(&format!("; guardrails: {}", guardrail_notes.join(" | ")));
    }

    Ok(RunReviewRow {
        id: Uuid::new_v4(),
        task_id,
        session_id,
        outcome: outcome.to_string(),
        passed,
        summary,
        files_changed,
        tools_ok,
        tools_failed,
        approvals_denied,
        model_calls,
        total_tokens,
        duration_ms,
        guardrails: guardrail_notes.to_vec(),
        created_at_ms: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_diffs_joins_and_skips_empty() {
        let combined = combine_diffs([
            String::new(),
            "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b".to_string(),
            "--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d".to_string(),
        ])
        .unwrap();
        assert!(combined.contains("a/x"));
        assert!(combined.contains("a/y"));
        assert!(combined.contains("\n\n"));
    }

    #[test]
    fn combine_diffs_none_when_all_empty() {
        assert!(combine_diffs([String::new(), "   ".to_string()]).is_none());
    }
}
