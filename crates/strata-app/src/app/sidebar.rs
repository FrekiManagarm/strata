//! Left navigation: the rail, and on the data screen the schema panel.
//!
//! - The rail (56px, or 212px with labels, `⌘B`) holds the views and the saved
//!   connections. Picking a connection scopes the schema panel to it.
//! - The schema panel lists one schema's tables, with a "Jump to table"
//!   search (`⌘P`) and the current table's columns underneath it.
//!
//! The sidebar owns this UI state and loads the catalog from the backend. It
//! never changes the app itself: it emits [`SidebarEvent`]s and the
//! workspace decides what happens.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::animation::cubic_bezier;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::Route;
use crate::backend;
use crate::ui::*;
use strata_core::catalog::{self, Badge, CatalogNode, ConnectionEntry, NodeKind};
use strata_core::table::TableRef;

/// What the user asked for from the sidebar.
pub enum SidebarEvent {
    Navigate(Route),
    OpenTable { table: TableRef, vector: bool },
    NewConnection,
    /// Edit the saved connection with this name.
    EditConnection(String),
    OpenPalette,
    /// The catalog was (re)loaded.
    CatalogChanged,
}

pub struct Sidebar {
    /// Shared with the data view, never copied: it holds every table's
    /// columns, keys and indexes.
    catalog: std::sync::Arc<[CatalogNode]>,
    /// The view highlighted in the rail; the schema panel shows on Data only.
    route: Route,
    /// Pending agent sessions, shown as a badge on "Agent review".
    pending_agents: usize,
    /// Rail with labels (212px) rather than icons (56px).
    wide: bool,
    /// Bumped on every rail toggle so the widening animation replays.
    rail_round: usize,

    // ---- schema panel scope (names and node ids; resolved against the
    // catalog on every render so a reload never leaves them dangling)
    connection: Option<String>,
    database: Option<String>,
    schema: Option<String>,
    /// The table open in the data viewer's focused pane.
    current: Option<TableRef>,
    /// Whether the current table's columns are shown under it.
    peek: bool,
    views_open: bool,
    /// No database connected yet: the views are disabled and "New
    /// connection" stands out.
    welcome: bool,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

/// Views in the rail, in order, with the shortcut shown in the wide rail.
const NAV: [(Route, &str, IconName, Option<&str>); 4] = [
    (Route::Data, "Data", IconName::Table, None),
    (Route::Console, "SQL console", IconName::SquareTerminal, Some("⌘E")),
    (Route::Agents, "Agent review", IconName::Sparkles, None),
    (Route::Vectors, "Vectors", IconName::ChartScatter, None),
];

const RAIL_W: f32 = 56.;
const RAIL_WIDE_W: f32 = 212.;
const PANEL_W: f32 = 252.;
/// Space left above the rail and the schema panel for the traffic lights.
const TITLEBAR: f32 = 38.;

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Jump to table…"));
        let subscriptions = vec![cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
            // Enter opens the first match.
            InputEvent::PressEnter { .. } => this.open_first_match(cx),
            _ => cx.notify(),
        })];
        let mut this = Self {
            catalog: std::sync::Arc::from([]),
            route: Route::Data,
            pending_agents: 0,
            wide: false,
            rail_round: 0,
            connection: None,
            database: None,
            schema: None,
            current: None,
            peek: true,
            views_open: false,
            welcome: false,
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
                        cx.emit(SidebarEvent::CatalogChanged);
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

    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.route = route;
        cx.notify();
    }

    /// Disable the views while the welcome screen is shown.
    pub fn set_welcome(&mut self, welcome: bool, cx: &mut Context<Self>) {
        self.welcome = welcome;
        cx.notify();
    }

    pub fn set_pending_agents(&mut self, count: usize, cx: &mut Context<Self>) {
        self.pending_agents = count;
        cx.notify();
    }

    pub fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        self.wide = !self.wide;
        self.rail_round += 1;
        cx.notify();
    }

    /// Put the cursor in "Jump to table" (`⌘P`).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Highlight `table` and scope the panel to where it lives.
    pub fn set_current_table(&mut self, table: &TableRef, cx: &mut Context<Self>) {
        if self.current.as_ref() != Some(table) {
            self.peek = true;
        }
        self.current = Some(table.clone());
        self.follow_table(table);
        cx.notify();
    }

    /// Scope the panel to a connection, and optionally a database and schema
    /// (node ids). `None` falls back to the first one.
    pub fn set_scope(&mut self, connection: String, database: Option<String>, schema: Option<String>, cx: &mut Context<Self>) {
        self.connection = Some(connection);
        self.database = database;
        self.schema = schema;
        cx.notify();
    }

    /// The connection `old` was renamed `new`: keep the panel on it.
    pub fn rename_connection(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        if self.connection.as_deref() == Some(old) {
            self.connection = Some(new.to_string());
        }
        if let Some(t) = self.current.as_mut().filter(|t| t.connection == old) {
            t.connection = new.to_string();
        }
        cx.notify();
    }

    /// The connection `name` was deleted: the panel moves to another one.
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

    fn pick_connection(&mut self, name: String, cx: &mut Context<Self>) {
        if self.connection.as_deref() != Some(&name) {
            self.set_scope(name, None, None, cx);
        }
        if self.route != Route::Data {
            cx.emit(SidebarEvent::Navigate(Route::Data));
        }
    }

    fn open_table(&mut self, table: TableRef, vector: bool, cx: &mut Context<Self>) {
        // Clicking the open table folds or unfolds its columns.
        if self.current.as_ref() == Some(&table) && !vector {
            self.peek = !self.peek;
            cx.notify();
        }
        cx.emit(SidebarEvent::OpenTable { table, vector });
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

    /// The connection, database and schema the panel shows.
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

    // ------------------------------------------------------------ rail

    fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.scope().map(|s| s.connection.name().to_string());
        let connections = catalog::connections(&self.catalog);
        let rail = if self.wide {
            self.render_rail_wide(&connections, active.as_deref(), cx)
        } else {
            self.render_rail_compact(&connections, active.as_deref(), cx)
        };
        if !self.wide || cx.reduce_motion() {
            return rail.into_any_element();
        }
        // The rail widens from 56 to 212px (design: stRail .22s).
        rail.with_animation(
            SharedString::from(format!("rail-wide-{}", self.rail_round)),
            Animation::new(Duration::from_millis(220)).with_easing(cubic_bezier(0.16, 1., 0.3, 1.)),
            |el, t| el.w(px(RAIL_W + (RAIL_WIDE_W - RAIL_W) * t)),
        )
        .into_any_element()
    }

    fn render_rail_compact(&self, connections: &[ConnectionEntry], active: Option<&str>, cx: &mut Context<Self>) -> Div {
        let on_data = self.route == Route::Data;
        div()
            .w(px(RAIL_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .pt(px(TITLEBAR))
            .pb(px(12.))
            .bg(c(BG))
            .border_r_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .id("rail-logo")
                    .size(px(34.))
                    .mb(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(logo(20.))
                    .tooltip(tip("Command palette  ⌘K"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenPalette))),
            )
            .children(NAV.iter().map(|(route, label, ic, _)| {
                let route = *route;
                let on = self.route == route && !self.welcome;
                if self.welcome {
                    return rail_button_base(
                        SharedString::from(format!("rail-{label}")),
                        *ic,
                        false,
                    )
                    .opacity(0.35)
                    .cursor_not_allowed()
                    .hover(|s| s.bg(ca(0)).text_color(c(SUBTLE)))
                    .tooltip(tip(format!("{label}: connect a database first")));
                }
                rail_button(SharedString::from(format!("rail-{label}")), *ic, on)
                    .tooltip(tip(*label))
                    .when(route == Route::Agents && self.pending_agents > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(2.))
                                .right(px(1.))
                                .min_w(px(14.))
                                .h(px(14.))
                                .px(px(3.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(7.))
                                .bg(c(ACCENT))
                                .text_color(c(0xFFFFFF))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.pending_agents.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Navigate(route))))
            }))
            .child(div().w(px(22.)).h(px(1.)).mt(px(10.)).mb(px(8.)).bg(c(LINE)))
            .children(connections.iter().map(|conn| {
                let name = conn.name().to_string();
                let on = on_data && active == Some(conn.name());
                let env = env_color(conn.environment);
                let tint = conn.color.map(connection_color);
                let group = SharedString::from(format!("cx-{name}"));
                let picked = name.clone();
                div()
                    .id(SharedString::from(format!("rail-conn-{name}")))
                    .group(group.clone())
                    .relative()
                    .size(px(36.))
                    .my(px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(tile_border(on, env, tint))
                    .rounded(px(if on { 10. } else { 18. }))
                    .bg(tile_bg(on, env, tint))
                    .text_color(tile_text(on, tint))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(!on, |d| d.hover(|s| s.rounded(px(10.)).bg(c(NAV_ACTIVE))))
                    // The white pill at the rail's edge marks the active one.
                    .child(
                        div()
                            .absolute()
                            .left(px(-11.))
                            .top(px(if on { 6. } else { 17. }))
                            .w(px(3.))
                            .h(px(if on { 22. } else { 0. }))
                            .rounded_r(px(3.))
                            .bg(c(STRONG))
                            .when(!on, |d| {
                                d.group_hover(group.clone(), |s| s.top(px(10.)).h(px(14.)))
                            }),
                    )
                    .child(conn.initials())
                    .child(env_dot(env, 10.).absolute().right(px(-3.)).bottom(px(-3.)))
                    .tooltip(tip(format!("{} · {}", conn.name(), conn.environment.tag())))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_connection(picked.clone(), cx)))
            }))
            .child(
                div()
                    .id("rail-new-conn")
                    .size(px(34.))
                    .mt(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_dashed()
                    .border_color(if self.welcome { ca(0x5E6AD2B3) } else { c(CONTROL) })
                    .text_color(c(if self.welcome { ACCENT_SOFT } else { SUBTLE }))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                    .child(Icon::new(IconName::Plus).size(px(14.)))
                    .tooltip(tip("New connection"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewConnection))),
            )
            .child(div().mt_auto())
            .child(
                rail_button("rail-expand", IconName::PanelLeftOpen, false)
                    .tooltip(tip("Expand  ⌘B"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(cx))),
            )
    }

    fn render_rail_wide(&self, connections: &[ConnectionEntry], active: Option<&str>, cx: &mut Context<Self>) -> Div {
        let on_data = self.route == Route::Data;
        div()
            .w(px(RAIL_WIDE_W))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pt(px(TITLEBAR))
            .pb(px(12.))
            .px(px(10.))
            .bg(c(BG))
            .border_r_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(34.))
                    .px(px(8.))
                    .mb(px(6.))
                    .child(logo(18.))
                    .child(div().text_color(c(STRONG)).font_weight(FontWeight::SEMIBOLD).child("Strata"))
                    .child(
                        div()
                            .id("rail-palette")
                            .ml_auto()
                            .child(kbd("⌘K"))
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenPalette))),
                    ),
            )
            .children(NAV.iter().map(|(route, label, ic, key)| {
                let route = *route;
                let on = self.route == route && !self.welcome;
                if self.welcome {
                    return rail_row_base(SharedString::from(format!("rail-w-{label}")), false)
                        .opacity(0.35)
                        .cursor_not_allowed()
                        .hover(|s| s.bg(ca(0)))
                        .child(Icon::new(*ic).size(px(14.)))
                        .child(*label)
                        .tooltip(tip("Connect a database first"));
                }
                rail_row(SharedString::from(format!("rail-w-{label}")), on)
                    .child(Icon::new(*ic).size(px(14.)))
                    .child(*label)
                    .when_some(*key, |d, k| {
                        d.child(
                            div()
                                .ml_auto()
                                .text_size(px(10.5))
                                .text_color(c(DIM))
                                .child(k),
                        )
                    })
                    .when(route == Route::Agents && self.pending_agents > 0, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .min_w(px(18.))
                                .h(px(18.))
                                .px(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(9.))
                                .bg(c(ACCENT))
                                .text_color(c(0xFFFFFF))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.pending_agents.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Navigate(route))))
            }))
            .child(section("Connections", Some(connections.len().to_string())).pt(px(16.)))
            .children(connections.iter().map(|conn| {
                let name = conn.name().to_string();
                let on = on_data && active == Some(conn.name());
                let env = env_color(conn.environment);
                let tint = conn.color.map(connection_color);
                let db = conn.databases().first().map(|d| d.label.clone()).unwrap_or_default();
                let picked = name.clone();
                div()
                    .id(SharedString::from(format!("rail-w-conn-{name}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .bg(if on { c(0x121318) } else { ca(0) })
                    .hover(|s| s.bg(c(0x121318)))
                    .when(on, |d| {
                        d.child(div().absolute().left(px(-10.)).top(px(10.)).w(px(3.)).h(px(22.)).rounded_r(px(3.)).bg(c(STRONG)))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(tile_border(on, env, tint))
                            .rounded(px(8.))
                            .bg(tile_bg(on, env, tint))
                            .text_color(tile_text(on, tint))
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(conn.initials())
                            .child(env_dot(env, 9.).absolute().right(px(-3.)).bottom(px(-3.))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(if on { STRONG } else { CELL }))
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .truncate()
                                    .font_family(mono())
                                    .text_size(px(10.5))
                                    .text_color(c(DIM))
                                    .child(div().text_color(c(env)).child(conn.environment.tag()))
                                    .when(!db.is_empty(), |d| d.child(format!(" · {db}"))),
                            ),
                    )
                    .when(conn.read_only(), |d| {
                        d.child(div().ml_auto().flex_none().child(icon(IconName::Lock, 12., DIM)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_connection(picked.clone(), cx)))
            }))
            .child(
                rail_row("rail-w-new-conn", false)
                    .text_color(c(SUBTLE))
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .my(px(-2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_dashed()
                            .border_color(if self.welcome { ca(0x5E6AD2B3) } else { c(CONTROL) })
                            .when(self.welcome, |d| d.text_color(c(ACCENT_SOFT)))
                            .child(Icon::new(IconName::Plus).size(px(14.))),
                    )
                    .child("New connection")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewConnection))),
            )
            .child(div().mt_auto())
            .child(
                rail_row("rail-collapse", false)
                    .child(Icon::new(IconName::PanelLeftClose).size(px(14.)))
                    .child("Collapse")
                    .child(div().ml_auto().text_size(px(10.5)).text_color(c(DIM)).child("⌘B"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(cx))),
            )
    }

    // ------------------------------------------------------------ schema panel

    fn render_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .w(px(PANEL_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(BORDER));
        let Some(scope) = self.scope() else {
            return panel.child(
                div()
                    .pt(px(TITLEBAR + 8.))
                    .px(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(text("No connection yet.", 13., MUTED))
                    .child(
                        btn_primary("panel-new-conn", "New connection")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewConnection))),
                    ),
            );
        };
        let conn = &scope.connection;
        let env = env_color(conn.environment);

        let header = div()
            .flex()
            .flex_col()
            .pt(px(TITLEBAR))
            .px(px(12.))
            .pb(px(10.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(c(STRONG)).child(conn.name().to_string()))
                    .child(
                        div()
                            .flex_none()
                            .h(px(18.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .bg(ca(env << 8 | 0x24))
                            .text_color(c(env))
                            .text_size(px(11.))
                            .child(conn.environment.tag()),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(conn.read_only(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_size(px(11.))
                                        .text_color(c(MUTED))
                                        .child(icon(IconName::Lock, 11., MUTED))
                                        .child("Read-only"),
                                )
                            })
                            .child({
                                let name = conn.name().to_string();
                                row_icon_btn("edit-connection", IconName::Settings2, false)
                                    .tooltip(tip("Connection settings"))
                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::EditConnection(name.clone()))))
                            }),
                    ),
            )
            .when(scope.database.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .mt(px(8.))
                        .children(scope.database.map(|db| scope_chip(db.label.clone())))
                        .children(scope.schema.map(|s| scope_chip(s.label.clone()))),
                )
            });

        let search = div().px(px(10.)).pt(px(10.)).pb(px(2.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(8.))
                .border_1()
                .border_color(c(LINE))
                .rounded(px(6.))
                .bg(c(BG))
                .child(icon(IconName::Search, 13., SUBTLE))
                .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false).text_size(px(12.))))
                .child(kbd("⌘P")),
        );

        panel
            .child(header)
            .child(search)
            .child(
                div()
                    .id("schema-list")
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .pb(px(10.))
                    .overflow_y_scrollbar()
                    .children(self.render_list(&scope, cx)),
            )
    }

    fn render_list(&self, scope: &Scope, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        if let Some(err) = scope.connection.error() {
            out.push(
                div()
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(text(err.label.clone(), 12., RED_SOFT))
                    .child(text(err.meta.clone(), 11.5, SUBTLE))
                    .into_any_element(),
            );
            return out;
        }
        let Some(schema) = scope.schema else {
            out.push(div().p(px(8.)).child(text("No schema to show.", 12., SUBTLE)).into_any_element());
            return out;
        };
        let query = self.search.read(cx).value().trim().to_lowercase();
        let tables: Vec<_> = catalog::schema_tables(schema)
            .into_iter()
            .filter(|e| query.is_empty() || e.table.name.to_lowercase().contains(&query))
            .collect();

        out.push(section("Tables", Some(tables.len().to_string())).into_any_element());
        for entry in &tables {
            let current = self.current.as_ref() == Some(entry.table);
            out.push(self.table_row(entry.table, entry.vector, &entry.node.meta, current, cx));
            if current && self.peek {
                let columns = catalog::table_columns(entry.node);
                if !columns.is_empty() {
                    out.push(peek(&columns));
                }
            }
        }
        if tables.is_empty() {
            out.push(div().p(px(8.)).child(text("No table matches.", 12., SUBTLE)).into_any_element());
        }

        let extras = catalog::schema_extras(schema);
        if !extras.is_empty() && query.is_empty() {
            out.push(section("More", None).into_any_element());
            for (folder, count) in extras {
                let openable = catalog::tables(&folder.children);
                let label = capitalize(&folder.label);
                let row = div()
                    .id(SharedString::from(format!("more-{}", folder.id)))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(c(CELL))
                    .child(label)
                    .child(div().ml_auto().font_family(mono()).text_size(px(10.5)).text_color(c(DIM)).child(count));
                if openable.is_empty() {
                    out.push(row.into_any_element());
                    continue;
                }
                // Views open like tables: the row folds them out.
                let open = self.views_open;
                out.push(
                    row.cursor_pointer()
                        .hover(|s| s.bg(c(ITEM_HOVER)))
                        .child(icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, 11., DIM))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.views_open = !this.views_open;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                if open {
                    for e in openable {
                        let current = self.current.as_ref() == Some(e.table);
                        out.push(self.table_row(e.table, e.vector, &e.node.meta, current, cx));
                    }
                }
            }
        }
        out
    }

    fn table_row(&self, table: &TableRef, vector: bool, count: &str, current: bool, cx: &mut Context<Self>) -> AnyElement {
        let opened = table.clone();
        div()
            .id(SharedString::from(format!("lt-{}.{}.{}", table.connection, table.schema, table.name)))
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .bg(if current { c(0x1A1B22) } else { ca(0) })
            .when(!current, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
            .font_family(mono())
            .text_size(px(12.))
            .text_color(c(if current { STRONG } else { CELL }))
            .child(icon(IconName::Table, 13., if vector { PURPLE } else if current { ACCENT2 } else { SUBTLE }))
            .child(div().min_w_0().truncate().child(table.name.clone()))
            .when(vector, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(4.))
                        .rounded(px(3.))
                        .bg(ca(0xC792F91F))
                        .text_color(c(PURPLE))
                        .text_size(px(9.5))
                        .child("vec"),
                )
            })
            .child(div().ml_auto().flex_none().text_size(px(10.5)).text_color(c(DIM)).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.open_table(opened.clone(), vector, cx)))
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .h_full()
            .flex()
            .child(self.render_rail(cx))
            .when(self.route == Route::Data && !self.welcome, |d| {
                d.child(self.render_panel(cx))
            })
    }
}

/// What the schema panel is scoped to.
struct Scope<'a> {
    connection: ConnectionEntry<'a>,
    database: Option<&'a CatalogNode>,
    schema: Option<&'a CatalogNode>,
}

/// A 34px icon link of the compact rail.
fn rail_button(id: impl Into<ElementId>, ic: IconName, on: bool) -> Stateful<Div> {
    rail_button_base(id, ic, on).when(!on, |d| d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG))))
}

/// `rail_button` without a hover style, so callers can set their own
/// (GPUI panics if `hover` is set twice on one element).
fn rail_button_base(id: impl Into<ElementId>, ic: IconName, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .size(px(34.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .bg(if on { c(NAV_ACTIVE) } else { ca(0) })
        .text_color(c(if on { STRONG } else { SUBTLE }))
        .child(Icon::new(ic).size(px(15.)))
}

/// A 32px labelled row of the wide rail.
fn rail_row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    rail_row_base(id, on).when(!on, |d| d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG))))
}

/// `rail_row` without a hover style (see `rail_button_base`).
fn rail_row_base(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(32.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(13.))
        .bg(if on { c(NAV_ACTIVE) } else { ca(0) })
        .text_color(c(if on { STRONG } else { CELL }))
}

/// A small section title (`Tables 6`).
fn section(label: &'static str, count: Option<String>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .pt(px(14.))
        .pb(px(6.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(SUBTLE))
        .child(label)
        .children(count.map(|n| {
            div().ml_auto().font_family(mono()).font_weight(FontWeight::NORMAL).text_color(c(DIM)).child(n)
        }))
}

/// The database / schema chips under the connection name.
fn scope_chip(label: String) -> Div {
    div()
        .h(px(22.))
        .px(px(7.))
        .flex()
        .items_center()
        .border_1()
        .border_color(c(LINE))
        .rounded(px(5.))
        .font_family(mono())
        .text_size(px(11.5))
        .text_color(c(CELL))
        .child(label)
}

// A connection's tile takes the color picked for it, else its environment's
// tint once active. The environment dot on its corner stays either way.

fn tile_border(on: bool, env: u32, tint: Option<u32>) -> Hsla {
    match (on, tint) {
        (true, t) => ca(t.unwrap_or(env) << 8 | 0x8C),
        (false, Some(t)) => ca(t << 8 | 0x8C),
        (false, None) => c(LINE),
    }
}

fn tile_bg(on: bool, env: u32, tint: Option<u32>) -> Hsla {
    match (on, tint) {
        (true, t) => ca(t.unwrap_or(env) << 8 | 0x24),
        (false, Some(t)) => ca(t << 8 | 0x2E),
        (false, None) => c(0x111216),
    }
}

fn tile_text(on: bool, tint: Option<u32>) -> Hsla {
    match (on, tint) {
        (true, _) => c(STRONG),
        (false, Some(t)) => c(t),
        (false, None) => c(MUTED),
    }
}

/// The environment dot on a connection tile.
fn env_dot(env: u32, size: f32) -> Div {
    div().size(px(size)).rounded_full().bg(c(env)).border_2().border_color(c(BG))
}

/// The current table's columns, folded out under its row.
fn peek(columns: &[&CatalogNode]) -> AnyElement {
    let list = div()
        .ml(px(28.))
        .mt(px(2.))
        .mb(px(6.))
        .pl(px(10.))
        .border_l_1()
        .border_color(c(LINE))
        .font_family(mono())
        .text_size(px(11.5))
        .children(columns.iter().map(|col| {
            let badge = match col.kind {
                NodeKind::Column { badge } => badge,
                _ => None,
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(22.))
                .text_color(c(CELL))
                .child(
                    div()
                        .w(px(18.))
                        .flex_none()
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(if badge == Some(Badge::PrimaryKey) { YELLOW } else { ACCENT2 }))
                        .child(badge.map(|b| b.label()).unwrap_or("")),
                )
                .child(div().min_w_0().truncate().child(col.label.clone()))
                .child(div().ml_auto().flex_none().pl(px(6.)).text_size(px(10.5)).text_color(c(DIM)).child(col.meta.clone()))
        }));
    list.into_any_element()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|f| f.to_uppercase().chain(chars).collect()).unwrap_or_default()
}
