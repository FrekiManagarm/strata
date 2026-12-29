//! ⌘K command palette: jump to a table or column, run an action or a recent
//! query. Items are built when the palette opens, from the catalog and the
//! query history; picking one emits a [`PaletteAction`] for the workspace.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::backend;
use strata_core::catalog::{self, CatalogNode};
use strata_core::table::TableRef;
use crate::ui::*;

/// What picking an item asks the workspace to do.
#[derive(Clone, Debug)]
pub enum PaletteAction {
    OpenTable { table: TableRef, vector: bool },
    Navigate(Route),
    NewConnection,
    /// Load this SQL in the console and run it.
    RunQuery(String),
    RefreshSchema,
    Switchboard,
    RecentContexts,
}

pub enum PaletteEvent {
    Run(PaletteAction),
    Dismiss,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Tables,
    Columns,
    Actions,
    Recent,
}

impl Group {
    const ORDER: [Group; 4] = [Group::Tables, Group::Columns, Group::Actions, Group::Recent];

    fn label(self) -> &'static str {
        match self {
            Group::Tables => "Tables",
            Group::Columns => "Columns",
            Group::Actions => "Actions",
            Group::Recent => "Recent",
        }
    }
}

struct Item {
    group: Group,
    label: String,
    hint: String,
    icon: IconName,
    /// Label in the mono font (table and column names).
    mono: bool,
    shortcut: &'static str,
    action: PaletteAction,
}

pub struct CommandPalette {
    query: Entity<InputState>,
    items: Vec<Item>,
    /// Highlighted row among the visible items.
    index: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl CommandPalette {
    pub fn new(catalog: &[CatalogNode], pending_agents: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search tables, columns and commands"));
        let subscriptions = vec![cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => this.index = 0,
                InputEvent::PressEnter { .. } => this.pick_highlighted(cx),
                _ => {}
            }
            cx.notify();
        })];
        query.update(cx, |s, cx| s.focus(window, cx));

        let mut items = static_items(catalog, pending_agents);
        // Recent queries arrive from the backend.
        backend::spawn(cx, |b| b.query_history(), |this: &mut Self, history, cx| {
            this.items.extend(history.into_iter().filter(|h| h.sql.trim_start().to_uppercase().starts_with("SELECT ")).map(
                |h| Item {
                    group: Group::Recent,
                    label: h.title,
                    hint: h.detail.split(" · ").next().unwrap_or_default().to_string(),
                    icon: IconName::Clock,
                    mono: false,
                    shortcut: "",
                    action: PaletteAction::RunQuery(h.sql),
                },
            ));
            cx.notify();
        });
        items.sort_by_key(|i| Group::ORDER.iter().position(|g| *g == i.group));

        Self {
            query,
            items,
            index: 0,
            _subscriptions: subscriptions,
        }
    }

    /// Items matching the query, in display order. Columns only show up
    /// once the user types something.
    fn visible(&self, cx: &App) -> Vec<&Item> {
        let q = self.query.read(cx).value().trim().to_lowercase();
        Group::ORDER
            .iter()
            .flat_map(|g| self.items.iter().filter(move |i| i.group == *g))
            .filter(|i| {
                if q.is_empty() {
                    i.group != Group::Columns
                } else {
                    format!("{} {}", i.label, i.hint).to_lowercase().contains(&q)
                }
            })
            .collect()
    }

    fn pick_highlighted(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible(cx);
        if let Some(item) = visible.get(self.index.min(visible.len().saturating_sub(1))) {
            cx.emit(PaletteEvent::Run(item.action.clone()));
        }
    }

    /// Arrow keys move the highlight (caught before the input sees them).
    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let count = self.visible(cx).len();
        match event.keystroke.key.as_str() {
            "down" => self.index = (self.index + 1).min(count.saturating_sub(1)),
            "up" => self.index = self.index.saturating_sub(1),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// Tables and columns from the catalog, plus the fixed actions.
fn static_items(catalog_nodes: &[CatalogNode], pending_agents: usize) -> Vec<Item> {
    let mut items = vec![];
    for t in catalog::tables(catalog_nodes) {
        items.push(Item {
            group: Group::Tables,
            label: t.table.name.clone(),
            hint: if t.node.meta.is_empty() {
                t.table.schema.clone()
            } else {
                format!("{}, {} rows", t.table.schema, t.node.meta)
            },
            icon: if t.vector { IconName::ChartScatter } else { IconName::Table2 },
            mono: true,
            shortcut: "",
            action: PaletteAction::OpenTable {
                table: t.table.clone(),
                vector: t.vector,
            },
        });
    }
    for col in catalog::columns(catalog_nodes) {
        items.push(Item {
            group: Group::Columns,
            label: format!("{}.{}", col.table.name, col.node.label),
            hint: col.node.meta.clone(),
            icon: IconName::Columns3,
            mono: true,
            shortcut: "",
            action: PaletteAction::OpenTable {
                table: col.table.clone(),
                vector: false,
            },
        });
    }
    let action = |label: &str, hint: String, icon, shortcut, action| Item {
        group: Group::Actions,
        label: label.into(),
        hint,
        icon,
        mono: false,
        shortcut,
        action,
    };
    items.extend([
        action("Open the SQL console", String::new(), IconName::SquareTerminal, "⌘E", PaletteAction::Navigate(Route::Console)),
        action("New connection", String::new(), IconName::Plus, "⌘N", PaletteAction::NewConnection),
        action("Review agent changes", format!("{pending_agents} to review"), IconName::Bot, "", PaletteAction::Navigate(Route::Agents)),
        action("All connections", String::new(), IconName::LayoutGrid, "⌘O", PaletteAction::Switchboard),
        action("Recent places", String::new(), IconName::Clock, "⌃Tab", PaletteAction::RecentContexts),
        action("Reload the schema", String::new(), IconName::RefreshCw, "", PaletteAction::RefreshSchema),
    ]);
    items
}

impl Render for CommandPalette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query.read(cx).value();
        let visible = self.visible(cx);
        let highlighted = self.index.min(visible.len().saturating_sub(1));

        let mut rows: Vec<AnyElement> = vec![];
        let mut n = 0;
        for group in Group::ORDER {
            let in_group: Vec<&&Item> = visible.iter().filter(|i| i.group == group).collect();
            if in_group.is_empty() {
                continue;
            }
            rows.push(
                div()
                    .px(px(10.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .child(lab(group.label()))
                    .into_any_element(),
            );
            for item in in_group {
                let on = n == highlighted;
                let action = item.action.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("pal-{n}")))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .w_full()
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .bg(if on { c(ITEM_SEL) } else { ca(0) })
                        .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                        .child(icon(item.icon.clone(), 14., if on { TEXT } else { SUBTLE }))
                        .child(
                            div()
                                .flex_none()
                                .when(item.mono, |d| d.font_family(mono()).text_size(px(12.5)))
                                .when(!item.mono, |d| d.text_size(px(13.)))
                                .text_color(c(STRONG))
                                .child(item.label.clone()),
                        )
                        .child(text(item.hint.clone(), 12., SUBTLE).min_w_0().truncate())
                        .child(kbd(item.shortcut).ml_auto())
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(PaletteEvent::Run(action.clone()))))
                        .into_any_element(),
                );
                n += 1;
            }
        }
        let empty = visible.is_empty();

        backdrop("palette-backdrop", 0x99)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.))
            .px(px(24.))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .child(
                div()
                    .id("palette")
                    .w_full()
                    .max_w(px(620.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(ca(0x17171A1F))
                    .bg(c(MODAL))
                    .shadow_2xl()
                    .overflow_hidden()
                    .capture_key_down(cx.listener(Self::on_key))
                    // Clicks inside the card must not reach the backdrop.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .h(px(48.))
                            .border_b_1()
                            .border_color(c(BORDER))
                            .child(icon(IconName::Search, 15., SUBTLE))
                            .child(div().flex_1().child(Input::new(&self.query).appearance(false).text_size(px(15.))))
                            ,
                    )
                    .child(
                        div()
                            .id("palette-results")
                            .max_h(px(420.))
                            .overflow_y_scrollbar()
                            .p(px(6.))
                            .children(rows)
                            .when(empty, |d| {
                                d.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(28.))
                                        .flex()
                                        .justify_center()
                                        .text_color(c(SUBTLE))
                                        .child(format!("Nothing matches “{query}”.")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(14.))
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c(DIVIDER))
                            .bg(c(SHEET))
                            .text_size(px(11.5))
                            .text_color(c(SUBTLE))
                            .child("↑↓ to move")
                            .child("↵ to open")
                            .child("Esc to close"),
                    ),
            )
    }
}
