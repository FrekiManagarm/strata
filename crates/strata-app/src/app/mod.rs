//! The application window.
//!
//! [`Workspace`] is the root view. It owns one entity per screen and the
//! navigator, draws the shell around them (the sidebar with the connections
//! and tables, and the toolbar, see [`shell`]), hosts the
//! overlays (palette, switchboard, recent contexts, apply confirmation) and
//! the connection screen, and routes keyboard [`Command`]s.
//!
//! Screens never reach into each other: they emit events, and the workspace
//! reacts (navigate, open a dialog, refresh the navigator…). That keeps every
//! screen self-contained and the wiring in one readable place.

pub mod keymap;
pub mod navigator;
mod shell;
pub use shell::CHANNELS;
pub mod update;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::*;
use crate::views::CommandTarget;
use crate::views::agents::{AgentsEvent, AgentsView};
use crate::views::connection::{ConnectionEvent, ConnectionView};
use crate::views::console::{ConsoleEvent, ConsoleView};
use crate::views::data::apply_dialog::{ApplyDialog, ApplyDialogEvent};
use crate::views::data::{DataEvent, DataView};
use crate::views::graph::{GraphEvent, GraphView};
use crate::views::palette::{CommandPalette, PaletteAction, PaletteEvent};
use crate::views::recent::{RecentCard, RecentContexts, RecentEvent};
use crate::views::switchboard::{Switchboard, SwitchboardEvent};
use crate::views::vectors::{VectorsEvent, VectorsView};
use crate::views::welcome::{WelcomeEvent, WelcomeView};
use keymap::{Command, command_for};
use navigator::{Navigator, NavigatorEvent, Place};
use strata_core::catalog::{self, CatalogNode};
use strata_core::table::TableRef;
use update::UpdateNotice;

/// The main screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Data,
    Console,
    Agents,
    Vectors,
    /// The relations graph of one row (part of DATA).
    Graph,
}

/// At most one overlay is open at a time.
enum Overlay {
    Palette(Entity<CommandPalette>),
    Switchboard(Entity<Switchboard>),
    Recent(Entity<RecentContexts>),
    /// Drawn as a screen, in place of the active one.
    Connection(Entity<ConnectionView>),
    Apply(Entity<ApplyDialog>),
}

pub struct Workspace {
    focus: FocusHandle,
    route: Route,
    navigator: Entity<Navigator>,
    /// The sidebar is shown (`⌘B` hides it).
    navigator_open: bool,
    /// Pending agent sessions, the badge on the Agents segment.
    pending_agents: usize,
    data: Entity<DataView>,
    console: Entity<ConsoleView>,
    agents: Entity<AgentsView>,
    vectors: Entity<VectorsView>,
    graph: Entity<GraphView>,
    welcome: Entity<WelcomeView>,
    /// No connection is saved (or one was just made from the welcome screen
    /// and the user hasn't opened it yet): the welcome screen replaces the
    /// active one.
    show_welcome: bool,
    /// Connection to open once the catalog has it ("Open <db>" clicked before
    /// the reload finished).
    open_when_loaded: Option<String>,
    overlay: Option<Overlay>,
    /// The last places the navigator was, newest first (`⌃Tab`).
    recent: Vec<Place>,
    /// `STRATA_DEV_OPEN=recent`: show the recent contexts once the catalog
    /// is in (debug builds, for screenshots).
    dev_recent: bool,
    /// `STRATA_DEV_OPEN=split`: split the data viewer once the catalog is in.
    dev_split: bool,
    update: Entity<UpdateNotice>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let navigator = cx.new(|cx| Navigator::new(window, cx));
        let data = cx.new(|cx| DataView::new(window, cx));
        let console = cx.new(|cx| ConsoleView::new(window, cx));
        let agents = cx.new(|cx| AgentsView::new(window, cx));
        crate::mcp::watch_sessions(&agents, cx);
        let vectors = cx.new(|cx| VectorsView::new(window, cx));
        let graph = cx.new(GraphView::new);
        let update = cx.new(UpdateNotice::new);
        let welcome = cx.new(|cx| WelcomeView::new(window, cx));

        let subscriptions = vec![
            cx.subscribe_in(&welcome, window, Self::on_welcome),
            cx.subscribe_in(&navigator, window, Self::on_navigator),
            cx.subscribe_in(&data, window, Self::on_data),
            cx.subscribe_in(&console, window, Self::on_console),
            cx.subscribe_in(&agents, window, Self::on_agents),
            cx.subscribe_in(&vectors, window, Self::on_vectors),
            cx.subscribe_in(&graph, window, Self::on_graph),
        ];

        if let Some(first) = data.read(cx).current_table().cloned() {
            navigator.update(cx, |s, cx| s.set_current_table(&first, cx));
            console.update(cx, |v, _| v.set_connection(first.connection.clone()));
        }

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        #[allow(unused_mut)]
        let mut this = Self {
            focus,
            route: Route::Data,
            navigator,
            navigator_open: true,
            pending_agents: 0,
            data,
            console,
            agents,
            vectors,
            graph,
            welcome,
            show_welcome: false,
            open_when_loaded: None,
            overlay: None,
            recent: vec![],
            dev_recent: false,
            dev_split: false,
            update,
            _subscriptions: subscriptions,
        };
        #[cfg(debug_assertions)]
        this.dev_open(window, cx);
        this
    }

    /// Debug builds: `STRATA_DEV_OPEN=connection` opens the new-connection
    /// screen at launch, `STRATA_DEV_OPEN=edit:<name>` the edit one (to
    /// capture screenshots without driving the UI).
    #[cfg(debug_assertions)]
    fn dev_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::env::var("STRATA_DEV_OPEN").ok().as_deref() {
            Some("connection") => self.open_connection(window, cx),
            Some("palette") => self.open_palette(window, cx),
            Some("switchboard") => self.open_switchboard(window, cx),
            Some("split") => self.dev_split = true,
            Some("graph") => {
                let users = strata_core::table::TableRef::new("public", "users");
                self.graph.update(cx, |g, cx| g.open(users, "100226".into(), window, cx));
                self.navigate(Route::Graph, cx);
            }
            // The recent list fills as you move; show the HUD once the
            // catalog has loaded.
            Some("recent") => self.dev_recent = true,
            Some("console") => self.navigate(Route::Console, cx),
            Some("agents") => self.navigate(Route::Agents, cx),
            Some("vectors") => self.navigate(Route::Vectors, cx),
            Some("welcome") => self.set_welcome(true, cx),
            Some(other) => {
                if let Some(name) = other.strip_prefix("edit:") {
                    self.edit_connection(name.to_string(), window, cx);
                }
            }
            None => {}
        }
    }

    // ------------------------------------------------------------ routing

    fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        // Nothing to navigate to until a database is connected.
        if self.show_welcome {
            return;
        }
        if route == Route::Vectors && !crate::backend::get(cx).explores_vectors() {
            return;
        }
        if route == Route::Console {
            self.console.update(cx, |v, cx| v.refresh_history(cx));
        }
        self.route = route;
        // The sidebar marks the table the screen is on.
        let table = match route {
            Route::Vectors => Some(self.vectors.read(cx).table().clone()),
            Route::Data => self.data.read(cx).current_table().cloned(),
            _ => None,
        };
        if let Some(table) = table {
            self.navigator.update(cx, |s, cx| s.set_current_table(&table, cx));
        }
        cx.notify();
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = self.navigator.read(cx).catalog().clone();
        let pending = self.agents.read(cx).pending_count();
        let palette = cx.new(|cx| CommandPalette::new(&catalog, pending, window, cx));
        cx.subscribe_in(&palette, window, Self::on_palette).detach();
        self.overlay = Some(Overlay::Palette(palette));
        cx.notify();
    }

    fn open_switchboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = self.navigator.read(cx).catalog().clone();
        let here = self.navigator.read(cx).place().filter(|_| !self.show_welcome);
        let switchboard = cx.new(|cx| Switchboard::new(catalog, here, window, cx));
        cx.subscribe_in(&switchboard, window, Self::on_switchboard).detach();
        self.overlay = Some(Overlay::Switchboard(switchboard));
        cx.notify();
    }

    /// The recent contexts HUD. `held`: opened with ⌃Tab, so letting go of
    /// ⌃ picks.
    fn open_recent(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = self.navigator.read(cx).catalog().clone();
        let connections = catalog::connections(&catalog);
        let cards: Vec<RecentCard> = self
            .recent
            .iter()
            .filter_map(|place| {
                let conn = connections.iter().find(|c| c.name() == place.connection)?;
                let databases = conn.databases();
                let database = place.database.as_deref().and_then(|id| databases.iter().find(|d| d.id == id));
                let schema = database.and_then(|db| {
                    let id = place.schema.as_deref()?;
                    catalog::schemas(db).into_iter().find(|s| s.id == id)
                });
                let path = [database.map(|d| d.label.as_str()), schema.map(|s| s.label.as_str())]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" / ");
                Some(RecentCard {
                    place: place.clone(),
                    connection: conn.name().to_string(),
                    environment: conn.environment,
                    path,
                })
            })
            .collect();
        if cards.is_empty() {
            return;
        }
        let recent = cx.new(|_| RecentContexts::new(cards, held));
        cx.subscribe_in(&recent, window, Self::on_recent).detach();
        self.overlay = Some(Overlay::Recent(recent));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Note where the navigator is now, at the head of the recent list.
    fn remember_place(&mut self, cx: &mut Context<Self>) {
        if self.show_welcome {
            return;
        }
        let Some(place) = self.navigator.read(cx).place() else {
            return;
        };
        remember(&mut self.recent, place);
    }

    /// Go to `place` (switchboard or recent contexts): the navigator moves
    /// there, and the data viewer stays on its table when it's in that
    /// schema, else opens the schema's first table.
    fn switch_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        let catalog = self.navigator.read(cx).catalog().clone();
        let (connection, database, schema) = (place.connection.clone(), place.database.clone(), place.schema.clone());
        self.navigator.update(cx, |s, cx| s.set_scope(connection, database, schema, cx));
        let Some(there) = self.navigator.read(cx).place() else {
            return;
        };
        let stays = self.data.read(cx).current_table().and_then(|t| catalog::locate(&catalog, t)).is_some_and(|p| {
            p.connection.name() == there.connection
                && there.database.as_deref() == Some(p.database.id.as_str())
                && there.schema.as_deref() == Some(p.schema.id.as_str())
        });
        let first = first_table(&catalog, Some(&there.connection), there.database.as_deref(), there.schema.as_deref());
        match first {
            Some((table, vector)) if !stays => self.open_table(table, vector, window, cx),
            _ => {
                self.set_welcome(false, cx);
                self.console.update(cx, |v, _| v.set_connection(there.connection.clone()));
                if let Some(t) = self.data.read(cx).current_table().cloned().filter(|_| stays) {
                    self.navigator.update(cx, |s, cx| s.set_current_table(&t, cx));
                }
                if !matches!(self.route, Route::Data | Route::Console) {
                    self.navigate(Route::Data, cx);
                }
            }
        }
        self.remember_place(cx);
    }

    fn open_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| ConnectionView::new(window, cx));
        self.show_connection(view, window, cx);
    }

    fn show_connection(&mut self, view: Entity<ConnectionView>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(&view, window, Self::on_connection).detach();
        let channels = self.channel_names(cx);
        view.update(cx, |v, cx| v.set_channels(channels, cx));
        self.overlay = Some(Overlay::Connection(view));
        cx.notify();
    }

    /// The saved connections, in channel order.
    fn channel_names(&self, cx: &App) -> Vec<String> {
        catalog::connections(self.navigator.read(cx).catalog()).iter().map(|c| c.name().to_string()).collect()
    }

    /// Whether the screen adding a connection is up.
    fn adding_connection(&self, cx: &App) -> bool {
        matches!(&self.overlay, Some(Overlay::Connection(v)) if v.read(cx).is_new())
    }

    /// A screen picked in the toolbar.
    fn pick_screen(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        self.navigate(route, cx);
    }

    fn edit_connection(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let drafts_pending = self.data.read(cx).has_drafts_on(&name);
        let view = cx.new(|cx| ConnectionView::edit(name, drafts_pending, window, cx));
        self.show_connection(view, window, cx);
    }

    fn open_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.data.read(cx).apply_request() else {
            return;
        };
        let dialog = cx.new(|cx| ApplyDialog::new(request, cx));
        cx.subscribe_in(&dialog, window, Self::on_apply).detach();
        self.overlay = Some(Overlay::Apply(dialog));
        cx.notify();
    }

    // ------------------------------------------------------------ keyboard

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = command_for(&event.keystroke) else {
            return;
        };
        // The recent contexts HUD takes ↵ (Tab is a command below).
        if let Some(Overlay::Recent(hud)) = &self.overlay
            && event.keystroke.key == "enter"
        {
            hud.update(cx, |h, cx| h.pick(cx));
            cx.stop_propagation();
            return;
        }
        let handled = match command {
            Command::TogglePalette => {
                if matches!(self.overlay, Some(Overlay::Palette(_))) {
                    self.close_overlay(window, cx);
                } else {
                    self.open_palette(window, cx);
                }
                true
            }
            Command::Recent { back } => {
                match &self.overlay {
                    Some(Overlay::Recent(hud)) => hud.update(cx, |h, cx| h.step(back, cx)),
                    None if !self.show_welcome => {
                        self.open_recent(true, window, cx);
                        if back && let Some(Overlay::Recent(hud)) = &self.overlay {
                            // ⌃⇧Tab from nothing goes to the oldest place.
                            hud.update(cx, |h, cx| {
                                h.step(true, cx);
                                h.step(true, cx);
                            });
                        }
                    }
                    _ => {}
                }
                true
            }
            Command::Switchboard => {
                if matches!(self.overlay, Some(Overlay::Switchboard(_))) {
                    self.close_overlay(window, cx);
                } else if self.overlay.is_none() || matches!(self.overlay, Some(Overlay::Palette(_) | Overlay::Recent(_))) {
                    self.open_switchboard(window, cx);
                }
                true
            }
            Command::Dismiss if self.overlay.is_some() => {
                self.close_overlay(window, cx);
                true
            }
            Command::NewConnection if !matches!(self.overlay, Some(Overlay::Apply(_))) => {
                if !self.adding_connection(cx) {
                    self.open_connection(window, cx);
                }
                true
            }
            // Other commands go to the active screen, never under an overlay.
            // The channels stay reachable from the connection screen.
            Command::Channel(i) if matches!(self.overlay, None | Some(Overlay::Connection(_))) => {
                let name = catalog::connections(self.navigator.read(cx).catalog()).get(i).map(|c| c.name().to_string());
                if let Some(name) = name {
                    self.pick_channel(&name, window, cx);
                }
                true
            }
            _ if self.overlay.is_some() => false,
            // The welcome screen has no shortcuts of its own; keys go to its field.
            _ if self.show_welcome => false,
            Command::ToggleNavigator => {
                self.toggle_navigator(cx);
                true
            }
            Command::JumpToTable => {
                self.navigate(Route::Data, cx);
                if !self.navigator_open {
                    self.toggle_navigator(cx);
                }
                self.navigator.update(cx, |s, cx| s.focus_search(window, cx));
                true
            }
            Command::OpenConsole => {
                self.navigate(Route::Console, cx);
                true
            }
            _ => match self.route {
                Route::Data => self.data.update(cx, |v, cx| v.handle_command(command, window, cx)),
                Route::Console => self.console.update(cx, |v, cx| v.handle_command(command, window, cx)),
                Route::Agents => self.agents.update(cx, |v, cx| v.handle_command(command, window, cx)),
                Route::Vectors => self.vectors.update(cx, |v, cx| v.handle_command(command, window, cx)),
                Route::Graph => self.graph.update(cx, |v, cx| v.handle_command(command, window, cx)),
            },
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// Letting go of ⌃ after ⌃Tab switches to the highlighted context.
    fn on_modifiers(&mut self, event: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Overlay::Recent(hud)) = &self.overlay
            && !event.modifiers.control
            && hud.read(cx).held()
        {
            hud.update(cx, |h, cx| h.pick(cx));
        }
    }

    // ------------------------------------------------------------ events

    fn on_navigator(&mut self, _: &Entity<Navigator>, event: &NavigatorEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            NavigatorEvent::OpenTable { table, vector } => {
                // The sidebar stays beside the connection screen.
                if self.overlay.is_some() {
                    self.close_overlay(window, cx);
                }
                self.open_table(table.clone(), *vector, window, cx);
            }
            NavigatorEvent::CatalogChanged => {
                let catalog = self.navigator.read(cx).catalog().clone();
                let empty = catalog::connections(&catalog).is_empty();
                let pending = self.open_when_loaded.take();
                let first = first_table(&catalog, pending.as_deref(), None, None);
                self.data.update(cx, |v, cx| v.set_catalog(catalog.clone(), cx));
                if !empty && std::mem::take(&mut self.dev_split) {
                    self.data.update(cx, |v, cx| v.handle_command(Command::ToggleSplit, window, cx));
                }
                // The console starts on the navigator's connection.
                if self.console.read(cx).connection().is_empty()
                    && let Some(connection) = self.navigator.read(cx).connection()
                {
                    self.console.update(cx, |v, cx| {
                        v.set_connection(connection);
                        cx.notify();
                    });
                }
                self.remember_place(cx);
                let channels = self.channel_names(cx);
                self.welcome.update(cx, |w, cx| w.set_channels(channels.clone(), cx));
                if let Some(Overlay::Connection(view)) = &self.overlay {
                    view.update(cx, |v, cx| v.set_channels(channels, cx));
                }
                if let Some(Overlay::Switchboard(sb)) = &self.overlay {
                    let (catalog, here) = (catalog.clone(), self.navigator.read(cx).place());
                    sb.update(cx, |s, cx| s.set_catalog(catalog, here, cx));
                }
                if std::mem::take(&mut self.dev_recent) {
                    for conn in catalog::connections(&catalog).iter().rev() {
                        for db in conn.databases().into_iter().rev() {
                            remember(&mut self.recent, Place {
                                connection: conn.name().to_string(),
                                database: Some(db.id.clone()),
                                schema: catalog::schemas(db).first().map(|s| s.id.clone()),
                            });
                        }
                    }
                    self.open_recent(false, window, cx);
                }
                if empty {
                    self.set_welcome(true, cx);
                    if self.overlay.is_none() {
                        self.welcome.update(cx, |w, cx| w.focus(window, cx));
                    }
                } else if self.show_welcome && !dev_welcome() && (pending.is_some() || !self.welcome.read(cx).is_done()) {
                    // Saved from the connection form, or "Open <db>" was
                    // clicked: leave the welcome screen on its first table.
                    self.set_welcome(false, cx);
                    if let Some(name) = pending {
                        self.navigator.update(cx, |s, cx| s.set_scope(name, None, None, cx));
                    }
                    if let Some((table, vector)) = first {
                        self.open_table(table, vector, window, cx);
                    }
                }
            }
        }
    }

    /// Open a table: vector tables in the vector explorer, others in the
    /// data viewer.
    fn open_table(&mut self, table: TableRef, vector: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.set_welcome(false, cx);
        let connection = table.connection.clone();
        self.console.update(cx, |v, _| v.set_connection(connection));
        if vector {
            self.vectors.update(cx, |v, cx| v.open_table(table, cx));
            self.navigate(Route::Vectors, cx);
        } else {
            self.data.update(cx, |v, cx| v.open_table(table, window, cx));
            self.navigate(Route::Data, cx);
        }
        self.remember_place(cx);
    }

    /// Switch to the channel of connection `name` (header click or `⌃1–9`):
    /// back to its open table when the viewer has one, else its first table.
    fn pick_channel(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        let on_it = self.data.read(cx).current_table().is_some_and(|t| t.connection == name);
        if on_it && !self.show_welcome {
            let name = name.to_string();
            self.navigator.update(cx, |s, cx| s.set_scope(name, None, None, cx));
            if let Some(t) = self.data.read(cx).current_table().cloned() {
                self.navigator.update(cx, |s, cx| s.set_current_table(&t, cx));
            }
            if !matches!(self.route, Route::Data | Route::Console) {
                self.navigate(Route::Data, cx);
            }
            self.remember_place(cx);
            return;
        }
        self.open_saved(name, window, cx);
    }

    fn toggle_navigator(&mut self, cx: &mut Context<Self>) {
        self.navigator_open = !self.navigator_open;
        cx.notify();
    }

    /// Show or leave the welcome screen.
    fn set_welcome(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_welcome == show {
            return;
        }
        self.show_welcome = show;
        if show {
            self.route = Route::Data;
        }
        cx.notify();
    }

    fn on_welcome(&mut self, _: &Entity<WelcomeView>, event: &WelcomeEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            WelcomeEvent::Connected => {
                self.navigator.update(cx, |s, cx| s.reload(cx));
                self.agents.update(cx, |a, cx| a.reload(cx));
            }
            WelcomeEvent::Open(name) => self.open_saved(name, window, cx),
            WelcomeEvent::OpenForm => self.open_connection(window, cx),
        }
    }

    /// Scope the explorer to a just-saved connection and open its first table.
    fn open_saved(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = self.navigator.read(cx).catalog();
        let loaded = catalog::connections(catalog)
            .iter()
            .any(|c| c.name() == name);
        if !loaded {
            // The reload started after saving hasn't landed yet.
            self.open_when_loaded = Some(name.to_string());
            return;
        }
        let first = first_table(catalog, Some(name), None, None);
        self.set_welcome(false, cx);
        let name = name.to_string();
        self.navigator.update(cx, |s, cx| s.set_scope(name, None, None, cx));
        if let Some((table, vector)) = first {
            self.open_table(table, vector, window, cx);
        }
    }

    fn on_data(
        &mut self,
        _: &Entity<DataView>,
        event: &DataEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DataEvent::Navigate(route) => self.navigate(*route, cx),
            DataEvent::ConfirmApply => self.open_apply(window, cx),
            DataEvent::CurrentTable(table) => {
                let connection = table.connection.clone();
                self.console.update(cx, |v, _| v.set_connection(connection));
                self.navigator.update(cx, |s, cx| s.set_current_table(table, cx));
                self.remember_place(cx);
            }
            DataEvent::Scope {
                connection,
                database,
                schema,
            } => {
                let (c, d, s) = (connection.clone(), database.clone(), schema.clone());
                self.navigator.update(cx, |n, cx| n.set_scope(c, d, s, cx));
            }
            DataEvent::OpenPalette => self.open_palette(window, cx),
            DataEvent::OpenTable { table, vector } => self.open_table(table.clone(), *vector, window, cx),
            DataEvent::OpenGraph { table, key } => {
                let (table, key) = (table.clone(), key.clone());
                self.graph.update(cx, |g, cx| g.open(table, key, window, cx));
                self.navigate(Route::Graph, cx);
            }
        }
    }

    fn on_console(&mut self, _: &Entity<ConsoleView>, event: &ConsoleEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ConsoleEvent::Drafted(draft) => {
                let staged = self.data.update(cx, |v, cx| v.stage_draft(draft, window, cx));
                self.console.update(cx, |v, cx| match staged {
                    Ok(new_rows) => v.draft_staged(new_rows, cx),
                    Err(why) => v.draft_refused(why, cx),
                });
            }
            ConsoleEvent::ViewDrafts(table) => {
                self.data.update(cx, |v, cx| v.open_editable(table.clone(), window, cx));
                self.navigate(Route::Data, cx);
            }
        }
    }

    fn on_agents(&mut self, _: &Entity<AgentsView>, event: &AgentsEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event {
            AgentsEvent::PendingChanged(n) => {
                self.pending_agents = *n;
                cx.notify();
            }
        }
    }

    fn on_graph(&mut self, _: &Entity<GraphView>, event: &GraphEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            GraphEvent::OpenInData { table, key_column, key } => {
                let (table, key_column, key) = (table.clone(), key_column.clone(), key.clone());
                self.data.update(cx, |v, cx| v.open_row(table, &key_column, key, window, cx));
                self.navigate(Route::Data, cx);
            }
            GraphEvent::Close => self.navigate(Route::Data, cx),
        }
        window.focus(&self.focus, cx);
    }

    fn on_vectors(&mut self, _: &Entity<VectorsView>, event: &VectorsEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event {
            VectorsEvent::Navigate(route) => self.navigate(*route, cx),
        }
    }

    fn on_palette(&mut self, _: &Entity<CommandPalette>, event: &PaletteEvent, window: &mut Window, cx: &mut Context<Self>) {
        let PaletteEvent::Run(action) = event else {
            self.close_overlay(window, cx);
            return;
        };
        self.close_overlay(window, cx);
        match action.clone() {
            PaletteAction::OpenTable { table, vector } => self.open_table(table, vector, window, cx),
            PaletteAction::Navigate(route) => self.navigate(route, cx),
            PaletteAction::NewConnection => self.open_connection(window, cx),
            PaletteAction::RunQuery(sql) => {
                self.console.update(cx, |v, cx| v.load_and_run(&sql, window, cx));
                self.navigate(Route::Console, cx);
            }
            PaletteAction::RefreshSchema => self.navigator.update(cx, |s, cx| s.reload(cx)),
            PaletteAction::Switchboard => self.open_switchboard(window, cx),
            PaletteAction::RecentContexts => self.open_recent(false, window, cx),
        }
    }

    fn on_switchboard(&mut self, _: &Entity<Switchboard>, event: &SwitchboardEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SwitchboardEvent::Pick(place) => self.switch_to(place.clone(), window, cx),
            SwitchboardEvent::Dismiss => self.close_overlay(window, cx),
        }
    }

    fn on_recent(&mut self, _: &Entity<RecentContexts>, event: &RecentEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            RecentEvent::Pick(place) => self.switch_to(place.clone(), window, cx),
            RecentEvent::Dismiss => self.close_overlay(window, cx),
        }
    }

    fn on_connection(&mut self, _: &Entity<ConnectionView>, event: &ConnectionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ConnectionEvent::Saved { name, renamed_from } => {
                if let Some(old) = renamed_from {
                    self.data.update(cx, |v, cx| v.rename_connection(old, name, cx));
                    self.navigator.update(cx, |s, cx| s.rename_connection(old, name, cx));
                    if self.console.read(cx).connection() == old {
                        self.console.update(cx, |v, _| v.set_connection(name.clone()));
                    }
                }
                self.navigator.update(cx, |s, cx| s.reload(cx));
                self.agents.update(cx, |a, cx| a.reload(cx));
            }
            ConnectionEvent::Deleted(name) => {
                self.close_overlay(window, cx);
                self.data.update(cx, |v, cx| v.forget_connection(name, window, cx));
                self.navigator.update(cx, |s, cx| s.forget_connection(name, cx));
                if self.console.read(cx).connection() == name {
                    // Back to the default connection.
                    self.console.update(cx, |v, _| v.set_connection(String::new()));
                }
                self.navigator.update(cx, |s, cx| s.reload(cx));
                self.agents.update(cx, |a, cx| a.reload(cx));
            }
            ConnectionEvent::Open(name) => {
                self.close_overlay(window, cx);
                self.open_saved(name, window, cx);
            }
            ConnectionEvent::Dismiss => self.close_overlay(window, cx),
        }
    }

    fn on_apply(&mut self, _: &Entity<ApplyDialog>, event: &ApplyDialogEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let ApplyDialogEvent::Confirm = event {
            self.data.update(cx, |v, cx| v.apply(cx));
        }
        self.close_overlay(window, cx);
    }
}

/// Put `place` at the head of `recent`, once, keeping the six newest.
fn remember(recent: &mut Vec<Place>, place: Place) {
    if recent.first() == Some(&place) {
        return;
    }
    recent.retain(|p| *p != place);
    recent.insert(0, place);
    recent.truncate(6);
}

/// The first table of `connection` (else of the first connection), in
/// `database` and `schema` when given (by node id), else in its first
/// database and the `public` schema when there is one.
fn first_table(
    catalog: &[CatalogNode],
    connection: Option<&str>,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<(TableRef, bool)> {
    let connections = catalog::connections(catalog);
    let conn = match connection {
        Some(name) => connections.into_iter().find(|c| c.name() == name)?,
        None => connections.into_iter().next()?,
    };
    let databases = conn.databases();
    let database = database
        .and_then(|id| databases.iter().find(|d| d.id == id))
        .or(databases.first())?;
    let schemas = catalog::schemas(database);
    let schema = schema
        .and_then(|id| schemas.iter().find(|s| s.id == id))
        .or_else(|| schemas.iter().find(|s| s.label == "public"))
        .or(schemas.first())?;
    catalog::schema_tables(schema)
        .into_iter()
        .next()
        .map(|e| (e.table.clone(), e.vector))
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connecting: Option<AnyView> = match &self.overlay {
            Some(Overlay::Connection(view)) => Some(view.clone().into()),
            _ => None,
        };
        let screen: AnyView = connecting.unwrap_or_else(|| match self.route {
            _ if self.show_welcome => self.welcome.clone().into(),
            Route::Data => self.data.clone().into(),
            Route::Console => self.console.clone().into(),
            Route::Agents => self.agents.clone().into(),
            Route::Vectors => self.vectors.clone().into(),
            Route::Graph => self.graph.clone().into(),
        });
        let shown = match (&self.overlay, self.show_welcome) {
            (Some(Overlay::Connection(_)), _) => "screen-connection".into(),
            (_, true) => "screen-welcome".into(),
            _ => SharedString::from(format!("screen-{:?}", self.route)),
        };
        let overlay: Option<AnyView> = self.overlay.as_ref().and_then(|o| match o {
            Overlay::Palette(e) => Some(e.clone().into()),
            Overlay::Switchboard(e) => Some(e.clone().into()),
            Overlay::Recent(e) => Some(e.clone().into()),
            Overlay::Connection(_) => None,
            Overlay::Apply(e) => Some(e.clone().into()),
        });
        div()
            .id("workspace")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(c(BG))
            .text_color(c(TEXT))
            .font_family(sans())
            .text_size(px(13.))
            .capture_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .when(self.sidebar_shown(), |d| d.child(self.render_sidebar(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_toolbar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .pr(px(GAP))
                            .pb(px(GAP))
                            .when(!self.sidebar_shown(), |d| d.pl(px(GAP)))
                            .child(appear(div().size_full().child(screen), shown)),
                    ),
            )
            .child(self.update.clone())
            .children(overlay)
    }
}

/// `STRATA_DEV_OPEN=welcome` keeps the welcome screen up even though there
/// are connections (debug builds, for screenshots).
fn dev_welcome() -> bool {
    cfg!(debug_assertions) && std::env::var("STRATA_DEV_OPEN").is_ok_and(|v| v == "welcome")
}

#[cfg(test)]
mod tests {
    use super::{Place, remember};

    fn place(schema: &str) -> Place {
        Place {
            connection: "prod".into(),
            database: Some("d:prod:app".into()),
            schema: Some(schema.into()),
        }
    }

    #[test]
    fn recent_places_are_newest_first_without_repeats() {
        let mut recent = vec![];
        for s in ["a", "b", "a", "c", "d", "e", "f", "g"] {
            remember(&mut recent, place(s));
        }
        let schemas: Vec<_> = recent.iter().map(|p| p.schema.clone().unwrap()).collect();
        assert_eq!(schemas, ["g", "f", "e", "d", "c", "a"]);
        remember(&mut recent, place("g"));
        assert_eq!(recent.len(), 6);
    }
}
