//! Small building blocks shared by every screen.
//!
//! Plain functions returning GPUI elements, styled with the Strata tokens.
//! Interactive pieces (buttons, inputs, switches, editors) come from
//! gpui-kit; what gpui-kit does not provide in the design's exact shape
//! (segmented controls, row icon buttons, dialogs) is built here.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::theme::*;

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
/// Most characters a grid or console cell lays out. Values can be
/// megabytes of text or JSON; the inspector shows them whole.
pub const CELL_PREVIEW_CHARS: usize = 200;

/// What a one-line cell shows of `value`: its first line, cut at
/// [`CELL_PREVIEW_CHARS`], with `…` when anything was left out.
pub fn cell_preview(value: &str) -> SharedString {
    let line = value.lines().next().unwrap_or_default();
    match line.char_indices().nth(CELL_PREVIEW_CHARS) {
        Some((cut, _)) => format!("{}…", &line[..cut]).into(),
        None if line.len() < value.len() => format!("{line}…").into(),
        None => SharedString::from(value.to_string()),
    }
}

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

/// Filled destructive action (gpui-kit button).
pub fn btn_danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).danger().label(label).h(px(30.)).px(px(12.))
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

/// A tooltip builder for `.tooltip(…)`.
pub fn tip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label: SharedString = label.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
}

/// A shortcut hint: `⌘K` in a thin outlined box.
pub fn kbd(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(4.))
        .border_1()
        .border_color(c(0x23252B))
        .rounded(px(4.))
        .text_size(px(10.5))
        .text_color(c(SUBTLE))
        .child(keys.into())
}

#[cfg(test)]
mod tests {
    use super::{CELL_PREVIEW_CHARS, cell_preview};

    #[test]
    fn cells_show_a_bounded_first_line() {
        assert_eq!(cell_preview("plain").as_ref(), "plain");
        assert_eq!(cell_preview("first\nsecond").as_ref(), "first…");
        let long = "é".repeat(CELL_PREVIEW_CHARS + 50);
        let shown = cell_preview(&long);
        assert_eq!(shown.chars().count(), CELL_PREVIEW_CHARS + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(cell_preview(&"x".repeat(CELL_PREVIEW_CHARS)).len(), CELL_PREVIEW_CHARS);
    }
}
