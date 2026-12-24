//! Surface 9 — Test Explorer.
//!
//! Renders statically discovered test cases grouped by runner and suite with
//! live per-case pass/fail statuses, targeted Run buttons (all, one runner or
//! one case) and the raw console output of the most recent runner invocation.

use std::collections::HashSet;

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, KeyDownEvent, ParentElement,
    ScrollHandle, StatefulInteractiveElement, Styled, div, px, rgb,
};

use crate::shell::controls::{BtnTone, button, chip, section_label};
use crate::shell::widgets::{dot, mono_font, pill, truncate, ui_font};
use crate::shell::Shell;
use crate::theme;
use crate::{ShellCommand, TestCaseView, TestExplorerView, TestRunSelector, TestRunnerView};

/// Maximum number of console lines rendered at once (newest lines kept).
const MAX_CONSOLE_LINES: usize = 400;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TestsFilter {
    #[default]
    All,
    Failed,
    Passed,
    Pending,
}

impl TestsFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Failed => "Failed",
            Self::Passed => "Passed",
            Self::Pending => "Pending",
        }
    }

    fn matches(self, case: &TestCaseView) -> bool {
        match self {
            Self::All => true,
            Self::Failed => case.status == "failed",
            Self::Passed => case.status == "passed",
            Self::Pending => matches!(case.status.as_str(), "pending" | "running"),
        }
    }
}

pub(crate) struct TestsState {
    /// Currently inspected case id.
    pub(crate) selected_case: Option<String>,
    /// Runner whose console output is shown on the right.
    pub(crate) selected_runner: Option<String>,
    pub(crate) filter: TestsFilter,
    pub(crate) show_output: bool,
    /// Runner sections collapsed by name.
    pub(crate) collapsed: HashSet<String>,
    pub(crate) error: Option<String>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) output_scroll: ScrollHandle,
}

impl TestsState {
    pub(crate) fn new() -> Self {
        Self {
            selected_case: None,
            selected_runner: None,
            filter: TestsFilter::All,
            show_output: true,
            collapsed: HashSet::new(),
            error: None,
            scroll: ScrollHandle::new(),
            output_scroll: ScrollHandle::new(),
        }
    }
}

fn status_palette(status: &str) -> (u32, u32, u32, &'static str, &'static str) {
    match status {
        "passed" => (
            theme::green(),
            theme::green_soft(),
            theme::green_border(),
            "PASSED",
            "✓",
        ),
        "failed" => (theme::red(), theme::red_soft(), theme::red_border(), "FAILED", "✕"),
        "ignored" => (
            theme::text_muted(),
            theme::bg_input(),
            theme::border(),
            "IGNORED",
            "⊘",
        ),
        "running" => (theme::blue(), theme::blue_soft(), theme::border_strong(), "RUNNING", "◌"),
        _ => (
            theme::text_soft(),
            theme::bg_input(),
            theme::border(),
            "PENDING",
            "○",
        ),
    }
}

fn runner_status_palette(runner: &TestRunnerView) -> (u32, u32, u32, &'static str) {
    if runner.running {
        let (fg, bg, border, label, _) = status_palette("running");
        return (fg, bg, border, label);
    }
    match runner.success {
        Some(true) => {
            let (fg, bg, border, label, _) = status_palette("passed");
            (fg, bg, border, label)
        }
        Some(false) => {
            let (fg, bg, border, label, _) = status_palette("failed");
            (fg, bg, border, label)
        }
        None => {
            let (fg, bg, border, label, _) = status_palette("pending");
            (fg, bg, border, label)
        }
    }
}

/// Tail-bounded rendering of runner console output so huge logs stay fast.
fn console_display(output: &str) -> String {
    let trimmed = output.trim_end();
    if trimmed.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() <= MAX_CONSOLE_LINES {
        return trimmed.to_string();
    }
    let omitted = lines.len() - MAX_CONSOLE_LINES;
    format!(
        "… {omitted} earlier line(s) hidden …\n{}",
        lines[lines.len() - MAX_CONSOLE_LINES..].join("\n")
    )
}

// ---------------------------------------------------------------------------
// Shell actions / input handling
// ---------------------------------------------------------------------------

impl Shell {
    /// Called when entering the Tests surface: lazily run the initial
    /// discovery scan the first time the surface is opened.
    pub(crate) fn prepare_tests_surface(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_some()
            && !self.model.test_explorer.loaded
            && !self.model.test_explorer.running
        {
            self.controller_dispatch(ShellCommand::RefreshTests, "Discovering tests…", cx);
        }
    }

    pub(crate) fn tests_refresh(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            self.tests.error =
                Some("Test discovery needs the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        if self.model.test_explorer.running {
            self.tests.error =
                Some("A test run is in progress; cancel it before rediscovering.".to_string());
            cx.notify();
            return;
        }
        self.tests.error = None;
        self.controller_dispatch(ShellCommand::RefreshTests, "Rediscovering tests…", cx);
    }

    fn tests_dispatch_run(
        &mut self,
        selector: TestRunSelector,
        status: &str,
        cx: &mut Context<Self>,
    ) {
        if self.controller.is_none() {
            self.tests.error =
                Some("Test runs need the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        if self.model.test_explorer.running {
            self.tests.error = Some("A test run is already in progress.".to_string());
            cx.notify();
            return;
        }
        self.tests.error = None;
        self.controller_dispatch(ShellCommand::RunTests(selector), status, cx);
    }

    pub(crate) fn tests_run_all(&mut self, cx: &mut Context<Self>) {
        self.tests_dispatch_run(TestRunSelector::All, "Running all tests…", cx);
    }

    pub(crate) fn tests_run_runner(&mut self, runner: &str, cx: &mut Context<Self>) {
        let name = runner.to_string();
        self.tests.selected_runner = Some(name.clone());
        self.tests_dispatch_run(
            TestRunSelector::Runner(name.clone()),
            &format!("Running {name}…"),
            cx,
        );
    }

    pub(crate) fn tests_run_case(&mut self, id: &str, cx: &mut Context<Self>) {
        let case = self.model.test_explorer.case(id).cloned();
        if let Some(case) = &case {
            self.tests.selected_case = Some(case.id.clone());
            self.tests.selected_runner = Some(case.runner.clone());
        }
        let label = case
            .as_ref()
            .map(|case| format!("Running {}…", case.name))
            .unwrap_or_else(|| "Running test case…".to_string());
        self.tests_dispatch_run(TestRunSelector::Case(id.to_string()), &label, cx);
    }

    pub(crate) fn tests_cancel(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            self.tests.error =
                Some("Test runs need the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        self.tests.error = None;
        self.controller_dispatch(ShellCommand::CancelTests, "Cancelling test run…", cx);
    }

    pub(crate) fn tests_select_case(&mut self, id: &str, cx: &mut Context<Self>) {
        self.tests.selected_case = Some(id.to_string());
        if let Some(case) = self.model.test_explorer.case(id) {
            self.tests.selected_runner = Some(case.runner.clone());
        }
        self.tests.error = None;
        cx.notify();
    }

    pub(crate) fn tests_set_filter(&mut self, filter: TestsFilter, cx: &mut Context<Self>) {
        self.tests.filter = filter;
        cx.notify();
    }

    fn tests_toggle_runner(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.tests.collapsed.remove(name) {
            self.tests.collapsed.insert(name.to_string());
        }
        cx.notify();
    }

    fn tests_toggle_output(&mut self, cx: &mut Context<Self>) {
        self.tests.show_output = !self.tests.show_output;
        cx.notify();
    }

    pub(crate) fn tests_open_case(&mut self, case: &TestCaseView, cx: &mut Context<Self>) {
        let Some(file) = case.file.as_deref() else {
            self.tests.error = Some(format!("No source file recorded for '{}'.", case.name));
            cx.notify();
            return;
        };
        let line = case.line.map(|line| line as usize);
        if self.ide_open_file(file, line, true, cx) {
            self.tests.error = None;
            self.switch_surface_with_handoff(crate::Surface::Ide, cx);
        } else {
            self.tests.error = Some(format!("Could not open {file}."));
            cx.notify();
        }
    }

    /// Cases in display order (runner sections, then suite, then discovery
    /// order), limited to the current filter and expanded runners.
    fn tests_ordered_cases<'a>(&self, view: &'a TestExplorerView) -> Vec<&'a TestCaseView> {
        let mut out: Vec<&TestCaseView> = Vec::new();
        let mut known: HashSet<&str> = HashSet::new();
        for runner in &view.runners {
            known.insert(runner.name.as_str());
            if self.tests.collapsed.contains(&runner.name) {
                continue;
            }
            let mut cases: Vec<&TestCaseView> = view
                .cases
                .iter()
                .filter(|case| case.runner == runner.name && self.tests.filter.matches(case))
                .collect();
            cases.sort_by(|a, b| a.suite.cmp(&b.suite));
            out.extend(cases);
        }
        for case in &view.cases {
            if !known.contains(case.runner.as_str()) && self.tests.filter.matches(case) {
                out.push(case);
            }
        }
        out
    }

    fn tests_move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible: Vec<String> = {
            let view = &self.model.test_explorer;
            self.tests_ordered_cases(view)
                .into_iter()
                .map(|case| case.id.clone())
                .collect()
        };
        if visible.is_empty() {
            return;
        }
        let current = self
            .tests
            .selected_case
            .as_ref()
            .and_then(|id| visible.iter().position(|entry| entry == id));
        let len = visible.len() as isize;
        let next = match current {
            Some(index) => ((index as isize + delta) % len + len) % len,
            None if delta >= 0 => 0,
            None => len - 1,
        } as usize;
        let id = visible[next].clone();
        self.tests_select_case(&id, cx);
    }

    /// Route surface-level key presses. Returns true when the key was handled.
    pub(crate) fn handle_tests_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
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
                    self.tests_refresh(cx);
                    true
                }
                _ => false,
            };
        }
        if mods.alt {
            return false;
        }
        match key {
            "escape" => {
                if self.tests.selected_case.is_some() || self.tests.error.is_some() {
                    self.tests.selected_case = None;
                    self.tests.error = None;
                    cx.notify();
                    true
                } else {
                    false
                }
            }
            "f5" => {
                self.tests_refresh(cx);
                true
            }
            "enter" => {
                if let Some(id) = self.tests.selected_case.clone() {
                    self.tests_run_case(&id, cx);
                    true
                } else {
                    false
                }
            }
            "r" => {
                if let Some(id) = self.tests.selected_case.clone() {
                    self.tests_run_case(&id, cx);
                } else {
                    self.tests_run_all(cx);
                }
                true
            }
            "a" => {
                self.tests_run_all(cx);
                true
            }
            "c" => {
                self.tests_cancel(cx);
                true
            }
            "o" => {
                self.tests_toggle_output(cx);
                true
            }
            "up" => {
                self.tests_move_selection(-1, cx);
                true
            }
            "down" => {
                self.tests_move_selection(1, cx);
                true
            }
            _ => false,
        }
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    pub(crate) fn render_tests_surface(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg_deep()))
            .text_color(rgb(theme::text()))
            .font_family(ui_font())
            .child(self.tests_header(cx))
            .child(self.tests_body(cx))
    }

    fn tests_header(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.model.test_explorer;
        let running = view.running;
        let mut controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                button("tests-refresh-btn", "⟳ Refresh", BtnTone::Ghost).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.tests_refresh(cx);
                    }),
                ),
            );
        if running {
            controls = controls.child(
                button("tests-cancel-btn", "■ Cancel", BtnTone::Danger).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.tests_cancel(cx);
                    }),
                ),
            );
        } else {
            controls = controls.child(
                button("tests-run-all-btn", "▶ Run all", BtnTone::Primary).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.tests_run_all(cx);
                    }),
                ),
            );
        }
        if let Some(elapsed) = view.elapsed_ms {
            controls = controls.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{:.1}s", elapsed as f64 / 1000.0)),
            );
        }
        let subtitle = if running {
            match view.active_runner.as_deref() {
                Some(active) if !active.is_empty() => format!("Running {active}…"),
                _ => "Running tests…".to_string(),
            }
        } else {
            "Static case discovery, targeted runner execution and per-run console output"
                .to_string()
        };
        let indicator = if running {
            theme::blue()
        } else if view.error.is_some() || self.tests.error.is_some() {
            theme::red()
        } else {
            theme::green()
        };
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
                            .child(dot(indicator, 7.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text()))
                                    .child("TEST EXPLORER · DISCOVERY + RUNS"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(subtitle),
                    ),
            )
            .child(controls)
    }

    fn tests_body(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .p_3()
            .child(self.tests_list(cx))
            .child(self.tests_side(cx))
    }

    fn tests_list(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.model.test_explorer;
        let mut column = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_w_0()
            .min_h_0();

        // Progress / stats strip.
        let stat_chip = |label: &str, count: usize, color: u32| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .bg(rgb(theme::bg_card()))
                .child(dot(color, 6.))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text_soft()))
                        .child(format!("{count} {label}")),
                )
        };
        let mut stats = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .flex_wrap()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .child(stat_chip("total", view.total(), theme::text_muted()))
            .child(stat_chip("passed", view.count("passed"), theme::green()))
            .child(stat_chip("failed", view.count("failed"), theme::red()))
            .child(stat_chip("ignored", view.count("ignored"), theme::text_dim()))
            .child(stat_chip(
                "running",
                view.count("running"),
                theme::blue(),
            ))
            .child(stat_chip("pending", view.count("pending"), theme::text_dim()));
        if let Some(elapsed) = view.elapsed_ms {
            stats = stats.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{:.1}s", elapsed as f64 / 1000.0)),
            );
        }
        if let Some(summary) = view.last_run.as_ref() {
            stats = stats.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_soft()))
                    .child(format!("· {summary}")),
            );
        }
        if view.truncated {
            stats = stats.child(pill(
                "discovery truncated",
                theme::amber(),
                theme::amber_soft(),
                theme::amber_border(),
            ));
        }
        column = column.child(stats);

        if let Some(error) = self.tests.error.as_ref().or(view.error.as_ref()) {
            column = column.child(
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(theme::red_soft()))
                    .border_1()
                    .border_color(rgb(theme::red_border()))
                    .text_xs()
                    .text_color(rgb(theme::red()))
                    .child(error.clone()),
            );
        }

        // Filter chips + shortcut hint.
        let mut filters = div().flex().flex_row().items_center().gap_1();
        for filter in [
            TestsFilter::All,
            TestsFilter::Failed,
            TestsFilter::Passed,
            TestsFilter::Pending,
        ] {
            let count = match filter {
                TestsFilter::All => view.total(),
                TestsFilter::Failed => view.count("failed"),
                TestsFilter::Passed => view.count("passed"),
                TestsFilter::Pending => view.count("pending") + view.count("running"),
            };
            filters = filters.child(
                chip(
                    format!("tests-filter-{}", filter.label()),
                    format!("{} ({count})", filter.label()),
                    self.tests.filter == filter,
                    theme::green(),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.tests_set_filter(filter, cx);
                })),
            );
        }
        column = column.child(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(filters)
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child("F5 refresh · Enter run selected · R run · A run all · C cancel · O console"),
                ),
        );

        if !view.loaded {
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text()))
                            .child("Discover tests"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(
                                "No discovery pass has run for this workspace yet. Press Refresh (or F5) \
                                 to detect runners and statically index cases for Rust, Python, Go and \
                                 JavaScript/TypeScript projects.",
                            ),
                    )
                    .child(
                        button("tests-empty-refresh", "⟳ Discover tests", BtnTone::Primary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.tests_refresh(cx);
                            }),
                        ),
                    ),
            );
        } else if view.runners.is_empty() {
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text()))
                            .child("No test runners detected"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(
                                "Looked for Cargo.toml, pytest configuration or test_*.py files, go.mod and \
                                 package.json test scripts. Add a runner (or its config marker) and refresh.",
                            ),
                    ),
            );
        } else {
            let mut list = div()
                .id("tests-case-scroll")
                .flex()
                .flex_col()
                .gap_2()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.tests.scroll)
                .pr_1();
            for runner in &view.runners {
                list = list.child(self.tests_runner_section(runner, cx));
            }
            column = column.child(list);
        }
        column
    }

    fn tests_runner_section(&self, runner: &TestRunnerView, cx: &mut Context<Self>) -> Div {
        let view = &self.model.test_explorer;
        let collapsed = self.tests.collapsed.contains(&runner.name);
        let selected = self.tests.selected_runner.as_deref() == Some(runner.name.as_str());
        let (passed, failed, ignored) = view.runner_counts(&runner.name);
        let (fg, bg, border, state_label) = runner_status_palette(runner);
        let total: usize = view.cases_for_runner(&runner.name).count();

        let toggle_name = runner.name.clone();
        let run_name = runner.name.clone();
        let console_name = runner.name.clone();

        let toggle = div()
            .id(format!("tests-runner-toggle-{}", runner.name))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.tests_toggle_runner(&toggle_name, cx);
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child(if collapsed { "▸" } else { "▾" }),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text()))
                    .whitespace_nowrap()
                    .child(truncate(&runner.name, 34)),
            )
            .child(pill(
                format!("{} · {}", runner.framework, runner.language),
                theme::cyan(),
                theme::bg_input(),
                theme::border(),
            ))
            .child(pill(
                truncate(&runner.source, 26),
                theme::text_soft(),
                theme::bg_input(),
                theme::border(),
            ))
            .child(pill(
                format!("{passed}✓ {failed}✕ {ignored}⊘"),
                fg,
                bg,
                border,
            ))
            .child(pill(state_label, fg, bg, border))
            .child(pill(
                format!("{total} case(s)"),
                theme::text_muted(),
                theme::bg_input(),
                theme::border(),
            ));

        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(if selected {
                theme::bg_card_hover()
            } else {
                theme::bg_card()
            }))
            .border_1()
            .border_color(rgb(if selected {
                theme::cyan()
            } else {
                theme::border()
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex().flex_row().items_center().gap_2().flex_1().min_w_0().child(toggle))
                    .child(
                        button(format!("tests-run-runner-{}", runner.name), "▶ Run", BtnTone::Soft)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.tests_run_runner(&run_name, cx);
                            })),
                    )
                    .child(
                        button(
                            format!("tests-console-{}", runner.name),
                            if selected { "● Console" } else { "Console" },
                            BtnTone::Ghost,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.tests_selected_runner_console(&console_name, cx);
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(section_label("CMD"))
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .overflow_hidden()
                            .child(truncate(&runner.command_line, 110)),
                    ),
            );

        let mut section = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .child(header);

        if !collapsed {
            let mut cases: Vec<&TestCaseView> = view
                .cases
                .iter()
                .filter(|case| case.runner == runner.name && self.tests.filter.matches(case))
                .collect();
            cases.sort_by(|a, b| a.suite.cmp(&b.suite));
            if cases.is_empty() {
                let hint = if self.tests.filter == TestsFilter::All {
                    "No statically discovered cases for this runner — use ▶ Run to execute it and read the console output."
                } else {
                    "No cases match the current filter."
                };
                section = section.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_dim()))
                        .child(hint),
                );
            } else {
                let mut groups: Vec<(String, Vec<&TestCaseView>)> = Vec::new();
                for case in cases {
                    match groups.last_mut() {
                        Some((suite, entries)) if suite == &case.suite => entries.push(case),
                        _ => groups.push((case.suite.clone(), vec![case])),
                    }
                }
                for (suite, entries) in groups {
                    let mut block = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_1()
                        .pt_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(section_label(format!(
                                    "{} · {} case(s)",
                                    truncate(&suite, 72),
                                    entries.len()
                                ))),
                        );
                    for case in entries {
                        block = block.child(self.tests_case_row(case, cx));
                    }
                    section = section.child(block);
                }
            }
        }
        section
    }

    fn tests_selected_runner_console(&mut self, name: &str, cx: &mut Context<Self>) {
        self.tests.selected_runner = Some(name.to_string());
        self.tests.show_output = true;
        self.tests.error = None;
        cx.notify();
    }

    fn tests_case_row(&self, case: &TestCaseView, cx: &mut Context<Self>) -> Div {
        let selected = self.tests.selected_case.as_deref() == Some(case.id.as_str());
        let (fg, bg, border, status_label, glyph) = status_palette(&case.status);
        let select_id = case.id.clone();
        let run_id = case.id.clone();
        let mut row = div()
            .id(format!("tests-case-{}", case.id))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(4.))
            .rounded_sm()
            .cursor_pointer()
            .bg(rgb(if selected {
                theme::bg_card_hover()
            } else {
                theme::bg_deep()
            }))
            .border_1()
            .border_color(rgb(if selected {
                theme::purple_border()
            } else {
                theme::border_soft()
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.tests_select_case(&select_id, cx);
            }))
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .text_center()
                    .text_sm()
                    .text_color(rgb(fg))
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(theme::text()))
                    .child(truncate(&case.name, 72)),
            );
        if case.message.is_some() {
            let failed = case.status == "failed";
            row = row.child(pill(
                if failed { "error" } else { "note" },
                if failed { theme::red() } else { theme::text_soft() },
                if failed {
                    theme::red_soft()
                } else {
                    theme::bg_input()
                },
                if failed {
                    theme::red_border()
                } else {
                    theme::border()
                },
            ));
        }
        row = row.child(pill(status_label, fg, bg, border));
        if let Some(duration) = case.duration_ms {
            row = row.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{duration} ms")),
            );
        }
        row = row.child(
            button(format!("tests-run-case-{}", case.id), "▶", BtnTone::Ghost).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.tests_run_case(&run_id, cx);
                }),
            ),
        );
        if case.file.is_some() {
            let open_case = case.clone();
            row = row.child(
                button(format!("tests-open-case-{}", case.id), "↗", BtnTone::Ghost).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tests_open_case(&open_case, cx);
                    }),
                ),
            );
        }
        div().child(row)
    }

    fn tests_side(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(px(360.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .min_h_0()
            .child(self.tests_case_details(cx))
            .child(self.tests_console(cx))
    }

    fn tests_case_details(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.model.test_explorer;
        let selected = self
            .tests
            .selected_case
            .as_deref()
            .and_then(|id| view.case(id));
        let panel = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .child(section_label("SELECTED TEST"));
        let Some(case) = selected else {
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child(
                        "Select a test case to inspect its location, status and message. \
                         Use ▶ on a runner or case to execute it.",
                    ),
            );
        };
        let (fg, bg, border, status_label, _) = status_palette(&case.status);
        let mut panel = panel
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text()))
                    .child(truncate(&case.name, 84)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(pill(status_label, fg, bg, border))
                    .child(pill(
                        truncate(&case.runner, 28),
                        theme::cyan(),
                        theme::bg_input(),
                        theme::border(),
                    ))
                    .child(pill(
                        truncate(&case.framework, 16),
                        theme::text_soft(),
                        theme::bg_input(),
                        theme::border(),
                    )),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("suite: {}", truncate(&case.suite, 72))),
            );
        if let Some(file) = case.file.as_deref() {
            let location = match case.line {
                Some(line) => format!("{file}:{line}"),
                None => file.to_string(),
            };
            let open_case = case.clone();
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::cyan()))
                            .overflow_hidden()
                            .child(truncate(&location, 80)),
                    )
                    .child(
                        button(
                            format!("tests-open-detail-{}", case.id),
                            "Open in IDE",
                            BtnTone::Ghost,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.tests_open_case(&open_case, cx);
                        })),
                    ),
            );
        }
        panel = panel.child(
            div()
                .text_size(px(10.))
                .font_family(mono_font())
                .text_color(rgb(theme::text_dim()))
                .child(format!("filter: {}", truncate(&case.filter, 96))),
        );
        if let Some(duration) = case.duration_ms {
            panel = panel.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("duration: {duration} ms")),
            );
        }
        if let Some(message) = case.message.as_ref() {
            let failed = case.status == "failed";
            panel = panel.child(
                div()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(if failed {
                        theme::red_soft()
                    } else {
                        theme::bg_card()
                    }))
                    .border_1()
                    .border_color(rgb(if failed {
                        theme::red_border()
                    } else {
                        theme::border()
                    }))
                    .text_xs()
                    .text_color(rgb(if failed { theme::red() } else { theme::text_soft() }))
                    .child(truncate(message, 320)),
            );
        }
        let run_id = case.id.clone();
        panel.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    button(
                        format!("tests-run-detail-{}", case.id),
                        "▶ Run test",
                        BtnTone::Soft,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tests_run_case(&run_id, cx);
                    })),
                ),
        )
    }

    fn tests_console(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.model.test_explorer;
        let selected_runner = self
            .tests
            .selected_runner
            .clone()
            .or_else(|| {
                self.tests
                    .selected_case
                    .as_deref()
                    .and_then(|id| view.case(id))
                    .map(|case| case.runner.clone())
            })
            .or_else(|| view.runners.first().map(|runner| runner.name.clone()));
        let panel = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .child(section_label("RUNNER CONSOLE"));
        let Some(runner) = selected_runner
            .as_deref()
            .and_then(|name| view.runner(name))
        else {
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("No runner available yet. Press Refresh to discover test runners."),
            );
        };
        let (fg, bg, border, label) = runner_status_palette(runner);
        let run_name = runner.name.clone();
        let mut head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text()))
                    .child(truncate(&runner.name, 34)),
            )
            .child(pill(label, fg, bg, border));
        if let Some(duration) = runner.duration_ms {
            head = head.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{:.2}s", duration as f64 / 1000.0)),
            );
        }
        head = head.child(div().flex_1()).child(
            button(
                format!("tests-console-run-{}", runner.name),
                "▶ Run runner",
                BtnTone::Soft,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.tests_run_runner(&run_name, cx);
            })),
        );
        let panel = panel.child(head).child(
            div()
                .text_size(px(10.))
                .font_family(mono_font())
                .text_color(rgb(theme::text_dim()))
                .overflow_hidden()
                .child(truncate(&runner.command_line, 110)),
        );
        if !self.tests.show_output {
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("Console hidden — press O or use the Console button on a runner."),
            );
        }
        let display = console_display(&runner.output);
        if display.is_empty() {
            return panel.child(
                div()
                    .flex_1()
                    .min_h(px(120.))
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_code()))
                    .border_1()
                    .border_color(rgb(theme::border_soft()))
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child("No output captured yet. Run this runner to see its console output."),
            );
        }
        panel.child(
            div()
                .id("tests-console-scroll")
                .flex_1()
                .min_h(px(120.))
                .overflow_y_scroll()
                .track_scroll(&self.tests.output_scroll)
                .p_2()
                .rounded_md()
                .bg(rgb(theme::bg_code()))
                .border_1()
                .border_color(rgb(theme::border_soft()))
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(15.))
                .text_color(rgb(theme::text_soft()))
                .child(display),
        )
    }
}
