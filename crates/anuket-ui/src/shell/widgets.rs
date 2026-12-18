//! Small shared GPUI building blocks: pills, progress bars, code lines.

use gpui::{Div, ParentElement, Styled, div, px, rgb};

use crate::theme;

pub const UI_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Consolas";

pub fn ui_font() -> &'static str {
    UI_FONT
}

pub fn mono_font() -> &'static str {
    MONO_FONT
}

pub fn dot(color: u32, size: f32) -> Div {
    div()
        .w(px(size))
        .h(px(size))
        .flex_none()
        .rounded_full()
        .bg(rgb(color))
}

pub fn pill(label: impl Into<String>, fg: u32, bg: u32, border: u32) -> Div {
    div()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_xs()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(fg))
        .child(label.into())
}

pub fn progress_bar(percent: u8, width: f32, fill: u32, track: u32) -> Div {
    let pct = percent.min(100) as f32 / 100.0;
    div()
        .w(px(width))
        .h(px(4.))
        .flex_none()
        .rounded_full()
        .bg(rgb(track))
        .child(
            div()
                .w(px((width * pct).max(0.0)))
                .h(px(4.))
                .rounded_full()
                .bg(rgb(fill)),
        )
}

pub fn code_line(text: impl Into<String>, color: u32) -> Div {
    div()
        .font_family(mono_font())
        .text_xs()
        .line_height(px(17.))
        .whitespace_nowrap()
        .text_color(rgb(color))
        .child(text.into())
}

/// Pseudo syntax highlighting for the preview panes.
pub fn code_color_for_line(line: &str) -> u32 {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return theme::TEXT;
    }
    if trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with("* ")
    {
        return 0x5f7a6c;
    }
    if trimmed.starts_with("use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("import ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("mod ")
        || trimmed.starts_with("pub mod ")
    {
        return 0xb7a6ff;
    }
    if trimmed.starts_with("fn ")
        || trimmed.starts_with("pub fn ")
        || trimmed.starts_with("pub async fn ")
        || trimmed.starts_with("async fn ")
        || trimmed.starts_with("struct ")
        || trimmed.starts_with("pub struct ")
        || trimmed.starts_with("enum ")
        || trimmed.starts_with("pub enum ")
        || trimmed.starts_with("impl ")
        || trimmed.starts_with("impl<")
        || trimmed.starts_with("pub trait ")
        || trimmed.starts_with("trait ")
        || trimmed.starts_with("class ")
        || trimmed.starts_with("def ")
        || trimmed.starts_with("function ")
    {
        return 0x79c9ff;
    }
    if trimmed.starts_with("let ")
        || trimmed.starts_with("pub const ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("static ")
    {
        return 0xd5c8ff;
    }
    if trimmed.starts_with("\"") || trimmed.starts_with("'") {
        return 0xd8b77a;
    }
    if trimmed.starts_with("return ") || trimmed.starts_with("if ") || trimmed.starts_with("match ")
    {
        return 0xe9c88b;
    }
    theme::TEXT
}

pub fn tone_colors(tone: crate::Tone) -> (u32, u32, u32) {
    match tone {
        crate::Tone::Neutral => (theme::TEXT_MUTED, theme::BG_CARD, theme::BORDER),
        crate::Tone::Accent => (theme::PURPLE, theme::PURPLE_SOFT, theme::PURPLE_BORDER),
        crate::Tone::Success => (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER),
        crate::Tone::Warning => (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER),
        crate::Tone::Danger => (theme::RED, theme::RED_SOFT, theme::RED_BORDER),
        crate::Tone::Info => (theme::BLUE, theme::BLUE_SOFT, theme::BORDER),
    }
}

/// Status pill palette used across the agent/task surfaces.
pub fn status_colors(status: &str) -> (u32, u32, u32) {
    let upper = status.to_uppercase();
    if upper.contains("COMPLETE") || upper.contains("DONE") {
        (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER)
    } else if upper.contains("RUNNING") || upper.contains("PROGRESS") || upper.contains("ACTIVE") {
        (0x7df5c2, theme::GREEN_SOFT, theme::GREEN_BORDER)
    } else if upper.contains("WAIT") || upper.contains("APPROV") || upper.contains("PENDING") {
        (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER)
    } else if upper.contains("FAIL") || upper.contains("DENIED") || upper.contains("ERROR") {
        (theme::RED, theme::RED_SOFT, theme::RED_BORDER)
    } else if upper.contains("QUEUED") {
        (theme::BLUE, theme::BLUE_SOFT, 0x274a6c)
    } else {
        (theme::TEXT_MUTED, theme::BG_CARD, theme::BORDER)
    }
}

pub fn accent_for_index(index: usize) -> (u32, u32, u32) {
    match index % 6 {
        0 => (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER),
        1 => (theme::BLUE, theme::BLUE_SOFT, 0x24486a),
        2 => (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER),
        3 => (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER),
        4 => (theme::BLUE, theme::BLUE_SOFT, 0x24486a),
        _ => (0x9fb0c0, theme::BG_CARD, theme::BORDER),
    }
}

pub fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        let mut out: String = value.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn format_with_commas(value: usize) -> String {
    let raw = value.to_string();
    let mut out = String::new();
    for (idx, ch) in raw.chars().enumerate() {
        if idx > 0 && (raw.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn surface_dot(color: u32) -> Div {
    div()
        .w(px(8.))
        .h(px(8.))
        .rounded_full()
        .flex_none()
        .bg(rgb(color))
}
