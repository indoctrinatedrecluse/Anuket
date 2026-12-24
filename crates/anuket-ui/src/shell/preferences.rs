//! Runtime interface preferences wired into the live shell: theme switching,
//! UI zoom and keyboard focus-ring visibility.
//!
//! Persisted state lives in [`crate::prefs::UiPrefs`]; this module applies it
//! to GPUI globals, keeps the window rem size in sync (via
//! `Shell::applied_zoom_percent`, reconciled at the top of `Render::render`)
//! and paints the status-bar theme / zoom chips.

use gpui::{
    ClickEvent, Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement,
    Styled, div, px, rgb,
};

use crate::prefs::UiPrefs;
use crate::shell::Shell;
use crate::shell::widgets::truncate;
use crate::theme::{self, ThemeKind};

fn theme_glyph(kind: ThemeKind) -> &'static str {
    match kind {
        ThemeKind::Dark => "◐",
        ThemeKind::Light => "☀",
        ThemeKind::HighContrast => "◑",
    }
}

impl Shell {
    /// Push persisted preferences into the process-wide theme and focus-ring
    /// flags. Call once at startup after loading [`UiPrefs`].
    pub(crate) fn apply_pref_globals(prefs: &UiPrefs) {
        theme::set_theme(prefs.theme);
        crate::prefs::set_focus_rings_enabled(prefs.focus_rings);
    }

    fn persist_prefs(&self) {
        self.prefs.save(&self.model.project_root);
    }

    /// Select an explicit theme (persisted; re-renders the whole shell).
    pub(crate) fn prefs_set_theme(&mut self, kind: ThemeKind, cx: &mut Context<Self>) {
        self.prefs.set_theme(kind);
        theme::set_theme(kind);
        self.persist_prefs();
        cx.notify();
    }

    /// Cycle Dark → Light → High Contrast and persist.
    pub(crate) fn prefs_cycle_theme(&mut self, cx: &mut Context<Self>) {
        self.prefs.cycle_theme();
        Self::apply_pref_globals(&self.prefs);
        self.persist_prefs();
        cx.notify();
    }

    /// Flip keyboard focus-ring visibility and persist.
    pub(crate) fn prefs_toggle_focus_rings(&mut self, cx: &mut Context<Self>) {
        self.prefs.toggle_focus_rings();
        crate::prefs::set_focus_rings_enabled(self.prefs.focus_rings);
        self.persist_prefs();
        cx.notify();
    }

    /// Flip live symbol-index refresh (file watcher polling) and persist.
    /// Re-enabling ensures the index exists; any edits made while paused stay
    /// in the watcher baseline and are applied on the next poll.
    pub(crate) fn prefs_toggle_index_watch(&mut self, cx: &mut Context<Self>) {
        self.prefs.toggle_index_watch();
        self.index_watch.set_enabled(self.prefs.index_watch);
        if self.prefs.index_watch {
            self.symbol_graph_sync_root();
            let root = self.model.project_root.clone();
            self.index_watch.sync_root(&root);
            self.symbol_graph_ensure_index(cx);
            // Catch up immediately with edits made while polling was paused.
            self.index_watch.request_poll();
        }
        self.persist_prefs();
        cx.notify();
    }

    /// Run one watcher poll immediately instead of waiting for the interval.
    pub(crate) fn index_watch_check_now(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.index_watch {
            return;
        }
        self.index_watch.request_poll();
        let changed = self.poll_index_watch(cx);
        cx.notify();
        let _ = changed;
    }

    /// Zoom the shell UI in one step (persisted; rem size applied on render).
    pub(crate) fn prefs_zoom_in(&mut self, cx: &mut Context<Self>) {
        self.prefs.zoom_in();
        self.persist_prefs();
        cx.notify();
    }

    /// Zoom the shell UI out one step.
    pub(crate) fn prefs_zoom_out(&mut self, cx: &mut Context<Self>) {
        self.prefs.zoom_out();
        self.persist_prefs();
        cx.notify();
    }

    /// Restore 100% zoom.
    pub(crate) fn prefs_zoom_reset(&mut self, cx: &mut Context<Self>) {
        self.prefs.reset_zoom();
        self.persist_prefs();
        cx.notify();
    }

    /// Compact status-bar indicator for live symbol-index refresh: shows the
    /// watcher state (or the last incremental update) and toggles polling.
    pub(crate) fn render_watch_chip(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.prefs.index_watch;
        let ready = self.symbol_graph.index.is_some();
        let (glyph, label, fg) = if !enabled {
            ("◌", "index watch off".to_string(), theme::text_muted())
        } else if !ready {
            ("◌", "index watch idle".to_string(), theme::text_muted())
        } else if let Some(summary) = self.index_watch.last_summary() {
            ("↻", truncate(summary, 30), theme::green())
        } else {
            (
                "◉",
                format!("live · {} files", self.index_watch.tracked_files()),
                theme::green(),
            )
        };
        let chip_bg = theme::bg_card();
        let chip_hover = theme::bg_card_hover();
        let border = theme::border();
        div()
            .flex()
            .flex_none()
            .child(
                div()
                    .id("status-watch-chip")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py(px(1.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(chip_bg))
                    .border_1()
                    .border_color(rgb(border))
                    .hover(move |style| style.bg(rgb(chip_hover)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.prefs_toggle_index_watch(cx);
                    }))
                    .child(
                        div()
                            .text_color(rgb(fg))
                            .child(format!("{glyph} {label}")),
                    ),
            )
    }

    /// Compact status-bar indicator: theme chip (click to cycle) and zoom chip
    /// (click to reset to 100%).
    pub(crate) fn render_theme_zoom_chip(&self, cx: &mut Context<Self>) -> Div {
        let kind = theme::active_theme();
        let chip_bg = theme::bg_card();
        let chip_hover = theme::bg_card_hover();
        let border = theme::border();
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .gap_1()
            .child(
                div()
                    .id("status-theme-chip")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py(px(1.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(chip_bg))
                    .border_1()
                    .border_color(rgb(border))
                    .hover(move |style| style.bg(rgb(chip_hover)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.prefs_cycle_theme(cx);
                    }))
                    .child(
                        div()
                            .text_color(rgb(theme::text_soft()))
                            .child(format!("{} {}", theme_glyph(kind), kind.label())),
                    ),
            )
            .child(
                div()
                    .id("status-zoom-chip")
                    .flex()
                    .flex_none()
                    .px_1()
                    .py(px(1.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(chip_bg))
                    .border_1()
                    .border_color(rgb(border))
                    .hover(move |style| style.bg(rgb(chip_hover)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.prefs_zoom_reset(cx);
                    }))
                    .child(
                        div()
                            .text_color(rgb(theme::text_muted()))
                            .child(format!("⤢ {}", self.prefs.zoom_label())),
                    ),
            )
    }
}
