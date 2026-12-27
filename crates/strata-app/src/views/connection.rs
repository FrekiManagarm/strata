//! The connection screen, to add a connection or edit a saved one.
//!
//! Left: where the server is (a URL, or its parts in fields, with the
//! servers found on this machine), the network (TLS and SSH tunnel), then
//! the rarer settings: password command, project, color and statement
//! timeout. Right: its name, environment, read-only switch and agent
//! access, and the checks of a connection test.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::CHANNELS;
use crate::backend;
use crate::ui::*;
use crate::views::plug::{self, discover_local, url_field};
use strata_core::agent::Access;
use strata_core::connection::{
    self, ConnectionColor, ConnectionConfig, Engine, Environment, LocalServer, ServerInfo, SshTunnel, SslMode,
    is_local_host,
};

pub enum ConnectionEvent {
    /// The connection was saved; the workspace refreshes the explorer.
    /// `renamed_from`: its name before this edit, when it changed.
    Saved { name: String, renamed_from: Option<String> },
    /// The connection was deleted from its edit screen.
    Deleted(String),
    /// "Open" after saving: show that connection.
    Open(String),
    Dismiss,
}

/// Whether the screen creates a connection or edits the one named.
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

/// Side padding of the form.
const FORM_PAD: f32 = 24.;

/// The steps of a connection test, as the checks list them.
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

pub struct ConnectionView {
    mode: Mode,
    fields: Fields,
    /// The address as one URL; what it says is spread over `fields`.
    url: Entity<InputState>,
    /// The address is typed as a URL, not in the fields.
    by_url: bool,
    /// The password in `fields` was read in the URL.
    url_password: bool,
    /// The `sslmode` last read in the URL.
    url_ssl_mode: Option<SslMode>,
    /// Names of the saved connections, in the sidebar's order.
    channels: Vec<String>,
    /// Servers found on this machine; `None` while still looking.
    found: Option<Vec<LocalServer>>,
    /// Picked by hand; `None` follows the guess from the host and database.
    environment: Option<Environment>,
    read_only: bool,
    /// What agents may do on it, before [`Self::agents`] caps it.
    agent_access: Access,
    /// Editing: the access already saved.
    saved_access: Access,
    /// Color of its mark in the sidebar. `None`: the environment's.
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
    /// The save is running.
    saving: bool,
    /// Counts the tests, to tell the last one's result from an older one's.
    test_run: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectionEvent> for ConnectionView {}

impl ConnectionView {
    /// The screen for a new connection.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(Mode::New, window, cx);
        this.url.update(cx, |s, cx| s.focus(window, cx));
        this.discover(cx);
        this
    }

    /// The screen for the saved connection `name`, filled once its settings
    /// load. An empty password keeps the stored one. With `drafts_pending`
    /// (drafts on its tables), it can't be renamed or deleted.
    pub fn edit(name: String, drafts_pending: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(Mode::Edit(name.clone()), window, cx);
        this.drafts_pending = drafts_pending;
        this.loading = true;
        this.advanced = true;
        this.by_url = false;
        let load = move |b: &dyn backend::Backend| -> anyhow::Result<_> {
            let access = b.agent_access().into_iter().find(|e| e.connection == name).map_or(Access::None, |e| e.access);
            Ok((b.connection_config(&name)?, access))
        };
        backend::spawn_in(window, cx, load, |this, result, window, cx| {
            this.loading = false;
            match result {
                Ok((config, access)) => {
                    this.fill_config(&config, window, cx);
                    this.agent_access = access;
                    this.saved_access = access;
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
        this
    }

    /// The saved connection being edited, by its current name.
    pub fn edited(&self) -> Option<&str> {
        match (&self.saved, &self.mode) {
            (Some(name), _) | (None, Mode::Edit(name)) => Some(name),
            (None, Mode::New) => None,
        }
    }

    /// Whether it adds a connection rather than editing one.
    pub fn is_new(&self) -> bool {
        self.mode == Mode::New
    }

    /// Tell it which connections are saved, in order.
    pub fn set_channels(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        self.channels = names;
        cx.notify();
    }

    fn build(mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editing = matches!(mode, Mode::Edit(_));
        let mut subscriptions = vec![];
        let mut field = |placeholder: &str, masked: bool, kind: FieldKind, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked));
            subscriptions.push(cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        this.note = None;
                        match kind {
                            FieldKind::Url => this.on_url(&value, window, cx),
                            FieldKind::Address if value.contains("://") => this.split_url(&value, window, cx),
                            FieldKind::Password if value.contains("://") => this.split_url(&value, window, cx),
                            FieldKind::Password => this.url_password = false,
                            _ => {}
                        }
                        // Any edit invalidates the last test result.
                        this.test = TestState::Idle;
                        this.error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary: true, .. } => this.save(cx),
                    InputEvent::PressEnter { .. } if matches!(kind, FieldKind::Url) => this.test_connection(cx),
                    _ => {}
                }
            }));
            input
        };
        let url = field(plug::URL_EXAMPLE, false, FieldKind::Url, cx);
        let fields = Fields {
            user: field("postgres", false, FieldKind::Address, cx),
            password: field(if editing { "unchanged" } else { "password" }, true, FieldKind::Password, cx),
            host: field("localhost", false, FieldKind::Address, cx),
            port: field("5432", false, FieldKind::Address, cx),
            database: field("app_dev", false, FieldKind::Address, cx),
            name: field("Same as the database", false, FieldKind::Setting, cx),
            password_command: field("May use %HOSTNAME% %PORT% %USERNAME%", false, FieldKind::Setting, cx),
            command_expiry: field("0", false, FieldKind::Setting, cx),
            project: field("Optional", false, FieldKind::Setting, cx),
            timeout: field("No limit", false, FieldKind::Setting, cx),
            ssh_host: field("bastion.example.com", false, FieldKind::Setting, cx),
            ssh_port: field("22", false, FieldKind::Setting, cx),
            ssh_user: field("ubuntu", false, FieldKind::Setting, cx),
            ssh_key: field("ssh-agent", false, FieldKind::Setting, cx),
        };
        Self {
            mode,
            fields,
            url,
            by_url: true,
            url_password: false,
            url_ssl_mode: None,
            channels: vec![],
            found: None,
            environment: None,
            read_only: false,
            agent_access: Access::None,
            saved_access: Access::None,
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
            saving: false,
            test_run: 0,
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

    fn is_read_only(&self, cx: &App) -> bool {
        self.read_only || self.environment(cx).forces_read_only()
    }

    /// The picked agent access, never past reading on a read-only connection.
    fn agents(&self, cx: &App) -> Access {
        match self.agent_access {
            Access::Draft if self.is_read_only(cx) => Access::Read,
            access => access,
        }
    }

    /// Its shortcut, when it has one: `⌃3`.
    fn channel_key(&self) -> Option<String> {
        let name = match (&self.saved, &self.mode) {
            (Some(name), _) | (None, Mode::Edit(name)) => Some(name),
            (None, Mode::New) => None,
        };
        let slot = name.and_then(|n| self.channels.iter().position(|c| c == n)).unwrap_or(self.channels.len());
        (slot < CHANNELS).then(|| format!("⌃{}", slot + 1))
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
            read_only: self.is_read_only(cx),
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

    /// The URL field changed: spread it over the fields once it is whole.
    fn on_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if url.trim().is_empty() {
            if self.is_new() {
                self.fill("", "", "", "", "", window, cx);
                self.url_password = false;
            }
            return;
        }
        let Some(p) = connection::parse_url(url) else { return };
        // A password typed in its field outlives an URL without one, but
        // only for the same user of the same server.
        let f = &self.fields;
        let same = self.value(&f.host, cx) == p.host && self.value(&f.user, cx) == p.user;
        let kept = p.password.is_empty() && !self.url_password && same;
        let password = if kept { f.password.read(cx).value().to_string() } else { p.password.clone() };
        self.fill(&p.user, &password, &p.host, &p.port, &p.database, window, cx);
        self.url_password = !kept;
        if p.ssl_mode != self.url_ssl_mode {
            self.ssl_mode = p.ssl_mode;
            self.url_ssl_mode = p.ssl_mode;
        }
    }

    /// The address as a URL, without the password.
    fn address_url(&self, cx: &App) -> String {
        let f = &self.fields;
        let (user, host, port) = (self.value(&f.user, cx), self.value(&f.host, cx), self.value(&f.port, cx));
        format!(
            "postgres://{}{}/{}",
            if user.is_empty() { String::new() } else { format!("{user}@") },
            if port.is_empty() { host } else { format!("{host}:{port}") },
            self.value(&f.database, cx)
        )
    }

    /// Type the address as a URL, or in the fields.
    fn set_by_url(&mut self, by_url: bool, window: &mut Window, cx: &mut Context<Self>) {
        if by_url == self.by_url {
            return;
        }
        self.by_url = by_url;
        self.note = None;
        self.error = None;
        if by_url && !self.value(&self.fields.host, cx).is_empty() {
            self.show_url(window, cx);
        }
        let first = if by_url { &self.url } else { &self.fields.host };
        first.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Write the fields' address in the URL field.
    fn show_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.address_url(cx);
        self.url.update(cx, |s, cx| s.set_value(url, window, cx));
        self.url_password = false;
        self.url_ssl_mode = None;
    }

    /// Why the address can't be used yet.
    fn address_problem(&self, cx: &App) -> Option<String> {
        let url = self.value(&self.url, cx);
        if self.by_url && (!url.is_empty() || !self.is_new()) {
            return plug::url_problem(&url);
        }
        let missing = if self.by_url { "Paste a connection URL first." } else { "Add a host first." };
        self.value(&self.fields.host, cx).is_empty().then(|| missing.into())
    }

    /// The settings to test or save, else say why there are none.
    fn ready_config(&mut self, cx: &mut Context<Self>) -> Option<ConnectionConfig> {
        self.tried = true;
        let config = match self.address_problem(cx) {
            Some(problem) => Err(problem),
            None => self.config(cx),
        };
        cx.notify();
        match config {
            Ok(config) => Some(config),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    /// A URL typed or pasted into one part of the address: spread it over
    /// all the parts.
    fn split_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = connection::parse_url(url) else {
            self.note = plug::url_problem(url);
            return;
        };
        let note = if p.password.is_empty() {
            "URL split into its parts."
        } else {
            "URL split into its parts. The password goes to the keychain when you save."
        };
        self.fill(&p.user, &p.password, &p.host, &p.port, &p.database, window, cx);
        self.url_password = false;
        if p.ssl_mode.is_some() {
            self.ssl_mode = p.ssl_mode;
        }
        self.note = Some(note.into());
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, user: &str, password: &str, host: &str, port: &str, db: &str, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.fields;
        // A new address is guessed anew; an edited connection keeps the
        // environment it was given.
        let moved = self.value(&f.host, cx) != host || self.value(&f.database, cx) != db;
        if moved && self.is_new() {
            self.environment = None;
        }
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
        self.test = TestState::Idle;
        self.tried = false;
        cx.notify();
    }

    fn pick_found(&mut self, server: LocalServer, window: &mut Window, cx: &mut Context<Self>) {
        self.fill("postgres", "", "localhost", &server.port.to_string(), "postgres", window, cx);
        let name = if server.from_docker { server.label.clone() } else { String::new() };
        self.fields.name.update(cx, |s, cx| s.set_value(name, window, cx));
        self.show_url(window, cx);
        self.error = None;
        self.note = Some(if server.from_docker {
            format!("Filled from the running container {}. If it has a password, add it in the fields.", server.label)
        } else {
            format!("Filled from the server on localhost:{}. If it has a password, add it in the fields.", server.port)
        });
    }

    /// Look for PostgreSQL servers on this machine, off the UI thread.
    fn discover(&mut self, cx: &mut Context<Self>) {
        let task = backend::blocking(cx, discover_local);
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
        if self.loading || self.saved.is_some() || matches!(self.test, TestState::Testing) {
            return;
        }
        let Some(config) = self.ready_config(cx) else { return };
        self.error = None;
        self.test = TestState::Testing;
        self.test_run += 1;
        let run = self.test_run;
        backend::spawn(cx, move |b| b.test_connection(&config), move |this, result, cx| {
            // Something was edited meanwhile: this says nothing about it.
            if run != this.test_run || !matches!(this.test, TestState::Testing) {
                return;
            }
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
        if self.loading || self.saving || self.saved.is_some() {
            return;
        }
        let Some(config) = self.ready_config(cx) else { return };
        self.saving = true;
        self.error = None;
        let access = Some(self.agents(cx)).filter(|a| *a != self.saved_access);
        let name = config.name.clone();
        let editing = match &self.mode {
            Mode::Edit(n) => Some(n.clone()),
            Mode::New => None,
        };
        let renamed_from = editing.clone().filter(|old| *old != name);
        let save = move |b: &dyn backend::Backend| -> anyhow::Result<_> {
            b.save_connection(&config, editing.as_deref())?;
            // The connection is saved whatever happens to its agent access.
            Ok(access.and_then(|a| b.set_agent_access(&config.name, a).err()).map(|e| format!("Saved, but not its agent access: {e:#}")))
        };
        backend::spawn(cx, save, move |this, result, cx| {
            this.saving = false;
            match result {
                Ok(warning) => {
                    this.error = warning;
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
        self.url.update(cx, |s, cx| s.set_value("", window, cx));
        self.by_url = true;
        self.url_password = false;
        self.url_ssl_mode = None;
        self.agent_access = Access::None;
        self.environment = None;
        self.read_only = false;
        self.color = None;
        self.ssh = false;
        self.ssl_mode = None;
        self.test = TestState::Idle;
        self.tried = false;
        self.note = None;
        self.saved = None;
        self.error = None;
        self.url.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.mode {
            Mode::New => "New connection".to_string(),
            Mode::Edit(name) => name.clone(),
        };
        pane_header()
            .px(px(FORM_PAD))
            .pr(px(10.))
            .child(screen_title(Engine::Postgres.label(), title))
            .child(div().flex_1())
            .child(
                icon_btn("conn-close", IconName::X)
                    .test_support()
                    .tooltip(tip("Close  Esc"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))),
            )
    }

    fn render_where(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let copy = self.address_url(cx);
        let has_host = !self.value(&self.fields.host, cx).is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .child(heading("Server", 13.))
                    .child(div().flex_1())
                    .when(has_host, |d| {
                        d.child(
                            icon_btn("copy-url", IconName::Copy)
                                .tooltip(tip("Copy the URL, without the password"))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                        )
                    })
                    .child(
                        seg_group()
                            .child(
                                seg("where-url", "URL", self.by_url)
                                    .test_support()
                                    .on_click(cx.listener(|this, _, window, cx| this.set_by_url(true, window, cx))),
                            )
                            .child(
                                seg("where-fields", "Fields", !self.by_url)
                                    .test_support()
                                    .on_click(cx.listener(|this, _, window, cx| this.set_by_url(false, window, cx))),
                            ),
                    ),
            )
            .child(if self.by_url { self.render_url(cx) } else { self.render_fields(cx) })
            .children(self.note.clone().map(|n| text(n, 12.5, MUTED)))
            .when(self.is_new(), |d| d.child(self.render_found(cx)))
    }

    fn render_url(&self, cx: &App) -> AnyElement {
        let url = self.value(&self.url, cx);
        let wrong = plug::wrong_scheme(&url);
        let refused = self.tried && self.error.is_some() && self.address_problem(cx).is_some();
        let f = &self.fields;
        let parsed = connection::parse_url(&url).is_some();
        let password = !f.password.read(cx).value().is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().child(url_field(&self.url, "conn-url", 34., wrong.is_some() || refused)))
            .children(wrong.map(|e| text(e, 12.5, RED_SOFT)))
            .when(parsed, |d| {
                let port = self.value(&f.port, cx);
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(14.))
                        .gap_y(px(4.))
                        .child(plug::fact("Host", self.value(&f.host, cx)))
                        .child(plug::fact("Port", port))
                        .child(plug::fact("Database", self.value(&f.database, cx)))
                        .child(plug::fact("User", self.value(&f.user, cx)))
                        .when(password, |d| d.child(text("Password saved to the keychain", 12., SUBTLE))),
                )
            })
            .into_any_element()
    }

    fn render_fields(&self, cx: &App) -> AnyElement {
        let f = &self.fields;
        let no_host = self.tried && self.value(&f.host, cx).is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(labelled("Host", field(&f.host, "conn-host").when(no_host, |i| i.border_color(c(RED)))).flex_1())
                    .child(labelled("Port", field(&f.port, "conn-port")).w(px(90.)))
                    .child(labelled("Database", field(&f.database, "conn-database")).w(relative(0.32))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(labelled("User", field(&f.user, "conn-user")).flex_1())
                    .child(labelled("Password (saved to the keychain)", field(&f.password, "conn-password")).flex_1()),
            )
            .into_any_element()
    }

    fn render_found(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, port) = (self.value(&self.fields.host, cx), self.value(&self.fields.port, cx));
        let note = match &self.found {
            None => Some("Looking for servers on this machine…"),
            Some(found) if found.is_empty() => Some("No PostgreSQL server is running on this machine."),
            Some(_) => None,
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .when(note.is_none(), |d| d.child(text("On this machine", 12.5, SUBTLE).mr(px(2.))))
            .children(self.found.iter().flatten().enumerate().map(|(i, server)| {
                let on = host == "localhost" && port == server.port.to_string();
                let picked = server.clone();
                div()
                    .id(("found", i))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(if on { FAINT } else { LINE }))
                    .cursor_pointer()
                    .when(on, |d| d.bg(c(ITEM_SEL)))
                    .when(!on, |d| d.hover(|s| s.bg(c(HOVER))))
                    .child(icon(if server.from_docker { IconName::Container } else { IconName::Server }, 13., SUBTLE))
                    .child(text(plug::server_name(server), 12.5, STRONG))
                    .when(server.from_docker, |d| d.child(text(server.port.to_string(), 12., SUBTLE)))
                    .tooltip(tip(format!("{}, localhost:{}", plug::server_kind(server), server.port)))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_found(picked.clone(), window, cx)))
            }))
            .children(note.map(|n| text(n, 12.5, SUBTLE)))
    }

    fn render_network(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let f = &self.fields;
        let host = self.value(&f.host, cx);
        let effective = self.ssl_mode.unwrap_or_else(|| SslMode::default_for(&host));
        let pick = |mode: Option<SslMode>, label: &'static str, cx: &mut Context<Self>| {
            seg(SharedString::from(format!("tls-{}", mode.map_or("auto", SslMode::tag))), label, self.ssl_mode == mode)
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ssl_mode = mode;
                    this.test = TestState::Idle;
                    cx.notify();
                }))
        };
        let modes = std::iter::once((None, "Automatic")).chain(SslMode::ALL.into_iter().map(|m| (Some(m), m.label())));
        let modes: Vec<_> = modes.map(|(mode, label)| pick(mode, label, cx)).collect();
        let note = match (self.ssl_mode, effective) {
            (None, _) if host.is_empty() => "Required, unless the server is on this machine.",
            (None, SslMode::Require) => "Required, as for any server off this machine.",
            (None, _) => "If offered, as this server is on this machine.",
            (_, SslMode::Require) => "Certificate and host name checked.",
            (_, SslMode::Prefer) => "Someone on the network could turn it off.",
            (_, SslMode::Disable) => "Password and data cross the network unencrypted.",
        };
        let safe = effective == SslMode::Require || is_local_host(&host);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading("Network", 13.))
            .child(
                option_row("Encryption").child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(12.))
                        .gap_y(px(6.))
                        .child(seg_group().children(modes))
                        .child(text(note, 12.5, if safe { SUBTLE } else { RED_SOFT })),
                ),
            )
            .child(
                option_row("SSH tunnel")
                    .child(Switch::new("ssh").checked(self.ssh).on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.ssh = *on;
                        this.test = TestState::Idle;
                        cx.notify();
                    })))
                    .child(text("Reach the database through a bastion host.", 12.5, SUBTLE)),
            )
            .when(self.ssh, |d| {
                d.child(
                    option_row("")
                        .items_end()
                        .child(labelled("Bastion user", field(&f.ssh_user, "conn-ssh-user")).w(px(130.)))
                        .child(labelled("Bastion host", field(&f.ssh_host, "conn-ssh-host")).flex_1())
                        .child(labelled("Port", field(&f.ssh_port, "conn-ssh-port")).w(px(80.)))
                        .child(labelled("Private key", field(&f.ssh_key, "conn-ssh-key")).flex_1()),
                )
                .child(option_row("").child(text(
                    "Leave the key empty to use ssh-agent. The bastion must already be in ~/.ssh/known_hosts.",
                    12.5,
                    SUBTLE,
                )))
            })
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let f = &self.fields;
        let mut set = vec![];
        if self.has_command(cx) {
            set.push("password command");
        }
        if !self.value(&f.project, cx).is_empty() {
            set.push("project");
        }
        if self.color.is_some() {
            set.push("color");
        }
        if !self.value(&f.timeout, cx).is_empty() {
            set.push("statement timeout");
        }
        let summary = if set.is_empty() { "Password command, project, color, timeout".to_string() } else { format!("{} set", set.join(", ")) };
        let row = option_row;
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .id("advanced")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(heading("More settings", 13.))
                    .child(icon(if self.advanced { IconName::ChevronDown } else { IconName::ChevronRight }, 13., SUBTLE))
                    .when(!self.advanced, |d| d.child(text(summary, 12.5, SUBTLE).ml(px(4.)).min_w_0().truncate()))
                    .test_support()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(self.advanced, |d| {
                d.child(row("Password command").child(div().flex_1().min_w_0().child(field(&f.password_command, "conn-command"))))
                    .when(self.has_command(cx), |d| {
                        d.child(
                            row("Expires after")
                                .child(div().w(px(110.)).child(field(&f.command_expiry, "conn-expiry").suffix(text("s", 12., SUBTLE))))
                                .child(text("Its password stays in memory this long. 0 runs it at every login.", 12.5, SUBTLE)),
                        )
                    })
                    .child(
                        row("Project")
                            .child(div().w(px(200.)).child(field(&f.project, "conn-project")))
                            .child(text("Groups related connections.", 12.5, SUBTLE)),
                    )
                    .child(row("Color").child(self.render_swatches(cx)))
                    .child(
                        row("Statement timeout")
                            .child(div().w(px(110.)).child(field(&f.timeout, "conn-timeout").suffix(text("s", 12., SUBTLE))))
                            .child(text("Cancels longer queries on the server.", 12.5, SUBTLE)),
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

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(name) = &self.saved {
            return self.render_saved(name, cx);
        }
        if self.confirm_delete {
            return self.render_confirm_delete(cx);
        }
        let editing = self.editing();
        let can_delete = editing && !self.loading && !self.drafts_pending;
        let ready = !self.loading && !self.saving && self.address_problem(cx).is_none();
        let save = match (self.saving, editing) {
            (true, _) => "Saving…",
            (_, true) => "Save changes",
            (_, false) => "Save and connect",
        };
        let testing = matches!(self.test, TestState::Testing);
        footer_bar()
            .when(editing, |d| {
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
            .child(div().flex_1())
            .when(editing, |d| {
                d.child(btn("conn-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))))
            })
            .child(
                btn("test-conn", if testing { "Testing…" } else { "Test connection" })
                    .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
            )
            .child(
                btn_primary("conn-save", save)
                    .tooltip("⌘↵")
                    .opacity(if ready { 1. } else { 0.5 })
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .into_any_element()
    }

    /// The footer once saved: where it is, and what next.
    fn render_saved(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let read_only = if self.is_read_only(cx) { ", read-only" } else { "" };
        let done = match (&self.renamed_from, self.channel_key()) {
            (Some(old), _) => format!("“{old}” is now “{name}”."),
            _ if self.editing() => format!("{name} is updated. New sessions use these settings."),
            (_, Some(key)) => format!("{name} is saved{read_only}. Press {key} to open it."),
            (_, None) => format!("{name} is saved{read_only}."),
        };
        let open = name.to_string();
        footer_bar()
            .child(icon(IconName::CircleCheck, 15., GREEN_SOFT))
            .child(text(done, 13., STRONG).flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM))
            .child(if self.editing() {
                btn("conn-done", "Done").on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss)))
            } else {
                btn("conn-another", "Add another").on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)))
            })
            .child(
                btn_primary("conn-open", "Open")
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ConnectionEvent::Open(open.clone())))),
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
            .rounded_b(px(PANE_CORNER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(text(format!("Delete “{name}”?"), 13., STRONG).font_weight(FontWeight::MEDIUM))
                    .child(text("Its settings and saved password are removed. The database itself is untouched.", 12.5, MUTED)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(8.))
                    .child(btn("conn-delete-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = false;
                        cx.notify();
                    })))
                    .child(
                        btn_danger("conn-delete-confirm", if self.deleting { "Deleting…" } else { "Delete" })
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Its name, and how its line will look in the sidebar.
    fn render_name(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name: AnyElement = if self.editing() && self.drafts_pending {
            // Renaming would strand the drafts on its open tables.
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(text(self.display_name(cx), 13., STRONG))
                .child(text("Apply or discard its drafts to rename it.", 12.5, SUBTLE))
                .into_any_element()
        } else {
            field(&self.fields.name, "conn-name").font_family(sans()).text_size(px(13.)).into_any_element()
        };
        panel_section().child(labelled("Name", name)).when(self.is_new(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(text("Shown as", 12.5, SUBTLE).flex_none())
                    .child(led(env_color(self.environment(cx)), 8.))
                    .child(text(self.display_name(cx), 13., STRONG).min_w_0().truncate())
                    .when(self.is_read_only(cx), |d| d.child(icon(IconName::Lock, 12., DIM)))
                    .child(div().flex_1())
                    .children(self.channel_key().map(kbd)),
            )
        })
    }

    /// Environment, read-only and agent access.
    fn render_safety(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let env = self.environment(cx);
        let note = match (self.environment, self.guessed_environment(cx)) {
            (Some(_), _) => "",
            (None, Some(_)) => "Guessed from the host",
            (None, None) => "Unknown, treated as production",
        };
        let envs: Vec<_> = Environment::ALL
            .into_iter()
            .map(|e| {
                seg_box(SharedString::from(format!("env-{}", e.tag())), e == env)
                    .child(led(env_color(e), 7.))
                    .child(e.label())
                    .test_support()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.environment = Some(e);
                        cx.notify();
                    }))
            })
            .collect();
        let forced = env.forces_read_only();
        let read_only = self.is_read_only(cx);
        let read_only_note = match (forced, read_only) {
            (true, _) => "Always on for production.",
            (false, true) => "Strata can't change anything.",
            (false, false) => "Changes go through a draft you review.",
        };
        let access = self.agents(cx);
        let levels: Vec<_> = Access::ALL
            .into_iter()
            .map(|level| {
                let (id, label) = match level {
                    Access::None => ("agents-off", "Off"),
                    Access::Read => ("agents-read", "Read"),
                    Access::Draft => ("agents-draft", "Draft"),
                };
                let barred = level == Access::Draft && read_only;
                seg(id, label, level == access)
                    .when(barred, |d| d.opacity(0.4).cursor_not_allowed().tooltip(tip("Never on a read-only connection")))
                    .test_support()
                    .when(!barred, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.agent_access = level;
                            cx.notify();
                        }))
                    })
            })
            .collect();
        let access_note = match access {
            Access::None => "Agents can't see this database.",
            Access::Read => "Agents can read it, never change it.",
            Access::Draft => "Agents can read it and propose changes you review.",
        };
        let hint = |s: &'static str| text(s, 12.5, SUBTLE);
        panel_section()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(lab("Environment"))
                    .child(seg_group().children(envs))
                    .when(!note.is_empty(), |d| d.child(hint(note))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(1.)).child(text("Read-only", 13., STRONG)).child(hint(read_only_note)))
                    .child(
                        div().flex_none().opacity(if forced { 0.6 } else { 1. }).child(Switch::new("read-only").checked(read_only).on_click(
                            cx.listener(move |this, on: &bool, _, cx| {
                                if !forced {
                                    this.read_only = *on;
                                    cx.notify();
                                }
                            }),
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(lab("Agent access"))
                    .child(seg_group().children(levels))
                    .child(hint(access_note)),
            )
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
            metas[3] = format!("{}, {} ms", info.version, info.latency_ms);
        }
        std::array::from_fn(|i| {
            let shown = matches!(states[i], Step::Done | Step::Failed);
            (states[i], if shown { metas[i].clone() } else { String::new() })
        })
    }

    fn render_checks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (head, color) = match &self.test {
            TestState::Idle => ("Not tested yet", SUBTLE),
            TestState::Testing => ("Testing…", SUBTLE),
            TestState::Ok(_) => ("All checks passed", GREEN_SOFT),
            TestState::Failed { .. } => ("Can't connect", RED_SOFT),
        };
        let spin = !cx.reduce_motion();
        let idle = matches!(self.test, TestState::Idle);
        let rows: Vec<AnyElement> = if idle {
            vec![]
        } else {
            self.steps(cx)
                .into_iter()
                .enumerate()
                .map(|(i, (state, meta))| {
                    let mark: AnyElement = match state {
                        Step::Done => icon(IconName::CircleCheck, 14., GREEN_SOFT).into_any_element(),
                        Step::Failed => icon(IconName::CircleAlert, 14., RED).into_any_element(),
                        Step::Running if spin => Icon::new(IconName::RefreshCw)
                            .size(px(13.))
                            .text_color(c(MUTED))
                            .with_animation("step-spin", Animation::new(Duration::from_millis(700)).repeat(), |icon, t| {
                                icon.rotate(radians(t * std::f32::consts::TAU))
                            })
                            .into_any_element(),
                        _ => div().size(px(6.)).rounded_full().bg(c(CONTROL)).into_any_element(),
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(26.))
                        .child(div().w(px(16.)).flex_none().flex().items_center().justify_center().child(mark))
                        .child(text(STEPS[i], 12.5, if state == Step::Pending { DIM } else { STRONG }).flex_none())
                        .child(text(meta, 12., SUBTLE).flex_1().min_w_0().truncate().text_right())
                        .into_any_element()
                })
                .collect()
        };
        panel_section()
            .border_b_0()
            .child(div().flex().items_center().child(heading("Connection test", 13.)).child(text(head, 12.5, color).ml_auto()))
            .when(idle, |d| {
                d.child(
                    text("The test resolves the host, connects, signs in and reads the version. If it fails, you see at which step.", 12.5, SUBTLE)
                        .line_height(rems(1.5)),
                )
            })
            .child(div().flex().flex_col().children(rows))
            .children(match &self.test {
                TestState::Failed { step, message } => Some(
                    notice(RED_WASH, Some(RED_EDGE))
                        .gap(px(4.))
                        .line_height(rems(1.45))
                        .child(mono_text(message.clone(), 12., RED_SOFT))
                        .child(text(step_fix(*step), 12.5, TEXT)),
                ),
                _ => None,
            })
    }
}

impl Render for ConnectionView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Once saved, the form only shows what was saved.
        let locked = self.saved.is_some();
        let form = div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(28.))
            .px(px(FORM_PAD))
            .py(px(18.))
            .when(self.loading || locked, |d| d.opacity(0.5))
            .child(self.render_where(cx))
            .child(self.render_network(cx))
            .child(self.render_advanced(cx))
            .when(locked, |d| d.child(div().absolute().inset_0().occlude()));
        let left = pane()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_header(cx))
            // The form scrolls; the error and the footer stay in view.
            .child(div().id("conn-form").flex_1().min_h_0().overflow_y_scroll().child(form))
            .children(self.error.clone().map(|e| {
                div().id("conn-error").flex_none().px(px(FORM_PAD)).py(px(9.)).bg(ca(RED_WASH)).border_t_1().border_color(ca(RED_EDGE)).test_support().child(text(e, 12.5, RED_SOFT))
            }))
            .child(self.render_footer(cx));
        let settings = div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .when(self.loading, |d| d.opacity(0.5))
            .child(self.render_name(cx))
            .child(self.render_safety(cx))
            .when(locked, |d| d.child(div().absolute().inset_0().occlude()));
        let right = pane().w(px(340.)).flex_none().h_full().child(
            div().id("conn-side").size_full().overflow_y_scroll().flex().flex_col().child(settings).child(self.render_checks(cx)),
        );
        div().size_full().flex().gap(px(GAP)).child(left).child(right)
    }
}

/// What a text field is for, which decides what typing in it does.
#[derive(Clone, Copy)]
enum FieldKind {
    /// The whole address: spread over the others.
    Url,
    /// A part of the address: a URL pasted there is split.
    Address,
    Password,
    Setting,
}

/// A text field in the design's shape.
fn field(input: &Entity<InputState>, id: &'static str) -> Input {
    input_h(Input::new(input), 30.).id(id).rounded(px(8.)).font_family(mono()).text_size(px(12.5))
}

/// A field under its label.
fn labelled(label: &'static str, field: impl IntoElement) -> Div {
    div().flex().flex_col().min_w_0().gap(px(5.)).child(lab(label)).child(field)
}

/// A row of the network and other settings, with its label.
fn option_row(label: &'static str) -> Div {
    div().flex().items_center().gap(px(12.)).child(text(label, 13., TEXT).w(px(130.)).flex_none())
}

/// A part of the right pane.
fn panel_section() -> Div {
    div().flex().flex_none().flex_col().gap(px(10.)).px(px(20.)).py(px(16.)).border_b_1().border_color(c(DIVIDER))
}

/// The bottom bar of the form.
fn footer_bar() -> Div {
    action_bar().px(px(FORM_PAD))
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


#[cfg(test)]
#[path = "connection_tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::failed_step;

    #[test]
    fn errors_point_at_a_step() {
        assert_eq!(failed_step("error connecting to server: failed to lookup address information"), 0);
        assert_eq!(failed_step("error connecting to server: Connection refused (os error 61)"), 1);
        assert_eq!(failed_step("FATAL: password authentication failed for user \"bob\""), 2);
        assert_eq!(failed_step("db error: FATAL: database \"nope\" does not exist"), 2);
        assert_eq!(failed_step("unexpected message from server"), 3);
    }
}
