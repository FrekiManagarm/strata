//! The data screen's navigation: tab bars, the breadcrumb with its
//! pickers, the actions menu, and the split layout: two modules side by side
//! with a resizable gutter, the right one with its own channel and table
//! pickers.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::side_pane::{Follow, SidePane};
use super::tabs::Side;
use super::{DataEvent, DataView, Toast};
use crate::app::Route;
use crate::ui::*;
use strata_core::catalog;
use strata_core::table::TableRef;

/// A floating panel of the data screen. At most one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    /// The picker of breadcrumb segment `n` (connection, database, schema, table).
    Crumb(usize),
    /// The "More actions" menu.
    Menu,
    /// The filter of column `n` (index in the table's columns).
    Filter(usize),
}

/// A tab being dragged to the other pane.
#[derive(Clone)]
struct DraggedTab {
    table: TableRef,
    from: Side,
}

/// The split gutter being dragged.
#[derive(Clone)]
struct GutterDrag;

/// What follows the pointer while a tab is dragged.
struct TabGhost(SharedString);

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(c(NAV_ACTIVE))
            .border_1()
            .border_color(c(LINE))
            .font_family(mono())
            .text_size(px(12.))
            .text_color(c(STRONG))
            .child(self.0.clone())
    }
}

struct GutterGhost;

impl Render for GutterGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// An entry of a breadcrumb picker.
struct CrumbOption {
    label: String,
    meta: String,
    dot: Option<u32>,
    selected: bool,
    action: CrumbAction,
}

#[derive(Clone)]
enum CrumbAction {
    Scope {
        connection: String,
        database: Option<String>,
        schema: Option<String>,
    },
    Table {
        table: TableRef,
        vector: bool,
    },
}

/// One breadcrumb segment.
struct Crumb {
    kind: &'static str,
    label: String,
    dot: Option<u32>,
    options: Vec<CrumbOption>,
}

const SPLIT_DEFAULT: f32 = 55.;

impl DataView {
    // ------------------------------------------------------------ tabs

    /// Bring the panes in line with [`Self::tabs`] after it changed.
    pub(super) fn sync_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.tabs.left_active.clone();
        self.switch_to(left, window, cx);
        if !self.tabs.split() {
            self.side = None;
        }
        self.sync_side(cx);
        if let Some(table) = self.current_table() {
            cx.emit(DataEvent::CurrentTable(table.clone()));
        }
        cx.notify();
    }

    pub(super) fn focus_side(&mut self, side: Side, cx: &mut Context<Self>) {
        if self.tabs.focus == side || (side == Side::Right && !self.tabs.split()) {
            return;
        }
        self.tabs.focus = side;
        if let Some(table) = self.current_table() {
            cx.emit(DataEvent::CurrentTable(table.clone()));
        }
        cx.notify();
    }

    fn pick_tab(&mut self, side: Side, table: &TableRef, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.pick(side, table);
        self.sync_tabs(window, cx);
    }

    pub(super) fn close_tab(&mut self, side: Side, table: &TableRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_drafts(table) {
            self.toast = Some(Toast::Error(format!("Apply or cancel the drafts on {} before closing it.", table.name)));
            cx.notify();
            return;
        }
        self.tabs.close(side, table);
        if !self.tabs.left.contains(table) && !self.tabs.right.contains(table) {
            self.parked.remove(table);
        }
        self.sync_tabs(window, cx);
    }

    fn move_tab(&mut self, to: Side, table: &TableRef, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.move_to(to, table);
        if to == Side::Right {
            self.inspector_open = false;
        }
        self.sync_tabs(window, cx);
    }

    fn drop_tab(&mut self, dragged: &DraggedTab, to: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging_tab = false;
        if dragged.from != to {
            self.move_tab(to, &dragged.table, window, cx);
        } else {
            cx.notify();
        }
    }

    /// `⌘\`: split right, or close the split.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        if self.tabs.split() {
            self.tabs.close_split();
        } else {
            let fallback = self.split_fallback();
            self.tabs.open_split(fallback);
            if self.tabs.split() {
                self.inspector_open = false;
            } else {
                self.toast = Some(Toast::Error("Open a second table to split the view.".into()));
            }
        }
        self.sync_tabs(window, cx);
    }

    /// The table to open on the right when only one tab is open: one that
    /// points at the selected row, else another table of the same schema.
    fn split_fallback(&self) -> Option<TableRef> {
        let path = catalog::locate(&self.catalog, &self.table)?;
        let tables = catalog::schema_tables(path.schema);
        let referencing = self.references.iter().flat_map(|(_, refs)| refs).find_map(|r| {
            let (name, _) = r.source.rsplit_once('.')?;
            tables.iter().find(|e| e.table.name == name).map(|e| e.table.clone())
        });
        referencing.or_else(|| tables.iter().find(|e| *e.table != self.table).map(|e| e.table.clone()))
    }

    // ------------------------------------------------------------ split view

    /// The foreign key of `right` that points at the left table, as
    /// `(column, key, source)`, for the row selected on the left.
    fn link(&self, right: &TableRef) -> Option<Follow> {
        let (key, refs) = self.references.as_ref()?;
        if self.selected.as_ref() != Some(key) {
            return None;
        }
        let column = refs.iter().find_map(|r| {
            let (table, column) = r.source.rsplit_once('.')?;
            let name = table.rsplit('.').next().unwrap_or(table);
            (name == right.name).then(|| column.to_string())
        })?;
        let data = self.data.as_ref()?;
        let key_col = data.columns[data.single_key()?].name.clone();
        Some(Follow {
            column,
            key: key.clone(),
            source: format!("{}.{key_col}", self.table.name),
        })
    }

    /// Point the right pane at its table, narrowed when following.
    pub(super) fn sync_side(&mut self, cx: &mut Context<Self>) {
        let Some(right) = self.tabs.right_active.clone().filter(|_| self.tabs.split()) else {
            self.side = None;
            return;
        };
        // While the new selection's references load, keep the pane as it is.
        let waiting = self.selected.is_some()
            && self.references.as_ref().map(|(k, _)| k) != self.selected.as_ref()
            && self.side.as_ref().is_some_and(|s| *s.read(cx).table() == right);
        if waiting {
            return;
        }
        let follow = self.link(&right).filter(|_| self.follow);
        match &self.side {
            Some(side) => side.update(cx, |s, cx| s.show(right, follow, cx)),
            None => self.side = Some(cx.new(|cx| SidePane::new(right, follow, cx))),
        }
    }

    // ------------------------------------------------------------ popups

    pub(super) fn toggle_popup(&mut self, popup: Popup, cx: &mut Context<Self>) {
        let just_closed = self
            .popup_closed
            .is_some_and(|(p, at)| p == popup && at.elapsed() < Duration::from_millis(250));
        self.popup = if self.popup == Some(popup) || just_closed { None } else { Some(popup) };
        self.popup_closed = None;
        cx.notify();
    }

    /// The floating box of `popup`, closed by a click outside it.
    pub(super) fn popup_panel(&self, popup: Popup, cx: &mut Context<Self>) -> Div {
        div()
            .occlude()
            .p(px(4.))
            .border_1()
            .border_color(c(LINE))
            .rounded(px(10.))
            .bg(c(MODAL))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if this.popup == Some(popup) {
                    this.popup = None;
                    this.popup_closed = Some((popup, Instant::now()));
                    cx.notify();
                }
            }))
    }

    // ------------------------------------------------------------ rendering

    /// The tab bar of a pane. The left one sits above the header; the right
    /// one tops the second pane, with its count, link and pane actions.
    pub(super) fn render_tab_bar(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let bar = div()
            .id(SharedString::from(format!("tabbar-{side:?}")))
            .flex()
            .flex_none()
            .items_stretch()
            .gap(px(4.))
            .h(px(38.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .drag_over::<DraggedTab>(move |s, d, _, _| if d.from != side { s.bg(ca(ACCENT_WASH)) } else { s })
            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.drop_tab(d, side, window, cx)))
            .children(self.tabs.tabs(side).iter().map(|t| self.render_tab(side, t, cx)));
        match side {
            Side::Left => bar
                .px(px(14.))
                .child(
                    pane_icon_btn("open-a-table", IconName::Plus, false)
                        .ml(px(2.))
                        .tooltip(tip("Open a table  ⌘P"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::OpenPalette))),
                )
                .into_any_element(),
            Side::Right => {
                let right = self.tabs.right_active.clone();
                let count = self.side.as_ref().map(|s| s.read(cx).count_label()).unwrap_or_default();
                let linkable = right.as_ref().is_some_and(|r| self.link(r).is_some());
                bar.pl(px(12.))
                    .pr(px(10.))
                    .gap(px(8.))
                    .bg(c(PANEL))
                    .child(div().self_center().flex_none().text_size(px(12.)).text_color(c(SUBTLE)).child(count))
                    .when(linkable, |d| {
                        let on = self.follow;
                        d.child(
                            div()
                                .id("follow")
                                .self_center()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .h(px(24.))
                                .ml(px(4.))
                                .px(px(8.))
                                .border_1()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .border_color(if on { ca(ACCENT_EDGE) } else { c(LINE) })
                                .bg(if on { ca(ACCENT_WASH) } else { ca(0) })
                                .text_color(c(if on { ACCENT_SOFT } else { MUTED }))
                                .text_size(px(11.5))
                                .hover(|s| s.text_color(c(STRONG)))
                                .child(Icon::new(IconName::Link).size(px(12.)))
                                .child("Follow selection")
                                .tooltip(tip("Filter by the row selected in the left pane"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.follow = !this.follow;
                                    this.sync_side(cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().ml_auto())
                    .child(
                        pane_icon_btn("swap-panes", IconName::ArrowLeftRight, false)
                            .tooltip(tip("Swap panes"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tabs.swap();
                                this.sync_tabs(window, cx);
                            })),
                    )
                    .child(
                        pane_icon_btn("close-pane", IconName::X, false)
                            .tooltip(tip("Close the pane, its tabs go back left"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tabs.close_split();
                                this.sync_tabs(window, cx);
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_tab(&self, side: Side, table: &TableRef, cx: &mut Context<Self>) -> AnyElement {
        let split = self.tabs.split();
        let active = self.tabs.active(side) == Some(table);
        let focused = active && (!split || self.tabs.focus == side);
        let can_move = side == Side::Right || self.tabs.left.len() > 1;
        let key = format!("{side:?}-{}.{}.{}", table.connection, table.schema, table.name);
        let group = SharedString::from(format!("tab-{key}"));
        let weak = cx.entity().downgrade();
        let dragged = DraggedTab {
            table: table.clone(),
            from: side,
        };
        let (pick, close, moved) = (table.clone(), table.clone(), table.clone());
        let fade = |el: Stateful<Div>| el.opacity(if active { 0.7 } else { 0. }).group_hover(group.clone(), |s| s.opacity(1.));
        div()
            .id(SharedString::from(format!("tab-{key}")))
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(1.))
            .px(px(2.))
            .cursor_grab()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.))
                    .bg(if focused { c(ACCENT) } else if active { c(FAINT) } else { ca(0) }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("tab-name-{key}")))
                    .h(px(26.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .font_family(mono())
                    .text_size(px(12.))
                    .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                    .text_color(c(if active { STRONG } else { SUBTLE }))
                    .hover(|s| s.text_color(c(STRONG)))
                    .child(table.name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_tab(side, &pick, window, cx))),
            )
            .when(can_move, |d| {
                let (ic, label) = match side {
                    Side::Left => (IconName::ArrowRight, "Move to the right pane"),
                    Side::Right => (IconName::ArrowLeft, "Move to the left pane"),
                };
                d.child(
                    fade(tab_btn(SharedString::from(format!("tab-move-{key}")), ic))
                        .tooltip(tip(label))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.move_tab(side.other(), &moved, window, cx);
                        })),
                )
            })
            .child(
                fade(tab_btn(SharedString::from(format!("tab-close-{key}")), IconName::X))
                    .tooltip(tip("Close"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(side, &close, window, cx);
                    })),
            )
            .on_drag(dragged, move |d, _, _, cx| {
                let _ = weak.update(cx, |v, cx| {
                    v.dragging_tab = true;
                    cx.notify();
                });
                cx.new(|_| TabGhost(d.table.name.clone().into()))
            })
            .into_any_element()
    }

    /// The header: navigator toggle, where the table lives and its name,
    /// the row count, then pending changes, find, refresh, the actions menu
    /// and the DATA/SQL switch.
    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.data.as_ref().map(|d| super::thousands(d.stats.row_estimate)).unwrap_or_else(|| "–".into());
        let size = self.data.as_ref().map(|d| super::bytes(d.stats.size_bytes));
        let pending = self.changes.pending_count();
        let spinning = self.loading && !cx.reduce_motion();
        let refresh_icon = Icon::new(IconName::RefreshCw).size(px(14.));
        let refresh_icon: AnyElement = if spinning {
            refresh_icon
                .with_animation(
                    "refresh-spin",
                    Animation::new(Duration::from_millis(700)).repeat(),
                    |icon, t| icon.rotate(radians(t * std::f32::consts::TAU)),
                )
                .into_any_element()
        } else {
            refresh_icon.into_any_element()
        };
        let (path, title) = self.render_breadcrumb(cx);
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(16.))
            .px(px(18.))
            .pt(px(16.))
            .pb(px(14.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                icon_btn("toggle-navigator", IconName::PanelLeft)
                    .tooltip(tip("Navigator  ⌘B"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::ToggleNavigator))),
            )
            // Clipped, not spilling over the row count, when the module is
            // narrow (split view).
            .child(div().min_w_0().overflow_hidden().flex().flex_col().gap(px(4.)).child(path).child(title))
            .child(
                div()
                    .flex_none()
                    .ml(px(8.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.))
                    .child(lab(match &size {
                        Some(size) => format!("Rows · {size}"),
                        None => "Rows".into(),
                    }))
                    .child(div().font_family(mono()).text_size(px(22.)).font_weight(FontWeight::LIGHT).text_color(c(STRONG)).child(rows)),
            )
            .children(self.read_only().map(|r| {
                div()
                    .id("read-only-badge")
                    .test_support()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .px(px(10.))
                    .mb(px(2.))
                    .rounded(px(14.))
                    .bg(ca(0xE5352B14))
                    .font_family(mono())
                    .text_size(px(10.5))
                    .text_color(c(RED_SOFT))
                    .child(Icon::new(IconName::Lock).size(px(11.)))
                    .child(r.label().to_uppercase())
            }))
            .child(div().ml_auto())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .when(pending > 0, |d| {
                        d.child(
                            div()
                                .id("review-pending")
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(34.))
                                .pl(px(12.))
                                .pr(px(8.))
                                .rounded(px(17.))
                                .bg(c(ACCENT))
                                .text_color(c(0xFFFFFF))
                                .font_family(mono())
                                .text_size(px(11.))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(ACCENT_HOVER)))
                                .child(div().size(px(6.)).rounded_full().bg(c(0xFFFFFF)))
                                .child(format!("{pending} PENDING · REVIEW"))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .h(px(20.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .bg(ca(0x00000038))
                                        .text_size(px(10.5))
                                        .child("⌘S"),
                                )
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::ConfirmApply))),
                        )
                    })
                    .child(
                        div()
                            .id("find")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(17.))
                            .bg(c(WELL))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(KEY_BG)))
                            .child(lab("Find"))
                            .child(kbd("⌘K"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::OpenPalette))),
                    )
                    .child(
                        chip_btn("refresh")
                            .child(refresh_icon)
                            .tooltip(tip("Refresh"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload(cx);
                                if let Some(side) = &this.side {
                                    side.update(cx, |s, cx| s.reload(cx));
                                }
                            })),
                    )
                    .child(self.render_menu(cx))
                    .child(
                        seg_group().child(
                            seg("split", "Split", self.tabs.split())
                                .h(px(28.))
                                .tooltip(tip(if self.tabs.split() { "Close split view  ⌘\\" } else { "Split right  ⌘\\" }))
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
                        ),
                    )
                    .child(
                        seg_group()
                            .child(seg("tab-data", "Data", true))
                            .child(seg("tab-sql", "SQL", false).on_click(cx.listener(|this, _, _, cx| this.go(Route::Console, cx)))),
                    ),
            )
    }

    fn crumbs(&self) -> Option<Vec<Crumb>> {
        let path = catalog::locate(&self.catalog, &self.table)?;
        let conn = path.connection.name().to_string();
        let db_id = path.database.id.clone();
        let connections = catalog::connections(&self.catalog)
            .into_iter()
            .map(|c| CrumbOption {
                label: c.name().to_string(),
                meta: c.environment.tag().to_string(),
                dot: Some(env_color(c.environment)),
                selected: c.name() == conn,
                action: CrumbAction::Scope {
                    connection: c.name().to_string(),
                    database: None,
                    schema: None,
                },
            })
            .collect();
        let databases = path
            .connection
            .databases()
            .into_iter()
            .map(|d| CrumbOption {
                label: d.label.clone(),
                meta: d.meta.clone(),
                dot: None,
                selected: d.id == path.database.id,
                action: CrumbAction::Scope {
                    connection: conn.clone(),
                    database: Some(d.id.clone()),
                    schema: None,
                },
            })
            .collect();
        let schemas = catalog::schemas(path.database)
            .into_iter()
            .map(|s| {
                let n = catalog::schema_tables(s).len();
                CrumbOption {
                    label: s.label.clone(),
                    meta: format!("{n} table{}", if n == 1 { "" } else { "s" }),
                    dot: None,
                    selected: s.id == path.schema.id,
                    action: CrumbAction::Scope {
                        connection: conn.clone(),
                        database: Some(db_id.clone()),
                        schema: Some(s.id.clone()),
                    },
                }
            })
            .collect();
        let tables = catalog::schema_tables(path.schema)
            .into_iter()
            .map(|e| CrumbOption {
                label: e.table.name.clone(),
                meta: e.node.meta.clone(),
                dot: None,
                selected: *e.table == self.table,
                action: CrumbAction::Table {
                    table: e.table.clone(),
                    vector: e.vector,
                },
            })
            .collect();
        Some(vec![
            Crumb {
                kind: "Connection",
                label: conn.clone(),
                dot: Some(env_color(path.connection.environment)),
                options: connections,
            },
            Crumb {
                kind: "Database",
                label: path.database.label.clone(),
                dot: None,
                options: databases,
            },
            Crumb {
                kind: "Schema",
                label: path.schema.label.clone(),
                dot: None,
                options: schemas,
            },
            Crumb {
                kind: "Table",
                label: self.table.name.clone(),
                dot: None,
                options: tables,
            },
        ])
    }

    /// The path above the title (`CONNECTION / DATABASE / SCHEMA`) and the
    /// table name as the title. Each part opens a list to switch.
    fn render_breadcrumb(&self, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let Some(mut crumbs) = self.crumbs() else {
            // Catalog not loaded yet: the plain qualified name.
            return (
                lab(&self.table.schema).into_any_element(),
                title_text(self.table.name.clone()).into_any_element(),
            );
        };
        let table = crumbs.pop().expect("the table crumb");
        let last = crumbs.len();
        let path = div()
            .flex()
            .items_center()
            .ml(px(-5.))
            .children(crumbs.into_iter().enumerate().map(|(i, crumb)| {
                div()
                    .flex()
                    .items_center()
                    .when(i > 0, |d| d.child(lab("/").px(px(1.))))
                    .child(self.render_crumb(i, crumb, false, cx))
            }))
            .into_any_element();
        let title = div().ml(px(-5.)).child(self.render_crumb(last, table, true, cx)).into_any_element();
        (path, title)
    }

    /// One part of the breadcrumb, small (path) or big (title), with its list.
    fn render_crumb(&self, i: usize, crumb: Crumb, big: bool, cx: &mut Context<Self>) -> AnyElement {
        let popup = Popup::Crumb(i);
        let open = self.popup == Some(popup);
        let label: SharedString = if big { crumb.label.clone().into() } else { crumb.label.to_uppercase().into() };
        div()
            .relative()
            .child(
                div()
                    .id(SharedString::from(format!("crumb-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(if big { 30. } else { 20. }))
                    .px(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if open { c(HOVER) } else { ca(0) })
                    .font_family(mono())
                    .when(big, |d| d.text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)))
                    .when(!big, |d| d.text_size(px(10.5)).text_color(c(SUBTLE)))
                    .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                    .when_some(crumb.dot.filter(|_| !big), |d, dot| d.child(div().size(px(6.)).rounded_full().bg(c(dot))))
                    .child(label)
                    .when(big, |d| d.child(icon(IconName::ChevronDown, 12., DIM)))
                    .tooltip(tip(crumb.kind))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_popup(popup, cx))),
            )
            .when(open, |d| {
                let panel = self
                    .popup_panel(popup, cx)
                    .min_w(px(220.))
                    .child(lab(crumb.kind).px(px(8.)).pt(px(6.)).pb(px(4.)))
                    // Long lists (a schema with dozens of tables) scroll
                    // inside the panel instead of spilling over the grid.
                    .child(div().id(SharedString::from(format!("crumb-{i}-options"))).max_h(px(330.)).overflow_y_scrollbar().children(
                        crumb.options.into_iter().enumerate().map(|(j, o)| {
                            let action = o.action.clone();
                            div()
                                .id(SharedString::from(format!("crumb-{i}-opt-{j}")))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .cursor_pointer()
                                .font_family(mono())
                                .text_size(px(12.))
                                .bg(if o.selected { c(INK) } else { ca(0) })
                                .text_color(c(if o.selected { 0xFFFFFF } else { TEXT }))
                                .when(!o.selected, |d| d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG))))
                                .when_some(o.dot, |d, dot| d.child(div().size(px(7.)).rounded_full().bg(c(dot))))
                                .child(o.label)
                                .child(div().ml_auto().pl(px(16.)).text_size(px(10.5)).text_color(c(if o.selected { FAINT } else { DIM })).child(o.meta))
                                .on_click(cx.listener(move |this, _, window, cx| this.run_crumb(action.clone(), window, cx)))
                        }),
                    ));
                d.child(floating(panel, Anchor::TopLeft))
            })
            .into_any_element()
    }

    fn go(&mut self, route: Route, cx: &mut Context<Self>) {
        self.popup = None;
        cx.emit(DataEvent::Navigate(route));
    }

    fn run_crumb(&mut self, action: CrumbAction, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        match action {
            CrumbAction::Scope {
                connection,
                database,
                schema,
            } => cx.emit(DataEvent::Scope {
                connection,
                database,
                schema,
            }),
            CrumbAction::Table { table, vector: true } => cx.emit(DataEvent::OpenTable { table, vector: true }),
            CrumbAction::Table { table, vector: false } => self.open_table(table, window, cx),
        }
        cx.notify();
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.popup == Some(Popup::Menu);
        let split = self.tabs.split();
        let item = |id: &'static str, ic: IconName, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .w_full()
                .h(px(30.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(c(TEXT))
                .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                .child(icon(ic, 14., SUBTLE))
                .child(label)
        };
        let hint = |k: &'static str| div().ml_auto().pl(px(16.)).text_size(px(11.)).text_color(c(DIM)).child(k);
        let heading = |label: &'static str| div().px(px(10.)).pt(px(6.)).pb(px(4.)).text_size(px(11.)).text_color(c(SUBTLE)).child(label);
        let separator = || div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(c(BORDER));

        div()
            .relative()
            .child(
                chip_btn("more-actions")
                    .when(open, |d| d.bg(c(CHIP_HOVER)))
                    .child(Icon::new(IconName::Ellipsis).size(px(14.)))
                    .tooltip(tip("More actions"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_popup(Popup::Menu, cx))),
            )
            .when(open, |d| {
                let panel = self
                    .popup_panel(Popup::Menu, cx)
                    .w(px(248.))
                    .child(heading("View"))
                    .child(
                        item("menu-details", IconName::PanelRight, "Details panel")
                            .child(div().ml_auto().pl(px(12.)).text_color(c(ACCENT2)).child(if self.inspector_open { "✓" } else { "" }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                this.popup = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        item("menu-split", IconName::Columns2, if split { "Close split view" } else { "Split right" })
                            .child(hint("⌘\\"))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
                    )
                    .child(separator())
                    .child(heading("Open in"))
                    .child(item("menu-console", IconName::SquareTerminal, "SQL console").child(hint("⌘E")).on_click(cx.listener(|this, _, _, cx| this.go(Route::Console, cx))))
                    .child(item("menu-vectors", IconName::ChartScatter, "Vector explorer").on_click(cx.listener(|this, _, _, cx| this.go(Route::Vectors, cx))))
                    .child(item("menu-agents", IconName::Sparkles, "Agent review").on_click(cx.listener(|this, _, _, cx| this.go(Route::Agents, cx))));
                d.child(floating(panel, Anchor::TopRight))
            })
    }

    /// The grid area of the left module: the grid, the drop zone that
    /// splits the view while a tab is dragged, and the row inspector.
    pub(super) fn render_panes(&self, left: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let split = self.is_split();
        let drop_zone = self.dragging_tab && cx.has_active_drag() && !split && self.tabs.left.len() > 1;

        div()
            .id("panes")
            .flex_1()
            .min_h_0()
            .flex()
            .child(div().id("pane-left").relative().h_full().min_w_0().flex().flex_1().child(left))
            .when(drop_zone, |d| {
                d.child(
                    div()
                        .id("drop-right")
                        .w(relative(0.38))
                        .flex_none()
                        .m(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_dashed()
                        .border_color(ca(ACCENT_EDGE))
                        .rounded(px(10.))
                        .bg(ca(ACCENT_WASH))
                        .text_color(c(ACCENT_SOFT))
                        .text_size(px(13.))
                        .child("Drop here to open on the right")
                        .drag_over::<DraggedTab>(|s, _, _, _| s.bg(ca(ACCENT_WASH)))
                        .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.drop_tab(d, Side::Right, window, cx))),
                )
            })
            .when(self.inspector_open && self.data.is_some(), |d| d.child(self.render_inspector(cx)))
            .into_any_element()
    }

    /// The split view: the left module (`left`, the whole data screen), the
    /// gutter, and the right module.
    pub(super) fn render_split(&self, left: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let Some(side) = self.side.clone().filter(|_| self.is_split()) else {
            return module().size_full().child(left).into_any_element();
        };
        let focus = self.tabs.focus;
        let ring = |on: bool| c(if on { CONTROL } else { BORDER });
        div()
            .id("split")
            .size_full()
            .flex()
            .child(
                module()
                    .id("pane-left-module")
                    .w(relative(self.split_pct / 100.))
                    .flex_none()
                    .h_full()
                    .border_color(ring(focus == Side::Left))
                    .child(left)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.focus_side(Side::Left, cx))),
            )
            .child(
                div()
                    .id("gutter")
                    .group("gutter")
                    .w(px(10.))
                    .flex_none()
                    .h_full()
                    .flex()
                    .justify_center()
                    .cursor_col_resize()
                    .child(div().w(px(2.)).my(px(24.)).rounded(px(1.)).group_hover("gutter", |s| s.bg(c(ACCENT))))
                    .tooltip(tip("Drag to resize · double-click to reset"))
                    .on_drag(GutterDrag, |_, _, _, cx| cx.new(|_| GutterGhost))
                    .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                        if e.click_count() == 2 {
                            this.split_pct = SPLIT_DEFAULT;
                            cx.notify();
                        }
                    })),
            )
            .child(
                module()
                    .id("pane-right")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_color(ring(focus == Side::Right))
                    .drag_over::<DraggedTab>(|s, d, _, _| if d.from != Side::Right { s.bg(ca(ACCENT_WASH)) } else { s })
                    .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.drop_tab(d, Side::Right, window, cx)))
                    .child(self.render_right_header(cx))
                    .when(self.tabs.right.len() > 1, |d| d.child(self.render_tab_bar(Side::Right, cx)))
                    .child(self.render_right_tables(cx))
                    .child(div().flex_1().min_h_0().child(side))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.focus_side(Side::Right, cx))),
            )
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<GutterDrag>, _, cx| {
                let b = e.bounds;
                if b.size.width > px(0.) {
                    let pct = (e.event.position.x - b.left()) / b.size.width * 100.;
                    this.split_pct = pct.clamp(25., 75.);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// Show `table` on the right, in place of the right pane's table.
    fn replace_right(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.replace_right(table);
        self.sync_tabs(window, cx);
    }

    /// The right module's header: where its table is, the table, and the
    /// channel picker, follow, swap and close.
    fn render_right_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let right = self.tabs.right_active.clone();
        let path = right.as_ref().and_then(|t| catalog::locate(&self.catalog, t));
        let (env, place, read_only) = match &path {
            Some(p) => (
                env_color(p.connection.environment),
                format!("{} / {} / {}", p.connection.name(), p.database.label, p.schema.label),
                p.connection.read_only(),
            ),
            None => (FAINT, right.as_ref().map(|t| t.schema.clone()).unwrap_or_default(), false),
        };
        let here = path.as_ref().map(|p| p.connection.name().to_string());
        let count = self.side.as_ref().map(|s| s.read(cx).count_label()).unwrap_or_default();
        let linkable = right.as_ref().is_some_and(|r| self.link(r).is_some());
        let channels: Vec<AnyElement> = catalog::connections(&self.catalog)
            .iter()
            .map(|conn| {
                let name = conn.name().to_string();
                let on = here.as_deref() == Some(name.as_str());
                let first = first_table_of(&self.catalog, &name);
                div()
                    .id(SharedString::from(format!("right-channel-{name}")))
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(13.))
                    .cursor_pointer()
                    .font_family(mono())
                    .text_size(px(10.5))
                    .bg(if on { c(SEG_ON) } else { ca(0) })
                    .text_color(c(if on { 0xFFFFFF } else { MUTED }))
                    .when(!on, |d| d.hover(|s| s.text_color(c(STRONG))))
                    .child(led(env_color(conn.environment), 6.))
                    .child(name.to_uppercase())
                    .when_some(first.filter(|_| !on), |d, table| {
                        d.on_click(cx.listener(move |this, _, window, cx| this.replace_right(table.clone(), window, cx)))
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(14.))
            .px(px(18.))
            .pt(px(16.))
            .pb(px(12.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(led(env, 7.))
                            .child(lab(place).truncate())
                            .when(read_only, |d| d.child(icon(IconName::Lock, 11., SUBTLE))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(10.))
                            .child(title_text(right.map(|t| t.name).unwrap_or_default()).px_0())
                            .child(div().pb(px(4.)).child(mono_text(count, 11., SUBTLE))),
                    ),
            )
            .child(div().ml_auto())
            .when(linkable, |d| {
                let on = self.follow;
                d.child(
                    div()
                        .id("follow")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(16.))
                        .cursor_pointer()
                        .bg(if on { ca(ACCENT_WASH) } else { c(WELL) })
                        .text_color(c(if on { ACCENT_SOFT } else { MUTED }))
                        .font_family(mono())
                        .text_size(px(10.5))
                        .hover(|s| s.text_color(c(STRONG)))
                        .child(Icon::new(IconName::Link).size(px(12.)))
                        .child("FOLLOW")
                        .tooltip(tip("Filter by the row selected in the left pane"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.follow = !this.follow;
                            this.sync_side(cx);
                            cx.notify();
                        })),
                )
            })
            .child(seg_group().children(channels))
            .child(
                icon_btn("swap-panes", IconName::ArrowLeftRight)
                    .size(px(32.))
                    .tooltip(tip("Swap panes"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tabs.swap();
                        this.sync_tabs(window, cx);
                    })),
            )
            .child(
                icon_btn("close-pane", IconName::X)
                    .size(px(32.))
                    .tooltip(tip("Close split  ⌘\\"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
            )
    }

    /// The right table's schema, one chip per table.
    fn render_right_tables(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let right = self.tabs.right_active.clone();
        let tables: Vec<(TableRef, bool)> = right
            .as_ref()
            .and_then(|t| catalog::locate(&self.catalog, t))
            .map(|p| catalog::schema_tables(p.schema).into_iter().map(|e| (e.table.clone(), e.vector)).collect())
            .unwrap_or_default();
        div()
            .id("right-tables")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .px(px(14.))
            .py(px(8.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .overflow_x_scroll()
            .children(tables.into_iter().filter(|(_, vector)| !vector).map(|(table, _)| {
                let on = right.as_ref() == Some(&table);
                let left = table == self.tabs.left_active;
                div()
                    .id(SharedString::from(format!("right-table-{}", table.name)))
                    .flex_none()
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(13.))
                    .font_family(mono())
                    .text_size(px(11.5))
                    .bg(if on { c(SEG_ON) } else { ca(0) })
                    .text_color(c(if on { 0xFFFFFF } else if left { FAINT } else { MUTED }))
                    .child(table.name.clone())
                    .when(left, |d| d.tooltip(tip("Open on the left")))
                    .when(!on && !left, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c(WELL)).text_color(c(STRONG)))
                            .on_click(cx.listener(move |this, _, window, cx| this.replace_right(table.clone(), window, cx)))
                    })
            }))
    }
}

/// The first table of connection `name`: first database, `public` schema
/// when there is one.
fn first_table_of(nodes: &[strata_core::catalog::CatalogNode], name: &str) -> Option<TableRef> {
    let connections = catalog::connections(nodes);
    let conn = connections.iter().find(|c| c.name() == name)?;
    let database = conn.databases().into_iter().next()?;
    let schemas = catalog::schemas(database);
    let schema = schemas.iter().find(|s| s.label == "public").or(schemas.first())?;
    catalog::schema_tables(schema).into_iter().find(|e| !e.vector).map(|e| e.table.clone())
}

/// `panel` floating below its anchor, painted above the rest of the screen.
fn floating(panel: Div, corner: Anchor) -> impl IntoElement {
    let holder = div().absolute().top(px(32.));
    let holder = if corner == Anchor::TopRight { holder.right_0() } else { holder.left_0() };
    holder.child(deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(1))
}

/// A 24px icon button of a tab bar; `on` keeps it lit.
fn pane_icon_btn(id: &'static str, ic: IconName, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .self_center()
        .size(px(24.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .bg(if on { c(CHIP_HOVER) } else { ca(0) })
        .text_color(c(if on { STRONG } else { SUBTLE }))
        .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
        .child(Icon::new(ic).size(px(14.)))
}

/// The 18px move / close buttons inside a tab.
fn tab_btn(id: SharedString, ic: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(c(SUBTLE))
        .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
        .child(Icon::new(ic).size(px(12.)))
}

/// A 30px outlined square button of the header.
fn chip_btn(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(c(LINE))
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(c(CELL))
        .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
}

/// The table name as the header's title, before the catalog is loaded.
fn title_text(name: String) -> Div {
    div().px(px(5.)).font_family(mono()).text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(name)
}
