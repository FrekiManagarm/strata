//! Small building blocks shared by every screen.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::theme::*;

pub fn icon(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name).size(px(size)).text_color(c(color))
}

/// The three stacked bars of the Strata mark.
pub fn logo(size: f32) -> Div {
    let u = size / 24.;
    let bar = |w: f32, color: u32| {
        div()
            .w(px(w * u))
            .h(px(4. * u))
            .rounded(px(1.5 * u))
            .bg(c(color))
    };
    div()
        .size(px(size))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2. * u))
        .pl(px(3. * u))
        .child(bar(18., STRONG))
        .child(bar(13., ACCENT2))
        .child(bar(8., 0x3A3D4A))
}

/// A mono text span.
pub fn mono_text(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(mono())
        .text_size(px(size))
        .text_color(c(color))
        .child(text.into())
}

pub fn text(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div().text_size(px(size)).text_color(c(color)).child(text.into())
}

/// Outlined secondary action (gpui-kit button).
pub fn btn(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).outline().label(label).h(px(30.)).px(px(10.))
}

/// Filled main action (gpui-kit button).
pub fn btn_primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).primary().label(label).h(px(30.)).px(px(12.))
}

/// Borderless small action, for status bars.
pub fn btn_ghost(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).ghost().xsmall().label(label)
}

/// 28px square icon button.
pub fn icon_btn(id: impl Into<ElementId>, name: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .text_color(c(MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
        .child(Icon::new(name).size(px(14.)))
}

/// 28px square icon button around a caller-built icon (e.g. rotated).
pub fn icon_btn_custom(id: impl Into<ElementId>, icon: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .text_color(c(MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
        .child(icon)
}

/// 24px icon button used inside rows; `danger` turns red on hover.
pub fn row_icon_btn(id: impl Into<ElementId>, name: IconName, danger: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .text_color(c(SUBTLE))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(c(CHIP_HOVER))
                .text_color(c(if danger { RED } else { STRONG }))
        })
        .child(Icon::new(name).size(px(13.)))
}

/// One option of a segmented control.
pub fn seg(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(22.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .bg(if on { c(SEG_ON) } else { ca(0) })
        .text_color(c(if on { STRONG } else { MUTED }))
        .when(!on, |d| d.hover(|s| s.text_color(c(STRONG))))
        .child(label.into())
}

pub fn seg_group() -> Div {
    div()
        .flex()
        .p(px(2.))
        .border_1()
        .border_color(c(LINE))
        .rounded(px(6.))
        .bg(c(BG))
}

/// The 52px header strip at the top of every main pane.
pub fn pane_header() -> Div {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .min_h(px(52.))
        .px(px(20.))
        .py(px(8.))
        .border_b_1()
        .border_color(c(DIVIDER))
}

/// A bordered code block.
pub fn code_block() -> Div {
    div()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(6.))
        .bg(c(BG))
        .border_1()
        .border_color(c(DIVIDER))
        .font_family(mono())
        .text_size(px(11.5))
        .line_height(px(19.5))
        .text_color(c(CELL))
}

/// Dimmed full-window backdrop for dialogs.
pub fn backdrop(id: impl Into<ElementId>, alpha: u32) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(ca(0x04050600 | alpha))
}

/// A dialog card.
pub fn dialog(max_w: f32) -> Div {
    div()
        .w_full()
        .max_w(px(max_w))
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border_1()
        .border_color(c(LINE))
        .bg(c(MODAL))
        .shadow_2xl()
}

/// Note shown in green, red, or neutral boxes.
pub fn notice(bg: u32, border: Option<u32>) -> Div {
    let d = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(8.))
        .bg(ca(bg));
    match border {
        Some(b) => d.border_1().border_color(ca(b)),
        None => d,
    }
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "ORDER", "BY", "LIMIT", "AND", "OR", "IN", "IS", "NULL", "NOT",
    "UPDATE", "SET", "DELETE", "INSERT", "INTO", "BEGIN", "COMMIT", "GROUP", "AS", "ASC", "DESC",
    "LIKE", "NULLS", "FIRST", "FILTER",
];

/// SQL with keywords tinted in the accent color.
pub fn sql_text(sql: impl Into<SharedString>) -> StyledText {
    let sql: SharedString = sql.into();
    let mut ranges: Vec<(Range<usize>, HighlightStyle)> = vec![];
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' {
            in_str = !in_str;
            i += 1;
            continue;
        }
        if !in_str && b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &sql[start..i];
            let prev_dot = start > 0 && bytes[start - 1] == b'.';
            if !prev_dot && SQL_KEYWORDS.contains(&word) {
                ranges.push((
                    start..i,
                    HighlightStyle {
                        color: Some(c(ACCENT2)),
                        ..Default::default()
                    },
                ));
            }
            continue;
        }
        i += 1;
    }
    StyledText::new(sql).with_highlights(ranges)
}
