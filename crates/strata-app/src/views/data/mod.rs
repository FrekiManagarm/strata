//! Data viewer: tables as editable grids, in tabs, optionally split.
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
//! - [`tabs`]: which tables are open in which pane
//! - [`lens`]: tab bars, breadcrumb, actions menu and the split layout
//! - [`side_pane`]: the split view's read-only right pane

pub mod apply_dialog;
mod grid;
#[cfg(test)]
mod grid_tests;
mod inspector;
mod lens;
mod side_pane;
mod tabs;

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::app::keymap::Command;
use crate::backend;
use crate::ui::*;
use crate::views::CommandTarget;
use apply_dialog::ApplyRequest;
use inspector::RowEditor;
use lens::Popup;
use side_pane::SidePane;
use strata_core::catalog::CatalogNode;
use strata_core::changeset::ChangeSet;
use strata_core::query::{Filter, Sort, TableQuery};
use strata_core::sql;
use strata_core::table::{
    Column, ReadOnly, Reference, Row, RowKey, TableData, TableRef, paging_key,
};
use tabs::{Side, Tabs};

/// Requests for the workspace.
pub enum DataEvent {
    Navigate(Route),
    /// Show the Apply confirmation for the current changeset.
    ConfirmApply,
    /// The table in the focused pane changed (the sidebar highlights it).
    CurrentTable(TableRef),
    /// Scope the schema panel (picked in the breadcrumb): a connection name,
    /// then optional database and schema node ids.
    Scope {
        connection: String,
        database: Option<String>,
        schema: Option<String>,
    },
    OpenPalette,
    /// Open a table the way the sidebar does (vector tables go to the
    /// vector explorer).
    OpenTable { table: TableRef, vector: bool },
}

/// What a left-pane tab keeps while another tab is shown.
#[derive(Default)]
struct Parked {
    active_filters: Vec<String>,
    custom_where: String,
    sort: Option<Sort>,
    selected: Option<RowKey>,
    changes: ChangeSet,
    originals: BTreeMap<RowKey, Row>,
}

/// Fetch the next page when fewer than this many loaded rows remain below
/// the last visible one.
const LOAD_AHEAD: usize = 100;

/// The query for the page after `data` (which holds `loaded` rows so far),
/// or `None` when it was the last one.
fn next_query(query: &TableQuery, data: &TableData, loaded: usize) -> Option<TableQuery> {
    if !data.has_more {
        return None;
    }
    let key = paging_key(&data.columns);
    let last = match key {
        Some(k) => {
            let i = data.columns.iter().position(|c| c.name == k.name)?;
            data.rows.last().and_then(|r| r.values[i].clone())
        }
        None => None,
    };
    Some(query.next_page(key, loaded, last.as_deref()))
}

/// Feedback shown in the status bar after an action.
enum Toast {
    Success(String),
    Error(String),
}

pub struct DataView {
    /// No table opened yet: the screen shows how to open one, and `table`
    /// and `tabs` hold a placeholder that is never loaded.
    blank: bool,
    /// The left pane's active table (always `tabs.left_active`).
    table: TableRef,
    tabs: Tabs,
    /// State of the left-pane tabs not on screen, drafts included.
    parked: HashMap<TableRef, Parked>,
    /// The catalog, for the breadcrumb's pickers.
    catalog: Vec<CatalogNode>,
    popup: Option<Popup>,
    /// When a popup last closed by a click outside it: the click that closed
    /// it must not reopen it on its own button.
    popup_closed: Option<(Popup, Instant)>,

    // ---- split view
    side: Option<Entity<SidePane>>,
    /// Width of the left pane, in percent of the panes' width.
    split_pct: f32,
    /// Narrow the right pane to the rows pointing at the left selection.
    follow: bool,
    /// Set while a tab is dragged, to show the drop zone.
    dragging_tab: bool,

    // ---- query
    /// Filter chips offered for this table.
    suggested_filters: Vec<Filter>,
    /// Ids of the chips that are on.
    active_filters: Vec<String>,
    /// Free-form condition typed above the grid, applied with Enter.
    where_input: Entity<InputState>,
    /// The condition currently applied (what was in the field at Enter).
    custom_where: String,
    _where_events: Subscription,
    sort: Option<Sort>,

    // ---- loaded rows (pages appended as the grid scrolls)
    data: Option<TableData>,
    loading: bool,
    load_error: Option<String>,
    /// The query for the next page, when there is one.
    next_page: Option<TableQuery>,
    loading_more: bool,
    /// Bumped by every [`Self::reload`]: a page that comes back for an older
    /// generation (another table, filter or sort) is dropped.
    generation: u64,
    grid_scroll: UniformListScrollHandle,

    // ---- selection and inspector
    selected: Option<RowKey>,
    inspector_open: bool,
    /// Foreign keys pointing at the selected row, once loaded.
    references: Option<(RowKey, Vec<Reference>)>,
    /// Why they couldn't be loaded, for that row.
    references_error: Option<(RowKey, String)>,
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
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let where_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("plan = 'pro' AND created_at > now() - interval '7 days'")
        });
        let _where_events = cx.subscribe(&where_input, |this, input, event: &InputEvent, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    let typed = input.read(cx).value().trim().to_string();
                    this.apply_where(typed, cx);
                }
                // Keep the "applied" hint in step with what is typed.
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        let start = backend::get(cx).start_view();
        let table = start.as_ref().map_or_else(|| TableRef::new("", ""), |s| s.table.clone());
        let mut this = Self {
            blank: start.is_none(),
            where_input,
            custom_where: String::new(),
            _where_events,
            tabs: Tabs::new(table.clone()),
            table,
            parked: HashMap::new(),
            catalog: vec![],
            popup: None,
            popup_closed: None,
            side: None,
            split_pct: 55.,
            follow: true,
            dragging_tab: false,
            suggested_filters: vec![],
            active_filters: vec![],
            sort: None,
            data: None,
            loading: false,
            load_error: None,
            next_page: None,
            loading_more: false,
            generation: 0,
            grid_scroll: UniformListScrollHandle::new(),
            selected: None,
            inspector_open: true,
            references: None,
            references_error: None,
            editor: None,
            changes: ChangeSet::default(),
            originals: BTreeMap::new(),
            show_pending_sql: false,
            toast: None,
        };
        if let Some(start) = start {
            this.active_filters = start.active_filters;
            this.sort = start.sort;
            this.selected = start.selected;
            this.load_filters(cx);
            this.reload(cx);
        }
        this
    }

    /// Open `table` in a tab of the focused pane, or switch to its tab.
    pub fn open_table(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.blank {
            // The first table takes the placeholder's place.
            self.blank = false;
            let placeholder = self.table.clone();
            self.tabs = Tabs::new(table);
            self.sync_tabs(window, cx);
            self.parked.remove(&placeholder);
            return;
        }
        self.tabs.open(table);
        self.sync_tabs(window, cx);
    }

    /// The table in the focused pane, once one is open.
    pub fn current_table(&self) -> Option<&TableRef> {
        if self.blank {
            return None;
        }
        Some(self.tabs.active(self.tabs.focus).unwrap_or(&self.table))
    }

    /// Why the left table's rows can't be edited, or `None` when they can.
    fn read_only(&self) -> Option<ReadOnly> {
        self.data.as_ref()?.read_only_reason()
    }

    pub fn set_catalog(&mut self, catalog: Vec<CatalogNode>, cx: &mut Context<Self>) {
        self.catalog = catalog;
        cx.notify();
    }

    /// Show `table` in the left pane. The table on screen is parked with its
    /// filters, sort, selection and drafts, and `table` gets its own back.
    fn switch_to(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        if table == self.table {
            return;
        }
        let leaving = std::mem::replace(&mut self.table, table.clone());
        self.parked.insert(
            leaving,
            Parked {
                active_filters: std::mem::take(&mut self.active_filters),
                custom_where: std::mem::take(&mut self.custom_where),
                sort: self.sort.take(),
                selected: self.selected.take(),
                changes: std::mem::take(&mut self.changes),
                originals: std::mem::take(&mut self.originals),
            },
        );
        let back = self.parked.remove(&table).unwrap_or_default();
        self.active_filters = back.active_filters;
        self.custom_where = back.custom_where;
        self.sort = back.sort;
        self.selected = back.selected;
        self.changes = back.changes;
        self.originals = back.originals;
        let typed = self.custom_where.clone();
        self.where_input.update(cx, |input, cx| input.set_value(typed, window, cx));
        self.suggested_filters.clear();
        self.data = None;
        self.load_error = None;
        self.references = None;
        self.references_error = None;
        self.editor = None;
        self.show_pending_sql = false;
        self.toast = None;
        self.load_filters(cx);
        self.reload(cx);
    }

    /// Whether `table` (on screen or parked) has drafts not yet applied.
    fn has_drafts(&self, table: &TableRef) -> bool {
        if *table == self.table {
            !self.changes.is_empty()
        } else {
            self.parked.get(table).is_some_and(|p| !p.changes.is_empty())
        }
    }

    // ------------------------------------------------------------ loading

    fn query(&self) -> TableQuery {
        let custom = Some(Filter::new("where", self.custom_where.clone())).filter(|_| !self.custom_where.is_empty());
        TableQuery {
            filters: self
                .suggested_filters
                .iter()
                .filter(|f| self.active_filters.contains(&f.id))
                .cloned()
                .chain(custom)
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

    /// Fetch the first page for the current query, from the top.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.loading_more = false;
        self.next_page = None;
        self.generation += 1;
        let generation = self.generation;
        self.grid_scroll.scroll_to_item(0, ScrollStrategy::Top);
        let (table, query) = (self.table.clone(), self.query());
        backend::spawn(
            cx,
            move |b| (b.fetch_table(&table, &query), query),
            move |this, (result, query), cx| {
                // A page for a table, filter or sort the user has since left.
                if generation != this.generation {
                    return;
                }
                match result {
                    Ok(data) => {
                        this.loading = false;
                        this.load_error = None;
                        if this.selected.is_none() && !data.rows.is_empty() {
                            this.selected = Some(data.key_at(0));
                        }
                        this.next_page = next_query(&query, &data, data.rows.len());
                        this.data = Some(data);
                        this.load_references(cx);
                        this.sync_side(cx);
                    }
                    Err(e) => {
                        this.loading = false;
                        this.data = None;
                        this.load_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Fetch the next page when the grid shows row `visible_end` and few
    /// loaded rows remain below it. One page at a time.
    fn load_more_if_needed(&mut self, visible_end: usize, cx: &mut Context<Self>) {
        let loaded = self.data.as_ref().map_or(0, |d| d.rows.len());
        if self.loading || self.loading_more || visible_end + LOAD_AHEAD < loaded {
            return;
        }
        let Some(query) = self.next_page.clone() else {
            return;
        };
        self.loading_more = true;
        let (generation, table) = (self.generation, self.table.clone());
        backend::spawn(
            cx,
            move |b| (b.fetch_table(&table, &query), query),
            move |this, (result, query), cx| {
                if generation != this.generation {
                    return;
                }
                this.loading_more = false;
                match (result, this.data.as_mut()) {
                    (Ok(page), Some(data)) => {
                        data.rows.extend(page.rows);
                        data.has_more = page.has_more;
                        data.elapsed_ms = page.elapsed_ms;
                        let loaded = data.rows.len();
                        this.next_page = next_query(&query, data, loaded);
                    }
                    (Err(e), _) => {
                        // Keep what is loaded; scrolling again retries.
                        this.toast = Some(Toast::Error(format!("Next page failed: {e:#}")));
                    }
                    (Ok(_), None) => {}
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Apply the condition typed in the WHERE field (empty clears it). The
    /// backend refuses anything that doesn't keep the query a single read.
    fn apply_where(&mut self, condition: String, cx: &mut Context<Self>) {
        let condition = condition.trim().trim_end_matches(';').trim().to_string();
        if condition == self.custom_where {
            return;
        }
        self.custom_where = condition;
        self.reload(cx);
    }

    fn load_references(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        if self.references.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        // Foreign keys point at a single-column key; positional row ids
        // (tables without one) mean nothing to the server.
        if self.data.as_ref().is_some_and(|d| d.single_key().is_none()) {
            self.references = Some((key, vec![]));
            self.references_error = None;
            return;
        }
        let table = self.table.clone();
        let (t, k) = (table.clone(), key.clone());
        backend::spawn(
            cx,
            move |b| b.references(&t, &k),
            move |this, result, cx| {
                // Another table since: the same key may exist there too.
                if this.table != table {
                    return;
                }
                match result {
                    Ok(refs) => {
                        this.references_error = None;
                        this.references = Some((key, refs));
                    }
                    Err(e) => {
                        this.references_error = Some((key.clone(), format!("{e:#}")));
                        this.references = Some((key, vec![]));
                    }
                }
                this.sync_side(cx);
                cx.notify();
            },
        );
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
        // Split, the right pane gets the room; the menu brings details back.
        self.inspector_open = self.inspector_open || !self.tabs.split();
        self.editor = None;
        self.focus_side(Side::Left, cx);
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
        if self.read_only().is_some() {
            return;
        }
        self.remember_original(key);
        self.changes.toggle_delete(key);
        self.editor = None;
        self.toast = None;
        cx.notify();
    }

    fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only().is_some() {
            return;
        }
        let (Some(key), Some(data)) = (self.selected.clone(), self.data.as_ref()) else {
            return;
        };
        let Some(mut row) = self.stored_row(&key) else {
            return;
        };
        self.changes.apply_to(&key, &mut row, &data.columns);
        let columns = data.columns.clone();
        self.editor = Some(RowEditor::new(key, &row, &columns, window, cx));
        self.inspector_open = true;
        cx.notify();
    }

    /// Move the inspector's edits into the changeset. Does nothing while a
    /// field is invalid (the inspector shows why).
    fn save_draft(&mut self, cx: &mut Context<Self>) {
        if self.read_only().is_some() {
            return;
        }
        let (Some(editor), Some(data)) = (self.editor.as_ref(), self.data.as_ref()) else {
            return;
        };
        let Ok(draft) = editor.draft(&data.columns, cx) else {
            return;
        };
        let key = editor.key.clone();
        let columns = data.columns.clone();
        self.remember_original(&key);
        let Some(stored) = self.stored_row(&key) else {
            return;
        };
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
        if data.read_only_reason().is_some() {
            return None;
        }
        let key_index = data.single_key()?;
        (!self.changes.is_empty()).then(|| ApplyRequest {
            table: self.table.clone(),
            columns: data.columns.clone(),
            key_index,
            changes: self.changes.clone(),
            originals: self.originals.clone(),
        })
    }

    /// Send the changeset in one transaction, then reload the page.
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let (table, changes) = (self.table.clone(), self.changes.clone());
        backend::spawn(
            cx,
            move |b| b.apply(&table, &changes),
            |this, result, cx| {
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
                    Err(e) => {
                        this.toast = Some(Toast::Error(format!(
                            "Apply failed, nothing changed: {e:#}"
                        )))
                    }
                }
                cx.notify();
            },
        );
    }

    // ------------------------------------------------------------ rendering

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
            .child({
                let typed = self.where_input.read(cx).value().trim().to_string();
                let applied = !self.custom_where.is_empty() && typed == self.custom_where;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .mb(px(4.))
                    .child(div().font_family(mono()).text_size(px(12.)).text_color(c(SUBTLE)).child("WHERE"))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.where_input)
                                .id("where")
                                .h(px(28.))
                                .font_family(mono())
                                .text_size(px(12.))
                                .when(applied, |i| i.border_color(ca(0x5E6AD280))),
                        ),
                    )
                    .child(text(if applied { "Applied · clear and ↵ to remove" } else { "↵ to apply" }, 12., SUBTLE))
            })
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
                    .when(!on, |d| {
                        d.hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
                    })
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
        let more = if self.loading_more {
            "Loading more…"
        } else if self.next_page.is_some() {
            "Scroll for more"
        } else {
            "All rows loaded"
        };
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
                    btn_ghost(
                        "toggle-sql",
                        if self.show_pending_sql {
                            "Hide SQL"
                        } else {
                            "Show SQL"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_pending_sql = !this.show_pending_sql;
                        cx.notify();
                    })),
                )
                .child(
                    btn_ghost("discard", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.discard_all(cx))),
                )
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
            .child(div().ml_auto().child(more))
    }

    fn pending_sql(&self) -> Option<String> {
        let data = self.data.as_ref()?;
        let key_column = &data.columns[data.single_key()?];
        let lines = self.changes.to_sql(&self.table, &data.columns, key_column);
        Some(sql::transaction(&lines))
    }
}

impl CommandTarget for DataView {
    fn handle_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.blank {
            return false;
        }
        match command {
            Command::Dismiss if self.popup.is_some() => {
                self.popup = None;
                cx.notify();
            }
            Command::ToggleSplit => self.toggle_split(window, cx),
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
        if self.blank {
            return div()
                .id("data-empty")
                .test_support()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(text("No table open", 14., STRONG))
                .child(text("Pick a table in the explorer, or press ⌘K to search for one.", 13., SUBTLE))
                .into_any_element();
        }
        let query_sql = self.query().to_sql(&self.table);
        let left: AnyElement = if let Some(err) = &self.load_error {
            div()
                .flex_1()
                .p(px(20.))
                .child(notice(0xEB57570F, Some(0xEB575759)).child(text(err.clone(), 13., RED_SOFT)))
                .into_any_element()
        } else if self.data.is_none() {
            div().flex_1().p(px(20.)).child(text("Loading…", 13., SUBTLE)).into_any_element()
        } else {
            self.render_grid(cx).into_any_element()
        };
        let body = self.render_panes(left, cx);
        let pending_sql = (self.show_pending_sql && !self.changes.is_empty())
            .then(|| self.pending_sql())
            .flatten();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_tab_bar(Side::Left, cx))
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
            .into_any_element()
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
