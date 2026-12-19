//! Shared palette derived from the four UI reference mockups (Oboro IDE,
//! Cursor 3, Codeflow, TRAE). Raw RGB values so this module stays
//! independent of the GPUI feature.

pub const BG_DEEP: u32 = 0x0b0f12;
pub const BG_SLATE: u32 = 0x0f1216;
pub const BG_PANEL: u32 = 0x12171d;
pub const BG_PANEL_ALT: u32 = 0x161c23;
pub const BG_CARD: u32 = 0x1a2028;
pub const BG_CARD_HOVER: u32 = 0x1f2630;
pub const BG_INPUT: u32 = 0x0d1116;
pub const BG_CODE: u32 = 0x0c1014;

pub const BORDER: u32 = 0x1d2630;
pub const BORDER_SOFT: u32 = 0x161d25;
pub const BORDER_STRONG: u32 = 0x2a3542;

pub const TEXT: u32 = 0xe8eef4;
pub const TEXT_SOFT: u32 = 0xb7c2ce;
pub const TEXT_MUTED: u32 = 0x8190a0;
pub const TEXT_DIM: u32 = 0x586777;

pub const PURPLE: u32 = 0x7c5cff;
pub const PURPLE_SOFT: u32 = 0x241f47;
pub const PURPLE_BORDER: u32 = 0x4b3aa8;

pub const GREEN: u32 = 0x3ddc97;
pub const GREEN_SOFT: u32 = 0x102d23;
pub const GREEN_BORDER: u32 = 0x1f5c47;

pub const AMBER: u32 = 0xf5b942;
pub const AMBER_SOFT: u32 = 0x3a2c12;
pub const AMBER_BORDER: u32 = 0x6b511f;

pub const RED: u32 = 0xff5c5c;
pub const RED_SOFT: u32 = 0x351a1e;
pub const RED_BORDER: u32 = 0x7a2f38;

pub const BLUE: u32 = 0x4aa8ff;
pub const BLUE_SOFT: u32 = 0x152a3f;
pub const CYAN: u32 = 0x2dd4bf;
pub const ORANGE: u32 = 0xff9f43;
pub const ORANGE_SOFT: u32 = 0x3b2614;

// Command center specifics (mockup 02)
pub const CC_BG: u32 = 0x0e1113;
pub const CC_PANEL: u32 = 0x15191d;
pub const CC_CARD: u32 = 0x1a1f24;
pub const CC_BORDER: u32 = 0x252c33;
pub const CC_TEXT: u32 = 0xdde5ec;
pub const CC_MUTED: u32 = 0x8693a0;

// Project intelligence specifics (mockup 03)
pub const PI_BG: u32 = 0x090b0c;
pub const PI_PANEL: u32 = 0x101314;
pub const PI_CARD: u32 = 0x171b1c;
pub const PI_BORDER: u32 = 0x1f2726;
pub const PI_TEXT: u32 = 0xe2e8e6;
pub const PI_MUTED: u32 = 0x7d8a87;

// Task review specifics (mockup 04)
pub const TR_BG: u32 = 0x111417;
pub const TR_PANEL: u32 = 0x161a1e;
pub const TR_CARD: u32 = 0x1c2228;
pub const TR_CARD_ACTIVE: u32 = 0x242b33;
pub const TR_BORDER: u32 = 0x252d35;
pub const TR_TEXT: u32 = 0xe6edf3;
pub const TR_MUTED: u32 = 0x8b98a5;

/// Accent used by the task review / command center surfaces.
pub const ACCENT_GREEN: u32 = 0x3ddc97;

pub fn surface_accent(surface: crate::Surface) -> u32 {
    match surface {
        crate::Surface::Development => PURPLE,
        crate::Surface::AgentCommandCenter => GREEN,
        crate::Surface::ProjectIntelligence => GREEN,
        crate::Surface::TaskReview => GREEN,
        crate::Surface::Ide => PURPLE,
        crate::Surface::GitStudio => ORANGE,
        crate::Surface::ApiClient => CYAN,
    }
}
