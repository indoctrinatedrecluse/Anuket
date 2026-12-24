//! User interface preferences persisted at `<workspace>/.anuket/preferences.json`.
//!
//! Holds the runtime-selected theme ([`crate::theme::ThemeKind`]), the UI zoom
//! percentage that scales the shell's rem-based typography and spacing, and
//! whether keyboard focus rings are painted. Pure-std so it is unit-testable
//! without the GPUI feature.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::theme::ThemeKind;

/// Relative location of the preference file inside a workspace root.
pub const PREFS_RELATIVE: &str = ".anuket/preferences.json";
/// Smallest selectable UI zoom.
pub const ZOOM_MIN_PERCENT: u32 = 70;
/// Largest selectable UI zoom.
pub const ZOOM_MAX_PERCENT: u32 = 160;
/// Step applied by zoom in / zoom out.
pub const ZOOM_STEP_PERCENT: u32 = 10;
/// Default (100%) UI zoom.
pub const ZOOM_DEFAULT_PERCENT: u32 = 100;
/// GPUI's default root em size in CSS pixels; zoom scales this value.
pub const BASE_REM_PX: f32 = 16.0;

static FOCUS_RINGS: AtomicBool = AtomicBool::new(true);

/// Whether keyboard focus rings are painted. Mirrors `UiPrefs::focus_rings`
/// for shared widgets that do not hold a `Shell` reference.
pub fn focus_rings_enabled() -> bool {
    FOCUS_RINGS.load(Ordering::Relaxed)
}

/// Update the focus-ring flag read by shared widgets.
pub fn set_focus_rings_enabled(enabled: bool) {
    FOCUS_RINGS.store(enabled, Ordering::Relaxed);
}

/// Serializes tests that mutate process-global UI state (active theme and the
/// focus-ring flag).
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Persisted interface preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    /// Active colour theme.
    pub theme: ThemeKind,
    /// UI zoom percentage (`70..=160`).
    pub zoom_percent: u32,
    /// Paint consistent keyboard focus rings on focused inputs and panes.
    pub focus_rings: bool,
    /// Poll the workspace file watcher to refresh the symbol index incrementally.
    pub index_watch: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            zoom_percent: ZOOM_DEFAULT_PERCENT,
            focus_rings: true,
            index_watch: true,
        }
    }
}

impl UiPrefs {
    /// Force fields into their supported ranges.
    pub fn clamp(&mut self) {
        self.zoom_percent = self.zoom_percent.clamp(ZOOM_MIN_PERCENT, ZOOM_MAX_PERCENT);
    }

    /// Path of the preference file for a workspace root.
    pub fn path(root: &str) -> PathBuf {
        std::path::Path::new(root).join(".anuket").join("preferences.json")
    }

    /// Load preferences for a workspace root. Missing or unreadable files fall
    /// back to [`UiPrefs::default`]; out-of-range values are clamped.
    pub fn load(root: &str) -> Self {
        if root.trim().is_empty() {
            return Self::default();
        }
        let mut prefs: Self = std::fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        prefs.clamp();
        prefs
    }

    /// Persist the preferences. Errors are best-effort: preferences never
    /// block the UI.
    pub fn save(&self, root: &str) {
        if root.trim().is_empty() {
            return;
        }
        let path = Self::path(root);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    /// Increase zoom by one step (clamped).
    pub fn zoom_in(&mut self) {
        self.zoom_percent = self
            .zoom_percent
            .saturating_add(ZOOM_STEP_PERCENT)
            .min(ZOOM_MAX_PERCENT);
        self.clamp();
    }

    /// Decrease zoom by one step (clamped).
    pub fn zoom_out(&mut self) {
        self.zoom_percent = self
            .zoom_percent
            .saturating_sub(ZOOM_STEP_PERCENT)
            .max(ZOOM_MIN_PERCENT);
        self.clamp();
    }

    /// Restore 100% zoom.
    pub fn reset_zoom(&mut self) {
        self.zoom_percent = ZOOM_DEFAULT_PERCENT;
    }

    /// Root em size in logical pixels for the current zoom.
    pub fn rem_size_px(&self) -> f32 {
        BASE_REM_PX * self.zoom_percent as f32 / 100.0
    }

    /// Human-readable zoom label, e.g. `110%`.
    pub fn zoom_label(&self) -> String {
        format!("{}%", self.zoom_percent)
    }

    /// Select an explicit theme.
    pub fn set_theme(&mut self, kind: ThemeKind) {
        self.theme = kind;
    }

    /// Advance to the next theme in the cycle and return it.
    pub fn cycle_theme(&mut self) -> ThemeKind {
        self.theme = self.theme.next();
        self.theme
    }

    /// Flip keyboard focus-ring visibility and return the new value.
    pub fn toggle_focus_rings(&mut self) -> bool {
        self.focus_rings = !self.focus_rings;
        self.focus_rings
    }

    /// Flip live index refresh (file watcher polling) and return the new value.
    pub fn toggle_index_watch(&mut self) -> bool {
        self.index_watch = !self.index_watch;
        self.index_watch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_root(tag: &str) -> String {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "anuket-prefs-test-{}-{tag}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().to_string()
    }

    #[test]
    fn defaults_are_dark_100_and_rings_on() {
        let prefs = UiPrefs::default();
        assert_eq!(prefs.theme, ThemeKind::Dark);
        assert_eq!(prefs.zoom_percent, 100);
        assert!(prefs.focus_rings);
        assert!(prefs.index_watch);
        assert_eq!(prefs.rem_size_px(), 16.0);
        assert_eq!(prefs.zoom_label(), "100%");
    }

    #[test]
    fn save_and_load_round_trips() {
        let root = temp_root("roundtrip");
        let mut prefs = UiPrefs::default();
        prefs.set_theme(ThemeKind::Light);
        prefs.zoom_in();
        prefs.zoom_in();
        prefs.toggle_focus_rings();
        prefs.toggle_index_watch();
        prefs.save(&root);
        let path = UiPrefs::path(&root);
        assert!(path.exists(), "preference file should be created at {}", path.display());
        let loaded = UiPrefs::load(&root);
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.theme, ThemeKind::Light);
        assert_eq!(loaded.zoom_percent, 120);
        assert!(!loaded.focus_rings);
        assert!(!loaded.index_watch);
        // Stored JSON uses stable kebab-case slugs.
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"theme\": \"light\""));
        assert!(raw.contains("\"zoom_percent\": 120"));
    }

    #[test]
    fn load_missing_or_invalid_falls_back_to_defaults() {
        let root = temp_root("fallback");
        assert_eq!(UiPrefs::load(&root), UiPrefs::default());

        let dir = std::path::Path::new(&root).join(".anuket");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("preferences.json"), "{ not json").unwrap();
        assert_eq!(UiPrefs::load(&root), UiPrefs::default());
        assert_eq!(UiPrefs::load(""), UiPrefs::default());
    }

    #[test]
    fn load_clamps_out_of_range_zoom_and_fills_missing_fields() {
        let root = temp_root("clamp");
        let dir = std::path::Path::new(&root).join(".anuket");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("preferences.json"),
            r#"{ "theme": "high-contrast", "zoom_percent": 900 }"#,
        )
        .unwrap();
        let prefs = UiPrefs::load(&root);
        assert_eq!(prefs.theme, ThemeKind::HighContrast);
        assert_eq!(prefs.zoom_percent, ZOOM_MAX_PERCENT);
        assert!(prefs.focus_rings, "missing field should default to true");
        assert!(prefs.index_watch, "missing field should default to true");

        std::fs::write(dir.join("preferences.json"), r#"{ "zoom_percent": 5 }"#).unwrap();
        let prefs = UiPrefs::load(&root);
        assert_eq!(prefs.zoom_percent, ZOOM_MIN_PERCENT);
        assert_eq!(prefs.theme, ThemeKind::Dark);
    }

    #[test]
    fn zoom_steps_clamp_to_bounds() {
        let mut prefs = UiPrefs::default();
        for _ in 0..20 {
            prefs.zoom_in();
        }
        assert_eq!(prefs.zoom_percent, ZOOM_MAX_PERCENT);
        assert_eq!(prefs.zoom_label(), "160%");
        assert!((prefs.rem_size_px() - 16.0 * 1.6).abs() < 1e-4);
        for _ in 0..40 {
            prefs.zoom_out();
        }
        assert_eq!(prefs.zoom_percent, ZOOM_MIN_PERCENT);
        assert!((prefs.rem_size_px() - 11.2).abs() < 1e-4);
        prefs.reset_zoom();
        assert_eq!(prefs.zoom_percent, ZOOM_DEFAULT_PERCENT);
        assert_eq!(prefs.rem_size_px(), 16.0);
    }

    #[test]
    fn theme_and_focus_ring_toggles_update_state() {
        let mut prefs = UiPrefs::default();
        assert_eq!(prefs.cycle_theme(), ThemeKind::Light);
        assert_eq!(prefs.theme, ThemeKind::Light);
        assert_eq!(prefs.cycle_theme(), ThemeKind::HighContrast);
        assert_eq!(prefs.cycle_theme(), ThemeKind::Dark);
        assert!(prefs.toggle_focus_rings() == false);
        assert!(!prefs.focus_rings);
        assert!(prefs.toggle_focus_rings());
        assert!(!prefs.toggle_index_watch());
        assert!(!prefs.index_watch);
        assert!(prefs.toggle_index_watch());
    }

    #[test]
    fn focus_ring_flag_is_global_and_thread_visible() {
        let _guard = test_lock();
        let original = focus_rings_enabled();
        set_focus_rings_enabled(false);
        assert!(!focus_rings_enabled());
        set_focus_rings_enabled(true);
        assert!(focus_rings_enabled());
        set_focus_rings_enabled(original);
    }
}
