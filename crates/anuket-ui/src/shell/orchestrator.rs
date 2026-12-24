//! Surface 8 — Orchestrator (parallel task board).
//!
//! Edits `.anuket/tasks.toml`, starts worktree-isolated parallel agent runs
//! through the controller and renders live scheduler progress plus each task's
//! branch, worktree, changed files and result.

use std::collections::HashMap;
use std::collections::HashSet;

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, KeyDownEvent, ParentElement,
    ScrollHandle, StatefulInteractiveElement, Styled, div, px, rgb,
};

use crate::shell::controls::{BtnTone, button, chip, section_label, text_area, text_field};
use crate::shell::ide::char_input;
use crate::shell::widgets::{dot, mono_font, pill, truncate, ui_font};
use crate::shell::Shell;
use crate::theme;
use crate::{ShellCommand, TaskBoardItem, TaskBoardSpec};

pub(crate) const DEFAULT_MAX_PARALLEL: usize = 4;
const MAX_PARALLEL_LIMIT: usize = 16;
const FIELD_MAX_CHARS: usize = 240;
const PROMPT_MAX_CHARS: usize = 4000;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OrchestratorFocus {
    #[default]
    None,
    Id,
    Title,
    Prompt,
    Depends,
    Priority,
    MaxSteps,
}

impl OrchestratorFocus {
    fn next(self) -> Self {
        match self {
            Self::None | Self::Id => Self::Title,
            Self::Title => Self::Prompt,
            Self::Prompt => Self::Depends,
            Self::Depends => Self::Priority,
            Self::Priority => Self::MaxSteps,
            Self::MaxSteps => Self::Id,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::None | Self::Id => Self::MaxSteps,
            Self::Title => Self::Id,
            Self::Prompt => Self::Title,
            Self::Depends => Self::Prompt,
            Self::Priority => Self::Depends,
            Self::MaxSteps => Self::Priority,
        }
    }
}

/// Editable task form contents (add mode when `editing` is `None`).
#[derive(Debug, Clone, Default)]
pub(crate) struct TaskDraft {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) prompt: String,
    pub(crate) depends_on: String,
    pub(crate) priority: String,
    pub(crate) max_steps: String,
    /// Id of the task being edited, if any.
    pub(crate) editing: Option<String>,
}

impl TaskDraft {
    fn from_item(item: &TaskBoardItem) -> Self {
        Self {
            id: item.id.clone(),
            title: if item.title == item.id {
                String::new()
            } else {
                item.title.clone()
            },
            prompt: item.prompt.clone(),
            depends_on: item.depends_on.join(", "),
            priority: if item.priority == 0 {
                String::new()
            } else {
                item.priority.to_string()
            },
            max_steps: item.max_steps.map(|v| v.to_string()).unwrap_or_default(),
            editing: Some(item.id.clone()),
        }
    }

    fn depends(&self) -> Vec<String> {
        self.depends_on
            .split([',', ';'])
            .flat_map(|part| part.split_whitespace())
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn priority_value(&self) -> Result<i32, String> {
        let text = self.priority.trim();
        if text.is_empty() {
            return Ok(0);
        }
        text.parse::<i32>()
            .map_err(|_| format!("Priority '{text}' is not an integer."))
    }

    fn max_steps_value(&self) -> Result<Option<usize>, String> {
        let text = self.max_steps.trim();
        if text.is_empty() {
            return Ok(None);
        }
        match text.parse::<usize>() {
            Ok(0) => Ok(None),
            Ok(value) => Ok(Some(value)),
            Err(_) => Err(format!("Max steps '{text}' is not a positive integer.")),
        }
    }

    fn into_spec(&self) -> Result<TaskBoardSpec, String> {
        let id = self.id.trim().to_string();
        if id.is_empty() {
            return Err("Task id is required.".to_string());
        }
        if id.chars().any(|c| c.is_whitespace()) {
            return Err("Task id cannot contain spaces.".to_string());
        }
        if id.chars().count() > 64 {
            return Err("Task id is too long (max 64 characters).".to_string());
        }
        let prompt = self.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err("Task prompt is required.".to_string());
        }
        let depends_on = self.depends();
        if depends_on.iter().any(|dep| dep == &id) {
            return Err("A task cannot depend on itself.".to_string());
        }
        let priority = self.priority_value()?;
        let max_steps = self.max_steps_value()?;
        Ok(TaskBoardSpec {
            id,
            title: self.title.trim().to_string(),
            prompt,
            depends_on,
            priority,
            max_steps,
        })
    }
}

pub(crate) struct OrchestratorState {
    pub(crate) draft: TaskDraft,
    pub(crate) focus: OrchestratorFocus,
    pub(crate) max_parallel: usize,
    pub(crate) auto_approve: bool,
    pub(crate) expanded: HashSet<String>,
    pub(crate) selected: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) scroll: ScrollHandle,
}

impl OrchestratorState {
    pub(crate) fn new() -> Self {
        Self {
            draft: TaskDraft::default(),
            focus: OrchestratorFocus::None,
            max_parallel: DEFAULT_MAX_PARALLEL,
            auto_approve: false,
            expanded: HashSet::new(),
            selected: None,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

/// Mirror the scheduler's validation rules so the form can surface errors
/// immediately (ids, prompts, dependencies and cycles).
fn validate_graph(specs: &[TaskBoardSpec]) -> Result<(), String> {
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, spec) in specs.iter().enumerate() {
        if spec.id.trim().is_empty() {
            return Err(format!("Task #{} has an empty id.", i + 1));
        }
        if index.insert(spec.id.as_str(), i).is_some() {
            return Err(format!("Duplicate task id '{}'.", spec.id));
        }
    }
    for spec in specs {
        if spec.prompt.trim().is_empty() {
            return Err(format!("Task '{}' has an empty prompt.", spec.id));
        }
        for dep in &spec.depends_on {
            if dep == &spec.id {
                return Err(format!("Task '{}' depends on itself.", spec.id));
            }
            if !index.contains_key(dep.as_str()) {
                return Err(format!(
                    "Task '{}' depends on unknown task '{dep}'.",
                    spec.id
                ));
            }
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        New,
        Active,
        Done,
    }
    fn visit(
        i: usize,
        specs: &[TaskBoardSpec],
        index: &HashMap<&str, usize>,
        marks: &mut [Mark],
    ) -> Result<(), String> {
        match marks[i] {
            Mark::Done => return Ok(()),
            Mark::Active => {
                return Err(format!(
                    "Dependency cycle detected at task '{}'.",
                    specs[i].id
                ));
            }
            Mark::New => {}
        }
        marks[i] = Mark::Active;
        for dep in &specs[i].depends_on {
            if let Some(&j) = index.get(dep.as_str()) {
                visit(j, specs, index, marks)?;
            }
        }
        marks[i] = Mark::Done;
        Ok(())
    }
    let mut marks = vec![Mark::New; specs.len()];
    for i in 0..specs.len() {
        visit(i, specs, &index, &mut marks)?;
    }
    Ok(())
}

fn state_palette(state: &str) -> (u32, u32, u32, &'static str) {
    match state {
        "running" => (theme::blue(), theme::blue_soft(), theme::border_strong(), "RUNNING"),
        "succeeded" => (
            theme::green(),
            theme::green_soft(),
            theme::green_border(),
            "SUCCEEDED",
        ),
        "failed" => (theme::red(), theme::red_soft(), theme::red_border(), "FAILED"),
        "skipped" => (
            theme::amber(),
            theme::amber_soft(),
            theme::amber_border(),
            "SKIPPED",
        ),
        "cancelled" => (
            theme::text_muted(),
            theme::bg_input(),
            theme::border(),
            "CANCELLED",
        ),
        _ => (theme::text_soft(), theme::bg_input(), theme::border(), "PENDING"),
    }
}

// ---------------------------------------------------------------------------
// Shell actions / input handling
// ---------------------------------------------------------------------------

impl Shell {
    /// Called when entering the Orchestrator surface: pull the latest task
    /// file contents from the controller.
    pub(crate) fn prepare_orchestrator_surface(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_some() && !self.model.task_board.running {
            self.controller_dispatch(
                ShellCommand::RefreshTaskBoard,
                "Loading task board…",
                cx,
            );
        }
    }

    pub(crate) fn orchestrator_set_focus(&mut self, focus: OrchestratorFocus, cx: &mut Context<Self>) {
        self.orchestrator.focus = focus;
        self.orchestrator.error = None;
        cx.notify();
    }

    fn orchestrator_focus_field_mut(&mut self) -> Option<&mut String> {
        let focus = self.orchestrator.focus;
        let draft = &mut self.orchestrator.draft;
        match focus {
            OrchestratorFocus::None => None,
            OrchestratorFocus::Id => Some(&mut draft.id),
            OrchestratorFocus::Title => Some(&mut draft.title),
            OrchestratorFocus::Prompt => Some(&mut draft.prompt),
            OrchestratorFocus::Depends => Some(&mut draft.depends_on),
            OrchestratorFocus::Priority => Some(&mut draft.priority),
            OrchestratorFocus::MaxSteps => Some(&mut draft.max_steps),
        }
    }

    fn orchestrator_field_limit(&self) -> usize {
        match self.orchestrator.focus {
            OrchestratorFocus::Prompt => PROMPT_MAX_CHARS,
            _ => FIELD_MAX_CHARS,
        }
    }

    fn orchestrator_push_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let limit = self.orchestrator_field_limit();
        let Some(field) = self.orchestrator_focus_field_mut() else {
            return;
        };
        let room = limit.saturating_sub(field.chars().count());
        if room == 0 || text.is_empty() {
            return;
        }
        field.extend(text.chars().take(room));
        self.orchestrator.error = None;
        cx.notify();
    }

    pub(crate) fn orchestrator_edit_task(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.model.task_board.running {
            self.orchestrator.error = Some("Stop the running board before editing tasks.".to_string());
            cx.notify();
            return;
        }
        let Some(item) = self
            .model
            .task_board
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            return;
        };
        self.orchestrator.draft = TaskDraft::from_item(&item);
        self.orchestrator.focus = OrchestratorFocus::Prompt;
        self.orchestrator.selected = Some(item.id);
        self.orchestrator.error = None;
        cx.notify();
    }

    pub(crate) fn orchestrator_clear_draft(&mut self, cx: &mut Context<Self>) {
        self.orchestrator.draft = TaskDraft::default();
        self.orchestrator.focus = OrchestratorFocus::None;
        self.orchestrator.error = None;
        cx.notify();
    }

    pub(crate) fn orchestrator_delete_task(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.model.task_board.running {
            self.orchestrator.error = Some("Stop the running board before deleting tasks.".to_string());
            cx.notify();
            return;
        }
        if self.controller.is_none() {
            self.orchestrator.error =
                Some("The task board needs the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        let specs = self.model.task_board.specs();
        let dependents: Vec<String> = specs
            .iter()
            .filter(|spec| {
                spec.id != id && spec.depends_on.iter().any(|dep| dep == id)
            })
            .map(|spec| spec.id.clone())
            .collect();
        if !dependents.is_empty() {
            self.orchestrator.error = Some(format!(
                "Cannot delete '{id}': depended on by {}.",
                dependents.join(", ")
            ));
            cx.notify();
            return;
        }
        let next: Vec<TaskBoardSpec> = specs.into_iter().filter(|spec| spec.id != id).collect();
        if self.orchestrator.draft.editing.as_deref() == Some(id) {
            self.orchestrator.draft = TaskDraft::default();
            self.orchestrator.focus = OrchestratorFocus::None;
        }
        if self.orchestrator.selected.as_deref() == Some(id) {
            self.orchestrator.selected = None;
        }
        self.orchestrator.expanded.remove(id);
        self.orchestrator.error = None;
        self.controller_dispatch(
            ShellCommand::SaveTaskBoard(next),
            &format!("Removing task '{id}'…"),
            cx,
        );
    }

    pub(crate) fn orchestrator_save_draft(&mut self, cx: &mut Context<Self>) {
        let spec = match self.orchestrator.draft.into_spec() {
            Ok(spec) => spec,
            Err(error) => {
                self.orchestrator.error = Some(error);
                cx.notify();
                return;
            }
        };
        if self.model.task_board.running {
            self.orchestrator.error = Some("Stop the running board before editing tasks.".to_string());
            cx.notify();
            return;
        }
        if self.controller.is_none() {
            self.orchestrator.error =
                Some("The task board needs the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        let editing = self.orchestrator.draft.editing.clone();
        let mut specs = self.model.task_board.specs();
        match editing.as_deref() {
            Some(target) => {
                if spec.id != target && specs.iter().any(|existing| existing.id == spec.id) {
                    self.orchestrator.error =
                        Some(format!("A task with id '{}' already exists.", spec.id));
                    cx.notify();
                    return;
                }
                match specs.iter_mut().find(|existing| existing.id == target) {
                    Some(slot) => *slot = spec.clone(),
                    None => specs.push(spec.clone()),
                }
                // Keep dependents pointing at the renamed task.
                if target != spec.id {
                    for existing in specs.iter_mut() {
                        for dep in existing.depends_on.iter_mut() {
                            if dep == target {
                                *dep = spec.id.clone();
                            }
                        }
                    }
                }
            }
            None => {
                if specs.iter().any(|existing| existing.id == spec.id) {
                    self.orchestrator.error =
                        Some(format!("A task with id '{}' already exists.", spec.id));
                    cx.notify();
                    return;
                }
                specs.push(spec.clone());
            }
        }
        if let Err(error) = validate_graph(&specs) {
            self.orchestrator.error = Some(error);
            cx.notify();
            return;
        }

        let verb = if editing.is_some() { "Updating" } else { "Adding" };
        self.orchestrator.error = None;
        self.orchestrator.draft = TaskDraft::default();
        self.orchestrator.focus = OrchestratorFocus::None;
        self.orchestrator.selected = Some(spec.id.clone());
        self.controller_dispatch(
            ShellCommand::SaveTaskBoard(specs),
            &format!("{verb} task '{}'…", spec.id),
            cx,
        );
    }

    pub(crate) fn orchestrator_run(&mut self, cx: &mut Context<Self>) {
        let board = &self.model.task_board;
        if board.running {
            self.orchestrator.error = Some("A parallel run is already in progress.".to_string());
            cx.notify();
            return;
        }
        if self.controller.is_none() {
            self.orchestrator.error =
                Some("Parallel runs need the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        if self.orchestrator.draft.editing.is_none()
            && (!self.orchestrator.draft.id.trim().is_empty()
                || !self.orchestrator.draft.prompt.trim().is_empty())
        {
            self.orchestrator.error =
                Some("Save or clear the unfinished task form before running.".to_string());
            cx.notify();
            return;
        }
        let specs = self.model.task_board.specs();
        if specs.is_empty() {
            self.orchestrator.error =
                Some("Add at least one task before running the board.".to_string());
            cx.notify();
            return;
        }
        if let Err(error) = validate_graph(&specs) {
            self.orchestrator.error = Some(error);
            cx.notify();
            return;
        }
        self.orchestrator.error = None;
        let task_count = specs.len();
        let max_parallel = self
            .orchestrator
            .max_parallel
            .clamp(1, MAX_PARALLEL_LIMIT);
        let status = format!(
            "Starting parallel run: {task_count} task(s), up to {max_parallel} at once…"
        );
        self.controller_dispatch(
            ShellCommand::StartParallelRun {
                tasks: specs,
                max_parallel,
                auto_approve: self.orchestrator.auto_approve,
            },
            &status,
            cx,
        );
    }

    pub(crate) fn orchestrator_cancel(&mut self, cx: &mut Context<Self>) {
        if !self.model.task_board.running {
            self.orchestrator.error = Some("No parallel run is in progress.".to_string());
            cx.notify();
            return;
        }
        self.orchestrator.error = None;
        self.controller_dispatch(
            ShellCommand::CancelParallelRun,
            "Cancelling the parallel run…",
            cx,
        );
    }

    pub(crate) fn orchestrator_reload(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            self.orchestrator.error =
                Some("The task board needs the live desktop controller window.".to_string());
            cx.notify();
            return;
        }
        self.orchestrator.error = None;
        self.controller_dispatch(ShellCommand::RefreshTaskBoard, "Reloading task board…", cx);
    }

    fn orchestrator_adjust_parallel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let current = self.orchestrator.max_parallel as isize;
        self.orchestrator.max_parallel =
            (current + delta).clamp(1, MAX_PARALLEL_LIMIT as isize) as usize;
        cx.notify();
    }

    fn orchestrator_toggle_auto(&mut self, cx: &mut Context<Self>) {
        self.orchestrator.auto_approve = !self.orchestrator.auto_approve;
        cx.notify();
    }

    fn orchestrator_toggle_expanded(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.orchestrator.expanded.remove(id) {
            self.orchestrator.expanded.insert(id.to_string());
        }
        cx.notify();
    }

    fn orchestrator_open_changed_file(&mut self, item: &TaskBoardItem, file: &str, cx: &mut Context<Self>) {
        let root = std::path::Path::new(&self.model.project_root);
        let relative = item
            .worktree
            .as_deref()
            .map(|wt| std::path::Path::new(wt).join(file))
            .and_then(|full| full.strip_prefix(root).ok().map(|p| p.to_path_buf()))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| file.to_string());
        if !self.ide_open_file(&relative, None, true, cx) {
            self.orchestrator.error = Some(format!(
                "Could not open {relative} (worktree cleaned up or file removed)."
            ));
            cx.notify();
        } else {
            self.switch_surface_with_handoff(crate::Surface::Ide, cx);
        }
    }

    /// Route key presses to the focused task form field. Returns false when
    /// the key should fall through to global shortcuts/actions.
    pub(crate) fn handle_orchestrator_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.orchestrator.focus == OrchestratorFocus::None {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return false;
        }
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        if mods.control || mods.platform {
            match key {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let flattened = text.replace(['\r', '\n'], " ");
                        self.orchestrator_push_text(&flattened, cx);
                    }
                    return true;
                }
                "u" => {
                    if let Some(field) = self.orchestrator_focus_field_mut() {
                        if !field.is_empty() {
                            field.clear();
                            self.orchestrator.error = None;
                            cx.notify();
                        }
                    }
                    return true;
                }
                _ => return false,
            }
        }
        if mods.alt {
            return false;
        }
        match key {
            "escape" => {
                if self.orchestrator.draft.editing.is_some() {
                    self.orchestrator_clear_draft(cx);
                } else {
                    self.orchestrator.focus = OrchestratorFocus::None;
                    self.orchestrator.error = None;
                    cx.notify();
                }
            }
            "enter" => self.orchestrator_save_draft(cx),
            "tab" => {
                self.orchestrator.focus = if mods.shift {
                    self.orchestrator.focus.prev()
                } else {
                    self.orchestrator.focus.next()
                };
                cx.notify();
            }
            "backspace" => {
                if let Some(field) = self.orchestrator_focus_field_mut() {
                    if field.pop().is_some() {
                        self.orchestrator.error = None;
                        cx.notify();
                    }
                }
            }
            "space" => {
                let limit = self.orchestrator_field_limit();
                if let Some(field) = self.orchestrator_focus_field_mut() {
                    if field.chars().count() < limit {
                        field.push(' ');
                        self.orchestrator.error = None;
                        cx.notify();
                    }
                }
            }
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.orchestrator_push_text(&text, cx);
                }
            }
        }
        true
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    pub(crate) fn render_orchestrator(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg_deep()))
            .text_color(rgb(theme::text()))
            .font_family(ui_font())
            .child(self.orch_header(cx))
            .child(self.orch_body(cx))
    }

    fn orch_header(&self, cx: &mut Context<Self>) -> Div {
        let board = &self.model.task_board;
        let running = board.running;
        let tasks_file = if board.tasks_file.trim().is_empty() {
            ".anuket/tasks.toml".to_string()
        } else {
            board.tasks_file.clone()
        };

        let mut controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .bg(rgb(theme::bg_input()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_muted()))
                    .child(tasks_file),
            );

        // Max-parallel stepper.
        let max_parallel = self.orchestrator.max_parallel;
        controls = controls
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text_dim()))
                            .child("PARALLEL"),
                    )
                    .child(
                        button("orch-parallel-dec", "−", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.orchestrator_adjust_parallel(-1, cx);
                            }),
                        ),
                    )
                    .child(
                        div()
                            .min_w(px(22.))
                            .text_center()
                            .font_family(mono_font())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::blue()))
                            .child(max_parallel.to_string()),
                    )
                    .child(
                        button("orch-parallel-inc", "+", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.orchestrator_adjust_parallel(1, cx);
                            }),
                        ),
                    ),
            )
            .child(
                chip(
                    "orch-auto-approve",
                    "Auto-approve",
                    self.orchestrator.auto_approve,
                    theme::green(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.orchestrator_toggle_auto(cx);
                })),
            )
            .child(
                button("orch-reload", "Reload", BtnTone::Ghost)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.orchestrator_reload(cx);
                    })),
            );
        if running {
            controls = controls.child(
                button("orch-cancel", "■ Cancel run", BtnTone::Danger).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.orchestrator_cancel(cx);
                    }),
                ),
            );
        } else {
            controls = controls.child(
                button("orch-run", "▶ Run board", BtnTone::Primary).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.orchestrator_run(cx);
                    }),
                ),
            );
        }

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
                            .child(dot(if running { theme::blue() } else { theme::green() }, 7.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text()))
                                    .child("ORCHESTRATOR · PARALLEL TASK BOARD"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child("Worktree-isolated agents driven by the task graph below"),
                    ),
            )
            .child(controls)
    }

    fn orch_body(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .p_3()
            .child(self.orch_main(cx))
            .child(self.orch_editor(cx))
    }

    fn orch_main(&self, cx: &mut Context<Self>) -> Div {
        let board = &self.model.task_board;
        let mut column = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_w_0()
            .min_h_0();

        // Progress strip.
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
            .border_color(rgb(theme::border()));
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
        stats = stats
            .child(stat_chip("total", board.total(), theme::text_muted()))
            .child(stat_chip("running", board.count("running"), theme::blue()))
            .child(stat_chip("done", board.count("succeeded"), theme::green()))
            .child(stat_chip("failed", board.count("failed"), theme::red()))
            .child(stat_chip(
                "skipped",
                board.count("skipped") + board.count("cancelled"),
                theme::amber(),
            ))
            .child(stat_chip("pending", board.count("pending"), theme::text_dim()));
        if let Some(elapsed) = board.elapsed_ms {
            stats = stats.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{:.1}s", elapsed as f64 / 1000.0)),
            );
        }
        if let Some(summary) = board.last_summary.as_ref() {
            stats = stats.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_soft()))
                    .child(format!("· {summary}")),
            );
        }
        column = column.child(stats);

        if let Some(error) = self.orchestrator.error.as_ref() {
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
        if let Some(load_error) = board.load_error.as_ref() {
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
                    .child(format!("Task board load failed: {load_error}")),
            );
        }

        if board.items.is_empty() {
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
                            .child("No tasks yet"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(
                                "Define tasks on the right (or create .anuket/tasks.toml) and press Run board. \
                                 Each task runs in its own git worktree on an anuket/task-<id> branch.",
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(theme::bg_code()))
                            .border_1()
                            .border_color(rgb(theme::border_soft()))
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .line_height(px(16.))
                            .text_color(rgb(theme::text_soft()))
                            .child(
                                "[[tasks]]\nid = \"feature-auth\"\ntitle = \"Add auth middleware\"\nprompt = \"Implement the auth middleware and tests\"\n\n[[tasks]]\nid = \"feature-docs\"\ndepends_on = [\"feature-auth\"]\nprompt = \"Document the auth middleware\"",
                            ),
                    ),
            );
        } else {
            let mut list = div()
                .id("orch-task-scroll")
                .flex()
                .flex_col()
                .gap_2()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.orchestrator.scroll)
                .pr_1();
            for item in &board.items {
                list = list.child(self.orch_task_card(item, cx));
            }
            column = column.child(list);
        }
        column
    }

    fn orch_task_card(&self, item: &TaskBoardItem, cx: &mut Context<Self>) -> Div {
        let board = &self.model.task_board;
        let (fg, bg, border, state_label) = state_palette(&item.state);
        let selected = self.orchestrator.selected.as_deref() == Some(item.id.as_str());
        let expanded = self.orchestrator.expanded.contains(&item.id);
        let display_title = if item.title.trim().is_empty() {
            item.id.clone()
        } else {
            item.title.clone()
        };
        let toggle_id = item.id.clone();
        let glyph = match item.state.as_str() {
            "running" => "◌",
            "succeeded" => "✓",
            "failed" => "✕",
            "skipped" | "cancelled" => "⊘",
            _ => "○",
        };

        // Clickable header: expands/collapses details.
        let mut header_left = div()
            .id(format!("orch-toggle-{}", item.id))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.orchestrator_toggle_expanded(&toggle_id, cx);
            }))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(fg))
                    .child(glyph),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text()))
                    .whitespace_nowrap()
                    .child(truncate(&display_title, 48)),
            )
            .child(pill(
                truncate(&item.id, 26),
                theme::text_soft(),
                theme::bg_input(),
                theme::border(),
            ))
            .child(pill(state_label, fg, bg, border));
        if item.priority != 0 {
            header_left = header_left.child(pill(
                format!("P{}", item.priority),
                theme::amber(),
                theme::amber_soft(),
                theme::amber_border(),
            ));
        }
        if item.isolated {
            header_left = header_left.child(pill(
                "worktree",
                theme::cyan(),
                theme::bg_input(),
                theme::border(),
            ));
        }
        if let Some(branch) = item.branch.as_deref() {
            header_left = header_left.child(pill(
                truncate(branch, 30),
                theme::cyan(),
                theme::bg_input(),
                theme::border(),
            ));
        }

        let mut actions = div().flex().flex_row().items_center().gap_1();
        if !board.running {
            let edit_id = item.id.clone();
            let delete_id = item.id.clone();
            actions = actions
                .child(
                    button(format!("orch-edit-{}", item.id), "Edit", BtnTone::Ghost).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.orchestrator_edit_task(&edit_id, cx);
                        }),
                    ),
                )
                .child(
                    button(format!("orch-delete-{}", item.id), "Delete", BtnTone::Danger)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.orchestrator_delete_task(&delete_id, cx);
                        })),
                );
        }

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(header_left)
            .child(actions);

        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(if selected {
                theme::bg_card_hover()
            } else {
                theme::bg_card()
            }))
            .border_1()
            .border_color(rgb(if selected {
                theme::purple_border()
            } else {
                theme::border()
            }))
            .child(header)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child(truncate(
                        &if item.prompt.trim().is_empty() {
                            "(no prompt)".to_string()
                        } else {
                            item.prompt.replace('\n', " ")
                        },
                        180,
                    )),
            );

        if !item.depends_on.is_empty() {
            card = card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child(format!("depends on: {}", item.depends_on.join(", "))),
            );
        }
        if let Some(error) = item.error.as_ref() {
            card = card.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme::red_soft()))
                    .border_1()
                    .border_color(rgb(theme::red_border()))
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::red()))
                    .child(truncate(error, 220)),
            );
        }
        if expanded || item.state == "failed" {
            card = card.child(self.orch_task_details(item, cx));
        }
        card
    }

    fn orch_task_details(&self, item: &TaskBoardItem, cx: &mut Context<Self>) -> Div {
        let mut details = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(rgb(theme::border_soft()));

        details = details.child(
            div()
                .text_xs()
                .text_color(rgb(theme::text_soft()))
                .child(item.prompt.clone()),
        );

        let mut meta: Vec<String> = Vec::new();
        if let Some(steps) = item.max_steps {
            meta.push(format!("max steps: {steps}"));
        }
        if let Some(worktree) = item.worktree.as_ref() {
            meta.push(format!("worktree: {worktree}"));
        }
        if let Some(session) = item.session_id.as_ref() {
            meta.push(format!("session: {session}"));
        }
        if !meta.is_empty() {
            details = details.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child(meta.join(" · ")),
            );
        }

        let result = item.result.trim();
        if !result.is_empty() {
            let preview: String = result.lines().take(12).collect::<Vec<_>>().join("\n");
            let truncated = result.lines().count() > 12;
            details = details.child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_code()))
                    .border_1()
                    .border_color(rgb(theme::border_soft()))
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .text_color(rgb(theme::text_soft()))
                    .child(if truncated {
                        format!("{preview}\n…")
                    } else {
                        preview
                    }),
            );
        }

        if !item.changed_files.is_empty() {
            details = details
                .child(section_label(format!(
                    "CHANGED FILES ({})",
                    item.changed_files.len()
                )))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(item.changed_files.iter().take(24).map(|file| {
                            let item_owned = item.clone();
                            let file_clone = file.clone();
                            div()
                                .id(format!("orch-file-{}-{}", item.id, file))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::cyan()))
                                .hover(|style| style.text_color(rgb(theme::text())))
                                .child(format!("◦ {file}"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.orchestrator_open_changed_file(&item_owned, &file_clone, cx);
                                }))
                        })),
                );
            if item.changed_files.len() > 24 {
                details = details.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_dim()))
                        .child(format!("+{} more file(s)", item.changed_files.len() - 24)),
                );
            }
        }
        details
    }

    #[allow(clippy::too_many_arguments)]
    fn orch_field(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        placeholder: &'static str,
        focus: OrchestratorFocus,
        mono: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = self.orchestrator.focus == focus;
        let field = text_field(value, placeholder, focused, mono);
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .min_w_0()
            .child(
                div()
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if focused {
                        theme::purple()
                    } else {
                        theme::text_dim()
                    }))
                    .child(label),
            )
            .child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.orchestrator_set_focus(focus, cx);
                    }))
                    .child(field),
            )
    }

    fn orch_editor(&self, cx: &mut Context<Self>) -> Div {
        let draft = &self.orchestrator.draft;
        let editing = draft.editing.clone();
        let editing_label = editing
            .as_deref()
            .map(|id| format!("EDITING · {id}"))
            .unwrap_or_else(|| "NEW TASK".to_string());

        let prompt_focused = self.orchestrator.focus == OrchestratorFocus::Prompt;
        let prompt_area = text_area(&draft.prompt, "What should the agent do?", prompt_focused, 72.0);

        let mut panel = div()
            .id("orch-editor-scroll")
            .w(px(340.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if editing.is_some() {
                                theme::amber()
                            } else {
                                theme::blue()
                            }))
                            .child(editing_label),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .child("Tab to move · Enter to save · Esc to clear"),
                    ),
            )
            .child(self.orch_field(
                "orch-field-id",
                "ID",
                &draft.id,
                "unique-task-id",
                OrchestratorFocus::Id,
                true,
                cx,
            ))
            .child(self.orch_field(
                "orch-field-title",
                "TITLE (OPTIONAL)",
                &draft.title,
                "Human readable title",
                OrchestratorFocus::Title,
                false,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if prompt_focused {
                                theme::purple()
                            } else {
                                theme::text_dim()
                            }))
                            .child("PROMPT"),
                    )
                    .child(
                        div()
                            .id("orch-field-prompt")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.orchestrator_set_focus(OrchestratorFocus::Prompt, cx);
                            }))
                            .child(prompt_area),
                    ),
            )
            .child(self.orch_field(
                "orch-field-depends",
                "DEPENDS ON",
                &draft.depends_on,
                "comma-separated task ids",
                OrchestratorFocus::Depends,
                true,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(self.orch_field(
                            "orch-field-priority",
                            "PRIORITY",
                            &draft.priority,
                            "0",
                            OrchestratorFocus::Priority,
                            true,
                            cx,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(self.orch_field(
                            "orch-field-steps",
                            "MAX STEPS",
                            &draft.max_steps,
                            "unlimited",
                            OrchestratorFocus::MaxSteps,
                            true,
                            cx,
                        )),
                    ),
            );

        let mut actions = div().flex().flex_row().items_center().gap_2().child(
            button(
                "orch-save-task",
                if editing.is_some() {
                    "Update task"
                } else {
                    "Add task"
                },
                if editing.is_some() {
                    BtnTone::Warn
                } else {
                    BtnTone::Success
                },
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.orchestrator_save_draft(cx);
            })),
        );
        if editing.is_some() || !draft.id.is_empty() || !draft.prompt.is_empty() {
            actions = actions.child(
                button("orch-clear-draft", "Clear", BtnTone::Ghost).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.orchestrator_clear_draft(cx);
                    }),
                ),
            );
        }
        panel = panel.child(actions);

        if let Some(error) = self.orchestrator.error.as_ref() {
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme::red_soft()))
                    .border_1()
                    .border_color(rgb(theme::red_border()))
                    .text_size(px(10.))
                    .text_color(rgb(theme::red()))
                    .child(error.clone()),
            );
        }

        div()
            .w(px(340.))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .child(panel.child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(rgb(theme::border_soft()))
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .text_color(rgb(theme::text_dim()))
                    .child(
                        "Tasks with dependencies wait for their prerequisites. Each task runs in \
                         .anuket/worktrees/<id> on branch anuket/task-<id> when the project is a git \
                         repository. The board is saved to .anuket/tasks.toml.",
                    ),
            ))
    }
}
