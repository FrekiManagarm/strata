//! The filter of a column, opened from the funnel in its header: sort
//! buttons, the column's most frequent values to tick (with their count
//! among the rows the other filters keep), or a condition typed for it.
//! Ticking a value filters at once; a condition is checked, then applied
//! with Enter or Done.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::DataView;
use super::lens::Popup;
use crate::backend;
use crate::ui::*;
use strata_core::query::{ColumnFilter, Rule};
use strata_core::table::{Column, ColumnKind, Value};

/// State of the open column filter.
pub(super) struct FilterPopover {
    /// Index of the column in the table's columns.
    pub index: usize,
    column: Column,
    search: Entity<InputState>,
    condition: Entity<InputState>,
    /// The values to tick, once loaded. `None` while loading.
    values: Option<Result<Vec<(Value, u64)>, String>>,
    /// Why the typed condition was refused.
    error: Option<String>,
    /// Bumped by every values request; older answers are dropped.
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

/// Whether a column gets a list of values (timestamps and JSON are too
/// varied for one to help).
fn lists_values(column: &Column) -> bool {
    !matches!(column.kind, ColumnKind::Timestamp | ColumnKind::Json)
}

/// An example condition for the field's placeholder.
fn condition_hint(column: &Column) -> String {
    match &column.kind {
        ColumnKind::Number => ">= 100".into(),
        ColumnKind::Enum(labels) => format!("= '{}'", labels.first().map_or("value", String::as_str)),
        ColumnKind::Timestamp => ">= '2026-01-01'".into(),
        ColumnKind::Json => "LIKE '%key%'".into(),
        ColumnKind::Text => "LIKE '%text%'".into(),
    }
}

impl DataView {
    /// The filter set on `column`, if any.
    pub(super) fn column_filter(&self, column: &str) -> Option<&ColumnFilter> {
        self.column_filters.iter().find(|f| f.column == column)
    }

    /// Open or close the filter of column `index`.
    pub(super) fn toggle_column_filter(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_popup(Popup::Filter(index), cx);
        if self.popup != Some(Popup::Filter(index)) {
            return;
        }
        let Some(column) = self.data.as_ref().and_then(|d| d.columns.get(index)).cloned() else {
            self.popup = None;
            return;
        };
        let typed = self.column_filter(&column.name).and_then(|f| f.condition_text()).unwrap_or_default();
        let hint = condition_hint(&column);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search values…"));
        let condition = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(typed));
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.load_column_values(cx);
                }
            }),
            cx.subscribe_in(&condition, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.apply_condition(window, cx),
                InputEvent::Change => {
                    if let Some(p) = this.filter_popover.as_mut() {
                        p.error = None;
                    }
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let listed = lists_values(&column);
        if listed { &search } else { &condition }.update(cx, |s, cx| s.focus(window, cx));
        self.filter_popover = Some(FilterPopover {
            index,
            column,
            search,
            condition,
            values: None,
            error: None,
            generation: 0,
            _subscriptions: subscriptions,
        });
        if listed {
            self.load_column_values(cx);
        }
    }

    /// Fetch the values to tick for the open filter (its search applied).
    fn load_column_values(&mut self, cx: &mut Context<Self>) {
        let query = self.query();
        let table = self.table.clone();
        let Some(p) = self.filter_popover.as_mut() else { return };
        p.generation += 1;
        let (generation, column) = (p.generation, p.column.name.clone());
        let search = p.search.read(cx).value().to_string();
        backend::spawn(
            cx,
            move |b| b.column_values(&table, &query, &column, &search),
            move |this, result, cx| {
                if let Some(p) = this.filter_popover.as_mut().filter(|p| p.generation == generation) {
                    p.values = Some(result.map_err(|e| format!("{e:#}")));
                    cx.notify();
                }
            },
        );
    }

    /// Replace (or remove, with `None`) the filter of `column`, then reload.
    fn set_column_filter(&mut self, column: &str, filter: Option<ColumnFilter>, cx: &mut Context<Self>) {
        match (self.column_filters.iter().position(|f| f.column == column), filter) {
            (Some(i), Some(f)) => self.column_filters[i] = f,
            (Some(i), None) => {
                self.column_filters.remove(i);
            }
            (None, Some(f)) => self.column_filters.push(f),
            (None, None) => return,
        }
        self.reload(cx);
    }

    /// Tick or untick `value` in the open filter. Filters at once.
    fn toggle_value(&mut self, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(column) = self.filter_popover.as_ref().map(|p| p.column.clone()) else { return };
        let mut ticked = match self.column_filter(&column.name).map(|f| &f.rule) {
            Some(Rule::Values(v)) => v.clone(),
            _ => vec![],
        };
        match ticked.iter().position(|v| *v == value) {
            Some(i) => {
                ticked.remove(i);
            }
            None => ticked.push(value),
        }
        // Values and a condition don't mix: ticking replaces the condition.
        if let Some(p) = &self.filter_popover {
            p.condition.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let filter = (!ticked.is_empty()).then(|| ColumnFilter::values(&column, ticked));
        self.set_column_filter(&column.name, filter, cx);
    }

    /// Check the typed condition and apply it (empty removes it).
    fn apply_condition(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.filter_popover.as_ref() else { return };
        let (column, text) = (p.column.clone(), p.condition.read(cx).value().trim().to_string());
        if text.is_empty() {
            if self.column_filter(&column.name).is_some_and(|f| f.condition_text().is_some()) {
                self.set_column_filter(&column.name, None, cx);
            }
            self.popup = None;
            cx.notify();
            return;
        }
        match ColumnFilter::parse(&column, &text) {
            Ok(filter) => {
                self.popup = None;
                self.set_column_filter(&column.name, Some(filter), cx);
            }
            Err(e) => {
                if let Some(p) = self.filter_popover.as_mut() {
                    p.error = Some(e);
                }
            }
        }
        cx.notify();
    }

    fn clear_column_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.filter_popover.as_mut() else { return };
        p.error = None;
        p.condition.update(cx, |s, cx| s.set_value("", window, cx));
        let column = p.column.name.clone();
        self.set_column_filter(&column, None, cx);
        cx.notify();
    }

    /// The popover's panel, for the header cell of its column.
    pub(super) fn render_filter_popover(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.filter_popover.as_ref().filter(|p| p.index == index && self.popup == Some(Popup::Filter(index)))?;
        let col = &p.column;
        let sorted = self.sort.as_ref().filter(|s| s.column == col.name);
        let ticked: Vec<Value> = match self.column_filter(&col.name).map(|f| &f.rule) {
            Some(Rule::Values(v)) => v.clone(),
            _ => vec![],
        };
        let sort_btn = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(px(24.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_color(c(if on { ACCENT_SOFT } else { CELL }))
                .cursor_pointer()
                .hover(|s| s.bg(c(HOVER)))
                .child(label)
        };
        let section = || div().border_t_1().border_color(c(BORDER));

        let values: Option<AnyElement> = lists_values(col).then(|| {
            let list: AnyElement = match &p.values {
                None => text("Loading…", 12., SUBTLE).p(px(8.)).into_any_element(),
                Some(Err(e)) => text(e.clone(), 11.5, RED_SOFT).p(px(8.)).into_any_element(),
                Some(Ok(v)) if v.is_empty() => text("No value matches.", 12., SUBTLE).p(px(8.)).into_any_element(),
                Some(Ok(values)) => div()
                    .flex()
                    .flex_col()
                    .children(values.iter().enumerate().map(|(i, (value, count))| {
                        let on = ticked.contains(value);
                        let picked = value.clone();
                        div()
                            .id(("fv", i))
                            .test_support()
                            .h(px(28.))
                            .px(px(8.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(9.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(HOVER)))
                            .font_family(mono())
                            .text_size(px(12.))
                            .child(
                                div()
                                    .size(px(14.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(c(if on { ACCENT } else { 0x3A3D45 }))
                                    .when(on, |d| d.bg(c(ACCENT)).child(Icon::new(IconName::Check).size(px(10.)).text_color(c(STRONG)))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c(if value.is_none() { SUBTLE } else { TEXT }))
                                    .when(value.is_none(), |d| d.italic())
                                    .child(value.clone().unwrap_or_else(|| "NULL".into())),
                            )
                            .child(div().flex_none().text_size(px(11.)).text_color(c(FAINT)).child(count.to_string()))
                            .on_click(cx.listener(move |this, _, window, cx| this.toggle_value(picked.clone(), window, cx)))
                    }))
                    .into_any_element(),
            };
            div()
                .child(
                    div().px(px(8.)).pt(px(8.)).pb(px(4.)).child(
                        Input::new(&p.search).h(px(28.)).text_size(px(12.)),
                    ),
                )
                .child(div().id("fv-list").max_h(px(196.)).overflow_y_scroll().px(px(4.)).pt(px(2.)).pb(px(6.)).child(list))
                .into_any_element()
        });

        let panel = self
            .popup_panel(Popup::Filter(index), cx)
            .id("column-filter")
            .w(px(268.))
            .p_0()
            .font_family(sans())
            .text_size(px(12.))
            .font_weight(FontWeight::NORMAL)
            .text_color(c(TEXT))
            .cursor_default()
            // Keep clicks inside from reaching the header (which sorts).
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(12.))
                    .pr(px(8.))
                    .py(px(8.))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .font_family(mono())
                            .child(div().text_color(c(STRONG)).child(col.name.clone()))
                            .child(div().text_color(c(FAINT)).child(col.ty.clone())),
                    )
                    .when(!col.is_json(), |d| {
                        let (a, b) = (col.name.clone(), col.name.clone());
                        d.child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .child(
                                    sort_btn("sort-asc", "↑ Asc", sorted.is_some_and(|s| !s.descending))
                                        .on_click(cx.listener(move |this, _, _, cx| this.set_sort(&a, false, cx))),
                                )
                                .child(
                                    sort_btn("sort-desc", "↓ Desc", sorted.is_some_and(|s| s.descending))
                                        .on_click(cx.listener(move |this, _, _, cx| this.set_sort(&b, true, cx))),
                                ),
                        )
                    }),
            )
            .children(values.map(|v| section().child(v)))
            .child(
                section()
                    .px(px(8.))
                    .pt(px(10.))
                    .pb(px(8.))
                    .child(text(if lists_values(col) { "Or a condition" } else { "Condition" }, 11., SUBTLE).ml(px(2.)).mb(px(6.)))
                    .child(
                        div()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if p.error.is_some() { ca(0xEB575799) } else { c(LINE) })
                            .bg(c(BG))
                            .font_family(mono())
                            .text_size(px(12.))
                            .child(div().flex_none().pl(px(9.)).pr(px(4.)).text_color(c(SUBTLE)).child(col.name.clone()))
                            .child(div().flex_1().min_w_0().child(Input::new(&p.condition).appearance(false).h(px(26.)).font_family(mono()).text_size(px(12.)))),
                    )
                    .children(p.error.clone().map(|e| text(e, 11.5, 0xEB8A8A).mt(px(6.)).ml(px(2.)))),
            )
            .child(
                section()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(8.))
                    .child(btn_ghost("filter-clear", "Clear").on_click(cx.listener(|this, _, window, cx| this.clear_column_filter(window, cx))))
                    .child(btn_primary("filter-done", "Done ↵").h(px(26.)).on_click(cx.listener(|this, _, window, cx| this.apply_condition(window, cx)))),
            );
        Some(panel.into_any_element())
    }
}
