//! Relations graph: one row in the middle, the rows it points at (parents)
//! on the left, the rows pointing at it (children) on the right. Clicking a
//! row makes it the new center; the trail at the top, ← Back and ⌫ walk back.
//! Opened from the row inspector; "Open in data" goes back to the grid on
//! the centered row.

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend;
use crate::ui::*;
use crate::views::CommandTarget;
use strata_core::graph::{Children, GraphRow, Parent, RowGraph};
use strata_core::table::TableRef;

pub enum GraphEvent {
    /// Show `key` of `table` in the data viewer (`key_column = key`).
    OpenInData { table: TableRef, key_column: String, key: String },
    /// Back from the first row: leave the graph.
    Close,
}

/// Width of the bus drawn between a side column and the center card.
const BUS_W: f32 = 56.;
/// Width of the center card.
const CENTER_W: f32 = 380.;

pub struct GraphView {
    focus: FocusHandle,
    /// The rows centered so far, oldest first; the last is shown.
    trail: Vec<(TableRef, String)>,
    graph: Option<RowGraph>,
    error: Option<String>,
    loading: bool,
    generation: u64,
}

impl EventEmitter<GraphEvent> for GraphView {}

impl GraphView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            trail: vec![],
            graph: None,
            error: None,
            loading: false,
            generation: 0,
        }
    }

    /// Start a new trail on `key` of `table`.
    pub fn open(&mut self, table: TableRef, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.trail = vec![(table, key)];
        self.graph = None;
        self.load(cx);
        window.focus(&self.focus, cx);
    }

    fn recenter(&mut self, row: &GraphRow, cx: &mut Context<Self>) {
        if self.trail.last().is_some_and(|(t, k)| *t == row.table && *k == row.key) {
            return;
        }
        self.trail.push((row.table.clone(), row.key.clone()));
        self.load(cx);
    }

    /// Back one row; from the first one, leave the graph.
    fn back(&mut self, cx: &mut Context<Self>) {
        if self.trail.len() <= 1 {
            cx.emit(GraphEvent::Close);
            return;
        }
        self.trail.pop();
        self.load(cx);
    }

    /// Jump back to row `i` of the trail.
    fn back_to(&mut self, i: usize, cx: &mut Context<Self>) {
        if i + 1 >= self.trail.len() {
            return;
        }
        self.trail.truncate(i + 1);
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((table, key)) = self.trail.last().cloned() else {
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        cx.notify();
        backend::spawn(
            cx,
            move |b| b.row_graph(&table, &key),
            move |this: &mut Self, result, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(graph) => this.graph = Some(graph),
                    Err(e) => {
                        this.graph = None;
                        this.error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            },
        );
    }

    fn open_in_data(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = &self.graph {
            cx.emit(GraphEvent::OpenInData {
                table: g.center.table.clone(),
                key_column: g.key_column.clone(),
                key: g.center.key.clone(),
            });
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "backspace" && !event.keystroke.modifiers.modified() {
            self.back(cx);
            cx.stop_propagation();
        }
    }

    // ------------------------------------------------------------ render

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let last = self.trail.len().saturating_sub(1);
        let crumbs = self.trail.iter().enumerate().map(|(i, (table, key))| {
            let on = i == last;
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .when(i > 0, |d| d.child(text("→", 12., FAINT)))
                .child(
                    div()
                        .id(SharedString::from(format!("trail-{i}")))
                        .h(px(26.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(13.))
                        .font_family(mono())
                        .text_size(px(11.5))
                        .bg(if on { c(SEG_ON) } else { ca(0) })
                        .text_color(c(if on { 0xFFFFFF } else { MUTED }))
                        .child(format!("{}#{key}", table.name))
                        .when(!on, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(c(WELL)).text_color(c(STRONG)))
                                .on_click(cx.listener(move |this, _, _, cx| this.back_to(i, cx)))
                        }),
                )
        });
        let bar_btn = |id: &'static str, label: &'static str, dark: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .h(px(34.))
                .px(px(if dark { 14. } else { 12. }))
                .rounded(px(10.))
                .font_family(mono())
                .text_size(px(11.))
                .cursor_pointer()
                .bg(c(if dark { INK } else { WELL }))
                .text_color(c(if dark { 0xFFFFFF } else { TEXT }))
                .hover(move |s| s.bg(c(if dark { 0x2A2A27 } else { KEY_BG })))
                .child(label)
        };
        module()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(8.))
            .child(lab("Relations").pl(px(6.)))
            .child(div().id("trail").flex().items_center().gap(px(4.)).min_w_0().overflow_x_scroll().children(crumbs))
            .child(div().ml_auto())
            .child(
                bar_btn("graph-back", "← BACK", false)
                    .tooltip(tip(if self.trail.len() > 1 { "Previous row  ⌫" } else { "Back to the data  ⌫" }))
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                bar_btn("graph-open", "OPEN IN DATA", true)
                    .when(self.graph.is_none(), |d| d.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| this.open_in_data(cx))),
            )
    }

    fn render_parent(&self, i: usize, parent: &Parent, cx: &mut Context<Self>) -> AnyElement {
        let row = parent.row.clone();
        module()
            .id(SharedString::from(format!("parent-{i}")))
            .w_full()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .cursor_pointer()
            .hover(|s| s.border_color(c(CONTROL)))
            .child(lab(format!("{}.{} · via {}", row.table.schema, row.table.name, parent.column)).truncate())
            .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(row.title.clone()))
            .child(mono_text(format!("id = {}", row.key), 11., SUBTLE))
            .on_click(cx.listener(move |this, _, _, cx| this.recenter(&row, cx)))
            .into_any_element()
    }

    fn render_children(&self, i: usize, kids: &Children, center: &TableRef, cx: &mut Context<Self>) -> AnyElement {
        let more = kids.count.saturating_sub(kids.rows.len() as u64);
        module()
            .w_full()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().font_family(mono()).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(kids.table.name.clone()))
                    .child(mono_text(format!(".{}", kids.column), 11., SUBTLE))
                    .when(kids.table.schema != center.schema, |d| {
                        d.child(lab(format!("{} schema", kids.table.schema)).px(px(6.)).py(px(2.)).rounded(px(5.)).bg(c(WELL)))
                    })
                    .child(lab(kids.count.to_string()).ml_auto()),
            )
            .children(kids.rows.iter().enumerate().map(|(j, row)| {
                let target = row.clone();
                div()
                    .id(SharedString::from(format!("child-{i}-{j}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(30.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HAIR)))
                    .child(div().min_w(px(44.)).flex_none().child(mono_text(format!("#{}", row.key), 11., SUBTLE)))
                    .child(div().min_w_0().truncate().text_size(px(13.)).text_color(c(TEXT)).child(row.title.clone()))
                    .child(div().ml_auto().child(text("→", 12., FAINT)))
                    .on_click(cx.listener(move |this, _, _, cx| this.recenter(&target, cx)))
            }))
            .when(more > 0, |d| d.child(lab(format!("+ {more} more")).pl(px(8.))))
            .into_any_element()
    }

    fn render_center(&self, graph: &RowGraph) -> impl IntoElement {
        let center = &graph.center;
        module()
            .border_2()
            .border_color(c(INK))
            .shadow_lg()
            .child(
                div()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(14.))
                    .bg(c(INK))
                    .child(lab(format!("{}.{} · {} {}", center.table.schema, center.table.name, graph.key_column, center.key)).text_color(c(GONE)))
                    .child(div().mt(px(6.)).truncate().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(c(0xFFFFFF)).child(center.title.clone())),
            )
            .child(div().px(px(18.)).pt(px(8.)).pb(px(14.)).children(graph.fields.iter().map(|(k, v)| {
                div()
                    .flex()
                    .gap(px(12.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(c(DIVIDER))
                    .font_family(mono())
                    .text_size(px(12.5))
                    .child(div().w(px(110.)).flex_none().truncate().text_color(c(SUBTLE)).child(k.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(if v == "NULL" { FAINT } else { CELL })).child(v.clone()))
            })))
    }
}

/// A side column: its caption, and `cards` spread over equal cells so the
/// bus can reach each card's middle.
fn side(id: &'static str, caption: &'static str, cards: Vec<AnyElement>, empty: &'static str) -> impl IntoElement {
    let n = cards.len();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(lab(caption).pb(px(6.)))
        .child(
            div()
                .id(SharedString::from(format!("{id}-cells")))
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scrollbar()
                .when(n == 0, |d| {
                    d.justify_center().child(
                        div()
                            .p(px(18.))
                            .rounded(px(14.))
                            .border(px(1.5))
                            .border_dashed()
                            .border_color(c(KEY_EDGE))
                            .text_size(px(12.5))
                            .text_color(c(SUBTLE))
                            .child(empty),
                    )
                })
                .children(cards.into_iter().map(|card| div().flex_1().flex().items_center().py(px(5.)).child(card))),
        )
}

/// The lines between a side column of `n` cards and the center: a stub per
/// card, a vertical bus over them, and one line to the center card. `left`:
/// the column is on the left of the bus.
fn bus(n: usize, left: bool) -> impl IntoElement {
    // The cards sit below the column caption; the bus spans their cells.
    const CAPTION: f32 = 22.;
    let line = || div().absolute().bg(c(INK));
    let edge = 1. / (2. * n.max(1) as f32);
    div()
        .w(px(BUS_W))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .child(div().h(px(CAPTION)).flex_none())
        .child(
            div()
                .relative()
                .flex_1()
                .when(n > 0, |d| {
                    let mut d = d
                        // Vertical bus from the first card's middle to the last's.
                        .child(line().left(px(BUS_W / 2. - 1.)).w(px(2.)).top(relative(edge)).bottom(relative(edge)))
                        // To the center card.
                        .child({
                            let l = line().top(relative(0.5)).h(px(2.)).w(px(BUS_W / 2.));
                            if left { l.right_0() } else { l.left_0() }
                        });
                    for i in 0..n {
                        let at = (2 * i + 1) as f32 * edge;
                        let stub = line().top(relative(at)).h(px(2.)).w(px(BUS_W / 2.));
                        d = d.child(if left { stub.left_0() } else { stub.right_0() });
                    }
                    d
                }),
        )
}

impl CommandTarget for GraphView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Dismiss => {
                self.back(cx);
                true
            }
            _ => false,
        }
    }
}

impl Render for GraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = match (&self.graph, &self.error) {
            (_, Some(err)) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(div().max_w(px(560.)).child(notice(RED_WASH, Some(RED_EDGE)).child(text(err.clone(), 13., RED_SOFT))))
                .into_any_element(),
            (None, None) => div().flex_1().flex().items_center().justify_center().child(text("Loading…", 13., SUBTLE)).into_any_element(),
            (Some(graph), None) => {
                let parents: Vec<AnyElement> = graph.parents.iter().enumerate().map(|(i, p)| self.render_parent(i, p, cx)).collect();
                let center_table = graph.center.table.clone();
                let children: Vec<AnyElement> =
                    graph.children.iter().enumerate().map(|(i, k)| self.render_children(i, k, &center_table, cx)).collect();
                let (np, nc) = (parents.len(), children.len());
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .py(px(10.))
                    .opacity(if self.loading { 0.6 } else { 1. })
                    .child(side("parents", "Points to · parents", parents, "This row has no foreign key out."))
                    .child(bus(np, true))
                    .child(div().w(px(CENTER_W)).flex_none().flex().flex_col().justify_center().child(self.render_center(graph)))
                    .child(bus(nc, false))
                    .child(side("children", "Referenced by · children", children, "No foreign key points to this row."))
                    .into_any_element()
            }
        };
        let sql = match &self.graph {
            Some(g) if g.sql.len() > 1 => format!("-- what this graph ran\n{}", g.sql.join("\n")),
            Some(g) => g.sql.join("\n"),
            None => String::new(),
        };

        div()
            .id("graph")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_key_down(cx.listener(Self::on_key))
            .child(self.render_bar(cx))
            .child(body)
            .when(!sql.is_empty(), |d| {
                d.child(
                    div()
                        .id("graph-sql")
                        .flex_none()
                        .max_h(px(120.))
                        .overflow_y_scrollbar()
                        .child(code_block().child(crate::ui::sql_text(sql))),
                )
            })
    }
}
