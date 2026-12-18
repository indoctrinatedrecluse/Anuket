//! cosmic-text buffer bridge behind the `native-editor` feature (§19.4).
//!
//! `Document` remains the shared source of truth for text/edits; this
//! `EditorLayout` owns the shaped `cosmic_text::Buffer` used by the editor
//! rendering surface (and any future line-layout consumers).

use cosmic_text::{Attrs, Buffer, FontSystem, LayoutRun, Metrics, Shaping, SwashCache};

/// Default editor typography.
pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const DEFAULT_LINE_HEIGHT: f32 = 20.0;

/// Owns a `FontSystem` and the shaped buffer for one document view.
pub struct EditorLayout {
    font_system: FontSystem,
    buffer: Buffer,
    width: f32,
    height: f32,
    metrics: Metrics,
}

impl EditorLayout {
    pub fn new(width: f32, height: f32) -> Self {
        Self::with_metrics(width, height, Metrics::new(DEFAULT_FONT_SIZE, DEFAULT_LINE_HEIGHT))
    }

    pub fn with_metrics(width: f32, height: f32, metrics: Metrics) -> Self {
        let mut font_system = FontSystem::new();
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_size(Some(width.max(1.0)), Some(height.max(1.0)));
        Self {
            font_system,
            buffer,
            width,
            height,
            metrics,
        }
    }

    /// Replace the shaped text and re-run layout.
    pub fn set_text(&mut self, text: &str) {
        self.buffer.set_text(
            text,
            &Attrs::new(),
            Shaping::Advanced,
            None,
        );
        self.buffer
            .shape_until_scroll(&mut self.font_system, false);
    }

    /// Update viewport size and re-shape.
    pub fn resize(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        self.buffer
            .set_size(Some(width.max(1.0)), Some(height.max(1.0)));
        self.buffer
            .shape_until_scroll(&mut self.font_system, false);
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    pub fn layout_runs(&self) -> impl Iterator<Item = LayoutRun<'_>> {
        self.buffer.layout_runs()
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Cache for rasterizing glyphs during rendering.
    pub fn swash_cache() -> SwashCache {
        SwashCache::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_text_and_reports_layout_runs() {
        let mut layout = EditorLayout::new(640.0, 480.0);
        layout.set_text("hello\nworld\nthird line");
        let runs: Vec<_> = layout.layout_runs().collect();
        assert!(runs.len() >= 3, "expected at least 3 visual lines");
        let text: String = runs
            .iter()
            .map(|run| run.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("hello"));
        assert!(text.contains("third line"));
    }

    #[test]
    fn resize_keeps_text_layout() {
        let mut layout = EditorLayout::new(200.0, 100.0);
        layout.set_text("a long line that will wrap across multiple visual lines when narrow");
        layout.resize(120.0, 300.0);
        assert!(layout.layout_runs().count() >= 1);
    }
}
