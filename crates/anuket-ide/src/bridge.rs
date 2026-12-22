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

    /// Stable correlation key independent of line shifts so diagnostics can be
    /// tracked across builds, file revisions, and subsequent fixes.
    pub fn fingerprint(&self) -> String {
        let file = self.location.file.replace('\\', "/");
        let code = self.code.as_deref().unwrap_or("");
        format!("{}|{}|{}|{}", self.source, code, file, self.message.trim())
    }
}

/// Correlation result comparing diagnostics from a previous snapshot/build
/// against the latest one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiagnosticDiff {
    pub new: Vec<NormalizedDiagnostic>,
    pub persisting: Vec<NormalizedDiagnostic>,
    pub resolved: Vec<NormalizedDiagnostic>,
}

/// Correlate diagnostics across builds or revisions using their stable
/// [`NormalizedDiagnostic::fingerprint`].
pub fn correlate_diagnostics(
    previous: &[NormalizedDiagnostic],
    current: &[NormalizedDiagnostic],
) -> DiagnosticDiff {
    use std::collections::HashSet;
    let prev_keys: HashSet<String> = previous.iter().map(NormalizedDiagnostic::fingerprint).collect();
    let curr_keys: HashSet<String> = current.iter().map(NormalizedDiagnostic::fingerprint).collect();

    let mut new = Vec::new();
    let mut persisting = Vec::new();
    for diag in current {
        if prev_keys.contains(&diag.fingerprint()) {
            persisting.push(diag.clone());
        } else {
            new.push(diag.clone());
        }
    }
    let resolved = previous
        .iter()
        .filter(|diag| !curr_keys.contains(&diag.fingerprint()))
        .cloned()
        .collect();

    DiagnosticDiff {
        new,
        persisting,
        resolved,
    }
}

/// Targeted subscription scoped to an agent's [`ExecutionContext`], preventing
/// parallel agents from receiving irrelevant workspace noise or another
/// worktree's failures.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventSubscription {
    pub execution: ExecutionContext,
    /// Optional source filter (e.g. `["cargo", "lsp"]`). Empty = all sources.
    #[serde(default)]
    pub sources: Vec<String>,
    pub min_severity: DiagnosticSeverity,
    #[serde(default)]
    pub include_stale: bool,
}

impl EventSubscription {
    pub fn for_execution(execution: ExecutionContext) -> Self {
        Self {
            execution,
            sources: Vec::new(),
            min_severity: DiagnosticSeverity::Warning,
            include_stale: false,
        }
    }

    pub fn matches_diagnostic(&self, diag: &NormalizedDiagnostic) -> bool {
        if !self.execution.matches(&diag.execution) {
            return false;
        }
        if !self.include_stale && diag.stale {
            return false;
        }
        if !self.sources.is_empty()
            && !self
                .sources
                .iter()
                .any(|src| src.eq_ignore_ascii_case(&diag.source))
        {
            return false;
        }
        severity_rank(diag.severity) >= severity_rank(self.min_severity)
    }

    pub fn matches_build(&self, build: &BuildIntelligence) -> bool {
        if !self.execution.matches(&build.execution) {
            return false;
        }
        if !self.sources.is_empty()
            && !self
                .sources
                .iter()
                .any(|src| src.eq_ignore_ascii_case(&build.system))
        {
            return false;
        }
        true
    }
}

fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Hint => 0,
        DiagnosticSeverity::Info => 1,
        DiagnosticSeverity::Warning => 2,
        DiagnosticSeverity::Error => 3,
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
    #[serde(default)]
    pub configuration: Option<String>,
    #[serde(default)]
    pub invocation: Option<String>,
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
    #[serde(default)]
    pub debug: Option<crate::dap::DapDebugState>,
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
            debug: self.debug.clone(),
        }
    }

    /// Count non-stale error diagnostics in this snapshot.
    pub fn fresh_error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| !d.stale && d.severity == DiagnosticSeverity::Error)
            .count()
    }

    /// Context-budgeted diagnostic selector for constrained model windows.
    /// Ranks fresh > stale, higher severity first, active file first, and
    /// newest first.
    pub fn select_budgeted(
        &self,
        active_file: Option<&str>,
        max_diags: usize,
    ) -> Vec<NormalizedDiagnostic> {
        let active_norm = active_file.map(|p| p.replace('\\', "/"));
        let mut ranked: Vec<&NormalizedDiagnostic> = self.diagnostics.iter().collect();
        ranked.sort_by(|a, b| {
            let a_active = active_norm
                .as_deref()
                .map(|p| a.location.file.replace('\\', "/") == p)
                .unwrap_or(false);
            let b_active = active_norm
                .as_deref()
                .map(|p| b.location.file.replace('\\', "/") == p)
                .unwrap_or(false);
            a.stale
                .cmp(&b.stale)
                .then_with(|| severity_rank(b.severity).cmp(&severity_rank(a.severity)))
                .then_with(|| b_active.cmp(&a_active))
                .then_with(|| b.timestamp_ms.cmp(&a.timestamp_ms))
        });
        ranked.into_iter().take(max_diags).cloned().collect()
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
        json!({
            "name": "ide_get_debug_state",
            "description": "Return normalized DAP debugger state (active/paused status, stop reason, threads, stack frames, variables, breakpoints) if a debug session is active.",
            "parameters": {
                "type": "object",
                "properties": {}
            }
        }),
    ]
}

/// Parse `cargo check/build --message-format=json` output into normalized diagnostics.
pub fn parse_cargo_json_diagnostics(
    output: &str,
    build_id: Option<String>,
    execution: &ExecutionContext,
) -> Vec<NormalizedDiagnostic> {
    let ts = now_ms();
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = val.get("message") else {
            continue;
        };
        let severity = match msg.get("level").and_then(Value::as_str).unwrap_or("error") {
            "error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            "help" => DiagnosticSeverity::Hint,
            _ => DiagnosticSeverity::Info,
        };
        let message = msg
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if message.is_empty() {
            continue;
        }
        let code = msg
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let span = msg
            .get("spans")
            .and_then(Value::as_array)
            .and_then(|spans| {
                spans
                    .iter()
                    .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
                    .or_else(|| spans.first())
            });
        let location = match span {
            Some(s) => DiagnosticLocation {
                file: s
                    .get("file_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                line: s.get("line_start").and_then(Value::as_u64).unwrap_or(0) as usize,
                column: s.get("column_start").and_then(Value::as_u64).unwrap_or(0) as usize,
                end_line: s
                    .get("line_end")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize),
                end_column: s
                    .get("column_end")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize),
            },
            None => DiagnosticLocation::default(),
        };
        out.push(NormalizedDiagnostic {
            source: "cargo".to_string(),
            severity,
            code,
            message,
            location,
            build_id: build_id.clone(),
            timestamp_ms: ts,
            stale: false,
            execution: execution.clone(),
        });
    }
    out
}

/// Parse CMake configuration/build errors and warnings into normalized diagnostics.
pub fn parse_cmake_diagnostics(
    output: &str,
    build_id: Option<String>,
    execution: &ExecutionContext,
) -> Vec<NormalizedDiagnostic> {
    let ts = now_ms();
    let lines: Vec<&str> = output.lines().collect();
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        let (severity, rest) = if let Some(r) = trimmed.strip_prefix("CMake Error at ") {
            (DiagnosticSeverity::Error, r)
        } else if let Some(r) = trimmed.strip_prefix("CMake Warning at ") {
            (DiagnosticSeverity::Warning, r)
        } else {
            idx += 1;
            continue;
        };
        let loc_part = rest.split(' ').next().unwrap_or("");
        let (file, line_no) = split_file_line(loc_part);
        let mut msg_lines = Vec::new();
        idx += 1;
        while idx < lines.len() {
            let next = lines[idx].trim();
            if next.is_empty()
                || next.starts_with("CMake Error")
                || next.starts_with("CMake Warning")
                || next.starts_with("Call Stack")
            {
                break;
            }
            msg_lines.push(next);
            idx += 1;
        }
        let message = if msg_lines.is_empty() {
            trimmed.to_string()
        } else {
            msg_lines.join(" ")
        };
        out.push(NormalizedDiagnostic {
            source: "cmake".to_string(),
            severity,
            code: None,
            message,
            location: DiagnosticLocation {
                file,
                line: line_no,
                column: 0,
                end_line: None,
                end_column: None,
            },
            build_id: build_id.clone(),
            timestamp_ms: ts,
            stale: false,
            execution: execution.clone(),
        });
    }
    out
}

/// Parse Gradle / Kotlin / Java compiler diagnostics into normalized diagnostics.
pub fn parse_gradle_diagnostics(
    output: &str,
    build_id: Option<String>,
    execution: &ExecutionContext,
) -> Vec<NormalizedDiagnostic> {
    let ts = now_ms();
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        // Kotlin style: `e: file:///path/App.kt:42:18 Unresolved reference: foo`
        let kotlin = trimmed
            .strip_prefix("e: ")
            .map(|r| (DiagnosticSeverity::Error, r))
            .or_else(|| {
                trimmed
                    .strip_prefix("w: ")
                    .map(|r| (DiagnosticSeverity::Warning, r))
            });
        if let Some((severity, rest)) = kotlin {
            let (loc_token, message) = rest.split_once(' ').unwrap_or((rest, rest));
            let loc_clean = loc_token.strip_prefix("file://").unwrap_or(loc_token);
            let (file, line_no, col) = split_file_line_col(loc_clean);
            out.push(NormalizedDiagnostic {
                source: "gradle".to_string(),
                severity,
                code: Some(if severity == DiagnosticSeverity::Error {
                    "COMPILATION_ERROR".to_string()
                } else {
                    "COMPILATION_WARNING".to_string()
                }),
                message: message.trim().to_string(),
                location: DiagnosticLocation {
                    file,
                    line: line_no,
                    column: col,
                    end_line: None,
                    end_column: None,
                },
                build_id: build_id.clone(),
                timestamp_ms: ts,
                stale: false,
                execution: execution.clone(),
            });
            continue;
        }
        // Javac style: `src/App.java:14: error: cannot find symbol`
        for (marker, severity) in [
            (": error: ", DiagnosticSeverity::Error),
            (": warning: ", DiagnosticSeverity::Warning),
        ] {
            if let Some((loc_part, msg)) = trimmed.split_once(marker) {
                let (file, line_no, col) = split_file_line_col(loc_part);
                out.push(NormalizedDiagnostic {
                    source: "gradle".to_string(),
                    severity,
                    code: None,
                    message: msg.trim().to_string(),
                    location: DiagnosticLocation {
                        file,
                        line: line_no,
                        column: col,
                        end_line: None,
                        end_column: None,
                    },
                    build_id: build_id.clone(),
                    timestamp_ms: ts,
                    stale: false,
                    execution: execution.clone(),
                });
                break;
            }
        }
    }
    out
}

/// Parse ESLint `--format json` output into normalized diagnostics.
pub fn parse_eslint_json_diagnostics(
    output: &str,
    build_id: Option<String>,
    execution: &ExecutionContext,
) -> Vec<NormalizedDiagnostic> {
    let ts = now_ms();
    let Ok(Value::Array(files)) = serde_json::from_str::<Value>(output.trim()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in files {
        let file = entry
            .get("filePath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(messages) = entry.get("messages").and_then(Value::as_array) else {
            continue;
        };
        for msg in messages {
            let severity = match msg.get("severity").and_then(Value::as_u64).unwrap_or(1) {
                2 => DiagnosticSeverity::Error,
                _ => DiagnosticSeverity::Warning,
            };
            let text = msg
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if text.is_empty() {
                continue;
            }
            out.push(NormalizedDiagnostic {
                source: "eslint".to_string(),
                severity,
                code: msg
                    .get("ruleId")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                message: text,
                location: DiagnosticLocation {
                    file: file.clone(),
                    line: msg.get("line").and_then(Value::as_u64).unwrap_or(0) as usize,
                    column: msg.get("column").and_then(Value::as_u64).unwrap_or(0) as usize,
                    end_line: msg
                        .get("endLine")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize),
                    end_column: msg
                        .get("endColumn")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize),
                },
                build_id: build_id.clone(),
                timestamp_ms: ts,
                stale: false,
                execution: execution.clone(),
            });
        }
    }
    out
}

fn split_file_line(input: &str) -> (String, usize) {
    let trimmed = input.trim_end_matches(':');
    if let Some((f, l)) = trimmed.rsplit_once(':') {
        if let Ok(line) = l.parse::<usize>() {
            return (f.to_string(), line);
        }
    }
    (trimmed.to_string(), 0)
}

fn split_file_line_col(input: &str) -> (String, usize, usize) {
    let trimmed = input.trim_end_matches(':');
    let parts: Vec<&str> = trimmed.rsplitn(3, ':').collect();
    if parts.len() == 3 {
        if let (Ok(col), Ok(line)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
            return (parts[2].to_string(), line, col);
        }
    }
    let (file, line) = split_file_line(trimmed);
    (file, line, 0)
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
            configuration: Some("Debug".to_string()),
            invocation: Some("cmake --build build --target app".to_string()),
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
            configuration: Some("Debug".to_string()),
            invocation: None,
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
        assert_eq!(bridge_tool_schemas().len(), 9);
    }

    #[test]
    fn parses_cargo_cmake_gradle_and_eslint_diagnostics() {
        let exec = sample_exec("/repo", "main");

        let cargo = r#"{"reason":"compiler-message","message":{"level":"error","code":{"code":"E0308"},"message":"mismatched types","spans":[{"file_name":"src/lib.rs","line_start":12,"column_start":5,"line_end":12,"column_end":10,"is_primary":true}]}}"#;
        let c_diags = parse_cargo_json_diagnostics(cargo, Some("b1".into()), &exec);
        assert_eq!(c_diags.len(), 1);
        assert_eq!(c_diags[0].source, "cargo");
        assert_eq!(c_diags[0].code.as_deref(), Some("E0308"));
        assert_eq!(c_diags[0].location.line, 12);

        let cmake = "CMake Error at CMakeLists.txt:42 (find_package):\n  Could not find OpenSSL\n";
        let cm_diags = parse_cmake_diagnostics(cmake, Some("b2".into()), &exec);
        assert_eq!(cm_diags.len(), 1);
        assert_eq!(cm_diags[0].source, "cmake");
        assert_eq!(cm_diags[0].location.file, "CMakeLists.txt");
        assert_eq!(cm_diags[0].location.line, 42);

        let gradle = "e: file:///repo/App.kt:19:7 Unresolved reference: init\n";
        let g_diags = parse_gradle_diagnostics(gradle, Some("b3".into()), &exec);
        assert_eq!(g_diags.len(), 1);
        assert_eq!(g_diags[0].source, "gradle");
        assert_eq!(g_diags[0].location.line, 19);
        assert_eq!(g_diags[0].location.column, 7);

        let eslint = r#"[{"filePath":"web/app.ts","messages":[{"ruleId":"no-unused-vars","severity":2,"message":"'x' is assigned a value","line":8,"column":7}]}]"#;
        let e_diags = parse_eslint_json_diagnostics(eslint, Some("b4".into()), &exec);
        assert_eq!(e_diags.len(), 1);
        assert_eq!(e_diags[0].source, "eslint");
        assert_eq!(e_diags[0].code.as_deref(), Some("no-unused-vars"));
        assert_eq!(e_diags[0].severity, DiagnosticSeverity::Error);
    }

    #[test]
    fn correlates_diagnostics_and_respects_subscriptions_and_budgets() {
        let exec_a = sample_exec("/repo/.worktrees/a", "anuket/task-a");
        let exec_b = sample_exec("/repo/.worktrees/b", "anuket/task-b");

        let d1 = NormalizedDiagnostic {
            source: "cargo".to_string(),
            severity: DiagnosticSeverity::Error,
            code: Some("E0308".to_string()),
            message: "mismatched types".to_string(),
            location: DiagnosticLocation {
                file: "src/a.rs".to_string(),
                line: 10,
                column: 1,
                end_line: None,
                end_column: None,
            },
            build_id: Some("b1".into()),
            timestamp_ms: 100,
            stale: false,
            execution: exec_a.clone(),
        };
        let d2 = NormalizedDiagnostic {
            location: DiagnosticLocation {
                file: "src/b.rs".to_string(),
                line: 20,
                column: 1,
                end_line: None,
                end_column: None,
            },
            execution: exec_b,
            ..d1.clone()
        };
        let d1_shifted = NormalizedDiagnostic {
            location: DiagnosticLocation {
                line: 14,
                ..d1.location.clone()
            },
            build_id: Some("b2".into()),
            ..d1.clone()
        };

        let diff = correlate_diagnostics(&[d1.clone()], &[d1_shifted.clone(), d2.clone()]);
        assert_eq!(diff.persisting.len(), 1);
        assert_eq!(diff.new.len(), 1);
        assert_eq!(diff.resolved.len(), 0);

        let sub = EventSubscription::for_execution(exec_a.clone());
        assert!(sub.matches_diagnostic(&d1_shifted));
        assert!(!sub.matches_diagnostic(&d2));

        let mut snap = IdeIntelligenceSnapshot::new(exec_a);
        let warn_stale = NormalizedDiagnostic {
            severity: DiagnosticSeverity::Warning,
            stale: true,
            ..d1.clone()
        };
        snap.diagnostics = vec![warn_stale, d2.clone(), d1_shifted];
        let budgeted = snap.select_budgeted(Some("src/a.rs"), 1);
        assert_eq!(budgeted.len(), 1);
        assert_eq!(budgeted[0].location.file, "src/a.rs");
    }
}
