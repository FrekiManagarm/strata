//! Data viewer: one table as an editable grid.
//!
//! Flow: the view builds a [`TableQuery`] from the active filter chips and
//! the sort, the backend returns a page ([`TableData`]), and the grid shows
//! it with the [`ChangeSet`] overlaid. Edits made in the inspector and row
//! deletions only go into the changeset; Apply (⌘S) opens the confirmation
//! dialog, and confirming sends everything in one transaction.
//!
//! - [`grid`]: the table itself
//! - [`inspector`]: the row panel and its editor
//! - [`apply_dialog`]: the confirmation overlay

pub mod apply_dialog;
mod grid;
mod inspector;

use std::collections::BTreeMap;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::app::keymap::Command;
use crate::backend;
use crate::domain::changeset::ChangeSet;
use crate::domain::query::{Filter, Sort, TableQuery};
use crate::domain::sql;
use crate::domain::table::{Column, Reference, Row, RowKey, TableData, TableRef};
use crate::ui::*;
use crate::views::CommandTarget;
use apply_dialog::ApplyRequest;
use inspector::RowEditor;

/// Requests for the workspace.
pub enum DataEvent {
    Navigate(Route),
    /// Show the Apply confirmation for the current changeset.
    ConfirmApply,
}

/// Feedback shown in the status bar after an action.
enum Toast {
    Success(String),
    Error(String),
}

pub struct DataView {
    table: TableRef,

    // ---- query
    /// Filter chips offered for this table.
    suggested_filters: Vec<Filter>,
    /// Ids of the chips that are on.
    active_filters: Vec<String>,
    sort: Option<Sort>,

    // ---- loaded page
    data: Option<TableData>,
    loading: bool,
    load_error: Option<String>,

    // ---- selection and inspector
    selected: Option<RowKey>,
    inspector_open: bool,
    /// Foreign keys pointing at the selected row, once loaded.
    references: Option<(RowKey, Vec<Reference>)>,
    /// Set while the inspector is in edit mode.
    editor: Option<RowEditor>,

    // ---- drafts
    changes: ChangeSet,
    /// Stored version of every row with a draft, so the Apply dialog can show
    /// "from → to" even when a filter has since hidden the row.
    originals: BTreeMap<RowKey, Row>,
    show_pending_sql: bool,
    toast: Option<Toast>,
}

impl EventEmitter<DataEvent> for DataView {}

impl DataView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            table: TableRef::new("public", "users"),
            suggested_filters: vec![],
            active_filters: vec!["plan_paid".into()],
            sort: Some(Sort {
                column: "created_at".into(),
                descending: true,
            }),
            data: None,
            loading: false,
            load_error: None,
            selected: Some("100226".into()),
            inspector_open: true,
            references: None,
            editor: None,
            changes: ChangeSet::default(),
            originals: BTreeMap::new(),
            show_pending_sql: false,
            toast: None,
        };
        this.load_filters(cx);
        this.reload(cx);
        this
    }

    /// Show another table. Drafts on the previous table are dropped.
    pub fn open_table(&mut self, table: TableRef, cx: &mut Context<Self>) {
        if table == self.table {
            return;
        }
        self.table = table;
        self.active_filters.clear();
        self.sort = None;
        self.data = None;
        self.selected = None;
        self.references = None;
        self.editor = None;
        self.changes.clear();
        self.originals.clear();
        self.toast = None;
        self.load_filters(cx);
        self.reload(cx);
    }

    // ------------------------------------------------------------ loading

    fn query(&self) -> TableQuery {
        TableQuery {
            filters: self
                .suggested_filters
                .iter()
                .filter(|f| self.active_filters.contains(&f.id))
                .cloned()
                .collect(),
            sort: self.sort.clone(),
            ..TableQuery::default()
        }
    }

    fn load_filters(&mut self, cx: &mut Context<Self>) {
        let table = self.table.clone();
        backend::spawn(cx, move |b| b.suggested_filters(&table), |this, filters, cx| {
            this.suggested_filters = filters;
            // Filters arrive after the first page: refetch with the chips on.
            if !this.active_filters.is_empty() {
                this.reload(cx);
            }
            cx.notify();
        });
    }

    /// Fetch the page for the current query.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let (table, query) = (self.table.clone(), self.query());
        backend::spawn(cx, move |b| b.fetch_table(&table, &query), |this, result, cx| {
            match result {
                // A page for a table the user has since left: ignore it.
                Ok(data) if data.table != this.table => return,
                Ok(data) => {
                    this.loading = false;
                    this.load_error = None;
                    if this.selected.is_none() {
                        this.selected = data.rows.first().map(|r| data.key_of(r));
                    }
                    this.data = Some(data);
                    this.load_references(cx);
                }
                Err(e) => {
                    this.loading = false;
                    this.data = None;
                    this.load_error = Some(format!("{e:#}"));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn load_references(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else { return };
        if self.references.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let table = self.table.clone();
        let k = key.clone();
        backend::spawn(cx, move |b| b.references(&table, &k), move |this, result, cx| {
            this.references = Some((key, result.unwrap_or_default()));
            cx.notify();
        });
    }

    // ------------------------------------------------------------ rows

    /// The row as stored in the database (before drafts).
    fn stored_row(&self, key: &str) -> Option<Row> {
        self.originals
            .get(key)
            .cloned()
            .or_else(|| self.data.as_ref()?.row_by_key(key).cloned())
    }

    fn select(&mut self, key: RowKey, cx: &mut Context<Self>) {
        self.selected = Some(key);
        self.inspector_open = true;
        self.editor = None;
        self.load_references(cx);
        cx.notify();
    }

    fn toggle_sort(&mut self, column: &Column, cx: &mut Context<Self>) {
        if column.is_json() {
            return;
        }
        self.sort = Some(match &self.sort {
            Some(s) if s.column == column.name => Sort {
                column: s.column.clone(),
                descending: !s.descending,
            },
            _ => Sort {
                column: column.name.clone(),
                descending: false,
            },
        });
        self.reload(cx);
    }

    fn toggle_filter(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.active_filters.iter().position(|f| f == id) {
            self.active_filters.remove(i);
        } else {
            self.active_filters.push(id.to_string());
        }
        self.reload(cx);
    }

    // ------------------------------------------------------------ drafts

    fn remember_original(&mut self, key: &str) {
        if !self.originals.contains_key(key) {
            if let Some(row) = self.stored_row(key) {
                self.originals.insert(key.to_string(), row);
            }
        }
    }

    fn toggle_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        self.remember_original(key);
        self.changes.toggle_delete(key);
        self.editor = None;
        self.toast = None;
        cx.notify();
    }

    fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(key), Some(data)) = (self.selected.clone(), self.data.as_ref()) else {
            return;
        };
        let Some(mut row) = self.stored_row(&key) else { return };
        self.changes.apply_to(&key, &mut row, &data.columns);
        let columns = data.columns.clone();
        self.editor = Some(RowEditor::new(key, &row, &columns, window, cx));
        self.inspector_open = true;
        cx.notify();
    }

    /// Move the inspector's edits into the changeset. Does nothing while a
    /// field is invalid (the inspector shows why).
    fn save_draft(&mut self, cx: &mut Context<Self>) {
        let (Some(editor), Some(data)) = (self.editor.as_ref(), self.data.as_ref()) else {
            return;
        };
        let Ok(draft) = editor.draft(&data.columns, cx) else {
            return;
        };
        let key = editor.key.clone();
        let columns = data.columns.clone();
        self.remember_original(&key);
        let Some(stored) = self.stored_row(&key) else { return };
        self.changes.stage_row(&key, draft, &stored, &columns);
        self.editor = None;
        self.toast = None;
        cx.notify();
    }

    fn discard_all(&mut self, cx: &mut Context<Self>) {
        self.changes.clear();
        self.originals.clear();
        self.editor = None;
        cx.notify();
    }

    /// What the Apply dialog needs, or `None` when nothing is pending.
    pub fn apply_request(&self) -> Option<ApplyRequest> {
        let data = self.data.as_ref()?;
        (!self.changes.is_empty()).then(|| ApplyRequest {
            table: self.table.clone(),
            columns: data.columns.clone(),
            key_index: data.key_index(),
            changes: self.changes.clone(),
            originals: self.originals.clone(),
        })
    }

    /// Send the changeset in one transaction, then reload the page.
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let (table, changes) = (self.table.clone(), self.changes.clone());
        backend::spawn(cx, move |b| b.apply(&table, &changes), |this, result, cx| {
            match result {
                Ok(report) => {
                    this.changes.clear();
                    this.originals.clear();
                    this.references = None;
                    this.toast = Some(Toast::Success(format!(
                        "Transaction applied: {} update(s), {} delete(s).",
                        report.updated, report.deleted
                    )));
                    this.reload(cx);
                }
                Err(e) => this.toast = Some(Toast::Error(format!("Apply failed, nothing changed: {e:#}"))),
            }
            cx.notify();
        });
    }

    // ------------------------------------------------------------ rendering

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let stats = self
            .data
            .as_ref()
            .map(|d| format!("{} rows · {}", thousands(d.stats.row_estimate), bytes(d.stats.size_bytes)))
            .unwrap_or_default();
        pane_header()
            .child(
                div()
                    .flex()
                    .font_family(mono())
                    .child(div().text_color(c(MUTED)).child(format!("{}.", self.table.schema)))
                    .child(div().text_color(c(STRONG)).child(self.table.name.clone())),
            )
            .child(text(stats, 13., SUBTLE))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(6.))
                    .child(
                        btn("open-sql", "Open in SQL")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::Navigate(Route::Console)))),
                    )
                    .child(btn("export", "Export"))
                    .child(btn_primary("refresh", "Refresh").on_click(cx.listener(|this, _, _, cx| this.reload(cx)))),
            )
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(20.))
            .pt(px(12.))
            .pb(px(6.))
            .children(self.suggested_filters.iter().map(|f| {
                let on = self.active_filters.contains(&f.id);
                let id = f.id.clone();
                div()
                    .id(SharedString::from(format!("filter-{}", f.id)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .cursor_pointer()
                    .border_color(if on { ca(0x5E6AD280) } else { c(LINE) })
                    .bg(if on { ca(0x5E6AD229) } else { ca(0) })
                    .text_color(c(if on { ACCENT_SOFT } else { MUTED }))
                    .when(!on, |d| d.hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG))))
                    .font_family(mono())
                    .text_size(px(12.))
                    .child(f.sql.clone())
                    .child(div().font_family(sans()).text_color(c(SUBTLE)).child(if on { "×" } else { "+" }))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_filter(&id, cx)))
            }))
            .when(!self.suggested_filters.is_empty(), |d| {
                d.child(div().ml(px(6.)).child(text("Click a filter to toggle it", 12., SUBTLE)))
            })
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.changes.pending_count();
        let shown = self.data.as_ref().map(|d| d.rows.len()).unwrap_or(0);
        let elapsed = self.data.as_ref().map(|d| d.elapsed_ms).unwrap_or(0);
        let limit = self.query().limit;
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(16.))
            .px(px(20.))
            .py(px(8.))
            .border_t_1()
            .border_color(c(DIVIDER))
            .text_size(px(12.))
            .text_color(c(SUBTLE))
            .when(pending > 0, |f| {
                f.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(c(ACCENT_SOFT))
                        .child(div().size(px(6.)).rounded_full().bg(c(ACCENT2)))
                        .child(format!("{pending} pending")),
                )
                .child(
                    btn_ghost("toggle-sql", if self.show_pending_sql { "Hide SQL" } else { "Show SQL" }).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.show_pending_sql = !this.show_pending_sql;
                            cx.notify();
                        }),
                    ),
                )
                .child(btn_ghost("discard", "Cancel").on_click(cx.listener(|this, _, _, cx| this.discard_all(cx))))
                .child(
                    Button::new("apply")
                        .primary()
                        .xsmall()
                        .label("Apply ⌘S")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::ConfirmApply))),
                )
                .child(div().w(px(1.)).h(px(14.)).bg(c(LINE)))
            })
            .child(div().flex().gap(px(4.)).child(div().text_color(c(TEXT)).child(shown.to_string())).child("rows"))
            .child(div().font_family(mono()).child(format!("{elapsed} ms")))
            .children(self.toast.as_ref().map(|t| match t {
                Toast::Success(m) => text(m.clone(), 12., GREEN),
                Toast::Error(m) => text(m.clone(), 12., RED_SOFT),
            }))
            .child(div().ml_auto().child(format!("LIMIT {limit}")))
    }

    fn pending_sql(&self) -> Option<String> {
        let data = self.data.as_ref()?;
        let lines = self.changes.to_sql(&self.table, &data.columns, data.key_column());
        Some(sql::transaction(&lines))
    }
}

impl CommandTarget for DataView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Apply if !self.changes.is_empty() => cx.emit(DataEvent::ConfirmApply),
            Command::Submit if self.editor.is_some() => self.save_draft(cx),
            Command::Dismiss if self.editor.is_some() => {
                self.editor = None;
                cx.notify();
            }
            Command::Dismiss if self.inspector_open => {
                self.inspector_open = false;
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}

impl Render for DataView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query_sql = self.query().to_sql(&self.table);
        let body: AnyElement = if let Some(err) = &self.load_error {
            div()
                .p(px(20.))
                .child(notice(0xEB57570F, Some(0xEB575759)).child(text(err.clone(), 13., RED_SOFT)))
                .into_any_element()
        } else if self.data.is_none() {
            div().p(px(20.)).child(text("Loading…", 13., SUBTLE)).into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(self.render_grid(cx))
                .when(self.inspector_open, |d| d.child(self.render_inspector(cx)))
                .into_any_element()
        };
        let pending_sql = (self.show_pending_sql && !self.changes.is_empty())
            .then(|| self.pending_sql())
            .flatten();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_header(cx))
            .child(self.render_filters(cx))
            .child(
                div().flex_none().px(px(20.)).pb(px(10.)).child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(c(SIDEBAR))
                        .border_1()
                        .border_color(c(DIVIDER))
                        .font_family(mono())
                        .text_size(px(12.))
                        .text_color(c(MUTED))
                        .opacity(if self.loading { 0.6 } else { 1. })
                        .child(sql_text(query_sql)),
                ),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().border_t_1().border_color(c(DIVIDER)).child(body))
            .children(pending_sql.map(|s| {
                div().flex_none().px(px(20.)).pb(px(8.)).child(code_block().bg(c(PANEL)).child(sql_text(s)))
            }))
            .child(self.render_footer(cx))
    }
}

/// `1248903` → `1,248,903`.
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Human-readable size: `412 MB`.
fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024. && unit < UNITS.len() - 1 {
        v /= 1024.;
        unit += 1;
    }
    format!("{:.0} {}", v, UNITS[unit])
}

#[cfg(test)]
mod tests {
    // Import by name: `super::*` would bring in GPUI's `test` macro
    // (through `gpui_kit::*`), which shadows the standard `#[test]`.
    use super::{bytes, thousands};

    #[test]
    fn formats_numbers() {
        assert_eq!(thousands(1_248_903), "1,248,903");
        assert_eq!(thousands(12), "12");
        assert_eq!(bytes(412 * 1024 * 1024), "412 MB");
    }
}
