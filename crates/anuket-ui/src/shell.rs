//! GPUI native shell (enabled by the `gpui-shell` feature).
//!
//! Renders a top command bar, the active surface (Development, Agent Command
//! Center, Project Intelligence, Task Review, IDE, Git Studio, API Client,
//! Orchestrator, Tests, Workspace Health), a persistent activity panel and a
//! bottom status bar,
//! styled after the four design-brief mockups (Oboro IDE, Cursor 3, Codeflow,
//! TRAE).

mod activity;
mod api_client;
mod api_view;
mod command_center;
mod controls;
mod development;
mod git_studio;
mod git_view;
mod health_surface;
mod ide;
mod ide_view;
mod intelligence;
mod live;
mod mcp;
mod models;
mod notifications;
mod orchestrator;
mod palette;
mod palette_view;
mod preferences;
mod symbol_graph;
mod task_review;
mod tests_surface;
mod updater;
mod widgets;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anuket_ide::NotificationCategory;
use gpui::{
    App, Bounds, ClickEvent, Context, Div, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyBinding, ParentElement, Render, Stateful, Styled, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowOptions, actions, div, img, point, prelude::*, px, rgb,
    size,
};

use crate::theme;
use crate::{
    FunctionInfo, ShellController, Surface, UiModel, UpdateController, UpdateState,
    intelligence::functions_for_file,
};
pub(crate) use widgets::{
    beacon, hud_stat_chip, segmented_bar, stacked_ratio_bar, telemetry_sparkline,
};
use widgets::{dot, mono_font, status_colors, surface_dot, truncate, ui_font};

actions!(
    anuket_shell,
    [
        SurfaceDevelopment,
        SurfaceCommandCenter,
        SurfaceIntelligence,
        SurfaceTaskReview,
        SurfaceIde,
        SurfaceGit,
        SurfaceApi,
        SurfaceTaskBoard,
        SurfaceTests,
        SurfaceHealth,
        ToggleActivity,
        ToggleModels,
        NextSurface,
        PrevSurface,
        SaveFile,
        UndoEdit,
        RedoEdit,
        TriggerCompletions,
        FindReferences,
        RenameSymbol,
        DocumentSymbols,
        WorkspaceSymbols,
        SignatureHelp,
        FormatDocument,
        ToggleTerminal,
        RunExternalCheck,
        FocusExplorer,
        FocusSearch,
        FocusProblems,
        FocusExtensions,
        FocusMcp,
        FocusSdk,
        FocusContext,
        PinContext,
        ToggleNotifications,
        ToggleCommandPalette,
        SubmitAgentPrompt,
        FindInFile,
        ReplaceInFile,
        FindNextMatch,
        FindPrevMatch,
        SelectNextOccurrence,
        AddCursorAbove,
        AddCursorBelow,
        ToggleSplitEditor,
        MoveTabLeft,
        MoveTabRight,
        OpenQuickFile,
        OpenInlineComposer,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleTheme,
        ToggleFocusRings,
    ]
);

/// Per-write tool diff selected from a checklist row in Task Review.
pub(crate) struct ToolDiffView {
    pub tool: String,
    pub files: Vec<String>,
    pub diff: String,
}

/// Persisted split-pane dimensions stored in `<workspace>/.anuket/layout.json`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct LayoutPrefs {
    #[serde(default = "default_explorer_width")]
    pub(crate) explorer_width: f32,
    #[serde(default = "default_terminal_height")]
    pub(crate) terminal_height: f32,
    #[serde(default = "default_activity_width")]
    pub(crate) activity_width: f32,
}

fn default_explorer_width() -> f32 { 250.0 }
fn default_terminal_height() -> f32 { 220.0 }
fn default_activity_width() -> f32 { 292.0 }

impl Default for LayoutPrefs {
    fn default() -> Self {
        Self {
            explorer_width: default_explorer_width(),
            terminal_height: default_terminal_height(),
            activity_width: default_activity_width(),
        }
    }
}

impl LayoutPrefs {
    pub(crate) fn clamp(&mut self) {
        self.explorer_width = self.explorer_width.clamp(180.0, 520.0);
        self.terminal_height = self.terminal_height.clamp(120.0, 520.0);
        self.activity_width = self.activity_width.clamp(220.0, 520.0);
    }

    pub(crate) fn load(root: &str) -> Self {
        if root.trim().is_empty() {
            return Self::default();
        }
        let path = std::path::Path::new(root).join(".anuket").join("layout.json");
        let mut prefs: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        prefs.clamp();
        prefs
    }

    pub(crate) fn save(&self, root: &str) {
        if root.trim().is_empty() {
            return;
        }
        let dir = std::path::Path::new(root).join(".anuket");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(dir.join("layout.json"), text);
        }
    }
}

pub(crate) struct Shell {
    pub(crate) model: UiModel,
    pub(crate) show_activity: bool,
    pub(crate) show_models_panel: bool,
    pub(crate) show_combined_diff: bool,
    pub(crate) reasoning_expanded: bool,
    /// Show the unified diff instead of raw arguments for a pending approval.
    pub(crate) show_approval_diff: bool,
    /// Expand the chronological run timeline card in Task Review.
    pub(crate) timeline_expanded: bool,
    /// Pending tool-call key used to reset the approval view on a new call.
    pub(crate) last_pending_key: Option<String>,
    pub(crate) selected_tool_diff: Option<ToolDiffView>,
    pub(crate) explorer_tab: u8,
    pub(crate) selected_review: usize,
    pub(crate) selected_task: usize,
    pub(crate) selected_node: Option<String>,
    pub(crate) selected_functions: Vec<FunctionInfo>,
    pub(crate) collapsed_dirs: HashSet<String>,
    pub(crate) show_terminal: bool,
    pub(crate) intelligence_view: u8,
    pub(crate) color_mode: u8,
    pub(crate) inspector_tab: u8,
    pub(crate) show_connections: bool,
    pub(crate) diff_mode: u8,
    pub(crate) source_doc: Option<crate::OpenDocument>,
    pub(crate) ide: ide::IdeState,
    pub(crate) git: git_studio::GitState,
    pub(crate) api: api_client::ApiState,
    pub(crate) orchestrator: orchestrator::OrchestratorState,
    pub(crate) tests: tests_surface::TestsState,
    pub(crate) symbol_graph: symbol_graph::SymbolGraphState,
    pub(crate) index_watch: crate::index_watch::IndexWatchState,
    pub(crate) health: health_surface::HealthState,
    pub(crate) palette: palette::PaletteState,
    pub(crate) show_notifications: bool,
    pub(crate) notification_filter: Option<NotificationCategory>,
    pub(crate) controller: Option<Arc<dyn ShellController>>,
    pub(crate) update_controller: Option<Arc<dyn UpdateController>>,
    pub(crate) updater_state: UpdateState,
    pub(crate) show_updater: bool,
    pub(crate) updater_quit_pending: bool,
    pub(crate) prompt_draft: String,
    pub(crate) prompt_focused: bool,
    pub(crate) agent_status: Option<String>,
    pub(crate) layout: LayoutPrefs,
    pub(crate) prefs: crate::prefs::UiPrefs,
    /// Zoom percentage last pushed into `Window::set_rem_size`.
    pub(crate) applied_zoom_percent: u32,
    focus_handle: FocusHandle,
}

impl Shell {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        model: UiModel,
        controller: Option<Arc<dyn ShellController>>,
        update_controller: Option<Arc<dyn UpdateController>>,
    ) -> Self {
        let selected_node = model.scan.selected_file.clone();
        let selected_functions = model.scan.selected_functions.clone();
        let selected_task = model
            .tasks
            .iter()
            .position(|task| task.current)
            .unwrap_or(0);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let layout = LayoutPrefs::load(&model.project_root);
        let mut prefs = crate::prefs::UiPrefs::load(&model.project_root);
        prefs.clamp();
        Self::apply_pref_globals(&prefs);
        window.set_rem_size(px(prefs.rem_size_px()));
        let applied_zoom_percent = prefs.zoom_percent;
        let mut shell = Self {
            model,
            show_activity: true,
            show_models_panel: false,
            show_combined_diff: false,
            reasoning_expanded: false,
            show_approval_diff: true,
            timeline_expanded: false,
            last_pending_key: None,
            selected_tool_diff: None,
            explorer_tab: 0,
            selected_review: 0,
            selected_task,
            selected_node,
            selected_functions,
            collapsed_dirs: HashSet::new(),
            show_terminal: false,
            intelligence_view: 0,
            color_mode: 0,
            inspector_tab: 0,
            show_connections: false,
            diff_mode: 0,
            source_doc: None,
            ide: ide::IdeState::new(),
            git: git_studio::GitState::new(),
            api: api_client::ApiState::new(),
            orchestrator: orchestrator::OrchestratorState::new(),
            tests: tests_surface::TestsState::new(),
            symbol_graph: symbol_graph::SymbolGraphState::new(),
            index_watch: crate::index_watch::IndexWatchState::with_enabled(prefs.index_watch),
            health: health_surface::HealthState::new(),
            palette: palette::PaletteState::new(),
            show_notifications: false,
            notification_filter: None,
            controller,
            update_controller,
            updater_state: UpdateState::default(),
            show_updater: false,
            updater_quit_pending: false,
            prompt_draft: String::new(),
            prompt_focused: false,
            agent_status: None,
            layout,
            prefs,
            applied_zoom_percent,
            focus_handle,
        };
        shell.spawn_terminal_poller(cx);
        match shell.model.active {
            Surface::Ide => shell.prepare_ide_focus(cx),
            Surface::GitStudio => shell.prepare_git_surface(cx),
            Surface::ApiClient => shell.prepare_api_surface(cx),
            Surface::TaskBoard => shell.prepare_orchestrator_surface(cx),
            Surface::TestExplorer => shell.prepare_tests_surface(cx),
            Surface::WorkspaceHealth => shell.prepare_health_surface(cx),
            Surface::ProjectIntelligence => shell.symbol_graph_ensure_index(cx),
            _ => {}
        }
        shell
    }

    fn switch_surface(&mut self, surface: Surface, cx: &mut Context<Self>) {
        self.switch_surface_with_handoff(surface, cx);
    }

    fn cycle_surface(&mut self, delta: isize, cx: &mut Context<Self>) {
        let current = Surface::ALL
            .iter()
            .position(|surface| *surface == self.model.active)
            .unwrap_or(0) as isize;
        let len = Surface::ALL.len() as isize;
        let next = (((current + delta) % len) + len) % len;
        self.switch_surface_with_handoff(Surface::ALL[next as usize], cx);
    }

    pub(crate) fn open_file(&mut self, relative: String) {
        let path = PathBuf::from(&self.model.project_root).join(&relative);
        if let Ok(text) = fs::read_to_string(&path) {
            let capped: String = text.lines().take(450).collect::<Vec<_>>().join("\n");
            self.model.open_document = Some(crate::OpenDocument {
                language: language_for_path(&relative).to_string(),
                path: relative,
                text: capped,
            });
        }
    }

    pub(crate) fn select_intelligence_file(&mut self, relative: String) {
        self.selected_node = Some(relative.clone());
        self.inspector_tab = 0;
        self.show_connections = false;
        let root = PathBuf::from(&self.model.project_root);
        self.selected_functions = functions_for_file(&root, &relative);
        self.open_file(relative);
    }

    pub(crate) fn selected_task_summary(&self) -> Option<&crate::TaskSummary> {
        if self.model.tasks.is_empty() {
            return None;
        }
        let index = self.selected_task.min(self.model.tasks.len() - 1);
        self.model.tasks.get(index)
    }

    pub(crate) fn active_review_files(&self) -> Vec<crate::ReviewFile> {
        self.selected_task_summary()
            .map(|task| task.review_files.clone())
            .unwrap_or_else(|| self.model.review_files.clone())
    }

    pub(crate) fn selected_review_path(&self) -> String {
        let files = self.active_review_files();
        if files.is_empty() {
            return self
                .model
                .open_document
                .as_ref()
                .map(|doc| doc.path.clone())
                .unwrap_or_default();
        }
        let index = self.selected_review.min(files.len().saturating_sub(1));
        files[index].path.clone()
    }

    pub(crate) fn select_review_file(&mut self, index: usize) {
        self.selected_review = index;
        self.selected_tool_diff = None;
        self.show_combined_diff = false;
        if self.diff_mode == 2 {
            let path = self.selected_review_path();
            self.load_source_doc(&path);
        }
    }

    /// Show the unified diff produced by one specific write tool call (clicked
    /// from a checklist item in Task Review).
    pub(crate) fn select_tool_diff(&mut self, tool: String, files: Vec<String>, diff: String) {
        self.selected_tool_diff = Some(ToolDiffView { tool, files, diff });
        self.show_combined_diff = false;
    }

    pub(crate) fn toggle_combined_diff(&mut self) {
        self.show_combined_diff = !self.show_combined_diff;
        if self.show_combined_diff {
            self.selected_tool_diff = None;
        }
    }

    /// Run review for the selected task (falling back to the current session).
    pub(crate) fn active_run_review(&self) -> Option<crate::RunReviewView> {
        self.selected_task_summary()
            .and_then(|task| task.run_review.clone())
            .or_else(|| self.model.run_review.clone())
    }

    /// Minimized reasoning turns for the selected task.
    pub(crate) fn active_reasoning(&self) -> Vec<crate::ReasoningTurn> {
        self.selected_task_summary()
            .map(|task| task.reasoning_turns.clone())
            .filter(|turns| !turns.is_empty())
            .unwrap_or_else(|| self.model.reasoning_turns.clone())
    }

    /// Combined diff of every write in the selected task's session.
    pub(crate) fn active_combined_diff(&self) -> String {
        self.selected_task_summary()
            .map(|task| task.combined_diff.clone())
            .filter(|diff| !diff.trim().is_empty())
            .unwrap_or_else(|| self.model.combined_diff.clone())
    }

    pub(crate) fn select_diff_mode(&mut self, mode: u8) {
        self.diff_mode = mode;
        if mode == 2 {
            let path = self.selected_review_path();
            self.load_source_doc(&path);
        }
    }

    pub(crate) fn load_source_doc(&mut self, relative: &str) {
        if relative.is_empty() {
            self.source_doc = None;
            return;
        }
        let path = PathBuf::from(&self.model.project_root).join(relative);
        self.source_doc = read_doc(&path, relative);
    }

    /// Re-scan the workspace and refresh the explorer, branch, open file and
    /// intelligence graph from disk (used by Refresh / Analyze).
    pub(crate) fn refresh_workspace(&mut self) {
        let root = PathBuf::from(&self.model.project_root);
        let scan = crate::intelligence::scan_project(&root);
        let previous = self
            .model
            .open_document
            .as_ref()
            .map(|doc| doc.path.clone());
        if let Some(relative) = previous.filter(|relative| root.join(relative).is_file()) {
            self.model.open_document = read_doc(&root.join(&relative), &relative);
        } else {
            self.model.open_document = scan
                .selected_file
                .as_ref()
                .and_then(|relative| read_doc(&root.join(relative), relative));
        }
        let selected = self
            .selected_node
            .clone()
            .filter(|relative| root.join(relative).is_file())
            .or_else(|| scan.selected_file.clone());
        if let Some(relative) = selected.as_ref() {
            self.selected_functions = functions_for_file(&root, relative);
        } else {
            self.selected_functions.clear();
        }
        self.selected_node = selected;
        self.model.branch = read_git_branch(&root);
        self.model.explorer = scan.explorer.clone();
        self.model.scan = scan;
        if self.diff_mode == 2 {
            let path = self.selected_review_path();
            self.load_source_doc(&path);
        }
        if let Some(doc) = &self.source_doc {
            if !root.join(&doc.path).is_file() {
                self.source_doc = None;
            }
        }
        self.collapsed_dirs
            .retain(|dir| root.join(dir).is_dir());
    }

    /// Reset the intelligence inspector and visualization to scan defaults.
    pub(crate) fn reset_intelligence(&mut self) {
        let scan = &self.model.scan;
        self.selected_node = scan.selected_file.clone();
        self.selected_functions = scan.selected_functions.clone();
        self.intelligence_view = 0;
        self.color_mode = 0;
        self.inspector_tab = 0;
        self.show_connections = false;
    }

    fn surface_bg(&self) -> u32 {
        match self.model.active {
            Surface::Development => theme::bg_deep(),
            Surface::AgentCommandCenter => theme::cc_bg(),
            Surface::ProjectIntelligence => theme::pi_bg(),
            Surface::TaskReview => theme::tr_bg(),
            Surface::Ide => theme::bg_deep(),
            Surface::GitStudio => theme::bg_deep(),
            Surface::ApiClient => theme::bg_deep(),
            Surface::TaskBoard => theme::bg_deep(),
            Surface::TestExplorer => theme::bg_deep(),
            Surface::WorkspaceHealth => theme::bg_deep(),
        }
    }

    fn surface_text(&self) -> u32 {
        match self.model.active {
            Surface::Development => theme::text(),
            Surface::AgentCommandCenter => theme::cc_text(),
            Surface::ProjectIntelligence => theme::pi_text(),
            Surface::TaskReview => theme::tr_text(),
            Surface::Ide => theme::text(),
            Surface::GitStudio => theme::text(),
            Surface::ApiClient => theme::text(),
            Surface::TaskBoard => theme::text(),
            Surface::TestExplorer => theme::text(),
            Surface::WorkspaceHealth => theme::text(),
        }
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let accent = theme::surface_accent(self.model.active);

        let brand = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(img("icons/anuket.png").w(px(24.)).h(px(24.)))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::text()))
                    .child("ANUKET"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(theme::bg_card()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .child(dot(accent, 7.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::text_soft()))
                            .whitespace_nowrap()
                            .child(truncate(&self.model.project_name, 22)),
                    ),
            );

        let mut tabs = div().flex().flex_row().items_center().gap_1();
        for surface in Surface::ALL {
            let active = self.model.active == surface;
            let tab_accent = theme::surface_accent(surface);
            let mut tab = div()
                .id(format!("surface-tab-{}", surface.label()))
                .flex_none()
                .whitespace_nowrap()
                .px_2()
                .py(px(5.))
                .rounded_md()
                .cursor_pointer()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .child(surface.label());
            if active {
                tab = tab
                    .bg(rgb(theme::bg_card()))
                    .text_color(rgb(tab_accent))
                    .border_1()
                    .border_color(rgb(theme::border_strong()));
            } else {
                tab = tab
                    .text_color(rgb(theme::text_muted()))
                    .hover(|style| style.bg(rgb(theme::bg_card())).text_color(rgb(theme::text())));
            }
            tabs = tabs.child(tab.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.switch_surface(surface, cx);
            })));
        }

        let pending = self.model.pending_approval.as_ref().map(|pending| {
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme::amber_soft()))
                .border_1()
                .border_color(rgb(theme::amber_border()))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::amber()))
                .child(format!("APPROVAL · {}", pending.tool))
        });

        let (status_fg, _, status_border) = status_colors(&self.model.session_status);
        let activity_count = self.model.activity_items.len();
        let show_activity = self.show_activity;
        let activity_button = div()
            .id("toggle-activity")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(5.))
            .rounded_md()
            .cursor_pointer()
            .bg(if show_activity {
                rgb(theme::bg_card())
            } else {
                rgb(theme::bg_panel())
            })
            .border_1()
            .border_color(rgb(theme::border()))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(surface_dot(if show_activity {
                accent
            } else {
                theme::text_dim()
            }))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::text_soft()))
                    .child(format!("Activity {activity_count}")),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.show_activity = !this.show_activity;
                cx.notify();
            }));

        let show_models = self.show_models_panel;
        let is_subscription = self.model.provider.starts_with("subscription:");
        let models_button = div()
            .id("toggle-models")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(5.))
            .rounded_md()
            .cursor_pointer()
            .bg(if show_models {
                rgb(theme::bg_card())
            } else {
                rgb(theme::bg_panel())
            })
            .border_1()
            .border_color(rgb(if is_subscription {
                theme::amber_border()
            } else {
                theme::border()
            }))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(surface_dot(if show_models {
                accent
            } else {
                theme::text_dim()
            }))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::text_soft()))
                    .child(if is_subscription {
                        "Models · Subscription".to_string()
                    } else {
                        "Models".to_string()
                    }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.show_models_panel = !this.show_models_panel;
                cx.notify();
            }));

        let palette_button = div()
            .id("open-palette")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(5.))
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .hover(|style| {
                style
                    .bg(rgb(theme::purple_soft()))
                    .border_color(rgb(theme::purple_border()))
            })
            .child(
                div()
                    .font_family(mono_font())
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::purple()))
                    .child("⌘"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::text_soft()))
                    .child("Palette"),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.palette_open(cx);
            }));

        let right = div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_2()
            .when_some(pending, |el, pending| el.child(pending))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(5.))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(status_border))
                    .child(beacon(status_fg, 6.))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .whitespace_nowrap()
                            .child(truncate(&self.model.session_label, 22)),
                    ),
            )
            .child(palette_button)
            .child(models_button)
            .child(activity_button)
            .child(self.render_bell(cx));

        div()
            .h(px(46.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .min_w_0()
            .overflow_hidden()
            .px_3()
            .gap_3()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .child(brand)
            .child(
                div()
                    .id("top-surface-tabs-scroll")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_start()
                    .child(tabs),
            )
            .child(right)
    }

    /// App-drawn titlebar shown in place of the native caption. It carries the
    /// Anuket mark, the window title and native drag / minimize / maximize /
    /// close hit-test regions (handled by the platform window).
    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let maximized = window.is_maximized();
        let drag = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .pl_3()
            .window_control_area(WindowControlArea::Drag)
            .child(img("icons/anuket.png").w(px(18.)).h(px(18.)))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text_soft()))
                    .child("Anuket"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("·  local-first unified agentic IDE"),
            );
        let control = |id: &'static str,
                       glyph: &'static str,
                       area: WindowControlArea,
                       close: bool|
         -> Stateful<Div> {
            let button = div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgb(theme::text_muted()))
                .window_control_area(area);
            let button = if close {
                button.hover(|style| style.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff)))
            } else {
                button.hover(|style| {
                    style
                        .bg(rgb(theme::bg_card_hover()))
                        .text_color(rgb(theme::text()))
                })
            };
            button.child(glyph)
        };
        div()
            .h(px(32.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .bg(rgb(theme::bg_deep()))
            .border_b_1()
            .border_color(rgb(theme::border_soft()))
            .child(drag)
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pr_2()
                    .child(self.render_updater_indicator(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .flex_none()
                    .child(control("titlebar-min", "─", WindowControlArea::Min, false))
                    .child(control(
                        "titlebar-max",
                        if maximized { "❐" } else { "□" },
                        WindowControlArea::Max,
                        false,
                    ))
                    .child(control("titlebar-close", "✕", WindowControlArea::Close, true)),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let accent = theme::surface_accent(self.model.active);
        let scan = &self.model.scan;
        let mut left = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme::text_soft()))
                    .child(format!("◈ {}", self.model.branch)),
            )
            .child(
                div()
                    .text_color(rgb(theme::text_dim()))
                    .child(truncate(&self.model.project_root, 52)),
            );
        if self.model.active == Surface::Ide {
            let counts = self.model.ide_handoff.diagnostic_counts();
            let active_info = self
                .ide
                .active_tab
                .and_then(|idx| self.ide.tabs.get(idx))
                .map(|tab| {
                    format!(
                        "{} · {} · Ln {}, Col {}",
                        truncate(&tab.path, 38),
                        tab.language_id,
                        tab.cursor_row + 1,
                        tab.cursor_col + 1
                    )
                })
                .unwrap_or_else(|| "no open file".to_string());
            left = left
                .child(div().text_color(rgb(theme::purple())).child(active_info))
                .child(
                    div()
                        .text_color(rgb(if counts.errors > 0 {
                            theme::red()
                        } else {
                            theme::text_dim()
                        }))
                        .child(format!("✖ {}", counts.errors)),
                )
                .child(
                    div()
                        .text_color(rgb(if counts.warnings > 0 {
                            theme::amber()
                        } else {
                            theme::text_dim()
                        }))
                        .child(format!("▲ {}", counts.warnings)),
                );
        } else {
            left = left.child(
                div()
                    .text_color(rgb(theme::text_dim()))
                    .child(format!(
                        "provider: {} · model: {} · {} tok",
                        self.model.provider, self.model.model, self.model.usage.total_tokens
                    )),
            );
        }
        let spark_seed = [
            scan.total_files.min(12) as u32,
            scan.edges.len().min(12) as u32,
            self.model.tool_runs.len().min(12) as u32,
            self.model.changed_files.len().min(12) as u32,
            self.model.activity_items.len().min(12) as u32,
            self.model.review_files.len().min(12) as u32,
        ];
        let right = div()
            .flex()
            .flex_row()
            .flex_none()
            .whitespace_nowrap()
            .items_center()
            .gap_3()
            .child(telemetry_sparkline(&spark_seed, accent, 12.0))
            .child(div().text_color(rgb(accent)).child(format!(
                "{} files · {} links · {} changes",
                scan.total_files,
                scan.links,
                self.model.review_files.len()
            )))
            .child(div().text_color(rgb(theme::text_dim())).child(format!(
                "{} events · {}",
                self.model.activity_feed.len(),
                self.model.session_status
            )))
            .child(
                div()
                    .text_color(rgb(theme::text_dim()))
                    .child(if self.model.active == Surface::Ide {
                        "Ctrl+1..9 surfaces · Ctrl+P files · Ctrl+Shift+P palette · Ctrl+F find · Ctrl+D next match · Ctrl+\\ split · Ctrl+S save · Ctrl+` terminal"
                    } else {
                        "Ctrl+1..9 surfaces · Ctrl+Shift+P palette · Ctrl+B activity · Ctrl+M models · Ctrl+Shift+N notifications"
                    }),
            )
            .child(self.render_watch_chip(cx))
            .child(self.render_theme_zoom_chip(cx))
            .child(self.render_version_chip(cx));

        div()
            .h(px(26.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .text_xs()
            .child(left)
            .child(right)
    }

    /// Warning/stop strip for the most recent usage-safety guardrail notice.
    fn render_guardrail_banner(&self) -> Option<Div> {
        let banner = self.model.guardrail_banner.as_ref()?;
        let is_limit = self
            .model
            .guardrails
            .last()
            .map(|notice| notice.level.eq_ignore_ascii_case("limit"))
            .unwrap_or(false);
        let (fg, bg, border) = if is_limit {
            (theme::red(), theme::red_soft(), theme::red())
        } else {
            (theme::amber(), theme::amber_soft(), theme::amber_border())
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(5.))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(border))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(fg))
                        .child(if is_limit {
                            "GUARDRAIL STOP"
                        } else {
                            "GUARDRAIL WARNING"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::text_soft()))
                        .child(truncate(banner, 170)),
                ),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Reconcile the window rem size with the persisted UI zoom before any
        // element is built; rem-based typography and spacing scale with it.
        if self.applied_zoom_percent != self.prefs.zoom_percent {
            window.set_rem_size(px(self.prefs.rem_size_px()));
            self.applied_zoom_percent = self.prefs.zoom_percent;
        }
        let bg = self.surface_bg();
        let text = self.surface_text();
        let main = match self.model.active {
            Surface::Development => self.render_development(cx),
            Surface::AgentCommandCenter => self.render_command_center(cx),
            Surface::ProjectIntelligence => self.render_intelligence(cx),
            Surface::TaskReview => self.render_task_review(cx),
            Surface::Ide => self.render_ide(cx),
            Surface::GitStudio => self.render_git_studio(cx),
            Surface::ApiClient => self.render_api_client(cx),
            Surface::TaskBoard => self.render_orchestrator(cx),
            Surface::TestExplorer => self.render_tests_surface(cx),
            Surface::WorkspaceHealth => self.render_health_surface(cx),
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(bg))
            .text_color(rgb(text))
            .font_family(ui_font())
            .text_sm()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _window, cx| {
                if this.palette.open {
                    this.handle_palette_key(event, cx);
                    return;
                }
                if this.prompt_focused && this.handle_agent_key(event, cx) {
                    return;
                }
                if this.show_notifications && event.keystroke.key == "escape" {
                    this.show_notifications = false;
                    cx.notify();
                    return;
                }
                if this.show_updater && event.keystroke.key == "escape" {
                    this.show_updater = false;
                    cx.notify();
                    return;
                }
                match this.model.active {
                    Surface::Ide => this.handle_ide_key(event, cx),
                    Surface::GitStudio => this.handle_git_key(event, cx),
                    Surface::ApiClient => this.handle_api_key(event, cx),
                    Surface::TaskBoard => {
                        this.handle_orchestrator_key(event, cx);
                    }
                    Surface::TestExplorer => {
                        this.handle_tests_key(event, cx);
                    }
                    Surface::WorkspaceHealth => {
                        this.handle_health_key(event, cx);
                    }
                    Surface::ProjectIntelligence => {
                        this.handle_symbol_graph_key(event, cx);
                    }
                    _ => {}
                }
            }))
            .on_action(cx.listener(|this, _: &SurfaceDevelopment, _window, cx| {
                this.switch_surface(Surface::Development, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceCommandCenter, _window, cx| {
                this.switch_surface(Surface::AgentCommandCenter, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceIntelligence, _window, cx| {
                this.switch_surface(Surface::ProjectIntelligence, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceTaskReview, _window, cx| {
                this.switch_surface(Surface::TaskReview, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceIde, _window, cx| {
                this.switch_surface(Surface::Ide, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceGit, _window, cx| {
                this.switch_surface(Surface::GitStudio, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceApi, _window, cx| {
                this.switch_surface(Surface::ApiClient, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceTaskBoard, _window, cx| {
                this.switch_surface(Surface::TaskBoard, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceTests, _window, cx| {
                this.switch_surface(Surface::TestExplorer, cx);
            }))
            .on_action(cx.listener(|this, _: &SurfaceHealth, _window, cx| {
                this.switch_surface(Surface::WorkspaceHealth, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveFile, _window, cx| {
                this.ide_save_active(cx);
            }))
            .on_action(cx.listener(|this, _: &UndoEdit, _window, cx| {
                this.ide_undo(cx);
            }))
            .on_action(cx.listener(|this, _: &RedoEdit, _window, cx| {
                this.ide_redo(cx);
            }))
            .on_action(cx.listener(|this, _: &TriggerCompletions, _window, cx| {
                this.ide_trigger_completions(cx);
            }))
            .on_action(cx.listener(|this, _: &FindReferences, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_references(cx);
            }))
            .on_action(cx.listener(|this, _: &RenameSymbol, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_rename(cx);
            }))
            .on_action(cx.listener(|this, _: &DocumentSymbols, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_document_symbols(cx);
            }))
            .on_action(cx.listener(|this, _: &WorkspaceSymbols, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_workspace_symbols(cx);
            }))
            .on_action(cx.listener(|this, _: &SignatureHelp, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_signature_help(cx);
            }))
            .on_action(cx.listener(|this, _: &FormatDocument, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_lsp_format(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminal, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active == Surface::Ide {
                    this.ide_toggle_terminal(cx);
                } else {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                    this.ide.show_terminal = true;
                    this.ide.focus = ide::IdeFocus::Terminal;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &RunExternalCheck, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_check_active_external(cx);
            }))
            .on_action(cx.listener(|this, _: &PinContext, _window, cx| {
                if this.palette.open {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_pin_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusExplorer, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Explorer, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Search, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusProblems, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Problems, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusExtensions, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Extensions, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusMcp, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Mcp, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSdk, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Sdk, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusContext, _window, cx| {
                this.ide_focus_panel(ide::IdePanel::Context, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleNotifications, _window, cx| {
                if this.palette.open {
                    return;
                }
                this.show_notifications = !this.show_notifications;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleActivity, _window, cx| {
                if this.palette.open {
                    return;
                }
                this.show_activity = !this.show_activity;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleModels, _window, cx| {
                if this.palette.open {
                    return;
                }
                this.show_models_panel = !this.show_models_panel;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, _window, cx| {
                this.palette_toggle(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenQuickFile, _window, cx| {
                // Works while the palette is open too: switches into file-only
                // mode, or closes the palette when already there.
                this.palette_open_files(cx);
            }))
            .on_action(cx.listener(|this, _: &FindInFile, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_find_open(false, cx);
            }))
            .on_action(cx.listener(|this, _: &ReplaceInFile, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_find_open(true, cx);
            }))
            .on_action(cx.listener(|this, _: &FindNextMatch, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_find_next(1, cx);
            }))
            .on_action(cx.listener(|this, _: &FindPrevMatch, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                if this.model.active != Surface::Ide {
                    this.switch_surface_with_handoff(Surface::Ide, cx);
                }
                this.ide_find_next(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNextOccurrence, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_select_next_occurrence(cx);
            }))
            .on_action(cx.listener(|this, _: &AddCursorAbove, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_add_cursor_vertical(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &AddCursorBelow, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_add_cursor_vertical(1, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSplitEditor, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_toggle_split(cx);
            }))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_move_active_tab(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveTabRight, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_move_active_tab(1, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInlineComposer, _window, cx| {
                if this.palette.open || this.prompt_focused {
                    return;
                }
                this.ide_inline_toggle(cx);
            }))
            .on_action(cx.listener(|this, _: &SubmitAgentPrompt, _window, cx| {
                this.submit_agent_prompt(cx);
            }))
            .on_action(cx.listener(|this, _: &NextSurface, _window, cx| {
                this.cycle_surface(1, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevSurface, _window, cx| {
                this.cycle_surface(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _window, cx| {
                this.prefs_zoom_in(cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _window, cx| {
                this.prefs_zoom_out(cx);
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, _window, cx| {
                this.prefs_zoom_reset(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _window, cx| {
                this.prefs_cycle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFocusRings, _window, cx| {
                this.prefs_toggle_focus_rings(cx);
            }))
            .child(self.render_titlebar(window, cx))
            .child(self.render_top_bar(cx))
            .when_some(self.render_guardrail_banner(), |el, banner| {
                el.child(banner)
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(self.show_models_panel, |el| {
                        el.child(self.render_models_panel(cx))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(main),
                    )
                    .when(self.show_activity, |el| {
                        el.child(self.render_activity_panel(cx))
                    }),
            )
            .when_some(self.render_agent_bar(cx), |el, bar| el.child(bar))
            .child(self.render_status_bar(cx))
            .when_some(self.render_notifications_drawer(cx), |el, drawer| {
                el.child(drawer)
            })
            .when_some(self.render_updater_panel(cx), |el, panel| {
                el.child(panel)
            })
            .when_some(self.render_palette(cx), |el, palette| {
                el.child(palette)
            })
    }
}

/// UI assets embedded into the binary (currently the Anuket mark shown in the
/// titlebar and top-bar brand).
struct AnuketAssets;

impl gpui::AssetSource for AnuketAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/anuket.png" => Some(std::borrow::Cow::Borrowed(
                include_bytes!("../../../assets/icons/anuket.png") as &'static [u8],
            )),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(Vec::new())
    }
}

pub fn run(
    model: UiModel,
    controller: Option<Arc<dyn ShellController>>,
    update_controller: Option<Arc<dyn UpdateController>>,
) -> anyhow::Result<()> {
    gpui_platform::application()
        .with_assets(AnuketAssets)
        .run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-1", SurfaceDevelopment, None),
            KeyBinding::new("ctrl-2", SurfaceCommandCenter, None),
            KeyBinding::new("ctrl-3", SurfaceIntelligence, None),
            KeyBinding::new("ctrl-4", SurfaceTaskReview, None),
            KeyBinding::new("ctrl-5", SurfaceIde, None),
            KeyBinding::new("ctrl-6", SurfaceGit, None),
            KeyBinding::new("ctrl-7", SurfaceApi, None),
            KeyBinding::new("ctrl-8", SurfaceTaskBoard, None),
            KeyBinding::new("ctrl-9", SurfaceTests, None),
            KeyBinding::new("ctrl-0", SurfaceHealth, None),
            KeyBinding::new("ctrl-b", ToggleActivity, None),
            KeyBinding::new("ctrl-m", ToggleModels, None),
            KeyBinding::new("ctrl-tab", NextSurface, None),
            KeyBinding::new("ctrl-shift-tab", PrevSurface, None),
            KeyBinding::new("ctrl-s", SaveFile, None),
            KeyBinding::new("ctrl-z", UndoEdit, None),
            KeyBinding::new("ctrl-y", RedoEdit, None),
            KeyBinding::new("ctrl-shift-z", RedoEdit, None),
            KeyBinding::new("ctrl-space", TriggerCompletions, None),
            KeyBinding::new("f2", RenameSymbol, None),
            KeyBinding::new("shift-f12", FindReferences, None),
            KeyBinding::new("ctrl-shift-o", DocumentSymbols, None),
            KeyBinding::new("ctrl-t", WorkspaceSymbols, None),
            KeyBinding::new("ctrl-shift-space", SignatureHelp, None),
            KeyBinding::new("ctrl-alt-shift-f", FormatDocument, None),
            KeyBinding::new("ctrl-`", ToggleTerminal, None),
            KeyBinding::new("ctrl-shift-i", RunExternalCheck, None),
            KeyBinding::new("ctrl-shift-e", FocusExplorer, None),
            KeyBinding::new("ctrl-shift-f", FocusSearch, None),
            KeyBinding::new("ctrl-shift-m", FocusProblems, None),
            KeyBinding::new("ctrl-shift-x", FocusExtensions, None),
            KeyBinding::new("ctrl-shift-l", FocusMcp, None),
            KeyBinding::new("ctrl-shift-k", FocusSdk, None),
            KeyBinding::new("ctrl-shift-h", FocusContext, None),
            KeyBinding::new("ctrl-shift-n", ToggleNotifications, None),
            KeyBinding::new("ctrl-shift-p", ToggleCommandPalette, None),
            KeyBinding::new("ctrl-p", OpenQuickFile, None),
            KeyBinding::new("ctrl-f", FindInFile, None),
            KeyBinding::new("ctrl-h", ReplaceInFile, None),
            KeyBinding::new("f3", FindNextMatch, None),
            KeyBinding::new("shift-f3", FindPrevMatch, None),
            KeyBinding::new("ctrl-d", SelectNextOccurrence, None),
            KeyBinding::new("ctrl-alt-up", AddCursorAbove, None),
            KeyBinding::new("ctrl-alt-down", AddCursorBelow, None),
            KeyBinding::new("ctrl-\\", ToggleSplitEditor, None),
            KeyBinding::new("ctrl-alt-left", MoveTabLeft, None),
            KeyBinding::new("ctrl-alt-right", MoveTabRight, None),
            KeyBinding::new("ctrl-k", OpenInlineComposer, None),
            KeyBinding::new("ctrl-enter", SubmitAgentPrompt, None),
            KeyBinding::new("f1", ToggleCommandPalette, None),
            KeyBinding::new("ctrl-=", ZoomIn, None),
            KeyBinding::new("ctrl--", ZoomOut, None),
            KeyBinding::new("ctrl-shift-0", ResetZoom, None),
            KeyBinding::new("ctrl-alt-t", ToggleTheme, None),
            KeyBinding::new("ctrl-alt-f", ToggleFocusRings, None),
        ]);
        let bounds = initial_bounds(cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1180.0), px(720.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Anuket".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| Shell::new(window, cx, model, controller, update_controller))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

fn initial_bounds(cx: &mut App) -> Bounds<gpui::Pixels> {
    let target_width = 1560.0_f32;
    let target_height = 960.0_f32;
    let Some(display) = cx.primary_display() else {
        return Bounds::centered(None, size(px(target_width), px(target_height)), cx);
    };
    let visible = display.visible_bounds();
    let avail_width = f32::from(visible.size.width);
    let avail_height = f32::from(visible.size.height);
    let width = target_width.min((avail_width - 24.0).max(640.0));
    let height = target_height.min((avail_height - 24.0).max(480.0));
    let origin = point(
        visible.origin.x + px(((avail_width - width) / 2.0).max(0.0)),
        visible.origin.y + px(((avail_height - height) / 2.0).max(0.0)),
    );
    Bounds {
        origin,
        size: size(px(width), px(height)),
    }
}

fn read_doc(path: &Path, relative: &str) -> Option<crate::OpenDocument> {
    let text = fs::read_to_string(path).ok()?;
    let capped: String = text.lines().take(450).collect::<Vec<_>>().join("\n");
    Some(crate::OpenDocument {
        language: language_for_path(relative).to_string(),
        path: relative.to_string(),
        text: capped,
    })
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

pub(crate) fn language_for_path(path: &str) -> &'static str {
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

/// Shared code preview used by the Development and Command Center surfaces.
pub(crate) fn preview_code_block(
    text: &str,
    start_line: usize,
    max_lines: usize,
    line_width: f32,
    text_width: f32,
) -> Div {
    let mut container = div().flex().flex_col();
    for (offset, line) in text.lines().skip(start_line).take(max_lines).enumerate() {
        let number = start_line + offset + 1;
        let color = widgets::code_color_for_line(line);
        container = container.child(
            div()
                .flex()
                .flex_row()
                .child(
                    div()
                        .w(px(line_width))
                        .flex_none()
                        .text_right()
                        .pr_2()
                        .font_family(mono_font())
                        .text_xs()
                        .line_height(px(18.))
                        .text_color(rgb(theme::text_dim()))
                        .child(number.to_string()),
                )
                .child(
                    div()
                        .w(px(text_width))
                        .flex_none()
                        .font_family(mono_font())
                        .text_xs()
                        .line_height(px(18.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_color(rgb(color))
                        .child(line.to_string()),
                ),
        );
    }
    container
}
