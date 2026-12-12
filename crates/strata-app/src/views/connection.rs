//! Connection dialog, to add a connection or edit a saved one, in two
//! columns.
//!
//! Left: servers found running on this machine (new connections only), the
//! address typed in place (a URL pasted into any part is split into its
//! parts), the name, the environment, then the other settings: read-only,
//! password command, explorer project, statement timeout and SSH tunnel.
//! Right: how the connection will look in the rail, what its environment
//! allows, and a step-by-step connection test.

use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::backend;
use crate::ui::*;
use strata_core::connection::{
    self, ConnectionColor, ConnectionConfig, Engine, Environment, LocalServer, ServerInfo, SshTunnel, SslMode,
    is_local_host,
};

pub enum ConnectionEvent {
    /// The connection was saved; the workspace refreshes the explorer.
    /// `renamed_from`: its name before this edit, when it changed.
    Saved { name: String, renamed_from: Option<String> },
    /// The connection was deleted from the edit dialog.
    Deleted(String),
    /// "Open <database>" after saving: show that connection.
    Open(String),
    Dismiss,
}

/// Whether the dialog creates a connection or edits the one named.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    New,
    Edit(String),
}

/// Result of the last connection test.
enum TestState {
    Idle,
    Testing,
    Ok(ServerInfo),
    /// `step` indexes [`STEPS`]: the one the error points at.
    Failed { step: usize, message: String },
}

/// The steps of a connection test, as shown in the preview.
const STEPS: [&str; 4] = ["Resolve host", "Open TCP connection", "Authenticate", "Read server version"];

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Pending,
    Running,
    Done,
    Failed,
}

/// One text field per connection setting.
struct Fields {
    user: Entity<InputState>,
    password: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    name: Entity<InputState>,
    password_command: Entity<InputState>,
    /// How long the command's password is reused, in seconds.
    command_expiry: Entity<InputState>,
    project: Entity<InputState>,
    /// Statement timeout, in seconds.
    timeout: Entity<InputState>,
    ssh_host: Entity<InputState>,
    ssh_port: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_key: Entity<InputState>,
}

impl Fields {
    fn all(&self) -> [&Entity<InputState>; 14] {
        [
            &self.user,
            &self.password,
            &self.host,
            &self.port,
            &self.database,
            &self.name,
            &self.password_command,
            &self.command_expiry,
            &self.project,
            &self.timeout,
            &self.ssh_host,
            &self.ssh_port,
            &self.ssh_user,
            &self.ssh_key,
        ]
    }
}

pub struct ConnectionDialog {
    mode: Mode,
    fields: Fields,
    /// Servers found on this machine; `None` while still looking.
    found: Option<Vec<LocalServer>>,
    engine_open: bool,
    /// Picked by hand; `None` follows the guess from the host and database.
    environment: Option<Environment>,
    read_only: bool,
    /// Tint of its tile in the rail. `None`: the environment's.
    color: Option<ConnectionColor>,
    /// Reach the database through an SSH bastion.
    ssh: bool,
    /// `None`: the default for the host (required unless it is local).
    ssl_mode: Option<SslMode>,
    advanced: bool,
    /// Editing: the saved settings are still loading.
    loading: bool,
    test: TestState,
    /// Save was pressed with no host: outline the address.
    tried: bool,
    /// What the last paste or pick filled in.
    note: Option<String>,
    /// Name of the saved connection, once saved.
    saved: Option<String>,
    /// Why the settings couldn't be loaded, saved or deleted.
    error: Option<String>,
    /// Editing: tables on this connection have drafts not yet applied, so
    /// it can't be renamed or deleted.
    drafts_pending: bool,
    /// Its name before the last save, when that save renamed it.
    renamed_from: Option<String>,
    /// Editing: "Delete connection" was pressed and awaits confirmation.
    confirm_delete: bool,
    /// The deletion is running.
    deleting: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectionEvent> for ConnectionDialog {}

impl ConnectionDialog {
    /// The dialog for a new connection.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(Mode::New, window, cx);
        this.fields.user.update(cx, |s, cx| s.focus(window, cx));
        this.discover(cx);
        this
    }

    /// The dialog for the saved connection `name`, filled once its settings
    /// load. An empty password keeps the stored one. With `drafts_pending`
    /// (drafts on its tables), it can't be renamed or deleted.
    pub fn edit(name: String, drafts_pending: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(Mode::Edit(name.clone()), window, cx);
        this.drafts_pending = drafts_pending;
        this.loading = true;
        this.advanced = true;
        backend::spawn_in(window, cx, move |b| b.connection_config(&name), |this, result, window, cx| {
            this.loading = false;
            match result {
                Ok(config) => this.fill_config(&config, window, cx),
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
        this
    }

    fn build(mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editing = matches!(mode, Mode::Edit(_));
        let mut subscriptions = vec![];
        let mut field = |placeholder: &str, masked: bool, address: bool, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked));
            subscriptions.push(cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        this.note = None;
                        if address && value.contains("://") {
                            this.split_url(&value, window, cx);
                        }
                        // Any edit invalidates the last test result.
                        this.test = TestState::Idle;
                        this.error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary: true, .. } => this.save(cx),
                    _ => {}
                }
            }));
            input
        };
        let fields = Fields {
            user: field("user", false, true, cx),
            password: field(if editing { "unchanged" } else { "password" }, true, true, cx),
            host: field("host", false, true, cx),
            port: field("5432", false, true, cx),
            database: field("database", false, true, cx),
            name: field("Same as the database", false, false, cx),
            password_command: field("May use %HOSTNAME% %PORT% %USERNAME%", false, false, cx),
            command_expiry: field("0", false, false, cx),
            project: field("Optional", false, false, cx),
            timeout: field("No limit", false, false, cx),
            ssh_host: field("bastion.example.com", false, false, cx),
            ssh_port: field("22", false, false, cx),
            ssh_user: field("ubuntu", false, false, cx),
            ssh_key: field("ssh-agent", false, false, cx),
        };
        Self {
            mode,
            fields,
            found: None,
            engine_open: false,
            environment: None,
            read_only: false,
            color: None,
            ssh: false,
            ssl_mode: None,
            advanced: false,
            loading: false,
            test: TestState::Idle,
            tried: false,
            note: None,
            saved: None,
            error: None,
            drafts_pending: false,
            renamed_from: None,
            confirm_delete: false,
            deleting: false,
            _subscriptions: subscriptions,
        }
    }

    /// Put a saved connection's settings in the fields.
    fn fill_config(&mut self, config: &ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.fields;
        let number = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
        for (input, value) in [
            (&f.name, config.name.clone()),
            (&f.host, config.host.clone()),
            (&f.port, config.port.clone()),
            (&f.database, config.database.clone()),
            (&f.user, config.user.clone()),
            (&f.password_command, config.password_command.clone()),
            (&f.command_expiry, number(Some(config.password_ttl_secs).filter(|s| *s > 0))),
            (&f.project, config.project.clone()),
            (&f.timeout, number(config.statement_timeout_secs)),
            (&f.ssh_host, config.ssh.as_ref().map(|t| t.host.clone()).unwrap_or_default()),
            (&f.ssh_port, config.ssh.as_ref().map(|t| t.port.clone()).filter(|p| p != "22").unwrap_or_default()),
            (&f.ssh_user, config.ssh.as_ref().map(|t| t.user.clone()).unwrap_or_default()),
            (&f.ssh_key, config.ssh.as_ref().map(|t| t.key_path.clone()).unwrap_or_default()),
        ] {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.environment = Some(config.environment);
        self.read_only = config.read_only;
        self.color = config.color;
        self.ssh = config.ssh.is_some();
        self.ssl_mode = config.ssl_mode;
        self.test = TestState::Idle;
        self.note = None;
        self.error = None;
    }

    fn editing(&self) -> bool {
        matches!(self.mode, Mode::Edit(_))
    }

    fn value(&self, input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    /// The name typed, else (new connection) the database or the host, or
    /// (editing) the saved name.
    fn display_name(&self, cx: &App) -> String {
        let f = &self.fields;
        let name = self.value(&f.name, cx);
        if let Mode::Edit(saved) = &self.mode {
            return if name.is_empty() || self.drafts_pending { saved.clone() } else { name };
        }
        if !name.is_empty() {
            return name;
        }
        let db = self.value(&f.database, cx);
        if !db.is_empty() {
            return db;
        }
        let host = self.value(&f.host, cx);
        match host.split('.').next() {
            Some(h) if !h.is_empty() => h.to_string(),
            _ => "New connection".into(),
        }
    }

    fn guessed_environment(&self, cx: &App) -> Option<Environment> {
        connection::guess_environment(&self.value(&self.fields.host, cx), &self.value(&self.fields.database, cx))
    }

    /// The picked environment, else the guessed one, else prod.
    fn environment(&self, cx: &App) -> Environment {
        self.environment
            .or_else(|| self.guessed_environment(cx))
            .unwrap_or(Environment::Prod)
    }

    /// The settings as currently typed, or why they don't make sense.
    fn config(&self, cx: &App) -> Result<ConnectionConfig, String> {
        let f = &self.fields;
        let environment = self.environment(cx);
        let seconds = |e: &Entity<InputState>, what: &str| -> Result<Option<u64>, String> {
            let typed = self.value(e, cx);
            let typed = typed.trim_end_matches('s').trim();
            if typed.is_empty() {
                return Ok(None);
            }
            typed.parse::<u64>().map(Some).map_err(|_| format!("{what} must be a number of seconds, got “{typed}”."))
        };
        Ok(ConnectionConfig {
            engine: Engine::Postgres,
            name: self.display_name(cx),
            host: self.value(&f.host, cx),
            port: self.value(&f.port, cx),
            database: self.value(&f.database, cx),
            user: self.value(&f.user, cx),
            password: f.password.read(cx).value().to_string(),
            environment,
            read_only: self.read_only || environment.forces_read_only(),
            password_command: self.value(&f.password_command, cx),
            password_ttl_secs: seconds(&f.command_expiry, "Expires after")?.unwrap_or(0),
            project: self.value(&f.project, cx),
            color: self.color,
            statement_timeout_secs: seconds(&f.timeout, "Statement timeout")?,
            ssh: self.ssh.then(|| SshTunnel {
                host: self.value(&f.ssh_host, cx),
                port: self.value(&f.ssh_port, cx),
                user: self.value(&f.ssh_user, cx),
                key_path: self.value(&f.ssh_key, cx),
            }),
            ssl_mode: self.ssl_mode,
        })
    }

    fn has_command(&self, cx: &App) -> bool {
        !self.value(&self.fields.password_command, cx).is_empty()
    }

    /// A URL typed or pasted into one part of the address: spread it over
    /// all the parts.
    fn split_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = connection::parse_url(url) else {
            self.note = Some(if url.trim_start().starts_with("postgres") {
                "This URL is incomplete: it needs at least a user, a host and a database.".into()
            } else {
                "Only PostgreSQL URLs work for now.".into()
            });
            return;
        };
        let note = if p.password.is_empty() {
            "URL split into its parts."
        } else {
            "URL split into its parts. The password goes to the keychain when you save."
        };
        self.fill(&p.user, &p.password, &p.host, &p.port, &p.database, window, cx);
        if p.ssl_mode.is_some() {
            self.ssl_mode = p.ssl_mode;
            self.advanced = true;
        }
        self.note = Some(note.into());
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, user: &str, password: &str, host: &str, port: &str, db: &str, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.fields;
        for (input, value) in [
            (&f.user, user),
            (&f.password, password),
            (&f.host, host),
            (&f.port, port),
            (&f.database, db),
        ] {
            let value = value.to_string();
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.environment = None;
        self.test = TestState::Idle;
        self.tried = false;
        cx.notify();
    }

    fn pick_found(&mut self, server: LocalServer, window: &mut Window, cx: &mut Context<Self>) {
        self.fill("postgres", "", "localhost", &server.port.to_string(), "postgres", window, cx);
        let name = if server.from_docker { server.label.clone() } else { String::new() };
        self.fields.name.update(cx, |s, cx| s.set_value(name, window, cx));
        self.note = Some(if server.from_docker {
            format!("Filled from the running container {}. Add its password if it has one.", server.label)
        } else {
            format!("Filled from the server on localhost:{}. Add its password if it has one.", server.port)
        });
    }

    /// Look for PostgreSQL servers on this machine, off the UI thread.
    fn discover(&mut self, cx: &mut Context<Self>) {
        let task = crate::backend::blocking(cx, discover_local);
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.found = Some(found);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        if matches!(self.test, TestState::Testing) {
            return;
        }
        let config = match self.config(cx) {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(e);
                return cx.notify();
            }
        };
        self.test = TestState::Testing;
        backend::spawn(cx, move |b| b.test_connection(&config), |this, result, cx| {
            this.test = match result {
                Ok(info) => TestState::Ok(info),
                Err(e) => {
                    let message = format!("{e:#}");
                    TestState::Failed { step: failed_step(&message), message }
                }
            };
            cx.notify();
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if self.value(&self.fields.host, cx).is_empty() {
            self.tried = true;
            cx.notify();
            return;
        }
        let config = match self.config(cx) {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(e);
                return cx.notify();
            }
        };
        let name = config.name.clone();
        let editing = match &self.mode {
            Mode::Edit(n) => Some(n.clone()),
            Mode::New => None,
        };
        let renamed_from = editing.clone().filter(|old| *old != name);
        backend::spawn(cx, move |b| b.save_connection(&config, editing.as_deref()), move |this, result, cx| {
            match result {
                Ok(()) => {
                    this.saved = Some(name.clone());
                    this.renamed_from = renamed_from.clone();
                    if renamed_from.is_some() {
                        // Later saves edit it under its new name.
                        this.mode = Mode::Edit(name.clone());
                    }
                    cx.emit(ConnectionEvent::Saved { name, renamed_from });
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    /// Delete the connection being edited (after confirmation).
    fn delete(&mut self, cx: &mut Context<Self>) {
        let Mode::Edit(name) = self.mode.clone() else { return };
        if self.deleting || self.drafts_pending {
            return;
        }
        self.deleting = true;
        self.error = None;
        backend::spawn(cx, move |b| b.delete_connection(&name).map(|()| name), |this, result, cx| {
            this.deleting = false;
            match result {
                Ok(name) => cx.emit(ConnectionEvent::Deleted(name)),
                Err(e) => {
                    this.confirm_delete = false;
                    this.error = Some(format!("{e:#}"));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Back to an empty form, for another connection.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in self.fields.all() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.environment = None;
        self.read_only = false;
        self.ssh = false;
        self.ssl_mode = None;
        self.test = TestState::Idle;
        self.tried = false;
        self.note = None;
        self.saved = None;
        self.error = None;
        self.fields.user.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_saved(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let env = self.environment(cx);
        let note = if env.forces_read_only() {
            "It opens read-only. Agents connected through MCP can read it but never write to it."
        } else if self.read_only {
            "It opens read-only. Agents connected through MCP can read it."
        } else {
            "Agents connected through MCP can read it. You can let them propose drafts from Agent review."
        };
        let db = self.value(&self.fields.database, cx);
        let open = name.to_string();
        let editing = self.editing();
        let (title, note) = if editing {
            let title = match &self.renamed_from {
                Some(old) => format!("“{old}” is now “{name}”"),
                None => format!("“{name}” updated"),
            };
            (title, format!("New sessions use these settings. {note}"))
        } else {
            (format!("“{name}” is in your rail"), note.to_string())
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(22.))
            .pt(px(26.))
            .pb(px(30.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(c(STRONG)).child(title))
            .child(div().text_color(c(MUTED)).line_height(rems(1.5)).child(note))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        btn_primary("conn-open", format!("Open {}", if db.is_empty() { "it" } else { &db }))
                            .h(px(32.))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ConnectionEvent::Open(open.clone())))),
                    )
                    .child(if editing {
                        btn("conn-done", "Done")
                            .h(px(32.))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss)))
                    } else {
                        btn("conn-another", "Add another")
                            .h(px(32.))
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)))
                    }),
            )
            .into_any_element()
    }

    fn render_found(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.value(&self.fields.host, cx);
        let port = self.value(&self.fields.port, cx);
        let chips: AnyElement = match &self.found {
            None => text("Looking…", 12., DIM).into_any_element(),
            Some(found) if found.is_empty() => text("No PostgreSQL server running here.", 12., DIM).into_any_element(),
            Some(found) => div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(found.iter().enumerate().map(|(i, server)| {
                    let on = host == "localhost" && port == server.port.to_string();
                    let color = engine_color(Engine::Postgres);
                    let picked = server.clone();
                    div()
                        .id(("found", i))
                        .h(px(32.))
                        .pl(px(6.))
                        .pr(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if on { ca(color << 8 | 0x99) } else { c(LINE) })
                        .bg(if on { ca(color << 8 | 0x12) } else { c(PANEL) })
                        .cursor_pointer()
                        .when(!on, |d| d.hover(|s| s.border_color(c(CONTROL))))
                        .child(engine_tile(Engine::Postgres, 22., 0x29))
                        .child(text(server.label.clone(), 12.5, STRONG))
                        .child(mono_text(
                            format!("{} · :{}", if server.from_docker { "Docker" } else { "Port" }, server.port),
                            11.,
                            DIM,
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| this.pick_found(picked.clone(), window, cx)))
                }))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_label(
                "Found on this machine",
                "Running Docker containers and open local ports. Strata never reads .env or other secret files.",
            ))
            .child(chips)
    }

    fn render_engine_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(300.))
            .p(px(4.))
            .rounded(px(10.))
            .border_1()
            .border_color(c(0x23252B))
            .bg(c(MODAL))
            .shadow_lg()
            .font_family(sans())
            .text_size(px(12.5))
            .children(Engine::ALL.into_iter().map(|engine| {
                let on = engine == Engine::Postgres;
                let available = engine.available();
                div()
                    .id(SharedString::from(format!("engine-{}", engine.label())))
                    .h(px(40.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(if on { c(HOVER) } else { ca(0) })
                    .when(!available, |d| d.opacity(0.5))
                    .when(available, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c(HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.engine_open = false;
                                cx.notify();
                            }))
                    })
                    .child(engine_tile(engine, 24., 0x33))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(text(engine.label(), 12.5, STRONG))
                            .child(text(
                                if available { "Full support" } else { "Coming soon" },
                                11.,
                                if available { GREEN } else { DIM },
                            )),
                    )
                    .child(div().ml_auto().child(mono_text(engine_scheme(engine), 11., DIM)))
            }))
    }

    fn render_address(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let f = &self.fields;
        let missing_host = self.tried && self.value(&f.host, cx).is_empty();
        let segment = |input: &Entity<InputState>| {
            Input::new(input)
                .appearance(false)
                .h(px(28.))
                .font_family(mono())
                .text_size(px(13.5))
        };
        let sep = |s: &'static str| div().text_color(c(FAINT)).child(s);
        let color = engine_color(Engine::Postgres);
        let engine_button = div()
            .relative()
            .child(
                div()
                    .id("engine")
                    .h(px(28.))
                    .pl(px(5.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(6.))
                    .bg(if self.engine_open { c(HOVER) } else { ca(0) })
                    .text_color(c(color))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HOVER)))
                    .tooltip(tip("Database engine"))
                    .child(engine_tile(Engine::Postgres, 18., 0x2E))
                    .child("postgres://")
                    .child(icon(IconName::ChevronDown, 10., DIM))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.engine_open = !this.engine_open;
                        cx.notify();
                    })),
            )
            .when(self.engine_open, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(34.))
                        .left_0()
                        .child(deferred(anchored().child(self.render_engine_menu(cx))).with_priority(1)),
                )
            });
        let (user, host, port) = (self.value(&f.user, cx), self.value(&f.host, cx), self.value(&f.port, cx));
        let copy = format!(
            "postgres://{}{}/{}",
            if user.is_empty() { String::new() } else { format!("{user}@") },
            if port.is_empty() { host } else { format!("{host}:{port}") },
            self.value(&f.database, cx)
        );

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_label("Address", "Fill it in place, or paste a full URL into any part."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_h(px(46.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if missing_host { ca(0xEB575799) } else { c(0x23252B) })
                    .bg(c(BG))
                    .font_family(mono())
                    .text_size(px(13.5))
                    .child(engine_button)
                    .child(div().w(px(64.)).child(segment(&f.user)))
                    .child(sep(":"))
                    .child(div().w(px(80.)).child(segment(&f.password)))
                    .child(sep("@"))
                    .child(div().flex_1().min_w(px(70.)).child(segment(&f.host)))
                    .child(sep(":"))
                    .child(div().w(px(52.)).child(segment(&f.port)))
                    .child(sep("/"))
                    .child(div().w(px(92.)).child(segment(&f.database)))
                    .child(
                        icon_btn("copy-url", IconName::Copy)
                            .size(px(26.))
                            .tooltip(tip("Copy the URL (without the password)"))
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                    ),
            )
            .children(self.note.clone().map(|n| text(n, 12., ACCENT2)))
    }

    fn render_environments(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.environment(cx);
        let guessed = self.environment.is_none() && self.guessed_environment(cx).is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text("Environment", 12., CELL).font_weight(FontWeight::MEDIUM))
            .child(div().flex().gap(px(8.)).children(Environment::ALL.into_iter().map(|env| {
                let on = env == current;
                let color = env_color(env);
                div()
                    .id(SharedString::from(format!("env-{}", env.tag())))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if on { ca(color << 8 | 0x99) } else { c(LINE) })
                    .bg(if on { ca(color << 8 | 0x12) } else { ca(0) })
                    .cursor_pointer()
                    .when(!on, |d| d.hover(|s| s.border_color(c(CONTROL))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(STRONG))
                            .child(div().size(px(8.)).rounded_full().bg(c(color)))
                            .child(env.label())
                            .when(on && guessed, |d| {
                                d.child(div().ml_auto().child(text("guessed", 10.5, SUBTLE).font_weight(FontWeight::NORMAL)))
                            }),
                    )
                    .children(env_rules(env).iter().map(|(ok, rule)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .text_color(c(if on { TEXT } else { SUBTLE }))
                            .child(
                                div()
                                    .w(px(12.))
                                    .text_color(c(if *ok { GREEN } else { 0xEB8A8A }))
                                    .child(if *ok { "✓" } else { "✕" }),
                            )
                            .child(*rule)
                    }))
                    .test_support()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.environment = Some(env);
                        cx.notify();
                    }))
            })))
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let f = &self.fields;
        let forced_ro = self.environment(cx).forces_read_only();
        let read_only = self.read_only || forced_ro;
        let mut summary = vec![if read_only { "Read-only" } else { "Read and write" }];
        if self.has_command(cx) {
            summary.push("password command");
        }
        if !self.value(&f.project, cx).is_empty() {
            summary.push("in a project");
        }
        if !self.value(&f.timeout, cx).is_empty() {
            summary.push("statement timeout");
        }
        if self.ssh {
            summary.push("SSH tunnel");
        }
        let host = self.value(&f.host, cx);
        let effective_tls = self.ssl_mode.unwrap_or_else(|| SslMode::default_for(&host));
        if effective_tls != SslMode::Require {
            summary.push(if effective_tls == SslMode::Disable { "no TLS" } else { "TLS if offered" });
        }
        let small = |input: &Entity<InputState>, id: &'static str| {
            Input::new(input).id(id).h(px(28.)).font_family(mono()).text_size(px(12.))
        };
        let seconds = |input: &Entity<InputState>, id: &'static str| {
            div().w(px(110.)).child(small(input, id).suffix(text("s", 12., SUBTLE)))
        };
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .id("advanced")
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(c(CELL))
                    .cursor_pointer()
                    .hover(|s| s.text_color(c(STRONG)))
                    .child(icon(if self.advanced { IconName::ChevronDown } else { IconName::ChevronRight }, 12., MUTED))
                    .child("Security and behaviour")
                    .child(text(summary.join(" · "), 11.5, DIM).ml(px(6.)))
                    .test_support()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(self.advanced, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .pl(px(20.))
                        .pb(px(8.))
                        .child(
                            option_row("Read-only")
                                .opacity(if forced_ro { 0.6 } else { 1. })
                                .child(Switch::new("read-only").checked(read_only).on_click(cx.listener(
                                    move |this, on: &bool, _, cx| {
                                        if !forced_ro {
                                            this.read_only = *on;
                                            cx.notify();
                                        }
                                    },
                                )))
                                .child(text(
                                    if forced_ro { "Enforced for a prod database." } else { "No changes possible from Strata." },
                                    11.5,
                                    DIM,
                                )),
                        )
                        .child(
                            option_row("TLS")
                                .child(
                                    seg_group()
                                        .child(seg("tls-auto", "Automatic", self.ssl_mode.is_none()).on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.ssl_mode = None;
                                                this.test = TestState::Idle;
                                                cx.notify();
                                            },
                                        )))
                                        .children(SslMode::ALL.into_iter().map(|mode| {
                                            seg(SharedString::from(format!("tls-{}", mode.tag())), mode.label(), self.ssl_mode == Some(mode))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.ssl_mode = Some(mode);
                                                    this.test = TestState::Idle;
                                                    cx.notify();
                                                }))
                                        })),
                                )
                                .child(text(
                                    match (self.ssl_mode, effective_tls) {
                                        (None, SslMode::Require) => "Required, as for any server off this machine.",
                                        (None, _) => "If offered, as this server is on this machine.",
                                        (_, SslMode::Require) => "Certificate and host name checked.",
                                        (_, SslMode::Prefer) => "Someone on the network could turn it off.",
                                        (_, SslMode::Disable) => "Password and data cross the network unencrypted.",
                                    },
                                    11.5,
                                    if effective_tls == SslMode::Require || is_local_host(&host) { DIM } else { RED_SOFT },
                                )),
                        )
                        .child(
                            option_row("Password command")
                                .child(div().flex_1().min_w_0().child(small(&f.password_command, "conn-command"))),
                        )
                        .when(self.has_command(cx), |d| {
                            d.child(
                                option_row("Expires after")
                                    .child(seconds(&f.command_expiry, "conn-expiry"))
                                    .child(text("Its password stays in memory this long. 0 runs it at every login.", 11.5, DIM)),
                            )
                        })
                        .child(
                            option_row("Project")
                                .child(div().w(px(180.)).child(small(&f.project, "conn-project")))
                                .child(text("Groups it in the explorer.", 11.5, DIM)),
                        )
                        .child(option_row("Color").child(self.render_swatches(cx)).child(text("Tints its tile in the rail.", 11.5, DIM)))
                        .child(
                            option_row("Statement timeout")
                                .child(seconds(&f.timeout, "conn-timeout"))
                                .child(text("Cancels longer queries on the server.", 11.5, DIM)),
                        )
                        .child(
                            option_row("SSH tunnel")
                                .child(Switch::new("ssh").checked(self.ssh).on_click(cx.listener(|this, on: &bool, _, cx| {
                                    this.ssh = *on;
                                    this.test = TestState::Idle;
                                    cx.notify();
                                })))
                                .child(text("Reach the database through a bastion host.", 11.5, DIM)),
                        )
                        .when(self.ssh, |d| {
                            d.child(
                                option_row("Bastion")
                                    .child(div().flex_1().min_w_0().child(small(&f.ssh_host, "conn-ssh-host")))
                                    .child(div().w(px(70.)).child(small(&f.ssh_port, "conn-ssh-port"))),
                            )
                            .child(option_row("SSH user").child(div().w(px(180.)).child(small(&f.ssh_user, "conn-ssh-user"))))
                            .child(
                                option_row("Private key")
                                    .child(div().flex_1().min_w_0().child(small(&f.ssh_key, "conn-ssh-key"))),
                            )
                            .child(text(
                                "Empty key: the keys of ssh-agent. The bastion must already be in ~/.ssh/known_hosts.",
                                11.5,
                                DIM,
                            ).pl(px(140.)))
                        }),
                )
            })
    }

    /// None, then one swatch per color; the picked one is ringed.
    fn render_swatches(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let swatch = |id: SharedString, picked: Option<ConnectionColor>, on: bool, tip_text: &'static str| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if on { c(STRONG) } else { ca(0) })
                .cursor_pointer()
                .when(!on, |d| d.hover(|s| s.border_color(c(CONTROL))))
                .tooltip(tip(tip_text))
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = picked;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(swatch("color-none".into(), None, self.color.is_none(), "None").child(icon(IconName::Ban, 14., SUBTLE)))
            .children(ConnectionColor::ALL.into_iter().map(|color| {
                swatch(format!("color-{}", color.tag()).into(), Some(color), self.color == Some(color), color.label())
                    .child(div().size(px(14.)).rounded_full().bg(c(connection_color(color))))
            }))
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.editing();
        let name: AnyElement = if editing && self.drafts_pending {
            // Renaming would strand the drafts on its open tables.
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(text(self.display_name(cx), 13., MUTED))
                .child(text("Apply or cancel its drafts to rename it.", 11.5, DIM))
                .into_any_element()
        } else {
            Input::new(&self.fields.name).id("conn-name").h(px(34.)).text_size(px(13.)).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .px(px(22.))
            .pt(px(14.))
            .pb(px(4.))
            .when(self.loading, |d| d.opacity(0.5))
            .when(!editing, |d| d.child(self.render_found(cx)))
            .child(self.render_address(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(text("Name", 12., CELL).font_weight(FontWeight::MEDIUM))
                    .child(name),
            )
            .child(self.render_environments(cx))
            .child(self.render_advanced(cx))
            .children(self.error.clone().map(|e| div().id("conn-error").test_support().child(text(e, 12., RED_SOFT))))
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.confirm_delete {
            return self.render_confirm_delete(cx);
        }
        let has_host = !self.value(&self.fields.host, cx).is_empty();
        let hint = if !has_host {
            "Add a host to save"
        } else if matches!(self.test, TestState::Ok(_)) {
            "Test passed"
        } else {
            "You can save without testing"
        };
        let can_delete = self.editing() && !self.loading && !self.drafts_pending;
        footer_bar()
            .child(btn("conn-cancel", "Cancel").h(px(32.)).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))))
            .when(self.editing(), |d| {
                d.child(
                    btn_ghost("conn-delete", "Delete connection…")
                        .text_color(c(RED_SOFT))
                        .opacity(if can_delete { 1. } else { 0.5 })
                        .when(self.drafts_pending, |b| b.tooltip("Apply or cancel its drafts to delete it."))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_delete {
                                this.confirm_delete = true;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(div().ml_auto().child(text(hint, 11.5, DIM)))
            .child(
                btn_primary("conn-save", if self.editing() { "Save changes  ⌘↵" } else { "Save connection  ⌘↵" })
                    .h(px(32.))
                    .opacity(if has_host && !self.loading { 1. } else { 0.5 })
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .into_any_element()
    }

    /// The footer asking to confirm a deletion.
    fn render_confirm_delete(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = match &self.mode {
            Mode::Edit(name) => name.clone(),
            Mode::New => String::new(),
        };
        footer_bar()
            .bg(ca(RED << 8 | 0x0F))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(text(format!("Delete “{name}”?"), 12.5, STRONG).font_weight(FontWeight::MEDIUM))
                    .child(text("Its settings and saved password are removed. The database itself is untouched.", 11.5, MUTED)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(8.))
                    .child(btn("conn-delete-cancel", "Keep it").h(px(32.)).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = false;
                        cx.notify();
                    })))
                    .child(
                        btn_danger("conn-delete-confirm", if self.deleting { "Deleting…" } else { "Delete" })
                            .h(px(32.))
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let env = self.environment(cx);
        let tint = env_color(env);
        let tile = self.color.map(connection_color).unwrap_or(tint);
        let name = self.display_name(cx);
        let db = self.value(&self.fields.database, cx);
        div()
            .w(px(300.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(18.))
            .px(px(20.))
            .py(px(18.))
            .bg(c(PANEL))
            .border_l_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(text("Preview", 12., CELL).font_weight(FontWeight::MEDIUM))
                    .child(
                        div()
                            .ml_auto()
                            .child(icon_btn("conn-close", IconName::X).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss)))),
                    ),
            )
            // The connection as it will sit in the rail.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c(DIVIDER))
                    .bg(c(BG))
                    .child(
                        div()
                            .w(px(56.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .py(px(8.))
                            .border_r_1()
                            .border_color(c(DIVIDER))
                            .child(div().size(px(28.)).rounded_full().bg(c(ROWLINE)).border_1().border_color(c(LINE)).opacity(0.5))
                            .child(
                                div()
                                    .relative()
                                    .size(px(36.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(ca(tile << 8 | 0x8C))
                                    .bg(ca(tile << 8 | 0x24))
                                    .text_color(c(STRONG))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(initials(&name))
                                    .child(div().absolute().left(px(-11.)).top(px(7.)).w(px(3.)).h(px(22.)).rounded_r(px(3.)).bg(c(STRONG)))
                                    .child(
                                        div()
                                            .absolute()
                                            .right(px(-3.))
                                            .bottom(px(-3.))
                                            .size(px(10.))
                                            .rounded_full()
                                            .bg(c(tint))
                                            .border_2()
                                            .border_color(c(BG)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(c(STRONG)).child(name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(mono())
                                    .text_size(px(11.5))
                                    .text_color(c(MUTED))
                                    .child(format!("{name} / {} / public", if db.is_empty() { "database" } else { &db })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(text("On this connection", 11.5, SUBTLE))
                    .children(self.policy(env, cx).into_iter().map(|(ok, rule)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_color(c(TEXT))
                            .child(
                                div()
                                    .size(px(16.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(ca(if ok { 0x62C07324 } else { 0xE2B34024 }))
                                    .text_color(c(if ok { GREEN } else { YELLOW }))
                                    .text_size(px(10.))
                                    .child(if ok { "✓" } else { "!" }),
                            )
                            .child(rule)
                    })),
            )
            .child(self.render_test(cx))
    }

    /// What the connection will allow, for the preview.
    fn policy(&self, env: Environment, cx: &App) -> Vec<(bool, String)> {
        let mut rules: Vec<(bool, String)> = match env {
            Environment::Prod => vec![
                (false, "Read-only, enforced for prod".into()),
                (false, "Changes need a dedicated confirmation".into()),
                (false, "Agents can read, never write".into()),
            ],
            _ if self.read_only => vec![
                (false, "Read-only: no changes from Strata".into()),
                (true, "Agents can read through MCP".into()),
            ],
            Environment::Staging => vec![
                (true, "Edits go through drafts and one transaction".into()),
                (true, "Orange banner: shared with the team".into()),
                (true, "Agents can be allowed to propose drafts".into()),
            ],
            Environment::Local => vec![
                (true, "Edits go through drafts and one transaction".into()),
                (true, "Apply with ⌘S".into()),
                (true, "Agents can be allowed to propose drafts".into()),
            ],
        };
        if self.has_command(cx) {
            rules.push((true, "Password from a command".into()));
        }
        rules
    }

    fn steps(&self, cx: &App) -> [(Step, String); 4] {
        let f = &self.fields;
        let or_dash = |s: String| if s.is_empty() { "—".to_string() } else { s };
        let port = self.value(&f.port, cx);
        let mut metas = [
            or_dash(self.value(&f.host, cx)),
            format!(":{}", if port.is_empty() { "5432" } else { &port }),
            or_dash(self.value(&f.user, cx)),
            String::new(),
        ];
        let states: [Step; 4] = std::array::from_fn(|i| match &self.test {
            TestState::Idle => Step::Pending,
            TestState::Testing => {
                if i == 0 {
                    Step::Running
                } else {
                    Step::Pending
                }
            }
            TestState::Ok(_) => Step::Done,
            TestState::Failed { step, .. } => match i.cmp(step) {
                std::cmp::Ordering::Less => Step::Done,
                std::cmp::Ordering::Equal => Step::Failed,
                std::cmp::Ordering::Greater => Step::Pending,
            },
        });
        if let TestState::Ok(info) = &self.test {
            metas[3] = format!("{} · {} ms", info.version, info.latency_ms);
        }
        std::array::from_fn(|i| {
            let shown = matches!(states[i], Step::Done | Step::Failed);
            (states[i], if shown { metas[i].clone() } else { String::new() })
        })
    }

    fn render_test(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.test {
            TestState::Testing => "Testing…",
            TestState::Idle => "Test",
            _ => "Test again",
        };
        let spin = !cx.reduce_motion();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .mt_auto()
            .pt(px(16.))
            .border_t_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(text("Connection test", 11.5, SUBTLE))
                    .child(
                        div().ml_auto().child(
                            btn("test-conn", label)
                                .h(px(28.))
                                .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                        ),
                    ),
            )
            .child(div().flex().flex_col().gap(px(7.)).children(self.steps(cx).into_iter().enumerate().map(
                |(i, (state, meta))| {
                    let (fg, ring, bg) = match state {
                        Step::Done => (TEXT, GREEN, Some(GREEN)),
                        Step::Failed => (0xEB8A8A, RED, Some(RED)),
                        Step::Running => (STRONG, ACCENT2, None),
                        Step::Pending => (DIM, CONTROL, None),
                    };
                    let mark: AnyElement = match state {
                        Step::Done => div().child("✓").into_any_element(),
                        Step::Failed => div().child("✕").into_any_element(),
                        Step::Running if spin => Icon::new(IconName::RefreshCw)
                            .size(px(10.))
                            .text_color(c(ACCENT2))
                            .with_animation(
                                "step-spin",
                                Animation::new(Duration::from_millis(700)).repeat(),
                                |icon, t| icon.rotate(radians(t * std::f32::consts::TAU)),
                            )
                            .into_any_element(),
                        _ => div().into_any_element(),
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .text_color(c(fg))
                        .child(
                            div()
                                .size(px(16.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .border_1()
                                .border_color(c(ring))
                                .when_some(bg, |d, bg| d.bg(c(bg)))
                                .text_color(c(BG))
                                .text_size(px(10.))
                                .child(mark),
                        )
                        .child(STEPS[i])
                        .child(div().ml_auto().child(mono_text(meta, 11., DIM)))
                },
            )))
            .children(match &self.test {
                TestState::Failed { step, message } => Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(10.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(ca(0xEB575759))
                        .bg(ca(0xEB57570F))
                        .line_height(rems(1.45))
                        .child(mono_text(message.clone(), 11.5, 0xEB8A8A))
                        .child(text(step_fix(*step), 12., CELL)),
                ),
                _ => None,
            })
    }
}

impl Render for ConnectionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(22.))
                    .pt(px(18.))
                    .pb(px(4.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(STRONG))
                            .child(if self.editing() { "Edit connection" } else { "New connection" }),
                    )
                    .child(
                        div()
                            .h(px(20.))
                            .px(px(7.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(c(LINE))
                            .text_size(px(11.))
                            .text_color(c(MUTED))
                            .child(div().size(px(6.)).rounded(px(2.)).bg(c(engine_color(Engine::Postgres))))
                            .child(Engine::Postgres.label()),
                    ),
            );
        let left = match self.saved.clone() {
            Some(name) => left.child(self.render_saved(&name, cx)),
            // The form scrolls; the footer and its Save button stay in view.
            None => left
                .child(div().id("conn-form").flex_1().min_h_0().overflow_y_scroll().child(self.render_form(cx)))
                .child(self.render_footer(cx)),
        };

        backdrop("conn-backdrop", 0xB8)
            .flex()
            .justify_center()
            .items_center()
            .p(px(24.))
            .child(
                dialog(940.)
                    .id("conn-dialog")
                    .rounded(px(14.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .rounded(px(14.))
                            .child(left)
                            .child(self.render_preview(cx)),
                    ),
            )
    }
}

/// A form label with its help text beside it.
fn section_label(label: &'static str, help: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .child(text(label, 12., CELL).font_weight(FontWeight::MEDIUM).flex_none())
        .child(text(help, 11.5, DIM).min_w_0().truncate())
}

/// A row of the "Security and network" section, with its label.
fn option_row(label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().w(px(130.)).flex_none().text_color(c(MUTED)).child(label))
}

/// What each environment allows, for its card.
fn env_rules(env: Environment) -> &'static [(bool, &'static str)] {
    match env {
        Environment::Local => &[(true, "Writes, always as a draft"), (true, "Agents may propose drafts")],
        Environment::Staging => &[(true, "Writes, with an orange banner"), (true, "Agents may propose drafts")],
        Environment::Prod => &[(false, "Read-only by default"), (false, "Agents can read, never write")],
    }
}

fn engine_color(engine: Engine) -> u32 {
    match engine {
        Engine::Postgres => 0x6C9BD2,
        Engine::MySql => 0xE4A04C,
        Engine::Sqlite => 0x7FB6E0,
        Engine::Qdrant => 0xD9677E,
    }
}

fn engine_scheme(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "postgres",
        Engine::MySql => "mysql",
        Engine::Sqlite => ".db",
        Engine::Qdrant => "http",
    }
}

/// The engine's two-letter tile.
fn engine_tile(engine: Engine, size: f32, alpha: u32) -> Div {
    let glyph = match engine {
        Engine::Postgres => "Pg",
        Engine::MySql => "My",
        Engine::Sqlite => "Sq",
        Engine::Qdrant => "Qd",
    };
    let color = engine_color(engine);
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size / 4.5))
        .bg(ca(color << 8 | alpha))
        .text_color(c(color))
        .font_family(mono())
        .text_size(px(size * 0.44))
        .font_weight(FontWeight::SEMIBOLD)
        .child(glyph)
}

/// `analytics prod` → `AP`, `analytics` → `AN`.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let s: String = match words.as_slice() {
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
        [a] => a.chars().take(2).collect(),
        [] => "?".into(),
    };
    s.to_uppercase()
}

/// The test step an error message points at (see [`STEPS`]).
fn failed_step(message: &str) -> usize {
    let m = message.to_lowercase();
    let any = |keys: &[&str]| keys.iter().any(|k| m.contains(k));
    if m.starts_with("ssh tunnel:") {
        // Reaching the bastion and the database through it, or logging in
        // to the bastion.
        return if any(&["authentication", "accepted", "passphrase", "couldn't read"]) { 2 } else { 1 };
    }
    if any(&["translate host", "lookup", "resolve", "nodename", "name or service", "host and database are required"]) {
        0
    } else if any(&["refused", "timed out", "timeout", "unreachable", "invalid port", "port must be", "ssh", "error connecting"]) {
        1
    } else if any(&["password", "authentication", "role", "does not exist", "permission denied"]) {
        2
    } else {
        3
    }
}

fn step_fix(step: usize) -> &'static str {
    match step {
        0 => "Check the spelling of the host, or your VPN.",
        1 => "Check the port, and that the server accepts connections from this machine.",
        2 => "Check the user, the password and the database. The password is stored in your system keychain.",
        _ => "The server answered but could not be read. Check that it is PostgreSQL.",
    }
}

/// PostgreSQL servers on this machine: Docker containers first, then
/// common ports nothing else claimed.
fn discover_local() -> Vec<LocalServer> {
    let mut found = docker_ps().map(|out| connection::postgres_containers(&out)).unwrap_or_default();
    for port in [5432, 5433] {
        if found.iter().any(|f| f.port == port) {
            continue;
        }
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            found.push(LocalServer {
                label: "localhost".into(),
                port,
                from_docker: false,
            });
        }
    }
    found
}

/// `docker ps` output, if Docker is installed and running. Gives up after
/// two seconds (a stopped daemon can hang the CLI).
fn docker_ps() -> Option<String> {
    // Apps opened from the Finder don't get the shell's PATH.
    const BINARIES: [&str; 4] = [
        "docker",
        "/usr/local/bin/docker",
        "/opt/homebrew/bin/docker",
        "/Applications/Docker.app/Contents/Resources/bin/docker",
    ];
    for bin in BINARIES {
        let Ok(mut child) = Command::new(bin)
            .args(["ps", "--format", "{{.Names}}\t{{.Image}}\t{{.Ports}}"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    let mut out = String::new();
                    child.stdout.take()?.read_to_string(&mut out).ok()?;
                    return Some(out);
                }
                Ok(None) if started.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(25)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                _ => return None,
            }
        }
    }
    None
}

/// The dialog's bottom bar.
fn footer_bar() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .mt_auto()
        .px(px(22.))
        .py(px(14.))
        .border_t_1()
        .border_color(c(DIVIDER))
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::{failed_step, initials};

    #[test]
    fn errors_point_at_a_step() {
        assert_eq!(failed_step("error connecting to server: failed to lookup address information"), 0);
        assert_eq!(failed_step("error connecting to server: Connection refused (os error 61)"), 1);
        assert_eq!(failed_step("FATAL: password authentication failed for user \"bob\""), 2);
        assert_eq!(failed_step("db error: FATAL: database \"nope\" does not exist"), 2);
        assert_eq!(failed_step("unexpected message from server"), 3);
    }

    #[test]
    fn initials_from_names() {
        assert_eq!(initials("analytics"), "AN");
        assert_eq!(initials("app-db-1"), "AD");
        assert_eq!(initials(""), "?");
    }
}
