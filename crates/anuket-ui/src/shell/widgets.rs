//! Small shared GPUI building blocks: pills, progress bars, code lines.

use gpui::{BoxShadow, Div, ParentElement, Styled, div, px, rgb};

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
        return theme::text();
    }
    if trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with("* ")
    {
        return theme::syntax_comment();
    }
    if trimmed.starts_with("use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("import ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("mod ")
        || trimmed.starts_with("pub mod ")
    {
        return theme::syntax_keyword();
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
        return theme::syntax_function();
    }
    if trimmed.starts_with("let ")
        || trimmed.starts_with("pub const ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("static ")
    {
        return theme::syntax_variable();
    }
    if trimmed.starts_with("\"") || trimmed.starts_with("'") {
        return theme::syntax_string();
    }
    if trimmed.starts_with("return ") || trimmed.starts_with("if ") || trimmed.starts_with("match ")
    {
        return theme::syntax_control();
    }
    theme::text()
}

pub fn tone_colors(tone: crate::Tone) -> (u32, u32, u32) {
    match tone {
        crate::Tone::Neutral => (theme::text_muted(), theme::bg_card(), theme::border()),
        crate::Tone::Accent => (theme::purple(), theme::purple_soft(), theme::purple_border()),
        crate::Tone::Success => (theme::green(), theme::green_soft(), theme::green_border()),
        crate::Tone::Warning => (theme::amber(), theme::amber_soft(), theme::amber_border()),
        crate::Tone::Danger => (theme::red(), theme::red_soft(), theme::red_border()),
        crate::Tone::Info => (theme::blue(), theme::blue_soft(), theme::border()),
    }
}

/// Status pill palette used across the agent/task surfaces.
pub fn status_colors(status: &str) -> (u32, u32, u32) {
    let upper = status.to_uppercase();
    if upper.contains("COMPLETE") || upper.contains("DONE") {
        (theme::green(), theme::green_soft(), theme::green_border())
    } else if upper.contains("RUNNING") || upper.contains("PROGRESS") || upper.contains("ACTIVE") {
        (theme::green(), theme::green_soft(), theme::green_border())
    } else if upper.contains("WAIT") || upper.contains("APPROV") || upper.contains("PENDING") {
        (theme::amber(), theme::amber_soft(), theme::amber_border())
    } else if upper.contains("FAIL") || upper.contains("DENIED") || upper.contains("ERROR") {
        (theme::red(), theme::red_soft(), theme::red_border())
    } else if upper.contains("QUEUED") {
        (theme::blue(), theme::blue_soft(), theme::border_strong())
    } else {
        (theme::text_muted(), theme::bg_card(), theme::border())
    }
}

pub fn accent_for_index(index: usize) -> (u32, u32, u32) {
    match index % 6 {
        0 => (theme::green(), theme::green_soft(), theme::green_border()),
        1 => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        2 => (theme::amber(), theme::amber_soft(), theme::amber_border()),
        3 => (theme::green(), theme::green_soft(), theme::green_border()),
        4 => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        _ => (theme::text_muted(), theme::bg_card(), theme::border()),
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

/// Border colour for a focusable input: the high-visibility focus ring when
/// focused (if focus rings are enabled), the theme accent when they are
/// disabled, and the neutral border otherwise.
pub fn focus_border(focused: bool) -> u32 {
    if !focused {
        theme::border()
    } else if crate::prefs::focus_rings_enabled() {
        theme::focus_ring()
    } else {
        theme::purple()
    }
}

/// Accent colour for focused pane labels and indicators, matching
/// [`focus_border`].
pub fn focus_accent(focused: bool) -> u32 {
    if focused && crate::prefs::focus_rings_enabled() {
        theme::focus_ring()
    } else {
        theme::purple()
    }
}

/// Soft outer focus glow painted around focused controls when focus rings are
/// enabled. Returns `None` when the control is not focused or rings are off.
pub fn focus_shadow(focused: bool) -> Option<Vec<BoxShadow>> {
    if !focused || !crate::prefs::focus_rings_enabled() {
        return None;
    }
    let ring: gpui::Hsla = rgb(theme::focus_ring()).into();
    Some(vec![
        BoxShadow::new(px(0.), px(0.), ring)
            .blur_radius(px(1.))
            .spread_radius(px(1.5)),
    ])
}

/// Consistent keyboard focus ring shared by every surface: recolours the
/// border and paints a soft glow around a focused container. A no-op when
/// `focused` is false or focus rings are disabled in preferences.
pub fn with_focus_ring<E: Styled>(el: E, focused: bool) -> E {
    if !focused || !crate::prefs::focus_rings_enabled() {
        return el;
    }
    let mut ringed = el.border_color(rgb(theme::focus_ring()));
    if let Some(shadow) = focus_shadow(true) {
        ringed = ringed.shadow(shadow);
    }
    ringed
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
        .bg(rgb(theme::bg_card_hover()));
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
        .bg(rgb(theme::bg_card()))
        .border_1()
        .border_color(rgb(theme::border()))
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
                .text_color(rgb(theme::text_muted()))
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
