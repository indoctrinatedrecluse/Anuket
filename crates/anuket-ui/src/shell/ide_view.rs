//! IDE surface rendering: activity bar, side panels (Explorer, Outline,
//! Search, Problems, Extensions, SDK & Toolchains, Context Handoff), tabbed
//! editor with syntax highlighting + completions, context bars and the real
//! PTY terminal.

use anuket_editor::syntax;
use anuket_ide::{
    AnsiColor, AnsiLine, AnsiSpan, CompletionKind, DiagnosticSeverity, ExtensionKind,
    HighlightKind, Span,
};
use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*,
    px, rgb,
};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::ide::{
    IdeFocus, IdePanel, highlight_color, parse_delimited, replace_matches, severity_color,
};
use crate::shell::widgets::{mono_font, truncate};
use crate::theme;

const LINE_H: f32 = 18.0;
const MAX_RENDER_LINES: usize = 1500;
const TERM_MAX_LINES: usize = 400;

/// Dark terminal palette (base 16 ANSI colours).
const ANSI_PALETTE: [[u8; 3]; 16] = [
    [0x0c, 0x10, 0x14],
    [0xff, 0x5c, 0x5c],
    [0x3d, 0xdc, 0x97],
    [0xf5, 0xb9, 0x42],
    [0x4a, 0xa8, 0xff],
    [0xb7, 0x8c, 0xff],
    [0x2d, 0xd4, 0xbf],
    [0xb7, 0xc2, 0xce],
    [0x58, 0x67, 0x77],
    [0xff, 0x86, 0x86],
    [0x7d, 0xf5, 0xc2],
    [0xff, 0xd4, 0x7a],
    [0x7c, 0xc4, 0xff],
    [0xd5, 0xc8, 0xff],
    [0x7d, 0xee, 0xf2],
    [0xe8, 0xee, 0xf4],
];

fn color_from_rgb((r, g, b): (u8, u8, u8)) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn kv(key: &str, value: impl Into<String>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(px(88.))
                .flex_none()
                .text_size(px(9.))
                .text_color(rgb(theme::TEXT_DIM))
                .child(key.to_uppercase()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_SOFT))
                .child(value.into()),
        )
}

fn section_card(title: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(theme::BG_CARD))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .child(
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme::TEXT_SOFT))
                .child(title.to_string()),
        )
}

fn preview_card(title: &str, body: &str) -> Div {
    let clipped: String = body.chars().take(900).collect();
    section_card(title).child(
        div()
            .font_family(mono_font())
            .text_size(px(10.))
            .line_height(px(15.))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(clipped),
    )
}

fn age_seconds_label(timestamp_ms: i64) -> String {
    let secs = ((anuket_ide::sdk::now_ms() - timestamp_ms).max(0) / 1000) as u64;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

impl Shell {
    pub(crate) fn render_ide(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::BG_DEEP))
            .child(self.ide_activity_bar(cx))
            .child(self.ide_side_panel(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.ide_main_column(cx)),
            )
    }

    fn ide_activity_bar(&self, cx: &mut Context<Self>) -> Div {
        let counts = self.model.ide_handoff.diagnostic_counts();
        let problem_badge = counts.errors + counts.warnings;
        let mut bar = div()
            .w(px(62.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .py_2()
            .gap_2()
            .bg(rgb(theme::BG_PANEL))
            .border_r_1()
            .border_color(rgb(theme::BORDER));
        for panel in IdePanel::ALL {
            let active = self.ide.panel == panel;
            let mut item = div()
                .id(format!("ide-activity-{}", panel.slug()))
                .w(px(48.))
                .py(px(4.))
                .rounded_md()
                .cursor_pointer()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .border_1()
                .border_color(rgb(if active {
                    theme::PURPLE_BORDER
                } else {
                    theme::BG_PANEL
                }))
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(if active {
                            theme::PURPLE
                        } else {
                            theme::TEXT_MUTED
                        }))
                        .child(panel.glyph()),
                )
                .child(
                    div()
                        .text_size(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active {
                            theme::TEXT_SOFT
                        } else {
                            theme::TEXT_DIM
                        }))
                        .child(panel.short_label()),
                );
            if active {
                item = item.bg(rgb(theme::PURPLE_SOFT));
            }
            if panel == IdePanel::Problems && problem_badge > 0 {
                item = item.child(
                    div()
                        .px_1()
                        .rounded_full()
                        .bg(rgb(if counts.errors > 0 {
                            theme::RED
                        } else {
                            theme::AMBER
                        }))
                        .text_size(px(9.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0x0b0f12))
                        .child(problem_badge.to_string()),
                );
            }
            if panel == IdePanel::Debug {
                let bp_count: usize = self.ide.breakpoints.values().map(|s| s.len()).sum();
                if bp_count > 0 {
                    item = item.child(
                        div()
                            .px_1()
                            .rounded_full()
                            .bg(rgb(theme::RED))
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0x0b0f12))
                            .child(bp_count.to_string()),
                    );
                }
            }
            bar = bar.child(item.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.ide_focus_panel(panel, cx);
            })));
        }
        bar.child(div().flex_1()).child(
            div()
                .text_size(px(9.))
                .text_color(rgb(theme::TEXT_DIM))
                .child("v1"),
        )
    }

    fn ide_side_panel(&self, cx: &mut Context<Self>) -> Div {
        let panel = self.ide.panel;
        let body = match panel {
            IdePanel::Explorer => self.ide_explorer_body(cx),
            IdePanel::Outline => self.ide_outline_body(cx),
            IdePanel::Search => self.ide_search_body(cx),
            IdePanel::Problems => self.ide_problems_body(cx),
            IdePanel::Debug => self.ide_debug_body(cx),
            IdePanel::Extensions => self.ide_extensions_body(cx),
            IdePanel::Sdk => self.ide_sdk_body(cx),
            IdePanel::Context => self.ide_context_body(cx),
        };
        let scroll = match panel {
            IdePanel::Search => &self.ide.search_scroll,
            IdePanel::Problems => &self.ide.problems_scroll,
            IdePanel::Debug => &self.ide.debug_scroll,
            IdePanel::Extensions => &self.ide.ext_scroll,
            IdePanel::Sdk => &self.ide.sdk_scroll,
            IdePanel::Explorer | IdePanel::Outline | IdePanel::Context => &self.ide.explorer_scroll,
        };
        let mut header = div()
            .h(px(38.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(theme::BG_PANEL))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::TEXT_SOFT))
                    .child(panel.label().to_uppercase()),
            );
        match panel {
            IdePanel::Explorer => {
                let shrink = div()
                    .id("ide-explorer-shrink")
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .hover(|s| s.bg(rgb(theme::BG_CARD)).text_color(rgb(theme::TEXT)))
                    .child("−")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.layout.explorer_width -= 32.0;
                        this.layout.clamp();
                        this.layout.save(&this.model.project_root);
                        cx.notify();
                    }));
                let grow = div()
                    .id("ide-explorer-grow")
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .hover(|s| s.bg(rgb(theme::BG_CARD)).text_color(rgb(theme::TEXT)))
                    .child("+")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.layout.explorer_width += 32.0;
                        this.layout.clamp();
                        this.layout.save(&this.model.project_root);
                        cx.notify();
                    }));
                let refresh = div()
                    .id("ide-explorer-refresh")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme::BG_CARD))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_SOFT))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .child("Refresh")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide_refresh_workspace(cx);
                    }));
                header = header.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(shrink)
                        .child(
                            div()
                                .text_size(px(9.))
                                .font_family(mono_font())
                                .text_color(rgb(theme::TEXT_DIM))
                                .child(format!("{:.0}", self.layout.explorer_width)),
                        )
                        .child(grow)
                        .child(refresh),
                );
            }
            IdePanel::Problems => {
                header = header.child(
                    div()
                        .id("ide-problems-recheck")
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(theme::BG_CARD))
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_SOFT))
                        .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                        .child("Re-check")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_recheck_all(cx);
                        })),
                );
            }
            IdePanel::Sdk => {
                header = header.child(
                    div()
                        .id("ide-sdk-detect-header")
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(theme::PURPLE_SOFT))
                        .border_1()
                        .border_color(rgb(theme::PURPLE_BORDER))
                        .text_size(px(10.))
                        .text_color(rgb(0xc9bdff))
                        .hover(|style| style.bg(rgb(0x30285e)))
                        .child("Detect")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_redetect_sdk(true, cx);
                        })),
                );
            }
            _ => {}
        }
        let flash = self.ide.status_flash.clone();
        div()
            .w(px(self.layout.explorer_width.clamp(180.0, 520.0)))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::BG_PANEL))
            .border_r_1()
            .border_color(rgb(theme::BORDER))
            .child(header)
            .when_some(flash, |el, flash| {
                el.child(
                    div()
                        .px_3()
                        .py_1()
                        .flex_none()
                        .bg(rgb(0x141b24))
                        .border_b_1()
                        .border_color(rgb(theme::BORDER_SOFT))
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(truncate(&flash, 96)),
                )
            })
            .child(
                div()
                    .id(format!("ide-panel-scroll-{}", panel.slug()))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(body),
            )
    }

    // -----------------------------------------------------------------------
    // Explorer
    // -----------------------------------------------------------------------

    fn ide_explorer_body(&self, cx: &mut Context<Self>) -> Div {
        let collapsed: Vec<String> = self.collapsed_dirs.iter().cloned().collect();
        let open_tabs: Vec<(String, bool)> = self
            .ide
            .tabs
            .iter()
            .map(|t| (t.path.clone(), t.doc.dirty))
            .collect();
        let mut list = div().flex().flex_col().py_1().child(
            div()
                .px_3()
                .py_1()
                .text_size(px(9.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme::TEXT_DIM))
                .child(format!(
                    "{} · {} entries",
                    truncate(&self.model.project_name, 22),
                    self.model.explorer.len()
                )),
        );
        if self.model.explorer.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No files indexed yet — press Refresh."),
            );
        }
        for entry in &self.model.explorer {
            let hidden = collapsed.iter().any(|dir| {
                entry.relative.len() > dir.len()
                    && entry.relative.starts_with(dir.as_str())
                    && entry.relative.as_bytes().get(dir.len()) == Some(&b'/')
            });
            if hidden {
                continue;
            }
            let relative = entry.relative.clone();
            let indent = 10.0 + entry.depth as f32 * 12.0;
            if entry.is_dir {
                let is_collapsed = self.collapsed_dirs.contains(&relative);
                let rel_click = relative.clone();
                let row = div()
                    .id(format!("ide-exp-{relative}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl(px(indent))
                    .pr_2()
                    .h(px(22.))
                    .flex_none()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .child(
                        div()
                            .w(px(10.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(if is_collapsed { "▸" } else { "▾" }),
                    )
                    .child(div().text_color(rgb(0xb7a6ff)).child("▣"))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child(truncate(&entry.name, 28)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.collapsed_dirs.remove(&rel_click) {
                            this.collapsed_dirs.insert(rel_click.clone());
                        }
                        cx.notify();
                    }));
                list = list.child(row);
            } else {
                let open = open_tabs.iter().find(|(p, _)| p == &relative);
                let dirty = open.map(|(_, d)| *d).unwrap_or(false);
                let is_open = open.is_some();
                let rel_click = relative.clone();
                let mut row = div()
                    .id(format!("ide-exp-{relative}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl(px(indent + 12.0))
                    .pr_2()
                    .h(px(22.))
                    .flex_none()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .child(div().text_color(rgb(theme::TEXT_DIM)).child("·"))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(rgb(if is_open {
                                theme::TEXT
                            } else {
                                theme::TEXT_SOFT
                            }))
                            .child(truncate(&entry.name, 30)),
                    );
                if dirty {
                    row = row.child(div().text_size(px(9.)).text_color(rgb(theme::AMBER)).child("●"));
                }
                list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let _ = this.ide_open_file(&rel_click, None, true, cx);
                })));
            }
        }
        list
    }

    // -----------------------------------------------------------------------
    // Search & replace
    // -----------------------------------------------------------------------

    fn ide_search_body(&self, cx: &mut Context<Self>) -> Div {
        let search = &self.ide.search;
        let focus_search = self.ide.focus == IdeFocus::Search;
        let editing_query = focus_search && !search.editing_replace;
        let editing_replace = focus_search && search.editing_replace;
        let query_display = if search.query.is_empty() {
            if editing_query {
                "▏".to_string()
            } else {
                "Search workspace…".to_string()
            }
        } else if editing_query {
            format!("{}▏", search.query)
        } else {
            search.query.clone()
        };
        let replace_display = if search.replace.is_empty() {
            if editing_replace {
                "▏".to_string()
            } else {
                "Replace with…".to_string()
            }
        } else if editing_replace {
            format!("{}▏", search.replace)
        } else {
            search.replace.clone()
        };
        let query_box = div()
            .id("ide-search-query")
            .px_2()
            .py(px(5.))
            .rounded_md()
            .bg(rgb(theme::BG_INPUT))
            .border_1()
            .border_color(rgb(if editing_query {
                theme::PURPLE
            } else {
                theme::BORDER
            }))
            .font_family(mono_font())
            .text_size(px(11.))
            .cursor_pointer()
            .text_color(rgb(if search.query.is_empty() && !editing_query {
                theme::TEXT_DIM
            } else {
                theme::TEXT
            }))
            .child(query_display)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.ide.panel = IdePanel::Search;
                this.ide.focus = IdeFocus::Search;
                this.ide.search.editing_replace = false;
                cx.notify();
            }));
        let replace_box = div()
            .id("ide-search-replace")
            .px_2()
            .py(px(5.))
            .rounded_md()
            .bg(rgb(theme::BG_INPUT))
            .border_1()
            .border_color(rgb(if editing_replace {
                theme::PURPLE
            } else {
                theme::BORDER
            }))
            .font_family(mono_font())
            .text_size(px(11.))
            .cursor_pointer()
            .text_color(rgb(if search.replace.is_empty() && !editing_replace {
                theme::TEXT_DIM
            } else {
                theme::TEXT
            }))
            .child(replace_display)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.ide.panel = IdePanel::Search;
                this.ide.focus = IdeFocus::Search;
                this.ide.search.editing_replace = true;
                cx.notify();
            }));
        let case_on = search.case_sensitive;
        let controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id("ide-search-case")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if case_on {
                        theme::PURPLE_SOFT
                    } else {
                        theme::BG_CARD
                    }))
                    .border_1()
                    .border_color(rgb(if case_on {
                        theme::PURPLE_BORDER
                    } else {
                        theme::BORDER
                    }))
                    .text_color(rgb(if case_on {
                        0xc9bdff
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child("Aa")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide.search.case_sensitive = !this.ide.search.case_sensitive;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ide-search-run")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(theme::PURPLE))
                    .text_color(rgb(0xffffff))
                    .hover(|style| style.bg(rgb(0x8f72ff)))
                    .child("Search")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide_run_search(cx);
                    })),
            )
            .child(
                div()
                    .id("ide-search-replace-all")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(theme::PURPLE_SOFT))
                    .border_1()
                    .border_color(rgb(theme::PURPLE_BORDER))
                    .text_color(rgb(0xc9bdff))
                    .hover(|style| style.bg(rgb(0x30285e)))
                    .child("Replace All")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide_replace_all(cx);
                    })),
            );
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(query_box)
            .child(replace_box)
            .child(controls);
        if search.ran {
            let files: usize = {
                let mut seen: Vec<&str> = Vec::new();
                for hit in &search.results {
                    if !seen.contains(&hit.path.as_str()) {
                        seen.push(&hit.path);
                    }
                }
                seen.len()
            };
            body = body.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!(
                        "{} match(es) in {} file(s) · {} scanned{}",
                        search.results.len(),
                        files,
                        search.scanned_files,
                        if search.truncated { " · truncated" } else { "" }
                    )),
            );
        }
        for (i, hit) in search.results.iter().enumerate() {
            let path = hit.path.clone();
            let line = hit.line;
            let col = hit.col;
            let selected = i == search.selected;
            let row = div()
                .id(format!("ide-search-hit-{i}"))
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(theme::PURPLE_SOFT)))
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::TEXT_SOFT))
                                .child(truncate(&format!("{}:{}", hit.path, hit.line), 34)),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(rgb(theme::TEXT_DIM))
                                .child(format!(":{}", hit.col + 1)),
                        ),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(hit.preview.clone()),
                )
                .when(!search.replace.is_empty() && !search.query.is_empty(), |el| {
                    let (preview_after, _) = replace_matches(
                        &hit.preview,
                        &search.query,
                        &search.replace,
                        search.case_sensitive,
                    );
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .px_1()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(theme::BG_DEEP))
                            .border_l_2()
                            .border_color(rgb(theme::GREEN))
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .child(
                                div()
                                    .text_color(rgb(theme::RED))
                                    .whitespace_nowrap()
                                    .child(format!("- {}", truncate(&hit.preview, 44))),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::GREEN))
                                    .whitespace_nowrap()
                                    .child(format!("+ {}", truncate(&preview_after, 44))),
                            ),
                    )
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide.search.selected = i;
                    this.ide_open_at(&path, line, col, cx);
                }));
            body = body.child(row);
        }
        body
    }

    // -----------------------------------------------------------------------
    // Problems
    // -----------------------------------------------------------------------

    fn ide_problems_body(&self, cx: &mut Context<Self>) -> Div {
        let diagnostics = &self.model.ide_handoff.diagnostics;
        let counts = self.model.ide_handoff.diagnostic_counts();
        let current_only = self.ide.problems_current_file;
        let active_path = self
            .ide
            .active_tab
            .and_then(|i| self.ide.tabs.get(i))
            .map(|t| t.path.clone());
        let mut chips = div().flex().flex_row().items_center().gap_1();
        for (sev, count, color, enabled) in [
            (
                DiagnosticSeverity::Error,
                counts.errors,
                theme::RED,
                self.ide.problems_show_errors,
            ),
            (
                DiagnosticSeverity::Warning,
                counts.warnings,
                theme::AMBER,
                self.ide.problems_show_warnings,
            ),
            (
                DiagnosticSeverity::Info,
                counts.infos,
                theme::BLUE,
                self.ide.problems_show_info,
            ),
            (
                DiagnosticSeverity::Hint,
                counts.hints,
                theme::CYAN,
                self.ide.problems_show_hints,
            ),
        ] {
            chips = chips.child(
                div()
                    .id(format!("ide-prob-chip-{}", sev.label()))
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if enabled { color } else { theme::BG_CARD }))
                    .text_color(rgb(if enabled {
                        0x0b0f12
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(format!("{} {}", sev.label(), count))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        match sev {
                            DiagnosticSeverity::Error => {
                                this.ide.problems_show_errors = !this.ide.problems_show_errors;
                            }
                            DiagnosticSeverity::Warning => {
                                this.ide.problems_show_warnings = !this.ide.problems_show_warnings;
                            }
                            DiagnosticSeverity::Info => {
                                this.ide.problems_show_info = !this.ide.problems_show_info;
                            }
                            DiagnosticSeverity::Hint => {
                                this.ide.problems_show_hints = !this.ide.problems_show_hints;
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        let action_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id("ide-prob-current")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .bg(rgb(if current_only {
                        theme::PURPLE_SOFT
                    } else {
                        theme::BG_CARD
                    }))
                    .border_1()
                    .border_color(rgb(if current_only {
                        theme::PURPLE_BORDER
                    } else {
                        theme::BORDER
                    }))
                    .text_color(rgb(if current_only {
                        0xc9bdff
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child("Current file")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide.problems_current_file = !this.ide.problems_current_file;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ide-prob-external")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .bg(rgb(theme::PURPLE_SOFT))
                    .border_1()
                    .border_color(rgb(theme::PURPLE_BORDER))
                    .text_color(rgb(0xc9bdff))
                    .hover(|style| style.bg(rgb(0x30285e)))
                    .child("External check")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide_check_active_external(cx);
                    })),
            );
        let mut rows: Vec<&anuket_ide::Diagnostic> = diagnostics
            .iter()
            .filter(|d| {
                let sev_ok = match d.severity {
                    DiagnosticSeverity::Error => self.ide.problems_show_errors,
                    DiagnosticSeverity::Warning => self.ide.problems_show_warnings,
                    DiagnosticSeverity::Info => self.ide.problems_show_info,
                    DiagnosticSeverity::Hint => self.ide.problems_show_hints,
                };
                sev_ok && (!current_only || active_path.as_deref() == Some(d.path.as_str()))
            })
            .collect();
        rows.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(chips)
            .child(action_row);
        if rows.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No problems matching the current filters."),
            );
        }
        for (i, diag) in rows.iter().enumerate() {
            let color = severity_color(diag.severity);
            let path = diag.path.clone();
            let fix_path = diag.path.clone();
            let line = diag.line;
            let col = diag.col;
            let has_fix = diag.fix.is_some();
            let fix_label = diag
                .fix
                .as_ref()
                .map(|fix| truncate(&fix.title, 44))
                .unwrap_or_default();
            let main = div()
                .id(format!("ide-problem-{i}"))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(color))
                                .child(diag.severity.glyph()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(truncate(
                                    &format!("{}:{}:{}", diag.path, diag.line, diag.col + 1),
                                    32,
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(rgb(theme::TEXT_DIM))
                                .child(format!("[{}]", diag.source)),
                        )
                        .when_some(diag.code.as_ref(), |el, code| {
                            el.child(
                                div()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(format!("{code}")),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(&diag.message, 88)),
                );
            let mut card = div()
                .flex()
                .flex_row()
                .items_start()
                .gap_1()
                .rounded_sm()
                .p_1()
                .bg(rgb(theme::BG_CARD));
            if has_fix {
                card = card
                    .child(
                        main.child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::BLUE))
                                .child(format!("Fix: {fix_label}")),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide_open_at(&path, line, col, cx);
                        })),
                    )
                    .child(
                        div()
                            .id(format!("ide-problem-fix-{i}"))
                            .flex_none()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(rgb(theme::PURPLE_SOFT))
                            .border_1()
                            .border_color(rgb(theme::PURPLE_BORDER))
                            .text_size(px(10.))
                            .text_color(rgb(0xc9bdff))
                            .hover(|style| style.bg(rgb(0x30285e)))
                            .child("Fix")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.ide_apply_fix(&fix_path, line, cx);
                            })),
                    );
            } else {
                card = card.child(main.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_open_at(&path, line, col, cx);
                })));
            }
            body = body.child(card);
        }
        body
    }

    // -----------------------------------------------------------------------
    // Outline
    // -----------------------------------------------------------------------

    fn ide_debug_body(&self, cx: &mut Context<Self>) -> Div {
        let mut root = div().flex().flex_col().gap_2().p_3().w_full();
        let st = &self.ide.dap_state;
        let live = self.ide.dap.as_ref().is_some_and(|c| c.is_alive());
        let state_label = if !live {
            "IDLE"
        } else if st.paused {
            "PAUSED"
        } else {
            "RUNNING"
        };
        let state_color = if !live {
            theme::TEXT_DIM
        } else if st.paused {
            theme::AMBER
        } else {
            theme::GREEN
        };

        let adapters = self.ide_dap_available_adapters();
        let selected_idx = if adapters.is_empty() {
            0
        } else {
            self.ide.dap_adapter_idx.min(adapters.len() - 1)
        };

        // Status header card
        let mut status_card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(theme::BG_CARD))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(crate::shell::widgets::beacon(state_color, if live { 7.0 } else { 5.0 }))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(state_color))
                                    .child(state_label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(
                                st.stop_reason
                                    .as_deref()
                                    .map(|r| format!("reason: {r}"))
                                    .unwrap_or_else(|| "stdio DAP".into()),
                            ),
                    ),
            );
        if let Some(msg) = &self.ide.dap_status {
            status_card = status_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(truncate(msg, 72)),
            );
        }
        root = root.child(status_card);

        // Adapter chips
        let mut adapter_row = div().flex().flex_row().flex_wrap().gap_1().items_center();
        if adapters.is_empty() {
            adapter_row = adapter_row.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("No DAP adapters found on PATH (lldb-dap, codelldb, debugpy, dlv, gdb)"),
            );
        } else {
            for (idx, (label, _, _)) in adapters.iter().enumerate() {
                let active = idx == selected_idx;
                adapter_row = adapter_row.child(
                    div()
                        .id(format!("dap-adapter-{idx}"))
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if active {
                            theme::PURPLE
                        } else {
                            theme::BORDER
                        }))
                        .bg(rgb(if active {
                            theme::PURPLE_SOFT
                        } else {
                            theme::BG_CARD
                        }))
                        .text_size(px(10.))
                        .text_color(rgb(if active {
                            theme::TEXT
                        } else {
                            theme::TEXT_MUTED
                        }))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide.dap_adapter_idx = idx;
                            cx.notify();
                        }))
                        .child(label.clone()),
                );
            }
        }
        root = root.child(adapter_row);

        // Transport controls
        let mut controls = div().flex().flex_row().flex_wrap().gap_1();
        if live {
            controls = controls
                .child(
                    div()
                        .id("dap-stop")
                        .px_2()
                        .py(px(3.))
                        .rounded_sm()
                        .bg(rgb(theme::RED))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0x0b0f12))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_dap_action("disconnect", cx);
                        }))
                        .child("Stop"),
                )
                .child(
                    div()
                        .id("dap-refresh")
                        .px_2()
                        .py(px(3.))
                        .rounded_sm()
                        .bg(rgb(theme::BG_CARD_HOVER))
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_dap_refresh(cx);
                        }))
                        .child("Sync"),
                );
            for (id, label, action) in [
                ("dap-cont", "Continue", "continue"),
                ("dap-over", "Over", "next"),
                ("dap-in", "In", "stepIn"),
                ("dap-out", "Out", "stepOut"),
            ] {
                controls = controls.child(
                    div()
                        .id(id)
                        .px_2()
                        .py(px(3.))
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .bg(rgb(theme::BG_CARD))
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide_dap_action(action, cx);
                        }))
                        .child(label),
                );
            }
        } else {
            controls = controls.child(
                div()
                    .id("dap-launch")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .bg(rgb(theme::PURPLE))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0x0b0f12))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ide_dap_launch_active(cx);
                    }))
                    .child("▶ Launch Active"),
            );
        }
        root = root.child(controls);

        // Threads
        if !st.threads.is_empty() {
            root = root.child(
                div()
                    .pt_1()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!("THREADS ({})", st.threads.len())),
            );
            for th in &st.threads {
                let tid = th.id;
                let active = st.active_thread_id == Some(tid);
                root = root.child(
                    div()
                        .id(format!("dap-thread-{tid}"))
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(if active {
                            theme::PURPLE_SOFT
                        } else {
                            theme::BG_CARD
                        }))
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide_dap_select_thread(tid, cx);
                        }))
                        .child(format!("#{tid}  {}", th.name)),
                );
            }
        }

        // Stack frames
        if !st.stack_frames.is_empty() {
            root = root.child(
                div()
                    .pt_1()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!("CALL STACK ({})", st.stack_frames.len())),
            );
            for (i, frame) in st.stack_frames.iter().enumerate() {
                let target_file = frame.file.clone();
                let line = frame.line;
                let loc = target_file
                    .as_deref()
                    .map(|f| format!("{f}:{line}"))
                    .unwrap_or_else(|| format!("line {line}"));
                let mut row = div()
                    .id(format!("dap-frame-{i}"))
                    .flex()
                    .flex_col()
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .bg(rgb(theme::BG_CARD))
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT))
                            .child(truncate(&frame.name, 42)),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&loc, 48)),
                    );
                if let Some(file) = target_file {
                    row = row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.ide_open_file(&file, Some(line as usize), true, cx);
                    }));
                }
                root = root.child(row);
            }
        }

        // Variables
        if !st.variables.is_empty() {
            root = root.child(
                div()
                    .pt_1()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!("VARIABLES ({})", st.variables.len())),
            );
            for var in &st.variables {
                root = root.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(theme::BG_CARD))
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .child(
                            div()
                                .text_color(rgb(theme::PURPLE))
                                .child(truncate(&var.name, 20)),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(truncate(&var.value, 28)),
                        ),
                );
            }
        }

        // Breakpoints across workspace
        let bp_total: usize = self.ide.breakpoints.values().map(|s| s.len()).sum();
        root = root.child(
            div()
                .pt_1()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_DIM))
                .child(format!("BREAKPOINTS ({bp_total})")),
        );
        if bp_total == 0 {
            root = root.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("Click any line number in the editor gutter to toggle a breakpoint."),
            );
        } else {
            let mut idx = 0usize;
            for (file, lines) in &self.ide.breakpoints {
                for &line in lines {
                    let f_open = file.clone();
                    let f_rm = file.clone();
                    root = root.child(
                        div()
                            .id(format!("dap-bp-{idx}"))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(theme::BG_CARD))
                            .child(
                                div()
                                    .id(format!("dap-bp-open-{idx}"))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .flex_1()
                                    .min_w_0()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.ide_open_file(&f_open, Some(line as usize), true, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(theme::RED))
                                            .child("●"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .font_family(mono_font())
                                            .text_color(rgb(theme::TEXT))
                                            .child(truncate(&format!("{file}:{line}"), 36)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(format!("dap-bp-rm-{idx}"))
                                    .px_1()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.ide_toggle_breakpoint(&f_rm, line, cx);
                                    }))
                                    .child("×"),
                            ),
                    );
                    idx += 1;
                }
            }
        }
        root
    }

    fn ide_outline_body(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_1().p_2();
        if let Some(manager) = &self.ide.lsp {
            if let Some(tab) = self.ide.active_tab.and_then(|idx| self.ide.tabs.get(idx)) {
                let status = match manager.status(&tab.language_id) {
                    anuket_ide::LspStatus::Running { program } => {
                        format!("LSP: {program} running")
                    }
                    anuket_ide::LspStatus::Starting { program } => {
                        format!("LSP: {program} starting…")
                    }
                    anuket_ide::LspStatus::Unavailable { reason } => {
                        format!("LSP: {}", truncate(&reason, 52))
                    }
                    anuket_ide::LspStatus::NotConfigured => "LSP: not configured".to_string(),
                };
                body = body.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::CYAN))
                        .child(status),
                );
            }
        }
        let Some(tab) = self.ide.active_tab.and_then(|idx| self.ide.tabs.get(idx)) else {
            return body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Open a file to see its symbol outline."),
            );
        };
        let text = tab.doc.text();
        let Some(snapshot) = syntax::parse(&tab.language_id, &text) else {
            return body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!(
                        "No tree-sitter grammar wired for {} yet — outline unavailable.",
                        tab.language_id
                    )),
            );
        };
        body = body.child(
            div()
                .text_size(px(9.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme::TEXT_DIM))
                .child(format!(
                    "{} SYMBOLS · {}",
                    snapshot.outline.len(),
                    truncate(&tab.path, 26)
                )),
        );
        if snapshot.outline.is_empty() {
            return body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No symbols found."),
            );
        }
        for (i, symbol) in snapshot.outline.iter().enumerate() {
            let mut depth = 0usize;
            let mut parent = symbol.parent;
            while let Some(p) = parent {
                depth += 1;
                if depth >= 12 {
                    break;
                }
                parent = snapshot.outline.get(p).and_then(|s| s.parent);
            }
            let kind_color = match symbol.kind {
                syntax::SymbolKind::Function | syntax::SymbolKind::Method => theme::CYAN,
                syntax::SymbolKind::Struct
                | syntax::SymbolKind::Enum
                | syntax::SymbolKind::Trait
                | syntax::SymbolKind::TypeAlias => theme::PURPLE,
                syntax::SymbolKind::Const | syntax::SymbolKind::Static => theme::AMBER,
                _ => theme::TEXT_MUTED,
            };
            let sym_path = tab.path.clone();
            let line = symbol.line;
            let col = symbol.col;
            let mut info = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(&symbol.name, 30)),
                );
            if let Some(detail) = &symbol.detail {
                info = info.child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(truncate(detail, 42)),
                );
            }
            let row = div()
                .id(format!("ide-outline-{i}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl(px(8.0 + depth as f32 * 12.0))
                .pr_1()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .text_size(px(9.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(kind_color))
                        .child(symbol.kind.glyph()),
                )
                .child(info)
                .child(
                    div()
                        .flex_none()
                        .text_size(px(9.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!(":{}", symbol.line)),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_open_at(&sym_path, line, col, cx);
                }));
            body = body.child(row);
        }
        body
    }

    // -----------------------------------------------------------------------
    // Extensions
    // -----------------------------------------------------------------------

    fn ide_extensions_body(&self, cx: &mut Context<Self>) -> Div {
        let extensions = &self.model.extensions;
        let mut body = div().flex().flex_col().gap_2().p_2();
        // Live Extension Health & Conflict Dashboard powered by subsidiary engines
        // (cached in IdeState and refreshed on every extension/SDK mutation).
        let audit = &self.ide.ext_audit;
        let tc_report = &self.ide.ext_toolchains;
        let tc_missing_count = tc_report.iter().filter(|r| !r.missing.is_empty()).count();
        let tc_ok_count = tc_report.len().saturating_sub(tc_missing_count);
        let health_color = if !audit.override_issues.is_empty() {
            theme::RED
        } else if !audit.collisions.is_empty() || tc_missing_count > 0 {
            theme::AMBER
        } else {
            theme::GREEN
        };
        let mut health_card = section_card("EXTENSION HEALTH")
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(crate::shell::beacon(health_color, 5.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child(format!(
                                "{} collision(s) · {} rule issue(s)",
                                audit.collisions.len(),
                                audit.override_issues.len()
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(crate::shell::hud_stat_chip(
                        "sdk ok",
                        tc_ok_count.to_string(),
                        theme::GREEN,
                    ))
                    .child(crate::shell::hud_stat_chip(
                        "missing",
                        tc_missing_count.to_string(),
                        if tc_missing_count > 0 {
                            theme::AMBER
                        } else {
                            theme::TEXT_DIM
                        },
                    )),
            );
        for issue in audit.override_issues.iter().take(3) {
            health_card = health_card.child(
                div()
                    .text_size(px(9.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::RED))
                    .child(truncate(&issue.detail, 56)),
            );
        }
        for col in audit.collisions.iter().take(3) {
            health_card = health_card.child(
                div()
                    .text_size(px(9.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::AMBER))
                    .child(truncate(
                        &format!("{} -> {} ({})", col.pattern, col.winner, col.reason),
                        56,
                    )),
            );
        }
        body = body.child(health_card);
        if let Some(status) = self.ide.ext_status.clone() {
            body = body.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::CYAN))
                    .child(truncate(&status, 88)),
            );
        }
        let active_resolution = self
            .ide
            .active_tab
            .and_then(|i| self.ide.tabs.get(i))
            .and_then(|t| t.resolution.clone().map(|res| (t.path.clone(), res)));
        if let Some((path, res)) = active_resolution {
            let mut card = section_card("ACTIVE FILE RESOLUTION")
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(&path, 40)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT))
                        .child(format!("{} ({})", res.language_name, res.language_id)),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!(
                            "owner {} · parser {} · resolved by {}",
                            truncate(&res.extension_id, 26),
                            res.parser,
                            res.resolved_by
                        )),
                );
            if let Some(overlay) = &res.overlay_extension {
                card = card.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::CYAN))
                        .child(format!("framework overlay: {}", truncate(overlay, 32))),
                );
            }
            if !res.framework_ids.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!("frameworks: {}", res.framework_ids.join(", "))),
                );
            }
            card = card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!(
                        "capabilities: {}",
                        truncate(&res.capabilities.join(", "), 90)
                    )),
            );
            if !res.conflicts.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(9.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!("PARSER CONFLICT RESOLUTION ({})", res.conflicts.len())),
                );
            }
            for (ci, conflict) in res.conflicts.iter().enumerate() {
                let pattern = path.clone();
                let ext_id = conflict.extension_id.clone();
                let chosen = conflict.chosen;
                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if chosen {
                                        theme::GREEN
                                    } else {
                                        theme::TEXT_SOFT
                                    }))
                                    .child(format!(
                                        "{} {}",
                                        if chosen { "✓" } else { "·" },
                                        truncate(&conflict.name, 26)
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(truncate(&conflict.reason, 84)),
                            ),
                    );
                if !chosen {
                    row = row.child(
                        div()
                            .id(format!("ide-ext-use-{ci}"))
                            .flex_none()
                            .px_2()
                            .py(px(1.))
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(rgb(theme::PURPLE_SOFT))
                            .border_1()
                            .border_color(rgb(theme::PURPLE_BORDER))
                            .text_size(px(9.))
                            .text_color(rgb(0xc9bdff))
                            .hover(|style| style.bg(rgb(0x30285e)))
                            .child("Use")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.ide_set_override(&pattern, &ext_id, cx);
                            })),
                    );
                }
                card = card.child(row);
            }
            body = body.child(card);
        }
        let overrides: Vec<(String, String)> = extensions
            .overrides()
            .iter()
            .map(|(pattern, ext)| (pattern.clone(), ext.clone()))
            .collect();
        if !overrides.is_empty() {
            let mut card = section_card("EXPLICIT OVERRIDES");
            for (pattern, ext_id) in overrides {
                let pattern_click = pattern.clone();
                card = card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_family(mono_font())
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::TEXT))
                                        .child(truncate(&pattern, 34)),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::TEXT_MUTED))
                                        .child(truncate(&ext_id, 40)),
                                ),
                        )
                        .child(
                            div()
                                .id(format!("ide-override-clear-{pattern}"))
                                .flex_none()
                                .px_2()
                                .py(px(1.))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(theme::RED_SOFT))
                                .border_1()
                                .border_color(rgb(theme::RED_BORDER))
                                .text_size(px(9.))
                                .text_color(rgb(theme::RED))
                                .hover(|style| style.bg(rgb(0x44202a)))
                                .child("Clear")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.ide_clear_override(&pattern_click, cx);
                                })),
                        ),
                );
            }
            body = body.child(card);
        }
        let mut filters = div().flex().flex_row().flex_wrap().items_center().gap_1();
        let all_active = self.ide.ext_kind_filter.is_none();
        filters = filters.child(
            div()
                .id("ide-ext-filter-all")
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .bg(rgb(if all_active {
                    theme::PURPLE
                } else {
                    theme::BG_CARD
                }))
                .text_color(rgb(if all_active {
                    0xffffff
                } else {
                    theme::TEXT_MUTED
                }))
                .child(format!("All {}", extensions.catalog().len()))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.ide.ext_kind_filter = None;
                    cx.notify();
                })),
        );
        for kind in [
            ExtensionKind::Language,
            ExtensionKind::Framework,
            ExtensionKind::Tooling,
            ExtensionKind::Linter,
            ExtensionKind::Theme,
            ExtensionKind::Keymap,
        ] {
            let count = extensions.catalog().iter().filter(|d| d.kind == kind).count();
            if count == 0 {
                continue;
            }
            let active = self.ide.ext_kind_filter == Some(kind);
            filters = filters.child(
                div()
                    .id(format!("ide-ext-filter-{}", kind.label()))
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if active {
                        theme::PURPLE
                    } else {
                        theme::BG_CARD
                    }))
                    .text_color(rgb(if active {
                        0xffffff
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(format!("{} {count}", kind.label()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.ide.ext_kind_filter = Some(kind);
                        cx.notify();
                    })),
            );
        }
        body = body.child(filters);
        let enabled_total = extensions
            .catalog()
            .iter()
            .filter(|d| extensions.is_enabled(&d.id))
            .count();
        body = body.child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(format!(
                    "{enabled_total} of {} extensions enabled · {} active frameworks detected",
                    extensions.catalog().len(),
                    self.model.sdk.frameworks.len()
                )),
        );
        for (i, def) in extensions.catalog().iter().enumerate() {
            if let Some(kind) = self.ide.ext_kind_filter {
                if def.kind != kind {
                    continue;
                }
            }
            let enabled = extensions.is_enabled(&def.id);
            let id = def.id.clone();
            let toggle = div()
                .id(format!("ide-ext-toggle-{i}"))
                .flex_none()
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(9.))
                .font_weight(FontWeight::SEMIBOLD)
                .bg(rgb(if enabled {
                    theme::GREEN_SOFT
                } else {
                    theme::PURPLE_SOFT
                }))
                .border_1()
                .border_color(rgb(if enabled {
                    theme::GREEN_BORDER
                } else {
                    theme::PURPLE_BORDER
                }))
                .text_color(rgb(if enabled {
                    theme::GREEN
                } else {
                    0xc9bdff
                }))
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(if enabled { "Disable" } else { "Enable" })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_toggle_extension(&id, cx);
                }));
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(theme::BG_PANEL_ALT))
                .border_1()
                .border_color(rgb(if enabled {
                    theme::BORDER
                } else {
                    theme::BORDER_SOFT
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if enabled {
                                            theme::TEXT
                                        } else {
                                            theme::TEXT_DIM
                                        }))
                                        .child(truncate(&def.name, 30)),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::TEXT_DIM))
                                        .child(format!(
                                            "{} · {} · {}",
                                            def.publisher,
                                            def.kind.label(),
                                            if def.builtin { "Built-in" } else { "Custom" }
                                        )),
                                ),
                        )
                        .child(toggle),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(def.description.clone()),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!(
                            "id {} · priority {} · {} capabilities",
                            truncate(&def.id, 28),
                            def.priority,
                            def.capabilities.len()
                        )),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!(
                            "patterns: {} · languages: {}",
                            truncate(&def.patterns.join(" "), 40),
                            truncate(&def.languages.join(", "), 22)
                        )),
                );
            if !def.frameworks.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::CYAN))
                        .child(format!("frameworks: {}", truncate(&def.frameworks.join(", "), 48))),
                );
            }
            if !def.requires_tools.is_empty() {
                let mut tools_row = div().flex().flex_row().flex_wrap().gap_1();
                for tool in &def.requires_tools {
                    let installed = self.model.sdk.has_tool(tool);
                    tools_row = tools_row.child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(if installed {
                                theme::GREEN_SOFT
                            } else {
                                theme::AMBER_SOFT
                            }))
                            .text_size(px(9.))
                            .text_color(rgb(if installed {
                                theme::GREEN
                            } else {
                                theme::AMBER
                            }))
                            .child(format!(
                                "{} {tool}",
                                if installed { "✓" } else { "missing" }
                            )),
                    );
                }
                card = card.child(tools_row);
            }
            body = body.child(card);
        }
        body
    }

    // -----------------------------------------------------------------------
    // SDK & toolchains
    // -----------------------------------------------------------------------

    fn ide_sdk_body(&self, cx: &mut Context<Self>) -> Div {
        let snap = &self.model.sdk;
        let mut body = div().flex().flex_col().gap_2().p_2().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .id("ide-sdk-redetect")
                        .px_2()
                        .py(px(3.))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(theme::PURPLE_SOFT))
                        .border_1()
                        .border_color(rgb(theme::PURPLE_BORDER))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xc9bdff))
                        .hover(|style| style.bg(rgb(0x30285e)))
                        .child("Re-detect toolchains")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_redetect_sdk(true, cx);
                        })),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(age_seconds_label(snap.detected_at_ms)),
                ),
        );
        if let Some(message) = self.ide.sdk_message.clone() {
            body = body.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::CYAN))
                    .child(truncate(&message, 88)),
            );
        }
        let active_language = self
            .ide
            .active_tab
            .and_then(|i| self.ide.tabs.get(i))
            .map(|t| t.language_id.clone());
        if let Some(lang_id) = active_language {
            let (installed, missing) = snap.recommendation(&lang_id);
            let card = section_card(&format!("RECOMMENDED FOR {}", lang_id.to_uppercase()));
            let mut row = div().flex().flex_row().flex_wrap().gap_1();
            if installed.is_empty() && missing.is_empty() {
                row = row.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("No specific toolchain metadata for this language."),
                );
            }
            for tool in installed {
                row = row.child(
                    div()
                        .px_2()
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::GREEN_SOFT))
                        .border_1()
                        .border_color(rgb(theme::GREEN_BORDER))
                        .text_size(px(9.))
                        .text_color(rgb(theme::GREEN))
                        .child(format!("✓ {tool}")),
                );
            }
            for tool in missing {
                row = row.child(
                    div()
                        .px_2()
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::AMBER_SOFT))
                        .border_1()
                        .border_color(rgb(theme::AMBER_BORDER))
                        .text_size(px(9.))
                        .text_color(rgb(theme::AMBER))
                        .child(format!("missing {tool}")),
                );
            }
            body = body.child(card.child(row));
        }
        let mut frameworks_card = section_card(&format!("DETECTED FRAMEWORKS ({})", snap.frameworks.len()));
        if snap.frameworks.is_empty() {
            frameworks_card = frameworks_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No project frameworks detected yet."),
            );
        } else {
            let mut row = div().flex().flex_row().flex_wrap().gap_1();
            for fw in &snap.frameworks {
                row = row.child(
                    div()
                        .px_2()
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::BG_PANEL_ALT))
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .text_size(px(9.))
                        .text_color(rgb(theme::CYAN))
                        .child(format!("{} · {}", fw.name, fw.category)),
                );
            }
            frameworks_card = frameworks_card.child(row);
        }
        body = body.child(frameworks_card);
        let mut manifests_card = section_card(&format!("MANIFESTS ({})", snap.manifests.len()));
        if snap.manifests.is_empty() {
            manifests_card = manifests_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No package manifests found in the workspace."),
            );
        }
        for manifest in snap.manifests.iter().take(24) {
            let mut tools_row = div().flex().flex_row().flex_wrap().gap_1();
            for tool in &manifest.tools {
                let ok = snap.has_tool(tool);
                tools_row = tools_row.child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(if ok { theme::GREEN } else { theme::AMBER }))
                        .child(format!("{} {tool}", if ok { "✓" } else { "!" })),
                );
            }
            let mut entry = div()
                .flex()
                .flex_col()
                .gap_1()
                .py_1()
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(&manifest.path, 40)),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!(
                            "{} · tools: {} · frameworks: {}",
                            manifest.ecosystem,
                            truncate(&manifest.tools.join(", "), 34),
                            truncate(&manifest.frameworks.join(", "), 34)
                        )),
                );
            if manifest.tools.iter().any(|tool| snap.has_tool(tool)) {
                entry = entry.child(tools_row);
            }
            manifests_card = manifests_card.child(entry);
        }
        body = body.child(manifests_card);
        let mut toolchains_card = section_card(&format!("TOOLCHAINS ({})", snap.toolchains.len()));
        if snap.toolchains.is_empty() {
            toolchains_card = toolchains_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No compilers, runtimes or package managers detected on PATH."),
            );
        }
        for tool in snap.toolchains.iter().take(60) {
            toolchains_card = toolchains_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SOFT))
                                    .child(tool.name.clone()),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(truncate(&tool.version, 26)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(format!(
                                "{} · {} · {}",
                                tool.kind.label(),
                                tool.language,
                                tool.command
                            )),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&tool.path, 48)),
                    ),
            );
        }
        body = body.child(toolchains_card);
        body
    }

    // -----------------------------------------------------------------------
    // Context handoff
    // -----------------------------------------------------------------------

    fn ide_context_body(&self, cx: &mut Context<Self>) -> Div {
        let handoff = &self.model.ide_handoff;
        let counts = handoff.diagnostic_counts();
        let bridge_snap = anuket_ide::bridge::IdeIntelligenceSnapshot::load(
            std::path::Path::new(&self.model.project_root),
        );
        let fresh_diags = bridge_snap.diagnostics.iter().filter(|d| !d.stale).count();
        let stale_diags = bridge_snap.diagnostics.iter().filter(|d| d.stale).count();
        let mut bridge_card = section_card("INTELLIGENCE BRIDGE")
            .child(kv(
                "Branch",
                bridge_snap
                    .execution
                    .branch
                    .clone()
                    .unwrap_or_else(|| self.model.branch.clone()),
            ))
            .child(kv(
                "Diagnostics",
                format!("{fresh_diags} fresh · {stale_diags} stale"),
            ));
        if fresh_diags + stale_diags > 0 {
            bridge_card = bridge_card.child(crate::shell::stacked_ratio_bar(
                &[
                    (fresh_diags as f32, theme::GREEN),
                    (stale_diags as f32, theme::AMBER),
                ],
                4.0,
            ));
        }
        if let Some(build) = bridge_snap.builds.first() {
            bridge_card = bridge_card.child(kv(
                "Last build",
                format!("{} · {:?}", build.system, build.status),
            ));
        }
        if let Some(dbg) = &bridge_snap.debug {
            bridge_card = bridge_card.child(kv(
                "Debugger",
                format!(
                    "{} · {} thread(s) · {} bp",
                    if dbg.paused {
                        "paused"
                    } else if dbg.active {
                        "active"
                    } else {
                        "idle"
                    },
                    dbg.threads.len(),
                    dbg.breakpoints.len()
                ),
            ));
        }
        let mut outline_card = section_card("SYMBOL OUTLINE");
        if let Some(tab) = self.ide.active_tab.and_then(|i| self.ide.tabs.get(i)) {
            let outline = extract_symbol_outline(&tab.doc, 24);
            if outline.is_empty() {
                outline_card = outline_card.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child("No declarations detected in active buffer."),
                );
            } else {
                let path = tab.path.clone();
                for (row_idx, label) in outline {
                    let p = path.clone();
                    outline_card = outline_card.child(
                        div()
                            .id(format!("ide-outline-{row_idx}"))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_1()
                            .py(px(2.))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(theme::BG_CARD)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.ide_open_at(&p, row_idx + 1, 0, cx);
                            }))
                            .child(
                                div()
                                    .w(px(30.))
                                    .flex_none()
                                    .font_family(mono_font())
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(format!("L{}", row_idx + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_family(mono_font())
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::TEXT_SOFT))
                                    .child(truncate(&label, 38)),
                            ),
                    );
                }
            }
        } else {
            outline_card = outline_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("Open a file to inspect its symbols."),
            );
        }
        let mut budget_card = section_card("CONTEXT BUDGET");
        let active_chars = self
            .ide
            .active_tab
            .and_then(|i| self.ide.tabs.get(i))
            .map(|t| t.doc.text().len())
            .unwrap_or(0);
        let diag_chars: usize = bridge_snap
            .diagnostics
            .iter()
            .filter(|d| !d.stale)
            .map(|d| d.message.len() + d.location.file.len() + 24)
            .sum();
        let pin_chars: usize = handoff
            .pins
            .iter()
            .map(|p| p.path.len() + p.label.len() + 16)
            .sum();
        let used_chars = active_chars + diag_chars + pin_chars;
        let budget_cap = 16_000usize;
        let est_tokens = (used_chars + 3) / 4;
        let used_pct = ((used_chars as f32 / budget_cap as f32) * 100.0).clamp(0.0, 100.0) as u8;
        budget_card = budget_card
            .child(kv(
                "Estimated",
                format!("~{est_tokens} tok ({used_pct}% of 4k budget)"),
            ))
            .child(crate::shell::segmented_bar(
                used_pct,
                16,
                210.0,
                5.0,
                if used_pct > 85 {
                    theme::RED
                } else if used_pct > 60 {
                    theme::AMBER
                } else {
                    theme::GREEN
                },
                0x1e262c,
            ))
            .child(crate::shell::stacked_ratio_bar(
                &[
                    (active_chars as f32, theme::BLUE),
                    (diag_chars as f32, theme::RED),
                    (pin_chars as f32, theme::PURPLE),
                ],
                4.0,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(9.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!("buf {active_chars}c"))
                    .child(format!("diag {diag_chars}c"))
                    .child(format!("pins {pin_chars}c")),
            );
        let mut overview = section_card("SESSION HANDOFF")
            .child(kv("Surface", handoff.active_surface.clone()))
            .child(kv("Updated", age_seconds_label(handoff.updated_at_ms)))
            .child(kv(
                "Editor",
                handoff
                    .editor
                    .active_path
                    .clone()
                    .unwrap_or_else(|| "no file".to_string()),
            ))
            .child(kv(
                "Cursor",
                format!(
                    "Ln {}, Col {}",
                    handoff.editor.cursor_line,
                    handoff.editor.cursor_col + 1
                ),
            ))
            .child(kv(
                "Language",
                handoff
                    .language_id
                    .clone()
                    .unwrap_or_else(|| "—".to_string()),
            ))
            .child(kv(
                "Diagnostics",
                format!(
                    "{} errors · {} warnings · {} info · {} hints",
                    counts.errors, counts.warnings, counts.infos, counts.hints
                ),
            ))
            .child(kv(
                "Open files",
                format!(
                    "{} open · {} dirty",
                    handoff.editor.open_files.len(),
                    handoff.editor.dirty_files.len()
                ),
            ))
            .child(kv(
                "Git",
                format!(
                    "{} · {}",
                    handoff
                        .branch
                        .clone()
                        .unwrap_or_else(|| self.model.branch.clone()),
                    handoff
                        .git_summary
                        .clone()
                        .unwrap_or_else(|| "clean".to_string())
                ),
            ))
            .child(kv(
                "Terminal cwd",
                handoff
                    .terminal_cwd
                    .clone()
                    .unwrap_or_else(|| "—".to_string()),
            ))
            .child(kv(
                "IDE edits",
                if handoff.ide_changed_files.is_empty() {
                    "none".to_string()
                } else {
                    truncate(&handoff.ide_changed_files.join(", "), 80)
                },
            ));
        if let Some(sel) = &handoff.editor.selection {
            overview = overview.child(kv("Selection", format!("{} · {}", sel.path, sel.summary())));
        }
        if let Some(task) = &handoff.agent.last_task {
            overview = overview.child(kv("Last task", truncate(task, 80)));
        }
        if let Some(session) = &handoff.agent.session_id {
            overview = overview.child(kv(
                "Agent",
                format!(
                    "{} · {}/{}",
                    truncate(session, 18),
                    handoff.agent.provider_label.clone().unwrap_or_default(),
                    handoff.agent.model_label.clone().unwrap_or_default()
                ),
            ));
        }
        if handoff.agent.running {
            overview = overview.child(kv("Agent state", "running"));
        }
        if let Some(approval) = &handoff.agent.pending_approval {
            overview = overview.child(kv("Approval", truncate(approval, 60)));
        }
        let mut pins_card = section_card(&format!("PINNED CONTEXT ({})", handoff.pins.len()));
        if handoff.pins.is_empty() {
            pins_card = pins_card.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Pin the current line or selection in the editor to attach it to the next agent turn."),
            );
        }
        for (i, pin) in handoff.pins.iter().enumerate() {
            pins_card = pins_card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::TEXT_SOFT))
                                    .child(truncate(&pin.label, 76)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(pin.range_label()),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("ide-pin-rm-{i}"))
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .hover(|style| {
                                style
                                    .bg(rgb(theme::RED_SOFT))
                                    .text_color(rgb(theme::RED))
                            })
                            .child("×")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.ide_remove_pin(i, cx);
                            })),
                    ),
            );
        }
        let prompt = handoff.starter_prompt();
        let context_snippet = handoff.agent_prompt_context(1200);
        let prompt_for_copy = prompt.clone();
        let context_for_copy = context_snippet.clone();
        let actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .child(
                div()
                    .id("ide-ctx-copy-prompt")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme::PURPLE_SOFT))
                    .border_1()
                    .border_color(rgb(theme::PURPLE_BORDER))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xc9bdff))
                    .hover(|style| style.bg(rgb(0x30285e)))
                    .child("Copy Agent Prompt")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            prompt_for_copy.clone(),
                        ));
                        this.ide.status_flash = Some("Copied starter prompt".to_string());
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ide-ctx-copy-context")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme::BG_CARD))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_SOFT))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .child("Copy Context")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            context_for_copy.clone(),
                        ));
                        this.ide.status_flash = Some("Copied agent context".to_string());
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ide-ctx-save-snapshot")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme::BG_CARD))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_SOFT))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .child("Save Snapshot")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.capture_ide_handoff();
                        this.ide.status_flash = Some("Saved handoff snapshot".to_string());
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ide-ctx-open-agent")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme::GREEN_SOFT))
                    .border_1()
                    .border_color(rgb(theme::GREEN_BORDER))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::GREEN))
                    .hover(|style| style.bg(rgb(0x163e33)))
                    .child("Open Agent →")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.switch_surface_with_handoff(Surface::AgentCommandCenter, cx);
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(bridge_card)
            .child(budget_card)
            .child(outline_card)
            .child(overview)
            .child(pins_card)
            .child(actions)
            .child(preview_card("STARTER PROMPT", &prompt))
            .child(preview_card("AGENT CONTEXT (1,200 chars)", &context_snippet))
    }

    // The remaining main-column rendering lives below.
    fn completion_kind_glyph(kind: CompletionKind) -> &'static str {
        match kind {
            CompletionKind::Keyword => "kw",
            CompletionKind::Type => "ty",
            CompletionKind::Function => "fn",
            CompletionKind::Method => "m",
            CompletionKind::Property => "p",
            CompletionKind::Variable => "v",
            CompletionKind::Snippet => "sn",
            CompletionKind::Module => "mod",
            CompletionKind::Constant => "c",
            CompletionKind::Text => "t",
        }
    }
}

impl Shell {
    fn ide_main_column(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(self.ide_focus_banner(cx), |el, banner| el.child(banner))
            .child(self.ide_tab_bar(cx))
            .child(self.ide_context_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(self.ide.active_tab.is_some(), |el| {
                        el.child(self.ide_editor(cx))
                    })
                    .when(self.ide.active_tab.is_none(), |el| {
                        el.child(self.ide_editor_empty(cx))
                    }),
            )
            .when(self.ide.show_terminal, |el| {
                el.child(self.ide_terminal_panel(cx))
            })
    }

    fn ide_focus_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let plan = self.ide.focus_banner.as_ref()?;
        if plan.reason.trim().is_empty() && plan.suggested_actions.is_empty() {
            return None;
        }
        let reason = truncate(&plan.reason, 110);
        let target = match (&plan.active_file, plan.target_line) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.clone(),
            _ => String::new(),
        };
        let mut chips = div().flex().flex_row().items_center().gap_1();
        for action in plan.suggested_actions.iter().take(4) {
            chips = chips.child(
                div()
                    .px_2()
                    .py(px(1.))
                    .rounded_sm()
                    .bg(rgb(theme::PURPLE_SOFT))
                    .border_1()
                    .border_color(rgb(theme::PURPLE_BORDER))
                    .text_size(px(9.))
                    .text_color(rgb(0xc9bdff))
                    .child(truncate(action, 42)),
            );
        }
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(5.))
                .bg(rgb(0x17142c))
                .border_b_1()
                .border_color(rgb(theme::PURPLE_BORDER))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::PURPLE))
                        .child("AGENT HANDOFF"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::TEXT_SOFT))
                                .child(reason),
                        )
                        .when(!target.is_empty(), |el| {
                            el.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(target.clone()),
                            )
                        }),
                )
                .child(chips)
                .child(
                    div()
                        .id("ide-banner-dismiss")
                        .px_2()
                        .py(px(1.))
                        .rounded_sm()
                        .cursor_pointer()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                        .child("×")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide.focus_banner = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn ide_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .h(px(34.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .bg(rgb(theme::BG_PANEL))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SOFT));
        if self.ide.tabs.is_empty() {
            bar = bar.child(
                div()
                    .px_2()
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("No open files"),
            );
        }
        for (idx, tab) in self.ide.tabs.iter().enumerate() {
            let active = self.ide.active_tab == Some(idx);
            let name = tab.path.rsplit('/').next().unwrap_or(&tab.path).to_string();
            let dirty = tab.doc.dirty;
            let mut main = div()
                .id(format!("ide-tab-{idx}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(3.))
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(11.))
                .child(
                    div()
                        .text_color(rgb(if active {
                            theme::PURPLE
                        } else {
                            theme::TEXT_DIM
                        }))
                        .child("▤"),
                )
                .child(
                    div()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active {
                            theme::TEXT
                        } else {
                            theme::TEXT_MUTED
                        }))
                        .child(truncate(&name, 22)),
                );
            if dirty {
                main = main.child(div().text_size(px(9.)).text_color(rgb(theme::AMBER)).child("●"));
            }
            main = main.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.ide.active_tab = Some(idx);
                this.ide.focus = IdeFocus::Editor;
                this.ide.completions.visible = false;
                this.ide_sync_model_document();
                cx.notify();
            }));
            let close = div()
                .id(format!("ide-tab-close-{idx}"))
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_DIM))
                .hover(|style| style.bg(rgb(theme::RED_SOFT)).text_color(rgb(theme::RED)))
                .child("×")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_close_tab(idx, cx);
                }));
            bar = bar.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded_md()
                    .when(active, |el| {
                        el.bg(rgb(theme::BG_DEEP))
                            .border_1()
                            .border_color(rgb(theme::BORDER_STRONG))
                    })
                    .child(main)
                    .child(close),
            );
        }
        bar
    }

    fn ide_context_bar(&self, cx: &mut Context<Self>) -> Div {
        let btn = |id: &str, label: &str| {
            div()
                .id(id.to_string())
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(theme::BG_CARD))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_SOFT))
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(label.to_string())
        };
        let active = self.ide.active_tab.and_then(|i| self.ide.tabs.get(i));
        let mut left = div().flex().flex_row().items_center().gap_2().min_w_0();
        if let Some(tab) = active {
            let errors = tab
                .diagnostics
                .iter()
                .filter(|d| d.severity == DiagnosticSeverity::Error)
                .count();
            let warnings = tab
                .diagnostics
                .iter()
                .filter(|d| d.severity == DiagnosticSeverity::Warning)
                .count();
            left = left
                .child(
                    div()
                        .font_family(mono_font())
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(&tab.path, 44)),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::PURPLE_SOFT))
                        .border_1()
                        .border_color(rgb(theme::PURPLE_BORDER))
                        .text_color(rgb(0xc9bdff))
                        .child(tab.language_id.clone()),
                )
                .child(
                    div()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!(
                            "Ln {}, Col {}",
                            tab.cursor_row + 1,
                            tab.cursor_col + 1
                        )),
                );
            for fw in tab.framework_ids.iter().take(3) {
                left = left.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(rgb(theme::BG_CARD))
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .text_color(rgb(theme::CYAN))
                        .child(fw.clone()),
                );
            }
            if let Some(((sr, sc), (er, ec))) = tab.selection() {
                left = left.child(
                    div()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!("Sel {}:{}–{}:{}", sr + 1, sc, er + 1, ec)),
                );
            }
            left = left
                .child(
                    div()
                        .text_color(rgb(if errors > 0 {
                            theme::RED
                        } else {
                            theme::TEXT_DIM
                        }))
                        .child(format!("✖ {errors}")),
                )
                .child(
                    div()
                        .text_color(rgb(if warnings > 0 {
                            theme::AMBER
                        } else {
                            theme::TEXT_DIM
                        }))
                        .child(format!("▲ {warnings}")),
                );
            if tab.doc.dirty {
                left = left.child(div().text_color(rgb(theme::AMBER)).child("unsaved"));
            }
            if let Some((b_path, b_line, b_text)) = &self.ide.blame_info {
                if b_path == &tab.path && *b_line == (tab.cursor_row + 1) as u32 {
                    left = left.child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(theme::BG_CARD))
                            .border_1()
                            .border_color(rgb(theme::BORDER))
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(b_text, 48)),
                    );
                }
            }
        } else {
            left = left.child(
                div()
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("No active editor"),
            );
        }
        let prompt_copy = self.model.ide_handoff.starter_prompt();
        let right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(btn("ide-ctx-blame", "Blame").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.ide_blame_active_line(cx);
                },
            )))
            .child(btn("ide-ctx-pin", "Pin").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.ide_pin_selection(cx);
                },
            )))
            .child(btn("ide-ctx-copy", "Copy Ctx").on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(prompt_copy.clone()));
                    this.ide.status_flash = Some("Copied agent prompt".to_string());
                    cx.notify();
                },
            )))
            .child(btn("ide-ctx-save", "Save").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.ide_save_active(cx);
                },
            )))
            .child(
                btn("ide-ctx-agent", "Agent →")
                    .bg(rgb(theme::GREEN_SOFT))
                    .border_color(rgb(theme::GREEN_BORDER))
                    .text_color(rgb(theme::GREEN))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.switch_surface_with_handoff(Surface::AgentCommandCenter, cx);
                    })),
            );
        div()
            .h(px(30.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .bg(rgb(theme::BG_SLATE))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SOFT))
            .text_size(px(10.))
            .child(left)
            .child(right)
    }

    fn ide_editor_empty(&self, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(rgb(theme::BG_CODE))
            .p_6()
            .child(div().text_size(px(24.)).text_color(rgb(theme::PURPLE)).child("▤"))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT))
                    .child("Open a file to start editing"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Pick a file from the Explorer, a search result, a problem, or a changed file below."),
            );
        let changed: Vec<String> = self
            .model
            .review_files
            .iter()
            .take(8)
            .map(|file| file.path.clone())
            .collect();
        if !changed.is_empty() {
            let mut list = div()
                .flex()
                .flex_col()
                .gap_1()
                .w(px(440.))
                .p_2()
                .rounded_md()
                .bg(rgb(theme::BG_PANEL))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("CHANGED IN THIS SESSION"),
                );
            for file in &self.model.review_files {
                if list_has_path(&changed, &file.path) == false {
                    continue;
                }
                let path = file.path.clone();
                let additions = file.additions;
                let deletions = file.deletions;
                list = list.child(
                    div()
                        .id(format!("ide-empty-open-{}", path))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .py(px(4.))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .text_color(rgb(theme::TEXT_SOFT))
                                .child(truncate(&path, 46)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .text_size(px(10.))
                                .child(
                                    div()
                                        .text_color(rgb(theme::GREEN))
                                        .child(format!("+{additions}")),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(theme::RED))
                                        .child(format!("-{deletions}")),
                                ),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let _ = this.ide_open_file(&path, None, true, cx);
                        })),
                );
            }
            col = col.child(list);
        }
        col
    }

    fn ide_editor(&self, cx: &mut Context<Self>) -> Div {
        let Some(idx) = self.ide.active_tab else {
            return div();
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return div();
        };
        let total_rows = tab.doc.line_count();
        let rows = total_rows.max(1);
        let render_rows = rows.min(MAX_RENDER_LINES);
        let cursor_row = tab.cursor_row;
        let cursor_col = tab.cursor_col;
        let show_cursor = self.ide.focus == IdeFocus::Editor;
        let selection = tab.selection();
        let mut scroll = div()
            .id("ide-editor-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.ide.editor_scroll)
            .bg(rgb(theme::BG_CODE))
            .font_family(mono_font())
            .text_size(px(12.))
            .line_height(px(LINE_H))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.ide.focus != IdeFocus::Editor {
                    this.ide.focus = IdeFocus::Editor;
                    cx.notify();
                }
            }));
        for row in 0..render_rows {
            let line_text = if total_rows == 0 {
                ""
            } else {
                tab.doc.line(row)
            };
            let spans: &[Span] = tab.highlight.get(row).map(Vec::as_slice).unwrap_or(&[]);
            let sel_range = selection.and_then(|((sr, sc), (er, ec))| {
                if row < sr || row > er {
                    return None;
                }
                let line_len = line_text.chars().count();
                let start = if row == sr { sc.min(line_len) } else { 0 };
                let end = if row == er { ec.min(line_len) } else { line_len };
                if end > start {
                    Some((start, end))
                } else {
                    None
                }
            });
            let cursor_here = if show_cursor && row == cursor_row {
                Some(cursor_col)
            } else {
                None
            };
            let segments = build_editor_segments(line_text, spans, sel_range, cursor_here);
            let severity = tab.worst_severity_on(row);
            let marker = severity.map(|s| s.glyph()).unwrap_or("");
            let marker_color = severity.map(severity_color).unwrap_or(theme::TEXT_DIM);
            let active_line = row == cursor_row && self.ide.focus == IdeFocus::Editor;
            let bp_here = self
                .ide
                .breakpoints
                .get(&tab.path)
                .is_some_and(|set| set.contains(&((row + 1) as u32)));
            let bp_path = tab.path.clone();
            let bp_line = (row + 1) as u32;
            let gutter_bar = tab.diff_gutter.get(&row).map(|kind| match kind {
                crate::shell::ide::DiffGutterKind::Added => theme::GREEN,
                crate::shell::ide::DiffGutterKind::Modified => theme::AMBER,
                crate::shell::ide::DiffGutterKind::Deleted => theme::RED,
            });
            let gutter = div()
                .id(format!("ide-gutter-{row}"))
                .w(px(58.))
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap_1()
                .pr(px(2.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_toggle_breakpoint(&bp_path, bp_line, cx);
                }))
                .child(
                    div()
                        .w(px(10.))
                        .text_size(px(10.))
                        .text_color(rgb(if bp_here { theme::RED } else { marker_color }))
                        .child(if bp_here { "●" } else { marker }),
                )
                .child(
                    div()
                        .w(px(34.))
                        .text_right()
                        .text_size(px(11.))
                        .text_color(rgb(if active_line {
                            theme::TEXT_MUTED
                        } else {
                            0x46535f
                        }))
                        .child((row + 1).to_string()),
                )
                .child(
                    div()
                        .w(px(3.))
                        .h(px(16.))
                        .flex_none()
                        .rounded_full()
                        .when_some(gutter_bar, |el, color| el.bg(rgb(color))),
                );
            let mut code = div()
                .flex()
                .flex_row()
                .items_start()
                .flex_1()
                .min_w_0()
                .whitespace_nowrap()
                .pl_2();
            if segments.is_empty() {
                code = code.child(" ");
            } else {
                for (text, kind, selected, is_cursor) in segments {
                    let fg = if is_cursor {
                        0x0b0f12
                    } else {
                        highlight_color(kind)
                    };
                    let mut span_el = div()
                        .whitespace_nowrap()
                        .text_color(rgb(fg))
                        .child(text);
                    if is_cursor {
                        span_el = span_el.bg(rgb(theme::PURPLE));
                    } else if selected {
                        span_el = span_el.bg(rgb(0x2d3561));
                    }
                    code = code.child(span_el);
                }
            }
            let swatches = extract_hex_colors(line_text);
            let row_el = div()
                .id(format!("ide-line-{row}"))
                .flex()
                .flex_row()
                .items_start()
                .h(px(LINE_H))
                .flex_none()
                .w_full()
                .when(active_line, |el| el.bg(rgb(0x121821)))
                .child(gutter)
                .child(code)
                .when(!swatches.is_empty(), |el| {
                    let mut sw = div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .pr_2()
                        .h(px(LINE_H));
                    for color in swatches.into_iter().take(4) {
                        sw = sw.child(
                            div()
                                .w(px(9.))
                                .h(px(9.))
                                .rounded(px(2.))
                                .bg(rgb(color))
                                .border_1()
                                .border_color(rgb(0x475569)),
                        );
                    }
                    el.child(sw)
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(active) = this.ide.active_tab {
                        this.ide.focus = IdeFocus::Editor;
                        this.ide.completions.visible = false;
                        let prev_col = this
                            .ide
                            .tabs
                            .get(active)
                            .map(|t| t.cursor_col)
                            .unwrap_or(0);
                        if let Some(tab) = this.ide.tabs.get_mut(active) {
                            tab.cursor_row = row;
                            let len = tab.doc.line(row).chars().count();
                            tab.cursor_col = prev_col.min(len);
                            tab.anchor = None;
                        }
                        this.ide.editor_scroll.scroll_to_item(row);
                        cx.notify();
                    }
                }));
            scroll = scroll.child(row_el);
        }
        if total_rows > MAX_RENDER_LINES {
            scroll = scroll.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(11.))
                    .text_color(rgb(theme::AMBER))
                    .child(format!(
                        "Rendering the first {MAX_RENDER_LINES} of {total_rows} lines for performance. Use search or split the file to edit the remainder."
                    )),
            );
        }
        let lower_path = tab.path.to_ascii_lowercase();
        let is_markdown = lower_path.ends_with(".md")
            || lower_path.ends_with(".markdown")
            || lower_path.ends_with(".mdx");
        let is_csv = lower_path.ends_with(".csv");
        let is_tsv = lower_path.ends_with(".tsv");
        let has_preview = is_markdown || is_csv || is_tsv;
        let preview_on = has_preview && self.ide.preview_mode;
        let preview_label = if is_markdown {
            if preview_on { "Source" } else { "Preview" }
        } else if preview_on {
            "Source"
        } else {
            "Table"
        };
        let body_el: gpui::AnyElement = if preview_on && is_markdown {
            render_markdown_preview(&tab.doc.text()).into_any_element()
        } else if preview_on && (is_csv || is_tsv) {
            render_delimited_table(&tab.doc.text(), if is_tsv { '\t' } else { ',' })
                .into_any_element()
        } else {
            let minimap_buckets = 64usize.min(total_rows.max(1));
            let bps = self.ide.breakpoints.get(&tab.path);
            let mut minimap = div()
                .w(px(28.))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .justify_between()
                .py_1()
                .px(px(2.))
                .bg(rgb(theme::BG_DEEP))
                .border_l_1()
                .border_color(rgb(theme::BORDER));
            for bucket in 0..minimap_buckets {
                let start_row = (bucket * total_rows.max(1)) / minimap_buckets;
                let end_row = (((bucket + 1) * total_rows.max(1)) / minimap_buckets)
                    .max(start_row + 1)
                    .min(total_rows.max(1));
                let mut has_err = false;
                let mut has_warn = false;
                let mut has_bp = false;
                let mut has_add = false;
                let mut has_mod = false;
                let mut has_cursor = false;
                let mut max_len = 0usize;
                for r in start_row..end_row {
                    if r == cursor_row {
                        has_cursor = true;
                    }
                    if total_rows > 0 {
                        let len = tab.doc.line(r).trim().len();
                        if len > max_len {
                            max_len = len;
                        }
                    }
                    if bps.is_some_and(|set| set.contains(&((r + 1) as u32))) {
                        has_bp = true;
                    }
                    if let Some(sev) = tab.worst_severity_on(r) {
                        match sev {
                            DiagnosticSeverity::Error => has_err = true,
                            DiagnosticSeverity::Warning => has_warn = true,
                            _ => {}
                        }
                    }
                    if let Some(kind) = tab.diff_gutter.get(&r) {
                        match kind {
                            crate::shell::ide::DiffGutterKind::Added => has_add = true,
                            crate::shell::ide::DiffGutterKind::Modified => has_mod = true,
                            crate::shell::ide::DiffGutterKind::Deleted => has_err = true,
                        }
                    }
                }
                let bar_color = if has_bp || has_err {
                    theme::RED
                } else if has_cursor {
                    theme::PURPLE
                } else if has_warn || has_mod {
                    theme::AMBER
                } else if has_add {
                    theme::GREEN
                } else if max_len > 0 {
                    0x2b3642
                } else {
                    theme::BG_DEEP
                };
                let bar_w = if has_cursor || has_bp || has_err {
                    22.0
                } else {
                    ((max_len as f32 / 80.0).clamp(0.15, 1.0) * 20.0).round()
                };
                minimap = minimap.child(
                    div()
                        .id(format!("ide-minimap-{bucket}"))
                        .w_full()
                        .flex_1()
                        .min_h(px(2.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .cursor_pointer()
                        .when(has_cursor, |el| el.bg(rgb(theme::PURPLE_SOFT)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(active) = this.ide.active_tab {
                                this.ide.focus = IdeFocus::Editor;
                                if let Some(tab) = this.ide.tabs.get_mut(active) {
                                    let clamped = start_row.min(tab.doc.line_count().saturating_sub(1));
                                    tab.cursor_row = clamped;
                                    tab.cursor_col = 0;
                                    tab.anchor = None;
                                }
                                this.ide.editor_scroll.scroll_to_item(start_row);
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .h(px(2.))
                                .w(px(bar_w))
                                .rounded_full()
                                .bg(rgb(bar_color)),
                        ),
                );
            }
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .child(scroll)
                .child(minimap)
                .into_any_element()
        };

        let sticky_scope = if preview_on {
            None
        } else {
            let top_visible = self.ide.editor_scroll.top_item();
            find_enclosing_declaration(&tab.doc, cursor_row)
                .filter(|(decl_row, _)| *decl_row < top_visible)
        };
        let active_path_for_sticky = tab.path.clone();
        let mut container = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::BG_CODE))
            .when(has_preview, |el| {
                el.child(
                    div()
                        .h(px(26.))
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .bg(rgb(0x10161e))
                        .border_b_1()
                        .border_color(rgb(theme::BORDER_SOFT))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::TEXT_DIM))
                                .child(if is_markdown {
                                    "Markdown live preview"
                                } else if is_tsv {
                                    "TSV table explorer"
                                } else {
                                    "CSV table explorer"
                                }),
                        )
                        .child(
                            div()
                                .id("ide-preview-toggle")
                                .px_2()
                                .py(px(2.))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(if preview_on {
                                    theme::PURPLE_SOFT
                                } else {
                                    theme::BG_CARD
                                }))
                                .border_1()
                                .border_color(rgb(if preview_on {
                                    theme::PURPLE_BORDER
                                } else {
                                    theme::BORDER
                                }))
                                .text_size(px(10.))
                                .text_color(rgb(if preview_on {
                                    theme::PURPLE
                                } else {
                                    theme::TEXT_SOFT
                                }))
                                .child(preview_label)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.ide.preview_mode = !this.ide.preview_mode;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when_some(sticky_scope, |el, (decl_row, decl_text)| {
                let p = active_path_for_sticky.clone();
                el.child(
                    div()
                        .id("ide-sticky-header")
                        .h(px(22.))
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .cursor_pointer()
                        .bg(rgb(0x10161e))
                        .border_b_1()
                        .border_color(rgb(theme::BORDER_SOFT))
                        .hover(|s| s.bg(rgb(theme::BG_CARD)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide_open_at(&p, decl_row + 1, 0, cx);
                        }))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::PURPLE))
                                .child(format!("L{}", decl_row + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(truncate(&decl_text, 96)),
                        ),
                )
            })
            .child(body_el);
        let comp = &self.ide.completions;
        if comp.visible && !comp.items.is_empty() && self.ide.focus == IdeFocus::Editor {
            let top_visible = self.ide.editor_scroll.top_item();
            let popup_top =
                ((comp.row.saturating_sub(top_visible)) as f32 * LINE_H + 24.0).clamp(0.0, 520.0);
            let popup_left = (60.0 + comp.col as f32 * 7.4).clamp(60.0, 560.0);
            let mut popup = div()
                .absolute()
                .left(px(popup_left))
                .top(px(popup_top))
                .w(px(370.))
                .flex()
                .flex_col()
                .bg(rgb(theme::BG_CARD))
                .border_1()
                .border_color(rgb(theme::PURPLE_BORDER))
                .rounded_md()
                .overflow_hidden();
            for (ci, item) in comp.items.iter().take(12).enumerate() {
                let selected = ci == comp.selected;
                let label = truncate(&item.label, 28);
                let detail = truncate(&item.detail, 30);
                let kind_glyph = Self::completion_kind_glyph(item.kind);
                popup = popup.child(
                    div()
                        .id(format!("ide-comp-{ci}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(3.))
                        .cursor_pointer()
                        .when(selected, |el| el.bg(rgb(theme::PURPLE_SOFT)))
                        .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                        .text_size(px(11.))
                        .child(
                            div()
                                .text_size(px(9.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(theme::PURPLE))
                                .child(kind_glyph),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_color(rgb(if selected {
                                    theme::TEXT
                                } else {
                                    theme::TEXT_SOFT
                                }))
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.))
                                .text_color(rgb(theme::TEXT_DIM))
                                .child(detail),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide.completions.selected = ci;
                            this.ide_accept_completion(cx);
                        })),
                );
            }
            if let Some(sel) = comp.items.get(comp.selected) {
                let footer = sel
                    .documentation
                    .clone()
                    .unwrap_or_else(|| sel.insert_text.clone());
                popup = popup.child(
                    div()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(rgb(theme::BORDER))
                        .bg(rgb(theme::BG_PANEL))
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(truncate(&footer.replace('\n', " "), 84)),
                );
            }
            container = container.child(popup);
        }
        let actions = &self.ide.code_actions;
        if self.ide.code_actions_visible && !actions.is_empty() && self.ide.focus == IdeFocus::Editor {
            let mut popup = div()
                .absolute()
                .left(px(120.))
                .top(px(96.))
                .w(px(430.))
                .max_h(px(340.))
                .flex()
                .flex_col()
                .bg(rgb(theme::BG_CARD))
                .border_1()
                .border_color(rgb(theme::PURPLE_BORDER))
                .rounded_md()
                .overflow_hidden();
            popup = popup.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!("CODE ACTIONS ({})", actions.len())),
            );
            for (ci, action) in actions.iter().take(14).enumerate() {
                let selected = ci == self.ide.code_action_selected;
                let preferred = if action.is_preferred { "★ " } else { "" };
                let label = format!("{preferred}{}", truncate(&action.title, 46));
                let kind = action.kind.clone().unwrap_or_default();
                let mut row = div()
                    .id(format!("ide-code-action-{ci}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(4.))
                    .cursor_pointer()
                    .when(selected, |el| el.bg(rgb(theme::PURPLE_SOFT)))
                    .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.ide_accept_code_action_at(ci, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_family(mono_font())
                            .text_color(rgb(if selected {
                                theme::TEXT
                            } else {
                                theme::TEXT_SOFT
                            }))
                            .child(label),
                    );
                if !kind.is_empty() {
                    row = row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(9.))
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&kind, 28)),
                    );
                }
                popup = popup.child(row);
            }
            popup = popup.child(
                div()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(theme::BORDER))
                    .bg(rgb(theme::BG_PANEL))
                    .text_size(px(9.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("↑↓ select · Enter apply · Esc dismiss"),
            );
            container = container.child(popup);
        }
        if let Some(diag) = tab
            .diagnostics
            .iter()
            .filter(|d| d.line == tab.cursor_row + 1)
            .min_by_key(|d| d.col)
        {
            let color = severity_color(diag.severity);
            let msg = format!(
                "{} {} [{}]",
                diag.severity.label(),
                diag.message,
                diag.source
            );
            let path = diag.path.clone();
            let line_no = diag.line;
            let mut footer = div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(4.))
                .bg(rgb(0x12161c))
                .border_t_1()
                .border_color(rgb(theme::BORDER))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(color))
                                .child(diag.severity.glyph()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(theme::TEXT_SOFT))
                                .child(truncate(&msg, 110)),
                        ),
                );
            if let Some(fix) = diag.fix.as_ref() {
                let title = truncate(&fix.title, 34);
                footer = footer.child(
                    div()
                        .id("ide-editor-fix")
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(theme::PURPLE_SOFT))
                        .border_1()
                        .border_color(rgb(theme::PURPLE_BORDER))
                        .text_size(px(10.))
                        .text_color(rgb(0xc9bdff))
                        .hover(|style| style.bg(rgb(0x30285e)))
                        .child(format!("Apply fix: {title}"))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.ide_apply_fix(&path, line_no, cx);
                        })),
                );
            }
            container = container.child(footer);
        }
        container
    }

    fn ide_terminal_panel(&self, cx: &mut Context<Self>) -> Div {
        let focused = self.ide.focus == IdeFocus::Terminal;
        let active_idx = self.ide.active_terminal;
        let active = active_idx.and_then(|i| self.ide.terminals.get(i));
        let tbtn = |id: &str, label: &str| {
            div()
                .id(id.to_string())
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(theme::BG_CARD))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_SOFT))
                .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)))
                .child(label.to_string())
        };
        let mut tabs_row = div().flex().flex_row().items_center().gap_1().min_w_0();
        for (i, term) in self.ide.terminals.iter().enumerate() {
            let is_active = active_idx == Some(i);
            let title = truncate(&term.title, 20);
            let suffix = if term.exit_code.is_some() { " · exited" } else { "" };
            let label = format!("{title}{suffix}");
            let main = div()
                .id(format!("ide-term-tab-{i}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(10.))
                .when(is_active, |el| {
                    el.bg(rgb(theme::BG_DEEP))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                })
                .text_color(rgb(if is_active {
                    theme::TEXT_SOFT
                } else {
                    theme::TEXT_MUTED
                }))
                .child(if is_active { "▸" } else { "·" })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide.active_terminal = Some(i);
                    this.ide.show_terminal = true;
                    this.ide.focus = IdeFocus::Terminal;
                    this.ide.terminal_scroll.scroll_to_bottom();
                    cx.notify();
                }));
            let close = div()
                .id(format!("ide-term-close-{i}"))
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_DIM))
                .hover(|style| style.bg(rgb(theme::RED_SOFT)).text_color(rgb(theme::RED)))
                .child("×")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.ide_close_terminal_tab(i, cx);
                }));
            tabs_row = tabs_row.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded_md()
                    .child(main)
                    .child(close),
            );
        }
        let header = div()
            .h(px(30.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .bg(rgb(theme::BG_PANEL))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if focused {
                                theme::PURPLE
                            } else {
                                theme::TEXT_MUTED
                            }))
                            .child("TERMINAL"),
                    )
                    .child(tabs_row),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(tbtn("ide-term-shrink", "−").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.layout.terminal_height -= 32.0;
                            this.layout.clamp();
                            this.layout.save(&this.model.project_root);
                            cx.notify();
                        },
                    )))
                    .child(tbtn("ide-term-grow", "+").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.layout.terminal_height += 32.0;
                            this.layout.clamp();
                            this.layout.save(&this.model.project_root);
                            cx.notify();
                        },
                    )))
                    .child(tbtn("ide-term-new", "+ New").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.ide_new_terminal(cx);
                        },
                    )))
                    .child(tbtn("ide-term-kill", "Kill").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.ide_kill_terminal(cx);
                        },
                    )))
                    .child(tbtn("ide-term-clear", "Clear").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.ide_clear_terminal(cx);
                        },
                    )))
                    .child(tbtn("ide-term-copy", "Copy").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.ide_copy_terminal(cx);
                        },
                    )))
                    .child(tbtn("ide-term-hide", "Hide").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.ide.show_terminal = false;
                            this.ide.focus = IdeFocus::Editor;
                            cx.notify();
                        },
                    ))),
            );
        let body = match active {
            None => div()
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .bg(rgb(theme::BG_CODE))
                .child(
                    div()
                        .id("ide-term-spawn")
                        .px_3()
                        .py(px(4.))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(rgb(theme::PURPLE_SOFT))
                        .border_1()
                        .border_color(rgb(theme::PURPLE_BORDER))
                        .text_xs()
                        .text_color(rgb(0xc9bdff))
                        .hover(|style| style.bg(rgb(0x30285e)))
                        .child("Start a terminal")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ide_spawn_terminal(cx);
                        })),
                ),
            Some(term) => {
                let all = term.screen.all_lines();
                let (crow, ccol) = term.screen.cursor();
                let cursor_line = term.screen.scrollback().len() + crow;
                let show_cursor =
                    focused && term.screen.cursor_visible && term.exit_code.is_none();
                let keep = if show_cursor && cursor_line < all.len() {
                    cursor_line + 1
                } else {
                    0
                };
                let mut end = all.len();
                while end > keep && all[end - 1].is_empty() {
                    end -= 1;
                }
                let end = end.max(keep.min(all.len()));
                let start = end.saturating_sub(TERM_MAX_LINES);
                let mut lines_col = div().flex().flex_col();
                if start == end {
                    lines_col = lines_col.child(
                        div()
                            .flex()
                            .flex_row()
                            .h(px(16.))
                            .child(" "),
                    );
                }
                for li in start..end {
                    let cursor_col = if show_cursor && li == cursor_line {
                        Some(ccol)
                    } else {
                        None
                    };
                    lines_col = lines_col.child(terminal_line_row(&all[li], cursor_col));
                }
                div().child(
                    div()
                        .id("ide-terminal-scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.ide.terminal_scroll)
                        .bg(rgb(theme::BG_CODE))
                        .px_2()
                        .py_1()
                        .font_family(mono_font())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.ide.focus != IdeFocus::Terminal {
                                this.ide.focus = IdeFocus::Terminal;
                                cx.notify();
                            }
                        }))
                        .child(lines_col),
                )
            }
        };
        div()
            .h(px(self.layout.terminal_height.clamp(120.0, 520.0)))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::BG_CODE))
            .border_t_1()
            .border_color(rgb(if focused {
                theme::PURPLE_BORDER
            } else {
                theme::BORDER_STRONG
            }))
            .child(header)
            .child(body)
    }
}

// ---------------------------------------------------------------------------
// Pure rendering helpers
// ---------------------------------------------------------------------------

/// Split one editor line into styled segments, honouring selection and the
/// block cursor (cursor at EOL yields a trailing space block).
fn build_editor_segments(
    line: &str,
    spans: &[Span],
    selection: Option<(usize, usize)>,
    cursor: Option<usize>,
) -> Vec<(String, HighlightKind, bool, bool)> {
    let mut out: Vec<(String, HighlightKind, bool, bool)> = Vec::new();
    let mut pos = 0usize;
    let push_char = |out: &mut Vec<(String, HighlightKind, bool, bool)>,
                     ch: char,
                     kind: HighlightKind,
                     pos: usize| {
        let selected = selection
            .map(|(start, end)| pos >= start && pos < end)
            .unwrap_or(false);
        let is_cursor = cursor == Some(pos);
        if let Some(last) = out.last_mut() {
            if last.1 == kind && last.2 == selected && last.3 == is_cursor {
                last.0.push(ch);
                return;
            }
        }
        let mut text = String::new();
        text.push(ch);
        out.push((text, kind, selected, is_cursor));
    };
    for span in spans {
        for ch in span.text.chars() {
            push_char(&mut out, ch, span.kind, pos);
            pos += 1;
        }
    }
    if spans.is_empty() {
        for ch in line.chars() {
            push_char(&mut out, ch, HighlightKind::Plain, pos);
            pos += 1;
        }
    }
    if let Some(cursor_pos) = cursor {
        if cursor_pos >= pos {
            out.push((" ".to_string(), HighlightKind::Plain, false, true));
        }
    }
    out
}

fn terminal_span_div(span: &AnsiSpan, text: &str, cursor: bool) -> Div {
    let (mut r, mut g, mut b) = span.fg.resolve_rgb(&ANSI_PALETTE);
    if span.dim {
        r = (r as f32 * 0.62) as u8;
        g = (g as f32 * 0.62) as u8;
        b = (b as f32 * 0.62) as u8;
    }
    let mut fg = color_from_rgb((r, g, b));
    let mut bg: Option<u32> = if span.bg == AnsiColor::Default {
        None
    } else {
        Some(color_from_rgb(span.bg.resolve_rgb(&ANSI_PALETTE)))
    };
    if span.inverse {
        let old_fg = fg;
        fg = bg.unwrap_or(theme::BG_CODE);
        bg = Some(old_fg);
    }
    if cursor {
        fg = 0x0b0f12;
        bg = Some(theme::PURPLE);
    }
    let mut el = div()
        .whitespace_nowrap()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(rgb(fg))
        .child(text.to_string());
    if let Some(color) = bg {
        el = el.bg(rgb(color));
    }
    if span.bold {
        el = el.font_weight(FontWeight::BOLD);
    }
    if span.italic {
        el = el.italic();
    }
    if span.underline {
        el = el.underline();
    }
    el
}

fn terminal_line_row(line: &AnsiLine, cursor: Option<usize>) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(16.))
        .flex_none()
        .whitespace_nowrap()
        .font_family(mono_font())
        .text_size(px(12.))
        .line_height(px(16.));
    if line.spans.is_empty() {
        if let Some(0) = cursor {
            return row.child(div().w(px(7.)).h(px(15.)).bg(rgb(theme::PURPLE)));
        }
        return row.child(" ");
    }
    let Some(cursor_col) = cursor else {
        for span in &line.spans {
            row = row.child(terminal_span_div(span, &span.text, false));
        }
        return row;
    };
    let mut pos = 0usize;
    for span in &line.spans {
        let chars: Vec<char> = span.text.chars().collect();
        if cursor_col >= pos && cursor_col < pos + chars.len() {
            let local = cursor_col - pos;
            let before: String = chars[..local].iter().collect();
            if !before.is_empty() {
                row = row.child(terminal_span_div(span, &before, false));
            }
            let cur: String = chars[local..local + 1].iter().collect();
            row = row.child(terminal_span_div(span, &cur, true));
            let after: String = chars[local + 1..].iter().collect();
            if !after.is_empty() {
                row = row.child(terminal_span_div(span, &after, false));
            }
        } else {
            row = row.child(terminal_span_div(span, &span.text, false));
        }
        pos += chars.len();
    }
    if cursor_col >= pos {
        row = row.child(div().w(px(7.)).h(px(15.)).bg(rgb(theme::PURPLE)));
    }
    row
}

fn list_has_path(list: &[String], path: &str) -> bool {
    list.iter().any(|item| item == path)
}

fn is_declaration_line(line: &str) -> bool {
    let t = line.trim_start();
    const PREFIXES: &[&str] = &[
        "pub fn ",
        "pub async fn ",
        "async fn ",
        "fn ",
        "pub struct ",
        "struct ",
        "pub enum ",
        "enum ",
        "pub trait ",
        "trait ",
        "impl ",
        "impl<",
        "pub mod ",
        "mod ",
        "class ",
        "export class ",
        "export function ",
        "export async function ",
        "function ",
        "def ",
        "defmodule ",
        "defp ",
        "program ",
        "procedure ",
        "subroutine ",
        "module ",
        "model ",
        "interface ",
        "package ",
        "contract ",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p))
}

fn find_enclosing_declaration(doc: &anuket_editor::Document, cursor_row: usize) -> Option<(usize, String)> {
    let count = doc.line_count();
    if count == 0 {
        return None;
    }
    let start = cursor_row.min(count.saturating_sub(1));
    for row in (0..=start).rev() {
        let line = doc.line(row);
        if is_declaration_line(line) {
            return Some((row, line.trim().to_string()));
        }
    }
    None
}

fn extract_symbol_outline(doc: &anuket_editor::Document, max_items: usize) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let count = doc.line_count();
    for row in 0..count {
        if out.len() >= max_items {
            break;
        }
        let line = doc.line(row);
        if is_declaration_line(line) {
            out.push((row, line.trim().to_string()));
        }
    }
    out
}

const MARKDOWN_PREVIEW_LINE_LIMIT: usize = 2000;
const TABLE_ROW_LIMIT: usize = 200;
const TABLE_COL_LIMIT: usize = 20;

/// Split an ordered-list prefix (`"12. "` / `"3) "`) from its content.
fn split_ordered_list_item(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i > 6 || i + 1 >= bytes.len() {
        return None;
    }
    let sep = bytes[i];
    if sep != b'.' && sep != b')' {
        return None;
    }
    let rest = line[i + 1..].strip_prefix(' ')?;
    Some((&line[..=i], rest))
}

/// Strip a leading heading marker (`#`..`######` followed by a space) and
/// return `(level, text)`.
fn split_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes, rest.trim()))
}

/// True when `line` is a Markdown thematic break (`---`, `***`, `___`).
fn is_horizontal_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let Some(first) = compact.chars().next() else {
        return false;
    };
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn markdown_code_card(lang: &str, lines: &[String]) -> Div {
    let mut card = div()
        .flex()
        .flex_col()
        .p_2()
        .rounded_sm()
        .bg(rgb(0x0c1117))
        .border_1()
        .border_color(rgb(theme::BORDER));
    if !lang.is_empty() {
        card = card.child(
            div()
                .text_size(px(9.))
                .font_family(mono_font())
                .text_color(rgb(theme::BLUE))
                .child(lang.to_string()),
        );
    }
    for cl in lines {
        let text = if cl.is_empty() { " ".to_string() } else { cl.clone() };
        card = card.child(
            div()
                .font_family(mono_font())
                .text_xs()
                .whitespace_nowrap()
                .text_color(rgb(crate::shell::widgets::code_color_for_line(cl)))
                .child(text),
        );
    }
    card
}

/// Live Markdown document preview for `.md` / `.markdown` / `.mdx` buffers.
fn render_markdown_preview(text: &str) -> gpui::Stateful<Div> {
    let mut body = div()
        .id("ide-md-preview-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .bg(rgb(theme::BG_CODE))
        .p_4()
        .gap_2();
    if text.trim().is_empty() {
        return body.child(
            div()
                .text_xs()
                .text_color(rgb(theme::TEXT_MUTED))
                .child("Nothing to preview yet. Switch to Source to start writing."),
        );
    }
    let total_lines = text.lines().count();
    let mut shown = 0usize;
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_lines: Vec<String> = Vec::new();
    for raw in text.lines().take(MARKDOWN_PREVIEW_LINE_LIMIT) {
        shown += 1;
        if let Some(fence) = raw.trim_start().strip_prefix("```") {
            if in_code {
                body = body.child(markdown_code_card(&code_lang, &code_lines));
                code_lines.clear();
                code_lang.clear();
                in_code = false;
            } else {
                in_code = true;
                code_lang = fence.trim().to_string();
            }
            continue;
        }
        if in_code {
            code_lines.push(raw.to_string());
            continue;
        }
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if is_horizontal_rule(line) {
            body = body.child(
                div()
                    .w_full()
                    .h(px(1.))
                    .my_1()
                    .bg(rgb(theme::BORDER_SOFT)),
            );
            continue;
        }
        if let Some((level, heading)) = split_heading(line) {
            let heading_el = match level {
                1 => div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::TEXT))
                    .border_b_1()
                    .border_color(rgb(theme::BORDER_SOFT))
                    .pb_1(),
                2 => div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT))
                    .pt_1(),
                3 => div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_SOFT)),
                _ => div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_MUTED)),
            };
            body = body.child(heading_el.child(heading.to_string()));
            continue;
        }
        if let Some(quote) = line.strip_prefix('>') {
            let quote = quote.strip_prefix(' ').unwrap_or(quote);
            body = body.child(
                div()
                    .pl_3()
                    .border_l_2()
                    .border_color(rgb(theme::PURPLE))
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(quote.to_string()),
            );
            continue;
        }
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "));
        if let Some(item) = bullet {
            let task = item
                .strip_prefix("[ ] ")
                .map(|rest| ("☐", rest))
                .or_else(|| item.strip_prefix("[x] ").map(|rest| ("☑", rest)))
                .or_else(|| item.strip_prefix("[X] ").map(|rest| ("☑", rest)));
            let (glyph, content, color) = if let Some((glyph, rest)) = task {
                (glyph, rest, theme::GREEN)
            } else {
                ("•", item, theme::PURPLE)
            };
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_SOFT))
                    .child(div().flex_none().text_color(rgb(color)).child(glyph))
                    .child(div().flex_1().min_w_0().child(content.to_string())),
            );
            continue;
        }
        if let Some((marker, content)) = split_ordered_list_item(line) {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_SOFT))
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono_font())
                            .text_color(rgb(theme::CYAN))
                            .child(marker.to_string()),
                    )
                    .child(div().flex_1().min_w_0().child(content.to_string())),
            );
            continue;
        }
        body = body.child(
            div()
                .text_xs()
                .line_height(px(18.))
                .text_color(rgb(theme::TEXT_SOFT))
                .child(line.to_string()),
        );
    }
    if in_code {
        body = body.child(markdown_code_card(&code_lang, &code_lines));
    }
    if total_lines > shown {
        body = body.child(
            div()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(theme::AMBER_SOFT))
                .border_1()
                .border_color(rgb(theme::AMBER_BORDER))
                .text_size(px(10.))
                .text_color(rgb(theme::AMBER))
                .child(format!(
                    "Preview truncated to the first {shown} of {total_lines} lines. Switch to Source to view the rest."
                )),
        );
    }
    body
}

/// Live delimited table explorer for `.csv` and `.tsv` buffers. Parses the
/// buffer with an RFC-4180 reader so quoted fields, escaped quotes and embedded
/// newlines render as real cells instead of being split on every delimiter.
fn render_delimited_table(text: &str, delim: char) -> gpui::Stateful<Div> {
    let mut table = div()
        .id("ide-table-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .bg(rgb(theme::BG_CODE))
        .p_2();
    let rows = parse_delimited(text, delim);
    if rows.is_empty() {
        return table.child(
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme::TEXT_MUTED))
                .child(if delim == '\t' {
                    "Empty TSV buffer — no rows to display."
                } else {
                    "Empty CSV buffer — no rows to display."
                }),
        );
    }
    let total_rows = rows.len();
    let total_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let shown_cols = total_cols.min(TABLE_COL_LIMIT);
    for (row_idx, cells) in rows.iter().take(TABLE_ROW_LIMIT).enumerate() {
        let is_header = row_idx == 0;
        let mut row = div()
            .flex()
            .flex_row()
            .w_full()
            .border_b_1()
            .border_color(rgb(theme::BORDER_SOFT))
            .bg(rgb(if is_header {
                theme::BG_PANEL
            } else if row_idx % 2 == 0 {
                0x0f141c
            } else {
                theme::BG_CODE
            }))
            .child(
                div()
                    .w(px(34.))
                    .flex_none()
                    .px_1()
                    .py(px(4.))
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(if is_header {
                        "#".to_string()
                    } else {
                        row_idx.to_string()
                    }),
            );
        for col in 0..shown_cols {
            let cell = cells.get(col).map(String::as_str).unwrap_or("");
            let display = cell.replace(['\n', '\r'], " ");
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .px_2()
                    .py(px(4.))
                    .border_l_1()
                    .border_color(rgb(theme::BORDER_SOFT))
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .font_weight(if is_header {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if is_header {
                        theme::CYAN
                    } else {
                        theme::TEXT_SOFT
                    }))
                    .child(truncate(display.trim(), 48)),
            );
        }
        table = table.child(row);
    }
    if total_rows > TABLE_ROW_LIMIT {
        table = table.child(
            div()
                .w_full()
                .px_2()
                .py_1()
                .text_size(px(10.))
                .text_color(rgb(theme::AMBER))
                .child(format!(
                    "Showing the first {TABLE_ROW_LIMIT} of {total_rows} rows. Switch to Source to view the rest."
                )),
        );
    }
    if total_cols > shown_cols {
        table = table.child(
            div()
                .w_full()
                .px_2()
                .py_1()
                .text_size(px(10.))
                .text_color(rgb(theme::AMBER))
                .child(format!(
                    "Showing the first {shown_cols} of {total_cols} columns."
                )),
        );
    }
    table
}

/// Extract `#rrggbb`, `#rgb`, and `0xrrggbb` color literals from a source line.
fn extract_hex_colors(line: &str) -> Vec<u32> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() && out.len() < 4 {
        if bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let len = end - start;
            if len == 6 {
                if let Ok(v) = u32::from_str_radix(&line[start..end], 16) {
                    out.push(v);
                }
            } else if len == 3 {
                let s = &line[start..end];
                let expanded: String = s.chars().flat_map(|c| [c, c]).collect();
                if let Ok(v) = u32::from_str_radix(&expanded, 16) {
                    out.push(v);
                }
            }
            i = end;
            continue;
        }
        if bytes[i] == b'0' && i + 1 < bytes.len() && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X')
        {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end - start == 6 {
                if let Ok(v) = u32::from_str_radix(&line[start..end], 16) {
                    out.push(v);
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    out
}
