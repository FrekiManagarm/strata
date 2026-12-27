//! Strata design tokens: white rounded panes resting on a warm light
//! ground, soft fills instead of lines inside them, and one orange accent
//! kept for the main action, drafts and focus.
//!
//! Text is set in the system font; the monospace one is for data, SQL and
//! identifiers inside them.
//!
//! Colors are `0xRRGGBB` constants turned into GPUI colors with [`c`] (or
//! [`ca`] for `0xRRGGBBAA`). Semantic helpers at the bottom map domain values
//! (environments, agents, sources) to colors so that mapping lives in one place.

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::component::highlighter::{HighlightTheme, SyntaxColors};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

use strata_core::agent::AgentKind;
use strata_core::connection::{ConnectionColor, Environment};

// Surfaces
/// The window's ground: the sidebar, the toolbar, the gaps between panes.
pub const BG: u32 = 0xEFEFED;
/// Panes, cards, dialogs.
pub const PANEL: u32 = 0xFFFFFF;
pub const MODAL: u32 = 0xFFFFFF;
/// Soft fill of fields and segmented groups inside a pane.
pub const WELL: u32 = 0xF5F5F3;
/// The faintest fill: read-only values, code, plots.
pub const SHEET: u32 = 0xFAFAF9;

// Lines
/// Between panes and around cards.
pub const BORDER: u32 = 0xE2E2DF;
pub const DIVIDER: u32 = 0xEDEDEA;
pub const ROWLINE: u32 = 0xF3F3F1;
pub const LINE: u32 = 0xDDDDD9;
/// Outline of fields and buttons.
pub const CONTROL: u32 = 0xD1D1CC;

// Text
pub const TEXT: u32 = 0x2C2B28;
pub const STRONG: u32 = 0x1A1917;
pub const MUTED: u32 = 0x54544F;
pub const SUBTLE: u32 = 0x6A6A64;
pub const DIM: u32 = 0x7F7F79;
pub const FAINT: u32 = 0x9C9C96;
pub const CELL: u32 = 0x2C2B28;
pub const BRIGHT: u32 = 0x1A1917;
pub const GONE: u32 = 0xAEAEA8;

// Accent
/// The mark's orange. Too light under white text: fills use [`ACCENT`].
pub const BRAND: u32 = 0xFF4F00;
pub const ACCENT: u32 = 0xD64100;
pub const ACCENT_HOVER: u32 = 0xBF3A00;
/// Outline of the focused field.
pub const FOCUS: u32 = 0xE8703A;
/// Accent as text on white (links, counts).
pub const ACCENT2: u32 = 0xB83A00;
/// Text of drafted values.
pub const ACCENT_SOFT: u32 = 0xB83A00;
/// Accent fill behind drafted cells and drop targets (alpha).
pub const ACCENT_WASH: u32 = 0xFF4F0014;
/// Fill of a drafted field, and of the bar that announces drafts.
pub const DRAFT_BG: u32 = 0xFFF6F1;
/// Accent outline of drafted fields and focused targets (alpha).
pub const ACCENT_EDGE: u32 = 0xFF4F0066;

// States
/// The selected row of a grid.
pub const SEL: u32 = 0xF2F2F0;
/// The selected line of the sidebar: raised off the [`BG`].
pub const NAV_ACTIVE: u32 = 0xFFFFFF;
pub const NAV_HOVER: u32 = 0xE6E6E3;
pub const HOVER: u32 = 0xF4F4F2;
pub const CHIP_HOVER: u32 = 0xE8E8E5;
pub const ITEM_SEL: u32 = 0xF1F1EE;
pub const ITEM_HOVER: u32 = 0xF7F7F5;

// Signals
pub const GREEN: u32 = 0x2E9E5B;
pub const GREEN_SOFT: u32 = 0x1F7A45;
pub const ORANGE: u32 = 0xD9822B;
pub const RED: u32 = 0xD9352B;
pub const RED_SOFT: u32 = 0xB9281F;
pub const YELLOW: u32 = 0x96520A;
pub const PURPLE: u32 = 0x6D4BC3;
/// Diff text: value removed, value added.
pub const DIFF_OLD: u32 = 0x9A2417;
pub const DIFF_NEW: u32 = 0x146C3B;
/// Error and success boxes (alpha fills and outlines).
pub const RED_WASH: u32 = 0xD9352B0F;
pub const RED_EDGE: u32 = 0xD9352B40;
pub const GREEN_WASH: u32 = 0x2E9E5B14;
pub const GREEN_EDGE: u32 = 0x2E9E5B40;

// SQL
pub const SQL_KEYWORD: u32 = 0x9B2393;
pub const SQL_STRING: u32 = 0x1F7A45;
pub const SQL_NUMBER: u32 = 0x1C4FC4;
pub const SQL_COMMENT: u32 = 0x7A7A84;

/// `0xRRGGBB` to a color.
pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `0xRRGGBBAA` to a color.
pub fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

/// Geist Mono (OFL, `assets/fonts/OFL.txt`), without its ligatures: SQL and
/// data read exactly as stored.
const FONTS: [&[u8]; 3] = [
    include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-SemiBold.ttf"),
];

pub fn sans() -> SharedString {
    ".SystemUIFont".into()
}

pub fn mono() -> SharedString {
    "Geist Mono".into()
}

/// Colors of the SQL editor, the same as [`super::sql_text`].
fn syntax() -> SyntaxColors {
    let color = |hex: u32| serde_json::json!({ "color": format!("#{hex:06X}") });
    let colors = serde_json::json!({
        "keyword": color(SQL_KEYWORD),
        "string": color(SQL_STRING),
        "number": color(SQL_NUMBER),
        "boolean": color(SQL_NUMBER),
        "comment": color(SQL_COMMENT),
    });
    serde_json::from_value(colors).unwrap_or_default()
}

/// Load the fonts, then dress the gpui-kit theme in Strata's colors so kit
/// components match the screens.
pub fn install(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(FONTS.map(Cow::Borrowed).to_vec()) {
        eprintln!("strata: could not load its fonts: {e:#}");
    }
    Theme::change(ThemeMode::Light, None, cx);
    Theme::update(cx, |t| {
        t.font_family = sans();
        t.mono_font_family = mono();
        t.font_size = px(13.);
        t.mono_font_size = px(12.);
        t.radius = px(8.);
        t.radius_lg = px(14.);
        t.shadow = false;

        let mut highlight = HighlightTheme::clone(&t.highlight_theme);
        highlight.style.syntax = syntax();
        highlight.style.editor_line_number = Some(c(FAINT));
        highlight.style.editor_active_line_number = Some(c(MUTED));
        highlight.style.editor_active_line = Some(c(SHEET));
        t.highlight_theme = Arc::new(highlight);

        let k = &mut t.colors;
        k.background = c(PANEL);
        k.foreground = c(STRONG);
        k.border = c(LINE);
        k.input = c(LINE);
        k.ring = c(FOCUS);
        k.caret = c(ACCENT);
        k.selection = ca(0xFF4F0033);
        k.muted = c(WELL);
        k.muted_foreground = c(SUBTLE);
        k.popover = c(MODAL);
        k.popover_foreground = c(STRONG);
        k.accent = c(HOVER);
        k.accent_foreground = c(STRONG);
        k.overlay = ca(0x17171A3D);
        k.list_active = c(ITEM_SEL);
        k.list_active_border = c(ITEM_SEL);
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
        k.secondary_hover = c(HOVER);
        k.secondary_active = c(WELL);
        k.secondary_foreground = c(STRONG);
        k.button = c(PANEL);
        k.button_hover = c(HOVER);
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
        k.danger_foreground = c(0xFFFFFF);
        k.button_danger = c(RED);
        k.button_danger_hover = c(RED_SOFT);
        k.button_danger_active = c(RED_SOFT);
        k.button_danger_foreground = c(0xFFFFFF);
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
