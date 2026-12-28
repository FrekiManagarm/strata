//! The shell around the screens: the sidebar (the mark, then the saved
//! connections, `⌃1–9`, above the [`Navigator`](super::navigator::Navigator)'s tables)
//! and the toolbar (the screen switch, search and the recent places).

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Overlay, Route, Workspace};
use crate::ui::*;
use strata_core::catalog::{self, ConnectionEntry};

const SIDEBAR_W: f32 = 244.;
/// Room for the window's traffic lights, at the left of the top bar.
const TRAFFIC_LIGHTS: f32 = 90.;
/// Tallest the list of connections gets before it scrolls: the tables below
/// keep most of the sidebar.
const CONNECTIONS_MAX_H: f32 = 172.;
/// Connections with a shortcut, `⌃1–9`.
pub const CHANNELS: usize = 9;

/// Height of a line of the sidebar.
const SIDEBAR_ROW_H: f32 = 30.;

/// A line of the sidebar.
pub(super) fn sidebar_row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .w_full()
        .h(px(SIDEBAR_ROW_H))
        .px(px(10.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(c(if on { STRONG } else { TEXT }))
        .when(on, |d| d.bg(c(NAV_ACTIVE)).shadow_xs().font_weight(FontWeight::MEDIUM))
        .when(!on, |d| d.hover(|s| s.bg(c(NAV_HOVER))))
}

impl Workspace {
    /// The connection to highlight: the one being edited, else the one the
    /// navigator (and so the screens) is on.
    fn active_connection(&self, cx: &App) -> Option<String> {
        if self.show_welcome {
            return None;
        }
        if let Some(Overlay::Connection(form)) = &self.overlay {
            return form.read(cx).edited().map(str::to_string);
        }
        self.navigator.read(cx).connection()
    }

    pub(super) fn sidebar_shown(&self) -> bool {
        self.navigator_open && !self.show_welcome
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let catalog = self.navigator.read(cx).catalog().clone();
        let active = self.active_connection(cx);
        let rows: Vec<AnyElement> = catalog::connections(&catalog)
            .iter()
            .enumerate()
            .map(|(i, conn)| self.render_connection(i, conn, active.as_deref() == Some(conn.name()), cx))
            .collect();
        let adding = self.adding_connection(cx);
        let lines = rows.len() + usize::from(adding);
        div()
            .id("sidebar")
            .w(px(SIDEBAR_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .h(px(BAR_H))
                    .pl(px(TRAFFIC_LIGHTS))
                    .pr(px(8.))
                    .child(logo(20.))
                    .child(heading("Strata", 13.5))
                    .child(div().flex_1())
                    .child(self.render_sidebar_toggle(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(26.))
                    .pl(px(16.))
                    .pr(px(10.))
                    .child(lab("Connections"))
                    .child(div().flex_1())
                    .child(
                        row_icon_btn("switchboard", IconName::LayoutGrid, false)
                            .tooltip(tip("All connections  ⌘O"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_switchboard(window, cx))),
                    )
                    .child(
                        row_icon_btn("new-connection", IconName::Plus, false)
                            .tooltip(tip("New connection  ⌘N"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if !this.adding_connection(cx) {
                                    this.open_connection(window, cx);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .id("connections")
                    .flex_none()
                    .h(px((lines as f32 * SIDEBAR_ROW_H + 14.).min(CONNECTIONS_MAX_H)))
                    .overflow_y_scrollbar()
                    .px(px(8.))
                    .pb(px(10.))
                    .children(rows)
                    .when(adding, |d| {
                        d.child(
                            sidebar_row("adding-connection", true)
                                .cursor_default()
                                .child(div().size(px(8.)).flex_none().rounded_full().border_1().border_color(c(DIM)))
                                .child("New connection"),
                        )
                    }),
            )
            .child(self.navigator.clone())
    }

    fn render_sidebar_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        icon_btn("toggle-navigator", IconName::PanelLeft)
            .tooltip(tip(if self.navigator_open { "Hide the sidebar  ⌘B" } else { "Show the sidebar  ⌘B" }))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_navigator(cx)))
    }

    fn render_connection(&self, i: usize, conn: &ConnectionEntry, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = conn.name().to_string();
        let (picked, edited) = (name.clone(), name.clone());
        let database = conn.databases().first().map(|d| d.label.clone());
        let about = [Some(name.clone()), Some(conn.environment.label().to_string()), database].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let group = SharedString::from(format!("connection-{name}"));
        sidebar_row(SharedString::from(format!("channel-{name}")), on)
            .group(group.clone())
            // The color picked for the connection marks its edge.
            .children(conn.color.map(|color| {
                div().absolute().left(px(-4.)).top(px(7.)).w(px(3.)).h(px(14.)).rounded(px(1.5)).bg(c(connection_color(color)))
            }))
            .child(led(env_color(conn.environment), 8.))
            .child(div().min_w_0().truncate().child(name.clone()))
            .when(conn.read_only(), |d| d.child(icon(IconName::Lock, 12., DIM)))
            .child(div().flex_1())
            .child(
                row_icon_btn(SharedString::from(format!("edit-{name}")), IconName::Settings2, false)
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .tooltip(tip("Connection settings"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.edit_connection(edited.clone(), window, cx);
                    })),
            )
            .when(i < CHANNELS, |d| d.child(kbd(format!("⌃{}", i + 1)).font_weight(FontWeight::NORMAL)))
            .tooltip(tip(about))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_channel(&picked, window, cx)))
            .into_any_element()
    }

    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bare = !self.sidebar_shown();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(BAR_H))
            .pl(px(if bare { TRAFFIC_LIGHTS } else { 0. }))
            .pr(px(10.))
            .when(!self.show_welcome, |d| {
                d.when(bare, |d| d.child(logo(20.)).child(self.render_sidebar_toggle(cx)))
                    .child(self.render_screens(cx))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("find")
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .w(px(260.))
                            .h(px(28.))
                            .px(px(9.))
                            .rounded(px(8.))
                            .bg(c(CHIP_HOVER))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(LINE)))
                            .child(icon(IconName::Search, 13., SUBTLE))
                            .child(text("Search tables and commands", 12.5, SUBTLE).flex_1().min_w_0().truncate())
                            .child(kbd("⌘K"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
                    )
                    .child(
                        icon_btn("recent-contexts", IconName::Clock)
                            .tooltip(tip("Recent places  ⌃Tab"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_recent(false, window, cx))),
                    )
            })
    }

    /// The screens. The relations graph is part of the data one.
    fn render_screens(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let screens = [
            (Route::Data, IconName::Table2, "Data"),
            (Route::Console, IconName::SquareTerminal, "SQL"),
            (Route::Agents, IconName::Bot, "Agents"),
            (Route::Vectors, IconName::ChartScatter, "Vectors"),
        ];
        // The connection screen covers whichever one was open.
        let covered = matches!(self.overlay, Some(Overlay::Connection(_)));
        let on_screen = |route: Route| self.route == route || (route == Route::Data && self.route == Route::Graph);
        let vectors = crate::backend::get(cx).explores_vectors();
        let screens = screens.into_iter().filter(move |(route, ..)| vectors || *route != Route::Vectors);
        seg_group().children(screens.map(|(route, name, label)| {
            let on = !covered && on_screen(route);
            seg_box(SharedString::from(format!("screen-{label}")), on)
                .test_support()
                .child(Icon::new(name).size(px(14.)))
                .child(label)
                .when(route == Route::Agents && self.pending_agents > 0, |d| {
                    d.child(
                        div()
                            .min_w(px(16.))
                            .h(px(16.))
                            .px(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(12.))
                            .bg(c(ACCENT))
                            .text_color(c(0xFFFFFF))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.pending_agents.to_string()),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| this.pick_screen(route, window, cx)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WindowBounds, WindowOptions, px, size};

    use super::{Route, Workspace};
    use crate::backend::{self, Backend, MockBackend, pg};

    /// Whether the "Vectors" screen is offered, and reachable, over `backend`.
    fn offers_vectors(backend: impl Backend, cx: &mut TestAppContext) -> bool {
        let opened = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::ui::theme::install(cx);
            backend::install(backend, cx);
            let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1440.), px(900.)) };
            gpui_kit::open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                cx,
                |window, cx| cx.new(|cx| Workspace::new(window, cx)),
            )
        });
        let (window, workspace) = cx.foreground_executor().block_test(opened).expect("open test window");
        cx.run_until_parked();
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("screen-Data").is_some(), "the screens are drawn");
                window.try_find("screen-Vectors").is_some()
            })
            .unwrap();
        workspace.update(cx, |w, cx| w.navigate(Route::Vectors, cx));
        assert_eq!(shown, workspace.read_with(cx, |w, _| w.route == Route::Vectors));
        shown
    }

    #[gpui_kit::test]
    fn vectors_are_offered_on_the_demo_data(cx: &mut TestAppContext) {
        assert!(offers_vectors(MockBackend::new(), cx));
    }

    #[gpui_kit::test]
    fn vectors_stay_hidden_on_real_connections(cx: &mut TestAppContext) {
        let (backend, dir) = pg::tests::offline_backend(pg::tests::CONNECTIONS);
        assert!(!offers_vectors(backend, cx));
        std::fs::remove_dir_all(dir).ok();
    }
}
