//! Agentic <-> IDE context handoff.
//!
//! The handoff snapshot is the single source of truth shared by both surfaces.
//! Before switching to the Agent surface we build a bounded prompt context
//! block (active file + cursor + selection, open/dirty files, problems, pinned
//! snippets, git branch/summary, agent's previous changes). Before switching
//! to the IDE surface we compute a focus plan (which files to open/preload,
//! which line to jump to, and suggested actions).
//!
//! The snapshot persists in `<workspace>/.anuket/context.json`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diagnostics::{Diagnostic, DiagnosticSeverity};
use crate::sdk::now_ms;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TextSelection {
    pub path: String,
    /// 1-based inclusive start line.
    pub start_line: usize,
    /// 0-based start column.
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub preview: String,
}

impl TextSelection {
    pub fn summary(&self) -> String {
        if self.start_line == self.end_line {
            format!("line {} cols {}-{}", self.start_line, self.start_col, self.end_col)
        } else {
            format!("lines {}:{}-{}:{}", self.start_line, self.start_col, self.end_line, self.end_col)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditorSnapshot {
    pub active_path: Option<String>,
    /// 1-based line.
    pub cursor_line: usize,
    /// 0-based char column.
    pub cursor_col: usize,
    pub selection: Option<TextSelection>,
    pub open_files: Vec<String>,
    pub dirty_files: Vec<String>,
}

impl EditorSnapshot {
    pub fn is_active(&self, path: &str) -> bool {
        self.active_path.as_deref() == Some(path)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PinnedContext {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub label: String,
}

impl PinnedContext {
    pub fn range_label(&self) -> String {
        if self.start_line == self.end_line {
            format!("{}:{}", self.path, self.start_line)
        } else {
            format!("{}:{}-{}", self.path, self.start_line, self.end_line)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentContext {
    pub session_id: Option<String>,
    pub provider_label: Option<String>,
    pub model_label: Option<String>,
    pub last_task: Option<String>,
    pub last_response_excerpt: Option<String>,
    /// Files the agent touched in the most recent turn(s).
    pub changed_files: Vec<String>,
    pub pending_approval: Option<String>,
    pub running: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiagnosticCounts {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub hints: usize,
}

impl DiagnosticCounts {
    pub fn total(&self) -> usize {
        self.errors + self.warnings + self.infos + self.hints
    }

    pub fn worst(&self) -> Option<DiagnosticSeverity> {
        if self.errors > 0 {
            Some(DiagnosticSeverity::Error)
        } else if self.warnings > 0 {
            Some(DiagnosticSeverity::Warning)
        } else if self.infos > 0 {
            Some(DiagnosticSeverity::Info)
        } else if self.hints > 0 {
            Some(DiagnosticSeverity::Hint)
        } else {
            None
        }
    }
}

/// Result of planning which files/lines the IDE should focus after switching
/// from the Agent surface.
#[derive(Debug, Clone, Default)]
pub struct IdeFocusPlan {
    pub open_files: Vec<String>,
    pub active_file: Option<String>,
    pub target_line: Option<usize>,
    pub reason: String,
    pub suggested_actions: Vec<String>,
}

/// Persisted handoff snapshot shared between agentic and IDE surfaces.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextHandoff {
    pub updated_at_ms: i64,
    pub active_surface: String,
    pub editor: EditorSnapshot,
    pub language_id: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub pins: Vec<PinnedContext>,
    pub branch: Option<String>,
    pub git_summary: Option<String>,
    pub terminal_cwd: Option<String>,
    pub agent: AgentContext,
    /// Files edited directly in the IDE since the last agent turn.
    pub ide_changed_files: Vec<String>,
}

impl ContextHandoff {
    pub fn new() -> Self {
        Self {
            updated_at_ms: now_ms(),
            active_surface: "ide".to_string(),
            ..Default::default()
        }
    }

    pub fn touch(&mut self) {
        self.updated_at_ms = now_ms();
    }

    pub fn load(root: &Path) -> Self {
        let path = root.join(".anuket").join("context.json");
        let mut handoff: Self = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if handoff.updated_at_ms == 0 {
            handoff.updated_at_ms = now_ms();
        }
        if handoff.active_surface.is_empty() {
            handoff.active_surface = "ide".to_string();
        }
        handoff
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        let path = root.join(".anuket").join("context.json");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn set_surface(&mut self, surface: &str) {
        self.active_surface = surface.to_string();
        self.touch();
    }

    pub fn capture_editor(
        &mut self,
        active_path: Option<String>,
        cursor_line: usize,
        cursor_col: usize,
        selection: Option<TextSelection>,
        open_files: Vec<String>,
        dirty_files: Vec<String>,
    ) {
        self.editor = EditorSnapshot {
            active_path,
            cursor_line,
            cursor_col,
            selection,
            open_files,
            dirty_files,
        };
        self.touch();
    }

    pub fn add_pin(&mut self, pin: PinnedContext) -> bool {
        if pin.path.trim().is_empty() {
            return false;
        }
        if let Some(existing) = self
            .pins
            .iter_mut()
            .find(|p| p.path == pin.path && p.start_line == pin.start_line && p.end_line == pin.end_line)
        {
            existing.label = pin.label;
        } else {
            self.pins.push(pin);
            if self.pins.len() > 24 {
                self.pins.remove(0);
            }
        }
        self.touch();
        true
    }

    pub fn remove_pin(&mut self, index: usize) -> bool {
        if index < self.pins.len() {
            self.pins.remove(index);
            self.touch();
            true
        } else {
            false
        }
    }

    pub fn clear_pins(&mut self) {
        self.pins.clear();
        self.touch();
    }

    pub fn update_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) {
        self.diagnostics = diagnostics;
        self.touch();
    }

    pub fn diagnostics_for(&self, path: &str) -> Vec<&Diagnostic> {
        self.diagnostics.iter().filter(|d| d.path == path).collect()
    }

    pub fn diagnostic_counts(&self) -> DiagnosticCounts {
        let mut counts = DiagnosticCounts::default();
        for d in &self.diagnostics {
            match d.severity {
                DiagnosticSeverity::Error => counts.errors += 1,
                DiagnosticSeverity::Warning => counts.warnings += 1,
                DiagnosticSeverity::Info => counts.infos += 1,
                DiagnosticSeverity::Hint => counts.hints += 1,
            }
        }
        counts
    }

    pub fn remove_file_state(&mut self, path: &str) {
        self.diagnostics.retain(|d| d.path != path);
        self.editor.open_files.retain(|p| p != path);
        self.editor.dirty_files.retain(|p| p != path);
        if self.editor.active_path.as_deref() == Some(path) {
            self.editor.active_path = None;
        }
        if self.editor.selection.as_ref().map(|s| s.path.as_str()) == Some(path) {
            self.editor.selection = None;
        }
        self.touch();
    }

    pub fn set_git(&mut self, branch: Option<String>, summary: Option<String>) {
        self.branch = branch;
        self.git_summary = summary;
        self.touch();
    }

    pub fn set_terminal_cwd(&mut self, cwd: &str) {
        self.terminal_cwd = Some(cwd.to_string());
        self.touch();
    }

    pub fn set_agent_session(&mut self, session_id: &str, provider: Option<&str>, model: Option<&str>) {
        self.agent.session_id = Some(session_id.to_string());
        if let Some(provider) = provider {
            self.agent.provider_label = Some(provider.to_string());
        }
        if let Some(model) = model {
            self.agent.model_label = Some(model.to_string());
        }
        self.touch();
    }

    pub fn record_agent_turn(&mut self, task: &str, response_excerpt: Option<&str>, changed_files: Vec<String>) {
        self.agent.last_task = Some(task.to_string());
        self.agent.last_response_excerpt = response_excerpt.map(|s| truncate_chars(s, 600));
        for file in changed_files {
            if !self.agent.changed_files.contains(&file) {
                self.agent.changed_files.push(file);
            }
        }
        if self.agent.changed_files.len() > 60 {
            let excess = self.agent.changed_files.len() - 60;
            self.agent.changed_files.drain(0..excess);
        }
        self.touch();
    }

    pub fn set_agent_running(&mut self, running: bool) {
        self.agent.running = running;
        self.touch();
    }

    pub fn set_pending_approval(&mut self, approval: Option<String>) {
        self.agent.pending_approval = approval;
        self.touch();
    }

    pub fn note_ide_change(&mut self, path: &str) {
        if !self.ide_changed_files.iter().any(|p| p == path) {
            self.ide_changed_files.push(path.to_string());
        }
        if self.ide_changed_files.len() > 60 {
            let excess = self.ide_changed_files.len() - 60;
            self.ide_changed_files.drain(0..excess);
        }
        self.touch();
    }

    pub fn clear_agent_changes(&mut self) {
        self.agent.changed_files.clear();
        self.ide_changed_files.clear();
        self.touch();
    }

    /// Concise starter prompt for the agent that references the active IDE
    /// context (used when the user switches from IDE to Agent).
    pub fn starter_prompt(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(path) = &self.editor.active_path {
            let line = self.editor.cursor_line.max(1);
            parts.push(format!("`{path}` (cursor line {line})"));
        }
        if let Some(selection) = &self.editor.selection {
            parts.push(format!(
                "selection in `{}` ({})",
                selection.path,
                selection.summary()
            ));
        }
        let counts = self.diagnostic_counts();
        if counts.errors > 0 || counts.warnings > 0 {
            parts.push(format!(
                "{} error(s), {} warning(s) open",
                counts.errors, counts.warnings
            ));
        }
        if let Some(branch) = &self.branch {
            parts.push(format!("branch `{branch}`"));
        }
        if !self.pins.is_empty() {
            parts.push(format!("{} pinned snippet(s)", self.pins.len()));
        }
        if parts.is_empty() {
            "Continue from my IDE session.".to_string()
        } else {
            format!("Continue from my IDE session: {}.", parts.join("; "))
        }
    }

    /// Build the bounded markdown context block injected into agent prompts
    /// when switching from the IDE to the Agent surface.
    pub fn agent_prompt_context(&self, max_chars: usize) -> String {
        let mut out = String::new();
        out.push_str("## IDE context handoff\n");
        if let Some(path) = &self.editor.active_path {
            let lang = self
                .language_id
                .as_deref()
                .map(|l| format!(" ({l})"))
                .unwrap_or_default();
            out.push_str(&format!(
                "- Active file: `{path}`{lang} — cursor line {}, column {}\n",
                self.editor.cursor_line.max(1),
                self.editor.cursor_col
            ));
        }
        if !self.editor.open_files.is_empty() {
            out.push_str(&format!("- Open files: {}\n", self.editor.open_files.join(", ")));
        }
        if !self.editor.dirty_files.is_empty() {
            out.push_str(&format!("- Unsaved files: {}\n", self.editor.dirty_files.join(", ")));
        }
        if let Some(selection) = &self.editor.selection {
            out.push_str(&format!(
                "- Selection in `{}` ({}):\n```\n{}\n```\n",
                selection.path,
                selection.summary(),
                truncate_chars(&selection.preview, 1200)
            ));
        }
        let counts = self.diagnostic_counts();
        if counts.total() > 0 {
            out.push_str(&format!(
                "- Problems: {} error(s), {} warning(s), {} info, {} hint(s)\n",
                counts.errors, counts.warnings, counts.infos, counts.hints
            ));
            let mut listed = 0;
            for d in self.diagnostics.iter().filter(|d| d.severity >= DiagnosticSeverity::Warning) {
                if listed >= 12 {
                    out.push_str("  - ...more problems in the Problems panel\n");
                    break;
                }
                let code = d.code.as_deref().map(|c| format!(" [{c}]")).unwrap_or_default();
                out.push_str(&format!(
                    "  - [{}] {}:{}:{} — {}{}\n",
                    d.severity.label().to_lowercase(),
                    d.path,
                    d.line,
                    d.col + 1,
                    d.message,
                    code
                ));
                listed += 1;
            }
        }
        if !self.pins.is_empty() {
            out.push_str("- Pinned context:\n");
            for pin in self.pins.iter().take(10) {
                out.push_str(&format!("  - `{}` — {}\n", pin.range_label(), pin.label));
            }
        }
        if self.branch.is_some() || self.git_summary.is_some() {
            let mut git_parts = Vec::new();
            if let Some(branch) = &self.branch {
                git_parts.push(format!("branch `{branch}`"));
            }
            if let Some(summary) = &self.git_summary {
                git_parts.push(summary.clone());
            }
            out.push_str(&format!("- Git: {}\n", git_parts.join(", ")));
        }
        if let Some(task) = &self.agent.last_task {
            out.push_str(&format!("- Previous agent task: {}\n", truncate_chars(task, 240)));
        }
        if !self.agent.changed_files.is_empty() {
            out.push_str(&format!(
                "- Agent-changed files: {}\n",
                self.agent.changed_files.join(", ")
            ));
        }
        if !self.ide_changed_files.is_empty() {
            out.push_str(&format!(
                "- Files edited in IDE since last turn: {}\n",
                self.ide_changed_files.join(", ")
            ));
        }
        if let Some(approval) = &self.agent.pending_approval {
            out.push_str(&format!("- Pending approval: {approval}\n"));
        }
        if out.chars().count() > max_chars {
            out = truncate_chars(&out, max_chars);
            out.push_str("\n...[context truncated]\n");
        }
        out
    }

    /// Plan the IDE focus state when switching from the Agent surface to the
    /// IDE: open the agent's changed files (and active file) and jump to the
    /// most relevant location.
    pub fn plan_ide_focus(&self) -> IdeFocusPlan {
        let mut open_files: Vec<String> = Vec::new();
        let push_unique = |list: &mut Vec<String>, path: &str| {
            if !path.is_empty() && !list.iter().any(|p| p == path) {
                list.push(path.to_string());
            }
        };
        if let Some(active) = &self.editor.active_path {
            push_unique(&mut open_files, active);
        }
        for file in &self.agent.changed_files {
            push_unique(&mut open_files, file);
        }
        for file in &self.editor.open_files {
            push_unique(&mut open_files, file);
        }
        let active_file = self
            .agent
            .changed_files
            .first()
            .cloned()
            .or_else(|| self.editor.active_path.clone())
            .or_else(|| open_files.first().cloned());
        // Jump to the first error in the active file if present, else line 1.
        let target_line = active_file.as_ref().and_then(|path| {
            self.diagnostics
                .iter()
                .filter(|d| d.path == *path && d.severity == DiagnosticSeverity::Error)
                .map(|d| d.line)
                .min()
                .or_else(|| {
                    self.diagnostics
                        .iter()
                        .filter(|d| d.path == *path)
                        .map(|d| d.line)
                        .min()
                })
        });
        let mut suggested_actions: Vec<String> = Vec::new();
        if !self.agent.changed_files.is_empty() {
            suggested_actions.push("Review agent changes in Task Review".to_string());
        }
        let counts = self.diagnostic_counts();
        if counts.errors > 0 {
            suggested_actions.push(format!("Fix {} problem(s) in the Problems panel", counts.errors));
        }
        if self.agent.pending_approval.is_some() {
            suggested_actions.push("Resolve the pending guardrail approval".to_string());
        }
        let reason = if !self.agent.changed_files.is_empty() {
            format!(
                "Opened {} agent-changed file(s) from the last turn",
                self.agent.changed_files.len()
            )
        } else if let Some(path) = &active_file {
            format!("Restored IDE focus to `{path}`")
        } else {
            "No active file; IDE opened at workspace".to_string()
        };
        IdeFocusPlan {
            open_files,
            active_file,
            target_line,
            reason,
            suggested_actions,
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_diagnostic() -> Diagnostic {
        Diagnostic::new(
            DiagnosticSeverity::Error,
            "src/main.rs",
            12,
            4,
            8,
            "cargo",
            "mismatched types",
        )
        .with_code("E0308")
    }

    #[test]
    fn prompt_context_contains_active_file_cursor_selection_problems_and_git() {
        let mut handoff = ContextHandoff::new();
        handoff.capture_editor(
            Some("src/main.rs".into()),
            12,
            4,
            Some(TextSelection {
                path: "src/main.rs".into(),
                start_line: 10,
                start_col: 0,
                end_line: 12,
                end_col: 4,
                preview: "fn main() {\n    let x = 1;\n}".into(),
            }),
            vec!["src/main.rs".into(), "src/lib.rs".into()],
            vec!["src/lib.rs".into()],
        );
        handoff.language_id = Some("rust".into());
        handoff.update_diagnostics(vec![sample_diagnostic()]);
        handoff.add_pin(PinnedContext {
            path: "src/lib.rs".into(),
            start_line: 10,
            end_line: 40,
            label: "auth flow".into(),
        });
        handoff.set_git(Some("feature/ide".into()), Some("2 modified, 1 untracked".into()));
        handoff.record_agent_turn("refactor auth", Some("Done."), vec!["src/auth.rs".into()]);

        let context = handoff.agent_prompt_context(4000);
        assert!(context.contains("Active file: `src/main.rs` (rust)"), "{context}");
        assert!(context.contains("cursor line 12, column 4"), "{context}");
        assert!(context.contains("Selection in `src/main.rs`"), "{context}");
        assert!(context.contains("Problems: 1 error(s)"), "{context}");
        assert!(context.contains("E0308"), "{context}");
        assert!(context.contains("`src/lib.rs:10-40` — auth flow"), "{context}");
        assert!(context.contains("branch `feature/ide`"), "{context}");
        assert!(context.contains("src/auth.rs"), "{context}");

        let truncated = handoff.agent_prompt_context(120);
        assert!(truncated.contains("context truncated"), "{truncated}");

        let starter = handoff.starter_prompt();
        assert!(starter.contains("`src/main.rs`"), "{starter}");
        assert!(starter.contains("1 error(s)"), "{starter}");
    }

    #[test]
    fn ide_focus_plan_opens_agent_changed_files_and_error_line() {
        let mut handoff = ContextHandoff::new();
        handoff.capture_editor(Some("src/main.rs".into()), 1, 0, None, vec!["src/main.rs".into()], vec![]);
        handoff.record_agent_turn("fix bug", None, vec!["src/main.rs".into(), "src/auth.rs".into()]);
        handoff.update_diagnostics(vec![sample_diagnostic()]);
        let plan = handoff.plan_ide_focus();
        assert_eq!(plan.active_file.as_deref(), Some("src/main.rs"));
        assert_eq!(plan.target_line, Some(12));
        assert!(plan.open_files.contains(&"src/auth.rs".to_string()));
        assert!(plan.reason.contains("agent-changed"), "{}", plan.reason);
        assert!(!plan.suggested_actions.is_empty());
    }

    #[test]
    fn persists_roundtrip_and_removes_file_state() {
        let root = std::env::temp_dir().join(format!("anuket-ctx-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let mut handoff = ContextHandoff::new();
        handoff.capture_editor(Some("a.rs".into()), 3, 2, None, vec!["a.rs".into(), "b.rs".into()], vec!["a.rs".into()]);
        handoff.update_diagnostics(vec![sample_diagnostic()]);
        handoff.save(&root).unwrap();

        let mut reloaded = ContextHandoff::load(&root);
        assert_eq!(reloaded.editor.cursor_line, 3);
        assert_eq!(reloaded.diagnostics.len(), 1);
        reloaded.remove_file_state("src/main.rs");
        assert!(reloaded.diagnostics.is_empty());
        reloaded.remove_file_state("a.rs");
        assert_eq!(reloaded.editor.open_files, vec!["b.rs".to_string()]);
        assert!(reloaded.editor.active_path.is_none());
        let _ = fs::remove_dir_all(&root);
    }
}
