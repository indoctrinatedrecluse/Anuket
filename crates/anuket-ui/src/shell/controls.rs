//! Shared compact controls for Git Studio, the API client and the command palette.

use gpui::{Div, FontWeight, InteractiveElement, ParentElement, Stateful, Styled, div, px, rgb};

use crate::shell::widgets::mono_font;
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
        BtnTone::Primary => (0xffffff, theme::PURPLE, theme::PURPLE, 0x8f72ff),
        BtnTone::Soft => (0xc9bdff, theme::PURPLE_SOFT, theme::PURPLE_BORDER, 0x30285e),
        BtnTone::Ghost => (theme::TEXT_SOFT, theme::BG_CARD, theme::BORDER, theme::BG_CARD_HOVER),
        BtnTone::Success => (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER, 0x163d2f),
        BtnTone::Danger => (theme::RED, theme::RED_SOFT, theme::RED_BORDER, 0x4a2229),
        BtnTone::Warn => (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER, 0x4a3817),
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
            .bg(rgb(theme::PURPLE_SOFT))
            .border_1()
            .border_color(rgb(accent))
            .text_color(rgb(0xd9d0ff));
    } else {
        el = el
            .bg(rgb(theme::BG_CARD))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .text_color(rgb(theme::TEXT_MUTED))
            .hover(|style| style.bg(rgb(theme::BG_CARD_HOVER)).text_color(rgb(theme::TEXT)));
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
        .bg(rgb(theme::BG_INPUT))
        .border_1()
        .border_color(rgb(if focused {
            theme::PURPLE
        } else {
            theme::BORDER
        }))
        .text_size(px(11.))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(rgb(if value.is_empty() && !focused {
            theme::TEXT_DIM
        } else {
            theme::TEXT
        }))
        .child(text);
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
    div()
        .flex_1()
        .min_h(px(height))
        .max_h(px(height * 2.4))
        .overflow_hidden()
        .p_2()
        .rounded_md()
        .bg(rgb(theme::BG_INPUT))
        .border_1()
        .border_color(rgb(if focused {
            theme::PURPLE
        } else {
            theme::BORDER
        }))
        .font_family(mono_font())
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(if value.is_empty() && !focused {
            theme::TEXT_DIM
        } else {
            theme::TEXT
        }))
        .child(inner)
}

/// Section label row used inside cards and sidebars.
pub(crate) fn section_label(text: impl Into<String>) -> Div {
    div()
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(theme::TEXT_DIM))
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
