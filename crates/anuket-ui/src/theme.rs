//! Shared palette derived from the four UI reference mockups (Oboro IDE,
//! Cursor 3, Codeflow, TRAE). Raw RGB values so this module stays
//! independent of the GPUI feature.
//!
//! Tokens are resolved at call time from the active [`ThemeKind`] palette, so
//! the shell can switch between Dark, Light and High Contrast themes at
//! runtime without rebuilding any surface. Read tokens through the accessor
//! functions (`theme::bg_panel()`, `theme::text()`, …); the `Palette` structs
//! below hold the raw values for every theme.

use std::sync::atomic::{AtomicU8, Ordering};

/// Selectable colour theme. Serialized as a kebab-case slug in
/// `.anuket/preferences.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    HighContrast,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 3] = [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast];

    pub fn slug(self) -> &'static str {
        match self {
            ThemeKind::Dark => "dark",
            ThemeKind::Light => "light",
            ThemeKind::HighContrast => "high-contrast",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Anuket Dark",
            ThemeKind::Light => "Anuket Light",
            ThemeKind::HighContrast => "High Contrast",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Default low-glare palette tuned for long coding sessions",
            ThemeKind::Light => "Bright palette for daylight and high-ambient-light workspaces",
            ThemeKind::HighContrast => "Maximum-contrast palette with bold borders and a yellow focus ring",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "dark" | "anuket-dark" | "anuket_dark" => Some(ThemeKind::Dark),
            "light" | "anuket-light" | "anuket_light" => Some(ThemeKind::Light),
            "high-contrast" | "high_contrast" | "highcontrast" | "hc" => {
                Some(ThemeKind::HighContrast)
            }
            _ => None,
        }
    }

    /// Next theme in the cycle Dark → Light → High Contrast → Dark.
    pub fn next(self) -> Self {
        match self {
            ThemeKind::Dark => ThemeKind::Light,
            ThemeKind::Light => ThemeKind::HighContrast,
            ThemeKind::HighContrast => ThemeKind::Dark,
        }
    }

    fn index(self) -> u8 {
        match self {
            ThemeKind::Dark => 0,
            ThemeKind::Light => 1,
            ThemeKind::HighContrast => 2,
        }
    }
}

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);

/// The theme currently painted by the shell.
pub fn active_theme() -> ThemeKind {
    match ACTIVE_THEME.load(Ordering::Relaxed) {
        1 => ThemeKind::Light,
        2 => ThemeKind::HighContrast,
        _ => ThemeKind::Dark,
    }
}

/// Switch the global palette. Callers must trigger a re-render (the shell
/// notifies its context after calling this).
pub fn set_theme(kind: ThemeKind) {
    ACTIVE_THEME.store(kind.index(), Ordering::Relaxed);
}

/// Raw palette for a specific theme, independent of the active selection.
pub fn palette(kind: ThemeKind) -> &'static Palette {
    match kind {
        ThemeKind::Dark => &DARK,
        ThemeKind::Light => &LIGHT,
        ThemeKind::HighContrast => &HIGH_CONTRAST,
    }
}

fn active() -> &'static Palette {
    match ACTIVE_THEME.load(Ordering::Relaxed) {
        1 => &LIGHT,
        2 => &HIGH_CONTRAST,
        _ => &DARK,
    }
}

macro_rules! theme_tokens {
    ($($field:ident),* $(,)?) => {
        /// Raw RGB tokens for a single theme. Read live values through the
        /// module-level accessor functions instead of touching this struct.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Palette {
            $(pub $field: u32,)*
        }

        impl Palette {
            /// Every token as `(name, rgb)` pairs, in declaration order.
            pub fn named(&self) -> Vec<(&'static str, u32)> {
                vec![$( (stringify!($field), self.$field), )*]
            }

            /// Lookup a token by its snake_case name.
            pub fn get(&self, name: &str) -> Option<u32> {
                match name {
                    $( stringify!($field) => Some(self.$field), )*
                    _ => None,
                }
            }
        }

        $(
            #[doc = concat!("Active palette token `", stringify!($field), "` (RGB).")]
            #[inline]
            pub fn $field() -> u32 {
                active().$field
            }
        )*
    };
}

theme_tokens!(
    bg_deep,
    bg_slate,
    bg_panel,
    bg_panel_alt,
    bg_card,
    bg_card_hover,
    bg_input,
    bg_code,
    border,
    border_soft,
    border_strong,
    text,
    text_soft,
    text_muted,
    text_dim,
    purple,
    purple_soft,
    purple_border,
    purple_text,
    purple_hover,
    green,
    green_soft,
    green_border,
    amber,
    amber_soft,
    amber_border,
    red,
    red_soft,
    red_border,
    blue,
    blue_soft,
    cyan,
    orange,
    orange_soft,
    cc_bg,
    cc_panel,
    cc_card,
    cc_border,
    cc_text,
    cc_muted,
    pi_bg,
    pi_panel,
    pi_card,
    pi_border,
    pi_text,
    pi_muted,
    tr_bg,
    tr_panel,
    tr_card,
    tr_card_active,
    tr_border,
    tr_text,
    tr_muted,
    accent_green,
    focus_ring,
    focus_ring_soft,
    syntax_comment,
    syntax_keyword,
    syntax_function,
    syntax_variable,
    syntax_string,
    syntax_control,
);

// --- Dark (default) — the original Anuket palette -------------------------

const DARK: Palette = Palette {
    bg_deep: 0x0b0f12,
    bg_slate: 0x0f1216,
    bg_panel: 0x12171d,
    bg_panel_alt: 0x161c23,
    bg_card: 0x1a2028,
    bg_card_hover: 0x1f2630,
    bg_input: 0x0d1116,
    bg_code: 0x0c1014,
    border: 0x1d2630,
    border_soft: 0x161d25,
    border_strong: 0x2a3542,
    text: 0xe8eef4,
    text_soft: 0xb7c2ce,
    text_muted: 0x8190a0,
    text_dim: 0x586777,
    purple: 0x7c5cff,
    purple_soft: 0x241f47,
    purple_border: 0x4b3aa8,
    purple_text: 0xc9bdff,
    purple_hover: 0x30285e,
    green: 0x3ddc97,
    green_soft: 0x102d23,
    green_border: 0x1f5c47,
    amber: 0xf5b942,
    amber_soft: 0x3a2c12,
    amber_border: 0x6b511f,
    red: 0xff5c5c,
    red_soft: 0x351a1e,
    red_border: 0x7a2f38,
    blue: 0x4aa8ff,
    blue_soft: 0x152a3f,
    cyan: 0x2dd4bf,
    orange: 0xff9f43,
    orange_soft: 0x3b2614,
    cc_bg: 0x0e1113,
    cc_panel: 0x15191d,
    cc_card: 0x1a1f24,
    cc_border: 0x252c33,
    cc_text: 0xdde5ec,
    cc_muted: 0x8693a0,
    pi_bg: 0x090b0c,
    pi_panel: 0x101314,
    pi_card: 0x171b1c,
    pi_border: 0x1f2726,
    pi_text: 0xe2e8e6,
    pi_muted: 0x7d8a87,
    tr_bg: 0x111417,
    tr_panel: 0x161a1e,
    tr_card: 0x1c2228,
    tr_card_active: 0x242b33,
    tr_border: 0x252d35,
    tr_text: 0xe6edf3,
    tr_muted: 0x8b98a5,
    accent_green: 0x3ddc97,
    focus_ring: 0x7aa2ff,
    focus_ring_soft: 0x1b2b45,
    syntax_comment: 0x5f7a6c,
    syntax_keyword: 0xb7a6ff,
    syntax_function: 0x79c9ff,
    syntax_variable: 0xd5c8ff,
    syntax_string: 0xd8b77a,
    syntax_control: 0xe9c88b,
};

// --- Light — daylight palette with dark ink on light surfaces --------------

const LIGHT: Palette = Palette {
    bg_deep: 0xeef2f6,
    bg_slate: 0xe6ebf1,
    bg_panel: 0xffffff,
    bg_panel_alt: 0xf4f7fa,
    bg_card: 0xf1f5f9,
    bg_card_hover: 0xe2e9f1,
    bg_input: 0xffffff,
    bg_code: 0xf6f8fb,
    border: 0xd0dae5,
    border_soft: 0xe0e7ef,
    border_strong: 0xa9b8c8,
    text: 0x111a24,
    text_soft: 0x2b3846,
    text_muted: 0x566475,
    text_dim: 0x74818f,
    purple: 0x5b3fd6,
    purple_soft: 0xe9e3fc,
    purple_border: 0x8f79e8,
    purple_text: 0x4b32b8,
    purple_hover: 0xe1d9fb,
    green: 0x0d7a58,
    green_soft: 0xdcf3ea,
    green_border: 0x63b99b,
    amber: 0x8f5c00,
    amber_soft: 0xfdf0d2,
    amber_border: 0xcfa94f,
    red: 0xc22a2a,
    red_soft: 0xfbe2e2,
    red_border: 0xdc9494,
    blue: 0x1162c2,
    blue_soft: 0xdce9fb,
    cyan: 0x0c8579,
    orange: 0xb85c0c,
    orange_soft: 0xfde8d4,
    cc_bg: 0xf0f3f6,
    cc_panel: 0xffffff,
    cc_card: 0xf3f6f9,
    cc_border: 0xd3dbe3,
    cc_text: 0x16202a,
    cc_muted: 0x5b6977,
    pi_bg: 0xeef2f1,
    pi_panel: 0xffffff,
    pi_card: 0xf2f6f5,
    pi_border: 0xd2dbd9,
    pi_text: 0x14201d,
    pi_muted: 0x596864,
    tr_bg: 0xf3f5f8,
    tr_panel: 0xffffff,
    tr_card: 0xf4f6f9,
    tr_card_active: 0xe7ecf2,
    tr_border: 0xd3dbe3,
    tr_text: 0x15202b,
    tr_muted: 0x5a6774,
    accent_green: 0x0d7a58,
    focus_ring: 0x1a5fd0,
    focus_ring_soft: 0xdfe9fb,
    syntax_comment: 0x5b7065,
    syntax_keyword: 0x6a3fd0,
    syntax_function: 0x0c5fae,
    syntax_variable: 0x7b44b8,
    syntax_string: 0x8a5a00,
    syntax_control: 0x9a4a00,
};

// --- High contrast — maximum separation, strong borders, yellow focus ring --

const HIGH_CONTRAST: Palette = Palette {
    bg_deep: 0x000000,
    bg_slate: 0x050505,
    bg_panel: 0x0a0a0a,
    bg_panel_alt: 0x111111,
    bg_card: 0x161616,
    bg_card_hover: 0x262626,
    bg_input: 0x000000,
    bg_code: 0x050505,
    border: 0x9aa7b4,
    border_soft: 0x5f6a76,
    border_strong: 0xffffff,
    text: 0xffffff,
    text_soft: 0xf0f4f8,
    text_muted: 0xd7dee6,
    text_dim: 0xb4c0cc,
    purple: 0xd9c2ff,
    purple_soft: 0x2b1f52,
    purple_border: 0xd9c2ff,
    purple_text: 0xffe066,
    purple_hover: 0x3a3200,
    green: 0x4dffb0,
    green_soft: 0x06301f,
    green_border: 0x4dffb0,
    amber: 0xffd84d,
    amber_soft: 0x3a2c00,
    amber_border: 0xffd84d,
    red: 0xff6b6b,
    red_soft: 0x3d0c0c,
    red_border: 0xff6b6b,
    blue: 0x66c7ff,
    blue_soft: 0x062a45,
    cyan: 0x3ff5e0,
    orange: 0xffb060,
    orange_soft: 0x3a1d00,
    cc_bg: 0x000000,
    cc_panel: 0x0a0a0a,
    cc_card: 0x161616,
    cc_border: 0xb4c0cc,
    cc_text: 0xffffff,
    cc_muted: 0xd7dee6,
    pi_bg: 0x000000,
    pi_panel: 0x0a0a0a,
    pi_card: 0x161616,
    pi_border: 0xb4c0cc,
    pi_text: 0xffffff,
    pi_muted: 0xd7dee6,
    tr_bg: 0x000000,
    tr_panel: 0x0a0a0a,
    tr_card: 0x161616,
    tr_card_active: 0x262626,
    tr_border: 0xb4c0cc,
    tr_text: 0xffffff,
    tr_muted: 0xd7dee6,
    accent_green: 0x4dffb0,
    focus_ring: 0xffd400,
    focus_ring_soft: 0x3a3200,
    syntax_comment: 0xa8c0b2,
    syntax_keyword: 0xc9b8ff,
    syntax_function: 0x66d9ff,
    syntax_variable: 0xffc9ff,
    syntax_string: 0xffe066,
    syntax_control: 0xffb86c,
};

/// Accent used by the task review / command center surfaces.
pub fn surface_accent(surface: crate::Surface) -> u32 {
    match surface {
        crate::Surface::Development => purple(),
        crate::Surface::AgentCommandCenter => green(),
        crate::Surface::ProjectIntelligence => green(),
        crate::Surface::TaskReview => green(),
        crate::Surface::Ide => purple(),
        crate::Surface::GitStudio => orange(),
        crate::Surface::ApiClient => cyan(),
        crate::Surface::TaskBoard => blue(),
        crate::Surface::TestExplorer => green(),
        crate::Surface::WorkspaceHealth => green(),
    }
}

/// Linear blend between two RGB colours: `t = 0.0` yields `base`, `t = 1.0`
/// yields `overlay`.
pub fn blend(base: u32, overlay: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |shift: u32| -> u32 {
        let a = ((base >> shift) & 0xff) as f32;
        let b = ((overlay >> shift) & 0xff) as f32;
        ((a + (b - a) * t).round() as u32).min(255)
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// Hover background for a tinted control: blends the accent into a soft tint
/// using a theme-appropriate strength so hover states stay legible in dark,
/// light and high-contrast palettes.
pub fn tint_hover(soft: u32, accent: u32) -> u32 {
    let strength = match active_theme() {
        ThemeKind::Dark => 0.14,
        ThemeKind::Light => 0.24,
        ThemeKind::HighContrast => 0.35,
    };
    blend(soft, accent, strength)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channels(color: u32) -> (f64, f64, f64) {
        let r = ((color >> 16) & 0xff) as f64 / 255.0;
        let g = ((color >> 8) & 0xff) as f64 / 255.0;
        let b = (color & 0xff) as f64 / 255.0;
        (r, g, b)
    }

    fn linearize(v: f64) -> f64 {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }

    fn relative_luminance(color: u32) -> f64 {
        let (r, g, b) = channels(color);
        0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn theme_slugs_round_trip() {
        for kind in ThemeKind::ALL {
            assert_eq!(ThemeKind::from_slug(kind.slug()), Some(kind));
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{}\"", kind.slug()));
            assert_eq!(kind.next().next().next(), kind);
        }
        assert_eq!(ThemeKind::from_slug("nope"), None);
        assert_eq!(ThemeKind::from_slug(" HIGH_CONTRAST "), Some(ThemeKind::HighContrast));
        assert!(matches!(serde_json::from_str::<ThemeKind>("\"light\""), Ok(ThemeKind::Light)));
    }

    #[test]
    fn every_palette_defines_every_token() {
        let dark = palette(ThemeKind::Dark).named();
        for kind in ThemeKind::ALL {
            let named = palette(kind).named();
            assert_eq!(named.len(), dark.len(), "{} token count", kind.slug());
            assert_eq!(named.len(), 62);
            for (name, _) in &named {
                assert!(palette(kind).get(name).is_some(), "{} missing {name}", kind.slug());
            }
        }
    }

    #[test]
    fn palettes_are_distinct() {
        let dark = palette(ThemeKind::Dark);
        let light = palette(ThemeKind::Light);
        let hc = palette(ThemeKind::HighContrast);
        assert_ne!(dark.bg_deep, light.bg_deep);
        assert_ne!(dark.bg_deep, hc.bg_deep);
        assert_ne!(dark.text, light.text);
        assert_ne!(light.text, hc.text);
        assert_ne!(dark.focus_ring, light.focus_ring);
        assert_ne!(light.focus_ring, hc.focus_ring);
    }

    #[test]
    fn body_text_meets_wcag_aa_on_every_surface() {
        for kind in ThemeKind::ALL {
            let p = palette(kind);
            let surfaces = [
                ("bg_deep", p.bg_deep),
                ("bg_slate", p.bg_slate),
                ("bg_panel", p.bg_panel),
                ("bg_panel_alt", p.bg_panel_alt),
                ("bg_card", p.bg_card),
                ("bg_input", p.bg_input),
                ("bg_code", p.bg_code),
                ("cc_bg", p.cc_bg),
                ("cc_panel", p.cc_panel),
                ("cc_card", p.cc_card),
                ("pi_bg", p.pi_bg),
                ("pi_panel", p.pi_panel),
                ("pi_card", p.pi_card),
                ("tr_bg", p.tr_bg),
                ("tr_panel", p.tr_panel),
                ("tr_card", p.tr_card),
            ];
            for (name, bg) in surfaces {
                let ratio = contrast(p.text, bg);
                assert!(
                    ratio >= 4.5,
                    "{}: text on {name} contrast {ratio:.2} < 4.5",
                    kind.slug()
                );
                let muted = contrast(p.text_muted, bg);
                assert!(
                    muted >= 3.0,
                    "{}: muted text on {name} contrast {muted:.2} < 3.0",
                    kind.slug()
                );
            }
        }
    }

    #[test]
    fn focus_ring_is_visible_against_panels() {
        for kind in ThemeKind::ALL {
            let p = palette(kind);
            for bg in [p.bg_deep, p.bg_panel, p.bg_card, p.bg_input] {
                let ratio = contrast(p.focus_ring, bg);
                assert!(
                    ratio >= 3.0,
                    "{}: focus ring contrast {ratio:.2} < 3.0",
                    kind.slug()
                );
            }
        }
    }

    #[test]
    fn blend_interpolates_channels_and_tint_hover_stays_tinted() {
        assert_eq!(blend(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(blend(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(blend(0x102030, 0x102030, 0.5), 0x102030);
        assert_eq!(blend(0x000000, 0xff8040, 0.5), 0x804020);
        for kind in ThemeKind::ALL {
            let p = palette(kind);
            let hover = tint_hover(p.green_soft, p.green);
            assert_ne!(hover, p.green_soft, "{} tint hover should differ from soft", kind.slug());
            assert_ne!(hover, p.green, "{} tint hover should differ from accent", kind.slug());
            // Hover background must keep body/accent text readable.
            assert!(
                contrast(p.green, hover) >= 3.0,
                "{}: accent on tint hover contrast {:.2}",
                kind.slug(),
                contrast(p.green, hover)
            );
        }
    }

    #[test]
    fn runtime_switch_changes_tokens_and_surface_accent_tracks_palette() {
        // Serialized via a mutex-free sequence: single-threaded semantics are
        // sufficient because this is the only test mutating the global.
        let _guard = crate::prefs::test_lock();
        let original = active_theme();
        set_theme(ThemeKind::Dark);
        assert_eq!(active_theme(), ThemeKind::Dark);
        assert_eq!(bg_deep(), palette(ThemeKind::Dark).bg_deep);
        assert_eq!(surface_accent(crate::Surface::Development), palette(ThemeKind::Dark).purple);

        set_theme(ThemeKind::Light);
        assert_eq!(bg_deep(), palette(ThemeKind::Light).bg_deep);
        assert_eq!(surface_accent(crate::Surface::ApiClient), palette(ThemeKind::Light).cyan);
        assert_ne!(bg_deep(), palette(ThemeKind::Dark).bg_deep);

        set_theme(original);
    }
}
