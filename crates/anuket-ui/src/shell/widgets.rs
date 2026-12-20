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

/// Glowing status beacon: an illuminated inner core wrapped in a soft halo ring.
pub fn beacon(color: u32, core_size: f32) -> Div {
    let halo_size = core_size + 6.0;
    let halo_color = (color << 8) | 0x33;
    div()
        .w(px(halo_size))
        .h(px(halo_size))
        .flex_none()
        .rounded_full()
        .bg(gpui::rgba(halo_color))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(core_size))
                .h(px(core_size))
                .rounded_full()
                .bg(rgb(color)),
        )
}

/// Discrete LED-style segmented progress / health meter.
pub fn segmented_bar(
    percent: u8,
    segments: usize,
    width: f32,
    height: f32,
    fill: u32,
    track: u32,
) -> Div {
    let count = segments.max(1);
    let gap = 2.0;
    let seg_w = ((width - gap * (count.saturating_sub(1) as f32)) / count as f32).max(2.0);
    let lit = ((percent.min(100) as f32 / 100.0) * count as f32).round() as usize;
    let mut row = div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(gap));
    for idx in 0..count {
        let color = if idx < lit { fill } else { track };
        row = row.child(
            div()
                .w(px(seg_w))
                .h(px(height))
                .rounded(px(1.5))
                .bg(rgb(color)),
        );
    }
    row
}

/// Compact futuristic vertical bar sparkline for telemetry cadence / churn.
pub fn telemetry_sparkline(values: &[u32], color: u32, height: f32) -> Div {
    let max = values.iter().copied().max().unwrap_or(1).max(1);
    let mut row = div()
        .h(px(height))
        .flex()
        .flex_row()
        .items_end()
        .gap(px(2.));
    for value in values {
        let ratio = (*value as f32 / max as f32).clamp(0.14, 1.0);
        let alpha = if *value == 0 {
            0x30
        } else {
            (0x70 + (ratio * 0x8f as f32) as u32).min(0xff)
        };
        row = row.child(
            div()
                .w(px(4.))
                .h(px((height * ratio).max(2.0)))
                .rounded(px(1.))
                .bg(gpui::rgba((color << 8) | alpha)),
        );
    }
    row
}

/// Proportional color-coded ratio bar (languages, diagnostic severities, test status).
pub fn stacked_ratio_bar(segments: &[(f32, u32)], height: f32) -> Div {
    let total: f32 = segments.iter().map(|(w, _)| (*w).max(0.0)).sum();
    let mut row = div()
        .w_full()
        .h(px(height))
        .flex()
        .flex_row()
        .gap(px(1.5))
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(0x141b22));
    if total <= 0.0 {
        return row;
    }
    for (weight, color) in segments {
        if *weight <= 0.0 {
            continue;
        }
        row = row.child(
            div()
                .flex_grow(1.0)
                .flex_basis(gpui::relative((*weight / total).clamp(0.02, 1.0)))
                .h(px(height))
                .bg(rgb(*color)),
        );
    }
    row
}

/// Sleek bordered telemetry pill with a glowing leading accent bar.
pub fn hud_stat_chip(label: impl Into<String>, value: impl Into<String>, accent: u32) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(3.))
        .flex_none()
        .rounded_sm()
        .bg(rgb(theme::BG_CARD))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .child(
            div()
                .w(px(2.))
                .h(px(12.))
                .rounded_full()
                .bg(rgb(accent)),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::TEXT_MUTED))
                .whitespace_nowrap()
                .child(label.into()),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono_font())
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(accent))
                .whitespace_nowrap()
                .child(value.into()),
        )
}
