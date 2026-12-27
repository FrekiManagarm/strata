//! Small building blocks shared by every screen.
//!
//! Plain functions returning GPUI elements, styled with the Strata tokens.
//! Interactive pieces (buttons, inputs, switches, editors) come from
//! gpui-kit; what gpui-kit does not provide in the design's exact shape
//! (segmented controls, row icon buttons, dialogs) is built here.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::theme::*;

/// Height of the bars that top a pane: the window toolbar and the headers
/// under it line up across panes.
pub const BAR_H: f32 = 44.;
/// Between two panes, and around them.
pub const GAP: f32 = 8.;
/// Side padding of a pane's content.
pub const PAD: f32 = 16.;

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
        .child(bar(13., BRAND))
        .child(bar(8., FAINT))
}

/// A quiet label over a list, a group of fields or a field.
pub fn lab(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(SUBTLE))
        .child(text.into())
}

/// A screen's title followed by its caption, on one line.
pub fn screen_title(caption: impl Into<SharedString>, title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .min_w_0()
        .child(heading(title, 14.).flex_none())
        .child(text(caption, 12.5, SUBTLE).min_w_0().truncate())
}

/// A semibold title.
pub fn heading(title: impl Into<SharedString>, size: f32) -> Div {
    text(title, size, STRONG).font_weight(FontWeight::SEMIBOLD)
}

/// A pane: a white rounded sheet on the window's ground. GPUI clips
/// children to a rectangle, so a filled bar at its bottom needs
/// [`PANE_CORNER`].
pub fn pane() -> Div {
    div()
        .flex()
        .flex_col()
        .bg(c(PANEL))
        .rounded(px(14.))
        .border_1()
        .border_color(c(BORDER))
        .shadow_xs()
        .overflow_hidden()
}

/// Radius of what fills a corner of a [`pane`].
pub const PANE_CORNER: f32 = 13.;

/// Let `el` settle in: a short fade with a small rise. It plays when the
/// element first shows up under `id`.
pub fn appear<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>) -> impl IntoElement {
    el.with_animation(id, Animation::new(Duration::from_millis(170)).with_easing(ease_out_quint()), |el, t| {
        el.relative().top(px(-5. * (1. - t))).opacity(0.05 + 0.95 * t)
    })
}

/// A bordered block inside a pane.
pub fn card() -> Div {
    div().bg(c(PANEL)).rounded(px(12.)).border_1().border_color(c(BORDER)).overflow_hidden()
}

/// A status dot.
pub fn led(color: u32, size: f32) -> Div {
    div().flex_none().size(px(size)).rounded_full().bg(c(color))
}

/// A short status word on a tint of its color.
pub fn tag(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .px(px(7.))
        .rounded(px(7.))
        .bg(ca(color << 8 | 0x17))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(color))
        .child(label.into())
}

/// `1 row`, `3 rows`.
pub fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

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

/// Data, SQL or an identifier.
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

/// The shape every button shares.
fn shaped(button: Button, label: SharedString) -> Button {
    titled(button, label, 12.5).h(px(30.)).px(px(13.)).rounded(px(8.)).font_weight(FontWeight::MEDIUM)
}

/// Name a button. The kit sizes its own labels from the window's text size,
/// one step too small here, so the label is drawn as a child.
fn titled(button: Button, label: SharedString, size: f32) -> Button {
    button.accessibility_label(label.clone()).child(div().text_size(px(size)).child(label))
}

/// A one-line field of the given height. The kit's own `Input::h` only
/// applies to fields of several lines.
pub fn input_h(input: Input, height: f32) -> Input {
    Styled::h(input, px(height))
}

/// Outlined secondary action (gpui-kit button).
pub fn btn(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    shaped(Button::new(id).outline(), label.into())
}

/// Filled main action (gpui-kit button), in the accent.
pub fn btn_primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    shaped(Button::new(id).primary(), label.into())
}

/// Filled destructive action (gpui-kit button).
pub fn btn_danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    shaped(Button::new(id).danger(), label.into())
}

/// Borderless action, for status bars and beside a main one.
pub fn btn_ghost(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    titled(Button::new(id).ghost(), label.into(), 12.5).h(px(26.)).px(px(8.)).rounded(px(8.))
}

/// A 26px button of a pane's footer, filled when it is the `main` one. A
/// plain element: UI tests can observe and click it.
pub fn small_btn(id: impl Into<ElementId>, label: impl Into<SharedString>, main: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .map(|d| {
            if main {
                d.border_color(c(ACCENT)).bg(c(ACCENT)).text_color(c(0xFFFFFF)).hover(|s| s.bg(c(ACCENT_HOVER)))
            } else {
                d.border_color(c(CONTROL)).bg(c(PANEL)).text_color(c(TEXT)).hover(|s| s.bg(c(HOVER)))
            }
        })
        .child(label.into())
}

/// 28px icon button of the toolbars.
pub fn icon_btn(id: impl Into<ElementId>, name: IconName) -> Stateful<Div> {
    icon_toggle(id, name, false)
}

/// An icon button that stays lit while `on`.
pub fn icon_toggle(id: impl Into<ElementId>, name: IconName, on: bool) -> Stateful<Div> {
    icon_box(id, on).child(Icon::new(name).size(px(15.)))
}

/// An icon button without its icon, for one that is animated.
pub fn icon_box(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(on, |d| d.bg(c(CHIP_HOVER)))
        .text_color(c(if on { STRONG } else { MUTED }))
        .cursor_pointer()
        .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
}

/// 22px icon button used inside rows; `danger` turns red on hover.
pub fn row_icon_btn(id: impl Into<ElementId>, name: IconName, danger: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .text_color(c(SUBTLE))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(c(CHIP_HOVER))
                .text_color(c(if danger { RED } else { STRONG }))
        })
        .child(Icon::new(name).size(px(13.)))
}

/// One option of a segmented control: raised when on.
pub fn seg(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    seg_box(id, on).child(label.into())
}

/// A segment without its label, for one that starts with something else.
pub fn seg_box(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .border_1()
        .border_color(ca(if on { 0x1A19170F } else { 0 }))
        .when(on, |d| d.bg(c(PANEL)).shadow_sm())
        .text_color(c(if on { STRONG } else { MUTED }))
        .when(!on, |d| d.hover(|s| s.text_color(c(STRONG))))
}

pub fn seg_group() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(1.))
        .p(px(3.))
        .rounded(px(10.))
        .bg(c(CHIP_HOVER))
}

/// The header strip at the top of a main pane.
pub fn pane_header() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(BAR_H))
        .px(px(PAD))
        .border_b_1()
        .border_color(c(DIVIDER))
}

/// The thin bar at the bottom of a pane.
pub fn status_bar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(32.))
        .px(px(PAD))
        .text_size(px(11.5))
        .text_color(c(SUBTLE))
}

/// The bar at the bottom of a pane that holds its actions.
pub fn action_bar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .min_h(px(48.))
        .px(px(PAD))
        .py(px(8.))
        .border_t_1()
        .border_color(c(DIVIDER))
}

/// A panel of read-only SQL.
pub fn code_block() -> Div {
    div()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(c(SHEET))
        .font_family(mono())
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(c(TEXT))
}

/// Full-window veil for dialogs. `alpha` (0–255) is capped at 24%: the
/// screen behind stays readable.
pub fn backdrop(id: impl Into<ElementId>, alpha: u32) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(ca(0x17171A00 | alpha.min(0x3D)))
}

/// A dialog card.
pub fn dialog(max_w: f32) -> Div {
    div()
        .w_full()
        .max_w(px(max_w))
        .flex()
        .flex_col()
        .rounded(px(16.))
        .border_1()
        .border_color(ca(0x17171A1F))
        .bg(c(MODAL))
        .overflow_hidden()
        .shadow_2xl()
}

/// A small floating panel: menus and pickers.
pub fn popover() -> Div {
    div()
        .occlude()
        .p(px(4.))
        .border_1()
        .border_color(ca(0x17171A1F))
        .rounded(px(12.))
        .bg(c(MODAL))
        .shadow_lg()
}

/// A line of a menu or picker. `on` ticks it.
pub fn menu_row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .w_full()
        .h(px(28.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(c(TEXT))
        .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
        .child(
            div()
                .w(px(14.))
                .flex_none()
                .when(on, |d| d.child(icon(IconName::Check, 13., STRONG))),
        )
}

/// Note shown in green, red, or neutral boxes.
pub fn notice(bg: u32, border: Option<u32>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(ca(bg))
        .border_1()
        .border_color(ca(border.unwrap_or(0)))
}

/// What an empty screen or list says: what's missing, then what to do.
pub fn empty_state(name: IconName, title: impl Into<SharedString>, hint: impl Into<SharedString>) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .child(icon(name, 24., FAINT).mb(px(8.)))
        .child(heading(title, 14.))
        .child(text(hint, 13., SUBTLE).max_w(px(420.)).text_center().line_height(rems(1.5)))
}

/// A tooltip builder for `.tooltip(…)`.
pub fn tip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label: SharedString = label.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
}

/// A shortcut hint, as menus write them: `⌘K`.
pub fn kbd(keys: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(11.5)).text_color(c(DIM)).child(keys.into())
}

#[cfg(test)]
mod tests {
    use super::{CELL_PREVIEW_CHARS, cell_preview, plural};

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

    #[test]
    fn counts_read_as_words() {
        assert_eq!(plural(1, "row"), "1 row");
        assert_eq!(plural(0, "row"), "0 rows");
        assert_eq!(plural(3, "change"), "3 changes");
    }
}
