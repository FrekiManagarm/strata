//! Data viewer: tables as editable grids, in tabs, optionally split.
//!
//! Flow: the view builds a [`TableQuery`] from the column filters, the
//! typed `WHERE` condition and the sort, the backend returns a page ([`TableData`]), and the grid shows
//! it with the [`ChangeSet`] overlaid. What is typed in the inspector and row
//! deletions only go into the changeset; Apply (⌘S) opens the confirmation
//! dialog, and confirming sends everything in one transaction.
//!
//! - [`grid`]: the table itself
//! - [`column_filter`]: the filter popover of a column header
//! - [`inspector`]: the row panel and its live fields
//! - [`new_rows`]: rows added from the grid
//! - [`apply_dialog`]: the confirmation overlay
//! - [`tabs`]: which tables are open in which pane
//! - [`lens`]: tab bars, breadcrumb, actions menu and the split layout
//! - [`side_pane`]: the split view's read-only right pane

pub mod apply_dialog;
mod column_filter;
mod grid;
#[cfg(test)]
mod grid_tests;
mod inspector;
mod lens;
mod new_rows;
mod side_pane;
mod tabs;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::app::keymap::Command;
use crate::backend;
use crate::ui::*;
use crate::views::CommandTarget;
use apply_dialog::ApplyRequest;
use column_filter::FilterPopover;
use inspector::RowEditor;
use lens::Popup;
use side_pane::SidePane;
use strata_core::catalog::CatalogNode;
use strata_core::changeset::{ChangeSet, DraftAction, DraftProposal, is_new_key};
use strata_core::query::{ColumnFilter, Filter, Sort, TableQuery};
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
    /// The table in the focused pane changed (the navigator highlights it).
    CurrentTable(TableRef),
    /// Scope the navigator (picked in the breadcrumb): a connection name,
    /// then optional database and schema node ids.
    Scope {
        connection: String,
        database: Option<String>,
        schema: Option<String>,
    },
    OpenPalette,
    /// Open a table the way the navigator does (vector tables go to the
    /// vector explorer).
    OpenTable { table: TableRef, vector: bool },
    /// Show the relations graph of row `key` of `table` (the inspector).
    OpenGraph { table: TableRef, key: RowKey },
}

/// What a left-pane tab keeps while another tab is shown.
#[derive(Default)]
struct Parked {
    column_filters: Vec<ColumnFilter>,
    custom_where: String,
    sort: Option<Sort>,
    selected: Option<RowKey>,
    changes: ChangeSet,
    originals: BTreeMap<RowKey, Row>,
    layout: Vec<String>,
}

/// Fetch the next page when fewer than this many loaded rows remain below
/// the last visible one.
const LOAD_AHEAD: usize = 100;

/// Most rows the grid keeps loaded. Every value is held as text, so a
/// table with large columns would otherwise grow without limit as you
/// scroll; past this, a filter or a sort narrows what to look at.
const MAX_LOADED_ROWS: usize = 100_000;

/// The query for the page after `data` (which holds `loaded` rows so far),
/// or `None` when it was the last one or the grid holds enough rows.
fn next_query(query: &TableQuery, data: &TableData, loaded: usize) -> Option<TableQuery> {
    if !data.has_more || loaded >= MAX_LOADED_ROWS {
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
    catalog: std::sync::Arc<[CatalogNode]>,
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
    /// Filters set from the column headers, in the order they were set.
    column_filters: Vec<ColumnFilter>,
    /// The open column filter, while `popup` is `Popup::Filter`.
    filter_popover: Option<FilterPopover>,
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
    /// The fields of the row in the inspector, when it can be edited.
    editor: Option<RowEditor>,
    /// Column whose value titles the inspector (picked by the user).
    title_column: Option<String>,

    // ---- drafts
    changes: ChangeSet,
    /// Stored version of every row with a draft, so the Apply dialog can show
    /// "from → to" even when a filter has since hidden the row.
    /// Pretty-printed JSON values shown in the inspector, by the hash of
    /// their text: parsing and printing a large document on every frame
    /// made scrolling and hovering lag.
    pretty_json: std::cell::RefCell<HashMap<u64, SharedString>>,
    originals: BTreeMap<RowKey, Row>,
    /// The columns `originals` and `written` have a value for, in order: the
    /// ones last loaded.
    layout: Vec<String>,
    /// The last row Apply inserted, as stored: the inspector shows it even
    /// when it isn't among the loaded rows. Dropped by the next reload.
    written: Option<(RowKey, Row)>,
    /// The table Apply is writing to: its drafts can't be sent again, nor
    /// changed, until it is done.
    applying: Option<TableRef>,
    show_pending_sql: bool,
    toast: Option<Toast>,
}

impl EventEmitter<DataEvent> for DataView {}

impl DataView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let where_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter with SQL: created_at > now() - interval '7 days'")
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
            catalog: std::sync::Arc::from([]),
            popup: None,
            popup_closed: None,
            side: None,
            split_pct: 55.,
            follow: true,
            dragging_tab: false,
            column_filters: vec![],
            filter_popover: None,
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
            title_column: None,
            changes: ChangeSet::default(),
            originals: BTreeMap::new(),
            pretty_json: Default::default(),
            written: None,
            layout: vec![],
            applying: None,
            show_pending_sql: false,
            toast: None,
        };
        if let Some(start) = start {
            this.column_filters = start.column_filters;
            this.sort = start.sort;
            this.selected = start.selected;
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

    /// Open `table` in the left pane, the one that edits, even if the right
    /// one has it.
    pub fn open_editable(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.focus = Side::Left;
        if self.tabs.right.contains(&table) {
            self.tabs.move_to(Side::Left, &table);
        }
        self.open_table(table, window, cx);
    }

    /// Open `table` on the row where `key_column = key` (back from the
    /// relations graph): the WHERE filter narrows the grid to it, and the
    /// inspector shows it.
    pub fn open_row(&mut self, table: TableRef, key_column: &str, key: RowKey, window: &mut Window, cx: &mut Context<Self>) {
        self.open_table(table, window, cx);
        let condition = format!("{} = {}", strata_core::sql::ident(key_column), strata_core::sql::quote(&key));
        self.where_input.update(cx, |input, cx| input.set_value(condition.clone(), window, cx));
        self.apply_where(condition, cx);
        self.inspector_open = true;
        self.select(key, cx);
    }

    /// Two panes side by side.
    pub fn is_split(&self) -> bool {
        self.side.is_some() && self.tabs.split()
    }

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

    pub fn set_catalog(&mut self, catalog: std::sync::Arc<[CatalogNode]>, cx: &mut Context<Self>) {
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
                column_filters: std::mem::take(&mut self.column_filters),
                custom_where: std::mem::take(&mut self.custom_where),
                sort: self.sort.take(),
                selected: self.selected.take(),
                changes: std::mem::take(&mut self.changes),
                originals: std::mem::take(&mut self.originals),
                layout: std::mem::take(&mut self.layout),
            },
        );
        let back = self.parked.remove(&table).unwrap_or_default();
        self.column_filters = back.column_filters;
        self.custom_where = back.custom_where;
        self.sort = back.sort;
        self.selected = back.selected;
        self.changes = back.changes;
        self.originals = back.originals;
        self.layout = back.layout;
        let typed = self.custom_where.clone();
        self.where_input.update(cx, |input, cx| input.set_value(typed, window, cx));
        self.filter_popover = None;
        self.title_column = None;
        self.data = None;
        self.load_error = None;
        self.references = None;
        self.references_error = None;
        self.editor = None;
        self.show_pending_sql = false;
        self.toast = None;
        self.reload(cx);
    }

    /// Whether any table on the connection `name` has drafts not yet
    /// applied: renaming or deleting it would lose them.
    pub fn has_drafts_on(&self, name: &str) -> bool {
        (self.table.connection == name && !self.changes.is_empty())
            || self.parked.iter().any(|(t, p)| t.connection == name && !p.changes.is_empty())
    }

    /// The connection `old` was renamed `new`: its tabs follow, drafts and
    /// filters included.
    pub fn rename_connection(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        if self.blank {
            return;
        }
        let fix = |mut t: TableRef| {
            if t.connection == old {
                t.connection = new.to_string();
            }
            t
        };
        self.tabs.rename_connection(old, new);
        self.parked = std::mem::take(&mut self.parked).into_iter().map(|(t, p)| (fix(t), p)).collect();
        if self.table.connection == old {
            self.table = fix(self.table.clone());
            self.reload(cx);
        }
        self.sync_side(cx);
        if let Some(table) = self.current_table() {
            cx.emit(DataEvent::CurrentTable(table.clone()));
        }
        cx.notify();
    }

    /// The connection `name` was deleted: its tabs close, and the screen
    /// goes back to blank when no other table is open.
    pub fn forget_connection(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.blank {
            return;
        }
        match self.tabs.without_connection(name) {
            Some(tabs) => {
                self.tabs = tabs;
                // Parks the deleted table if it was on screen; dropped below.
                self.sync_tabs(window, cx);
                self.parked.retain(|t, _| t.connection != name);
            }
            None => self.go_blank(window, cx),
        }
    }

    /// Back to the screen shown before any table is opened.
    fn go_blank(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = TableRef::new("", "");
        self.blank = true;
        self.tabs = Tabs::new(placeholder.clone());
        self.table = placeholder;
        self.parked.clear();
        self.popup = None;
        self.side = None;
        self.column_filters.clear();
        self.filter_popover = None;
        self.custom_where.clear();
        self.where_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.sort = None;
        self.data = None;
        self.loading = false;
        self.load_error = None;
        self.next_page = None;
        self.loading_more = false;
        // Drops any page still on its way.
        self.generation += 1;
        self.selected = None;
        self.references = None;
        self.references_error = None;
        self.editor = None;
        self.title_column = None;
        self.changes = ChangeSet::default();
        self.originals.clear();
        self.show_pending_sql = false;
        self.toast = None;
        cx.notify();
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
        let custom = (!self.custom_where.is_empty()).then(|| Filter::new("where", self.custom_where.clone()));
        TableQuery {
            filters: custom.into_iter().collect(),
            columns: self.column_filters.clone(),
            sort: self.sort.clone(),
            ..TableQuery::default()
        }
    }

    /// Fetch the first page for the current query, from the top.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.loading_more = false;
        self.next_page = None;
        self.written = None;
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
                        this.follow_columns();
                        // Its fields may hold older values.
                        this.editor = None;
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
        // (tables without one) mean nothing to the server, nor do the keys
        // of rows it doesn't have yet.
        if is_new_key(&key) || self.data.as_ref().is_some_and(|d| d.single_key().is_none()) {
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
    fn stored_row(&self, key: &str) -> Option<&Row> {
        self.originals
            .get(key)
            .or_else(|| self.data.as_ref()?.row_by_key(key))
            .or_else(|| self.written.as_ref().filter(|(k, _)| k == key).map(|(_, row)| row))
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

    fn set_sort(&mut self, column: &str, descending: bool, cx: &mut Context<Self>) {
        self.sort = Some(Sort {
            column: column.to_string(),
            descending,
        });
        self.reload(cx);
    }

    /// Clear every filter: the column ones and the typed condition.
    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.column_filters.clear();
        self.custom_where.clear();
        self.where_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.popup = None;
        self.reload(cx);
    }

    // ------------------------------------------------------------ drafts

    fn remember_original(&mut self, key: &str) {
        if !self.originals.contains_key(key)
            && let Some(row) = self.stored_row(key).cloned()
        {
            self.originals.insert(key.to_string(), row);
        }
    }

    fn toggle_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.read_only().is_some() || self.locked(cx) {
            return;
        }
        if is_new_key(key) {
            self.originals.remove(key);
        } else {
            self.remember_original(key);
        }
        self.changes.toggle_delete(key);
        self.forget_missing_selection(cx);
        self.editor = None;
        self.toast = None;
        cx.notify();
    }

    /// Add the rows of a console write to the drafts of its table, which is
    /// opened: drafts never wait where nothing shows them. Returns how many
    /// new rows wait there in all; `Err` says why these can't be added.
    pub fn stage_draft(&mut self, draft: &DraftProposal, window: &mut Window, cx: &mut Context<Self>) -> Result<usize, String> {
        let Some(key_index) = paging_key(&draft.columns).and_then(|k| draft.columns.iter().position(|c| c.name == k.name)) else {
            return Err(format!("{} needs a single-column primary key for its rows to become a draft.", draft.table));
        };
        if self.applying.as_ref() == Some(&draft.table) {
            return Err(format!(
                "The last changes to {} are still being applied. Nothing was drafted: run this again in a moment.",
                draft.table
            ));
        }
        self.open_editable(draft.table.clone(), window, cx);

        // The console just read the table: its columns are the current ones.
        let names: Vec<String> = draft.columns.iter().map(|c| c.name.clone()).collect();
        if self.layout.is_empty() {
            self.layout = names.clone();
        }
        for row in draft.rows.iter().filter(|r| !matches!(r.action, DraftAction::Insert(_))) {
            let key = row.stored.values[key_index].clone().unwrap_or_default();
            let fresh = |name: &String| names.iter().position(|n| n == name).and_then(|i| row.stored.values[i].clone());
            match self.originals.entry(key) {
                Entry::Vacant(e) => {
                    e.insert(Row { values: self.layout.iter().map(fresh).collect() });
                }
                // Drafted before: only the cells set again were read again.
                Entry::Occupied(mut e) => {
                    let DraftAction::Update(cells) = &row.action else { continue };
                    for (name, _) in cells {
                        if let Some(i) = self.layout.iter().position(|n| n == name) {
                            e.get_mut().values[i] = fresh(name);
                        }
                    }
                }
            }
        }
        let new_before = self.changes.insert_count();
        draft.stage_into(&mut self.changes);
        for row in &self.changes.new_rows()[new_before..] {
            self.originals.insert(row.key.clone(), Row { values: vec![None; self.layout.len()] });
        }
        self.originals.retain(|key, _| is_new_key(key) || self.changes.is_edited(key) || self.changes.is_deleted(key));
        self.editor = None;
        self.toast = None;
        let added = self.changes.new_rows().get(new_before).map(|r| r.key.clone());
        let first = added.or_else(|| draft.rows.iter().filter_map(|r| r.stored.values[key_index].clone()).find(|k| self.originals.contains_key(k)));
        if let Some(key) = first {
            if let Some(at) = self.position_of(&key).filter(|_| is_new_key(&key)) {
                self.grid_scroll.scroll_to_item(at, ScrollStrategy::Center);
            }
            self.select(key, cx);
        }
        if self.layout != names {
            self.reload(cx);
        }
        cx.notify();
        Ok(self.changes.insert_count())
    }

    fn discard_all(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        self.changes.clear();
        self.originals.clear();
        self.forget_missing_selection(cx);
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
        if self.applying.is_some() {
            return;
        }
        self.applying = Some(self.table.clone());
        let (table, changes) = (self.table.clone(), self.changes.clone());
        let applied_to = table.clone();
        backend::spawn(
            cx,
            move |b| b.apply(&table, &changes),
            move |this, result, cx| {
                this.applying = None;
                match result {
                    Ok(mut report) => {
                        let counts = count_rows(&[(report.inserted.len(), "added"), (report.updated, "updated"), (report.deleted, "deleted")]);
                        this.applied(&applied_to, report.inserted.pop(), cx);
                        this.toast = Some(Toast::Success(format!("Applied: {counts}.")));
                    }
                    // Show what is there now, for the user to compare.
                    Err(e) if matches!(e.downcast_ref(), Some(strata_db::Error::Unknown(_))) => {
                        if applied_to == this.table {
                            this.reload(cx);
                        }
                        this.toast = Some(Toast::Error(format!("{e:#}")));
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

    /// The filter field and the sort above the grid. The field lists the
    /// column filters, then takes a free condition applied with Enter.
    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.where_input.read(cx).value().trim().to_string();
        let waiting = typed != self.custom_where;
        let filtered = !self.column_filters.is_empty() || !self.custom_where.is_empty();
        let columns = self.data.as_ref().map(|d| d.columns.as_slice()).unwrap_or_default();
        let chips: Vec<AnyElement> = self
            .column_filters
            .iter()
            .map(|f| {
                let index = columns.iter().position(|col| col.name == f.column);
                let column = f.column.clone();
                let condition = f.sql();
                div()
                    .id(SharedString::from(format!("chip-{}", f.column)))
                    .flex()
                    .min_w(px(64.))
                    .items_center()
                    .gap(px(2.))
                    .h(px(22.))
                    .max_w(px(300.))
                    .pl(px(8.))
                    .pr(px(2.))
                    .rounded(px(7.))
                    .bg(ca(ACCENT_WASH))
                    .font_family(mono())
                    .text_size(px(12.))
                    .text_color(c(ACCENT_SOFT))
                    .cursor_pointer()
                    .child(div().min_w_0().truncate().child(condition.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("chip-remove-{}", f.column)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded(px(6.))
                            .hover(|s| s.bg(ca(ACCENT_EDGE)))
                            .child(Icon::new(IconName::X).size(px(11.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.set_column_filter(&column, None, cx);
                            })),
                    )
                    .tooltip(tip(condition))
                    .when_some(index, |d, i| d.on_click(cx.listener(move |this, _, window, cx| this.toggle_column_filter(i, window, cx))))
                    .into_any_element()
            })
            .collect();
        let sort = match (&self.sort, self.data.as_ref().and_then(|d| d.single_key().map(|k| d.columns[k].name.clone()))) {
            (Some(s), _) => Some((s.column.clone(), s.descending)),
            (None, Some(key)) => Some((key, false)),
            (None, None) => None,
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .px(px(PAD))
            .pb(px(10.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .pl(px(9.))
                    .pr(px(4.))
                    .overflow_hidden()
                    .rounded(px(8.))
                    .bg(c(WELL))
                    .child(icon(IconName::Funnel, 13., if filtered { ACCENT2 } else { DIM }))
                    .when(!chips.is_empty(), |d| {
                        d.child(
                            div()
                                .id("column-filters-sql")
                                .flex()
                                .min_w(px(60.))
                                .max_w(relative(0.75))
                                .gap(px(4.))
                                .overflow_x_scroll()
                                .children(chips),
                        )
                    })
                    .child(
                        div().flex_1().min_w(px(70.)).child(
                            input_h(Input::new(&self.where_input), 28.)
                                .id("where")
                                .appearance(false)
                                .px_0()
                                .font_family(mono())
                                .text_size(px(12.))
                                .when(!self.custom_where.is_empty() && !waiting, |i| i.text_color(c(ACCENT_SOFT))),
                        ),
                    )
                    .when(waiting, |d| d.child(kbd("↵ to apply").px(px(6.))))
                    .when(filtered, |d| {
                        d.child(
                            row_icon_btn("clear-filters", IconName::X, false)
                                .tooltip(tip("Clear all filters"))
                                .on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx))),
                        )
                    }),
            )
            .children(sort.map(|(column, descending)| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.5))
                    .text_color(c(SUBTLE))
                    .child("Sorted by")
                    .child(mono_text(column, 12., TEXT))
                    .child(icon(if descending { IconName::ArrowDown } else { IconName::ArrowUp }, 12., SUBTLE))
            }))
    }

    /// The drafts not yet sent: how many, their SQL, and the way to drop or
    /// apply them.
    fn render_pending(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.changes.is_empty() {
            return None;
        }
        let changes = &self.changes;
        let detail = count_rows(&[(changes.insert_count(), "added"), (changes.update_count(), "updated"), (changes.delete_count(), "deleted")]);
        Some(
            appear(
                action_bar()
                    .id("pending")
                    .mx(px(GAP))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(ca(ACCENT_EDGE))
                    .bg(c(DRAFT_BG))
                    .child(led(ACCENT, 7.))
                    .child(text(plural(self.changes.pending_count(), "unsaved change"), 13., STRONG).flex_none().font_weight(FontWeight::MEDIUM))
                    .child(text(detail, 12.5, MUTED).min_w_0().truncate())
                    .child(div().flex_1())
                    .child(btn_ghost("toggle-sql", if self.show_pending_sql { "Hide SQL" } else { "Show SQL" }).on_click(cx.listener(|this, _, _, cx| {
                        this.show_pending_sql = !this.show_pending_sql;
                        cx.notify();
                    })))
                    .child(btn("discard", "Discard").on_click(cx.listener(|this, _, _, cx| this.discard_all(cx))))
                    .child(btn_primary("apply", "Review and apply…").tooltip("⌘S").on_click(cx.listener(|this, _, window, cx| this.review(window, cx)))),
                "pending-in",
            ),
        )
    }

    fn render_footer(&self) -> impl IntoElement {
        let shown = self.data.as_ref().map(|d| d.rows.len()).unwrap_or(0);
        let elapsed = self.data.as_ref().map(|d| d.elapsed_ms).unwrap_or(0);
        let capped = self.data.as_ref().is_some_and(|d| d.has_more) && shown >= MAX_LOADED_ROWS;
        let more = if self.loading_more {
            "Loading more…"
        } else if self.next_page.is_some() {
            "Scroll for more"
        } else if capped {
            "First 100,000 rows: filter or sort to see others"
        } else {
            "All rows loaded"
        };
        let loaded = if shown == 1 { "1 row loaded".into() } else { format!("{} rows loaded", thousands(shown as u64)) };
        status_bar()
            .child(loaded)
            .child(format!("{elapsed} ms"))
            .children(self.toast.as_ref().map(|t| match t {
                Toast::Success(m) => text(m.clone(), 12., GREEN_SOFT),
                Toast::Error(m) => text(m.clone(), 12., RED_SOFT),
            }.min_w_0().truncate()))
            .child(div().ml_auto().flex_none().child(more))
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
            Command::Apply | Command::Submit if !self.changes.is_empty() => self.review(window, cx),
            Command::InsertRow if self.can_insert() => self.insert_row(window, cx),
            Command::DuplicateRow if self.can_insert() => self.duplicate_row(window, cx),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blank {
            return pane()
                .size_full()
                .child(empty_state(IconName::Table2, "No table open", "Pick a table in the sidebar, or press ⌘K to search for one."))
                .id("data-empty")
                .test_support()
                .into_any_element();
        }
        self.sync_editor(window, cx);
        let left: AnyElement = if let Some(err) = &self.load_error {
            div()
                .flex_1()
                .p(px(20.))
                .child(notice(RED_WASH, Some(RED_EDGE)).child(text(err.clone(), 13., RED_SOFT)))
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

        let screen = pane()
            .size_full()
            .child(self.render_tab_bar(Side::Left, cx))
            .child(self.render_header(cx))
            .child(self.render_filters(cx))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .children(pending_sql.map(|s| {
                div()
                    .id("pending-sql")
                    .flex_none()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(c(BORDER))
                    .child(code_block().rounded_none().px(px(PAD)).child(sql_text(s)))
            }))
            .children(self.render_pending(cx))
            .child(self.render_footer())
            .into_any_element();
        let panes = self.render_split(screen, cx);
        let inspector = (self.inspector_open && self.data.is_some()).then(|| appear(div().flex_none().h_full().child(self.render_inspector(cx)), "inspector-in"));
        div()
            .size_full()
            .flex()
            .gap(px(GAP))
            .child(div().flex_1().min_w_0().h_full().child(panes))
            .children(inspector)
            .into_any_element()
    }
}

/// `2 rows added, 1 row deleted`, leaving out the zeros.
fn count_rows(counts: &[(usize, &str)]) -> String {
    let some = counts.iter().filter(|(n, _)| *n > 0);
    some.map(|(n, what)| format!("{} {what}", plural(*n, "row"))).collect::<Vec<_>>().join(", ")
}

/// `1248903` → `1,248,903`.
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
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
