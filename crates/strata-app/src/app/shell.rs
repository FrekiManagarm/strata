//! The shell around the screens: the header band (one channel per saved
//! connection, `⌃1–9`, the screen switch, the recent contexts and the
//! switchboard).

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Route, Workspace};
use crate::ui::*;
use strata_core::catalog::{self, ConnectionEntry};

/// Header and footer bands.
const BAND: u32 = 0xDCDCD7;
/// Room left of the wordmark for the window's traffic lights.
const TRAFFIC_LIGHTS: f32 = 80.;
/// Channels with a shortcut, `⌃1–9`.
pub const CHANNELS: usize = 9;

/// A free channel; `next` is the one the database being added will take.
fn socket(i: usize, next: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(32.))
        .h(px(30.))
        .rounded(px(8.))
        .border(px(1.5))
        .border_dashed()
        .border_color(c(if next { ACCENT } else { 0xA8A8A1 }))
        .when(next, |d| d.bg(c(0xFFF4EE)))
        .font_family(mono())
        .text_size(px(10.5))
        .text_color(c(if next { ACCENT2 } else { CAPTION }))
        .child(format!("⌃{}", i + 1))
}

impl Workspace {
    /// The connection the navigator (and so the screens) is on, unless the
    /// welcome screen is up or a connection is being added.
    fn active_connection(&self, cx: &App) -> Option<String> {
        if self.show_welcome || self.adding_connection(cx) {
            return None;
        }
        self.navigator.read(cx).context().map(|c| c.connection)
    }

    pub(super) fn render_band(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let catalog = self.navigator.read(cx).catalog().clone();
        let connections = catalog::connections(&catalog);
        let active = self.active_connection(cx);
        let channels: Vec<AnyElement> = connections
            .iter()
            .enumerate()
            .map(|(i, conn)| self.render_channel(i, conn, active.as_deref() == Some(conn.name()), cx))
            .collect();
        // While a database is being plugged in, the free channels show as
        // empty sockets and the next one is lit.
        let plugging = self.show_welcome || self.adding_connection(cx);
        let taken = connections.len();
        let sockets = (taken..CHANNELS).filter(|_| plugging).map(|i| socket(i, i == taken));

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(40.))
            .pl(px(TRAFFIC_LIGHTS))
            .pr(px(5.))
            .rounded(px(12.))
            .bg(c(BAND))
            .child(
                div()
                    .id("wordmark")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(6.))
                    .pr(px(10.))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(STRONG))
                    .cursor_pointer()
                    .child(logo(18.))
                    .child("Strata")
                    .tooltip(tip("Command palette  ⌘K"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
            )
            .child(
                div()
                    .id("channels")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(channels)
                    .children(sockets)
                    .when(!plugging, |d| d.child(
                        div()
                            .id("new-connection")
                            .flex_none()
                            .size(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .text_color(c(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.bg(ca(0xFFFFFF99)).text_color(c(STRONG)))
                            .child(Icon::new(IconName::Plus).size(px(14.)))
                            .tooltip(tip("New connection  ⌘N"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_connection(window, cx))),
                    )),
            )
            .child(self.render_screens(cx))
            .child(
                div()
                    .id("recent-contexts")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(0xFFFFFF99)))
                    .when(self.show_welcome, |d| d.opacity(0.4))
                    .child(lab("Recent").text_color(c(MUTED)))
                    .child(kbd("⌃"))
                    .child(kbd("Tab"))
                    .tooltip(tip("Recent contexts  ⌃Tab"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.show_welcome {
                            this.open_recent(false, window, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id("switchboard")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .rounded(px(8.))
                    .bg(c(INK))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(0x2A2A27)))
                    .child(div().font_family(mono()).text_size(px(10.5)).text_color(c(0xFFFFFF)).child("SWITCHBOARD"))
                    .child(dark_key("⌘O"))
                    .tooltip(tip("Every connection, by environment"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_switchboard(window, cx))),
            )
    }

    fn render_channel(&self, i: usize, conn: &ConnectionEntry, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = conn.name().to_string();
        let env = env_color(conn.environment);
        // The picked color, else the environment's, draws the line under it.
        let tint = conn.color.map(connection_color).unwrap_or(env);
        // Where the channel is: the navigator's context when it's the active
        // one, else the connection's first database.
        let sub = if on {
            self.navigator
                .read(cx)
                .context()
                .map(|c| [c.database, c.schema].into_iter().flatten().collect::<Vec<_>>().join(" · "))
                .unwrap_or_default()
        } else {
            conn.databases().first().map(|d| d.label.clone()).unwrap_or_else(|| conn.environment.tag().to_string())
        };
        let picked = name.clone();
        let edited = name.clone();
        div()
            .id(SharedString::from(format!("channel-{name}")))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .pl(px(10.))
            .pr(px(if on { 4. } else { 6. }))
            .rounded(px(8.))
            .cursor_pointer()
            .when(on, |d| d.bg(c(PANEL)).border_1().border_color(c(BORDER)))
            .when(!on, |d| d.hover(|s| s.bg(ca(0xFFFFFF99))))
            .when(on || conn.color.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(10.))
                        .right(px(10.))
                        .bottom_0()
                        .h(px(2.))
                        .rounded(px(2.))
                        .bg(c(tint))
                        .when(!on, |b| b.opacity(0.5)),
                )
            })
            .child(led(env, 7.))
            .child(div().min_w_0().max_w(px(180.)).truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(name.clone()))
            .when(!sub.is_empty(), |d| {
                d.child(div().min_w_0().max_w(px(180.)).truncate().font_family(mono()).text_size(px(10.5)).text_color(c(CAPTION)).child(sub.clone()))
            })
            .when(conn.read_only(), |d| d.child(icon(IconName::Lock, 11., SUBTLE)))
            .when(i < CHANNELS, |d| d.child(kbd(format!("⌃{}", i + 1))))
            .when(on, |d| {
                d.child(
                    row_icon_btn("edit-connection", IconName::Settings2, false)
                        .tooltip(tip("Connection settings"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.edit_connection(edited.clone(), window, cx);
                        })),
                )
            })
            .tooltip(tip(format!("{} · {} · {sub}", conn.name(), conn.environment.tag())))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_channel(&picked, window, cx)))
            .into_any_element()
    }

    /// DATA · AGENT · VECTORS. DATA covers the data viewer and the SQL
    /// console (switched by the DATA/SQL control in their headers).
    fn render_screens(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let screens = [(Route::Data, "Data"), (Route::Agents, "Agent"), (Route::Vectors, "Vectors")];
        let on_screen = |route: Route| match route {
            Route::Data => matches!(self.route, Route::Data | Route::Console | Route::Graph),
            r => self.route == r,
        };
        seg_group().children(screens.into_iter().map(|(route, label)| {
            let on = !self.show_welcome && on_screen(route);
            seg(SharedString::from(format!("screen-{label}")), label, on)
                .px(px(11.))
                .when(route == Route::Agents && self.pending_agents > 0, |d| {
                    d.child(
                        div()
                            .min_w(px(18.))
                            .h(px(18.))
                            .px(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.))
                            .bg(c(ACCENT))
                            .text_color(c(0xFFFFFF))
                            .text_size(px(10.))
                            .child(self.pending_agents.to_string()),
                    )
                })
                .when(self.show_welcome, |d| d.opacity(0.4).cursor_not_allowed().tooltip(tip("Connect a database first")))
                .when(!self.show_welcome, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| {
                        // DATA from the console goes back to the data viewer.
                        this.pick_screen(route, window, cx);
                    }))
                })
        }))
    }
}
