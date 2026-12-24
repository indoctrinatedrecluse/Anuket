//! Overlay rendering for the unified command palette.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*,
    px, rgb, rgba,
};

use crate::shell::Shell;
use crate::shell::widgets::{mono_font, truncate, ui_font, with_focus_ring};
use crate::theme;

fn footer_hint(key: &str, label: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .child(
            div()
                .px(px(4.))
                .py(px(1.))
                .rounded_sm()
                .bg(rgb(theme::bg_card()))
                .border_1()
                .border_color(rgb(theme::border()))
                .font_family(mono_font())
                .text_size(px(9.))
                .text_color(rgb(theme::text_muted()))
                .child(key.to_string()),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(rgb(theme::text_dim()))
                .child(label.to_string()),
        )
}

impl Shell {
    /// Full-window command palette overlay. Returns `None` while closed.
    pub(crate) fn render_palette(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.palette.open {
            return None;
        }
        let entries = &self.palette.entries;
        let filtered = &self.palette.filtered;
        let files_only = self.palette.files_only;
        let total = filtered.len();
        let query = self.palette.query.clone();
        let selected = self.palette.selected;
        let recent = &self.palette.recent;

        // ------------------------------------------------------------- header
        let placeholder = if files_only {
            "Type a file name to open…"
        } else {
            "Type a command, file, tab, branch, API request, extension…"
        };
        let input_text = if query.is_empty() {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(1.))
                .child(div().text_color(rgb(theme::purple())).child("▏"))
                .child(div().text_color(rgb(theme::text_dim())).child(placeholder))
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(1.))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_xs()
                        .text_color(rgb(theme::text()))
                        .whitespace_nowrap()
                        .child(truncate(&query, 78)),
                )
                .child(div().text_color(rgb(theme::purple())).child("▏"))
        };

        let count_chip = if total == 0 {
            "no matches".to_string()
        } else {
            format!("{} / {}", selected.min(total - 1) + 1, total)
        };
        // The palette always owns keyboard focus while open, so the query box
        // carries the shared focus ring.
        let input_box = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .px_2()
            .py(px(3.))
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .child(input_text);
        let input_box = with_focus_ring(input_box, true);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex_none()
                    .font_family(mono_font())
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::purple()))
                    .child(if files_only { "▤" } else { ">" }),
            )
            .child(input_box)
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py(px(1.))
                    .rounded_full()
                    .bg(rgb(theme::bg_card()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text_muted()))
                    .child(count_chip),
            );

        // --------------------------------------------------------------- list
        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.palette.scroll)
            .py_1();

        if filtered.is_empty() {
            let detail = if query.trim().is_empty() {
                if files_only {
                    "No workspace files are indexed yet.".to_string()
                } else {
                    "The palette catalog is empty for this workspace.".to_string()
                }
            } else {
                format!("Nothing matches \"{}\" — try another keyword", truncate(query.trim(), 40))
            };
            let empty_title = if files_only {
                "No matching workspace files"
            } else {
                "No matching commands, files or actions"
            };
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_8()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("⌕"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child(empty_title),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(detail),
                    ),
            );
        }

        for (position, entry_idx) in filtered.iter().enumerate() {
            let Some(entry) = entries.get(*entry_idx) else {
                continue;
            };
            let is_selected = position == selected;
            let is_recent = recent.iter().any(|id| id == &entry.id);
            let accent = entry.accent;
            let id_click = entry.id.clone();

            let mut row = div()
                .id(format!("palette-row-{position}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_2()
                .px_2()
                .py(px(5.))
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if is_selected {
                    theme::purple_soft()
                } else {
                    theme::bg_panel()
                }))
                .border_1()
                .border_color(rgb(if is_selected {
                    theme::purple_border()
                } else {
                    theme::bg_panel()
                }))
                .hover(move |style| {
                    style.bg(rgb(if is_selected {
                        theme::purple_soft()
                    } else {
                        theme::bg_card_hover()
                    }))
                })
                .child(
                    div()
                        .w(px(26.))
                        .h(px(26.))
                        .flex_none()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(theme::bg_card()))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            accent
                        } else {
                            theme::border()
                        }))
                        .text_size(px(11.))
                        .text_color(rgb(accent))
                        .child(entry.glyph),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(if is_selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(rgb(if is_selected {
                                            theme::text()
                                        } else {
                                            theme::text_soft()
                                        }))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(truncate(&entry.title, 66)),
                                )
                                .when(is_recent, |el| {
                                    el.child(
                                        div()
                                            .flex_none()
                                            .px(px(4.))
                                            .rounded_sm()
                                            .bg(rgb(theme::bg_card()))
                                            .text_size(px(8.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::text_muted()))
                                            .child("RECENT"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_muted()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&entry.subtitle, 98)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::bg_card()))
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .text_size(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent))
                        .child(entry.category),
                );

            if let Some(key) = entry.keybinding {
                row = row.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded_sm()
                        .bg(rgb(theme::bg_input()))
                        .border_1()
                        .border_color(rgb(theme::border_strong()))
                        .font_family(mono_font())
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_muted()))
                        .child(key),
                );
            }

            list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.palette_execute_id(&id_click, cx);
            })));
        }

        // ------------------------------------------------------------- footer
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py(px(6.))
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_t_1()
            .border_color(rgb(theme::border_soft()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(footer_hint("↑↓", "navigate"))
                    .child(footer_hint("Enter", if files_only { "open" } else { "run" }))
                    .child(footer_hint("Esc", "close"))
                    .child(footer_hint("Ctrl+V", "paste")),
            )
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(theme::text_dim()))
                    .child(format!(
                        "{} context · {} {} indexed",
                        self.model.active.label(),
                        entries.len(),
                        if files_only { "files" } else { "entries" }
                    )),
            );

        // --------------------------------------------------------------- card
        let card = div()
            .id("palette-card")
            .occlude()
            .mt(px(64.))
            .w(px(720.))
            .h(px(520.))
            .flex()
            .flex_col()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::purple_border()))
            .rounded_md()
            .overflow_hidden()
            .font_family(ui_font())
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
            }))
            .child(header)
            .child(list)
            .child(footer);

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .child(
                    div()
                        .id("palette-backdrop")
                        .size_full()
                        .flex()
                        .flex_row()
                        .justify_center()
                        .items_start()
                        .bg(rgba(0x05080bd9))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.palette_close(cx);
                        }))
                        .child(card),
                ),
        )
    }
}
