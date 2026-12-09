//! Welcome screen, shown instead of the app while no connection is saved.
//!
//! The quickest way in is a pasted `postgres://` URL: Strata guesses the
//! environment from the host, tests the connection and saves it. Cards
//! offer the other ways in: a server found on this machine, `DATABASE_URL`
//! from a `.env` file, or the full connection form.

use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend;
use crate::ui::*;
use crate::views::CommandTarget;
use strata_core::connection::{self, ConnectionConfig, Engine, Environment, ParsedUrl, ServerInfo};

pub enum WelcomeEvent {
    /// A connection was tested and saved; the workspace reloads the catalog.
    Connected,
    /// "Open <db>": leave the welcome screen on the connection named here.
    Open(String),
    /// "Open the form": the full connection dialog.
    OpenForm,
}

enum Phase {
    Idle,
    Connecting,
    Done { name: String, parsed: ParsedUrl, env: Environment, read_only: bool, info: ServerInfo },
}

/// Where a local server was probed for.
const LOCAL: &str = "localhost:5432";

pub struct WelcomeView {
    url: Entity<InputState>,
    error: Option<String>,
    phase: Phase,
    /// A PostgreSQL server answers on [`LOCAL`].
    local_found: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WelcomeEvent> for WelcomeView {}

impl WelcomeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("postgres://user:password@localhost:5432/app_dev"));
        let subscriptions = vec![cx.subscribe(&url, |this, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => this.connect(cx),
            InputEvent::Change => {
                this.error = None;
                cx.notify();
            }
            _ => {}
        })];
        let mut this = Self {
            url,
            error: None,
            phase: Phase::Idle,
            local_found: false,
            _subscriptions: subscriptions,
        };
        this.probe_local(cx);
        this
    }

    /// Whether a connection was just made and its summary is on screen.
    pub fn is_done(&self) -> bool {
        matches!(self.phase, Phase::Done { .. })
    }

    /// Put the cursor in the URL field.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Look for a server listening on this machine, off the UI thread.
    fn probe_local(&mut self, cx: &mut Context<Self>) {
        let task = crate::backend::blocking(cx, || {
            let addr: SocketAddr = ([127, 0, 0, 1], 5432).into();
            TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
        });
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or(false);
            this.update(cx, |this, cx| {
                this.local_found = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn typed(&self, cx: &App) -> String {
        self.url.read(cx).value().trim().to_string()
    }

    /// Test the typed URL, then save it as a connection.
    fn connect(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        let url = self.typed(cx);
        if url.is_empty() {
            self.error = Some("Paste a connection URL first.".into());
            return cx.notify();
        }
        let Some(parsed) = connection::parse_url(&url) else {
            self.error =
                Some("This is not a PostgreSQL URL. It should look like postgres://user:password@host:5432/database.".into());
            return cx.notify();
        };
        let env = connection::guess_environment(&parsed.host, &parsed.database).unwrap_or(Environment::Prod);
        let config = ConnectionConfig {
            engine: Engine::Postgres,
            name: parsed.database.clone(),
            host: parsed.host.clone(),
            port: parsed.port.clone(),
            database: parsed.database.clone(),
            user: parsed.user.clone(),
            password: parsed.password.clone(),
            environment: env,
            read_only: env.forces_read_only(),
            ..ConnectionConfig::default()
        };
        let (name, read_only) = (config.name.clone(), config.read_only);
        self.error = None;
        self.phase = Phase::Connecting;
        backend::spawn(
            cx,
            move |b| {
                let info = b.test_connection(&config)?;
                b.save_connection(&config, None)?;
                anyhow::Ok(info)
            },
            move |this, result, cx| {
                match result {
                    Ok(info) => {
                        this.phase = Phase::Done { name, parsed, env, read_only, info };
                        cx.emit(WelcomeEvent::Connected);
                    }
                    Err(e) => {
                        this.phase = Phase::Idle;
                        this.error = Some(format!("{e:#}").lines().next().unwrap_or_default().to_string());
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Fill the field with `url` and connect.
    fn connect_to(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = url.to_string();
        self.url.update(cx, |s, cx| s.set_value(url, window, cx));
        self.connect(cx);
    }

    /// Pick a `.env` file and put its `DATABASE_URL` in the field.
    fn import_env(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import DATABASE_URL".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path): Option<PathBuf> = paths.into_iter().next() else {
                return;
            };
            let read = cx.background_spawn(async move { std::fs::read_to_string(&path).map(|t| (path, t)) }).await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((path, text)) => match connection::database_url_from_env(&text) {
                        Some(url) => {
                            this.url.update(cx, |s, cx| {
                                s.set_value(url, window, cx);
                                s.focus(window, cx);
                            });
                            this.error = None;
                        }
                        None => this.error = Some(format!("No DATABASE_URL in {}.", path.display())),
                    },
                    Err(e) => this.error = Some(format!("Can't read the file: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        self.error = None;
        self.url.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_url(&self, cx: &mut Context<Self>) -> Div {
        let typed = self.typed(cx);
        let parsed = connection::parse_url(&typed);
        let connecting = matches!(self.phase, Phase::Connecting);
        let help = div()
            .text_size(px(12.))
            .text_color(c(DIM))
            .child("Press Enter to connect. Strata guesses the environment from the host, and treats an unknown one as production.");

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(text("Connection URL", 12., CELL).font_weight(FontWeight::MEDIUM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .pl(px(6.))
                    .pr(px(6.))
                    .border_1()
                    .border_color(if self.error.is_some() { ca(0xEB575799) } else { c(0x23252B) })
                    .rounded(px(10.))
                    .bg(c(PANEL))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.url)
                                .appearance(false)
                                .font_family(mono())
                                .text_size(px(13.))
                                .text_color(c(STRONG)),
                        ),
                    )
                    .child(
                        btn_primary("welcome-connect", if connecting { "Connecting…" } else { "Connect" })
                            .h(px(32.))
                            .px(px(14.))
                            .loading(connecting)
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    ),
            )
            .children(self.error.clone().map(|e| text(e, 12., 0xEB8A8A)))
            .when(self.error.is_none(), |d| match &parsed {
                Some(p) => d.child(parsed_chips(p)),
                None => d.child(help),
            })
    }

    fn render_cards(&self, cx: &mut Context<Self>) -> Div {
        let mut cards = vec![];
        if self.local_found {
            cards.push(
                card(IconName::Monitor, "Found on this machine", "A PostgreSQL server is listening locally.")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .font_family(mono())
                            .text_size(px(11.5))
                            .text_color(c(CELL))
                            .child(dot(GREEN))
                            .child(LOCAL),
                    )
                    .child(card_action(
                        btn("welcome-local", "Connect").on_click(cx.listener(|this, _, window, cx| {
                            this.connect_to("postgres://postgres@localhost:5432/postgres", window, cx)
                        })),
                    )),
            );
        }
        cards.push(
            card(
                IconName::FileText,
                "Import DATABASE_URL",
                "Read the connection string from a .env file in one of your projects.",
            )
            .child(card_action(
                btn("welcome-env", "Choose a .env file").on_click(cx.listener(|this, _, window, cx| this.import_env(window, cx))),
            )),
        );
        cards.push(
            card(
                IconName::TextAlignStart,
                "Enter details manually",
                "Host, port, user and password, plus SSH tunnel and read-only options.",
            )
            .child(card_action(
                btn("welcome-form", "Open the form").on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::OpenForm))),
            )),
        );

        // Two cards per row, like the design's auto-fit grid at this width.
        let mut rows = vec![];
        let mut cards = cards.into_iter().peekable();
        while let Some(first) = cards.next() {
            let second = cards.next();
            rows.push(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(first)
                    .child(second.unwrap_or_else(|| div().flex_1().min_w_0())),
            );
        }
        div().flex().flex_col().gap(px(12.)).children(rows)
    }

    fn render_done(&self, cx: &mut Context<Self>) -> Option<Div> {
        let Phase::Done { name, parsed, env, read_only, info } = &self.phase else {
            return None;
        };
        let open = name.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .p(px(22.))
                .border_1()
                .border_color(ca(0x62C07359))
                .rounded(px(12.))
                .bg(ca(0x62C0730D))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(ca(0x62C07329))
                                .child(icon(IconName::Check, 14., GREEN)),
                        )
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(STRONG))
                                .child(format!("Connected to {}", parsed.database)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(chip(format!("{}:{}", parsed.host, parsed.port)))
                        .child(chip(info.version.clone()))
                        .child(chip(format!("{} tables in public", info.public_tables)))
                        .child(env_chip(env_label(&parsed.host, &parsed.database), *env)),
                )
                .when(*read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(c(MUTED))
                            .child(icon(IconName::Lock, 13., MUTED))
                            .child("Opened read-only. You can allow writes later in the connection settings."),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            btn_primary("welcome-open", format!("Open {}", parsed.database))
                                .h(px(32.))
                                .px(px(14.))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(WelcomeEvent::Open(open.clone())))),
                        )
                        .child(
                            btn("welcome-again", "Add another")
                                .h(px(32.))
                                .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                        ),
                ),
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
        let done = self.render_done(cx);
        div()
            .id("welcome")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .px(px(32.))
            .pt(px(72.))
            .pb(px(40.))
            .child(
                div()
                    .w_full()
                    .max_w(px(680.))
                    .flex()
                    .flex_col()
                    .gap(px(28.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(logo(36.))
                            .child(
                                div()
                                    .mt(px(8.))
                                    .text_size(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child("Connect a database"),
                            )
                            .child(
                                div()
                                    .max_w(px(520.))
                                    .text_size(px(14.))
                                    .line_height(rems(1.55))
                                    .text_color(c(MUTED))
                                    .child("Strata works with PostgreSQL. Paste a connection URL to start, or pick one of the options below."),
                            ),
                    )
                    .map(|d| match done {
                        Some(done) => d.child(done),
                        None => d
                            .child(self.render_url(cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .text_size(px(12.))
                                    .text_color(c(DIM))
                                    .child(div().flex_1().h(px(1.)).bg(c(DIVIDER)))
                                    .child("or")
                                    .child(div().flex_1().h(px(1.)).bg(c(DIVIDER))),
                            )
                            .child(self.render_cards(cx)),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(c(DIVIDER))
                            .text_size(px(12.))
                            .text_color(c(SUBTLE))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon(IconName::Lock, 13., SUBTLE))
                                    .child("Passwords stay in your system keychain. Nothing leaves this machine."),
                            )
                            .child(div().ml_auto().flex().items_center().gap(px(5.)).child(kbd("⌘K")).child("Commands")),
                    ),
            )
    }
}

/// The environment tag text: `unknown: treated as prod` when nothing in the
/// names gave it away.
fn env_label(host: &str, database: &str) -> &'static str {
    match connection::guess_environment(host, database) {
        Some(env) => env.tag(),
        None => "unknown: treated as prod",
    }
}

/// host / port / db / user chips and the guessed environment, under the field.
fn parsed_chips(p: &ParsedUrl) -> Div {
    let env = connection::guess_environment(&p.host, &p.database).unwrap_or(Environment::Prod);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .children(
            [("host", &p.host), ("port", &p.port), ("db", &p.database), ("user", &p.user)]
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| {
                    chip_box()
                        .gap(px(5.))
                        .child(div().text_color(c(DIM)).child(k))
                        .child(v.clone())
                }),
        )
        .child(env_chip(env_label(&p.host, &p.database), env))
}

fn chip(label: impl Into<SharedString>) -> Div {
    chip_box().child(label.into())
}

fn chip_box() -> Div {
    div()
        .flex()
        .items_center()
        .h(px(22.))
        .px(px(7.))
        .border_1()
        .border_color(c(LINE))
        .rounded(px(5.))
        .font_family(mono())
        .text_size(px(11.5))
        .text_color(c(CELL))
}

fn env_chip(label: &'static str, env: Environment) -> Div {
    let color = env_color(env);
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(22.))
        .px(px(7.))
        .rounded(px(5.))
        .bg(ca(color << 8 | 0x24))
        .text_size(px(11.))
        .text_color(c(color))
        .child(dot(color))
        .child(label)
}

fn dot(color: u32) -> Div {
    div().size(px(6.)).flex_none().rounded_full().bg(c(color))
}

/// One "or" option: icon, title and one line of explanation.
fn card(ic: IconName, title: &'static str, body: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
        .border_1()
        .border_color(c(BORDER))
        .rounded(px(12.))
        .bg(c(PANEL))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(c(0x121318))
                        .child(icon(ic, 16., ACCENT2)),
                )
                .child(div().font_weight(FontWeight::MEDIUM).text_color(c(STRONG)).child(title)),
        )
        .child(div().line_height(rems(1.5)).text_color(c(MUTED)).child(body))
}

fn card_action(button: impl IntoElement) -> Div {
    div().mt_auto().pt(px(2.)).child(button)
}
