//! Vector explorer: nearest neighbors of a query over a pgvector column,
//! drawn on a 2D projection, with a diagnosis of outdated sources leaking
//! into retrieval.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::app::keymap::Command;
use crate::backend;
use strata_core::table::TableRef;
use strata_core::vectors::{Chunk, K_CHOICES, Metric, NeighborQuery, Projection, VectorSearch};
use crate::ui::*;
use crate::views::CommandTarget;

pub enum VectorsEvent {
    Navigate(Route),
}

pub struct VectorsView {
    table: TableRef,
    /// Column holding the embeddings.
    column: String,
    query_text: Entity<InputState>,
    metric: Metric,
    projection: Projection,
    k: usize,
    /// Sources left out of the search (set from the diagnosis).
    excluded_sources: Vec<String>,
    /// Color background points by source instead of dimming them.
    color_by_source: bool,
    result: Option<VectorSearch>,
    error: Option<String>,
    busy: bool,
    selected: Option<String>,
    show_sql: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<VectorsEvent> for VectorsView {}

impl VectorsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query_text = cx.new(|cx| {
            InputState::new(window, cx).default_value("How long do refunds take when a delivery is late?")
        });
        let subscriptions = vec![cx.subscribe(&query_text, |this, _, event: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.search(cx);
            }
        })];
        let mut this = Self {
            table: TableRef::new("public", "documents"),
            column: "embedding".into(),
            query_text,
            metric: Metric::Cosine,
            projection: Projection::Umap,
            k: 8,
            excluded_sources: vec![],
            color_by_source: false,
            result: None,
            error: None,
            busy: false,
            selected: Some("doc_8812".into()),
            show_sql: false,
            _subscriptions: subscriptions,
        };
        this.search(cx);
        this
    }

    /// The table whose embeddings are shown.
    pub fn table(&self) -> &TableRef {
        &self.table
    }

    /// Explore another table's embeddings.
    pub fn open_table(&mut self, table: TableRef, cx: &mut Context<Self>) {
        if table != self.table {
            self.table = table;
            self.excluded_sources.clear();
            self.selected = None;
            self.search(cx);
        }
    }

    fn query(&self, cx: &App) -> NeighborQuery {
        NeighborQuery {
            text: self.query_text.read(cx).value().to_string(),
            metric: self.metric,
            k: self.k,
            excluded_sources: self.excluded_sources.clone(),
            projection: self.projection,
        }
    }

    /// Run the search with the current settings.
    fn search(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        let (table, query) = (self.table.clone(), self.query(cx));
        backend::spawn(cx, move |b| b.nearest_neighbors(&table, &query), |this, result, cx| {
            this.busy = false;
            match result {
                Ok(r) => {
                    this.error = None;
                    this.result = Some(r);
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
        cx.notify();
    }

    /// The highlighted neighbor (the first one if the selection is gone).
    fn current<'a>(&self, result: &'a VectorSearch) -> Option<&'a Chunk> {
        let selected = self.selected.as_deref();
        result
            .neighbors
            .iter()
            .find(|c| Some(c.id.as_str()) == selected)
            .or(result.neighbors.first())
    }

    /// Exclude the outdated sources found in the results, or include them back.
    fn toggle_outdated(&mut self, cx: &mut Context<Self>) {
        if self.excluded_sources.is_empty() {
            let mut sources: Vec<String> = self
                .result
                .iter()
                .flat_map(|r| &r.neighbors)
                .filter(|c| c.outdated.is_some())
                .map(|c| c.source.clone())
                .collect();
            sources.dedup();
            self.excluded_sources = sources;
        } else {
            self.excluded_sources.clear();
        }
        self.search(cx);
    }

    // ------------------------------------------------------------ rendering

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cycle = |id: &'static str, label: &'static str, value: String| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(LINE))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(c(TEXT))
                .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                .child(div().text_color(c(SUBTLE)).child(label))
                .child(value)
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(PAD))
            .py(px(10.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div().flex_1().min_w(px(220.)).child(
                    input_h(Input::new(&self.query_text), 28.)
                        .rounded(px(8.))
                        .text_size(px(12.5))
                        .prefix(icon(IconName::Search, 13., SUBTLE))
                        .suffix(kbd("⌘↵")),
                ),
            )
            .child(
                btn_primary("vsearch", if self.busy { "Searching…" } else { "Search" })
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(cycle("metric", "Metric", self.metric.name().into()).on_click(cx.listener(|this, _, _, cx| {
                        this.metric = this.metric.next();
                        this.search(cx);
                    })))
                    .child(cycle("proj", "Projection", self.projection.name().into()).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.projection = this.projection.toggled();
                            this.search(cx);
                        },
                    )))
                    .child(cycle("k", "k", self.k.to_string()).on_click(cx.listener(|this, _, _, cx| {
                        let i = K_CHOICES.iter().position(|k| *k == this.k).unwrap_or(0);
                        this.k = K_CHOICES[(i + 1) % K_CHOICES.len()];
                        this.search(cx);
                    }))),
            )
    }

    fn render_plot(&self, result: &VectorSearch, cur: &Chunk, cx: &mut Context<Self>) -> impl IntoElement {
        let cloud = result.cloud.iter().map(|p| {
            let color = if self.color_by_source {
                ca((source_color(&p.source) << 8) | 0x88)
            } else {
                c(CONTROL)
            };
            div()
                .absolute()
                .left(relative(p.x / 100.))
                .top(relative(p.y / 100.))
                .size(px(5.))
                .rounded_full()
                .bg(color)
        });
        let neighbors = result.neighbors.iter().map(|chunk| {
            let on = chunk.id == cur.id;
            let size = if on { 14. } else { 10. };
            let ring = if on {
                STRONG
            } else if chunk.outdated.is_some() {
                YELLOW
            } else {
                ACCENT
            };
            let id = chunk.id.clone();
            div()
                .id(SharedString::from(format!("pt-{}", chunk.id)))
                .absolute()
                .left(relative(chunk.x / 100.))
                .top(relative(chunk.y / 100.))
                .ml(px(-size / 2.))
                .mt(px(-size / 2.))
                .size(px(size))
                .rounded_full()
                .border_2()
                .border_color(c(ring))
                .bg(c(if chunk.outdated.is_some() { PANEL } else { ACCENT }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(id.clone());
                    cx.notify();
                }))
        });
        div()
            .relative()
            .flex_1()
            .min_h(px(240.))
            .overflow_hidden()
            .bg(c(SHEET))
            .opacity(if self.busy { 0.4 } else { 1. })
            .children(cloud)
            .children(neighbors)
            .child(
                div()
                    .absolute()
                    .left(relative(result.query_point.0 / 100.))
                    .top(relative(result.query_point.1 / 100.))
                    .ml(px(-8.))
                    .mt(px(-8.))
                    .child(icon(IconName::Diamond, 16., STRONG)),
            )
    }

    /// What the colors stand for, and the switch between the two sets.
    fn render_legend(&self, result: &VectorSearch, cx: &mut Context<Self>) -> impl IntoElement {
        let legend: Vec<(String, u32, u32)> = if self.color_by_source {
            let mut sources: Vec<&str> = result.cloud.iter().map(|p| p.source.as_str()).collect();
            sources.sort();
            sources.dedup();
            sources
                .into_iter()
                .map(|s| (s.to_string(), source_color(s), source_color(s)))
                .collect()
        } else {
            vec![
                ("Neighbors".into(), ACCENT, ACCENT),
                ("Outdated source".into(), PANEL, YELLOW),
                ("Other chunks".into(), CONTROL, CONTROL),
            ]
        };
        status_bar()
                    .gap(px(14.))
                    .text_size(px(12.))
                    .text_color(c(MUTED))
                    .children(legend.into_iter().map(|(label, fill, ring)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(8.)).rounded_full().border_2().border_color(c(ring)).bg(c(fill)))
                            .child(label)
                    }))
                    .child(
                        div()
                            .id("color-by")
                            .h(px(20.))
                            .ml_auto()
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .rounded(px(7.))
                            .text_color(c(CELL))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
                            .child(if self.color_by_source { "Color by neighbors" } else { "Color by source" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.color_by_source = !this.color_by_source;
                                cx.notify();
                            })),
                    )
    }

    /// The selected chunk: its text, its score and where it comes from.
    fn render_detail(&self, cur: &Chunk) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(5.))
            .min_h(px(92.))
            .px(px(PAD))
            .py(px(12.))
            .border_t_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.))
                    .child(heading(cur.title.clone(), 13.).min_w_0().truncate())
                    .child(mono_text(format!("{:.3}", cur.score), 12., ACCENT_SOFT))
                    .child(div().flex_1())
                    .child(mono_text(cur.id.clone(), 11.5, SUBTLE))
                    .child(mono_text(cur.source.clone(), 11.5, if cur.outdated.is_some() { YELLOW } else { MUTED }))
                    .child(text(format!("{} tokens", cur.tokens), 12., SUBTLE)),
            )
            .child(div().text_size(px(12.5)).line_height(rems(1.5)).text_color(c(CELL)).child(cur.text.clone()))
    }

    fn render_neighbors(&self, result: &VectorSearch, cur: &Chunk, cx: &mut Context<Self>) -> impl IntoElement {
        let outdated = result.outdated_count();
        let total = result.neighbors.len();
        let diagnosis = if !self.excluded_sources.is_empty() {
            format!(
                "{} excluded: every neighbor now comes from current sources.",
                self.excluded_sources.join(", ")
            )
        } else if outdated > 0 {
            format!(
                "{outdated} of {total} neighbors come from outdated sources. Retrieval is mixing old and current versions of the same content."
            )
        } else {
            "All neighbors come from current sources.".into()
        };
        let sql = self.query(cx).to_sql(&self.table.to_string(), &self.column);
        let open_label = format!("Open {} in the grid", cur.id);

        div()
            .id("neighbors")
            .size_full()
            .px(px(12.))
            .py(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(4.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(c(DIVIDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(if outdated > 0 { icon(IconName::TriangleAlert, 14., YELLOW) } else { icon(IconName::CircleCheck, 14., GREEN_SOFT) })
                            .child(heading(if outdated > 0 { "Outdated sources" } else { "Sources are current" }, 13.)),
                    )
                    .child(text(diagnosis, 12.5, MUTED).line_height(rems(1.5)))
                    .when(outdated > 0 || !self.excluded_sources.is_empty(), |el| {
                        el.child(
                            div().flex().child(
                                small_btn(
                                    "toggle-outdated",
                                    if self.excluded_sources.is_empty() { "Exclude outdated sources" } else { "Include them again" },
                                    false,
                                )
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_outdated(cx))),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .px(px(4.))
                    .child(text(format!("{total} nearest neighbors"), 12., SUBTLE))
                    .child(div().ml_auto().child(text(self.metric.name(), 12., SUBTLE))),
            )
            .child(div().flex().flex_col().gap(px(1.)).children(result.neighbors.iter().map(|chunk| {
                let on = chunk.id == cur.id;
                let id = chunk.id.clone();
                div()
                    .id(SharedString::from(format!("nb-{}", chunk.id)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if on { c(ITEM_SEL) } else { ca(0) })
                    .when(!on, |el| el.hover(|s| s.bg(c(ITEM_HOVER))))
                    .child(
                        div()
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(c(if chunk.outdated.is_some() { YELLOW } else { ACCENT })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c(if on { STRONG } else { TEXT }))
                            .child(chunk.title.clone()),
                    )
                    .children(chunk.outdated.clone().map(|year| mono_text(year, 10.5, YELLOW)))
                    .child(mono_text(format!("{:.3}", chunk.score), 11.5, MUTED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id.clone());
                        cx.notify();
                    }))
            })))
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("query-toggle")
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(STRONG)))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(Icon::new(if self.show_sql { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(13.)))
                            .child("SQL")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_sql = !this.show_sql;
                                cx.notify();
                            })),
                    )
                    .when(self.show_sql, |el| el.child(code_block().rounded(px(12.)).child(sql_text(sql))))
                    .child(
                        div()
                            .id("open-in-data")
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(ACCENT2))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(ACCENT)))
                            .child(open_label)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(VectorsEvent::Navigate(Route::Data)))),
                    ),
            )
    }
}

impl CommandTarget for VectorsView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Submit => {
                self.search(cx);
                true
            }
            _ => false,
        }
    }
}

impl Render for VectorsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = pane_header()
            .child(screen_title(format!("{} vector(1536), 12,480 rows", self.column), self.table.name.clone()))
            .child(div().ml_auto().child(text("HNSW index, text-embedding-3-small", 12.5, SUBTLE)));

        let result = self.result.clone();
        let current = result.as_ref().and_then(|r| self.current(r).cloned());
        let body: AnyElement = match (&self.error, &result, &current) {
            (Some(err), _, _) => pane()
                .size_full()
                .child(header)
                .p(px(PAD))
                .child(notice(RED_WASH, Some(RED_EDGE)).child(text(err.clone(), 13., RED_SOFT)))
                .into_any_element(),
            (None, Some(result), Some(cur)) => div()
                .size_full()
                .flex()
                .gap(px(GAP))
                .child(
                    pane()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(header)
                        .child(self.render_toolbar(cx))
                        .child(self.render_plot(result, cur, cx))
                        .child(self.render_detail(cur))
                        .child(self.render_legend(result, cx)),
                )
                .child(pane().w(px(320.)).flex_none().h_full().child(self.render_neighbors(result, cur, cx)))
                .into_any_element(),
            _ => pane().size_full().child(header).child(div().p(px(PAD)).child(text("Searching…", 13., SUBTLE))).into_any_element(),
        };

        div().size_full().child(body)
    }
}
