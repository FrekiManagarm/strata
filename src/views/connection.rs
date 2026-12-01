//! New connection dialog: engine, credentials (or a pasted URL), the
//! environment, read-only and SSH options, a connection test, then save.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::backend;
use crate::domain::connection::{self, ConnectionConfig, Engine, Environment, ServerInfo, SshTunnel};
use crate::ui::*;

pub enum ConnectionEvent {
    /// The connection was saved; the workspace refreshes the explorer.
    Saved,
    Dismiss,
}

/// Result of the last "Test connection".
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
    ssh_host: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_key: Entity<InputState>,
}

pub struct ConnectionDialog {
    fields: Fields,
    environment: Environment,
    read_only: bool,
    ssh: bool,
    test: TestState,
    /// Name of the saved connection, once saved.
    saved: Option<String>,
    save_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectionEvent> for ConnectionDialog {}

impl ConnectionDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![];
        let mut field = |value: &str, placeholder: &str, masked: bool, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
                    .masked(masked)
            });
            // Any edit invalidates the last test result.
            subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.test = TestState::Idle;
                }
                cx.notify();
            }));
            input
        };
        let fields = Fields {
            url: field("", "postgres://user:password@host:5432/db", false, cx),
            name: field("analytics", "e.g. analytics", false, cx),
            host: field("db.analytics.internal", "localhost", false, cx),
            port: field("5432", "5432", false, cx),
            database: field("analytics", "postgres", false, cx),
            user: field("readonly", "postgres", false, cx),
            password: field("", "••••••••", true, cx),
            ssh_host: field("", "bastion.example.com", false, cx),
            ssh_user: field("", "ubuntu", false, cx),
            ssh_key: field("", "~/.ssh/id_ed25519", false, cx),
        };
        fields.url.update(cx, |s, cx| s.focus(window, cx));
        Self {
            fields,
            environment: Environment::Staging,
            read_only: true,
            ssh: false,
            test: TestState::Idle,
            saved: None,
            save_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// The settings as currently typed.
    fn config(&self, cx: &App) -> ConnectionConfig {
        let f = &self.fields;
        let v = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        ConnectionConfig {
            engine: Engine::Postgres,
            name: v(&f.name),
            host: v(&f.host),
            port: v(&f.port),
            database: v(&f.database),
            user: v(&f.user),
            password: f.password.read(cx).value().to_string(),
            environment: self.environment,
            read_only: self.read_only || self.environment.forces_read_only(),
            ssh: self.ssh.then(|| SshTunnel {
                host: v(&f.ssh_host),
                user: v(&f.ssh_user),
                key_path: v(&f.ssh_key),
            }),
        }
    }

    /// Fill the fields from the pasted URL.
    fn fill_from_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = connection::parse_url(&self.fields.url.read(cx).value()) else {
            return;
        };
        let f = &self.fields;
        for (input, value) in [
            (&f.user, p.user),
            (&f.password, p.password),
            (&f.host, p.host),
            (&f.port, p.port),
            (&f.database, p.database.clone()),
            (&f.name, p.database),
        ] {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.test = TestState::Idle;
        cx.notify();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        self.test = TestState::Testing;
        let config = self.config(cx);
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
        let config = self.config(cx);
        let name = config.name.clone();
        backend::spawn(cx, move |b| b.save_connection(&config), move |this, result, cx| {
            match result {
                Ok(()) => {
                    this.saved = Some(name);
                    cx.emit(ConnectionEvent::Saved);
                }
                Err(e) => this.save_error = Some(format!("{e:#}")),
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
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(20.))
            .pt(px(24.))
            .pb(px(28.))
            .child(
                div()
                    .text_color(c(GREEN_SOFT))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Connection “{name}” saved")),
            )
            .child(text(format!("It now shows up in the explorer. {note}"), 13., MUTED))
            .child(
                div().flex().gap(px(6.)).child(
                    btn_primary("conn-done", "Done").on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))),
                ),
            )
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let f = &self.fields;
        let auth_failed = matches!(self.test, TestState::Failed(_));
        let field = |label: &'static str, input: &Entity<InputState>, invalid: bool| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(text(label, 12., MUTED))
                .child(
                    Input::new(input)
                        .h(px(32.))
                        .font_family(mono())
                        .text_size(px(12.))
                        .when(invalid, |i| i.border_color(ca(0xEB575799))),
                )
        };
        let forced_ro = self.environment.forces_read_only();

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(20.))
            .pt(px(10.))
            .pb(px(4.))
            // Engine (only PostgreSQL is available for now)
            .child(div().flex().flex_wrap().gap(px(6.)).children(Engine::ALL.into_iter().map(|engine| {
                let on = engine == Engine::Postgres;
                div()
                    .h(px(30.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if on { ca(0x8B93E880) } else { c(CONTROL) })
                    .bg(if on { c(TREE_SEL) } else { ca(0) })
                    .text_color(c(if on { STRONG } else { MUTED }))
                    .opacity(if engine.available() { 1. } else { 0.5 })
                    .child(engine.label())
                    .when(!engine.available(), |d| d.child(text("soon", 11., SUBTLE)))
            })))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(text("Paste a connection URL (optional)", 12., MUTED))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(div().flex_1().child(Input::new(&f.url).h(px(32.)).font_family(mono()).text_size(px(12.))))
                            .child(
                                btn("fill-in", "Fill in")
                                    .h(px(32.))
                                    .on_click(cx.listener(|this, _, window, cx| this.fill_from_url(window, cx))),
                            ),
                    ),
            )
            .child(field("Name", &f.name, false))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(field("Host", &f.host, false)))
                    .child(field("Port", &f.port, false)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(field("Database", &f.database, false))
                    .child(field("User", &f.user, false))
                    .child(field("Password", &f.password, auth_failed)),
            )
            // Environment cards
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(text("Environment", 12., MUTED))
                    .child(div().flex().gap(px(8.)).children(Environment::ALL.into_iter().map(|env| {
                        let on = self.environment == env;
                        let color = env_color(env);
                        div()
                            .id(env.tag())
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(c(if on { color } else { LINE }))
                            .bg(if on { c(0x14151B) } else { ca(0) })
                            .cursor_pointer()
                            .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                            .child(div().text_color(c(color)).font_weight(FontWeight::MEDIUM).child(env.label()))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(rems(1.45))
                                    .text_color(c(SUBTLE))
                                    .child(env.description()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.environment = env;
                                cx.notify();
                            }))
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(toggle_row(
                        Switch::new("read-only")
                            .checked(self.read_only || forced_ro)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.read_only = *on;
                                cx.notify();
                            })),
                        "Read-only",
                        if forced_ro {
                            "Enforced for a prod database. Changes will go through a dedicated confirmation."
                        } else {
                            "No changes possible from Strata."
                        },
                        forced_ro,
                    ))
                    .child(toggle_row(
                        Switch::new("ssh").checked(self.ssh).on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.ssh = *on;
                            cx.notify();
                        })),
                        "SSH tunnel",
                        "Reach the database through a bastion host.",
                        false,
                    )),
            )
            .when(self.ssh, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c(BORDER))
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .child(div().flex_1().child(field("Bastion", &f.ssh_host, false)))
                                .child(field("SSH user", &f.ssh_user, false)),
                        )
                        .child(field("Private key", &f.ssh_key, false)),
                )
            })
            .children(match &self.test {
                TestState::Ok(info) => Some(
                    notice(0x62C07314, None).child(mono_text(
                        format!(
                            "Connected · {} · {} tables in public · {} ms",
                            info.version, info.public_tables, info.latency_ms
                        ),
                        12.,
                        GREEN_SOFT,
                    )),
                ),
                TestState::Failed(message) => Some(
                    notice(0xEB57570F, Some(0xEB57574D))
                        .gap(px(4.))
                        .child(div().text_color(c(RED_SOFT)).child("Connection failed"))
                        .child(mono_text(message.clone(), 12., CELL)),
                ),
                _ => None,
            })
            .children(self.save_error.clone().map(|e| text(e, 12., RED_SOFT)))
            .into_any_element()
    }
}

impl Render for ConnectionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.saved.clone() {
            Some(name) => self.render_saved(&name, cx),
            None => self.render_form(cx),
        };
        let footer = self.saved.is_none().then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(20.))
                .py(px(14.))
                .mt(px(12.))
                .border_t_1()
                .border_color(c(DIVIDER))
                .child(
                    btn(
                        "test-conn",
                        if matches!(self.test, TestState::Testing) { "Testing…" } else { "Test connection" },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                )
                .child(div().flex_1().child(text("Password stored in your system keychain.", 12., SUBTLE)))
                .child(btn("conn-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))))
                .child(btn_primary("conn-save", "Save").on_click(cx.listener(|this, _, _, cx| this.save(cx))))
        });

        backdrop("conn-backdrop", 0xB3)
            .flex()
            .justify_center()
            .items_center()
            .p(px(24.))
            .child(
                dialog(620.)
                    .id("conn-dialog")
                    .max_h_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(20.))
                            .pt(px(18.))
                            .pb(px(6.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child("New connection"),
                            )
                            .child(div().ml_auto().child(
                                icon_btn("conn-close", IconName::X)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Dismiss))),
                            )),
                    )
                    .child(body)
                    .children(footer),
            )
    }
}

/// A switch with its label and description; dimmed when locked.
fn toggle_row(switch: Switch, label: &'static str, desc: &'static str, locked: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .opacity(if locked { 0.6 } else { 1. })
        .child(switch)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_color(c(TEXT)).child(label))
                .child(text(desc, 11.5, SUBTLE)),
        )
}
