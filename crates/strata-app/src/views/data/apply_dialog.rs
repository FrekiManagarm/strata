//! Apply confirmation: lists every pending statement with its before/after
//! values and side effects, and runs nothing until the user confirms.

use std::collections::BTreeMap;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::backend::{self, ApplyPreview};
use strata_core::changeset::{ChangeSet, RowChange};
use strata_core::sql;
use strata_core::table::{Column, Row, RowKey, TableRef};
use crate::ui::*;

/// Snapshot of the data viewer's drafts, taken when the dialog opens.
pub struct ApplyRequest {
    pub table: TableRef,
    pub columns: Vec<Column>,
    pub key_index: usize,
    pub changes: ChangeSet,
    /// Stored rows for every drafted key (for "from" values).
    pub originals: BTreeMap<RowKey, Row>,
}

pub enum ApplyDialogEvent {
    Confirm,
    Dismiss,
}

pub struct ApplyDialog {
    request: ApplyRequest,
    /// Side effects from the backend; `None` while loading.
    preview: Option<ApplyPreview>,
    show_sql: bool,
}

impl EventEmitter<ApplyDialogEvent> for ApplyDialog {}

impl ApplyDialog {
    pub fn new(request: ApplyRequest, cx: &mut Context<Self>) -> Self {
        let (table, changes) = (request.table.clone(), request.changes.clone());
        backend::spawn(cx, move |b| b.preview_apply(&table, &changes), |this, result, cx| {
            this.preview = Some(result.unwrap_or_default());
            cx.notify();
        });
        Self {
            request,
            preview: None,
            show_sql: false,
        }
    }

    /// A row's label in the dialog: its first unique column (e.g. email).
    fn who(&self, key: &str) -> String {
        let r = &self.request;
        let Some(i) = r.columns.iter().position(|c| c.unique) else {
            return String::new();
        };
        r.originals
            .get(key)
            .and_then(|row| row.values[i].clone())
            .unwrap_or_default()
    }

    fn render_change(&self, change: &RowChange) -> AnyElement {
        let r = &self.request;
        let key_name = &r.columns[r.key_index].name;
        match change {
            RowChange::Update { key, cells, .. } => change_card("UPDATE", ACCENT2, key_name, key, self.who(key))
                .children(cells.iter().map(|(name, to)| {
                    let i = r.columns.iter().position(|c| &c.name == name).unwrap();
                    let from = r
                        .originals
                        .get(key)
                        .and_then(|row| row.values[i].clone())
                        .unwrap_or_else(|| "NULL".into());
                    let to = to.clone().unwrap_or_else(|| "NULL".into());
                    div()
                        .flex()
                        .gap(px(8.))
                        .font_family(mono())
                        .text_size(px(11.5))
                        .child(div().w(px(92.)).flex_none().text_color(c(SUBTLE)).child(name.clone()))
                        .child(div().min_w_0().truncate().text_color(c(DIFF_OLD)).line_through().child(from))
                        .child(div().flex_none().text_color(c(GONE)).child("→"))
                        .child(div().min_w_0().truncate().text_color(c(DIFF_NEW)).font_weight(FontWeight::SEMIBOLD).child(to))
                }))
                .into_any_element(),
            RowChange::Delete { key } => {
                let warning = self
                    .preview
                    .as_ref()
                    .and_then(|p| p.warnings.iter().find(|(k, _)| k == key))
                    .map(|(_, w)| text(w.clone(), 12., YELLOW));
                change_card("DELETE", RED, key_name, key, self.who(key))
                    .children(warning)
                    .into_any_element()
            }
        }
    }
}

impl Render for ApplyDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let r = &self.request;
        let changes = r.changes.changes(&r.columns);
        let statements = r.changes.to_sql(&r.table, &r.columns, &r.columns[r.key_index]);
        let cards: Vec<AnyElement> = changes.iter().map(|ch| self.render_change(ch)).collect();

        backdrop("apply-backdrop", 0xA8)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                dialog(540.)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .px(px(20.))
                            .pt(px(20.))
                            .pb(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child(format!("Apply {} change(s)?", r.changes.pending_count())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .text_color(c(MUTED))
                                    .child(format!(
                                        "{} update(s) and {} delete(s) on",
                                        r.changes.update_count(),
                                        r.changes.delete_count()
                                    ))
                                    .child(mono_text(r.table.to_string(), 13., CELL))
                                    .child("in a single transaction."),
                            ),
                    )
                    .child(
                        div()
                            .id("apply-list")
                            .max_h(px(420.))
                            .overflow_y_scrollbar()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .px(px(20.))
                            .py(px(12.))
                            .children(cards)
                            .child(
                                div()
                                    .id("apply-sql-toggle")
                                    .text_size(px(12.))
                                    .text_color(c(MUTED))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(c(STRONG)))
                                    .child(if self.show_sql { "▾ Hide the SQL" } else { "▸ Show the SQL" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_sql = !this.show_sql;
                                        cx.notify();
                                    })),
                            )
                            .when(self.show_sql, |el| el.child(code_block().child(sql_text(sql::transaction(&statements))))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(20.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(c(DIVIDER))
                            .child(div().flex_1().child(text("Nothing is sent until you confirm.", 12., SUBTLE)))
                            .child(
                                btn("apply-cancel", "Cancel")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ApplyDialogEvent::Dismiss))),
                            )
                            .child(
                                btn_primary("apply-confirm", "Apply")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ApplyDialogEvent::Confirm))),
                            ),
                    ),
            )
    }
}

/// Card header shared by updates and deletes: `KIND key = value   who`.
fn change_card(kind: &'static str, color: u32, key_name: &str, key: &str, who: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(c(BORDER))
        .bg(c(PANEL))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .font_family(mono())
                .text_size(px(12.))
                .child(div().text_color(c(color)).child(kind))
                .child(div().text_color(c(CELL)).child(format!("{key_name} = {key}")))
                .child(div().ml_auto().truncate().text_color(c(SUBTLE)).child(who)),
        )
}
