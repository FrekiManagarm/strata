//! The navigator: one connection's database and schema (a picker each) above
//! the picked schema's tables, in the sidebar.
//!
//! The navigator owns the catalog (loaded from the backend) and which
//! connection, database and schema it shows. Picking a database shows its
//! schemas, picking a schema fills the table list, and picking a table opens
//! it. The list has a filter (`⌘P`, Enter opens the first match) and the
//! schema's views folded underneath.
//!
//! It never changes the app itself: it emits [`NavigatorEvent`]s and the
//! workspace decides what happens.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::shell::sidebar_row;
use crate::backend;
use crate::ui::*;
use strata_core::catalog::{self, CatalogNode, ConnectionEntry};
use strata_core::table::TableRef;

/// What the user asked for from the navigator.
pub enum NavigatorEvent {
    OpenTable { table: TableRef, vector: bool },
    /// The catalog was (re)loaded.
    CatalogChanged,
}

pub struct Navigator {
    /// Shared with the data view, never copied: it holds every table's
    /// columns, keys and indexes.
    catalog: std::sync::Arc<[CatalogNode]>,

    // ---- scope (names and node ids; resolved against the catalog on every
    // render so a reload never leaves them dangling)
    connection: Option<String>,
    database: Option<String>,
    schema: Option<String>,
    /// The table open in the data viewer's focused pane.
    current: Option<TableRef>,
    views_open: bool,
    picker: Option<Picker>,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavigatorEvent> for Navigator {}

/// The picker open under the scope line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Database,
    Schema,
}

/// Where the navigator is, by node id: what the switchboard and the recent
/// contexts (`⌃Tab`) go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub connection: String,
    pub database: Option<String>,
    pub schema: Option<String>,
}

impl Navigator {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter tables…"));
        let subscriptions = vec![cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
            // Enter opens the first match.
            InputEvent::PressEnter { .. } => this.open_first_match(cx),
            _ => cx.notify(),
        })];
        let mut this = Self {
            catalog: std::sync::Arc::from([]),
            connection: None,
            database: None,
            schema: None,
            current: None,
            views_open: false,
            picker: None,
            search,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// Reload the catalog from the backend.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        backend::spawn(
            cx,
            |b| b.catalog(),
            |this, result, cx| {
                match result {
                    Ok(catalog) => {
                        this.catalog = catalog.into();
                        if let Some(t) = this.current.clone() {
                            this.follow_table(&t);
                        }
                        cx.emit(NavigatorEvent::CatalogChanged);
                    }
                    Err(e) => eprintln!("strata: could not load the catalog: {e:#}"),
                }
                cx.notify();
            },
        );
    }

    pub fn catalog(&self) -> &std::sync::Arc<[CatalogNode]> {
        &self.catalog
    }

    /// The name of the connection it shows.
    pub fn connection(&self) -> Option<String> {
        self.scope().map(|s| s.connection.name().to_string())
    }

    /// Where the navigator is, by node id.
    pub fn place(&self) -> Option<Place> {
        let scope = self.scope()?;
        Some(Place {
            connection: scope.connection.name().to_string(),
            database: scope.database.map(|d| d.id.clone()),
            schema: scope.schema.map(|s| s.id.clone()),
        })
    }

    /// Put the cursor in the table filter (`⌘P`).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Highlight `table` and scope the navigator to where it lives.
    pub fn set_current_table(&mut self, table: &TableRef, cx: &mut Context<Self>) {
        self.current = Some(table.clone());
        self.follow_table(table);
        cx.notify();
    }

    /// Scope the navigator to a connection, and optionally a database and
    /// schema (node ids). `None` falls back to the first one.
    pub fn set_scope(&mut self, connection: String, database: Option<String>, schema: Option<String>, cx: &mut Context<Self>) {
        self.connection = Some(connection);
        self.database = database;
        self.schema = schema;
        cx.notify();
    }

    /// The connection `old` was renamed `new`: stay on it.
    pub fn rename_connection(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        if self.connection.as_deref() == Some(old) {
            self.connection = Some(new.to_string());
        }
        if let Some(t) = self.current.as_mut().filter(|t| t.connection == old) {
            t.connection = new.to_string();
        }
        cx.notify();
    }

    /// The connection `name` was deleted: move to another one.
    pub fn forget_connection(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.connection.as_deref() == Some(name) {
            (self.connection, self.database, self.schema) = (None, None, None);
        }
        if self.current.as_ref().is_some_and(|t| t.connection == name) {
            self.current = None;
        }
        cx.notify();
    }

    fn follow_table(&mut self, table: &TableRef) {
        if let Some(path) = catalog::locate(&self.catalog, table) {
            self.connection = Some(path.connection.name().to_string());
            self.database = Some(path.database.id.clone());
            self.schema = Some(path.schema.id.clone());
        }
    }

    fn pick_database(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        if self.database.as_deref() != Some(&id) {
            self.database = Some(id);
            self.schema = None;
        }
        cx.notify();
    }

    fn pick_schema(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.schema = Some(id);
        cx.notify();
    }

    fn open_table(&mut self, table: TableRef, vector: bool, cx: &mut Context<Self>) {
        cx.emit(NavigatorEvent::OpenTable { table, vector });
    }

    fn open_first_match(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let hit = self.scope().and_then(|s| {
            let schema = s.schema?;
            catalog::schema_tables(schema)
                .into_iter()
                .find(|e| e.table.name.to_lowercase().contains(&query))
                .map(|e| (e.table.clone(), e.vector))
        });
        if let Some((table, vector)) = hit {
            self.open_table(table, vector, cx);
        }
    }

    /// The connection, database and schema the navigator shows.
    fn scope(&self) -> Option<Scope<'_>> {
        let connections = catalog::connections(&self.catalog);
        let i = self
            .connection
            .as_deref()
            .and_then(|name| connections.iter().position(|c| c.name() == name))
            .unwrap_or(0);
        let connection = connections.into_iter().nth(i)?;
        let databases = connection.databases();
        let database = self
            .database
            .as_deref()
            .and_then(|id| databases.iter().find(|d| d.id == id).copied())
            .or_else(|| databases.first().copied());
        let schema = database.and_then(|db| {
            let schemas = catalog::schemas(db);
            self.schema
                .as_deref()
                .and_then(|id| schemas.iter().find(|s| s.id == id).copied())
                .or_else(|| schemas.iter().find(|s| s.label == "public").copied())
                .or_else(|| schemas.first().copied())
        });
        Some(Scope {
            connection,
            database,
            schema,
        })
    }

    // ------------------------------------------------------------ rendering

    /// The database and the schema, each a picker.
    fn render_scope(&self, scope: &Scope, cx: &mut Context<Self>) -> Div {
        let line = div().flex().flex_none().gap(px(6.)).px(px(8.)).pt(px(12.)).pb(px(8.));
        if let Some(err) = scope.connection.error() {
            return line
                .flex_col()
                .gap(px(4.))
                .px(px(16.))
                .child(text(err.label.clone(), 12.5, RED_SOFT))
                .child(text(err.meta.clone(), 12., SUBTLE));
        }
        let databases = scope
            .connection
            .databases()
            .into_iter()
            .map(|db| {
                let on = scope.database.is_some_and(|d| d.id == db.id);
                let id = db.id.clone();
                picker_row(format!("nav-db-{}", db.id), on, db.label.clone(), plural(catalog::schemas(db).len(), "schema"))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_database(id.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        let schemas = scope
            .database
            .map(catalog::schemas)
            .unwrap_or_default()
            .into_iter()
            .map(|s| {
                let on = scope.schema.is_some_and(|x| x.id == s.id);
                let id = s.id.clone();
                picker_row(format!("nav-s-{}", s.id), on, s.label.clone(), plural(catalog::schema_tables(s).len(), "table"))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_schema(id.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        let named = |node: Option<&CatalogNode>| node.map_or_else(|| "none".to_string(), |n| n.label.clone());
        line.child(self.render_picker(Picker::Database, "Database", IconName::Database, named(scope.database), databases, cx))
            .child(self.render_picker(Picker::Schema, "Schema", IconName::Layers, named(scope.schema), schemas, cx))
    }

    fn render_picker(
        &self,
        picker: Picker,
        kind: &'static str,
        ic: IconName,
        label: String,
        options: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.picker == Some(picker);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id(kind)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .w_full()
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .bg(c(if open { LINE } else { CHIP_HOVER }))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(LINE)))
                    .text_size(px(12.5))
                    .child(icon(ic, 13., SUBTLE))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(icon(IconName::ChevronsUpDown, 12., DIM))
                    .tooltip(tip(kind))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picker = if this.picker == Some(picker) { None } else { Some(picker) };
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                let panel = popover()
                    .w(px(228.))
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        if this.picker == Some(picker) {
                            this.picker = None;
                            cx.notify();
                        }
                    }))
                    .child(lab(kind).px(px(8.)).pt(px(5.)).pb(px(4.)))
                    // A server with many databases scrolls inside the panel.
                    .child(div().id("picker-options").max_h(px(300.)).overflow_y_scrollbar().children(options));
                d.child(
                    div()
                        .absolute()
                        .top(px(32.))
                        .left_0()
                        .child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(appear(panel, "picker"))).with_priority(1)),
                )
            })
    }

    fn render_tables(&self, scope: &Scope, cx: &mut Context<Self>) -> Div {
        let mut out: Vec<AnyElement> = vec![];
        let query = self.search.read(cx).value().trim().to_lowercase();
        let note = |s: &'static str| div().px(px(8.)).py(px(6.)).child(text(s, 12.5, SUBTLE)).into_any_element();
        match scope.schema {
            None => out.push(note("No schema to show.")),
            Some(schema) => {
                let tables: Vec<_> = catalog::schema_tables(schema)
                    .into_iter()
                    .filter(|e| query.is_empty() || e.table.name.to_lowercase().contains(&query))
                    .collect();
                for e in &tables {
                    let ic = if e.vector { IconName::ChartScatter } else { IconName::Table2 };
                    out.push(self.table_row(e.table, e.vector, ic, &e.node.meta, cx));
                }
                if tables.is_empty() {
                    out.push(note(if query.is_empty() { "No table in this schema." } else { "No table matches." }));
                }
                // Views open like tables; the label folds them out.
                let views: Vec<_> = catalog::schema_extras(schema)
                    .into_iter()
                    .flat_map(|(folder, _)| catalog::tables(&folder.children))
                    .collect();
                if !views.is_empty() && query.is_empty() {
                    let open = self.views_open;
                    out.push(
                        div()
                            .id("nav-views")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .pt(px(12.))
                            .pb(px(4.))
                            .cursor_pointer()
                            .child(lab("Views"))
                            .child(text(views.len().to_string(), 11.5, DIM))
                            .child(icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, 12., DIM))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.views_open = !this.views_open;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                    if open {
                        for e in views {
                            out.push(self.table_row(e.table, e.vector, IconName::Eye, &e.node.meta, cx));
                        }
                    }
                }
            }
        }
        let filter = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .mx(px(8.))
            .mb(px(8.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(c(CHIP_HOVER))
            .child(icon(IconName::Search, 13., SUBTLE))
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false).px_0().text_size(px(12.5))))
            .child(kbd("⌘P"));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(filter)
            .child(div().id("nav-tables-list").flex_1().min_h_0().px(px(8.)).pb(px(8.)).overflow_y_scrollbar().children(out))
    }

    /// A table or view, with its row count.
    fn table_row(&self, table: &TableRef, vector: bool, ic: IconName, count: &str, cx: &mut Context<Self>) -> AnyElement {
        let on = self.current.as_ref() == Some(table);
        let opened = table.clone();
        sidebar_row(SharedString::from(format!("lt-{}.{}.{}", table.connection, table.schema, table.name)), on)
            .child(icon(ic, 14., if on { MUTED } else { DIM }))
            .child(div().min_w_0().truncate().child(table.name.clone()))
            .child(div().ml_auto().flex_none().text_size(px(11.5)).font_weight(FontWeight::NORMAL).text_color(c(DIM)).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.open_table(opened.clone(), vector, cx)))
            .into_any_element()
    }
}

impl Render for Navigator {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = div().flex_1().min_h_0().w_full().flex().flex_col();
        let Some(scope) = self.scope() else {
            return nav.child(div().px(px(16.)).py(px(12.)).child(text("No connection yet.", 12.5, SUBTLE)));
        };
        nav.child(self.render_scope(&scope, cx)).child(self.render_tables(&scope, cx))
    }
}

/// What the navigator is scoped to.
struct Scope<'a> {
    connection: ConnectionEntry<'a>,
    database: Option<&'a CatalogNode>,
    schema: Option<&'a CatalogNode>,
}

/// A database or a schema in its picker.
fn picker_row(id: String, on: bool, label: String, meta: String) -> Stateful<Div> {
    menu_row(SharedString::from(id), on)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(div().flex_none().text_size(px(11.5)).text_color(c(DIM)).child(meta))
}
