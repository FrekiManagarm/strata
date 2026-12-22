//! The navigator: one connection's databases and schemas (a row of chips
//! each) above the picked schema's tables, in one column, on the data screen.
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
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavigatorEvent> for Navigator {}

const WIDTH: f32 = 232.;
/// Tallest a row of chips gets before it scrolls (four lines).
const CHIPS_MAX_H: f32 = 108.;

/// The connection, database and schema the navigator shows, by name.
pub struct Context3 {
    pub connection: String,
    pub database: Option<String>,
    pub schema: Option<String>,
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

    /// Where the navigator is, by name, for the header channels.
    pub fn context(&self) -> Option<Context3> {
        let scope = self.scope()?;
        Some(Context3 {
            connection: scope.connection.name().to_string(),
            database: scope.database.map(|d| d.label.clone()),
            schema: scope.schema.map(|s| s.label.clone()),
        })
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
        if self.database.as_deref() != Some(&id) {
            self.database = Some(id);
            self.schema = None;
            cx.notify();
        }
    }

    fn pick_schema(&mut self, id: String, cx: &mut Context<Self>) {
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

    /// The databases and the picked one's schemas, as chips.
    fn render_scope(&self, scope: &Scope, cx: &mut Context<Self>) -> Div {
        let head = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .px(px(10.))
            .pt(px(10.))
            .pb(px(8.))
            .border_b_1()
            .border_color(c(DIVIDER));
        if let Some(err) = scope.connection.error() {
            return head
                .gap(px(4.))
                .child(text(err.label.clone(), 12., RED_SOFT))
                .child(text(err.meta.clone(), 11.5, SUBTLE));
        }
        let databases = scope.connection.databases().into_iter().map(|db| {
            let on = scope.database.is_some_and(|d| d.id == db.id);
            let id = db.id.clone();
            nav_chip(SharedString::from(format!("nav-db-{}", db.id)), on, db.label.clone())
                .tooltip(tip(format!("{} · {}", db.label, count(catalog::schemas(db).len(), "schema"))))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_database(id.clone(), cx)))
        });
        let schemas = scope.database.map(catalog::schemas).unwrap_or_default().into_iter().map(|s| {
            let on = scope.schema.is_some_and(|x| x.id == s.id);
            let id = s.id.clone();
            nav_chip(SharedString::from(format!("nav-s-{}", s.id)), on, s.label.clone())
                .tooltip(tip(format!("{} · {}", s.label, count(catalog::schema_tables(s).len(), "table"))))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_schema(id.clone(), cx)))
        });
        head.child(chip_group("Database").child(chip_list("nav-database-chips").children(databases)))
            .child(chip_group("Schema").child(chip_list("nav-schema-chips").children(schemas)))
    }

    fn render_tables(&self, scope: &Scope, cx: &mut Context<Self>) -> Div {
        let mut out: Vec<AnyElement> = vec![];
        let query = self.search.read(cx).value().trim().to_lowercase();
        match scope.schema {
            None => out.push(div().px(px(6.)).child(text("No schema to show.", 12., SUBTLE)).into_any_element()),
            Some(schema) => {
                let tables: Vec<_> = catalog::schema_tables(schema)
                    .into_iter()
                    .filter(|e| query.is_empty() || e.table.name.to_lowercase().contains(&query))
                    .collect();
                for e in &tables {
                    out.push(self.table_row(e.table, e.vector, &e.node.meta, cx));
                }
                if tables.is_empty() {
                    out.push(div().px(px(6.)).py(px(6.)).child(text("No table matches.", 12., SUBTLE)).into_any_element());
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
                            .gap(px(6.))
                            .px(px(6.))
                            .pt(px(12.))
                            .pb(px(4.))
                            .cursor_pointer()
                            .child(lab(format!("Views {}", views.len())))
                            .child(icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, 10., DIM))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.views_open = !this.views_open;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                    if open {
                        for e in views {
                            out.push(self.table_row(e.table, e.vector, &e.node.meta, cx));
                        }
                    }
                }
            }
        }
        let filter = div().px(px(6.)).pb(px(4.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(8.))
                .bg(c(WELL))
                .child(icon(IconName::Search, 12., SUBTLE))
                .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false).text_size(px(12.))))
                .child(kbd("⌘P")),
        );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(lab("Tables").text_size(px(9.5)).px(px(12.)).pt(px(8.)).pb(px(4.)))
            .child(filter)
            .child(div().id("nav-tables-list").flex_1().min_h_0().px(px(6.)).pb(px(8.)).overflow_y_scrollbar().children(out))
    }

    fn table_row(&self, table: &TableRef, vector: bool, count: &str, cx: &mut Context<Self>) -> AnyElement {
        let on = self.current.as_ref() == Some(table);
        let opened = table.clone();
        nav_row(
            SharedString::from(format!("lt-{}.{}.{}", table.connection, table.schema, table.name)),
            on,
            table.name.clone(),
            count.to_string(),
        )
        .when(vector, |d| {
            d.child(
                div()
                    .flex_none()
                    .px(px(4.))
                    .rounded(px(3.))
                    .bg(if on { ca(0xFFFFFF26) } else { ca(0x7C3AED1A) })
                    .text_color(c(if on { 0xFFFFFF } else { PURPLE }))
                    .text_size(px(9.5))
                    .child("vec"),
            )
        })
        .on_click(cx.listener(move |this, _, _, cx| this.open_table(opened.clone(), vector, cx)))
        .into_any_element()
    }
}

impl Render for Navigator {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = module().flex_none().w(px(WIDTH)).h_full().flex().flex_col();
        let Some(scope) = self.scope() else {
            return nav.child(
                div().p(px(16.)).flex().flex_col().gap(px(10.)).child(lab("Databases")).child(text("No connection yet.", 13., MUTED)),
            );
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

/// `1 table`, `3 tables`.
fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A caption above its chips.
fn chip_group(label: &'static str) -> Div {
    div().flex().flex_col().gap(px(5.)).child(lab(label).text_size(px(9.5)))
}

/// Wrapping chips; past [`CHIPS_MAX_H`] they scroll, so a server with many
/// databases or schemas leaves room for the tables.
fn chip_list(id: &'static str) -> Stateful<Div> {
    div().id(id).flex().flex_wrap().gap(px(4.)).max_h(px(CHIPS_MAX_H)).overflow_y_scroll()
}

/// A database or a schema: black when picked.
fn nav_chip(id: SharedString, on: bool, label: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .max_w_full()
        .h(px(24.))
        .px(px(9.))
        .rounded(px(12.))
        .cursor_pointer()
        .bg(c(if on { INK } else { WELL }))
        .when(!on, |d| d.hover(|s| s.bg(c(KEY_BG))))
        .font_family(mono())
        .text_size(px(11.5))
        .text_color(c(if on { 0xFFFFFF } else { TEXT }))
        .child(div().min_w_0().truncate().child(label))
}

/// A table: mono label, row count on the right; black when open.
fn nav_row(id: SharedString, on: bool, label: String, meta: String) -> Stateful<Div> {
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
        .bg(if on { c(INK) } else { ca(0) })
        .when(!on, |d| d.hover(|s| s.bg(c(HOVER))))
        .font_family(mono())
        .text_size(px(12.))
        .text_color(c(if on { 0xFFFFFF } else { TEXT }))
        .child(div().min_w_0().truncate().child(label))
        .child(div().ml_auto().flex_none().text_size(px(10.5)).text_color(c(if on { FAINT } else { DIM })).child(meta))
}
