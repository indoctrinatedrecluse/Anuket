//! Surface 10 — Workspace Health.
//!
//! Renders a live, aggregated view of every independent workspace signal the
//! shell already tracks: scan coverage, diagnostics, Git state, Test Explorer
//! results, SDK toolchains, extension audit, symbol-graph indexing and the
//! orchestrator task board. Scoring rules live in [`crate::health`]; this
//! module projects live shell state into a [`HealthInput`], drives refresh
//! actions and paints the score, attention queue and per-check cards.

use std::path::PathBuf;

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, KeyDownEvent, ParentElement,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, div, px, rgb,
};

use crate::health::{
    evaluate_health, HealthAction, HealthCheck, HealthInput, HealthSnapshot, HealthStatus,
};
use crate::shell::controls::{BtnTone, button, section_label};
use crate::shell::ide::IdePanel;
use crate::shell::widgets::{beacon, dot, mono_font, pill, segmented_bar, truncate, ui_font};
use crate::shell::Shell;
use crate::theme;
use crate::{ShellCommand, Surface};

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

pub(crate) struct HealthState {
    pub(crate) scroll: ScrollHandle,
    /// Short-lived confirmation line shown after an explicit refresh/action.
    pub(crate) flash: Option<String>,
    /// Unix millisecond timestamp of the last explicit refresh (if any).
    pub(crate) last_refresh_ms: Option<u64>,
}

impl HealthState {
    pub(crate) fn new() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            flash: None,
            last_refresh_ms: None,
        }
    }
}

fn status_palette(status: HealthStatus) -> (u32, u32, u32) {
    match status {
        HealthStatus::Pass => (theme::green(), theme::green_soft(), theme::green_border()),
        HealthStatus::Info => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        HealthStatus::Warn => (theme::amber(), theme::amber_soft(), theme::amber_border()),
        HealthStatus::Critical => (theme::red(), theme::red_soft(), theme::red_border()),
        HealthStatus::Unknown => (theme::text_muted(), theme::bg_input(), theme::border()),
    }
}

fn grade_color(score: u8) -> u32 {
    if score >= 80 {
        theme::green()
    } else if score >= 60 {
        theme::amber()
    } else {
        theme::red()
    }
}

/// Map a scan display language name ("Rust", "TypeScript", …) to the lowercase
/// language id used by `SdkSnapshot::recommendation`.
fn sdk_language_id(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Some("rust"),
        "typescript" | "ts" | "tsx" => Some("typescript"),
        "javascript" | "js" | "jsx" => Some("javascript"),
        "python" | "py" => Some("python"),
        "go" | "golang" => Some("go"),
        "swift" => Some("swift"),
        "java" => Some("java"),
        "kotlin" | "kt" => Some("kotlin"),
        "c" => Some("c"),
        "c++" | "cpp" | "cxx" => Some("cpp"),
        "c#" | "csharp" => Some("csharp"),
        "shell" | "bash" | "sh" => Some("shell"),
        "powershell" | "ps1" => Some("powershell"),
        "ruby" => Some("ruby"),
        "php" => Some("php"),
        "dart" => Some("dart"),
        "haskell" => Some("haskell"),
        "solidity" => Some("solidity"),
        "protobuf" | "proto" => Some("protobuf"),
        "hcl" | "terraform" => Some("hcl"),
        _ => None,
    }
}

fn format_clock(ms: u64) -> String {
    let secs = ms / 1000;
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", day / 3600, (day % 3600) / 60, day % 60)
}

// ---------------------------------------------------------------------------
// Shell actions / input handling
// ---------------------------------------------------------------------------

impl Shell {
    /// Project every live shell signal into the health engine's input struct.
    pub(crate) fn health_input(&self) -> HealthInput {
        let scan = &self.model.scan;
        let diagnostics = self.model.ide_handoff.diagnostic_counts();

        let git_ready = self.git.ready && self.git.loaded_root == self.model.project_root;
        let git_status = &self.git.status;
        let git_changed = git_status.entries.len();
        let git_staged = git_status
            .entries
            .iter()
            .filter(|entry| entry.staged())
            .count();
        let git_conflicts = git_status
            .entries
            .iter()
            .filter(|entry| entry.conflicted)
            .count();

        let tests = &self.model.test_explorer;
        let tests_passed = tests.count("passed");
        let tests_failed = tests.count("failed");
        let tests_ignored = tests.count("ignored");
        let tests_pending = tests.count("pending") + tests.count("running");

        let sdk = &self.model.sdk;
        let mut sdk_missing: Vec<String> = Vec::new();
        let mut sdk_missing_languages = 0usize;
        for language in &scan.languages {
            let Some(id) = sdk_language_id(&language.name) else {
                continue;
            };
            let (_, missing) = sdk.recommendation(id);
            if missing.is_empty() {
                continue;
            }
            sdk_missing_languages += 1;
            for tool in missing {
                if !sdk_missing.contains(&tool) {
                    sdk_missing.push(tool);
                }
            }
        }

        let catalog = self.model.extensions.catalog();
        let extensions_total = catalog.len();
        let extensions_enabled = catalog
            .iter()
            .filter(|def| self.model.extensions.is_enabled(&def.id))
            .count();
        let audit = self.model.extensions.audit_conflicts();

        let (symbol_count, symbol_edges) = match &self.symbol_graph.index {
            Some(index) => (index.symbols.len(), index.edges.len()),
            None => (0, 0),
        };

        let board = &self.model.task_board;

        HealthInput {
            workspace_files: scan.total_files,
            workspace_loc: scan.total_loc,
            workspace_functions: scan.functions,
            workspace_links: scan.links,
            workspace_unused: scan.unused,
            workspace_languages: scan.languages.len(),
            diagnostic_errors: diagnostics.errors,
            diagnostic_warnings: diagnostics.warnings,
            diagnostic_infos: diagnostics.infos,
            diagnostic_hints: diagnostics.hints,
            git_ready,
            git_is_repo: self.git.is_repo,
            git_branch: git_status.branch.clone(),
            git_changed,
            git_staged,
            git_conflicts,
            git_ahead: git_status.ahead,
            git_behind: git_status.behind,
            git_operation: git_status.operation.clone(),
            git_error: self
                .git
                .error
                .clone()
                .or_else(|| self.git.status_error.clone()),
            tests_loaded: tests.loaded,
            tests_running: tests.running,
            tests_passed,
            tests_failed,
            tests_ignored,
            tests_pending,
            tests_error: tests.error.clone().or_else(|| self.tests.error.clone()),
            sdk_toolchains: sdk.toolchains.len(),
            sdk_manifests: sdk.manifests.len(),
            sdk_missing,
            sdk_missing_languages,
            extensions_total,
            extensions_enabled,
            extension_collisions: audit.collisions.len(),
            extension_override_issues: audit.override_issues.len(),
            symbols_building: self.symbol_graph.building,
            symbols_ready: self.symbol_graph.index.is_some(),
            symbols_error: self.symbol_graph.error.clone(),
            symbol_count,
            symbol_edges,
            tasks_loaded: board.loaded,
            tasks_running: board.running,
            tasks_total: board.total(),
            tasks_succeeded: board.count("succeeded"),
            tasks_failed: board.count("failed"),
            tasks_pending: board.count("pending"),
            tasks_error: board
                .load_error
                .clone()
                .or_else(|| self.orchestrator.error.clone()),
        }
    }

    /// Called when entering the Workspace Health surface: kick off any lazy
    /// background producers so every signal has live data to evaluate.
    pub(crate) fn prepare_health_surface(&mut self, cx: &mut Context<Self>) {
        self.symbol_graph_ensure_index(cx);
        self.prepare_git_surface(cx);
        self.prepare_tests_surface(cx);
        self.prepare_orchestrator_surface(cx);
    }

    /// Re-run every synchronous probe and dispatch the async producers, then
    /// recompute the health snapshot from fresh data.
    pub(crate) fn health_refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_workspace();
        let root = PathBuf::from(&self.model.project_root);
        self.model.sdk = anuket_ide::sdk::detect(&root);
        self.ide_sync_extensions();
        self.ide_refresh_tab_resolutions(cx);
        self.git_refresh_all(cx);
        self.symbol_graph_rebuild(cx);
        if self.controller.is_some() {
            if !self.model.test_explorer.running {
                self.controller_dispatch(ShellCommand::RefreshTests, "Rediscovering tests…", cx);
            }
            if !self.model.task_board.running {
                self.controller_dispatch(
                    ShellCommand::RefreshTaskBoard,
                    "Reloading task board…",
                    cx,
                );
            }
        }
        self.health.last_refresh_ms = Some(anuket_ide::sdk::now_ms().max(0) as u64);
        self.health.flash = Some("Refreshed workspace health from live sources".to_string());
        cx.notify();
    }

    /// Execute the follow-up associated with a check card or attention row.
    pub(crate) fn health_apply_action(&mut self, action: HealthAction, cx: &mut Context<Self>) {
        match action {
            HealthAction::None => {}
            HealthAction::RescanWorkspace => {
                self.refresh_workspace();
                self.ide_sync_extensions();
                self.ide_refresh_tab_resolutions(cx);
                self.health.last_refresh_ms = Some(anuket_ide::sdk::now_ms().max(0) as u64);
                self.health.flash = Some(format!(
                    "Workspace rescanned · {} file(s) indexed",
                    self.model.scan.total_files
                ));
                cx.notify();
            }
            HealthAction::ReviewProblems => self.ide_focus_panel(IdePanel::Problems, cx),
            HealthAction::OpenGitStudio => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
            }
            HealthAction::OpenTests => {
                self.switch_surface_with_handoff(Surface::TestExplorer, cx);
            }
            HealthAction::OpenSdkPanel => self.ide_focus_panel(IdePanel::Sdk, cx),
            HealthAction::OpenExtensionsPanel => {
                self.ide_focus_panel(IdePanel::Extensions, cx);
            }
            HealthAction::OpenSymbolGraph => {
                self.switch_surface_with_handoff(Surface::ProjectIntelligence, cx);
                self.intelligence_view = 4;
                self.symbol_graph_ensure_index(cx);
                cx.notify();
            }
            HealthAction::RebuildSymbolIndex => {
                self.switch_surface_with_handoff(Surface::ProjectIntelligence, cx);
                self.intelligence_view = 4;
                self.symbol_graph_rebuild(cx);
            }
            HealthAction::OpenOrchestrator => {
                self.switch_surface_with_handoff(Surface::TaskBoard, cx);
            }
            HealthAction::OpenIntelligence => {
                self.switch_surface_with_handoff(Surface::ProjectIntelligence, cx);
            }
        }
    }

    /// Route surface-level key presses. Returns true when the key was handled.
    pub(crate) fn handle_health_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return false;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform {
            return match key {
                "r" => {
                    self.health_refresh(cx);
                    true
                }
                _ => false,
            };
        }
        if mods.alt {
            return false;
        }
        match key {
            "r" | "f5" => {
                self.health_refresh(cx);
                true
            }
            "escape" => {
                if self.health.flash.is_some() {
                    self.health.flash = None;
                    cx.notify();
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    pub(crate) fn render_health_surface(&self, cx: &mut Context<Self>) -> Div {
        let input = self.health_input();
        let snapshot = evaluate_health(&input);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg_deep()))
            .text_color(rgb(theme::text()))
            .font_family(ui_font())
            .child(self.health_header(&snapshot, cx))
            .child(self.health_body(&snapshot, cx))
    }

    fn health_header(&self, snapshot: &HealthSnapshot, cx: &mut Context<Self>) -> Div {
        let (status_fg, status_bg, status_border) = status_palette(snapshot.status);
        let subtitle = "Live aggregation across scan, diagnostics, Git, tests, SDK, extensions, symbol index and orchestrator";
        let mut meta: Vec<String> = Vec::new();
        if !self.model.project_name.trim().is_empty() {
            meta.push(self.model.project_name.clone());
        }
        match self.health.last_refresh_ms {
            Some(ms) => meta.push(format!("last refresh {}", format_clock(ms))),
            None => meta.push("auto-evaluated from live shell state".to_string()),
        }
        meta.push(format!(
            "{} checks · {} need attention",
            snapshot.checks.len(),
            snapshot.counts.attention()
        ));
        let meta_line = meta.join(" · ");
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .py_3()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(beacon(status_fg, 7.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text()))
                                    .child("WORKSPACE HEALTH · LIVE SIGNALS"),
                            )
                            .child(pill(
                                snapshot.status.label(),
                                status_fg,
                                status_bg,
                                status_border,
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(subtitle),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .child(meta_line),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py(px(3.))
                            .rounded_sm()
                            .bg(rgb(theme::bg_input()))
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text_dim()))
                                    .child("GRADE"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .font_family(mono_font())
                                    .text_color(rgb(grade_color(snapshot.score)))
                                    .child(format!("{} · {}/100", snapshot.grade, snapshot.score)),
                            ),
                    )
                    .child(
                        button("health-refresh-btn", "⟳ Refresh all", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.health_refresh(cx);
                            }),
                        ),
                    ),
            )
    }

    fn health_body(&self, snapshot: &HealthSnapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("health-scroll")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.health.scroll)
            .p_4()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap_3()
                    .child(self.health_score_card(snapshot))
                    .child(self.health_overview_side(snapshot)),
            )
            .child(self.health_attention_card(snapshot, cx))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .mt_1()
                    .child(section_label("ALL HEALTH CHECKS"))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .child(format!(
                                "{} checks · {} OK · {} attention · {} pending",
                                snapshot.checks.len(),
                                snapshot.counts.pass,
                                snapshot.counts.attention(),
                                snapshot.counts.unknown
                            )),
                    ),
            )
            .child(self.health_checks_grid(snapshot, cx))
            .child(health_footer())
    }

    fn health_score_card(&self, snapshot: &HealthSnapshot) -> Div {
        let color = grade_color(snapshot.score);
        let (status_fg, status_bg, status_border) = status_palette(snapshot.status);
        let deduction = snapshot.deduction_total();
        div()
            .w(px(270.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(if snapshot.status.needs_attention() {
                status_border
            } else {
                theme::border()
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_label("HEALTH SCORE"))
                    .child(pill(snapshot.status.label(), status_fg, status_bg, status_border)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(40.))
                            .line_height(px(42.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(snapshot.grade.to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .pb(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::text()))
                                    .child(format!("{}/100", snapshot.score)),
                            )
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text_dim()))
                                    .child("AGGREGATED SCORE"),
                            ),
                    ),
            )
            .child(segmented_bar(
                snapshot.score,
                20,
                222.0,
                7.0,
                color,
                theme::bg_input(),
            ))
            .child(
                div()
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .text_color(rgb(theme::text_muted()))
                    .child(if deduction == 0 {
                        "No point deductions across evaluated checks.".to_string()
                    } else {
                        format!(
                            "-{deduction} pts from {} check(s) needing attention.",
                            snapshot.counts.attention()
                        )
                    }),
            )
    }

    fn health_overview_side(&self, snapshot: &HealthSnapshot) -> Div {
        let cards = [
            ("OK", snapshot.counts.pass, HealthStatus::Pass),
            ("INFO", snapshot.counts.info, HealthStatus::Info),
            ("ATTENTION", snapshot.counts.warn, HealthStatus::Warn),
            ("CRITICAL", snapshot.counts.critical, HealthStatus::Critical),
            ("PENDING", snapshot.counts.unknown, HealthStatus::Unknown),
        ];
        let mut counts = div().flex().flex_row().gap_2().flex_1();
        for (label, count, status) in cards {
            let (fg, _, border) = status_palette(status);
            counts = counts.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(if count > 0 && status.needs_attention() {
                        border
                    } else {
                        theme::border()
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(dot(fg, 6.))
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text_dim()))
                                    .whitespace_nowrap()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(22.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .font_family(mono_font())
                            .text_color(rgb(if count > 0 {
                                fg
                            } else {
                                theme::text_dim()
                            }))
                            .child(count.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_muted()))
                            .whitespace_nowrap()
                            .child(match status {
                                HealthStatus::Pass => "checks passing",
                                HealthStatus::Info => "informational",
                                HealthStatus::Warn => "need review",
                                HealthStatus::Critical => "blocking issues",
                                HealthStatus::Unknown => "awaiting data",
                            }),
                    ),
            );
        }
        let mut side = div().flex().flex_col().gap_2().flex_1().min_w_0().child(counts);
        if let Some(flash) = &self.health.flash {
            side = side.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(theme::green_soft()))
                    .border_1()
                    .border_color(rgb(theme::green_border()))
                    .child(dot(theme::green(), 6.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::green()))
                            .child(flash.clone()),
                    ),
            );
        }
        side.child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_md()
                .bg(rgb(theme::bg_panel()))
                .border_1()
                .border_color(rgb(theme::border()))
                .child(section_label("WHAT THIS SURFACE READS"))
                .child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(15.))
                        .text_color(rgb(theme::text_muted()))
                        .child("Workspace scan (files, LOC, functions, import links, unused code), IDE diagnostics, Git status and operation state, Test Explorer results, SDK toolchain recommendations for workspace languages, extension conflict audit, symbol graph index coverage and the Orchestrator task board. Every card below is computed live from those sources — use a card's action to jump straight to the fix."),
                ),
        )
    }

    fn health_attention_card(&self, snapshot: &HealthSnapshot, cx: &mut Context<Self>) -> Div {
        let attention = snapshot.attention_checks();
        let has_critical = attention
            .iter()
            .any(|check| check.status == HealthStatus::Critical);
        let mut card = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(if attention.is_empty() {
                theme::border()
            } else if has_critical {
                theme::red_border()
            } else {
                theme::amber_border()
            }));
        let header_label = if attention.is_empty() {
            "ATTENTION NEEDED".to_string()
        } else {
            format!("ATTENTION NEEDED · {} CHECK(S)", attention.len())
        };
        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_label(header_label))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_dim()))
                        .child("Sorted by severity, then point impact"),
                ),
        );
        if attention.is_empty() {
            return card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(theme::green_soft()))
                    .border_1()
                    .border_color(rgb(theme::green_border()))
                    .child(dot(theme::green(), 7.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::green()))
                            .child("Nothing needs attention — every evaluated check is OK, informational or awaiting data."),
                    ),
            );
        }
        for check in attention {
            let (fg, bg, border) = status_palette(check.status);
            let action = check.action;
            let tone = match check.status {
                HealthStatus::Critical => BtnTone::Danger,
                HealthStatus::Warn => BtnTone::Warn,
                _ => BtnTone::Ghost,
            };
            let mut trailing = div().flex_none().flex().flex_col().items_end().gap_1().child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(fg))
                    .child(format!("-{} pts", check.deduction)),
            );
            if action.is_actionable() {
                trailing = trailing.child(
                    button(
                        format!("health-attention-{}", check.id),
                        action.label(),
                        tone,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.health_apply_action(action, cx);
                    })),
                );
            }
            card = card.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_card()))
                    .border_1()
                    .border_color(rgb(border))
                    .child(
                        div()
                            .flex_none()
                            .w(px(22.))
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(bg))
                            .border_1()
                            .border_color(rgb(border))
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(fg))
                            .child(check.glyph),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::text()))
                                            .child(truncate(&check.title, 64)),
                                    )
                                    .child(pill(
                                        check.category,
                                        theme::text_muted(),
                                        theme::bg_input(),
                                        theme::border(),
                                    ))
                                    .child(pill(check.status.label(), fg, bg, border)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::text_muted()))
                                    .child(truncate(&check.detail, 160)),
                            ),
                    )
                    .child(trailing),
            );
        }
        card
    }

    fn health_checks_grid(&self, snapshot: &HealthSnapshot, cx: &mut Context<Self>) -> Div {
        let mut grid = div().flex_none().grid().grid_cols(3).gap_3();
        for check in &snapshot.checks {
            grid = grid.child(self.health_check_card(check, cx));
        }
        grid
    }

    fn health_check_card(&self, check: &HealthCheck, cx: &mut Context<Self>) -> Div {
        let (fg, bg, border) = status_palette(check.status);
        let action = check.action;
        let tone = match check.status {
            HealthStatus::Critical => BtnTone::Danger,
            HealthStatus::Warn => BtnTone::Warn,
            _ => BtnTone::Ghost,
        };
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(if check.status.needs_attention() {
                border
            } else {
                theme::border()
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(20.))
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(bg))
                                    .border_1()
                                    .border_color(rgb(border))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(fg))
                                    .child(check.glyph),
                            )
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text_dim()))
                                    .whitespace_nowrap()
                                    .child(check.category.to_uppercase()),
                            ),
                    )
                    .child(pill(check.status.label(), fg, bg, border)),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text()))
                    .child(check.title.clone()),
            );
        if let Some(metric) = &check.metric {
            card = card.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if check.status.needs_attention() {
                        fg
                    } else {
                        theme::text_soft()
                    }))
                    .child(metric.clone()),
            );
        }
        card = card.child(
            div()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(rgb(theme::text_muted()))
                .child(check.detail.clone()),
        );
        let mut footer = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .mt_1()
            .child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(if check.deduction > 0 {
                        fg
                    } else {
                        theme::text_dim()
                    }))
                    .child(if check.deduction > 0 {
                        format!("-{} pts", check.deduction)
                    } else {
                        "0 pts".to_string()
                    }),
            );
        if action.is_actionable() {
            footer = footer.child(
                button(format!("health-action-{}", check.id), action.label(), tone).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.health_apply_action(action, cx);
                    }),
                ),
            );
        }
        card.child(footer)
    }
}

fn health_footer() -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_1()
        .pb_2()
        .child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::text_dim()))
                .child("R / F5 refresh all · Ctrl+R refresh · Esc dismiss flash · card actions open the owning surface or rerun the underlying probe."),
        )
}
