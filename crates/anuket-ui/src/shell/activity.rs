//! Persistent cross-workspace activity panel (shared event-bus feed).

use gpui::{
    Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*, px, rgb,
};

use crate::theme;
use crate::shell::Shell;
use crate::shell::widgets::{MONO_FONT, dot, mono_font, tone_colors, truncate, ui_font};

impl Shell {
    pub(crate) fn render_activity_panel(&self, cx: &mut Context<Self>) -> Div {
        let accent = theme::surface_accent(self.model.active);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .py_2()
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(accent, 7.))
                    .child(
                        div()
                            .text_xs()
                            .font_family(ui_font())
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("ACTIVITY"),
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
                            .id("activity-shrink")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::text_dim()))
                            .hover(|s| s.bg(rgb(theme::bg_card())).text_color(rgb(theme::text())))
                            .child("−")
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                                this.layout.activity_width -= 36.0;
                                this.layout.clamp();
                                this.layout.save(&this.model.project_root);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("activity-grow")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::text_dim()))
                            .hover(|s| s.bg(rgb(theme::bg_card())).text_color(rgb(theme::text())))
                            .child("+")
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                                this.layout.activity_width += 36.0;
                                this.layout.clamp();
                                this.layout.save(&this.model.project_root);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::text_dim()))
                            .child(format!("{} events", self.model.activity_items.len())),
                    ),
            );

        let mut body = div()
            .id("activity-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2();

        if let Some(pending) = &self.model.pending_approval {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::amber_soft()))
                    .border_1()
                    .border_color(rgb(theme::amber_border()))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::amber()))
                            .child(format!("APPROVAL REQUIRED · {}", pending.tool.to_uppercase())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_soft()))
                            .child(truncate(&pending.reason, 160)),
                    )
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(truncate(&pending.call_preview, 150)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_dim()))
                            .child("Awaiting decision — resume the session with --auto-approve to grant (otherwise denied)."),
                    ),
            );
        }

        if self.model.activity_items.is_empty() {
            body = body.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("No events yet. Run a task to stream durable events here."),
            );
        }

        for (idx, item) in self.model.activity_items.iter().rev().enumerate() {
            let (fg, bg, border) = tone_colors(item.tone);
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(bg))
                    .border_1()
                    .border_color(rgb(border))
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
                                    .gap_1()
                                    .child(dot(fg, 6.))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::text()))
                                            .child(truncate(&item.title, 30)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::text_dim()))
                                    .child(item.time.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child(truncate(&item.detail, 110)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::text_dim()))
                            .child(format!("#{:<2} {}", idx + 1, item.kind)),
                    ),
            );
        }

        div()
            .w(px(self.layout.activity_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .font_family(ui_font())
            .child(header)
            .child(body)
    }
}
