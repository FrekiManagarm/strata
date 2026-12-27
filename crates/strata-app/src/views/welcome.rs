//! Welcome screen, shown instead of the app while no connection is saved.
//!
//! The quickest way in is a pasted `postgres://` URL: Strata shows what it
//! reads in it, guesses the environment from the host, tests the connection
//! and saves it. Servers found on this machine connect with one click, and
//! the connection screen has every field. The screen stays up after the
//! first one, to add more, until the workspace is opened.

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend;
use crate::ui::*;
use crate::views::CommandTarget;
use crate::views::plug::{self, URL_EXAMPLE, discover_local, url_field};
use strata_core::connection::{self, ConnectionConfig, Engine, Environment, LocalServer, ParsedUrl, is_local_host};

pub enum WelcomeEvent {
    /// A connection was tested and saved; the workspace reloads the catalog.
    Connected,
    /// "Open the workspace": leave the welcome screen on the connection
    /// named here.
    Open(String),
    /// "Fill in the fields instead": the connection screen.
    OpenForm,
}

/// A connection made from this screen.
struct Plugged {
    name: String,
    /// Its port, when the server is on this machine.
    local_port: Option<String>,
}

pub struct WelcomeView {
    url: Entity<InputState>,
    error: Option<String>,
    connecting: bool,
    /// Servers found on this machine; `None` while still looking.
    found: Option<Vec<LocalServer>>,
    plugged: Vec<Plugged>,
    /// Names of the saved connections, in the sidebar's order.
    channels: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WelcomeEvent> for WelcomeView {}

impl WelcomeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(URL_EXAMPLE));
        let subscriptions = vec![cx.subscribe_in(&url, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.enter(window, cx),
            InputEvent::Change => {
                this.error = None;
                cx.notify();
            }
            _ => {}
        })];
        let mut this = Self {
            url,
            error: None,
            connecting: false,
            found: None,
            plugged: vec![],
            channels: vec![],
            _subscriptions: subscriptions,
        };
        this.discover(cx);
        this
    }

    /// Whether a connection was just made here and the user hasn't opened
    /// the workspace yet.
    pub fn is_done(&self) -> bool {
        !self.plugged.is_empty()
    }

    /// Tell it which connections have a channel, in order. None at all: the
    /// ones plugged in from here are gone.
    pub fn set_channels(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        if names.is_empty() {
            self.plugged.clear();
        }
        self.channels = names;
        cx.notify();
    }

    /// Channels taken, counting what was plugged in since the last reload.
    fn taken(&self) -> usize {
        self.channels.len() + self.plugged.iter().filter(|p| !self.channels.contains(&p.name)).count()
    }

    /// Put the cursor in the URL field.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Look for servers on this machine, off the UI thread.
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

    fn typed(&self, cx: &App) -> String {
        self.url.read(cx).value().trim().to_string()
    }

    /// Enter in the field: plug the URL in, or with nothing typed open the
    /// workspace once there is something in it.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typed(cx).is_empty() && self.is_done() {
            self.open(cx);
        } else {
            self.connect(window, cx);
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if let Some(last) = self.plugged.last() {
            cx.emit(WelcomeEvent::Open(last.name.clone()));
        }
    }

    /// The name a new connection gets: its database, or its container for
    /// the `postgres` database every server has.
    fn name_for(&self, parsed: &ParsedUrl) -> String {
        let container = self
            .found
            .iter()
            .flatten()
            .find(|s| s.from_docker && is_local_host(&parsed.host) && s.port.to_string() == parsed.port);
        match container {
            Some(server) if parsed.database == "postgres" => server.label.clone(),
            _ => parsed.database.clone(),
        }
    }

    /// Test the typed URL, then save it as a connection.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting {
            return;
        }
        let url = self.typed(cx);
        if url.is_empty() {
            self.error = Some("Paste a connection URL first.".into());
            return cx.notify();
        }
        let Some(parsed) = connection::parse_url(&url) else {
            self.error = plug::url_problem(&url);
            return cx.notify();
        };
        let env = connection::guess_environment(&parsed.host, &parsed.database).unwrap_or(Environment::Prod);
        let config = ConnectionConfig {
            engine: Engine::Postgres,
            name: self.name_for(&parsed),
            host: parsed.host.clone(),
            port: parsed.port.clone(),
            database: parsed.database.clone(),
            user: parsed.user.clone(),
            password: parsed.password.clone(),
            environment: env,
            read_only: env.forces_read_only(),
            ssl_mode: parsed.ssl_mode,
            ..ConnectionConfig::default()
        };
        let plugged = Plugged { name: config.name.clone(), local_port: is_local_host(&parsed.host).then(|| parsed.port.clone()) };
        self.error = None;
        self.connecting = true;
        backend::spawn_in(
            window,
            cx,
            move |b| {
                b.test_connection(&config)?;
                b.save_connection(&config, None)
            },
            move |this, result, window, cx| {
                this.connecting = false;
                match result {
                    Ok(()) => {
                        this.plugged.push(plugged);
                        // Ready for another one, unless something else was
                        // typed meanwhile.
                        if this.typed(cx) == url {
                            this.url.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        cx.emit(WelcomeEvent::Connected);
                    }
                    Err(e) => this.error = Some(format!("{e:#}").lines().next().unwrap_or_default().to_string()),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Connect to a server found here. Its URL goes in the field, so a password
    /// can be added when it asks for one.
    fn plug_found(&mut self, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting {
            return;
        }
        let url = format!("postgres://postgres@localhost:{port}/postgres");
        self.url.update(cx, |s, cx| {
            s.set_value(url, window, cx);
            s.focus(window, cx);
        });
        self.connect(window, cx);
    }

    // ------------------------------------------------------------ rendering

    fn render_plugged(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let n = self.taken();
        let summary = match self.plugged.as_slice() {
            [] => return None,
            [only] if n == 1 => format!("Connected to {}", only.name),
            _ => format!("{n} connections saved"),
        };
        Some(
            notice(GREEN_WASH, Some(GREEN_EDGE))
                .id("welcome-plugged")
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(icon(IconName::CircleCheck, 16., GREEN_SOFT))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text(summary, 13., STRONG).truncate().font_weight(FontWeight::MEDIUM))
                        .child(text("Add another one, or start working.", 12.5, MUTED)),
                )
                .child(btn_primary("welcome-open", "Open Strata").on_click(cx.listener(|this, _, _, cx| this.open(cx))))
                .test_support(),
        )
    }

    fn render_url(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.typed(cx);
        let error = self.error.clone().or_else(|| plug::wrong_scheme(&typed));
        let below = match (&error, connection::parse_url(&typed)) {
            (Some(e), _) => div().id("welcome-error").child(text(e.clone(), 12.5, RED_SOFT).line_height(rems(1.45))).test_support().into_any_element(),
            (None, Some(p)) => read_from_url(&p).into_any_element(),
            (None, None) => div()
                .id("welcome-form")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.5))
                .text_color(c(MUTED))
                .cursor_pointer()
                .hover(|s| s.text_color(c(STRONG)))
                .child("Enter host, user and password separately")
                .child(icon(IconName::ChevronRight, 12., DIM))
                .test_support()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::OpenForm)))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.))
            .child(lab("Connection URL"))
            .child(
                div().flex().gap(px(8.)).child(url_field(&self.url, "welcome-url", 36., error.is_some())).child(
                    btn_primary("welcome-connect", if self.connecting { "Connecting…" } else { "Connect" })
                        .h(px(36.))
                        .px(px(18.))
                        .text_size(px(13.))
                        .loading(self.connecting)
                        .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                ),
            )
            .child(div().min_h(px(30.)).flex().items_center().child(below))
    }

    fn render_found(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let note = |s: &'static str| div().px(px(14.)).py(px(12.)).child(text(s, 12.5, SUBTLE)).into_any_element();
        let rows: Vec<AnyElement> = match &self.found {
            None => vec![note("Looking for PostgreSQL servers…")],
            Some(found) if found.is_empty() => vec![note("No PostgreSQL server is running on this machine.")],
            Some(found) => found.iter().enumerate().map(|(i, server)| self.render_server(i, server, cx)).collect(),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.))
            .child(lab("On this machine"))
            .child(card().children(rows))
            .child(text("From running Docker containers and open local ports. Strata never reads .env files.", 12., DIM))
    }

    fn render_server(&self, i: usize, server: &LocalServer, cx: &mut Context<Self>) -> AnyElement {
        let port = server.port;
        let on = self.plugged.iter().any(|p| p.local_port.as_deref() == Some(port.to_string().as_str()));
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(48.))
            .px(px(14.))
            .when(i > 0, |d| d.border_t_1().border_color(c(DIVIDER)))
            .child(icon(if server.from_docker { IconName::Container } else { IconName::Server }, 15., SUBTLE))
            .child(text(plug::server_name(server), 13., STRONG).min_w_0().truncate().font_weight(FontWeight::MEDIUM))
            .child(text(format!("localhost:{port}"), 12.5, SUBTLE).flex_none())
            .child(div().flex_1())
            .child(if on {
                tag("Connected", GREEN_SOFT).into_any_element()
            } else {
                btn(SharedString::from(format!("welcome-plug-{port}")), "Connect")
                    .disabled(self.connecting)
                    .on_click(cx.listener(move |this, _, window, cx| this.plug_found(port, window, cx)))
                    .into_any_element()
            })
            .into_any_element()
    }
}

impl CommandTarget for WelcomeView {
    fn handle_command(&mut self, _: Command, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}

impl Render for WelcomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("welcome")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(px(32.))
            .pb(px(32.))
            .child(div().flex_1().min_h(px(16.)))
            .child(
                pane()
                    .w_full()
                    .max_w(px(624.))
                    .flex_none()
                    .p(px(32.))
                    .gap(px(24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(logo(40.).ml(px(-5.)))
                            .child(heading("Connect to a database", 24.).mt(px(14.)))
                            .child(text("Paste a PostgreSQL connection URL. Your password goes to the system keychain.", 14., MUTED).mt(px(6.)).line_height(rems(1.5))),
                    )
                    .children(self.render_plugged(cx))
                    .child(self.render_url(cx))
                    .child(self.render_found(cx))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .pt(px(18.))
                            .border_t_1()
                            .border_color(c(DIVIDER))
                            .child(icon(IconName::Lock, 14., SUBTLE).mt(px(2.)))
                            .child(
                                text(
                                    "Databases that look like production open read-only. On the others, every change stays a draft until you review and apply it.",
                                    12.5,
                                    MUTED,
                                )
                                .flex_1()
                                .min_w_0()
                                .line_height(rems(1.5)),
                            ),
                    ),
            )
            .child(div().flex_1().min_h(px(16.)))
            .child(text(concat!("Strata ", env!("CARGO_PKG_VERSION")), 12., DIM).flex_none())
    }
}

/// What Strata reads in the URL, under the field.
fn read_from_url(p: &ParsedUrl) -> Div {
    let guess = connection::guess_environment(&p.host, &p.database);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.))
        .gap_y(px(4.))
        .children([("Host", &p.host), ("Port", &p.port), ("Database", &p.database), ("User", &p.user)].map(|(k, v)| plug::fact(k, v.clone())))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(plug::env_tag(guess))
                .when(guess.unwrap_or(Environment::Prod).forces_read_only(), |d| d.child(plug::read_only_tag())),
        )
}

#[cfg(test)]
#[path = "welcome_tests.rs"]
mod tests;
