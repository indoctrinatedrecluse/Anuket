//! Shared compact controls for Git Studio, the API client and the command palette.

use gpui::{Div, FontWeight, InteractiveElement, ParentElement, Stateful, Styled, div, px, rgb};

use crate::shell::widgets::{focus_border, mono_font, with_focus_ring};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BtnTone {
    Primary,
    Soft,
    Ghost,
    Success,
    Danger,
    Warn,
}

/// Small action button. Callers attach `.on_click(...)` to the returned
/// stateful element.
pub(crate) fn button(id: impl Into<String>, label: impl Into<String>, tone: BtnTone) -> Stateful<Div> {
    let id: String = id.into();
    let (fg, bg, border, hover) = match tone {
        BtnTone::Primary => (
            0xffffff,
            theme::purple(),
            theme::purple(),
            theme::blend(theme::purple(), theme::text(), 0.18),
        ),
        BtnTone::Soft => (
            theme::purple_text(),
            theme::purple_soft(),
            theme::purple_border(),
            theme::purple_hover(),
        ),
        BtnTone::Ghost => (
            theme::text_soft(),
            theme::bg_card(),
            theme::border(),
            theme::bg_card_hover(),
        ),
        BtnTone::Success => (
            theme::green(),
            theme::green_soft(),
            theme::green_border(),
            theme::tint_hover(theme::green_soft(), theme::green()),
        ),
        BtnTone::Danger => (
            theme::red(),
            theme::red_soft(),
            theme::red_border(),
            theme::tint_hover(theme::red_soft(), theme::red()),
        ),
        BtnTone::Warn => (
            theme::amber(),
            theme::amber_soft(),
            theme::amber_border(),
            theme::tint_hover(theme::amber_soft(), theme::amber()),
        ),
    };
    div()
        .id(id)
        .flex_none()
        .px_2()
        .py(px(3.))
        .rounded_sm()
        .cursor_pointer()
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_color(rgb(fg))
        .hover(move |style| style.bg(rgb(hover)))
        .child(label.into())
}

/// Compact tab/filter chip highlighted when active.
pub(crate) fn chip(id: impl Into<String>, label: impl Into<String>, active: bool, accent: u32) -> Stateful<Div> {
    let id: String = id.into();
    let mut el = div()
        .id(id)
        .flex_none()
        .px_2()
        .py(px(3.))
        .rounded_sm()
        .cursor_pointer()
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into());
    if active {
        el = el
            .bg(rgb(theme::purple_soft()))
            .border_1()
            .border_color(rgb(accent))
            .text_color(rgb(theme::purple_text()));
    } else {
        el = el
            .bg(rgb(theme::bg_card()))
            .border_1()
            .border_color(rgb(theme::border()))
            .text_color(rgb(theme::text_muted()))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())).text_color(rgb(theme::text())));
    }
    el
}

/// Single-line editable field rendering a caret when focused.
pub(crate) fn text_field(value: &str, placeholder: &str, focused: bool, mono: bool) -> Div {
    let text = if value.is_empty() {
        if focused {
            "▏".to_string()
        } else {
            placeholder.to_string()
        }
    } else if focused {
        format!("{value}▏")
    } else {
        value.to_string()
    };
    let el = div()
        .flex_1()
        .min_w_0()
        .px_2()
        .py(px(5.))
        .rounded_md()
        .bg(rgb(theme::bg_input()))
        .border_1()
        .border_color(rgb(focus_border(focused)))
        .text_size(px(11.))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(rgb(if value.is_empty() && !focused {
            theme::text_dim()
        } else {
            theme::text()
        }))
        .child(text);
    let el = with_focus_ring(el, focused);
    if mono {
        el.font_family(mono_font())
    } else {
        el
    }
}

/// Multi-line editable area rendering a caret when focused.
pub(crate) fn text_area(value: &str, placeholder: &str, focused: bool, height: f32) -> Div {
    let mut inner = String::new();
    if value.is_empty() {
        if focused {
            inner.push('▏');
        } else {
            inner.push_str(placeholder);
        }
    } else {
        for (idx, line) in value.split('\n').enumerate() {
            if idx > 0 {
                inner.push('\n');
            }
            inner.push_str(line);
        }
        if focused {
            inner.push('▏');
        }
    }
    let el = div()
        .flex_1()
        .min_h(px(height))
        .max_h(px(height * 2.4))
        .overflow_hidden()
        .p_2()
        .rounded_md()
        .bg(rgb(theme::bg_input()))
        .border_1()
        .border_color(rgb(focus_border(focused)))
        .font_family(mono_font())
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(if value.is_empty() && !focused {
            theme::text_dim()
        } else {
            theme::text()
        }))
        .child(inner);
    with_focus_ring(el, focused)
}

/// Section label row used inside cards and sidebars.
pub(crate) fn section_label(text: impl Into<String>) -> Div {
    div()
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(theme::text_dim()))
        .child(text.into())
}

pub(crate) fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
