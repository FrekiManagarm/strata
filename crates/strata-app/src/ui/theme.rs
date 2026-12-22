//! Strata design tokens, taken from the "Instrument" screens of the design
//! canvas: a light body, white modules, black selected segments and a single
//! orange accent.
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
/// Window body, behind the modules.
pub const BG: u32 = 0xE7E7E3;
/// White modules (panes, cards, dialogs).
pub const PANEL: u32 = 0xFFFFFF;
pub const MODAL: u32 = 0xFFFFFF;
/// Soft fill of buttons, fields and segmented groups inside a module.
pub const WELL: u32 = 0xF4F4F0;
/// Row hover and module footers.
pub const SHEET: u32 = 0xFAFAF7;
/// Selected segments and primary dark blocks.
pub const INK: u32 = 0x111111;
/// Dark SQL panels and their text.
pub const CODE_BG: u32 = 0x161615;
pub const CODE_TEXT: u32 = 0xE8E8E3;

// Lines
/// The 1px ring around modules.
pub const BORDER: u32 = 0xDADAD5;
pub const DIVIDER: u32 = 0xEFEFEB;
pub const ROWLINE: u32 = 0xEFEFEB;
pub const LINE: u32 = 0xE2E2DD;
pub const CONTROL: u32 = 0xD2D2CC;
pub const HAIR: u32 = 0xF2F2EE;

// Key caps
pub const KEY_BG: u32 = 0xEDEDE9;
pub const KEY_EDGE: u32 = 0xCFCFC9;

// Text
pub const TEXT: u32 = 0x2B2B28;
pub const STRONG: u32 = 0x111111;
pub const MUTED: u32 = 0x55554F;
pub const SUBTLE: u32 = 0x7A7A73;
/// Small captions on the header band or beside form fields (4.5:1).
pub const CAPTION: u32 = 0x5F5F59;
pub const DIM: u32 = 0x8A8A83;
pub const FAINT: u32 = 0x9A9A94;
pub const CELL: u32 = 0x2B2B28;
pub const BRIGHT: u32 = 0x111111;
pub const GONE: u32 = 0xB5B5AF;

// Accent
pub const ACCENT: u32 = 0xFF4F00;
pub const ACCENT_HOVER: u32 = 0xE84800;
/// Accent as text on white (links, keywords, counts).
pub const ACCENT2: u32 = 0xB83A00;
/// Text of drafted values.
pub const ACCENT_SOFT: u32 = 0xC2410C;
/// Accent fill behind drafted cells and drop targets (alpha).
pub const ACCENT_WASH: u32 = 0xFF4F0014;
/// Fill of a drafted field.
pub const DRAFT_BG: u32 = 0xFFF4EE;
/// Accent outline of drafted fields and focused targets (alpha).
pub const ACCENT_EDGE: u32 = 0xFF4F0080;

// States
pub const SEL: u32 = 0xF2F2EE;
pub const NAV_ACTIVE: u32 = 0xEDEDE9;
pub const HOVER: u32 = 0xF2F2EE;
pub const CHIP_HOVER: u32 = 0xEDEDE9;
pub const ITEM_SEL: u32 = 0xEDEDE9;
pub const ITEM_HOVER: u32 = 0xF4F4F0;
/// Background of the selected option of a segmented control (text is white).
pub const SEG_ON: u32 = INK;

// Signals
pub const GREEN: u32 = 0x2E9E5B;
pub const GREEN_SOFT: u32 = 0x1F7A45;
pub const ORANGE: u32 = 0xD9822B;
pub const RED: u32 = 0xE5352B;
pub const RED_SOFT: u32 = 0xC52A20;
pub const YELLOW: u32 = 0xA3530A;
pub const PURPLE: u32 = 0x7C3AED;
/// Diff text: value removed, value added.
pub const DIFF_OLD: u32 = 0x9A2417;
pub const DIFF_NEW: u32 = 0x146C3B;
/// Error and success boxes (alpha fills and outlines).
pub const RED_WASH: u32 = 0xE5352B14;
pub const RED_EDGE: u32 = 0xE5352B59;
pub const GREEN_WASH: u32 = 0x2E9E5B14;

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

/// Pick the fonts the design asks for (system sans, SF Mono), then dress the
/// gpui-kit theme in Strata's colors so kit components match the screens.
pub fn install(cx: &mut App) {
    let names = cx.text_system().all_font_names();
    let has = |n: &str| names.iter().any(|x| x == n);
    let sans = ".SystemUIFont";
    let mono = ["SF Mono", "JetBrains Mono", "Menlo"]
        .into_iter()
        .find(|n| has(n))
        .unwrap_or("Menlo");
    let _ = SANS.set(sans.into());
    let _ = MONO.set(mono.into());

    Theme::change(ThemeMode::Light, None, cx);
    Theme::update(cx, |t| {
        t.font_family = sans.into();
        t.mono_font_family = mono.into();
        t.font_size = px(13.);
        t.mono_font_size = px(12.);
        t.radius = px(9.);
        t.radius_lg = px(16.);
        t.shadow = false;

        let k = &mut t.colors;
        k.background = c(PANEL);
        k.foreground = c(STRONG);
        k.border = c(CONTROL);
        k.input = c(LINE);
        k.ring = c(ACCENT);
        // Seen on white fields and on the black URL fields alike.
        k.caret = c(ACCENT);
        k.selection = ca(0xFF4F0033);
        k.muted = c(WELL);
        k.muted_foreground = c(SUBTLE);
        k.popover = c(MODAL);
        k.popover_foreground = c(STRONG);
        k.accent = c(HOVER);
        k.accent_foreground = c(STRONG);
        k.overlay = ca(0x28282447);
        k.list_active = c(INK);
        k.list_active_border = c(INK);
        k.list_hover = c(HOVER);

        k.primary = c(ACCENT);
        k.primary_hover = c(ACCENT_HOVER);
        k.primary_active = c(ACCENT_HOVER);
        k.primary_foreground = c(0xFFFFFF);
        k.button_primary = c(ACCENT);
        k.button_primary_hover = c(ACCENT_HOVER);
        k.button_primary_active = c(ACCENT_HOVER);
        k.button_primary_foreground = c(0xFFFFFF);

        k.secondary = c(PANEL);
        k.secondary_hover = c(WELL);
        k.secondary_active = c(WELL);
        k.secondary_foreground = c(STRONG);
        k.button = c(PANEL);
        k.button_hover = c(WELL);
        k.button_active = c(WELL);
        k.button_foreground = c(STRONG);

        k.switch = c(CONTROL);
        k.switch_thumb = c(0xFFFFFF);
        k.scrollbar = ca(0x00000000);
        k.scrollbar_thumb = ca(0x0000002E);
        k.scrollbar_thumb_hover = ca(0x00000052);
        k.link = c(ACCENT2);
        k.link_hover = c(ACCENT);
        k.danger = c(RED);
        k.success = c(GREEN);
        k.warning = c(ORANGE);
    });
}

// ---------------------------------------------------------------- semantics

/// Color of an environment LED (local green, staging orange, prod red).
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
        ConnectionColor::Gray => DIM,
        ConnectionColor::Red => RED,
        ConnectionColor::Orange => ORANGE,
        ConnectionColor::Yellow => 0xC9A227,
        ConnectionColor::Green => GREEN,
        ConnectionColor::Blue => 0x2563EB,
        ConnectionColor::Purple => PURPLE,
    }
}

/// Background of an agent's initials badge.
pub fn agent_tint(agent: &AgentKind) -> u32 {
    match agent {
        AgentKind::ClaudeCode => 0xF3D9CB,
        AgentKind::Codex => 0xD3E6DD,
        AgentKind::Cursor => 0xDADCF0,
        AgentKind::Other(_) => 0xE4E4E7,
    }
}

/// The agent's logo (asset path) and its color, when Strata has one.
/// Codex and other agents show their initials instead.
pub fn agent_logo(agent: &AgentKind) -> Option<(&'static str, u32)> {
    match agent {
        AgentKind::ClaudeCode => Some(("agents/claude.svg", 0xD97757)),
        AgentKind::Cursor => Some(("agents/cursor.svg", 0x18181B)),
        AgentKind::Codex | AgentKind::Other(_) => None,
    }
}

/// Color of a document source in the vector projection.
pub fn source_color(source: &str) -> u32 {
    match source {
        "faq_v1" => ORANGE,
        "faq_v2" => 0x2563EB,
        "cgv_2026" => GREEN,
        _ => FAINT,
    }
}
