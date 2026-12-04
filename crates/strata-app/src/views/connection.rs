//! Connection dialog, to add a connection or edit a saved one.
//!
//! Three cards: Connection (a pasted URL, credentials, the password
//! command and how long its password is reused), Security (the
//! environment) and Behaviour (read-only, explorer project, statement
//! timeout). Labels on the left, inline fields on the right. A connection
//! test, then save.

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::backend;
use crate::ui::*;
use strata_core::connection::{self, ConnectionConfig, Engine, Environment, ServerInfo};

pub enum ConnectionEvent {
    /// The connection was saved; the workspace refreshes the explorer.
    Saved,
    Dismiss,
}

/// Whether the dialog creates a connection or edits the one named.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    New,
    Edit(String),
}

/// Result of the last "Test".
enum TestState {
    Idle,
    Testing,
    Ok(ServerInfo),
    Failed(String),
}

/// One text field per connection setting.
struct Fields {
    url: Entity<InputState>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    password_command: Entity<InputState>,
    command_expiry: Entity<InputState>,
    project: Entity<InputState>,
    timeout: Entity<InputState>,
}

pub struct ConnectionDialog {
    mode: Mode,
    fields: Fields,
    environment: Environment,
    read_only: bool,
    /// Editing: the saved settings are still loading.
    loading: bool,
    test: TestState,
    /// Name of the saved connection, once saved.
    saved: Option<String>,
    /// Why the settings couldn't be loaded, tested or saved.
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectionEvent> for ConnectionDialog {}

/// Width of the label column.
const LABEL_W: f32 = 150.;

impl ConnectionDialog {
    /// The dialog for a new connection.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self::build(Mode::New, window, cx);
        this.fields.url.update(cx, |s, cx| s.focus(window, cx));
        this
    }

    /// The dialog for the saved connection `name`, filled once its settings
    /// load. Its name can't change; an empty password keeps the stored one.
    pub fn edit(name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(Mode::Edit(name.clone()), window, cx);
        this.loading = true;
        backend::spawn_in(window, cx, move |b| b.connection_config(&name), |this, result, window, cx| {
            this.loading = false;
            match result {
                Ok(config) => this.fill(&config, window, cx),
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
        this
    }

    fn build(mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![];
        let mut field = |placeholder: &str, masked: bool, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked));
            // Any edit invalidates the last test result.
            subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.test = TestState::Idle;
                    this.error = None;
                }
                cx.notify();
            }));
            input
        };
        let editing = matches!(mode, Mode::Edit(_));
        let fields = Fields {
            url: field("Paste a connection URL", false, cx),
            name: field("Named after the database", false, cx),
            host: field("localhost", false, cx),
            port: field("5432", false, cx),
            database: field("postgres", false, cx),
            user: field("Required", false, cx),
            password: field(
                if editing { "Unchanged, kept in the keychain" } else { "Optional, kept in the keychain" },
                true,
                cx,
            ),
            password_command: field("May use %HOSTNAME% %PORT% %USERNAME%", false, cx),
            command_expiry: field("0", false, cx),
            project: field("Optional", false, cx),
            timeout: field("No limit", false, cx),
        };
        Self {
            mode,
            fields,
            environment: Environment::Staging,
            read_only: true,
            loading: false,
            test: TestState::Idle,
            saved: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    /// Put a saved connection's settings in the fields.
    fn fill(&mut self, config: &ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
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
        ] {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.environment = config.environment;
        self.read_only = config.read_only;
        self.test = TestState::Idle;
        self.error = None;
    }

    /// The settings as typed, or why they don't make sense.
    fn config(&self, cx: &App) -> Result<ConnectionConfig, String> {
        let f = &self.fields;
        let v = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let seconds = |e: &Entity<InputState>, what: &str| -> Result<Option<u64>, String> {
            let typed = v(e);
            let typed = typed.trim_end_matches('s').trim();
            if typed.is_empty() {
                return Ok(None);
            }
            typed.parse::<u64>().map(Some).map_err(|_| format!("{what} must be a number of seconds, got “{typed}”."))
        };
        let database = v(&f.database);
        let name = match &self.mode {
            Mode::Edit(name) => name.clone(),
            Mode::New => Some(v(&f.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| database.clone()),
        };
        Ok(ConnectionConfig {
            engine: Engine::Postgres,
            name,
            host: v(&f.host),
            port: v(&f.port),
            database,
            user: v(&f.user),
            password: f.password.read(cx).value().to_string(),
            environment: self.environment,
            read_only: self.read_only || self.environment.forces_read_only(),
            password_command: v(&f.password_command),
            password_ttl_secs: seconds(&f.command_expiry, "Expires after")?.unwrap_or(0),
            project: v(&f.project),
            statement_timeout_secs: seconds(&f.timeout, "Statement timeout")?,
            ssh: None,
        })
    }

    fn has_command(&self, cx: &App) -> bool {
        !self.fields.password_command.read(cx).value().trim().is_empty()
    }

    /// Fill the fields from the pasted URL, guessing the environment.
    fn fill_from_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = connection::parse_url(&self.fields.url.read(cx).value()) else {
            self.error = Some("This is not a PostgreSQL URL: postgres://user:password@host:5432/database.".into());
            return cx.notify();
        };
        if let Some(env) = connection::guess_environment(&p.host, &p.database) {
            self.environment = env;
        }
        let f = &self.fields;
        let mut values = vec![
            (&f.user, p.user),
            (&f.password, p.password),
            (&f.host, p.host),
            (&f.port, p.port),
            (&f.database, p.database),
        ];
        if self.mode == Mode::New {
            values.push((&f.name, String::new()));
        }
        for (input, value) in values {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        f.url.update(cx, |s, cx| s.set_value("", window, cx));
        self.test = TestState::Idle;
        self.error = None;
        cx.notify();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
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
                Err(e) => TestState::Failed(format!("{e:#}")),
            };
            cx.notify();
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.loading {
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
        backend::spawn(cx, move |b| b.save_connection(&config, editing.as_deref()), move |this, result, cx| {
            match result {
                Ok(()) => {
                    this.saved = Some(name);
                    cx.emit(ConnectionEvent::Saved);
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    // ------------------------------------------------------------ rendering

    fn render_saved(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let note = if self.environment.forces_read_only() {
            "It is read-only and closed to agent writes."
        } else if self.read_only {
            "It is read-only."
        } else {
            "Changes will always go through a draft."
        };
        let (title, body) = match self.mode {
            Mode::New => (format!("Connection “{name}” saved"), format!("It now shows up in the explorer. {note}")),
            Mode::Edit(_) => (format!("Connection “{name}” updated"), format!("New sessions use these settings. {note}")),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(24.))
            .pt(px(8.))
            .pb(px(24.))
            .child(div().text_color(c(GREEN_SOFT)).font_weight(FontWeight::MEDIUM).child(title))
            .child(text(body, 13., MUTED))
            .child(
                div().flex().gap(px(6.)).child(
                    btn_primary("conn-done", "Done").on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))),
                ),
            )
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let f = &self.fields;
        let editing = matches!(self.mode, Mode::Edit(_));
        let auth_failed = matches!(self.test, TestState::Failed(_));
        let prod = self.environment.forces_read_only();
        let has_url = !f.url.read(cx).value().trim().is_empty();

        // ---- Connection
        let url_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .child(icon(IconName::Link, 14., SUBTLE))
            .child(div().flex_1().min_w_0().child(inline(&f.url).id("conn-url").font_family(mono())))
            .when(has_url, |d| {
                d.child(
                    btn_primary("fill-in", "Fill in")
                        .h(px(26.))
                        .on_click(cx.listener(|this, _, window, cx| this.fill_from_url(window, cx))),
                )
            });
        let host_row = row(
            "Host",
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(inline(&f.host).id("conn-host")))
                .child(div().w(px(1.)).h(px(16.)).bg(c(LINE)))
                .child(text(":", 13., SUBTLE))
                .child(div().w(px(52.)).child(inline(&f.port).id("conn-port").font_family(mono()))),
        );
        let mut connection_rows: Vec<AnyElement> = vec![
            url_row.into_any_element(),
            row(
                "Name",
                if editing {
                    // Renaming isn't supported: the name is shown, not edited.
                    text(f.name.read(cx).value().to_string(), 13., MUTED).into_any_element()
                } else {
                    inline(&f.name).id("conn-name").into_any_element()
                },
            ),
            host_row,
            row("Database", inline(&f.database).id("conn-database")),
            row("User", inline(&f.user).id("conn-user")),
            row(
                "Password",
                inline(&f.password)
                    .id("conn-password")
                    .mask_toggle()
                    .when(auth_failed, |i| i.text_color(c(RED_SOFT))),
            ),
            row("Password command", inline(&f.password_command).id("conn-command").font_family(mono())),
        ];
        if self.has_command(cx) {
            connection_rows.push(setting(
                "Expires after",
                "Its password stays in memory this long. 0 runs it at every login.",
                boxed(&f.command_expiry, "conn-expiry", 120., Some("s")),
            ));
        }

        // ---- Security
        let env_switch = seg_group().children(Environment::ALL.into_iter().map(|env| {
            let on = self.environment == env;
            // `seg`, with the environment's dot before the label.
            div()
                .id(SharedString::from(format!("env-{}", env.tag())))
                .h(px(22.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .bg(if on { c(SEG_ON) } else { ca(0) })
                .text_color(c(if on { STRONG } else { MUTED }))
                .when(!on, |d| d.hover(|s| s.text_color(c(STRONG))))
                .child(div().size(px(7.)).rounded_full().bg(c(env_color(env))))
                .child(env.label())
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.environment = env;
                    this.test = TestState::Idle;
                    cx.notify();
                }))
        }));
        let env_note = match self.environment {
            Environment::Local => "Your machine. Changes go through a draft.",
            Environment::Staging => "Shared with the team. Changes go through a draft.",
            Environment::Prod => "Always read-only, and never writable by agents.",
        };

        // ---- Behaviour
        let read_only = self.read_only || prod;
        let access = seg_group().opacity(if prod { 0.6 } else { 1. }).children([(true, "Read-only"), (false, "Read-write")].map(
            |(ro, label)| {
                seg(if ro { "access-ro" } else { "access-rw" }, label, read_only == ro).test_support().on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !this.environment.forces_read_only() {
                            this.read_only = ro;
                            cx.notify();
                        }
                    },
                ))
            },
        ));
        let access_note = if prod {
            "Enforced on prod."
        } else if read_only {
            "No changes possible from Strata."
        } else {
            "Changes go through a draft, then Apply."
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(24.))
            .pb(px(16.))
            .when(self.loading, |d| d.opacity(0.5))
            .child(section("Connection", connection_rows))
            .child(section("Security", vec![setting("Environment", env_note, env_switch)]))
            .child(section(
                "Behaviour",
                vec![
                    setting("Access", access_note, access),
                    row_right("Project", boxed(&f.project, "conn-project", 180., None)),
                    row_right("Statement timeout", boxed(&f.timeout, "conn-timeout", 120., Some("s"))),
                ],
            ))
            .children(match &self.test {
                TestState::Ok(info) => Some(
                    notice(0x62C07314, None).mt(px(8.)).child(mono_text(
                        format!("Connected · {} · {} tables in public · {} ms", info.version, info.public_tables, info.latency_ms),
                        12.,
                        GREEN_SOFT,
                    )),
                ),
                TestState::Failed(message) => Some(
                    notice(0xEB57570F, Some(0xEB57574D))
                        .mt(px(8.))
                        .gap(px(4.))
                        .child(div().text_color(c(RED_SOFT)).child("Connection failed"))
                        .child(mono_text(message.clone(), 12., CELL)),
                ),
                _ => None,
            })
            .children(self.error.clone().map(|e| div().id("conn-error").test_support().mt(px(8.)).child(text(e, 12., RED_SOFT))))
            .into_any_element()
    }
}

impl Render for ConnectionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.saved.clone() {
            Some(name) => self.render_saved(&name, cx),
            None => self.render_form(cx),
        };
        let editing = matches!(self.mode, Mode::Edit(_));
        let footer = self.saved.is_none().then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(24.))
                .py(px(14.))
                .border_t_1()
                .border_color(c(DIVIDER))
                .child(
                    btn("test-conn", if matches!(self.test, TestState::Testing) { "Testing…" } else { "Test" })
                        .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                )
                .child(div().flex_1())
                .child(Button::new("conn-cancel").ghost().label("Cancel").h(px(30.)).px(px(10.)).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))))
                .child(
                    btn_primary("conn-save", if editing { "Save changes" } else { "Save" })
                        .disabled(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
        });
        let title = if editing { "Edit connection" } else { "New connection" };

        backdrop("conn-backdrop", 0xB3)
            .flex()
            .justify_center()
            .items_center()
            .p(px(24.))
            .child(
                dialog(600.)
                    .id("conn-dialog")
                    .max_h_full()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(12.))
                            .px(px(24.))
                            .pt(px(20.))
                            .pb(px(12.))
                            .child(
                                div()
                                    .size(px(36.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .bg(c(CHIP_HOVER))
                                    .child(icon(IconName::Database, 16., TEXT)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(title))
                                    .child(text(Engine::Postgres.label(), 12., SUBTLE)),
                            )
                            .child(div().ml_auto().child(
                                icon_btn("conn-close", IconName::X).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))),
                            )),
                    )
                    .child(div().id("conn-body").flex_1().min_h_0().overflow_y_scroll().child(body))
                    .children(footer),
            )
    }
}

/// A titled card of rows, with inset dividers between them.
fn section(title: &'static str, rows: Vec<AnyElement>) -> Div {
    let last = rows.len().saturating_sub(1);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .pt(px(8.))
        .child(div().pl(px(2.)).text_size(px(11.)).text_color(c(SUBTLE)).child(title.to_uppercase()))
        .child(
            div()
                .flex()
                .flex_col()
                .px(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(c(LINE))
                .bg(c(PANEL))
                .children(rows.into_iter().enumerate().map(move |(i, r)| {
                    div().when(i < last, |d| d.border_b_1().border_color(c(DIVIDER))).child(r)
                })),
        )
}

/// Label on the left, a field filling the rest.
fn row(label: &'static str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .h(px(38.))
        .child(div().w(px(LABEL_W)).flex_none().text_size(px(13.)).text_color(c(TEXT)).child(label))
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// Label on the left, a compact control on the right.
fn row_right(label: &'static str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(42.))
        .child(div().text_size(px(13.)).text_color(c(TEXT)).child(label))
        .child(control)
        .into_any_element()
}

/// A setting with its explanation under the label, control on the right.
fn setting(label: &'static str, note: &'static str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .py(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(13.)).text_color(c(TEXT)).child(label))
                .child(text(note, 12., SUBTLE)),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A borderless field that reads as part of its row.
fn inline(state: &Entity<InputState>) -> Input {
    Input::new(state).appearance(false).h(px(30.)).px(px(0.)).text_size(px(13.))
}

/// A small outlined field, with an optional unit after the value.
fn boxed(state: &Entity<InputState>, id: &'static str, width: f32, unit: Option<&'static str>) -> impl IntoElement {
    div().w(px(width)).child(
        Input::new(state)
            .id(id)
            .h(px(28.))
            .text_size(px(12.5))
            .when_some(unit, |i, u| i.suffix(text(u, 12., SUBTLE))),
    )
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
