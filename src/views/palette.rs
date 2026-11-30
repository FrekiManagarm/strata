//! ⌘K command palette.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::{PaletteState, StrataApp, View};
use crate::theme::*;
use crate::ui::*;

struct Item {
    group: &'static str,
    label: &'static str,
    hint: &'static str,
    icon: &'static str,
    icon_color: u32,
    mono: bool,
    kbd: &'static str,
}

const fn it(group: &'static str, label: &'static str, hint: &'static str, icon: &'static str, icon_color: u32, mono: bool, kbd: &'static str) -> Item {
    Item { group, label, hint, icon, icon_color, mono, kbd }
}

const ITEMS: [Item; 16] = [
    it("Tables", "users", "1.2M rows · public", "T", MUTED, true, ""),
    it("Tables", "orders", "4.8M rows · public", "T", MUTED, true, ""),
    it("Tables", "invoices", "3.1M rows · public", "T", MUTED, true, ""),
    it("Tables", "sessions", "18M rows · public", "T", MUTED, true, ""),
    it("Tables", "documents", "12,480 rows · vectors", "T", PURPLE, true, ""),
    it("Columns", "users.email", "text · unique", "C", ACCENT2, true, ""),
    it("Columns", "users.last_seen_at", "timestamptz · indexed", "C", ACCENT2, true, ""),
    it("Columns", "orders.user_id", "int8 → users.id", "C", ACCENT2, true, ""),
    it("Columns", "sessions.user_agent", "text", "C", ACCENT2, true, ""),
    it("Actions", "New SQL query", "Console", "›", SUBTLE, false, "⌘N"),
    it("Actions", "New connection", "Connections", "+", SUBTLE, false, ""),
    it("Actions", "Agent review", "3 pending", "›", SUBTLE, false, ""),
    it("Actions", "Refresh schema", "localhost", "↻", SUBTLE, false, "⌘R"),
    it("Actions", "Switch to light theme", "Appearance", "◐", SUBTLE, false, ""),
    it("Recent", "MRR by month", "2 min ago", "⌁", SUBTLE, false, ""),
    it("Recent", "Inactive paying accounts", "1 h ago", "⌁", SUBTLE, false, ""),
];

const GROUPS: [&str; 4] = ["Tables", "Columns", "Actions", "Recent"];

/// Items matching the query, in display order.
fn hits(q: &str) -> Vec<&'static Item> {
    let q = q.trim().to_lowercase();
    GROUPS
        .iter()
        .flat_map(|g| ITEMS.iter().filter(move |i| i.group == *g))
        .filter(|i| {
            if q.is_empty() {
                i.group != "Columns"
            } else {
                format!("{} {}", i.label, i.hint).to_lowercase().contains(&q)
            }
        })
        .collect()
}

impl StrataApp {
    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Table, column, action…")
                .default_value("us")
        });
        let subs = vec![cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Change => {
                    if let Some(p) = this.palette.as_mut() {
                        p.index = 0;
                    }
                }
                InputEvent::PressEnter { .. } => this.palette_open_selected(window, cx),
                _ => {}
            }
            cx.notify();
        })];
        query.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(PaletteState { query, index: 0, _subs: subs });
        cx.notify();
    }

    fn palette_open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let list = hits(&p.query.read(cx).value());
        let Some(item) = list.get(p.index.min(list.len().saturating_sub(1))) else { return };
        self.palette_run(item.label, window, cx);
    }

    fn palette_run(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        match label {
            "documents" => self.view = View::Vectors,
            "New SQL query" | "MRR by month" | "Inactive paying accounts" => {
                self.view = View::Console;
                let preset = match label {
                    "MRR by month" => Some(0),
                    "Inactive paying accounts" => Some(1),
                    _ => None,
                };
                if let Some(i) = preset {
                    let p = &crate::data::PRESETS[i];
                    self.console.editor.update(cx, |e, cx| e.set_value(p.sql, window, cx));
                    self.console.hist = p.id;
                    self.run_query(cx);
                }
            }
            "New connection" => self.open_connection(window, cx),
            "Agent review" => self.view = View::Agents,
            "Switch to light theme" | "Refresh schema" => {}
            _ => self.view = View::Data,
        }
        cx.notify();
    }

    fn palette_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.palette.as_mut() else { return };
        let n = hits(&p.query.read(cx).value()).len();
        match ev.keystroke.key.as_str() {
            "down" => {
                p.index = (p.index + 1).min(n.saturating_sub(1));
                cx.stop_propagation();
            }
            "up" => {
                p.index = p.index.saturating_sub(1);
                cx.stop_propagation();
            }
            _ => return,
        }
        cx.notify();
    }

    pub fn render_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.as_ref().unwrap();
        let q = p.query.read(cx).value();
        let list = hits(&q);
        let idx = p.index.min(list.len().saturating_sub(1));

        let mut rows: Vec<AnyElement> = vec![];
        let mut n = 0;
        for g in GROUPS {
            let items: Vec<&&Item> = list.iter().filter(|i| i.group == g).collect();
            if items.is_empty() {
                continue;
            }
            rows.push(div().px(px(10.)).pt(px(10.)).pb(px(4.)).child(text(g, 11.5, SUBTLE)).into_any_element());
            for item in items {
                let on = n == idx;
                let label = item.label;
                rows.push(
                    div()
                        .id(SharedString::from(format!("pal-{label}")))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .w_full()
                        .h(px(36.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(if on { c(0x1A1C25) } else { ca(0) })
                        .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                        .child(
                            div()
                                .w(px(18.))
                                .flex()
                                .justify_center()
                                .text_size(px(11.))
                                .text_color(c(item.icon_color))
                                .child(item.icon),
                        )
                        .child(
                            div()
                                .when(item.mono, |d| d.font_family(mono()))
                                .text_size(px(12.5))
                                .text_color(c(STRONG))
                                .child(item.label),
                        )
                        .child(div().min_w_0().truncate().text_size(px(12.)).text_color(c(SUBTLE)).child(item.hint))
                        .child(div().ml_auto().child(mono_text(item.kbd, 11., DIM)))
                        .on_click(cx.listener(move |this, _, window, cx| this.palette_run(label, window, cx)))
                        .into_any_element(),
                );
                n += 1;
            }
        }
        let empty = list.is_empty();

        backdrop("palette-backdrop", 0x99)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.))
            .px(px(24.))
            .on_click(cx.listener(|this, _, window, cx| {
                this.palette = None;
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .child(
                div()
                    .id("palette")
                    .w_full()
                    .max_w(px(620.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(c(0x22242B))
                    .bg(c(MODAL))
                    .shadow_2xl()
                    .overflow_hidden()
                    .capture_key_down(cx.listener(Self::palette_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .h(px(52.))
                            .border_b_1()
                            .border_color(c(BORDER))
                            .child(icon(gpui_kit::assets::IconName::Search, 15., SUBTLE))
                            .child(
                                div().flex_1().child(
                                    Input::new(&p.query)
                                        .appearance(false)
                                        .text_size(px(15.)),
                                ),
                            )
                            .child(text("Esc", 11., SUBTLE)),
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
                                        .child(format!("Nothing for “{q}”. Try a table or column name.")),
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
                            .py(px(9.))
                            .border_t_1()
                            .border_color(c(BORDER))
                            .text_size(px(11.5))
                            .text_color(c(SUBTLE))
                            .child("↑ ↓ navigate")
                            .child("↵ open")
                            .child("esc close"),
                    ),
            )
    }
}
