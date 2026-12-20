//! Strata design tokens, taken from the app screens of the design canvas.
//!
//! Colors are `0xRRGGBB` constants turned into GPUI colors with [`c`] (or
//! [`ca`] for `0xRRGGBBAA`). Semantic helpers at the bottom map domain values
//! (environments, agents, sources) to colors so that mapping lives in one place.

use std::sync::OnceLock;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

use strata_core::agent::AgentKind;
use strata_core::connection::{ConnectionColor, Environment};

// Surfaces
pub const BG: u32 = 0x08090A;
pub const SIDEBAR: u32 = 0x0E0F12;
pub const PANEL: u32 = 0x0B0C0E;
pub const MODAL: u32 = 0x0E0F12;

// Lines
pub const BORDER: u32 = 0x1A1B1F;
pub const DIVIDER: u32 = 0x16171B;
pub const ROWLINE: u32 = 0x111216;
pub const LINE: u32 = 0x1F2025;
pub const CONTROL: u32 = 0x2A2C33;
pub const HAIR: u32 = 0x141519;

// Text
pub const TEXT: u32 = 0xD0D6E0;
pub const STRONG: u32 = 0xF7F8F8;
pub const MUTED: u32 = 0x8A8F98;
pub const SUBTLE: u32 = 0x7D828B;
pub const DIM: u32 = 0x5A5E66;
pub const FAINT: u32 = 0x4F535B;
pub const CELL: u32 = 0xB4B8BF;
pub const BRIGHT: u32 = 0xE6E8EB;
pub const GONE: u32 = 0x5E6168;

// Accent
pub const ACCENT: u32 = 0x5E6AD2;
pub const ACCENT_HOVER: u32 = 0x6B77DE;
pub const ACCENT2: u32 = 0x8B93E8;
pub const ACCENT_SOFT: u32 = 0xC9CDF5;

// States
pub const SEL: u32 = 0x15161C;
pub const NAV_ACTIVE: u32 = 0x1A1B20;
pub const HOVER: u32 = 0x16171B;
pub const CHIP_HOVER: u32 = 0x1C1D22;
pub const ITEM_SEL: u32 = 0x16171D;
pub const ITEM_HOVER: u32 = 0x15161B;
pub const SEG_ON: u32 = 0x1F2130;

// Signals
pub const GREEN: u32 = 0x62C073;
pub const GREEN_SOFT: u32 = 0x8FD19E;
pub const ORANGE: u32 = 0xF2994A;
pub const RED: u32 = 0xEB5757;
pub const RED_SOFT: u32 = 0xF2A0A0;
pub const YELLOW: u32 = 0xE2B340;
pub const PURPLE: u32 = 0xC792F9;

/// `0xRRGGBB` to a color.
pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `0xRRGGBBAA` to a color.
pub fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

static SANS: OnceLock<SharedString> = OnceLock::new();
static MONO: OnceLock<SharedString> = OnceLock::new();

pub fn sans() -> SharedString {
    SANS.get().cloned().unwrap_or_else(|| ".SystemUIFont".into())
}

pub fn mono() -> SharedString {
    MONO.get().cloned().unwrap_or_else(|| "Menlo".into())
}

/// Pick the fonts the design asks for when installed, then dress the
/// gpui-kit theme in Strata's colors so kit components match the screens.
pub fn install(cx: &mut App) {
    let names = cx.text_system().all_font_names();
    let has = |n: &str| names.iter().any(|x| x == n);
    let sans = ["Inter", "Geist"]
        .into_iter()
        .find(|n| has(n))
        .unwrap_or(".SystemUIFont");
    let mono = ["JetBrains Mono", "Geist Mono", "SF Mono", "Menlo"]
        .into_iter()
        .find(|n| has(n))
        .unwrap_or("Menlo");
    let _ = SANS.set(sans.into());
    let _ = MONO.set(mono.into());

    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_family = sans.into();
        t.mono_font_family = mono.into();
        t.font_size = px(13.);
        t.mono_font_size = px(12.);
        t.radius = px(6.);
        t.radius_lg = px(12.);
        t.shadow = false;

        let k = &mut t.colors;
        k.background = c(BG);
        k.foreground = c(TEXT);
        k.border = c(CONTROL);
        k.input = c(CONTROL);
        k.ring = c(0x6C78E6);
        k.caret = c(STRONG);
        k.selection = ca(0x5E6AD266);
        k.muted = c(HOVER);
        k.muted_foreground = c(SUBTLE);
        k.popover = c(MODAL);
        k.popover_foreground = c(TEXT);
        k.accent = c(CHIP_HOVER);
        k.accent_foreground = c(STRONG);
        k.overlay = ca(0x040506A8);

        k.primary = c(ACCENT);
        k.primary_hover = c(ACCENT_HOVER);
        k.primary_active = c(ACCENT);
        k.primary_foreground = c(0xFFFFFF);
        k.button_primary = c(ACCENT);
        k.button_primary_hover = c(ACCENT_HOVER);
        k.button_primary_active = c(ACCENT);
        k.button_primary_foreground = c(0xFFFFFF);

        k.secondary = ca(0x00000000);
        k.secondary_hover = c(CHIP_HOVER);
        k.secondary_active = c(CHIP_HOVER);
        k.secondary_foreground = c(CELL);
        k.button = ca(0x00000000);
        k.button_hover = c(CHIP_HOVER);
        k.button_active = c(CHIP_HOVER);
        k.button_foreground = c(CELL);

        k.switch = c(CONTROL);
        k.switch_thumb = c(STRONG);
        k.scrollbar = ca(0x00000000);
        k.scrollbar_thumb = ca(0xFFFFFF1F);
        k.scrollbar_thumb_hover = ca(0xFFFFFF33);
        k.link = c(ACCENT2);
        k.link_hover = c(0xB4BAF2);
        k.danger = c(RED);
        k.success = c(GREEN);
        k.warning = c(ORANGE);
    });
}

// ---------------------------------------------------------------- semantics

/// Color of an environment tag (local green, staging orange, prod red).
pub fn env_color(env: Environment) -> u32 {
    match env {
        Environment::Local => GREEN,
        Environment::Staging => ORANGE,
        Environment::Prod => RED,
    }
}

/// A color picked for a connection, as its swatch and tile tint.
pub fn connection_color(color: ConnectionColor) -> u32 {
    match color {
        ConnectionColor::Gray => MUTED,
        ConnectionColor::Red => RED,
        ConnectionColor::Orange => ORANGE,
        ConnectionColor::Yellow => YELLOW,
        ConnectionColor::Green => GREEN,
        ConnectionColor::Blue => 0x4EA7FC,
        ConnectionColor::Purple => PURPLE,
    }
}

/// Background of an agent's initials badge.
pub fn agent_tint(agent: &AgentKind) -> u32 {
    match agent {
        AgentKind::ClaudeCode => 0x5A3B2E,
        AgentKind::Codex => 0x2F4A45,
        AgentKind::Cursor => 0x3A3F6B,
        AgentKind::Other(_) => 0x4A4A4A,
    }
}

/// Color of a document source in the vector projection.
pub fn source_color(source: &str) -> u32 {
    match source {
        "faq_v1" => YELLOW,
        "faq_v2" => ACCENT2,
        "cgv_2026" => GREEN,
        _ => SUBTLE,
    }
}
