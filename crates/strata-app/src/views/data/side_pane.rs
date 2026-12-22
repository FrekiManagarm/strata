//! The split view's right pane: a second table, read-only.
//!
//! It shows the first page of its table. When the table holds a foreign key
//! to the left pane's table, "Follow selection" narrows it to the rows that
//! point at the row selected on the left (`orders.user_id = 100226`).

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::grid::{column_width, lock_to_own_axis};
use crate::backend;
use crate::ui::*;
use strata_core::query::{Filter, TableQuery};
use strata_core::sql;
use strata_core::table::{TableData, TableRef};

/// Rows of the right pane that point at the left pane's selected row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    /// The foreign-key column in the right pane's table.
    pub column: String,
    /// The selected row's key on the left.
    pub key: String,
    /// What the left key is, for the hint: `users.id`.
    pub source: String,
}

impl Follow {
    pub fn sql(&self) -> String {
        format!("{} = {}", sql::ident(&self.column), sql::quote(&self.key))
    }
}

pub struct SidePane {
    table: TableRef,
    follow: Option<Follow>,
    data: Option<TableData>,
    error: Option<String>,
    loading: bool,
    generation: u64,
    scroll: UniformListScrollHandle,
}

impl SidePane {
    pub fn new(table: TableRef, follow: Option<Follow>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            table,
            follow,
            data: None,
            error: None,
            loading: false,
            generation: 0,
            scroll: UniformListScrollHandle::new(),
        };
        this.reload(cx);
        this
    }

    pub fn table(&self) -> &TableRef {
        &self.table
    }

    /// Show `table`, narrowed by `follow`. Reloads only when either changed.
    pub fn show(&mut self, table: TableRef, follow: Option<Follow>, cx: &mut Context<Self>) {
        if table == self.table && follow == self.follow {
            return;
        }
        if table != self.table {
            self.data = None;
        }
        self.table = table;
        self.follow = follow;
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.generation += 1;
        let generation = self.generation;
        let table = self.table.clone();
        let query = TableQuery {
            filters: self.follow.iter().map(|f| Filter::new("follow", f.sql())).collect(),
            ..TableQuery::default()
        };
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        backend::spawn(cx, move |b| b.fetch_table(&table, &query), move |this, result, cx| {
            if generation != this.generation {
                return;
            }
            this.loading = false;
            match result {
                Ok(data) => {
                    this.data = Some(data);
                    this.error = None;
                }
                Err(e) => {
                    this.data = None;
                    this.error = Some(format!("{e:#}"));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// `4,810,220 rows`, or `3 of 4,810,220 rows` while following.
    pub fn count_label(&self) -> String {
        let Some(data) = &self.data else { return String::new() };
        let total = super::thousands(data.stats.row_estimate);
        match &self.follow {
            Some(_) => {
                let more = if data.has_more { "+" } else { "" };
                format!("{}{more} of {total} rows", data.rows.len())
            }
            None => format!("{total} rows"),
        }
    }

    fn render_row(&self, i: usize) -> AnyElement {
        let data = self.data.as_ref().expect("row rendered without data");
        let row = &data.rows[i];
        let followed = self.follow.as_ref().map(|f| f.column.as_str());
        div()
            .flex()
            .h(px(26.))
            .border_b_1()
            .border_color(c(ROWLINE))
            .font_family(mono())
            .text_size(px(12.))
            .hover(|s| s.bg(c(ROWLINE)))
            .child(
                div()
                    .w(px(44.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(10.))
                    .border_r_1()
                    .border_color(c(DIVIDER))
                    .text_size(px(11.))
                    .text_color(c(FAINT))
                    .child((i + 1).to_string()),
            )
            .children(data.columns.iter().zip(&row.values).map(|(col, v)| {
                let followed = followed == Some(col.name.as_str());
                div()
                    .w(px(column_width(col)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(col.is_number(), |d| d.justify_end())
                    .px(px(14.))
                    .overflow_hidden()
                    .border_r_1()
                    .border_color(c(ROWLINE))
                    .child(match v {
                        Some(v) => div()
                            .truncate()
                            .text_color(c(if followed { ACCENT_SOFT } else if col.primary_key { BRIGHT } else { CELL }))
                            .child(v.clone()),
                        None => div().italic().text_color(c(DIM)).child("NULL"),
                    })
            }))
            .into_any_element()
    }
}

impl Render for SidePane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let linked = self.follow.as_ref().map(|f| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(30.))
                .px(px(14.))
                .border_b_1()
                .border_color(c(DIVIDER))
                .font_family(mono())
                .text_size(px(11.5))
                .text_color(c(MUTED))
                .child(div().text_color(c(ACCENT2)).child("WHERE"))
                .child(f.sql())
                .child(div().ml_auto().font_family(sans()).text_size(px(11.)).text_color(c(DIM)).child(format!("follows {}", f.source)))
        });

        let body: AnyElement = match (&self.data, &self.error) {
            (_, Some(err)) => div()
                .p(px(20.))
                .child(notice(RED_WASH, Some(RED_EDGE)).child(text(err.clone(), 12.5, RED_SOFT)))
                .into_any_element(),
            (None, None) => div().p(px(20.)).child(text("Loading…", 13., SUBTLE)).into_any_element(),
            (Some(data), None) if data.rows.is_empty() => {
                let msg = match &self.follow {
                    Some(f) => format!(
                        "No {} row points at {} {}. Pick another row on the left, or turn off Follow selection.",
                        self.table.name, f.source, f.key
                    ),
                    None => "This table is empty.".to_string(),
                };
                div().px(px(20.)).py(px(36.)).child(text(msg, 13., MUTED)).into_any_element()
            }
            (Some(data), None) => {
                let total_w = 44. + data.columns.iter().map(column_width).sum::<f32>();
                let header = div()
                    .flex()
                    .flex_none()
                    .h(px(28.))
                    .bg(c(PANEL))
                    .border_b_1()
                    .border_color(c(BORDER))
                    .font_family(mono())
                    .text_size(px(12.))
                    .child(div().w(px(44.)).flex_none().border_r_1().border_color(c(DIVIDER)))
                    .children(data.columns.iter().map(|col| {
                        let fk = self.follow.as_ref().is_some_and(|f| f.column == col.name);
                        div()
                            .w(px(column_width(col)))
                            .flex_none()
                            .flex()
                            .items_center()
                            .when(col.is_number(), |d| d.justify_end())
                            .gap(px(6.))
                            .px(px(14.))
                            .border_r_1()
                            .border_color(c(DIVIDER))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(CELL))
                            .child(col.name.clone())
                            .child(div().font_weight(FontWeight::NORMAL).text_size(px(10.5)).text_color(c(FAINT)).child(col.ty.clone()))
                            .when(fk, |d| {
                                d.child(
                                    div()
                                        .px(px(4.))
                                        .rounded(px(3.))
                                        .bg(ca(ACCENT_WASH))
                                        .text_color(c(ACCENT2))
                                        .font_family(sans())
                                        .text_size(px(9.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("FK"),
                                )
                            })
                    }));
                let count = data.rows.len();
                div()
                    .id("side-grid")
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scrollbar()
                    .child(
                        div()
                            .w(px(total_w))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(header)
                            .child(
                                div().id("side-viewport").flex_1().min_h_0().vertical_scrollbar(&self.scroll).child(
                                    lock_to_own_axis(
                                        uniform_list(
                                            "side-rows",
                                            count,
                                            cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                                                range.map(|i| this.render_row(i)).collect::<Vec<_>>()
                                            }),
                                        )
                                        .size_full()
                                        .track_scroll(&self.scroll),
                                    ),
                                ),
                            ),
                    )
                    .into_any_element()
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .opacity(if self.loading && self.data.is_some() { 0.6 } else { 1. })
            .children(linked)
            .child(body)
            .when(self.data.as_ref().is_some_and(|d| d.has_more), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(14.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(c(DIVIDER))
                        .text_size(px(11.5))
                        .text_color(c(SUBTLE))
                        .child("First page only. Open the table on the left to scroll through it."),
                )
            })
    }
}
