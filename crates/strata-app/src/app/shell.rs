//! The shell around the screens: the header band (one channel per saved
//! connection, `⌃1–9`, the screen switch, the recent contexts and the
//! switchboard) and the status band at the
//! bottom (where you are, and the keys worth knowing).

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
const TRAFFIC_LIGHTS: f32 = 84.;

impl Workspace {
    /// The connection the navigator (and so the screens) is on, unless the
    /// welcome screen is up.
    fn active_connection(&self, cx: &App) -> Option<String> {
        if self.show_welcome {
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

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(52.))
            .pl(px(TRAFFIC_LIGHTS))
            .pr(px(6.))
            .rounded(px(16.))
            .bg(c(BAND))
            .child(
                div()
                    .id("wordmark")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.))
                    .pl(px(4.))
                    .pr(px(10.))
                    .font_family(mono())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(STRONG))
                    .cursor_pointer()
                    .child("STRATA")
                    .child(div().size(px(6.)).rounded_full().bg(c(ACCENT)))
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
                    .child(
                        div()
                            .id("new-connection")
                            .flex_none()
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .text_color(c(if self.show_welcome { ACCENT } else { MUTED }))
                            .cursor_pointer()
                            .hover(|s| s.bg(ca(0xFFFFFF99)).text_color(c(STRONG)))
                            .child(Icon::new(IconName::Plus).size(px(14.)))
                            .tooltip(tip("New connection"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_connection(window, cx))),
                    ),
            )
            .child(self.render_screens(cx))
            .child(
                div()
                    .id("recent-contexts")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(36.))
                    .px(px(12.))
                    .rounded(px(10.))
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
                    .gap(px(10.))
                    .h(px(40.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .rounded(px(12.))
                    .bg(c(INK))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(0x2A2A27)))
                    .child(div().font_family(mono()).text_size(px(11.)).text_color(c(0xFFFFFF)).child("SWITCHBOARD"))
                    .child(kbd("⌘O").bg(c(0x2A2A27)).border_b_0().text_color(c(KEY_EDGE)))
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
            .gap(px(10.))
            .h(px(44.))
            .pl(px(12.))
            .pr(px(if on { 6. } else { 10. }))
            .rounded(px(12.))
            .cursor_pointer()
            .when(on, |d| d.bg(c(PANEL)).border_1().border_color(c(BORDER)))
            .when(!on, |d| d.hover(|s| s.bg(ca(0xFFFFFF99))))
            .when(on || conn.color.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .bottom_0()
                        .h(px(2.))
                        .rounded(px(2.))
                        .bg(c(tint))
                        .when(!on, |b| b.opacity(0.5)),
                )
            })
            .child(led(env, 8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .max_w(px(180.))
                    .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(name.clone()))
                    .child(div().truncate().font_family(mono()).text_size(px(10.5)).text_color(c(SUBTLE)).child(sub)),
            )
            .when(conn.read_only(), |d| d.child(icon(IconName::Lock, 11., SUBTLE)))
            .when(i < 9, |d| d.child(kbd(format!("⌃{}", i + 1))))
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
            .tooltip(tip(format!("{} · {}", conn.name(), conn.environment.tag())))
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
                .h(px(32.))
                .px(px(12.))
                .rounded(px(16.))
                .text_size(px(11.))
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
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        // DATA from the console goes back to the data viewer.
                        this.navigate(route, cx);
                    }))
                })
        }))
    }

    pub(super) fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let band = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(18.))
            .h(px(34.))
            .px(px(14.))
            .rounded(px(12.))
            .bg(c(BAND))
            .font_family(mono())
            .text_size(px(10.5))
            .text_color(c(MUTED));
        let catalog = self.navigator.read(cx).catalog().clone();
        let context = self.navigator.read(cx).context().filter(|_| !self.show_welcome);
        let conn = context
            .as_ref()
            .and_then(|ctx| catalog::connections(&catalog).into_iter().find(|c| c.name() == ctx.connection));
        let (Some(ctx), Some(conn)) = (context, conn) else {
            return band
                .child(div().flex().items_center().gap(px(8.)).child(led(FAINT, 7.)).child("NO CHANNEL"))
                .child("PASSWORDS GO TO THE SYSTEM KEYCHAIN · STRATA NEVER READS .ENV FILES")
                .child(div().ml_auto().child("⌘O SWITCHBOARD · ⌘K PALETTE"));
        };
        let place = [Some(ctx.connection.clone()), ctx.database, ctx.schema].into_iter().flatten().collect::<Vec<_>>().join(" / ");
        band.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(led(env_color(conn.environment), 7.))
                .child(conn.environment.tag().to_uppercase()),
        )
        .child(div().truncate().child(place))
        .when(conn.read_only(), |d| {
            d.child(div().flex().items_center().gap(px(5.)).text_color(c(RED_SOFT)).child(icon(IconName::Lock, 10., RED_SOFT)).child("READ-ONLY"))
        })
        .child(div().ml_auto().flex_none().child(match self.route {
            Route::Graph => "CLICK A ROW TO RECENTER · ⌫ BACK",
            Route::Agents => "APPLY ⌘↵ · ⌘K PALETTE",
            _ => "⌃1–9 CHANNEL · ⌃TAB RECENT · ⌘O SWITCHBOARD",
        }))
    }
}
