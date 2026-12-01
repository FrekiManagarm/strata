//! Left sidebar: brand, view navigation and the database explorer.
//!
//! The sidebar owns the explorer's UI state (expanded nodes, selection,
//! filter) and loads the catalog from the backend. It never changes the app
//! itself: it emits [`SidebarEvent`]s and the workspace decides what happens.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::animation::{EffectTransition, cubic_bezier};
use gpui_kit::base::motion::{Stagger, StaggerOrigin, Transition, transition};
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::Route;
use crate::backend;
use crate::domain::catalog::{CatalogNode, NodeKind};
use crate::domain::table::TableRef;
use crate::ui::*;

/// What the user asked for from the sidebar.
pub enum SidebarEvent {
    Navigate(Route),
    OpenTable { table: TableRef, vector: bool },
    NewConnection,
    OpenPalette,
}

pub struct Sidebar {
    catalog: Vec<CatalogNode>,
    /// Ids of expanded nodes.
    expanded: HashSet<String>,
    /// Id of the highlighted node.
    selected: Option<String>,
    filter: Entity<InputState>,
    /// The view highlighted in the navigation.
    route: Route,
    /// Pending agent sessions, shown as a badge on "Agent review".
    pending_agents: usize,
    /// Icons-only navigation.
    compact: bool,
    /// Bumped on every compact toggle so the enter animations replay.
    nav_round: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

/// Views listed in the navigation, in order.
const NAV: [(Route, &str, IconName); 4] = [
    (Route::Data, "Data", IconName::Table),
    (Route::Console, "SQL console", IconName::SquareTerminal),
    (Route::Agents, "Agent review", IconName::Sparkles),
    (Route::Vectors, "Vectors", IconName::ChartScatter),
];

/// Duration of one compact-nav icon entrance.
const NAV_ICON_SECS: f32 = 0.24;

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter: table, column…"));
        let subscriptions = vec![cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify())];
        let expanded = ["c:local", "d:app_dev", "s:public", "f:tables", "t:users", "f:users_cols"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut this = Self {
            catalog: vec![],
            expanded,
            selected: Some("t:users".into()),
            filter,
            route: Route::Data,
            pending_agents: 0,
            compact: false,
            nav_round: 0,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// Reload the explorer tree from the backend.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| b.catalog(), |this, result, cx| {
            match result {
                Ok(catalog) => this.catalog = catalog,
                Err(e) => eprintln!("strata: could not load the catalog: {e:#}"),
            }
            cx.notify();
        });
    }

    pub fn catalog(&self) -> &[CatalogNode] {
        &self.catalog
    }

    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.route = route;
        cx.notify();
    }

    pub fn set_pending_agents(&mut self, count: usize, cx: &mut Context<Self>) {
        self.pending_agents = count;
        cx.notify();
    }

    fn click_node(&mut self, node: &CatalogNode, cx: &mut Context<Self>) {
        self.selected = Some(node.id.clone());
        if node.expandable() && !self.expanded.remove(&node.id) {
            self.expanded.insert(node.id.clone());
        }
        if let NodeKind::Table { table, vector } = &node.kind {
            cx.emit(SidebarEvent::OpenTable {
                table: table.clone(),
                vector: *vector,
            });
        }
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let reduce_motion = cx.reduce_motion();
        let round = self.nav_round;
        let ease = || cubic_bezier(0.16, 1., 0.3, 1.);

        if self.compact {
            // Icons slide in from the left one after another (design: stNavH).
            let stagger = Stagger::new(Duration::from_millis(40), StaggerOrigin::First);
            return div()
                .flex()
                .gap(px(2.))
                .children(NAV.iter().enumerate().map(|(i, (route, label, ic))| {
                    let route = *route;
                    let on = self.route == route;
                    let delay = stagger.delay(i, NAV.len()).as_secs_f32();
                    let item = div()
                        .id(SharedString::from(format!("navc-{label}")))
                        .relative()
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(if on { c(NAV_ACTIVE) } else { ca(0) })
                        .text_color(c(if on { STRONG } else { MUTED }))
                        .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                        .child(pop_in_icon(*ic, label, round, delay, reduce_motion))
                        .when(route == Route::Agents && self.pending_agents > 0, |d| {
                            d.child(div().absolute().top(px(3.)).right(px(3.)).size(px(6.)).rounded_full().bg(c(ACCENT2)))
                        })
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Navigate(route))));
                    if reduce_motion {
                        return item.into_any_element();
                    }
                    let total = NAV_ICON_SECS + delay;
                    item.with_animation(
                        SharedString::from(format!("navc-in-{label}-{round}")),
                        Animation::new(Duration::from_secs_f32(total)),
                        move |el, t| {
                            let e = staggered(t, total, delay);
                            el.left(px(-6. * (1. - e))).opacity(e)
                        },
                    )
                    .into_any_element()
                }))
                .into_any_element();
        }

        let list = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(NAV.iter().map(|(route, label, ic)| {
                let route = *route;
                let on = self.route == route;
                div()
                    .id(SharedString::from(format!("nav-{label}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if on { c(NAV_ACTIVE) } else { ca(0) })
                    .text_color(c(if on { STRONG } else { CELL }))
                    .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                    .child(Icon::new(*ic).size(px(14.)))
                    .child(*label)
                    .when(route == Route::Agents && self.pending_agents > 0, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .min_w(px(18.))
                                .h(px(18.))
                                .px(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(9.))
                                .bg(ca(0x5E6AD233))
                                .text_color(c(ACCENT_SOFT))
                                .text_size(px(11.))
                                .child(self.pending_agents.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Navigate(route))))
            }));
        if reduce_motion {
            return list.into_any_element();
        }
        // The list drops in from 6px above (design: stNavV).
        EffectTransition::new(Duration::from_millis(220))
            .ease(ease())
            .slide_y(px(-6.), px(0.))
            .fade(0., 1.)
            .apply(list, SharedString::from(format!("navv-in-{round}")))
            .into_any_element()
    }

    /// The tree flattened to visible rows: `(node, depth, expanded)`.
    fn visible_rows(&self, query: &str) -> Vec<(&CatalogNode, usize, bool)> {
        fn walk<'a>(
            n: &'a CatalogNode,
            depth: usize,
            q: &str,
            expanded: &HashSet<String>,
            out: &mut Vec<(&'a CatalogNode, usize, bool)>,
        ) {
            if !n.matches(q) {
                return;
            }
            // While filtering, every matching branch is shown open.
            let open = expanded.contains(&n.id) || (!q.is_empty() && !n.children.is_empty());
            out.push((n, depth, open));
            if open {
                n.children.iter().for_each(|c| walk(c, depth + 1, q, expanded, out));
            }
        }
        let mut out = vec![];
        self.catalog.iter().for_each(|n| walk(n, 0, query, &self.expanded, &mut out));
        out
    }

    fn render_tree_row(&self, node: &CatalogNode, depth: usize, open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected.as_deref() == Some(&node.id);
        let is_col = matches!(node.kind, NodeKind::Column { .. });
        let mono_label = is_col || matches!(node.kind, NodeKind::Table { .. });
        let (icon_el, meta_color) = match &node.kind {
            NodeKind::Connection(env) => (icon(IconName::Database, 13., env_color(*env)).into_any_element(), env_color(*env)),
            NodeKind::Database => (icon(IconName::Database, 13., MUTED).into_any_element(), DIM),
            NodeKind::Folder => (icon(IconName::Folder, 13., SUBTLE).into_any_element(), DIM),
            NodeKind::Table { vector, .. } => (
                icon(IconName::Table, 13., if *vector { PURPLE } else { MUTED }).into_any_element(),
                DIM,
            ),
            NodeKind::Column { badge } => {
                let color = if *badge == Some(crate::domain::catalog::Badge::PrimaryKey) { YELLOW } else { ACCENT2 };
                (
                    div()
                        .w(px(13.))
                        .flex_none()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(color))
                        .child(badge.map(|b| b.label()).unwrap_or(""))
                        .into_any_element(),
                    DIM,
                )
            }
        };
        let chevron = node.expandable().then(|| {
            icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, 10., DIM)
        });
        let clicked = node.clone();
        div()
            .id(SharedString::from(format!("tree-{}", node.id)))
            .flex()
            .items_center()
            .gap(px(6.))
            .w_full()
            .h(px(26.))
            .pl(px(6. + depth as f32 * 14.))
            .pr(px(8.))
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(12.))
            .bg(if selected { c(TREE_SEL) } else { ca(0) })
            .text_color(c(if selected { STRONG } else if is_col { CELL } else { TEXT }))
            .when(!selected, |d| d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG))))
            .when(mono_label, |d| d.font_family(mono()))
            .child(div().w(px(12.)).flex_none().children(chevron))
            .child(icon_el)
            .child(div().flex_none().child(node.label.clone()))
            .child(
                div()
                    .ml_auto()
                    .min_w_0()
                    .truncate()
                    .pl(px(8.))
                    .font_family(mono())
                    .text_size(px(10.5))
                    .text_color(c(meta_color))
                    .child(node.meta.clone()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.click_node(&clicked, cx)))
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = self.render_nav(cx);
        // The arrow turns 180° when the nav collapses (design: transform .15s).
        let arrow_turn = transition(
            "nav-arrow",
            if self.compact { std::f32::consts::PI } else { 0. },
            Transition::new(Duration::from_millis(150)),
            window,
            cx,
        );
        let query = self.filter.read(cx).value().to_lowercase();
        let rows: Vec<AnyElement> = self
            .visible_rows(&query)
            .into_iter()
            .map(|(n, depth, open)| {
                let n = n.clone();
                self.render_tree_row(&n, depth, open, cx).into_any_element()
            })
            .collect();

        div()
            .w(px(280.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(BORDER))
            // Brand + navigation. Top padding clears the traffic lights.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(8.))
                    .pt(px(30.))
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(c(BORDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(34.))
                            .px(px(8.))
                            .child(logo(18.))
                            .child(div().text_color(c(STRONG)).font_weight(FontWeight::SEMIBOLD).child("Strata"))
                            .child(
                                div()
                                    .id("open-palette")
                                    .ml_auto()
                                    .px(px(4.))
                                    .rounded(px(4.))
                                    .text_size(px(11.))
                                    .text_color(c(SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(c(STRONG)))
                                    .child("⌘K")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenPalette))),
                            ),
                    )
                    .child(nav),
            )
            // Explorer toolbar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .h(px(40.))
                    .px(px(8.))
                    .border_b_1()
                    .border_color(c(BORDER))
                    .child(
                        div()
                            .px(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT))
                            .child("Explorer"),
                    )
                    .child(div().ml_auto())
                    .child(
                        icon_btn("new-conn", IconName::Plus)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewConnection))),
                    )
                    .child(icon_btn("refresh-tree", IconName::RefreshCw).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
                    .child(
                        icon_btn("tree-console", IconName::SquareTerminal)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Navigate(Route::Console)))),
                    )
                    .child(
                        icon_btn_custom(
                            "nav-compact",
                            Icon::new(IconName::ChevronsUp).size(px(14.)).rotate(radians(arrow_turn)),
                        )
                        .when(self.compact, |d| d.bg(c(CHIP_HOVER)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.compact = !this.compact;
                            this.nav_round += 1;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .child(Input::new(&self.filter).h(px(28.)).text_size(px(12.)).cleanable(true)),
            )
            .child(
                div()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .pt(px(4.))
                    .pb(px(12.))
                    .overflow_y_scrollbar()
                    .children(rows),
            )
    }
}

/// Eased progress of a step starting `delay` seconds into a timeline of
/// `total` seconds, lasting [`NAV_ICON_SECS`].
fn staggered(t: f32, total: f32, delay: f32) -> f32 {
    let local = ((t * total - delay) / NAV_ICON_SECS).clamp(0., 1.);
    cubic_bezier(0.16, 1., 0.3, 1.)(local)
}

/// A compact-nav icon growing from 70% to full size (design: `scale(.7)`).
fn pop_in_icon(ic: IconName, label: &str, round: usize, delay: f32, reduce_motion: bool) -> AnyElement {
    let holder = div()
        .size(px(15.))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(ic).size_full());
    if reduce_motion {
        return holder.into_any_element();
    }
    let total = NAV_ICON_SECS + delay;
    holder
        .with_animation(
            SharedString::from(format!("navc-pop-{label}-{round}")),
            Animation::new(Duration::from_secs_f32(total)),
            move |el, t| el.size(px(15. * (0.7 + 0.3 * staggered(t, total, delay)))),
        )
        .into_any_element()
}
