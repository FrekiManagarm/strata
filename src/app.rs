//! The application window: state for every screen, the sidebar, and the
//! overlays (palette, new connection, apply confirmation).

use std::collections::{BTreeMap, HashMap, HashSet};

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::animation::{EffectTransition, cubic_bezier};
use gpui_kit::base::motion::{Stagger, StaggerOrigin, Transition, transition};
use gpui_kit::component::Icon;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::data::{self, Col, NodeKind, TreeNode, User};
use crate::theme::*;
use crate::ui::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Data,
    Console,
    Agents,
    Vectors,
}

// ---------------------------------------------------------------- per-screen state

pub struct EditState {
    pub inputs: Vec<(Col, Entity<InputState>)>,
    pub plan: String,
    /// jsonb editor for `metadata`.
    pub json: Entity<EditorState>,
    pub _subs: Vec<Subscription>,
}

pub struct DataState {
    pub raw: Vec<User>,
    pub sel: i64,
    pub sort: Col,
    pub dir: i32,
    pub active: Vec<&'static str>,
    pub insp: bool,
    pub edits: BTreeMap<i64, BTreeMap<Col, String>>,
    pub committed: BTreeMap<i64, BTreeMap<Col, String>>,
    pub deleted: Vec<i64>,
    pub removed: Vec<i64>,
    pub editing: Option<EditState>,
    pub toast: String,
    pub show_sql: bool,
    pub confirm_open: bool,
    pub confirm_sql: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ResultTab {
    Result,
    Plan,
    Messages,
}

pub struct ConsoleState {
    pub editor: Entity<EditorState>,
    pub status: RunStatus,
    pub ran: String,
    pub tab: ResultTab,
    pub hist: &'static str,
}

pub struct AgentState {
    pub sessions: Vec<data::Session>,
    pub sel: &'static str,
    pub status: HashMap<&'static str, &'static str>,
    pub off: HashSet<&'static str>,
    pub perms: HashMap<&'static str, &'static str>,
    pub reject_open: bool,
    pub reject: Entity<TextareaState>,
    pub reject_sent: HashMap<&'static str, String>,
    pub show_sql: bool,
}

pub struct VectorState {
    pub sel: &'static str,
    pub filtered: bool,
    pub metric: &'static str,
    pub umap: bool,
    pub k: usize,
    pub by_source: bool,
    pub busy: bool,
    pub query: Entity<InputState>,
    pub show_sql: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TestStatus {
    Idle,
    Testing,
    Ok,
    Fail,
}

pub struct ConnState {
    pub url: Entity<InputState>,
    pub name: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub db: Entity<InputState>,
    pub user: Entity<InputState>,
    pub pass: Entity<InputState>,
    pub ssh_host: Entity<InputState>,
    pub ssh_user: Entity<InputState>,
    pub ssh_key: Entity<InputState>,
    pub env: &'static str,
    pub ro: bool,
    pub ssh: bool,
    pub test: TestStatus,
    pub saved: bool,
    pub _subs: Vec<Subscription>,
}

pub struct PaletteState {
    pub query: Entity<InputState>,
    pub index: usize,
    pub _subs: Vec<Subscription>,
}

// ---------------------------------------------------------------- app

pub struct StrataApp {
    pub focus: FocusHandle,
    pub view: View,
    pub nav_compact: bool,
    /// Bumped on every nav toggle so the enter animations replay.
    pub nav_anim: usize,
    pub tree: Vec<TreeNode>,
    pub tree_open: HashSet<String>,
    pub tree_cur: String,
    pub tree_q: Entity<InputState>,
    pub data: DataState,
    pub console: ConsoleState,
    pub agents: AgentState,
    pub vectors: VectorState,
    pub conn: Option<ConnState>,
    pub palette: Option<PaletteState>,
    _subs: Vec<Subscription>,
}

impl StrataApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree_q = cx.new(|cx| InputState::new(window, cx).placeholder("Filter: table, column…"));
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .default_value(data::PRESETS[0].sql)
        });
        let reject = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("e.g. don't touch accounts created this month")
        });
        let vq = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("How long do refunds take when a delivery is late?")
        });

        let subs = vec![
            cx.subscribe(&tree_q, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&reject, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&vq, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.vector_search(cx);
                }
            }),
        ];

        let open = [
            "c:local",
            "d:app_dev",
            "s:public",
            "f:tables",
            "t:users",
            "f:users_cols",
        ];

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        Self {
            focus,
            view: View::Data,
            nav_compact: false,
            nav_anim: 0,
            tree: data::tree(),
            tree_open: open.iter().map(|s| s.to_string()).collect(),
            tree_cur: "t:users".into(),
            tree_q,
            data: DataState {
                raw: data::users(),
                sel: 100226,
                sort: Col::CreatedAt,
                dir: -1,
                active: vec!["plan_paid"],
                insp: true,
                edits: BTreeMap::new(),
                committed: BTreeMap::new(),
                deleted: vec![],
                removed: vec![],
                editing: None,
                toast: String::new(),
                show_sql: false,
                confirm_open: false,
                confirm_sql: false,
            },
            console: ConsoleState {
                editor,
                status: RunStatus::Done,
                ran: data::PRESETS[0].sql.into(),
                tab: ResultTab::Result,
                hist: "mrr",
            },
            agents: AgentState {
                sessions: data::sessions(),
                sel: "cc",
                status: HashMap::from([
                    ("cc", "pending"),
                    ("cx", "pending"),
                    ("cu", "blocked"),
                    ("old", "applied"),
                ]),
                off: HashSet::new(),
                perms: HashMap::from([("local", "draft"), ("staging", "read"), ("prod", "read")]),
                reject_open: false,
                reject,
                reject_sent: HashMap::new(),
                show_sql: false,
            },
            vectors: VectorState {
                sel: "doc_8812",
                filtered: false,
                metric: "cos",
                umap: true,
                k: 8,
                by_source: false,
                busy: false,
                query: vq,
                show_sql: false,
            },
            conn: None,
            palette: None,
            _subs: subs,
        }
    }

    pub fn go(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        cx.notify();
    }

    pub fn pending_agent_sessions(&self) -> usize {
        self.agents
            .status
            .values()
            .filter(|s| **s == "pending")
            .count()
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let cmd = ks.modifiers.platform;
        match ks.key.as_str() {
            "k" if cmd => {
                if self.palette.is_some() {
                    self.palette = None;
                } else {
                    self.open_palette(window, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }
            "escape" => {
                if self.palette.is_some() {
                    self.palette = None;
                } else if self.conn.is_some() {
                    self.conn = None;
                } else if self.data.confirm_open {
                    self.data.confirm_open = false;
                } else if self.view == View::Data && self.data.editing.is_some() {
                    self.data.editing = None;
                } else if self.view == View::Data && self.data.insp {
                    self.data.insp = false;
                } else {
                    return;
                }
                window.focus(&self.focus, cx);
                cx.stop_propagation();
                cx.notify();
            }
            "s" if cmd && self.view == View::Data => {
                if self.data_pending_count() > 0 {
                    self.data.confirm_open = true;
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "enter" if cmd => match self.view {
                View::Console if self.overlay_closed() => {
                    self.run_query(cx);
                    cx.stop_propagation();
                }
                View::Data if self.data.editing.is_some() => {
                    self.save_draft(cx);
                    cx.stop_propagation();
                }
                View::Vectors => {
                    self.vector_search(cx);
                    cx.stop_propagation();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn overlay_closed(&self) -> bool {
        self.palette.is_none() && self.conn.is_none() && !self.data.confirm_open
    }

    // ------------------------------------------------------------ sidebar

    fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.pending_agent_sessions();
        let navs = [
            (View::Data, "Data", IconName::Table),
            (View::Console, "SQL console", IconName::SquareTerminal),
            (View::Agents, "Agent review", IconName::Sparkles),
            (View::Vectors, "Vectors", IconName::ChartScatter),
        ];

        let still = cx.reduce_motion();
        let round = self.nav_anim;
        let nav = if self.nav_compact {
            let stagger = Stagger::new(Duration::from_millis(40), StaggerOrigin::First);
            div()
                .flex()
                .gap(px(2.))
                .children(navs.iter().enumerate().map(|(i, (v, label, ic))| {
                    let on = self.view == *v;
                    let v = *v;
                    let delay = stagger.delay(i, navs.len()).as_secs_f32();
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
                        .child(nav_icon_pop(*ic, round, label, delay, still))
                        .when(v == View::Agents && pending > 0, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(3.))
                                    .right(px(3.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(c(ACCENT2)),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.go(v, cx)));
                    if still {
                        return item.into_any_element();
                    }
                    // stNavH: translateX(-6px) + fade, 240ms, staggered by 40ms.
                    let total = NAV_H_SECS + delay;
                    item.with_animation(
                        SharedString::from(format!("navc-in-{label}-{round}")),
                        Animation::new(Duration::from_secs_f32(total)),
                        move |el, t| {
                            let e = staggered(t, total, delay, NAV_H_SECS);
                            el.left(px(-6. * (1. - e))).opacity(e)
                        },
                    )
                    .into_any_element()
                }))
                .into_any_element()
        } else {
            let list = div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(navs.iter().map(|(v, label, ic)| {
                    let on = self.view == *v;
                    let v = *v;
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
                        .when(v == View::Agents && pending > 0, |d| {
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
                                    .child(pending.to_string()),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.go(v, cx)))
                }));
            if still {
                list.into_any_element()
            } else {
                // stNavV: translateY(-6px) + fade, 220ms.
                EffectTransition::new(Duration::from_millis(220))
                    .ease(nav_ease())
                    .slide_y(px(-6.), px(0.))
                    .fade(0., 1.)
                    .apply(list, SharedString::from(format!("navv-in-{round}")))
                    .into_any_element()
            }
        };

        // The arrow turns 180° when the nav collapses (CSS: transform .15s).
        let arrow_turn = transition(
            "nav-arrow",
            if self.nav_compact { std::f32::consts::PI } else { 0. },
            Transition::new(Duration::from_millis(150)),
            window,
            cx,
        );

        let q = self.tree_q.read(cx).value().to_lowercase();
        let mut rows: Vec<(TreeNode, usize, bool)> = vec![];
        fn walk(
            n: &TreeNode,
            depth: usize,
            q: &str,
            open: &HashSet<String>,
            out: &mut Vec<(TreeNode, usize, bool)>,
        ) {
            if !n.matches(q) {
                return;
            }
            let is_open = open.contains(&n.id) || (!q.is_empty() && !n.kids.is_empty());
            let mut flat = n.clone();
            flat.kids.clear();
            let has_kids = !n.kids.is_empty();
            out.push((flat, depth, is_open));
            if is_open && has_kids {
                for k in &n.kids {
                    walk(k, depth + 1, q, open, out);
                }
            }
        }
        for r in &self.tree {
            walk(r, 0, &q, &self.tree_open, &mut rows);
        }
        // Remember which flattened nodes can expand (kids were cleared above).
        let expandable: HashSet<String> = {
            fn collect(n: &TreeNode, out: &mut HashSet<String>) {
                if n.expandable() {
                    out.insert(n.id.clone());
                }
                n.kids.iter().for_each(|k| collect(k, out));
            }
            let mut s = HashSet::new();
            self.tree.iter().for_each(|n| collect(n, &mut s));
            s
        };

        let tree_items = rows.into_iter().map(|(n, depth, is_open)| {
            let selected = self.tree_cur == n.id;
            let has = expandable.contains(&n.id);
            let mono_font = matches!(n.kind, NodeKind::Col | NodeKind::Table);
            let ic = n.icon_color();
            let id = n.id.clone();
            let icon_el = match n.kind {
                NodeKind::Db => icon(IconName::Database, 13., ic).into_any_element(),
                NodeKind::Folder => icon(IconName::Folder, 13., SUBTLE).into_any_element(),
                NodeKind::Table => icon(IconName::Table, 13., ic).into_any_element(),
                NodeKind::Col => div()
                    .w(px(13.))
                    .flex_none()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(ic))
                    .child(n.badge)
                    .into_any_element(),
            };
            div()
                .id(SharedString::from(format!("tree-{}", n.id)))
                .flex()
                .items_center()
                .gap(px(6.))
                .w_full()
                .h(px(26.))
                .pl(px(6. + depth as f32 * 14.))
                .pr(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .bg(if selected { c(TREE_SEL) } else { ca(0) })
                .text_color(c(if selected {
                    STRONG
                } else if n.kind == NodeKind::Col {
                    CELL
                } else {
                    TEXT
                }))
                .when(!selected, |d| {
                    d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                })
                .when(mono_font, |d| d.font_family(mono()))
                .text_size(px(12.))
                .child(div().w(px(12.)).flex_none().when(has, |d| {
                    let ch = icon(IconName::ChevronRight, 10., DIM);
                    d.child(if is_open {
                        icon(IconName::ChevronDown, 10., DIM)
                    } else {
                        ch
                    })
                }))
                .child(icon_el)
                .child(div().flex_none().child(n.label.clone()))
                .child(
                    div()
                        .ml_auto()
                        .min_w_0()
                        .truncate()
                        .pl(px(8.))
                        .font_family(mono())
                        .text_size(px(10.5))
                        .text_color(c(n.meta_color.unwrap_or(DIM)))
                        .child(n.meta.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tree_cur = id.clone();
                    if has {
                        if !this.tree_open.remove(&id) {
                            this.tree_open.insert(id.clone());
                        }
                    }
                    if id == "t:users" {
                        this.view = View::Data;
                    } else if id == "t:documents" {
                        this.view = View::Vectors;
                    }
                    cx.notify();
                }))
        });

        div()
            .w(px(280.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(BORDER))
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
                            .child(
                                div()
                                    .text_color(c(STRONG))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Strata"),
                            )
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
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_palette(window, cx)
                                    })),
                            ),
                    )
                    .child(nav),
            )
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
                    .child(icon_btn("new-conn", IconName::Plus).on_click(
                        cx.listener(|this, _, window, cx| this.open_connection(window, cx)),
                    ))
                    .child(icon_btn("refresh-tree", IconName::RefreshCw))
                    .child(
                        icon_btn("tree-console", IconName::SquareTerminal)
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::Console, cx))),
                    )
                    .child(
                        icon_btn_custom(
                            "nav-compact",
                            Icon::new(IconName::ChevronsUp)
                                .size(px(14.))
                                .rotate(radians(arrow_turn)),
                        )
                        .when(self.nav_compact, |d| d.bg(c(CHIP_HOVER)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.nav_compact = !this.nav_compact;
                            this.nav_anim += 1;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div().px(px(8.)).pt(px(8.)).pb(px(4.)).child(
                    Input::new(&self.tree_q)
                        .h(px(28.))
                        .text_size(px(12.))
                        .cleanable(true),
                ),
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
                    .children(tree_items),
            )
    }
}

impl Render for StrataApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = match self.view {
            View::Data => self.render_data(window, cx).into_any_element(),
            View::Console => self.render_console(window, cx).into_any_element(),
            View::Agents => self.render_agents(window, cx).into_any_element(),
            View::Vectors => self.render_vectors(window, cx).into_any_element(),
        };

        let confirm = if self.data.confirm_open && self.data_pending_count() > 0 {
            Some(self.render_confirm(cx).into_any_element())
        } else {
            None
        };
        let conn = if self.conn.is_some() {
            Some(self.render_connection(cx).into_any_element())
        } else {
            None
        };
        let palette = if self.palette.is_some() {
            Some(self.render_palette(cx).into_any_element())
        } else {
            None
        };
        let sidebar = self.render_sidebar(window, cx).into_any_element();

        div()
            .id("strata")
            .key_context("Strata")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(c(BG))
            .text_color(c(TEXT))
            .font_family(sans())
            .text_size(px(13.))
            .capture_key_down(cx.listener(Self::on_key))
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(main),
            )
            .children(confirm)
            .children(conn)
            .children(palette)
    }
}

const NAV_H_SECS: f32 = 0.24;

/// The design's `cubic-bezier(.16, 1, .3, 1)`.
fn nav_ease() -> impl Fn(f32) -> f32 + 'static {
    cubic_bezier(0.16, 1., 0.3, 1.)
}

/// Eased progress of a step that starts `delay` seconds into a timeline of
/// `total` seconds and lasts `dur` seconds.
fn staggered(t: f32, total: f32, delay: f32, dur: f32) -> f32 {
    let local = ((t * total - delay) / dur).clamp(0., 1.);
    nav_ease()(local)
}

/// Compact nav icon that pops from 70% to full size (stNavH's `scale(.7)`).
fn nav_icon_pop(ic: IconName, round: usize, label: &str, delay: f32, still: bool) -> AnyElement {
    let holder = div().size(px(15.)).flex().items_center().justify_center().child(Icon::new(ic).size_full());
    if still {
        return holder.into_any_element();
    }
    let total = NAV_H_SECS + delay;
    holder
        .with_animation(
            SharedString::from(format!("navc-pop-{label}-{round}")),
            Animation::new(Duration::from_secs_f32(total)),
            move |el, t| el.size(px(15. * (0.7 + 0.3 * staggered(t, total, delay, NAV_H_SECS)))),
        )
        .into_any_element()
}
