//! The data grid: a sortable header and one line per row, with drafts shown
//! in place (edited cells tinted and underlined, deleted rows struck through).

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::DataView;
use super::lens::Popup;
use strata_core::table::{Column, ColumnKind};
use crate::ui::*;

/// Width of the row-number gutter.
const GUTTER_W: f32 = 52.;
/// Width of the trailing edit / delete buttons.
const ACTIONS_W: f32 = 64.;

/// Grid width of a column. Fixed per kind: GPUI has no auto table layout,
/// and fixed widths keep the header aligned with the cells.
pub(super) fn column_width(col: &Column) -> f32 {
    match col.kind {
        ColumnKind::Number if col.primary_key => 96.,
        ColumnKind::Number => 116.,
        ColumnKind::Enum(_) => 104.,
        ColumnKind::Timestamp => 236.,
        ColumnKind::Json => 220.,
        ColumnKind::Text if col.unique => 200.,
        ColumnKind::Text => 150.,
    }
}

impl DataView {
    pub(super) fn render_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.as_ref().expect("grid rendered without data");
        let columns = &data.columns;
        let total_w = GUTTER_W + columns.iter().map(column_width).sum::<f32>() + ACTIONS_W;

        let header = div()
            .flex()
            .h(px(28.))
            .bg(c(PANEL))
            .border_b(px(1.5))
            .border_color(c(INK))
            .font_family(mono())
            .text_size(px(12.))
            .child(
                div()
                    .w(px(GUTTER_W))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(10.))
                    .text_color(c(FAINT))
                    .child("#"),
            )
            .children(columns.iter().enumerate().map(|(i, col)| {
                let sorted = self.sort.as_ref().filter(|s| s.column == col.name);
                let filtered = self.column_filter(&col.name);
                let open = self.popup == Some(Popup::Filter(i));
                let clicked = col.clone();
                // Popovers of the last columns open leftwards, inside the window.
                let rightmost = i + 3 > columns.len();
                div()
                    .relative()
                    .w(px(column_width(col)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(14.))
                    .pr(px(6.))
                    .bg(if open { c(WELL) } else { c(PANEL) })
                    .when(filtered.is_some(), |d| d.border_b_1().border_color(ca(ACCENT_EDGE)))
                    .child(
                        div()
                            .id(SharedString::from(format!("th-{}", col.name)))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .when(col.is_number(), |d| d.justify_end())
                            .gap(px(6.))
                            .overflow_hidden()
                            .when(!col.is_json(), |d| d.cursor_pointer())
                            .text_color(c(if filtered.is_some() {
                                ACCENT_SOFT
                            } else if sorted.is_some() {
                                STRONG
                            } else {
                                CELL
                            }))
                            .hover(|s| s.text_color(c(STRONG)))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(col.name.clone())
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(10.5))
                                    .text_color(c(FAINT))
                                    .child(col.ty.clone()),
                            )
                            .children(sorted.map(|s| if s.descending { "↓" } else { "↑" }))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(&clicked, cx)))
                            .test_support(),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("filter-{}", col.name)))
                            .size(px(22.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_color(c(if filtered.is_some() { ACCENT2 } else if open { STRONG } else { DIM }))
                            .bg(if open { c(CHIP_HOVER) } else { ca(0) })
                            .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
                            .tooltip(tip(match filtered {
                                Some(f) => format!("Filtered: {}", f.sql()),
                                None => "Filter".into(),
                            }))
                            .child(Icon::new(IconName::Funnel).size(px(12.)))
                            .on_click(cx.listener(move |this, _, window, cx| this.toggle_column_filter(i, window, cx)))
                            .test_support(),
                    )
                    .children(self.render_filter_popover(i, cx).map(|panel| {
                        let corner = if rightmost { Anchor::TopRight } else { Anchor::TopLeft };
                        let holder = div().absolute().top(px(40.));
                        let holder = if rightmost { holder.right(px(6.)) } else { holder.left(px(6.)) };
                        holder.child(
                            deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(1),
                        )
                    }))
            }))
            .child(div().w(px(ACTIONS_W)).flex_none());

        let row_count = data.rows.len();
        let empty = row_count == 0;
        // Horizontal scroll on the outside, vertical inside the list: only
        // the rows on screen are built, however many pages are loaded.
        div()
            .id("grid")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scrollbar()
            .child(
                div()
                    .w(px(total_w))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(20.))
                                .py(px(40.))
                                .text_color(c(MUTED))
                                .child("No rows for this WHERE. Remove a filter to widen it."),
                        )
                    })
                    .when(!empty, |d| {
                        d.child(
                            div().id("grid-viewport").test_support().flex_1().min_h_0().vertical_scrollbar(&self.grid_scroll).child(
                                lock_to_own_axis(
                                    uniform_list(
                                        "grid-rows",
                                        row_count,
                                        cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                                            this.load_more_if_needed(range.end, cx);
                                            range.map(|i| this.render_row(i, cx)).collect::<Vec<_>>()
                                        }),
                                    )
                                    .size_full()
                                    .track_scroll(&self.grid_scroll),
                                ),
                            ),
                        )
                    }),
            )
    }

    /// Row `i` of the loaded rows, with its drafts overlaid.
    // `use<>`: the row owns its data and borrows neither `self` nor `cx`
    // (edition 2024 would otherwise assume it captures both).
    fn render_row(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.data.as_ref().expect("row rendered without data");
        let columns = &data.columns;
        let stored = &data.rows[i];
        let key = data.key_at(i);
        let editable = data.read_only_reason().is_none();
        let is_selected = self.selected.as_deref() == Some(&key);
        let deleted = self.changes.is_deleted(&key);
        // Only a row with drafts needs its own copy.
        let mut drafted = None;
        let edited = if self.changes.is_edited(&key) {
            let mut row = stored.clone();
            let edited = self.changes.apply_to(&key, &mut row, columns);
            drafted = Some(row);
            edited
        } else {
            vec![]
        };
        let row = drafted.as_ref().unwrap_or(stored);

        // Left accent: red for a pending delete, accent for an edit.
        let mark = if deleted {
            Some(RED)
        } else if !edited.is_empty() {
            Some(ACCENT2)
        } else {
            None
        };
        let group: SharedString = format!("row-{key}").into();

        let cells = columns.iter().enumerate().map(|(ci, col)| {
            let is_edited = edited.contains(&ci) && !deleted;
            let (value, base_color, is_null) = match &row.values[ci] {
                None => (SharedString::from("NULL"), FAINT, true),
                Some(v) => {
                    let color = if col.is_json() {
                        MUTED
                    } else if col.primary_key || col.unique {
                        BRIGHT
                    } else {
                        CELL
                    };
                    (cell_preview(v), color, false)
                }
            };
            let color = if deleted {
                GONE
            } else if is_edited {
                ACCENT_SOFT
            } else {
                base_color
            };
            div()
                .w(px(column_width(col)))
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .when(col.is_number(), |d| d.justify_end())
                .px(px(14.))
                .overflow_hidden()
                .border_b_1()
                .border_color(c(ROWLINE))
                .when(is_edited, |d| d.bg(ca(ACCENT_WASH)))
                .text_color(c(color))
                .child(
                    div()
                        .truncate()
                        .when(is_null, |d| d.italic())
                        .when(deleted, |d| d.line_through())
                        .when(is_edited, |d| d.underline())
                        .child(value),
                )
        });

        // Edit / delete (or restore) buttons, revealed on row hover.
        let actions = {
            let (k1, k2) = (key.clone(), key.clone());
            let base = div()
                .w(px(ACTIONS_W))
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .gap(px(2.))
                .px(px(8.))
                .border_b_1()
                .border_color(c(ROWLINE))
                .opacity(0.)
                .group_hover(group.clone(), |s| s.opacity(1.));
            if !editable {
                base
            } else if deleted {
                base.child(
                    row_icon_btn(SharedString::from(format!("restore-{key}")), IconName::Undo2, false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_delete(&k1, cx);
                        }),
                    )
                    .test_support(),
                )
            } else {
                base.child(
                    row_icon_btn(SharedString::from(format!("edit-{key}")), IconName::Pencil, false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.select(k1.clone(), cx);
                            this.start_edit(window, cx);
                        }),
                    )
                    .test_support(),
                )
                .child(
                    row_icon_btn(SharedString::from(format!("del-{key}")), IconName::Trash, true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_delete(&k2, cx);
                        }),
                    )
                    .test_support(),
                )
            }
        };

        let clicked = key.clone();
        div()
            .id(SharedString::from(format!("r-{key}")))
            .group(group)
            .flex()
            .h(px(26.))
            .bg(if is_selected { c(SEL) } else { ca(0) })
            .cursor_pointer()
            .when(!is_selected, |d| d.hover(|s| s.bg(c(ROWLINE))))
            .font_family(mono())
            .text_size(px(12.))
            .child(
                div()
                    .relative()
                    .w(px(GUTTER_W))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(10.))
                    .bg(if is_selected { c(SEL) } else { c(PANEL) })
                    .border_b_1()
                    .border_color(c(ROWLINE))
                    .text_size(px(11.))
                    .text_color(c(if is_selected { ACCENT } else { FAINT }))
                    .children(mark.map(|m| div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(c(m))))
                    .child((i + 1).to_string()),
            )
            .children(cells)
            .child(actions)
            .on_click(cx.listener(move |this, _, _, cx| this.select(clicked.clone(), cx)))
            // Visible to UI tests (`gpui_kit::test`); inert in normal builds.
            .test_support()
    }
}

/// Keeps a vertical list from turning a sideways swipe into vertical
/// scrolling: by default GPUI maps the X delta onto Y when an element only
/// scrolls on Y, so scrolling the grid right also scrolled it down.
pub(super) fn lock_to_own_axis(mut list: UniformList) -> UniformList {
    list.style().restrict_scroll_to_axis = Some(true);
    list
}
