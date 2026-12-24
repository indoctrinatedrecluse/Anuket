//! Symbol graph view for Project Intelligence.
//!
//! Builds (or reuses) an `anuket_project::ProjectIndex` on a worker thread,
//! offers ranked symbol lookup with a suggestion dropdown, and renders the
//! selected symbol's callers/callees/tests/dependencies as a canvas graph plus
//! grouped relation lists. Clicking a relation opens the file in the IDE.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use anuket_project::intelligence::{
    GraphRelation, ProjectIndex, ProjectSymbol, SymbolGraphReport,
};
use gpui::{
    ClickEvent, Context, Div, FontWeight, KeyDownEvent, PathBuilder, ScrollHandle, canvas, div,
    point, prelude::*, px, rgb, rgba,
};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::controls::{BtnTone, button, text_field};
use crate::shell::ide::char_input;
use crate::shell::widgets::{mono_font, truncate};
use crate::theme;

pub(crate) const SYMBOL_GRAPH_W: f32 = 760.0;
pub(crate) const SYMBOL_GRAPH_H: f32 = 440.0;
const SYMBOL_GRAPH_MAX_PER_BUCKET: usize = 6;
const SYMBOL_GRAPH_MAX_SUGGESTIONS: usize = 8;
const SYMBOL_GRAPH_EDGE_X: f32 = 118.0;
const SYMBOL_GRAPH_VERTICAL_PAD: f32 = 34.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymbolSide {
    Left,
    Right,
}

/// One placed relation node around the focused symbol on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SymbolGraphNode {
    pub side: SymbolSide,
    pub label: String,
    pub relation: String,
    pub file: String,
    pub line: Option<usize>,
    /// True when the relation points at a file rather than a symbol.
    pub is_file: bool,
    pub x: f32,
    pub y: f32,
    pub color: u32,
}

pub(crate) fn relation_color(relation: &str) -> u32 {
    match relation {
        "caller" => theme::cyan(),
        "test" => theme::green(),
        "dependent" => theme::amber(),
        "callee" => theme::blue(),
        "dependency" => theme::orange(),
        _ => theme::purple(),
    }
}

fn place_nodes(
    relations: &[&GraphRelation],
    side: SymbolSide,
    x: f32,
    nodes: &mut Vec<SymbolGraphNode>,
) {
    let count = relations.len();
    for (idx, relation) in relations.iter().enumerate() {
        let y = if count == 1 {
            SYMBOL_GRAPH_H / 2.0
        } else {
            let usable = SYMBOL_GRAPH_H - SYMBOL_GRAPH_VERTICAL_PAD * 2.0;
            SYMBOL_GRAPH_VERTICAL_PAD
                + idx as f32 * usable / (count.saturating_sub(1)) as f32
        };
        nodes.push(SymbolGraphNode {
            side,
            label: relation.name.clone(),
            relation: relation.relation.clone(),
            file: relation.file.clone(),
            line: relation.line,
            is_file: relation.name == relation.file,
            x,
            y,
            color: relation_color(&relation.relation),
        });
    }
}

/// Place relation nodes around the center: incoming relations (callers, tests,
/// dependents) on the left, outgoing (callees, dependencies) on the right.
/// Each bucket is capped so the canvas stays readable; full lists are rendered
/// in the grouped sections below the graph.
pub(crate) fn layout_symbol_graph(report: &SymbolGraphReport) -> Vec<SymbolGraphNode> {
    let mut left: Vec<&GraphRelation> = Vec::new();
    let mut right: Vec<&GraphRelation> = Vec::new();
    for bucket in [&report.callers, &report.tests, &report.dependents] {
        left.extend(bucket.iter().take(SYMBOL_GRAPH_MAX_PER_BUCKET));
    }
    for bucket in [&report.callees, &report.dependencies] {
        right.extend(bucket.iter().take(SYMBOL_GRAPH_MAX_PER_BUCKET));
    }
    let mut nodes = Vec::with_capacity(left.len() + right.len());
    place_nodes(&left, SymbolSide::Left, SYMBOL_GRAPH_EDGE_X, &mut nodes);
    place_nodes(
        &right,
        SymbolSide::Right,
        SYMBOL_GRAPH_W - SYMBOL_GRAPH_EDGE_X,
        &mut nodes,
    );
    nodes
}

/// Resolve lookup suggestions and the active report from raw query/selection.
/// Returns `(suggestions, active_symbol_id, report)`.
pub(crate) fn resolve_symbol_view(
    index: &ProjectIndex,
    query: &str,
    active_symbol_id: Option<&str>,
) -> (
    Vec<ProjectSymbol>,
    Option<String>,
    Option<SymbolGraphReport>,
) {
    let trimmed = query.trim();
    let suggestions: Vec<ProjectSymbol> = if trimmed.is_empty() {
        Vec::new()
    } else {
        index
            .find_symbols(trimmed, false)
            .into_iter()
            .take(SYMBOL_GRAPH_MAX_SUGGESTIONS)
            .cloned()
            .collect()
    };
    let mut active = active_symbol_id.map(str::to_string);
    let mut report = active
        .as_deref()
        .and_then(|id| index.symbol_graph_by_id(id));
    if report.is_none() {
        active = None;
        // Live preview once the query is an exact symbol name.
        if !trimmed.is_empty() {
            if let Some(hit) = suggestions.first() {
                if hit.name.eq_ignore_ascii_case(trimmed) {
                    active = Some(hit.id.clone());
                    report = index.symbol_graph_by_id(&hit.id);
                }
            }
        }
    }
    (suggestions, active, report)
}

fn sg_badge(text: String, fg: u32, bg: u32, border: u32) -> Div {
    div()
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .font_family(mono_font())
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .child(text)
}

pub(crate) struct SymbolGraphState {
    pub(crate) root: String,
    pub(crate) index: Option<Arc<ProjectIndex>>,
    pub(crate) building: bool,
    pub(crate) error: Option<String>,
    pub(crate) built_at_ms: Option<u64>,
    pub(crate) query: String,
    pub(crate) focused: bool,
    pub(crate) suggestions: Vec<ProjectSymbol>,
    pub(crate) suggestion_index: usize,
    pub(crate) active_symbol_id: Option<String>,
    pub(crate) report: Option<SymbolGraphReport>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) pending_rx: Option<Receiver<Result<ProjectIndex, String>>>,
}

impl SymbolGraphState {
    pub(crate) fn new() -> Self {
        Self {
            root: String::new(),
            index: None,
            building: false,
            error: None,
            built_at_ms: None,
            query: String::new(),
            focused: false,
            suggestions: Vec::new(),
            suggestion_index: 0,
            active_symbol_id: None,
            report: None,
            scroll: ScrollHandle::new(),
            pending_rx: None,
        }
    }

    /// Bind the workspace root, resetting all cached state when it changes.
    pub(crate) fn bind_root(&mut self, root: &str) -> bool {
        if self.root == root {
            return false;
        }
        *self = Self::new();
        self.root = root.to_string();
        true
    }

    /// Recompute suggestions and the active report from the cached index.
    pub(crate) fn refresh_from_index(&mut self) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let (suggestions, active, report) = resolve_symbol_view(
            &index,
            &self.query,
            self.active_symbol_id.as_deref(),
        );
        self.suggestions = suggestions;
        if self.active_symbol_id != active {
            self.active_symbol_id = active;
        }
        self.report = report;
        if self.suggestion_index >= self.suggestions.len() {
            self.suggestion_index = 0;
        }
    }
}

impl Shell {
    /// Ensure the symbol index state matches the current workspace root.
    pub(crate) fn symbol_graph_sync_root(&mut self) -> bool {
        let root = self.model.project_root.clone();
        self.symbol_graph.bind_root(&root)
    }

    /// Kick off a background index build when none exists yet.
    pub(crate) fn symbol_graph_ensure_index(&mut self, cx: &mut Context<Self>) {
        self.symbol_graph_sync_root();
        if self.symbol_graph.index.is_some() || self.symbol_graph.building {
            return;
        }
        self.symbol_graph_spawn_build(cx);
    }

    /// Discard the cached index and rebuild it on a worker thread.
    pub(crate) fn symbol_graph_rebuild(&mut self, cx: &mut Context<Self>) {
        self.symbol_graph_sync_root();
        if self.symbol_graph.building {
            return;
        }
        self.symbol_graph.index = None;
        self.symbol_graph.report = None;
        self.symbol_graph.suggestions.clear();
        self.symbol_graph_spawn_build(cx);
    }

    fn symbol_graph_spawn_build(&mut self, cx: &mut Context<Self>) {
        let root = self.model.project_root.clone();
        if root.trim().is_empty() {
            self.symbol_graph.error = Some("No workspace root is open.".to_string());
            self.symbol_graph.building = false;
            cx.notify();
            return;
        }
        // Snapshot the watcher baseline before the worker scans so edits made
        // during the build surface as a delta on the next poll.
        self.index_watch.prepare_for_build(&root);
        let (tx, rx) = mpsc::channel();
        self.symbol_graph.building = true;
        self.symbol_graph.error = None;
        self.symbol_graph.pending_rx = Some(rx);
        thread::spawn(move || {
            let result = ProjectIndex::build(Path::new(&root)).map_err(|err| err.to_string());
            let _ = tx.send(result);
        });
        cx.notify();
    }

    /// Drain the background index build result; returns true when state changed.
    pub(crate) fn drain_symbol_index(&mut self) -> bool {
        let Some(rx) = &self.symbol_graph.pending_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(index)) => {
                self.symbol_graph.pending_rx = None;
                self.symbol_graph.building = false;
                self.symbol_graph.error = None;
                self.symbol_graph.built_at_ms = Some(anuket_ide::sdk::now_ms().max(0) as u64);
                self.symbol_graph.index = Some(Arc::new(index));
                self.symbol_graph.refresh_from_index();
                true
            }
            Ok(Err(err)) => {
                self.symbol_graph.pending_rx = None;
                self.symbol_graph.building = false;
                self.symbol_graph.error = Some(err);
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.symbol_graph.pending_rx = None;
                self.symbol_graph.building = false;
                self.symbol_graph.error =
                    Some("The symbol index worker stopped unexpectedly.".to_string());
                true
            }
        }
    }

    /// Poll the workspace watcher and apply any observed delta to the cached
    /// symbol index. Returns true when the index or build state changed.
    ///
    /// Small deltas are patched in place; large deltas (or a failed patch)
    /// fall back to a full background rebuild.
    pub(crate) fn poll_index_watch(&mut self, cx: &mut Context<Self>) -> bool {
        self.symbol_graph_sync_root();
        if self.symbol_graph.building || self.symbol_graph.index.is_none() {
            return false;
        }
        let root = self.model.project_root.clone();
        if self.index_watch.sync_root(&root) {
            return false;
        }
        if self.prefs.index_watch && !self.index_watch.is_watching() {
            self.index_watch.rebase();
        }
        let now = anuket_ide::sdk::now_ms().max(0) as u64;
        let Some(delta) = self.index_watch.tick(now, false) else {
            return false;
        };
        if delta.is_empty() {
            return false;
        }
        if self.index_watch.requires_full_rebuild(&delta) {
            self.index_watch.record_rebuild(&delta, now);
            self.symbol_graph_rebuild(cx);
            return true;
        }
        let applied = {
            let Some(index_arc) = self.symbol_graph.index.as_mut() else {
                return false;
            };
            let index = Arc::make_mut(index_arc);
            index.apply_delta(&delta)
        };
        match applied {
            Ok(update) => {
                self.symbol_graph.error = None;
                self.symbol_graph.built_at_ms = Some(now);
                self.symbol_graph.refresh_from_index();
                self.index_watch.record_applied(&delta, &update, now);
                true
            }
            Err(err) => {
                self.index_watch.record_error(err.to_string());
                self.symbol_graph_rebuild(cx);
                true
            }
        }
    }

    /// Replace the query, reset explicit selection and refresh matching symbols.
    pub(crate) fn symbol_graph_set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.symbol_graph.query = query;
        self.symbol_graph.active_symbol_id = None;
        self.symbol_graph.report = None;
        self.symbol_graph.suggestion_index = 0;
        self.symbol_graph.refresh_from_index();
        cx.notify();
    }

    /// Select one suggestion by exact symbol id and build its relation report.
    pub(crate) fn symbol_graph_select_suggestion(
        &mut self,
        symbol_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.symbol_graph.index.clone() else {
            return;
        };
        let Some(symbol) = index.symbols.iter().find(|symbol| symbol.id == symbol_id) else {
            return;
        };
        self.symbol_graph.query = symbol.name.clone();
        self.symbol_graph.active_symbol_id = Some(symbol_id.clone());
        self.symbol_graph.report = index.symbol_graph_by_id(&symbol_id);
        self.symbol_graph.suggestions.clear();
        self.symbol_graph.suggestion_index = 0;
        self.symbol_graph.focused = false;
        cx.notify();
    }

    /// Move the suggestion highlight by `delta`, clamped to the list.
    pub(crate) fn symbol_graph_move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.symbol_graph.suggestions.len();
        if len == 0 {
            return;
        }
        let current = self
            .symbol_graph
            .suggestion_index
            .min(len - 1) as isize;
        self.symbol_graph.suggestion_index = (current + delta).clamp(0, len as isize - 1) as usize;
        cx.notify();
    }

    /// Accept the highlighted suggestion (or resolve the raw query).
    pub(crate) fn symbol_graph_submit(&mut self, cx: &mut Context<Self>) {
        if self.symbol_graph.suggestions.is_empty() {
            if let Some(index) = self.symbol_graph.index.clone() {
                let hit = index
                    .find_symbols(&self.symbol_graph.query, false)
                    .first()
                    .map(|symbol| symbol.id.clone());
                if let Some(id) = hit {
                    self.symbol_graph_select_suggestion(id, cx);
                }
            }
            return;
        }
        let idx = self
            .symbol_graph
            .suggestion_index
            .min(self.symbol_graph.suggestions.len() - 1);
        let id = self.symbol_graph.suggestions[idx].id.clone();
        self.symbol_graph_select_suggestion(id, cx);
    }

    /// Open a relation's file in the IDE and jump to its line when known.
    pub(crate) fn symbol_graph_open_relation(
        &mut self,
        file: String,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if file.trim().is_empty() {
            return;
        }
        self.switch_surface_with_handoff(Surface::Ide, cx);
        let row = line.unwrap_or(1).max(1);
        self.ide_open_at(&file, row, 0, cx);
    }

    /// Recenter the graph on a related symbol (or open it if it is a file).
    pub(crate) fn symbol_graph_focus_relation(
        &mut self,
        name: String,
        file: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.symbol_graph.index.clone() {
            let target = index
                .symbols
                .iter()
                .find(|symbol| symbol.name == name && symbol.file == file)
                .or_else(|| index.symbols.iter().find(|symbol| symbol.name == name))
                .map(|symbol| symbol.id.clone());
            if let Some(id) = target {
                self.symbol_graph_select_suggestion(id, cx);
                return;
            }
        }
        self.symbol_graph_open_relation(file, None, cx);
    }

    pub(crate) fn symbol_graph_focus_symbol(&mut self, cx: &mut Context<Self>) {
        self.symbol_graph_sync_root();
        self.symbol_graph.focused = true;
        cx.notify();
    }

    /// Keyboard handling while the symbol search field is focused.
    pub(crate) fn handle_symbol_graph_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.symbol_graph.focused {
            return;
        }
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let cleaned = text.replace(['\r', '\n'], " ");
                    let mut next = self.symbol_graph.query.clone();
                    next.push_str(&cleaned);
                    self.symbol_graph_set_query(next, cx);
                }
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "escape" => {
                self.symbol_graph.focused = false;
                self.symbol_graph.suggestions.clear();
                cx.notify();
            }
            "enter" => self.symbol_graph_submit(cx),
            "up" => self.symbol_graph_move_selection(-1, cx),
            "down" => self.symbol_graph_move_selection(1, cx),
            "backspace" => {
                let mut next = self.symbol_graph.query.clone();
                if next.pop().is_some() {
                    self.symbol_graph_set_query(next, cx);
                }
            }
            "space" => {
                let mut next = self.symbol_graph.query.clone();
                next.push(' ');
                self.symbol_graph_set_query(next, cx);
            }
            _ => {
                if let Some(text) = char_input(key, event.keystroke.key_char.as_deref(), mods) {
                    let mut next = self.symbol_graph.query.clone();
                    next.push_str(&text);
                    self.symbol_graph_set_query(next, cx);
                }
            }
        }
    }

    pub(crate) fn pi_symbol_graph(&self, cx: &mut Context<Self>) -> Div {
        let sg = &self.symbol_graph;
        let focused = sg.focused;

        let mut toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(rgb(theme::pi_panel()))
            .border_b_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::green()))
                    .child("◇ SYMBOL GRAPH"),
            )
            .child(
                text_field(
                    &sg.query,
                    "Find symbol: name, qualified name, file…",
                    focused,
                    true,
                )
                .max_w(px(420.))
                .id("sg-search")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.symbol_graph_focus_symbol(cx);
                })),
            )
            .child(
                button(
                    "sg-rebuild",
                    if sg.building {
                        "Indexing…"
                    } else {
                        "Rebuild index"
                    },
                    BtnTone::Ghost,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.symbol_graph_rebuild(cx);
                })),
            )
            .child(
                button(
                    "sg-watch-toggle",
                    if self.prefs.index_watch {
                        "Live: on"
                    } else {
                        "Live: off"
                    },
                    BtnTone::Ghost,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.prefs_toggle_index_watch(cx);
                })),
            )
            .child(div().flex_1());
        if let Some(error) = &sg.error {
            toolbar = toolbar.child(sg_badge(
                format!("✕ {}", truncate(error, 60)),
                theme::red(),
                theme::red_soft(),
                theme::red_border(),
            ));
        } else if sg.building {
            toolbar = toolbar.child(sg_badge(
                "Indexing workspace…".to_string(),
                theme::amber(),
                theme::amber_soft(),
                theme::amber_border(),
            ));
        } else if let Some(index) = &sg.index {
            let tests = index.symbols.iter().filter(|symbol| symbol.is_test).count();
            toolbar = toolbar.child(sg_badge(
                format!(
                    "{} symbols · {} tests · {} edges · {} files",
                    index.symbols.len(),
                    tests,
                    index.edges.len(),
                    index.files_indexed
                ),
                theme::green(),
                theme::green_soft(),
                theme::green_border(),
            ));
            if self.prefs.index_watch {
                let status = match self.index_watch.last_summary() {
                    Some(summary) => format!("↻ {}", truncate(summary, 42)),
                    None => format!(
                        "↻ live · {} file(s) every {:.0}s",
                        self.index_watch.tracked_files(),
                        self.index_watch.interval_ms() as f64 / 1000.0
                    ),
                };
                toolbar = toolbar.child(sg_badge(
                    status,
                    theme::cyan(),
                    theme::pi_card(),
                    theme::pi_border(),
                ));
            } else {
                toolbar = toolbar.child(sg_badge(
                    "↻ live refresh paused".to_string(),
                    theme::pi_muted(),
                    theme::pi_card(),
                    theme::pi_border(),
                ));
            }
        } else {
            toolbar = toolbar.child(sg_badge(
                "No index yet".to_string(),
                theme::pi_muted(),
                theme::pi_card(),
                theme::pi_border(),
            ));
        }

        let mut root = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::pi_bg()))
            .child(toolbar);

        if focused && !sg.suggestions.is_empty() {
            let mut list = div()
                .flex()
                .flex_col()
                .flex_none()
                .bg(rgb(theme::bg_panel()))
                .border_b_1()
                .border_color(rgb(theme::pi_border()));
            let highlight = sg
                .suggestion_index
                .min(sg.suggestions.len().saturating_sub(1));
            for (idx, symbol) in sg.suggestions.iter().enumerate() {
                let selected = idx == highlight;
                let id = symbol.id.clone();
                list = list.child(
                    div()
                        .id(format!("sg-sugg-{idx}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py(px(4.))
                        .cursor_pointer()
                        .when(selected, |el| el.bg(rgb(theme::pi_card())))
                        .hover(|style| style.bg(rgb(theme::pi_card())))
                        .child(sg_badge(
                            symbol.kind.as_str().to_string(),
                            theme::cyan(),
                            theme::pi_card(),
                            theme::pi_border(),
                        ))
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::pi_text()))
                                .child(symbol.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.))
                                .text_color(rgb(theme::pi_muted()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&symbol.qualified_name, 48)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::pi_muted()))
                                .child(format!("{}:{}", symbol.file, symbol.line)),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.symbol_graph_select_suggestion(id.clone(), cx);
                        })),
                );
            }
            root = root.child(list);
        }

        let mut body = div()
            .id("sg-body-scroll")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.symbol_graph.scroll)
            .p_4();

        if sg.error.is_some() && sg.index.is_none() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::red()))
                            .child("Symbol index failed to build"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::pi_muted()))
                            .child(truncate(
                                sg.error.as_deref().unwrap_or("unknown error"),
                                100,
                            )),
                    )
                    .child(
                        button("sg-retry", "Retry", BtnTone::Ghost).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.symbol_graph_rebuild(cx);
                            },
                        )),
                    ),
            );
        } else if sg.index.is_none() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::pi_muted()))
                            .child("◇"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::pi_text()))
                            .child("Building the symbol index…"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::pi_muted()))
                            .child(
                                "Symbols, call edges and file dependencies are indexed from the workspace in the background.",
                            ),
                    ),
            );
        } else if let Some(report) = &sg.report {
            body = body.child(self.sg_report_header(report, cx));
            body = body.child(self.sg_canvas(report, cx));
            body = body.child(self.sg_legend(report));
            body = body.child(self.sg_relation_section(
                0,
                "Callers",
                theme::cyan(),
                &report.callers,
                cx,
            ));
            body = body.child(self.sg_relation_section(
                1,
                "Callees",
                theme::blue(),
                &report.callees,
                cx,
            ));
            body = body.child(self.sg_relation_section(
                2,
                "Tests",
                theme::green(),
                &report.tests,
                cx,
            ));
            body = body.child(self.sg_relation_section(
                3,
                "Dependencies",
                theme::orange(),
                &report.dependencies,
                cx,
            ));
            body = body.child(self.sg_relation_section(
                4,
                "Dependents",
                theme::amber(),
                &report.dependents,
                cx,
            ));
        } else if !sg.query.trim().is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::pi_muted()))
                            .child("⌕"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::pi_text()))
                            .child(format!(
                                "No symbol selected for “{}”",
                                truncate(sg.query.trim(), 40)
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::pi_muted()))
                            .child("Pick one of the suggestions or type an exact symbol name."),
                    ),
            );
        } else if let Some(index) = &sg.index {
            let tests = index.symbols.iter().filter(|symbol| symbol.is_test).count();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(sg_badge(
                        format!("{} files", index.files_indexed),
                        theme::green(),
                        theme::green_soft(),
                        theme::green_border(),
                    ))
                    .child(sg_badge(
                        format!("{} symbols", index.symbols.len()),
                        theme::cyan(),
                        theme::pi_card(),
                        theme::pi_border(),
                    ))
                    .child(sg_badge(
                        format!("{tests} tests"),
                        theme::green(),
                        theme::green_soft(),
                        theme::green_border(),
                    ))
                    .child(sg_badge(
                        format!("{} edges", index.edges.len()),
                        theme::purple(),
                        theme::purple_soft(),
                        theme::purple_border(),
                    )),
            );
            let mut quick = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_lg()
                .bg(rgb(theme::pi_panel()))
                .border_1()
                .border_color(rgb(theme::pi_border()))
                .child(
                    div()
                        .px_1()
                        .pb_1()
                        .text_size(px(9.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::pi_muted()))
                        .child("QUICK SYMBOLS"),
                );
            let mut shown = 0usize;
            for symbol in index.symbols.iter().filter(|symbol| !symbol.is_test).take(24) {
                let id = symbol.id.clone();
                quick = quick.child(
                    div()
                        .id(format!("sg-quick-{shown}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(3.))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme::pi_card())))
                        .child(sg_badge(
                            symbol.kind.as_str().to_string(),
                            theme::cyan(),
                            theme::pi_card(),
                            theme::pi_border(),
                        ))
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::pi_text()))
                                .child(truncate(&symbol.name, 36)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::pi_muted()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(format!("{}:{}", symbol.file, symbol.line)),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.symbol_graph_select_suggestion(id.clone(), cx);
                        })),
                );
                shown += 1;
            }
            if shown == 0 {
                quick = quick.child(
                    div()
                        .px_2()
                        .py_2()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child("No symbols were extracted from this workspace."),
                );
            }
            body = body.child(quick);
        }

        root.child(body)
    }

    fn sg_report_header(&self, report: &SymbolGraphReport, cx: &mut Context<Self>) -> Div {
        let symbol = &report.symbol;
        let open_file = symbol.file.clone();
        let open_line = symbol.line;
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(sg_badge(
                symbol.kind.as_str().to_string(),
                theme::purple(),
                theme::purple_soft(),
                theme::purple_border(),
            ))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::pi_text()))
                    .child(symbol.name.clone()),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(format!("{}:{}", symbol.file, symbol.line)),
            )
            .child(sg_badge(
                format!("{} relations", report.total_relations()),
                theme::green(),
                theme::green_soft(),
                theme::green_border(),
            ))
            .child(
                button("sg-open-symbol", "Open definition", BtnTone::Ghost).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.symbol_graph_open_relation(open_file.clone(), Some(open_line), cx);
                    }),
                ),
            );
        if let Some(detail) = &symbol.detail {
            header = header.child(
                div()
                    .w_full()
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::pi_muted()))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(truncate(detail, 120)),
            );
        }
        header
    }

    fn sg_canvas(&self, report: &SymbolGraphReport, cx: &mut Context<Self>) -> Div {
        let nodes = layout_symbol_graph(report);
        let edge_data: Vec<(f32, f32, u32)> = nodes
            .iter()
            .map(|node| (node.x, node.y, node.color))
            .collect();
        let edges_layer = canvas(
            move |_bounds, _window, _cx| edge_data,
            move |bounds, edge_data, window, _cx| {
                let center_x = bounds.origin.x + px(SYMBOL_GRAPH_W / 2.0);
                let center_y = bounds.origin.y + px(SYMBOL_GRAPH_H / 2.0);
                for (x, y, color) in edge_data {
                    let mut builder = PathBuilder::stroke(px(1.5));
                    builder.move_to(point(center_x, center_y));
                    builder.line_to(point(
                        bounds.origin.x + px(x),
                        bounds.origin.y + px(y),
                    ));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, rgba((color << 8) | 0xaa));
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .w(px(SYMBOL_GRAPH_W))
        .h(px(SYMBOL_GRAPH_H));

        let center_file = report.symbol.file.clone();
        let center_line = report.symbol.line;
        let mut canvas_box = div()
            .relative()
            .flex_none()
            .w(px(SYMBOL_GRAPH_W))
            .h(px(SYMBOL_GRAPH_H))
            .rounded_lg()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .overflow_hidden()
            .child(edges_layer)
            .child(
                div()
                    .id("sg-node-center")
                    .absolute()
                    .left(px(SYMBOL_GRAPH_W / 2.0 - 100.0))
                    .top(px(SYMBOL_GRAPH_H / 2.0 - 17.0))
                    .w(px(200.))
                    .h(px(34.))
                    .rounded_md()
                    .bg(rgb(theme::purple_soft()))
                    .border_2()
                    .border_color(rgb(theme::purple()))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .px_2()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::purple_text()))
                    .child(truncate(&report.symbol.name, 24))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.symbol_graph_open_relation(
                            center_file.clone(),
                            Some(center_line),
                            cx,
                        );
                    })),
            );

        for (idx, node) in nodes.iter().enumerate() {
            let file = node.file.clone();
            let open_line = if node.is_file { None } else { node.line };
            let left = (node.x - 88.0).clamp(4.0, SYMBOL_GRAPH_W - 180.0);
            let top = (node.y - 12.0).clamp(2.0, SYMBOL_GRAPH_H - 26.0);
            canvas_box = canvas_box.child(
                div()
                    .id(format!("sg-node-{idx}"))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(176.))
                    .h(px(24.))
                    .rounded_md()
                    .bg(rgb(theme::pi_card()))
                    .border_1()
                    .border_color(rgb(node.color))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(node.color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::pi_text()))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(truncate(&node.label, 20)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.symbol_graph_open_relation(file.clone(), open_line, cx);
                    })),
            );
        }

        if nodes.is_empty() {
            canvas_box = canvas_box.child(
                div()
                    .absolute()
                    .left(px(230.))
                    .top(px(SYMBOL_GRAPH_H / 2.0 + 30.0))
                    .w(px(300.))
                    .text_center()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No relations recorded for this symbol yet."),
            );
        }

        div()
            .flex()
            .flex_row()
            .flex_none()
            .justify_center()
            .child(canvas_box)
    }

    fn sg_legend(&self, report: &SymbolGraphReport) -> Div {
        let entries: [(&str, u32, usize); 5] = [
            ("caller", theme::cyan(), report.callers.len()),
            ("callee", theme::blue(), report.callees.len()),
            ("test", theme::green(), report.tests.len()),
            ("dependency", theme::orange(), report.dependencies.len()),
            ("dependent", theme::amber(), report.dependents.len()),
        ];
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .flex_wrap()
            .child(
                div()
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::pi_muted()))
                    .child("LEGEND"),
            );
        for (label, color, count) in entries {
            row = row.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(7.))
                            .h(px(7.))
                            .rounded_full()
                            .bg(rgb(color)),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("{label} · {count}")),
                    ),
            );
        }
        row
    }

    fn sg_relation_section(
        &self,
        bucket: usize,
        title: &str,
        color: u32,
        relations: &[GraphRelation],
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(color))
                            .child(format!("▾ {title}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("{} relation(s)", relations.len())),
                    ),
            );
        if relations.is_empty() {
            return card.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("None recorded."),
            );
        }
        for (idx, relation) in relations.iter().enumerate() {
            let is_file = relation.name == relation.file;
            let file = relation.file.clone();
            let open_line = if is_file { None } else { relation.line };
            let location = match relation.line {
                Some(line) => format!("{}:{}", relation.file, line),
                None => relation.file.clone(),
            };
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py(px(3.))
                .rounded_sm()
                .hover(|style| style.bg(rgb(theme::pi_card())));
            row = row.child(
                div()
                    .flex_none()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(theme::pi_card()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .text_color(rgb(color))
                    .child(relation.edge.clone()),
            );
            let detail = relation.detail.clone();
            let mut main = div()
                .id(format!("sg-rel-{bucket}-{idx}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .child(
                    div()
                        .flex_none()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::pi_text()))
                        .child(truncate(&relation.name, 36)),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .text_color(rgb(theme::pi_muted()))
                        .child(truncate(&location, 44)),
                );
            if let Some(detail) = detail {
                main = main.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(10.))
                        .text_color(rgb(theme::pi_muted()))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(truncate(&detail, 44)),
                );
            }
            row = row.child(main.on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.symbol_graph_open_relation(file.clone(), open_line, cx);
                },
            )));
            if !is_file {
                let focus_name = relation.name.clone();
                let focus_file = relation.file.clone();
                row = row.child(
                    button(
                        format!("sg-rel-focus-{bucket}-{idx}"),
                        "◎ focus",
                        BtnTone::Ghost,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.symbol_graph_focus_relation(
                            focus_name.clone(),
                            focus_file.clone(),
                            cx,
                        );
                    })),
                );
            }
            card = card.child(row);
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_project::intelligence::{
        EdgeKind, ProjectEdge, ProjectSymbol, SymbolKind, file_node, symbol_id_for, symbol_node,
    };

    fn sample_symbol(name: &str, file: &str, line: usize) -> ProjectSymbol {
        ProjectSymbol {
            id: symbol_id_for(file, line, 0, name),
            name: name.to_string(),
            qualified_name: name.to_string(),
            kind: SymbolKind::Function,
            file: file.to_string(),
            line,
            end_line: line + 4,
            col: 0,
            detail: Some(format!("fn {name}()")),
            parent: None,
            language: "rust".to_string(),
            is_test: false,
            is_public: true,
            doc: None,
            source: "tree-sitter".to_string(),
        }
    }

    fn relation(name: &str, relation: &str, file: &str, line: usize) -> GraphRelation {
        GraphRelation {
            relation: relation.to_string(),
            edge: "calls".to_string(),
            name: name.to_string(),
            file: file.to_string(),
            line: Some(line),
            detail: None,
        }
    }

    #[test]
    fn symbol_graph_resolves_exact_query_and_by_id() {
        let target = sample_symbol("compute", "src/lib.rs", 10);
        let caller = sample_symbol("total_of", "src/lib.rs", 30);
        let callee = sample_symbol("add", "src/lib.rs", 2);
        let other_caller = sample_symbol("compute_all", "src/lib.rs", 50);
        let edges = vec![
            ProjectEdge {
                from: symbol_node(&caller.id),
                to: symbol_node(&target.id),
                kind: EdgeKind::Calls,
                file: "src/lib.rs".to_string(),
                line: Some(32),
            },
            ProjectEdge {
                from: symbol_node(&target.id),
                to: symbol_node(&callee.id),
                kind: EdgeKind::Calls,
                file: "src/lib.rs".to_string(),
                line: Some(12),
            },
            ProjectEdge {
                from: symbol_node(&other_caller.id),
                to: symbol_node(&target.id),
                kind: EdgeKind::Calls,
                file: "src/lib.rs".to_string(),
                line: Some(51),
            },
        ];
        let index = ProjectIndex::from_parts(
            "/tmp/demo",
            1,
            1,
            0,
            vec![target.clone(), caller, callee, other_caller],
            edges,
        );

        // Partial query suggests candidates without auto-selecting.
        let (suggestions, active, report) = resolve_symbol_view(&index, "comp", None);
        assert!(suggestions.iter().any(|sym| sym.name == "compute"));
        assert!(suggestions.iter().any(|sym| sym.name == "compute_all"));
        assert!(active.is_none());
        assert!(report.is_none());

        // Exact name previews the symbol and its relations live.
        let (_, active, report) = resolve_symbol_view(&index, "compute", None);
        assert_eq!(active.as_deref(), Some(target.id.as_str()));
        let report = report.expect("report");
        assert_eq!(report.symbol.id, target.id);
        assert!(report.callers.iter().any(|rel| rel.name == "total_of"));
        assert!(report.callees.iter().any(|rel| rel.name == "add"));

        // Explicit active id wins regardless of the raw query.
        let (_, active, report) = resolve_symbol_view(&index, "zzz", Some(&target.id));
        assert_eq!(active.as_deref(), Some(target.id.as_str()));
        assert!(report.is_some());

        // Stale active id falls back to query resolution.
        let add_id = index
            .symbols
            .iter()
            .find(|sym| sym.name == "add")
            .map(|sym| sym.id.clone())
            .unwrap();
        let (_, active, report) = resolve_symbol_view(&index, "add", Some("missing-id"));
        assert_eq!(active.as_deref(), Some(add_id.as_str()));
        assert!(report.is_some());

        // Empty query yields nothing.
        let (suggestions, active, report) = resolve_symbol_view(&index, "  ", None);
        assert!(suggestions.is_empty());
        assert!(active.is_none());
        assert!(report.is_none());
    }

    #[test]
    fn symbol_graph_layout_places_and_truncates_buckets() {
        let target = sample_symbol("compute", "src/lib.rs", 10);
        let callers: Vec<GraphRelation> = (0..8)
            .map(|idx| relation(&format!("caller_{idx}"), "caller", "src/a.rs", 10 + idx))
            .collect();
        let tests = vec![relation("test_a", "test", "src/tests.rs", 5)];
        let dependents = vec![relation("src/web.rs", "dependent", "src/web.rs", 1)];
        let callees = vec![
            relation("add", "callee", "src/math.rs", 2),
            relation("sub", "callee", "src/math.rs", 9),
        ];
        let dependencies = vec![relation("src/util.rs", "dependency", "src/util.rs", 3)];
        let report = SymbolGraphReport {
            query: "compute".to_string(),
            symbol: target,
            callers,
            callees,
            tests,
            dependencies,
            dependents,
        };

        let nodes = layout_symbol_graph(&report);
        let left: Vec<&SymbolGraphNode> = nodes
            .iter()
            .filter(|node| node.side == SymbolSide::Left)
            .collect();
        let right: Vec<&SymbolGraphNode> = nodes
            .iter()
            .filter(|node| node.side == SymbolSide::Right)
            .collect();
        // 8 callers are capped at 6, plus 1 test and 1 dependent.
        assert_eq!(left.len(), 8);
        assert_eq!(right.len(), 3);
        assert!(left
            .iter()
            .all(|node| node.color == relation_color("caller")
                || node.color == relation_color("test")
                || node.color == relation_color("dependent")));
        assert!(right
            .iter()
            .all(|node| node.x > SYMBOL_GRAPH_W / 2.0 && node.x <= SYMBOL_GRAPH_W));
        assert!(left
            .iter()
            .all(|node| node.x < SYMBOL_GRAPH_W / 2.0 && node.x > 0.0));
        for side in [&left, &right] {
            for node in side {
                assert!(node.y >= SYMBOL_GRAPH_VERTICAL_PAD - 0.001);
                assert!(node.y <= SYMBOL_GRAPH_H - SYMBOL_GRAPH_VERTICAL_PAD + 0.001);
            }
            assert!(side
                .windows(2)
                .all(|pair| pair[0].y <= pair[1].y));
        }
        // File relations are flagged so clicks open the file without a line.
        assert!(right
            .iter()
            .find(|node| node.label == "src/util.rs")
            .map(|node| node.is_file)
            .unwrap_or(false));
        assert!(right
            .iter()
            .find(|node| node.label == "add")
            .map(|node| !node.is_file)
            .unwrap_or(false));
    }

    #[test]
    fn symbol_graph_layout_single_node_and_empty() {
        let target = sample_symbol("solo", "src/lib.rs", 1);
        let single = SymbolGraphReport {
            query: "solo".to_string(),
            symbol: target.clone(),
            callers: vec![relation("only_caller", "caller", "src/lib.rs", 9)],
            callees: Vec::new(),
            tests: Vec::new(),
            dependencies: Vec::new(),
            dependents: Vec::new(),
        };
        let nodes = layout_symbol_graph(&single);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].side, SymbolSide::Left);
        assert!((nodes[0].y - SYMBOL_GRAPH_H / 2.0).abs() < 0.001);

        let empty = SymbolGraphReport {
            query: "solo".to_string(),
            symbol: target,
            callers: Vec::new(),
            callees: Vec::new(),
            tests: Vec::new(),
            dependencies: Vec::new(),
            dependents: Vec::new(),
        };
        assert!(empty.is_empty());
        assert!(layout_symbol_graph(&empty).is_empty());
        // Sanity: file node helper matches the graph convention.
        assert_eq!(file_node("src/lib.rs"), "file:src/lib.rs");
    }

    #[test]
    fn state_bind_root_resets_on_change() {
        let mut state = SymbolGraphState::new();
        assert!(state.bind_root("/workspace/a"));
        assert_eq!(state.root, "/workspace/a");
        assert!(!state.bind_root("/workspace/a"));
        state.query = "compute".to_string();
        state.building = true;
        state.focused = true;
        assert!(state.bind_root("/workspace/b"));
        assert_eq!(state.root, "/workspace/b");
        assert!(state.query.is_empty());
        assert!(!state.building);
        assert!(!state.focused);
        assert!(state.index.is_none());
        assert!(state.report.is_none());
        assert!(state.pending_rx.is_none());
    }
}
