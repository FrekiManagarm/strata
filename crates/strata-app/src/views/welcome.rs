//! Welcome screen, shown instead of the app while no connection is saved.
//!
//! The quickest way in is a pasted `postgres://` URL: Strata shows what it
//! reads in it, guesses the environment from the host, tests the connection
//! and saves it as the next channel. Servers found on this machine plug in
//! with one click, and the connection screen has every field. The screen
//! stays up after the first one, to plug in more, until the workspace is
//! opened.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::CHANNELS;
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
    /// Names of the saved connections, in channel order.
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

    /// Plug in a server found here. Its URL goes in the field, so a password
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
            [only] if n == 1 => format!("{} is on ⌃1.", only.name),
            _ if n <= CHANNELS => format!("{n} channels open, on ⌃1–⌃{n}."),
            _ => format!("{n} channels open."),
        };
        Some(
            div()
                .id("welcome-plugged")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(14.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(14.))
                .border_1()
                .border_color(c(0xBFE3CB))
                .bg(c(0xEAF6EE))
                .child(led(GREEN, 8.))
                .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(0x14532D)).child(summary))
                .child(text("Plug in more, or start working.", 13., 0x2F5E3E).flex_none())
                .child(
                    ink_btn("welcome-open", "Open the workspace")
                        .h(px(38.))
                        .ml_auto()
                        .child(dark_key("↵"))
                        .on_click(cx.listener(|this, _, _, cx| this.open(cx))),
                )
                .test_support(),
        )
    }

    fn render_url(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.typed(cx);
        let error = self.error.clone().or_else(|| plug::wrong_scheme(&typed));
        let below = match (&error, connection::parse_url(&typed)) {
            (Some(e), _) => div().id("welcome-error").child(text(e.clone(), 12.5, RED_SOFT)).test_support().into_any_element(),
            (None, Some(p)) => read_from_url(&p).into_any_element(),
            (None, None) => div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.5))
                .text_color(c(CAPTION))
                .child("The environment is guessed from the host.")
                .child(
                    div()
                        .id("welcome-form")
                        .text_color(c(STRONG))
                        .underline()
                        .cursor_pointer()
                        .child("Fill in the fields instead")
                        .test_support()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::OpenForm))),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .child(lab("Connection URL"))
            .child(
                div().flex().gap(px(8.)).child(url_field(&self.url, "welcome-url", 56., error.is_some())).child(
                    btn_primary("welcome-connect", if self.connecting { "Plugging in…" } else { "Plug in  ↵" })
                        .h(px(56.))
                        .px(px(22.))
                        .rounded(px(14.))
                        .text_size(px(12.))
                        .loading(self.connecting)
                        .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                ),
            )
            .child(div().min_h(px(40.)).flex().items_center().child(below))
    }

    fn render_found(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = match &self.found {
            None => vec![text("Looking…", 12.5, CAPTION).into_any_element()],
            Some(found) if found.is_empty() => {
                vec![text("No PostgreSQL server is running here.", 12.5, CAPTION).into_any_element()]
            }
            Some(found) => found.iter().map(|server| self.render_server(server, cx)).collect(),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(12.))
                    .child(lab("Found on this machine"))
                    .child(
                        text("Running Docker containers and open local ports only. Strata never reads .env files.", 12., CAPTION)
                            .min_w_0()
                            .truncate(),
                    ),
            )
            .children(rows)
    }

    fn render_server(&self, server: &LocalServer, cx: &mut Context<Self>) -> AnyElement {
        let port = server.port;
        let on = self.plugged.iter().any(|p| p.local_port.as_deref() == Some(port.to_string().as_str()));
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(58.))
            .pl(px(16.))
            .pr(px(12.))
            .py(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(c(LINE))
            .child(led(GREEN, 8.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(mono_text(plug::server_name(server), 13., STRONG).font_weight(FontWeight::SEMIBOLD).truncate())
                    .child(mono_text(format!("{} · localhost:{port}", plug::server_kind(server)), 11., CAPTION)),
            )
            .child(div().ml_auto().flex_none().child(if on {
                lab("On a channel").text_color(c(GREEN_SOFT)).into_any_element()
            } else {
                ink_btn(SharedString::from(format!("welcome-plug-{port}")), "Plug in")
                    .when(self.connecting, |d| d.opacity(0.5))
                    .on_click(cx.listener(move |this, _, window, cx| this.plug_found(port, window, cx)))
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_side(&self) -> impl IntoElement {
        let shortcuts = [
            ("⌃1–9", "Jump to a channel"),
            ("⌘O", "Switchboard: every database"),
            ("⌘K", "Command palette"),
            ("⌘N", "Plug in another database"),
        ];
        module().w(px(340.)).flex_none().h_full().child(
            div()
                .id("welcome-side")
                .size_full()
                .overflow_y_scroll()
                .p(px(22.))
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(div().flex().flex_none().flex_col().child(lab("Once you're in").pb(px(8.))).children(shortcuts.into_iter().map(
                    |(keys, what)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(c(DIVIDER))
                            .child(kbd(keys).min_w(px(52.)))
                            .child(text(what, 13., STRONG))
                    },
                )))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(6.))
                        .px(px(16.))
                        .py(px(14.))
                        .rounded(px(12.))
                        .bg(c(WELL))
                        .child(lab("Safe by default"))
                        .child(
                            text(
                                "A host that looks like production, or that Strata can't place, opens read-only. Every write waits in a draft you read before it runs.",
                                12.5,
                                STRONG,
                            )
                            .line_height(rems(1.5)),
                        ),
                )
                .child(lab(concat!("Strata ", env!("CARGO_PKG_VERSION"))).mt_auto()),
        )
    }
}

impl CommandTarget for WelcomeView {
    fn handle_command(&mut self, _: Command, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}

impl Render for WelcomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let next = self.taken();
        let head = div()
            .flex()
            .flex_none()
            .flex_col()
            .when(next < CHANNELS, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pb(px(12.))
                        .child(div().size(px(8.)).rounded_full().border(px(1.5)).border_color(c(FAINT)))
                        .child(lab(format!("Next channel ⌃{}", next + 1))),
                )
            })
            .child(text("Plug in a database.", 40., STRONG).font_weight(FontWeight::SEMIBOLD).line_height(px(48.)))
            .child(
                text(
                    "Paste a PostgreSQL connection URL and press Enter. Each database you plug in becomes a channel at the top, one key away.",
                    15.,
                    MUTED,
                )
                .mt(px(10.))
                .max_w(px(600.))
                .line_height(rems(1.7)),
            );
        div()
            .size_full()
            .flex()
            .gap(px(6.))
            .child(
                module().flex_1().min_w_0().h_full().child(
                    div()
                        .id("welcome")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(26.))
                        .px(px(48.))
                        .pt(px(40.))
                        .pb(px(32.))
                        .child(head)
                        .children(self.render_plugged(cx))
                        .child(self.render_url(cx))
                        .child(self.render_found(cx)),
                ),
            )
            .child(self.render_side())
    }
}

/// What Strata reads in the URL, under the field.
fn read_from_url(p: &ParsedUrl) -> Div {
    let guess = connection::guess_environment(&p.host, &p.database);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(plug::pill().bg(c(INK)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(0xFFFFFF)).child(Engine::Postgres.label()))
        .children([("host", &p.host), ("port", &p.port), ("db", &p.database), ("user", &p.user)].map(|(k, v)| plug::fact(k, v.clone())))
        .child(plug::env_pill(guess))
        .when(guess.unwrap_or(Environment::Prod).forces_read_only(), |d| d.child(plug::read_only_pill()))
}

#[cfg(test)]
#[path = "welcome_tests.rs"]
mod tests;
