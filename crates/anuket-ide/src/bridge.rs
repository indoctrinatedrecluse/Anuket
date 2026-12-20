//! Normalized IDE-to-agent intelligence bridge.
//!
//! This module implements the three-layer architecture described for Anuket:
//! 1. **IDE intelligence sources** (LSP, editor, CMake, Gradle, Cargo, Git,
//!    tests, project index) feed structured records rather than raw terminal
//!    output.
//! 2. **Normalized IDE state & provenance** ([`IdeIntelligenceSnapshot`],
//!    [`NormalizedDiagnostic`], [`BuildIntelligence`], [`TestIntelligence`],
//!    [`VcsSnapshot`]) carry source provenance, freshness (`stale` flags), and
//!    [`ExecutionContext`] (workspace / worktree / branch / build / agent /
//!    session) so parallel agents never confuse one another's failures.
//! 3. **Provider compatibility serialization** exposes the same normalized
//!    state as JSON-Schema tool definitions, MCP/JSON-RPC tool descriptors, or
//!    bounded prompt XML for headless/non-tool-calling backends.
//!
//! Snapshots persist to `<workspace>/.anuket/intelligence.json`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::context::EditorSnapshot;
use crate::diagnostics::{Diagnostic, DiagnosticSeverity};
use crate::sdk::now_ms;

/// Execution context separating where an agent is working from the shared
/// workspace root. Crucial for parallel worktree runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionContext {
    pub workspace_root: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub build_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl ExecutionContext {
    /// Returns true if `other` belongs to the same execution scope. Fields left
    /// unset on `self` act as wildcards (matching any value on `other`).
    pub fn matches(&self, other: &ExecutionContext) -> bool {
        if !self.workspace_root.is_empty()
            && !other.workspace_root.is_empty()
            && self.workspace_root != other.workspace_root
        {
            return false;
        }
        if let Some(wt) = self.worktree_path.as_deref() {
            if other.worktree_path.as_deref() != Some(wt) {
                return false;
            }
        }
        if let Some(branch) = self.branch.as_deref() {
            if other.branch.as_deref() != Some(branch) {
                return false;
            }
        }
        if let Some(agent_id) = self.agent_id.as_deref() {
            if other.agent_id.as_deref() != Some(agent_id) {
                return false;
            }
        }
        true
    }
}

/// Source location for a normalized diagnostic or test failure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticLocation {
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column number (0 if unavailable).
    #[serde(default)]
    pub column: usize,
    #[serde(default)]
    pub end_line: Option<usize>,
    #[serde(default)]
    pub end_column: Option<usize>,
}

/// Provider-neutral structured diagnostic with provenance and freshness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedDiagnostic {
    /// Originating subsystem (e.g. `"rust-analyzer"`, `"clang"`, `"cmake"`,
    /// `"gradle"`, `"eslint"`, `"lsp"`, `"builtin"`).
    pub source: String,
    pub severity: DiagnosticSeverity,
    #[serde(default)]
    pub code: Option<String>,
    pub message: String,
    pub location: DiagnosticLocation,
    #[serde(default)]
    pub build_id: Option<String>,
    pub timestamp_ms: i64,
    /// True when the file has changed after this diagnostic was produced.
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub execution: ExecutionContext,
}

impl NormalizedDiagnostic {
    /// Convert an existing IDE [`Diagnostic`] into the normalized bridge schema.
    pub fn from_ide_diagnostic(
        diag: &Diagnostic,
        source: impl Into<String>,
        build_id: Option<String>,
        execution: ExecutionContext,
    ) -> Self {
        Self {
            source: source.into(),
            severity: diag.severity,
            code: diag.code.clone(),
            message: diag.message.clone(),
            location: DiagnosticLocation {
                file: diag.path.clone(),
                line: diag.line,
                column: diag.col,
                end_line: None,
                end_column: (diag.end_col > 0).then_some(diag.end_col),
            },
            build_id,
            timestamp_ms: now_ms(),
            stale: false,
            execution,
        }
    }
}

/// Build execution status reported by Cargo, CMake, Gradle, Make, npm, etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// Normalized build intelligence record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildIntelligence {
    pub build_id: String,
    pub system: String,
    #[serde(default)]
    pub target: Option<String>,
    pub status: BuildStatus,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub diagnostics: Vec<NormalizedDiagnostic>,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub execution: ExecutionContext,
}

/// Structured detail for one failed test case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestFailure {
    pub name: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<usize>,
    #[serde(default)]
    pub assertion: Option<String>,
    #[serde(default)]
    pub stack_trace: Option<String>,
}

/// Normalized test run intelligence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestIntelligence {
    pub runner: String,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    #[serde(default)]
    pub failures: Vec<TestFailure>,
    #[serde(default)]
    pub build_id: Option<String>,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub execution: ExecutionContext,
}

/// Compact version-control snapshot exposed to agents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VcsSnapshot {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub diff_summary: Option<String>,
}

/// Compact project-intelligence summary exposed alongside live IDE state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIntelligenceSummary {
    pub indexed_files: usize,
    pub symbols: usize,
    #[serde(default)]
    pub hot_files: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Unified, normalized snapshot of IDE intelligence shared with agents.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IdeIntelligenceSnapshot {
    pub updated_at_ms: i64,
    #[serde(default)]
    pub execution: ExecutionContext,
    #[serde(default)]
    pub diagnostics: Vec<NormalizedDiagnostic>,
    #[serde(default)]
    pub builds: Vec<BuildIntelligence>,
    #[serde(default)]
    pub tests: Option<TestIntelligence>,
    #[serde(default)]
    pub editor: EditorSnapshot,
    #[serde(default)]
    pub vcs: VcsSnapshot,
    #[serde(default)]
    pub project: ProjectIntelligenceSummary,
}

impl IdeIntelligenceSnapshot {
    pub fn new(execution: ExecutionContext) -> Self {
        Self {
            updated_at_ms: now_ms(),
            execution,
            ..Default::default()
        }
    }

    /// Record or replace a build result, keeping the most recent builds bounded.
    pub fn record_build(&mut self, build: BuildIntelligence) {
        self.builds.retain(|existing| existing.build_id != build.build_id);
        self.builds.insert(0, build);
        self.builds.truncate(16);
        self.updated_at_ms = now_ms();
    }

    /// Mark every diagnostic for `path` as stale because the file changed.
    pub fn mark_file_modified(&mut self, path: &str) {
        let normalized = path.replace('\\', "/");
        for diag in &mut self.diagnostics {
            if diag.location.file.replace('\\', "/") == normalized {
                diag.stale = true;
            }
        }
        for build in &mut self.builds {
            for diag in &mut build.diagnostics {
                if diag.location.file.replace('\\', "/") == normalized {
                    diag.stale = true;
                }
            }
        }
        self.updated_at_ms = now_ms();
    }

    /// Filter this snapshot down to records matching `ctx`, preventing parallel
    /// agents from mistaking another worktree's build failure for their own.
    pub fn for_execution(&self, ctx: &ExecutionContext) -> Self {
        Self {
            updated_at_ms: self.updated_at_ms,
            execution: ctx.clone(),
            diagnostics: self
                .diagnostics
                .iter()
                .filter(|d| ctx.matches(&d.execution))
                .cloned()
                .collect(),
            builds: self
                .builds
                .iter()
                .filter(|b| ctx.matches(&b.execution))
                .cloned()
                .collect(),
            tests: self
                .tests
                .as_ref()
                .filter(|t| ctx.matches(&t.execution))
                .cloned(),
            editor: self.editor.clone(),
            vcs: self.vcs.clone(),
            project: self.project.clone(),
        }
    }

    /// Count non-stale error diagnostics in this snapshot.
    pub fn fresh_error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| !d.stale && d.severity == DiagnosticSeverity::Error)
            .count()
    }

    /// Serialize a bounded XML-tagged context block suitable for headless CLIs
    /// or non-tool-calling models.
    pub fn to_prompt_context(&self, max_chars: usize) -> String {
        let mut out = String::from("<ide_intelligence>\n");
        if !self.execution.workspace_root.is_empty() {
            out.push_str(&format!(
                "  <execution workspace=\"{}\" worktree=\"{}\" branch=\"{}\" />\n",
                self.execution.workspace_root,
                self.execution.worktree_path.as_deref().unwrap_or(""),
                self.execution.branch.as_deref().unwrap_or(""),
            ));
        }
        if let Some(active) = self.editor.active_path.as_deref() {
            out.push_str(&format!(
                "  <editor active=\"{}\" line=\"{}\" col=\"{}\" dirty_count=\"{}\" />\n",
                active,
                self.editor.cursor_line,
                self.editor.cursor_col,
                self.editor.dirty_files.len(),
            ));
        }
        if !self.diagnostics.is_empty() {
            out.push_str("  <diagnostics>\n");
            for diag in self.diagnostics.iter().take(24) {
                let code = diag.code.as_deref().unwrap_or("");
                out.push_str(&format!(
                    "    <diagnostic source=\"{}\" severity=\"{}\" code=\"{}\" file=\"{}\" line=\"{}\" col=\"{}\" stale=\"{}\">{}</diagnostic>\n",
                    diag.source,
                    diag.severity.label(),
                    code,
                    diag.location.file,
                    diag.location.line,
                    diag.location.column,
                    diag.stale,
                    diag.message,
                ));
            }
            out.push_str("  </diagnostics>\n");
        }
        if let Some(build) = self.builds.first() {
            out.push_str(&format!(
                "  <latest_build id=\"{}\" system=\"{}\" status=\"{:?}\" target=\"{}\">{}</latest_build>\n",
                build.build_id,
                build.system,
                build.status,
                build.target.as_deref().unwrap_or(""),
                build.summary,
            ));
        }
        if let Some(tests) = &self.tests {
            out.push_str(&format!(
                "  <tests runner=\"{}\" passed=\"{}\" failed=\"{}\" skipped=\"{}\" />\n",
                tests.runner, tests.passed, tests.failed, tests.skipped,
            ));
        }
        if self.vcs.branch.is_some() || !self.vcs.changed_files.is_empty() {
            out.push_str(&format!(
                "  <vcs branch=\"{}\" changed=\"{}\" conflicts=\"{}\" />\n",
                self.vcs.branch.as_deref().unwrap_or(""),
                self.vcs.changed_files.len(),
                self.vcs.conflicts.len(),
            ));
        }
        out.push_str("</ide_intelligence>");
        if out.chars().count() > max_chars {
            let mut truncated: String = out.chars().take(max_chars.saturating_sub(24)).collect();
            truncated.push_str("\n</ide_intelligence>");
            truncated
        } else {
            out
        }
    }

    pub fn load(root: &Path) -> Self {
        let path = root.join(".anuket").join("intelligence.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let dir = root.join(".anuket");
        fs::create_dir_all(&dir)?;
        let path = dir.join("intelligence.json");
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, text)
    }
}

/// Canonical JSON-Schema tool descriptors for pulling normalized IDE
/// intelligence. Shared across BYOK, local, MCP, and ACP adapters.
pub fn bridge_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "ide_get_diagnostics",
            "description": "Return structured diagnostics (LSP, compiler, CMake, Gradle, ESLint) with provenance and staleness flags, scoped to the agent's execution context.",
            "parameters": {
                "type": "object",
                "properties": {
                    "include_stale": { "type": "boolean", "description": "Include diagnostics from files modified after the diagnostic was emitted." },
                    "severity": { "type": "string", "enum": ["error", "warning", "info", "hint"] },
                    "file": { "type": "string", "description": "Optional workspace-relative file filter." }
                }
            }
        }),
        json!({
            "name": "ide_get_build_status",
            "description": "Return latest normalized build intelligence (Cargo, CMake, Gradle, Make, npm) including target, status, summary, and structured diagnostics.",
            "parameters": {
                "type": "object",
                "properties": {
                    "build_id": { "type": "string", "description": "Optional specific build id." },
                    "system": { "type": "string", "description": "Optional build system filter (cargo, cmake, gradle, etc.)." }
                }
            }
        }),
        json!({
            "name": "ide_get_test_results",
            "description": "Return structured test run results including failed assertions, source locations, and stack traces.",
            "parameters": {
                "type": "object",
                "properties": {
                    "only_failures": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "ide_get_snapshot",
            "description": "Return the full normalized IDE intelligence snapshot (diagnostics, builds, tests, editor state, VCS status, project summary) for the current execution context.",
            "parameters": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "ide_get_problems_summary",
            "description": "Return compact grouped counts of fresh vs. stale diagnostics broken down by source, severity, and file.",
            "parameters": {
                "type": "object",
                "properties": {
                    "include_stale": { "type": "boolean", "description": "Include diagnostics flagged stale after file edits." }
                }
            }
        }),
        json!({
            "name": "ide_get_vcs_status",
            "description": "Return normalized version-control status (branch, changed files, conflicts, diff summary) for the workspace.",
            "parameters": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "ide_get_open_buffers",
            "description": "Return the active editor file, cursor position, selection, open tabs, and dirty buffers.",
            "parameters": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "ide_get_bridge_info",
            "description": "Return honest metadata about the IDE-to-agent intelligence bridge: schema version, snapshot freshness, push event kinds, and exposed pull tool names.",
            "parameters": {
                "type": "object",
                "properties": {}
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_exec(worktree: &str, branch: &str) -> ExecutionContext {
        ExecutionContext {
            workspace_root: "/repo".to_string(),
            worktree_path: Some(worktree.to_string()),
            branch: Some(branch.to_string()),
            build_id: Some("build-104".to_string()),
            agent_id: Some("agent-a".to_string()),
            session_id: None,
        }
    }

    #[test]
    fn marks_modified_file_diagnostics_as_stale() {
        let exec = sample_exec("/repo/.worktrees/a", "anuket/task-a");
        let mut snap = IdeIntelligenceSnapshot::new(exec.clone());
        snap.diagnostics.push(NormalizedDiagnostic {
            source: "gradle".to_string(),
            severity: DiagnosticSeverity::Error,
            code: Some("COMPILATION_ERROR".to_string()),
            message: "Unresolved reference: initialize".to_string(),
            location: DiagnosticLocation {
                file: "src/main/kotlin/App.kt".to_string(),
                line: 42,
                column: 18,
                end_line: None,
                end_column: None,
            },
            build_id: Some("build-104".to_string()),
            timestamp_ms: 1000,
            stale: false,
            execution: exec,
        });

        assert_eq!(snap.fresh_error_count(), 1);
        snap.mark_file_modified("src/main/kotlin/App.kt");
        assert_eq!(snap.fresh_error_count(), 0);
        assert!(snap.diagnostics[0].stale);
    }

    #[test]
    fn isolates_parallel_execution_contexts() {
        let exec_a = sample_exec("/repo/.worktrees/a", "anuket/task-a");
        let exec_b = sample_exec("/repo/.worktrees/b", "anuket/task-b");
        let mut snap = IdeIntelligenceSnapshot::new(exec_a.clone());
        snap.record_build(BuildIntelligence {
            build_id: "b-1".to_string(),
            system: "cmake".to_string(),
            target: Some("app".to_string()),
            status: BuildStatus::Failed,
            duration_ms: Some(420),
            summary: "link error".to_string(),
            diagnostics: Vec::new(),
            timestamp_ms: 10,
            execution: exec_a.clone(),
        });
        snap.record_build(BuildIntelligence {
            build_id: "b-2".to_string(),
            system: "cmake".to_string(),
            target: Some("lib".to_string()),
            status: BuildStatus::Succeeded,
            duration_ms: Some(180),
            summary: "ok".to_string(),
            diagnostics: Vec::new(),
            timestamp_ms: 11,
            execution: exec_b,
        });

        let scoped_a = snap.for_execution(&exec_a);
        assert_eq!(scoped_a.builds.len(), 1);
        assert_eq!(scoped_a.builds[0].build_id, "b-1");
    }

    #[test]
    fn renders_bounded_prompt_context_and_schemas() {
        let exec = sample_exec("/repo", "main");
        let snap = IdeIntelligenceSnapshot::new(exec);
        let xml = snap.to_prompt_context(1024);
        assert!(xml.starts_with("<ide_intelligence>"));
        assert!(xml.ends_with("</ide_intelligence>"));
        assert_eq!(bridge_tool_schemas().len(), 8);
    }
}
