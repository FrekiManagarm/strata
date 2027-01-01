//! The data screen's navigation: tab bars, the breadcrumb with its
//! pickers, the actions menu, and the split layout: two panes side by side
//! with a resizable gutter, the right one with its own connection and table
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
use crate::backend;
use crate::ui::*;
use strata_core::catalog;
use strata_core::table::TableRef;

/// A floating panel of the data screen. At most one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    /// The picker of breadcrumb segment `n` (connection, database, schema, table).
    Crumb(usize),
    /// The right pane's pickers.
    RightConnection,
    RightTable,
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
            .px(px(10.))
            .py(px(5.))
            .rounded(px(8.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(LINE))
            .shadow_md()
            .text_size(px(12.5))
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
    /// Show the table in the right pane.
    Right(TableRef),
}

/// One breadcrumb segment.
struct Crumb {
    kind: &'static str,
    label: String,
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
        popover()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if this.popup == Some(popup) {
                    this.popup = None;
                    this.popup_closed = Some((popup, Instant::now()));
                    cx.notify();
                }
            }))
    }

    // ------------------------------------------------------------ rendering

    /// The tabs of a pane, the active one on a soft fill.
    pub(super) fn render_tab_bar(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(SharedString::from(format!("tabbar-{side:?}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(42.))
            .px(px(GAP))
            .pt(px(4.))
            .rounded_t(px(PANE_CORNER))
            .drag_over::<DraggedTab>(move |s, d, _, _| if d.from != side { s.bg(ca(ACCENT_WASH)) } else { s })
            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.drop_tab(d, side, window, cx)))
            .child(
                div()
                    .id(SharedString::from(format!("tabs-{side:?}")))
                    .flex()
                    .min_w_0()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(self.tabs.tabs(side).iter().map(|t| self.render_tab(side, t, cx))),
            )
            .child(
                div().flex_1().flex().items_center().when(side == Side::Left, |d| {
                    d.child(
                        row_icon_btn("open-a-table", IconName::Plus, false)
                            .size(px(24.))
                            .tooltip(tip("Open a table  ⌘K"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DataEvent::OpenPalette))),
                    )
                }),
            )
            .into_any_element()
    }

    fn render_tab(&self, side: Side, table: &TableRef, cx: &mut Context<Self>) -> AnyElement {
        let split = self.tabs.split();
        let active = self.tabs.active(side) == Some(table);
        let focused = active && (!split || self.tabs.focus == side);
        let can_move = side == Side::Right || self.tabs.left.len() > 1;
        // The same table name can be open from two servers.
        let several = [Side::Left, Side::Right]
            .into_iter()
            .flat_map(|s| self.tabs.tabs(s))
            .any(|t| t.connection != table.connection);
        let env = several
            .then(|| catalog::connections(&self.catalog).iter().find(|e| e.name() == table.connection).map(|e| env_color(e.environment)))
            .flatten();
        let drafts = side == Side::Left && self.has_drafts(table);
        let key = format!("{side:?}-{}.{}.{}", table.connection, table.schema, table.name);
        let group = SharedString::from(format!("tab-{key}"));
        let weak = cx.entity().downgrade();
        let dragged = DraggedTab {
            table: table.clone(),
            from: side,
        };
        let (pick, close, moved) = (table.clone(), table.clone(), table.clone());
        let shown_on_hover = |el: Stateful<Div>| el.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.));
        div()
            .id(SharedString::from(format!("tab-{key}")))
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .h(px(30.))
            .pl(px(11.))
            .pr(px(5.))
            .rounded(px(9.))
            .cursor_pointer()
            .text_size(px(12.5))
            .text_color(c(if focused { STRONG } else { MUTED }))
            .map(|d| {
                if active {
                    d.bg(c(WELL)).font_weight(FontWeight::MEDIUM)
                } else {
                    d.hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                }
            })
            .child(match env {
                Some(color) => led(color, 7.).into_any_element(),
                None => icon(IconName::Table2, 13., if focused { MUTED } else { DIM }).into_any_element(),
            })
            .child(table.name.clone())
            .when(drafts, |d| d.child(led(ACCENT, 6.)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(can_move, |d| {
                        let (ic, label) = match side {
                            Side::Left => (IconName::ArrowRight, "Move to the right pane"),
                            Side::Right => (IconName::ArrowLeft, "Move to the left pane"),
                        };
                        d.child(
                            shown_on_hover(tab_btn(SharedString::from(format!("tab-move-{key}")), ic))
                                .tooltip(tip(label))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.move_tab(side.other(), &moved, window, cx);
                                })),
                        )
                    })
                    .child(
                        shown_on_hover(tab_btn(SharedString::from(format!("tab-close-{key}")), IconName::X))
                            .tooltip(tip("Close"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(side, &close, window, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.pick_tab(side, &pick, window, cx)))
            .on_drag(dragged, move |d, _, _, cx| {
                let _ = weak.update(cx, |v, cx| {
                    v.dragging_tab = true;
                    cx.notify();
                });
                cx.new(|_| TabGhost(d.table.name.clone().into()))
            })
            .into_any_element()
    }

    /// The header: where the table lives and its name, its size, then
    /// refresh, split, the details panel and the actions menu.
    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let about = self
            .data
            .as_ref()
            .map(|d| format!("{} rows, {}", super::thousands(d.stats.row_estimate), super::bytes(d.stats.size_bytes)))
            .unwrap_or_default();
        let spinning = self.loading && !cx.reduce_motion();
        let refresh_icon = Icon::new(IconName::RefreshCw).size(px(15.));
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
        let split = self.tabs.split();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(BAR_H))
            .pl(px(PAD - 6.))
            .pr(px(10.))
            // In a narrow pane (split view) the row count gives way first,
            // then the path; the table's name always shows.
            .child(self.render_breadcrumb(cx))
            .child(text(about, 12.5, SUBTLE).min_w_0().flex_shrink(20.).truncate())
            .children(self.read_only().map(|r| {
                tag(r.label(), MUTED)
                    .id("read-only-badge")
                    .test_support()
            }))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .when(self.can_insert(), |d| {
                        d.child(
                            icon_btn("insert-row", IconName::Plus)
                                .test_support()
                                .tooltip(tip("New row  ⌘I"))
                                .on_click(cx.listener(|this, _, window, cx| this.insert_row(window, cx))),
                        )
                    })
                    .child(
                        icon_box("refresh", false)
                            .child(refresh_icon)
                            .tooltip(tip("Refresh"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload(cx);
                                if let Some(side) = &this.side {
                                    side.update(cx, |s, cx| s.reload(cx));
                                }
                            })),
                    )
                    .child(
                        icon_toggle("split", IconName::Columns2, split)
                            .tooltip(tip(if split { "Close the split view  ⌘\\" } else { "Split right  ⌘\\" }))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
                    )
                    .child(
                        icon_toggle("details", IconName::PanelRight, self.inspector_open)
                            .tooltip(tip(if self.inspector_open { "Hide row details  Esc" } else { "Show row details" }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            })),
                    )
                    .child(self.render_menu(cx)),
            )
    }

    /// The connections, as picker entries. `action` says what one does, or
    /// `None` when it has nothing to open.
    fn connection_options(&self, current: &str, action: impl Fn(&str) -> Option<CrumbAction>) -> Vec<CrumbOption> {
        catalog::connections(&self.catalog)
            .into_iter()
            .filter_map(|conn| {
                Some(CrumbOption {
                    label: conn.name().to_string(),
                    meta: conn.environment.label().to_string(),
                    dot: Some(env_color(conn.environment)),
                    selected: conn.name() == current,
                    action: action(conn.name())?,
                })
            })
            .collect()
    }

    fn crumbs(&self) -> Option<Vec<Crumb>> {
        let path = catalog::locate(&self.catalog, &self.table)?;
        let conn = path.connection.name().to_string();
        let db_id = path.database.id.clone();
        let connections = self.connection_options(&conn, |name| {
            Some(CrumbAction::Scope {
                connection: name.to_string(),
                database: None,
                schema: None,
            })
        });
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
            .map(|s| CrumbOption {
                label: s.label.clone(),
                meta: plural(catalog::schema_tables(s).len(), "table"),
                dot: None,
                selected: s.id == path.schema.id,
                action: CrumbAction::Scope {
                    connection: conn.clone(),
                    database: Some(db_id.clone()),
                    schema: Some(s.id.clone()),
                },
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
        let crumb = |kind, label: &str, options| Crumb {
            kind,
            label: label.to_string(),
            options,
        };
        Some(vec![
            crumb("Connection", &conn, connections),
            crumb("Database", &path.database.label, databases),
            crumb("Schema", &path.schema.label, schemas),
            crumb("Table", &self.table.name, tables),
        ])
    }

    /// `connection / database / schema / table`. Each part opens a list to
    /// switch.
    fn render_breadcrumb(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(crumbs) = self.crumbs() else {
            // Catalog not loaded yet: the plain name.
            return heading(self.table.name.clone(), 13.5).px(px(6.)).into_any_element();
        };
        let last = crumbs.len() - 1;
        let popups: Vec<Popup> = (0..=last).map(Popup::Crumb).collect();
        self.render_path(popups, crumbs, cx)
    }

    /// Crumbs with a slash between them, the last one the pane's title. The
    /// path gives way first when the pane is narrow: the title always shows.
    fn render_path(&self, popups: Vec<Popup>, mut crumbs: Vec<Crumb>, cx: &mut Context<Self>) -> AnyElement {
        let slash = || text("/", 12.5, GONE).flex_none();
        let title = crumbs.pop().expect("the table crumb");
        let title_popup = popups[crumbs.len()];
        div()
            .flex()
            .items_center()
            .min_w_0()
            .child(
                div().flex().items_center().min_w_0().overflow_hidden().children(
                    crumbs
                        .into_iter()
                        .zip(popups)
                        .map(|(crumb, popup)| {
                            div().flex().min_w(px(34.)).items_center().child(self.render_crumb(popup, crumb, false, cx)).child(slash())
                        }),
                ),
            )
            .child(div().flex_none().child(self.render_crumb(title_popup, title, true, cx)))
            .into_any_element()
    }

    /// One part of a path, with its list. The last one is the title.
    fn render_crumb(&self, popup: Popup, crumb: Crumb, title: bool, cx: &mut Context<Self>) -> AnyElement {
        let open = self.popup == Some(popup);
        let id = format!("{popup:?}");
        div()
            .relative()
            .min_w_0()
            .child(
                div()
                    .id(SharedString::from(format!("crumb-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(26.))
                    .px(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(open, |d| d.bg(c(HOVER)))
                    .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                    .map(|d| {
                        if title {
                            d.text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG))
                        } else {
                            d.text_size(px(12.5)).text_color(c(SUBTLE))
                        }
                    })
                    .child(div().min_w_0().truncate().child(crumb.label))
                    .when(title, |d| d.child(icon(IconName::ChevronDown, 12., DIM)))
                    .tooltip(tip(crumb.kind))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_popup(popup, cx))),
            )
            .when(open, |d| {
                let panel = self
                    .popup_panel(popup, cx)
                    .min_w(px(220.))
                    .child(lab(crumb.kind).px(px(8.)).pt(px(5.)).pb(px(4.)))
                    // Long lists (a schema with dozens of tables) scroll
                    // inside the panel instead of spilling over the grid.
                    .child(div().id(SharedString::from(format!("crumb-{id}-options"))).max_h(px(330.)).overflow_y_scrollbar().children(
                        crumb.options.into_iter().enumerate().map(|(j, o)| {
                            let action = o.action.clone();
                            menu_row(SharedString::from(format!("crumb-{id}-opt-{j}")), o.selected)
                                .when_some(o.dot, |d, dot| d.child(led(dot, 7.)))
                                .child(o.label)
                                .child(div().ml_auto().pl(px(16.)).text_size(px(11.5)).text_color(c(DIM)).child(o.meta))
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
            CrumbAction::Right(table) => self.replace_right(table, window, cx),
        }
        cx.notify();
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.popup == Some(Popup::Menu);
        let item = |id: &'static str, ic: IconName, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(9.))
                .w_full()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(c(TEXT))
                .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                .child(icon(ic, 14., SUBTLE))
                .child(label)
        };
        let hint = |k: &'static str| kbd(k).ml_auto().pl(px(16.));
        let filtered = !self.column_filters.is_empty() || !self.custom_where.is_empty();

        div()
            .relative()
            .child(
                icon_toggle("more-actions", IconName::Ellipsis, open)
                    .tooltip(tip("More actions"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_popup(Popup::Menu, cx))),
            )
            .when(open, |d| {
                let panel = self
                    .popup_panel(Popup::Menu, cx)
                    .w(px(224.))
                    .child(item("menu-console", IconName::SquareTerminal, "Open the SQL console").child(hint("⌘E")).on_click(cx.listener(|this, _, _, cx| this.go(Route::Console, cx))))
                    .when(backend::get(cx).explores_vectors(), |d| {
                        d.child(item("menu-vectors", IconName::ChartScatter, "Explore vectors").on_click(cx.listener(|this, _, _, cx| this.go(Route::Vectors, cx))))
                    })
                    .child(item("menu-agents", IconName::Bot, "Review agent changes").on_click(cx.listener(|this, _, _, cx| this.go(Route::Agents, cx))))
                    .when(filtered, |d| {
                        d.child(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(c(BORDER))).child(
                            item("menu-clear", IconName::Funnel, "Clear filters").on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx))),
                        )
                    });
                d.child(floating(panel, Anchor::TopRight))
            })
    }

    /// The grid area of the left pane: the grid, and the drop zone that
    /// splits the view while a tab is dragged.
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
                        .m(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_dashed()
                        .border_color(ca(ACCENT_EDGE))
                        .rounded(px(12.))
                        .bg(ca(ACCENT_WASH))
                        .text_color(c(ACCENT_SOFT))
                        .text_size(px(13.))
                        .child("Drop here to open on the right")
                        .drag_over::<DraggedTab>(|s, _, _, _| s.bg(ca(ACCENT_WASH)))
                        .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.drop_tab(d, Side::Right, window, cx))),
                )
            })
            .into_any_element()
    }

    /// The split view: the left pane (`left`, the whole data screen), the
    /// gutter, and the right pane.
    pub(super) fn render_split(&self, left: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let Some(side) = self.side.clone().filter(|_| self.is_split()) else {
            return div().size_full().child(left).into_any_element();
        };
        div()
            .id("split")
            .size_full()
            .flex()
            .child(
                div()
                    .id("pane-left-half")
                    .w(relative(self.split_pct / 100.))
                    .flex_none()
                    .h_full()
                    .child(left)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.focus_side(Side::Left, cx))),
            )
            .child(
                // The gap between the panes; a grip shows under the pointer.
                div().relative().w(px(GAP)).flex_none().h_full().child(
                    div()
                        .id("gutter")
                        .group("gutter")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(px(GAP))
                        .flex()
                        .items_center()
                        .justify_center()
                        .occlude()
                        .cursor_col_resize()
                        .child(div().w(px(4.)).h(px(44.)).rounded_full().bg(c(CONTROL)).group_hover("gutter", |s| s.bg(c(ACCENT))))
                        .tooltip(tip("Drag to resize, double-click to reset"))
                        .on_drag(GutterDrag, |_, _, _, cx| cx.new(|_| GutterGhost))
                        .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                            if e.click_count() == 2 {
                                this.split_pct = SPLIT_DEFAULT;
                                cx.notify();
                            }
                        })),
                ),
            )
            .child(
                pane()
                    .id("pane-right")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .drag_over::<DraggedTab>(|s, d, _, _| if d.from != Side::Right { s.bg(ca(ACCENT_WASH)) } else { s })
                    .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.drop_tab(d, Side::Right, window, cx)))
                    .child(self.render_tab_bar(Side::Right, cx))
                    .child(self.render_right_header(cx))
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

    /// The right pane's header: its connection and table, each with a list
    /// to switch, then follow, swap and close.
    fn render_right_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let right = self.tabs.right_active.clone();
        let path = right.as_ref().and_then(|t| catalog::locate(&self.catalog, t));
        let read_only = path.as_ref().is_some_and(|p| p.connection.read_only());
        let crumbs = path.as_ref().map(|p| {
            let here = p.connection.name();
            let connections = self.connection_options(here, |name| first_table_of(&self.catalog, name).map(CrumbAction::Right));
            let tables = catalog::schema_tables(p.schema)
                .into_iter()
                // The left pane's table is already on screen.
                .filter(|e| !e.vector && *e.table != self.tabs.left_active)
                .map(|e| CrumbOption {
                    label: e.table.name.clone(),
                    meta: e.node.meta.clone(),
                    dot: None,
                    selected: right.as_ref() == Some(e.table),
                    action: CrumbAction::Right(e.table.clone()),
                })
                .collect();
            vec![
                Crumb {
                    kind: "Connection",
                    label: here.to_string(),
                    options: connections,
                },
                Crumb {
                    kind: "Table",
                    label: right.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
                    options: tables,
                },
            ]
        });
        let title = match crumbs {
            Some(crumbs) => self.render_path(vec![Popup::RightConnection, Popup::RightTable], crumbs, cx),
            None => heading(right.as_ref().map(|t| t.name.clone()).unwrap_or_default(), 13.5).px(px(6.)).into_any_element(),
        };
        let count = self.side.as_ref().map(|s| s.read(cx).count_label()).unwrap_or_default();
        let linkable = right.as_ref().is_some_and(|r| self.link(r).is_some());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(BAR_H))
            .pl(px(PAD - 6.))
            .pr(px(10.))
            .child(title)
            .child(text(count, 12.5, SUBTLE).min_w_0().truncate())
            .when(read_only, |d| d.child(icon(IconName::Lock, 12., SUBTLE)))
            .child(div().flex_1())
            .when(linkable, |d| {
                let on = self.follow;
                d.child(
                    seg_box("follow", false)
                        .h(px(26.))
                        .border_color(if on { ca(ACCENT_EDGE) } else { c(LINE) })
                        .when(on, |d| d.bg(ca(ACCENT_WASH)).text_color(c(ACCENT_SOFT)))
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
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(
                        icon_btn("swap-panes", IconName::ArrowLeftRight)
                            .tooltip(tip("Swap panes"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tabs.swap();
                                this.sync_tabs(window, cx);
                            })),
                    )
                    .child(
                        icon_btn("close-pane", IconName::X)
                            .tooltip(tip("Close the split view  ⌘\\"))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
                    ),
            )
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
    let holder = div().absolute().top(px(30.));
    let holder = if corner == Anchor::TopRight { holder.right_0() } else { holder.left_0() };
    holder.child(deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(appear(panel, "popover"))).with_priority(1))
}

/// The 18px move / close buttons inside a tab.
fn tab_btn(id: SharedString, ic: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(c(SUBTLE))
        .hover(|s| s.bg(c(LINE)).text_color(c(STRONG)))
        .child(Icon::new(ic).size(px(12.)))
}
