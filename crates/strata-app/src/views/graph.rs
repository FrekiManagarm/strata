//! Relations graph: one row in the middle, the rows it points at (parents)
//! on the left, the rows pointing at it (children) on the right. Clicking a
//! row makes it the new center; the trail at the top, ← Back and ⌫ walk back.
//! Opened from the row inspector; "Open in data" goes back to the grid on
//! the centered row.

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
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
                .when(i > 0, |d| d.child(icon(IconName::ChevronRight, 12., GONE)))
                .child(
                    div()
                        .id(SharedString::from(format!("trail-{i}")))
                        .h(px(26.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .rounded(px(8.))
                        .text_size(px(13.))
                        .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .text_color(c(if on { STRONG } else { MUTED }))
                        .child(table.name.clone())
                        .child(text(key.clone(), 12.5, SUBTLE).font_weight(FontWeight::NORMAL))
                        .when(!on, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                                .on_click(cx.listener(move |this, _, _, cx| this.back_to(i, cx)))
                        }),
                )
        });
        pane_header()
            .bg(c(PANEL))
            .pl(px(10.))
            .pr(px(10.))
            .gap(px(6.))
            .child(
                icon_btn("graph-back", IconName::ArrowLeft)
                    .tooltip(tip(if self.trail.len() > 1 { "Previous row  ⌫" } else { "Back to the data  ⌫" }))
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(div().id("trail").flex().items_center().min_w_0().overflow_x_scroll().children(crumbs))
            .child(div().flex_1())
            .child(btn("graph-open", "Open in the grid").disabled(self.graph.is_none()).on_click(cx.listener(|this, _, _, cx| this.open_in_data(cx))))
    }

    fn render_parent(&self, i: usize, parent: &Parent, cx: &mut Context<Self>) -> AnyElement {
        let row = parent.row.clone();
        card()
            .id(SharedString::from(format!("parent-{i}")))
            .w_full()
            .px(px(14.))
            .py(px(11.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .cursor_pointer()
            .hover(|s| s.border_color(c(GONE)))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(text(row.table.name.clone(), 12.5, STRONG).flex_none().font_weight(FontWeight::MEDIUM))
                    .child(text(format!("via {}", parent.column), 12., SUBTLE).min_w_0().truncate())
                    .child(mono_text(row.key.clone(), 11.5, DIM).ml_auto().max_w(px(120.)).truncate()),
            )
            .child(text(row.title.clone(), 13., TEXT).truncate())
            .on_click(cx.listener(move |this, _, _, cx| this.recenter(&row, cx)))
            .into_any_element()
    }

    fn render_children(&self, i: usize, kids: &Children, center: &TableRef, cx: &mut Context<Self>) -> AnyElement {
        let more = kids.count.saturating_sub(kids.rows.len() as u64);
        let name = if kids.table.schema == center.schema {
            kids.table.name.clone()
        } else {
            format!("{}.{}", kids.table.schema, kids.table.name)
        };
        card()
            .w_full()
            .p(px(4.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .px(px(10.))
                    .pt(px(7.))
                    .pb(px(5.))
                    .child(text(name, 12.5, STRONG).flex_none().font_weight(FontWeight::MEDIUM))
                    .child(text(format!("via {}", kids.column), 12., SUBTLE).min_w_0().truncate())
                    .child(text(plural(kids.count as usize, "row"), 12., SUBTLE).ml_auto().flex_none()),
            )
            .children(kids.rows.iter().enumerate().map(|(j, row)| {
                let target = row.clone();
                div()
                    .id(SharedString::from(format!("child-{i}-{j}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HOVER)))
                    .child(mono_text(row.key.clone(), 11.5, DIM).min_w(px(44.)).max_w(px(110.)).flex_none().truncate())
                    .child(text(row.title.clone(), 13., TEXT).min_w_0().truncate())
                    .child(icon(IconName::ChevronRight, 13., FAINT).ml_auto())
                    .on_click(cx.listener(move |this, _, _, cx| this.recenter(&target, cx)))
            }))
            .when(more > 0, |d| d.child(text(format!("and {more} more"), 12., SUBTLE).px(px(10.)).py(px(5.))))
            .into_any_element()
    }

    fn render_center(&self, graph: &RowGraph) -> impl IntoElement {
        let center = &graph.center;
        card()
            .border_color(c(GONE))
            .shadow_md()
            .child(
                div()
                    .px(px(16.))
                    .py(px(13.))
                    .bg(c(SHEET))
                    .border_b_1()
                    .border_color(c(DIVIDER))
                    .child(heading(center.title.clone(), 16.).truncate())
                    .child(
                        div()
                            .mt(px(2.))
                            .flex()
                            .gap(px(6.))
                            .child(text(format!("{}.{}", center.table.schema, center.table.name), 12., SUBTLE).flex_none())
                            .child(mono_text(format!("{} = {}", graph.key_column, center.key), 11.5, SUBTLE).min_w_0().truncate()),
                    ),
            )
            .child(div().px(px(16.)).py(px(6.)).children(graph.fields.iter().enumerate().map(|(i, (k, v))| {
                div()
                    .flex()
                    .gap(px(12.))
                    .py(px(7.))
                    .when(i > 0, |d| d.border_t_1().border_color(c(ROWLINE)))
                    .child(text(k.clone(), 12.5, SUBTLE).w(px(120.)).flex_none().truncate())
                    .child(mono_text(v.clone(), 12., if v == "NULL" { FAINT } else { CELL }).flex_1().min_w_0().truncate())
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
                            .p(px(16.))
                            .rounded(px(12.))
                            .border_1()
                            .border_dashed()
                            .border_color(c(CONTROL))
                            .text_size(px(13.))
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
    let line = || div().absolute().bg(c(CONTROL));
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
                        .child(line().left(px(BUS_W / 2.)).w(px(1.)).top(relative(edge)).bottom(relative(edge)))
                        // To the center card.
                        .child({
                            let l = line().top(relative(0.5)).h(px(1.)).w(px(BUS_W / 2.));
                            if left { l.right_0() } else { l.left_0() }
                        });
                    for i in 0..n {
                        let at = (2 * i + 1) as f32 * edge;
                        let stub = line().top(relative(at)).h(px(1.)).w(px(BUS_W / 2.));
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
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .opacity(if self.loading { 0.6 } else { 1. })
                    .child(side("parents", "Points to", parents, "This row points to nothing: none of its columns is a foreign key."))
                    .child(bus(np, true))
                    .child(div().w(px(CENTER_W)).flex_none().flex().flex_col().justify_center().child(self.render_center(graph)))
                    .child(bus(nc, false))
                    .child(side("children", "Referenced by", children, "No other table points to this row."))
                    .into_any_element()
            }
        };
        let sql = match &self.graph {
            Some(g) if g.sql.len() > 1 => format!("-- What this graph ran\n{}", g.sql.join("\n")),
            Some(g) => g.sql.join("\n"),
            None => String::new(),
        };

        pane()
            .id("graph")
            .track_focus(&self.focus)
            .size_full()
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
                        .rounded_b(px(PANE_CORNER))
                        .bg(c(SHEET))
                        .child(code_block().rounded_none().bg(ca(0)).px(px(PAD)).child(crate::ui::sql_text(sql))),
                )
            })
    }
}
