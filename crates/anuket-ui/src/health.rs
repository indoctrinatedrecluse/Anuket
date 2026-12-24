//! Workspace health engine.
//!
//! Aggregates independent live signals from the shell (scan, diagnostics, git,
//! tests, SDK toolchains, extensions, symbol index and the orchestrator task
//! board) into a deterministic score, per-category checks and a prioritised
//! "attention needed" list. Kept GPUI-independent so the scoring rules are
//! unit-testable without the desktop feature.

/// Severity of one health check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HealthStatus {
    Pass,
    Info,
    Warn,
    Critical,
    Unknown,
}

impl HealthStatus {
    pub fn label(self) -> &'static str {
        match self {
            HealthStatus::Pass => "OK",
            HealthStatus::Info => "INFO",
            HealthStatus::Warn => "ATTENTION",
            HealthStatus::Critical => "CRITICAL",
            HealthStatus::Unknown => "PENDING",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            HealthStatus::Pass => "✓",
            HealthStatus::Info => "i",
            HealthStatus::Warn => "▲",
            HealthStatus::Critical => "✕",
            HealthStatus::Unknown => "○",
        }
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, HealthStatus::Warn | HealthStatus::Critical)
    }

    /// Higher is more severe; used to sort the attention queue.
    pub fn severity_rank(self) -> u8 {
        match self {
            HealthStatus::Critical => 4,
            HealthStatus::Warn => 3,
            HealthStatus::Info => 2,
            HealthStatus::Pass => 1,
            HealthStatus::Unknown => 0,
        }
    }
}

/// Follow-up the shell can perform straight from a health check card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HealthAction {
    None,
    RescanWorkspace,
    ReviewProblems,
    OpenGitStudio,
    OpenTests,
    OpenSdkPanel,
    OpenExtensionsPanel,
    OpenSymbolGraph,
    RebuildSymbolIndex,
    OpenOrchestrator,
    OpenIntelligence,
}

impl HealthAction {
    pub fn label(self) -> &'static str {
        match self {
            HealthAction::None => "",
            HealthAction::RescanWorkspace => "Rescan workspace",
            HealthAction::ReviewProblems => "Review problems",
            HealthAction::OpenGitStudio => "Open Git Studio",
            HealthAction::OpenTests => "Open Tests",
            HealthAction::OpenSdkPanel => "Open SDK panel",
            HealthAction::OpenExtensionsPanel => "Open Extensions",
            HealthAction::OpenSymbolGraph => "Open symbol graph",
            HealthAction::RebuildSymbolIndex => "Rebuild index",
            HealthAction::OpenOrchestrator => "Open Orchestrator",
            HealthAction::OpenIntelligence => "Open Intelligence",
        }
    }

    pub fn is_actionable(self) -> bool {
        self != HealthAction::None
    }
}

/// One evaluated health check shown as a card on the Workspace Health surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheck {
    /// Stable identifier (e.g. `"diagnostics"`).
    pub id: &'static str,
    /// Card category/group label.
    pub category: &'static str,
    /// Small glyph shown in the card header.
    pub glyph: &'static str,
    pub title: String,
    pub detail: String,
    /// Short numeric summary shown as a pill, when meaningful.
    pub metric: Option<String>,
    pub status: HealthStatus,
    pub action: HealthAction,
    /// Points removed from the 100-point score by this check.
    pub deduction: u8,
}

impl HealthCheck {
    pub fn is_attention(&self) -> bool {
        self.status.needs_attention()
    }
}

/// Raw live signals consumed by [`evaluate_health`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthInput {
    // Workspace scan / project intelligence.
    pub workspace_files: usize,
    pub workspace_loc: usize,
    pub workspace_functions: usize,
    pub workspace_links: usize,
    pub workspace_unused: usize,
    pub workspace_languages: usize,

    // Diagnostics merged from the IDE handoff snapshot.
    pub diagnostic_errors: usize,
    pub diagnostic_warnings: usize,
    pub diagnostic_infos: usize,
    pub diagnostic_hints: usize,

    // Git status.
    pub git_ready: bool,
    pub git_is_repo: bool,
    pub git_branch: Option<String>,
    pub git_changed: usize,
    pub git_staged: usize,
    pub git_conflicts: usize,
    pub git_ahead: usize,
    pub git_behind: usize,
    pub git_operation: Option<String>,
    pub git_error: Option<String>,

    // Test explorer.
    pub tests_loaded: bool,
    pub tests_running: bool,
    pub tests_passed: usize,
    pub tests_failed: usize,
    pub tests_ignored: usize,
    pub tests_pending: usize,
    pub tests_error: Option<String>,

    // SDK / toolchains.
    pub sdk_toolchains: usize,
    pub sdk_manifests: usize,
    /// Missing recommended tool ids across workspace languages (unique, ordered).
    pub sdk_missing: Vec<String>,
    /// Number of workspace languages with at least one missing tool.
    pub sdk_missing_languages: usize,

    // Extensions.
    pub extensions_total: usize,
    pub extensions_enabled: usize,
    pub extension_collisions: usize,
    pub extension_override_issues: usize,

    // Symbol index.
    pub symbols_building: bool,
    pub symbols_ready: bool,
    pub symbols_error: Option<String>,
    pub symbol_count: usize,
    pub symbol_edges: usize,

    // Orchestrator task board.
    pub tasks_loaded: bool,
    pub tasks_running: bool,
    pub tasks_total: usize,
    pub tasks_succeeded: usize,
    pub tasks_failed: usize,
    pub tasks_pending: usize,
    pub tasks_error: Option<String>,
}

/// Per-status tallies across all checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HealthCounts {
    pub pass: usize,
    pub info: usize,
    pub warn: usize,
    pub critical: usize,
    pub unknown: usize,
}

impl HealthCounts {
    fn from_checks(checks: &[HealthCheck]) -> Self {
        let mut counts = Self::default();
        for check in checks {
            match check.status {
                HealthStatus::Pass => counts.pass += 1,
                HealthStatus::Info => counts.info += 1,
                HealthStatus::Warn => counts.warn += 1,
                HealthStatus::Critical => counts.critical += 1,
                HealthStatus::Unknown => counts.unknown += 1,
            }
        }
        counts
    }

    pub fn attention(&self) -> usize {
        self.warn + self.critical
    }
}

/// Evaluated workspace health snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSnapshot {
    pub score: u8,
    pub grade: &'static str,
    pub status: HealthStatus,
    pub checks: Vec<HealthCheck>,
    /// Indices into `checks`, most urgent first (only `Warn` / `Critical`).
    pub attention: Vec<usize>,
    pub counts: HealthCounts,
}

impl HealthSnapshot {
    pub fn check(&self, id: &str) -> Option<&HealthCheck> {
        self.checks.iter().find(|check| check.id == id)
    }

    pub fn attention_checks(&self) -> Vec<&HealthCheck> {
        self.attention
            .iter()
            .filter_map(|&idx| self.checks.get(idx))
            .collect()
    }

    pub fn deduction_total(&self) -> u16 {
        self.checks.iter().map(|check| check.deduction as u16).sum()
    }
}

/// Letter grade for a 0-100 health score.
pub fn health_grade(score: u8) -> &'static str {
    match score {
        90.. => "A",
        80..=89 => "B",
        70..=79 => "C",
        60..=69 => "D",
        _ => "F",
    }
}

fn workspace_check(input: &HealthInput) -> HealthCheck {
    if input.workspace_files == 0 {
        return HealthCheck {
            id: "workspace",
            category: "Workspace",
            glyph: "▤",
            title: "Workspace not scanned".to_string(),
            detail: "Rescan the workspace to index source files, functions and import links."
                .to_string(),
            metric: None,
            status: HealthStatus::Unknown,
            action: HealthAction::RescanWorkspace,
            deduction: 0,
        };
    }
    HealthCheck {
        id: "workspace",
        category: "Workspace",
        glyph: "▤",
        title: "Workspace scanned".to_string(),
        detail: format!(
            "{} function(s) and {} import link(s) across {} language(s).",
            input.workspace_functions, input.workspace_links, input.workspace_languages
        ),
        metric: Some(format!(
            "{} files · {} LOC",
            input.workspace_files, input.workspace_loc
        )),
        status: HealthStatus::Pass,
        action: HealthAction::OpenIntelligence,
        deduction: 0,
    }
}

fn dependencies_check(input: &HealthInput) -> HealthCheck {
    if input.workspace_files == 0 {
        return HealthCheck {
            id: "dependencies",
            category: "Workspace",
            glyph: "⇄",
            title: "No dependency links yet".to_string(),
            detail: "Import links are derived from the workspace scan once source files are indexed."
                .to_string(),
            metric: None,
            status: HealthStatus::Unknown,
            action: HealthAction::RescanWorkspace,
            deduction: 0,
        };
    }
    if input.workspace_unused == 0 {
        return HealthCheck {
            id: "dependencies",
            category: "Workspace",
            glyph: "⇄",
            title: "No unreferenced files".to_string(),
            detail: format!(
                "All {} indexed import link(s) point at referenced files.",
                input.workspace_links
            ),
            metric: Some("0 unused".to_string()),
            status: HealthStatus::Pass,
            action: HealthAction::OpenIntelligence,
            deduction: 0,
        };
    }
    let percent = if input.workspace_links == 0 {
        100
    } else {
        (input.workspace_unused.saturating_mul(100) / input.workspace_links).min(100)
    };
    if input.workspace_links == 0 || percent >= 25 {
        let deduction = (3 + percent as u8 / 10).clamp(4, 12);
        HealthCheck {
            id: "dependencies",
            category: "Workspace",
            glyph: "⇄",
            title: "Unused code detected".to_string(),
            detail: format!(
                "{} of {} indexed import links are unreferenced ({percent}% of links).",
                input.workspace_unused, input.workspace_links
            ),
            metric: Some(format!("{} unused", input.workspace_unused)),
            status: HealthStatus::Warn,
            action: HealthAction::OpenIntelligence,
            deduction,
        }
    } else {
        HealthCheck {
            id: "dependencies",
            category: "Workspace",
            glyph: "⇄",
            title: "Few unreferenced files".to_string(),
            detail: format!(
                "{} unreferenced file(s) among {} indexed import links.",
                input.workspace_unused, input.workspace_links
            ),
            metric: Some(format!("{} unused", input.workspace_unused)),
            status: HealthStatus::Info,
            action: HealthAction::OpenIntelligence,
            deduction: 0,
        }
    }
}

fn diagnostics_check(input: &HealthInput) -> HealthCheck {
    let metric = Some(format!(
        "{}E · {}W",
        input.diagnostic_errors, input.diagnostic_warnings
    ));
    if input.diagnostic_errors > 0 {
        let deduction = (input.diagnostic_errors.min(5) * 8) as u8;
        return HealthCheck {
            id: "diagnostics",
            category: "Diagnostics",
            glyph: "!",
            title: "Errors need attention".to_string(),
            detail: format!(
                "{} error(s) and {} warning(s) reported across open files and workspace checks.",
                input.diagnostic_errors, input.diagnostic_warnings
            ),
            metric,
            status: HealthStatus::Critical,
            action: HealthAction::ReviewProblems,
            deduction,
        };
    }
    if input.diagnostic_warnings > 0 {
        let deduction = (input.diagnostic_warnings.min(10) * 2) as u8;
        return HealthCheck {
            id: "diagnostics",
            category: "Diagnostics",
            glyph: "!",
            title: "Warnings need review".to_string(),
            detail: format!(
                "{} warning(s) reported by language servers and workspace checks.",
                input.diagnostic_warnings
            ),
            metric,
            status: HealthStatus::Warn,
            action: HealthAction::ReviewProblems,
            deduction,
        };
    }
    if input.diagnostic_infos + input.diagnostic_hints > 0 {
        return HealthCheck {
            id: "diagnostics",
            category: "Diagnostics",
            glyph: "!",
            title: "Advisory diagnostics only".to_string(),
            detail: format!(
                "No errors or warnings; {} info/hint diagnostic(s) available.",
                input.diagnostic_infos + input.diagnostic_hints
            ),
            metric,
            status: HealthStatus::Info,
            action: HealthAction::ReviewProblems,
            deduction: 0,
        };
    }
    HealthCheck {
        id: "diagnostics",
        category: "Diagnostics",
        glyph: "!",
        title: "No diagnostics".to_string(),
        detail: "No errors or warnings reported across open files.".to_string(),
        metric,
        status: HealthStatus::Pass,
        action: HealthAction::ReviewProblems,
        deduction: 0,
    }
}

fn branch_label(branch: &Option<String>) -> &str {
    branch
        .as_deref()
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
        .unwrap_or("HEAD")
}

fn sync_suffix(ahead: usize, behind: usize) -> String {
    if ahead == 0 && behind == 0 {
        String::new()
    } else {
        format!(" · {ahead} ahead / {behind} behind upstream")
    }
}

fn git_check(input: &HealthInput) -> HealthCheck {
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, action: HealthAction, deduction: u8| HealthCheck {
        id: "git",
        category: "Version Control",
        glyph: "⑂",
        title,
        detail,
        metric,
        status,
        action,
        deduction,
    };
    if !input.git_ready {
        return base(
            HealthStatus::Unknown,
            "Git status not loaded yet".to_string(),
            "Open Git Studio or refresh to inspect repository state.".to_string(),
            None,
            HealthAction::OpenGitStudio,
            0,
        );
    }
    if let Some(err) = &input.git_error {
        return base(
            HealthStatus::Warn,
            "Git unavailable".to_string(),
            err.clone(),
            Some("error".to_string()),
            HealthAction::OpenGitStudio,
            4,
        );
    }
    if !input.git_is_repo {
        return base(
            HealthStatus::Info,
            "Not a Git repository".to_string(),
            "Initialize Git to track changes, history and checkpoints.".to_string(),
            Some("no repo".to_string()),
            HealthAction::OpenGitStudio,
            0,
        );
    }
    if input.git_conflicts > 0 {
        let deduction = (20 + input.git_conflicts.min(5) as u8 * 2).min(30);
        return base(
            HealthStatus::Critical,
            "Merge conflicts present".to_string(),
            format!(
                "{} conflicted file(s) must be resolved before committing.",
                input.git_conflicts
            ),
            Some(format!("{} conflicts", input.git_conflicts)),
            HealthAction::OpenGitStudio,
            deduction,
        );
    }
    if let Some(operation) = &input.git_operation {
        let operation = operation.trim();
        if !operation.is_empty() {
            return base(
                HealthStatus::Warn,
                format!("{} in progress", capitalize(operation)),
                format!(
                    "A {operation} is in progress on {}; finish or abort it from Git Studio.",
                    branch_label(&input.git_branch)
                ),
                Some("in progress".to_string()),
                HealthAction::OpenGitStudio,
                6,
            );
        }
    }
    let sync = sync_suffix(input.git_ahead, input.git_behind);
    if input.git_changed == 0 {
        base(
            HealthStatus::Pass,
            "Clean working tree".to_string(),
            format!(
                "On branch {}{sync} with no uncommitted changes.",
                branch_label(&input.git_branch)
            ),
            Some("clean".to_string()),
            HealthAction::OpenGitStudio,
            0,
        )
    } else {
        base(
            HealthStatus::Info,
            "Uncommitted changes".to_string(),
            format!(
                "{} changed file(s) ({} staged) on {}{sync}.",
                input.git_changed,
                input.git_staged,
                branch_label(&input.git_branch)
            ),
            Some(format!("{} changed", input.git_changed)),
            HealthAction::OpenGitStudio,
            0,
        )
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn tests_check(input: &HealthInput) -> HealthCheck {
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, deduction: u8| HealthCheck {
        id: "tests",
        category: "Tests",
        glyph: "✓",
        title,
        detail,
        metric,
        status,
        action: HealthAction::OpenTests,
        deduction,
    };
    if let Some(err) = &input.tests_error {
        return base(
            HealthStatus::Warn,
            "Test discovery error".to_string(),
            err.clone(),
            Some("error".to_string()),
            6,
        );
    }
    if input.tests_running {
        return base(
            HealthStatus::Info,
            "Tests are running".to_string(),
            "A test run is in progress; pass/fail counts update when it finishes.".to_string(),
            Some("running".to_string()),
            0,
        );
    }
    if !input.tests_loaded {
        return base(
            HealthStatus::Unknown,
            "Tests not discovered yet".to_string(),
            "Open the Test Explorer to discover runners and cases.".to_string(),
            None,
            0,
        );
    }
    if input.tests_failed > 0 {
        let deduction = (input.tests_failed.min(5) * 6) as u8;
        return base(
            HealthStatus::Critical,
            format!("{} test(s) failing", input.tests_failed),
            format!(
                "{} passed · {} failed · {} ignored · {} pending across discovered runners.",
                input.tests_passed,
                input.tests_failed,
                input.tests_ignored,
                input.tests_pending
            ),
            Some(format!("{} failed", input.tests_failed)),
            deduction,
        );
    }
    let total = input.tests_passed
        + input.tests_failed
        + input.tests_ignored
        + input.tests_pending;
    if total == 0 {
        return base(
            HealthStatus::Info,
            "No tests discovered".to_string(),
            "No test cases were found for the configured runners.".to_string(),
            Some("0 cases".to_string()),
            0,
        );
    }
    if input.tests_passed > 0 && input.tests_pending == 0 {
        return base(
            HealthStatus::Pass,
            "Tests passing".to_string(),
            format!(
                "{} passed · {} ignored · 0 failed.",
                input.tests_passed, input.tests_ignored
            ),
            Some(format!("{} passed", input.tests_passed)),
            0,
        );
    }
    if input.tests_passed > 0 {
        return base(
            HealthStatus::Info,
            "Partial test results".to_string(),
            format!(
                "{} passed · {} pending — run all tests to complete the picture.",
                input.tests_passed, input.tests_pending
            ),
            Some(format!(
                "{} passed · {} pending",
                input.tests_passed, input.tests_pending
            )),
            0,
        );
    }
    base(
        HealthStatus::Info,
        "Tests discovered, not run".to_string(),
        format!("{total} case(s) discovered; run them to populate results."),
        Some(format!("{total} cases")),
        0,
    )
}

fn sdk_check(input: &HealthInput) -> HealthCheck {
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, action: HealthAction, deduction: u8| HealthCheck {
        id: "sdk",
        category: "Toolchains",
        glyph: "⚙",
        title,
        detail,
        metric,
        status,
        action,
        deduction,
    };
    if input.sdk_toolchains == 0 && input.sdk_missing.is_empty() {
        return base(
            HealthStatus::Unknown,
            "No toolchains detected yet".to_string(),
            "Run SDK detection to discover compilers, runtimes and build tools.".to_string(),
            None,
            HealthAction::OpenSdkPanel,
            0,
        );
    }
    if !input.sdk_missing.is_empty() {
        let deduction = (input.sdk_missing.len().min(6) * 3) as u8;
        let mut shown = input
            .sdk_missing
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if input.sdk_missing.len() > 4 {
            shown.push_str(", …");
        }
        let detail = if input.sdk_missing_languages > 0 {
            format!(
                "Missing for {} workspace language(s): {shown}.",
                input.sdk_missing_languages
            )
        } else {
            format!("Install or configure: {shown}.")
        };
        return base(
            HealthStatus::Warn,
            format!("{} toolchain(s) missing", input.sdk_missing.len()),
            detail,
            Some(format!(
                "{} detected · {} missing",
                input.sdk_toolchains,
                input.sdk_missing.len()
            )),
            HealthAction::OpenSdkPanel,
            deduction,
        );
    }
    base(
        HealthStatus::Pass,
        "Toolchains ready".to_string(),
        format!(
            "{} toolchain(s) and {} manifest(s) detected; no missing tools for workspace languages.",
            input.sdk_toolchains, input.sdk_manifests
        ),
        Some(format!("{} detected", input.sdk_toolchains)),
        HealthAction::OpenSdkPanel,
        0,
    )
}

fn extensions_check(input: &HealthInput) -> HealthCheck {
    let issues = input.extension_collisions + input.extension_override_issues;
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, deduction: u8| HealthCheck {
        id: "extensions",
        category: "Extensions",
        glyph: "⊞",
        title,
        detail,
        metric,
        status,
        action: HealthAction::OpenExtensionsPanel,
        deduction,
    };
    if issues > 0 {
        let deduction =
            (input.extension_collisions * 4 + input.extension_override_issues * 3).min(16) as u8;
        return base(
            HealthStatus::Warn,
            "Extension conflicts".to_string(),
            format!(
                "{} pattern collision(s) and {} override issue(s) across enabled extensions.",
                input.extension_collisions, input.extension_override_issues
            ),
            Some(format!("{issues} issue(s)")),
            deduction,
        );
    }
    if input.extensions_enabled == 0 {
        return base(
            HealthStatus::Info,
            "No extensions enabled".to_string(),
            format!(
                "{} extension(s) installed but none active.",
                input.extensions_total
            ),
            Some("0 enabled".to_string()),
            0,
        );
    }
    base(
        HealthStatus::Pass,
        "Extensions consistent".to_string(),
        format!(
            "{} of {} extension(s) enabled with no pattern collisions or override issues.",
            input.extensions_enabled, input.extensions_total
        ),
        Some(format!("{} enabled", input.extensions_enabled)),
        0,
    )
}

fn symbols_check(input: &HealthInput) -> HealthCheck {
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, action: HealthAction, deduction: u8| HealthCheck {
        id: "symbols",
        category: "Symbol Graph",
        glyph: "◇",
        title,
        detail,
        metric,
        status,
        action,
        deduction,
    };
    if input.symbols_building {
        return base(
            HealthStatus::Info,
            "Indexing workspace symbols".to_string(),
            "Symbol graph index is building in the background.".to_string(),
            Some("building".to_string()),
            HealthAction::OpenSymbolGraph,
            0,
        );
    }
    if let Some(err) = &input.symbols_error {
        return base(
            HealthStatus::Warn,
            "Symbol index failed".to_string(),
            err.clone(),
            Some("error".to_string()),
            HealthAction::RebuildSymbolIndex,
            4,
        );
    }
    if !input.symbols_ready {
        return base(
            HealthStatus::Unknown,
            "Symbol index not built".to_string(),
            "Open the Symbols tab in Project Intelligence to index workspace symbols.".to_string(),
            None,
            HealthAction::OpenSymbolGraph,
            0,
        );
    }
    if input.symbol_count == 0 {
        return base(
            HealthStatus::Info,
            "No symbols indexed".to_string(),
            "The index finished without finding callable symbols or types.".to_string(),
            Some("0 symbols".to_string()),
            HealthAction::RebuildSymbolIndex,
            0,
        );
    }
    base(
        HealthStatus::Pass,
        "Symbol graph indexed".to_string(),
        format!(
            "{} symbol(s) linked by {} call/import relation(s).",
            input.symbol_count, input.symbol_edges
        ),
        Some(format!("{} symbols", input.symbol_count)),
        HealthAction::OpenSymbolGraph,
        0,
    )
}

fn tasks_check(input: &HealthInput) -> HealthCheck {
    let base = |status: HealthStatus, title: String, detail: String, metric: Option<String>, deduction: u8| HealthCheck {
        id: "tasks",
        category: "Orchestrator",
        glyph: "▦",
        title,
        detail,
        metric,
        status,
        action: HealthAction::OpenOrchestrator,
        deduction,
    };
    if let Some(err) = &input.tasks_error {
        return base(
            HealthStatus::Warn,
            "Task board error".to_string(),
            err.clone(),
            Some("error".to_string()),
            4,
        );
    }
    if !input.tasks_loaded {
        return base(
            HealthStatus::Unknown,
            "Task board not loaded".to_string(),
            "Open Orchestrator to load .anuket/tasks.toml.".to_string(),
            None,
            0,
        );
    }
    if input.tasks_failed > 0 {
        let deduction = (input.tasks_failed.min(4) * 3) as u8;
        return base(
            HealthStatus::Warn,
            "Task run has failures".to_string(),
            format!(
                "{} task(s) failed; {} succeeded, {} pending.",
                input.tasks_failed, input.tasks_succeeded, input.tasks_pending
            ),
            Some(format!("{} failed", input.tasks_failed)),
            deduction,
        );
    }
    if input.tasks_running {
        return base(
            HealthStatus::Info,
            "Parallel run in progress".to_string(),
            format!(
                "{} succeeded · {} pending · tasks running in isolated worktrees.",
                input.tasks_succeeded, input.tasks_pending
            ),
            Some("running".to_string()),
            0,
        );
    }
    if input.tasks_total == 0 {
        return base(
            HealthStatus::Info,
            "No tasks defined".to_string(),
            "Add tasks to .anuket/tasks.toml to run worktree-isolated parallel agents."
                .to_string(),
            Some("0 tasks".to_string()),
            0,
        );
    }
    if input.tasks_succeeded == input.tasks_total {
        return base(
            HealthStatus::Pass,
            "All tasks succeeded".to_string(),
            format!(
                "{} of {} task(s) completed successfully.",
                input.tasks_succeeded, input.tasks_total
            ),
            Some(format!("{} done", input.tasks_succeeded)),
            0,
        );
    }
    if input.tasks_succeeded > 0 {
        return base(
            HealthStatus::Info,
            "Tasks partially completed".to_string(),
            format!(
                "{} of {} task(s) succeeded; {} pending.",
                input.tasks_succeeded, input.tasks_total, input.tasks_pending
            ),
            Some(format!(
                "{} / {} done",
                input.tasks_succeeded, input.tasks_total
            )),
            0,
        );
    }
    base(
        HealthStatus::Info,
        "Tasks ready to run".to_string(),
        format!(
            "{} pending task(s) loaded from the task file.",
            input.tasks_pending
        ),
        Some(format!("{} pending", input.tasks_pending)),
        0,
    )
}

/// Evaluate every check, sum deductions into a 0-100 score and rank the
/// attention queue (critical before warn, then by deduction, then stable order).
pub fn evaluate_health(input: &HealthInput) -> HealthSnapshot {
    let checks = vec![
        workspace_check(input),
        dependencies_check(input),
        diagnostics_check(input),
        git_check(input),
        tests_check(input),
        sdk_check(input),
        extensions_check(input),
        symbols_check(input),
        tasks_check(input),
    ];
    let deduction_total: u16 = checks.iter().map(|check| check.deduction as u16).sum();
    let score = 100u8.saturating_sub(deduction_total.min(100) as u8);
    let grade = health_grade(score);
    let status = if checks.iter().any(|check| check.status == HealthStatus::Critical) || score < 60
    {
        HealthStatus::Critical
    } else if checks.iter().any(|check| check.status == HealthStatus::Warn) || score < 80 {
        HealthStatus::Warn
    } else if checks.iter().any(|check| check.status == HealthStatus::Info) {
        HealthStatus::Info
    } else if checks.iter().any(|check| check.status == HealthStatus::Pass) {
        HealthStatus::Pass
    } else {
        HealthStatus::Unknown
    };
    let counts = HealthCounts::from_checks(&checks);
    let mut attention: Vec<usize> = checks
        .iter()
        .enumerate()
        .filter(|(_, check)| check.is_attention())
        .map(|(idx, _)| idx)
        .collect();
    attention.sort_by(|&a, &b| {
        checks[b]
            .status
            .severity_rank()
            .cmp(&checks[a].status.severity_rank())
            .then_with(|| checks[b].deduction.cmp(&checks[a].deduction))
            .then_with(|| a.cmp(&b))
    });
    HealthSnapshot {
        score,
        grade,
        status,
        checks,
        attention,
        counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy_input() -> HealthInput {
        HealthInput {
            workspace_files: 24,
            workspace_loc: 4200,
            workspace_functions: 180,
            workspace_links: 40,
            workspace_unused: 0,
            workspace_languages: 3,
            diagnostic_errors: 0,
            diagnostic_warnings: 0,
            diagnostic_infos: 0,
            diagnostic_hints: 0,
            git_ready: true,
            git_is_repo: true,
            git_branch: Some("main".to_string()),
            git_changed: 0,
            git_staged: 0,
            git_conflicts: 0,
            git_ahead: 0,
            git_behind: 0,
            git_operation: None,
            git_error: None,
            tests_loaded: true,
            tests_running: false,
            tests_passed: 42,
            tests_failed: 0,
            tests_ignored: 1,
            tests_pending: 0,
            tests_error: None,
            sdk_toolchains: 5,
            sdk_manifests: 2,
            sdk_missing: Vec::new(),
            sdk_missing_languages: 0,
            extensions_total: 6,
            extensions_enabled: 5,
            extension_collisions: 0,
            extension_override_issues: 0,
            symbols_building: false,
            symbols_ready: true,
            symbols_error: None,
            symbol_count: 320,
            symbol_edges: 540,
            tasks_loaded: true,
            tasks_running: false,
            tasks_total: 3,
            tasks_succeeded: 3,
            tasks_failed: 0,
            tasks_pending: 0,
            tasks_error: None,
        }
    }

    #[test]
    fn healthy_workspace_scores_perfect_and_has_no_attention() {
        let snapshot = evaluate_health(&healthy_input());
        assert_eq!(snapshot.score, 100);
        assert_eq!(snapshot.grade, "A");
        assert_eq!(snapshot.status, HealthStatus::Pass);
        assert!(snapshot.attention.is_empty());
        assert_eq!(snapshot.counts.pass, snapshot.checks.len());
        assert_eq!(snapshot.counts.attention(), 0);
        assert!(snapshot.checks.iter().all(|check| check.deduction == 0));
        assert_eq!(snapshot.check("tests").unwrap().metric.as_deref(), Some("42 passed"));
        assert!(snapshot.check("git").unwrap().detail.contains("On branch main"));
    }

    #[test]
    fn diagnostics_and_conflicts_deduct_and_sort_by_severity() {
        let mut input = healthy_input();
        input.diagnostic_errors = 3;
        input.diagnostic_warnings = 4;
        input.git_conflicts = 2;
        input.extension_collisions = 1;
        let snapshot = evaluate_health(&input);

        let diagnostics = snapshot.check("diagnostics").unwrap();
        assert_eq!(diagnostics.status, HealthStatus::Critical);
        assert_eq!(diagnostics.deduction, 24);
        assert_eq!(diagnostics.metric.as_deref(), Some("3E · 4W"));

        let git = snapshot.check("git").unwrap();
        assert_eq!(git.status, HealthStatus::Critical);
        assert_eq!(git.deduction, 24);
        assert_eq!(git.title, "Merge conflicts present");

        let extensions = snapshot.check("extensions").unwrap();
        assert_eq!(extensions.status, HealthStatus::Warn);
        assert_eq!(extensions.deduction, 4);

        assert_eq!(snapshot.score, 100 - 24 - 24 - 4);
        assert_eq!(snapshot.grade, "F");
        assert_eq!(snapshot.status, HealthStatus::Critical);
        // Both critical checks share the same deduction, so stable order wins.
        let attention: Vec<&str> = snapshot
            .attention_checks()
            .into_iter()
            .map(|check| check.id)
            .collect();
        assert_eq!(attention, vec!["diagnostics", "git", "extensions"]);
        assert_eq!(snapshot.counts.critical, 2);
        assert_eq!(snapshot.counts.warn, 1);
    }

    #[test]
    fn critical_outranks_larger_warning_deduction() {
        let mut input = healthy_input();
        input.tests_failed = 2; // 12 points, critical
        input.diagnostic_warnings = 8; // 16 points, warn
        let snapshot = evaluate_health(&input);
        let attention: Vec<&str> = snapshot
            .attention_checks()
            .into_iter()
            .map(|check| check.id)
            .collect();
        assert_eq!(attention, vec!["tests", "diagnostics"]);
        assert_eq!(snapshot.score, 100 - 12 - 16);
        assert_eq!(snapshot.status, HealthStatus::Critical);
        let tests = snapshot.check("tests").unwrap();
        assert_eq!(tests.title, "2 test(s) failing");
        assert!(tests.detail.contains("42 passed"));
    }

    #[test]
    fn defaults_are_informational_without_penalties() {
        let snapshot = evaluate_health(&HealthInput::default());
        assert_eq!(snapshot.score, 100);
        assert_eq!(snapshot.grade, "A");
        assert!(snapshot.attention.is_empty());
        assert_eq!(snapshot.check("workspace").unwrap().status, HealthStatus::Unknown);
        assert_eq!(
            snapshot.check("workspace").unwrap().action,
            HealthAction::RescanWorkspace
        );
        assert_eq!(snapshot.check("git").unwrap().status, HealthStatus::Unknown);
        assert_eq!(snapshot.check("tests").unwrap().status, HealthStatus::Unknown);
        assert_eq!(snapshot.check("sdk").unwrap().status, HealthStatus::Unknown);
        assert_eq!(snapshot.check("symbols").unwrap().status, HealthStatus::Unknown);
        assert_eq!(snapshot.check("tasks").unwrap().status, HealthStatus::Unknown);
        // Diagnostics and extensions with zero issues resolve to concrete passes/info.
        assert_eq!(snapshot.check("diagnostics").unwrap().status, HealthStatus::Pass);
        assert_eq!(snapshot.check("extensions").unwrap().status, HealthStatus::Info);
        assert_eq!(snapshot.status, HealthStatus::Info);
        assert!(snapshot.checks.iter().all(|check| check.deduction == 0));
    }

    #[test]
    fn grade_boundaries_cover_every_band() {
        assert_eq!(health_grade(100), "A");
        assert_eq!(health_grade(90), "A");
        assert_eq!(health_grade(89), "B");
        assert_eq!(health_grade(80), "B");
        assert_eq!(health_grade(79), "C");
        assert_eq!(health_grade(70), "C");
        assert_eq!(health_grade(69), "D");
        assert_eq!(health_grade(60), "D");
        assert_eq!(health_grade(59), "F");
        assert_eq!(health_grade(0), "F");
    }

    #[test]
    fn deductions_are_capped_and_floor_the_score_at_zero() {
        let mut input = healthy_input();
        input.diagnostic_errors = 20; // capped at 40
        input.tests_failed = 12; // capped at 30
        input.git_conflicts = 9; // capped at 30
        let snapshot = evaluate_health(&input);
        assert_eq!(snapshot.check("diagnostics").unwrap().deduction, 40);
        assert_eq!(snapshot.check("tests").unwrap().deduction, 30);
        assert_eq!(snapshot.check("git").unwrap().deduction, 30);
        assert_eq!(snapshot.deduction_total(), 100);
        assert_eq!(snapshot.score, 0);
        assert_eq!(snapshot.grade, "F");
        assert_eq!(snapshot.status, HealthStatus::Critical);
    }

    #[test]
    fn unused_links_warn_only_above_threshold() {
        let mut input = healthy_input();
        input.workspace_unused = 2; // 5% of 40 links -> informational
        let low = evaluate_health(&input);
        let deps = low.check("dependencies").unwrap();
        assert_eq!(deps.status, HealthStatus::Info);
        assert_eq!(deps.deduction, 0);
        assert_eq!(low.score, 100);

        input.workspace_unused = 10; // 25% of 40 -> warn (3 + 2 = 5 points)
        let high = evaluate_health(&input);
        let deps = high.check("dependencies").unwrap();
        assert_eq!(deps.status, HealthStatus::Warn);
        assert_eq!(deps.deduction, 5);
        assert_eq!(high.score, 95);
        assert_eq!(high.grade, "A");
        assert!(deps.detail.contains("25%"));
        assert_eq!(high.attention_checks().len(), 1);
    }

    #[test]
    fn missing_toolchains_and_operation_state_drive_details() {
        let mut input = healthy_input();
        input.sdk_missing = vec![
            "clippy".to_string(),
            "rustfmt".to_string(),
            "cmake".to_string(),
            "clang".to_string(),
            "gcc".to_string(),
        ];
        input.sdk_missing_languages = 2;
        input.git_operation = Some("rebase".to_string());
        input.symbols_ready = false;
        input.symbols_building = true;
        input.tests_passed = 0;
        input.tests_pending = 42;
        let snapshot = evaluate_health(&input);

        let sdk = snapshot.check("sdk").unwrap();
        assert_eq!(sdk.status, HealthStatus::Warn);
        assert_eq!(sdk.deduction, 15); // 5 * 3
        assert!(sdk.detail.contains("clippy, rustfmt, cmake, clang, …"));
        assert!(sdk.detail.contains("2 workspace language(s)"));

        let git = snapshot.check("git").unwrap();
        assert_eq!(git.status, HealthStatus::Warn);
        assert_eq!(git.deduction, 6);
        assert_eq!(git.title, "Rebase in progress");

        let symbols = snapshot.check("symbols").unwrap();
        assert_eq!(symbols.status, HealthStatus::Info);
        assert_eq!(symbols.metric.as_deref(), Some("building"));

        let tests = snapshot.check("tests").unwrap();
        assert_eq!(tests.status, HealthStatus::Info);
        assert_eq!(tests.title, "Tests discovered, not run");

        assert_eq!(snapshot.score, 100 - 15 - 6);
        let attention: Vec<&str> = snapshot
            .attention_checks()
            .into_iter()
            .map(|check| check.id)
            .collect();
        assert_eq!(attention, vec!["sdk", "git"]);
    }

    #[test]
    fn error_states_surface_warnings_with_actions() {
        let mut input = healthy_input();
        input.git_error = Some("git executable not found".to_string());
        input.tests_error = Some("no runner".to_string());
        input.symbols_ready = false;
        input.symbols_error = Some("permission denied".to_string());
        input.tasks_error = Some("invalid tasks.toml".to_string());
        let snapshot = evaluate_health(&input);
        let expect = |id: &str, deduction: u8| {
            let check = snapshot.check(id).unwrap();
            assert_eq!(check.status, HealthStatus::Warn, "{id}");
            assert_eq!(check.deduction, deduction, "{id}");
            assert!(check.action.is_actionable(), "{id}");
            assert!(!check.action.label().is_empty(), "{id}");
        };
        expect("git", 4);
        expect("tests", 6);
        expect("symbols", 4);
        expect("tasks", 4);
        assert_eq!(snapshot.score, 100 - 18);
        assert_eq!(snapshot.attention_checks().len(), 4);
        assert_eq!(
            snapshot.check("symbols").unwrap().action,
            HealthAction::RebuildSymbolIndex
        );
    }
}
