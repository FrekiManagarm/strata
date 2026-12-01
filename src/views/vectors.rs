//! Vector explorer: nearest neighbors of a query over a pgvector column,
//! drawn on a 2D projection, with a diagnosis of outdated sources leaking
//! into retrieval.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::Route;
use crate::app::keymap::Command;
use crate::backend;
use crate::domain::table::TableRef;
use crate::domain::vectors::{Chunk, K_CHOICES, Metric, NeighborQuery, Projection, VectorSearch};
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
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(c(CELL))
                .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
                .child(div().text_color(c(SUBTLE)).child(label))
                .child(value)
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(20.))
            .py(px(12.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div().flex_1().min_w(px(220.)).child(
                    Input::new(&self.query_text)
                        .h(px(36.))
                        .prefix(icon(IconName::Search, 14., SUBTLE))
                        .suffix(text("⌘↵", 11., SUBTLE)),
                ),
            )
            .child(
                btn_primary("vsearch", if self.busy { "Searching…" } else { "Search" })
                    .h(px(36.))
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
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
                c(0x33353D)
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
                ACCENT2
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
                .bg(c(if chunk.outdated.is_some() { BG } else { ACCENT2 }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(id.clone());
                    cx.notify();
                }))
        });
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
                ("Neighbors".into(), ACCENT2, ACCENT2),
                ("Outdated source".into(), BG, YELLOW),
                ("Other chunks".into(), 0x33353D, 0x33353D),
            ]
        };
        // The detail card opens to the left of points on the right half.
        let card_offset = if cur.x > 52. { -296. } else { 16. };

        div()
            .relative()
            .flex_1()
            .min_h(px(420.))
            .overflow_hidden()
            .bg(c(BG))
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
            .child(
                div()
                    .absolute()
                    .left(relative(cur.x / 100.))
                    .top(relative(cur.y / 100.))
                    .ml(px(card_offset))
                    .mt(px(12.))
                    .w(px(280.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c(0x22242B))
                    .bg(ca(0x0E0F12F0))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child(cur.title.clone()))
                            .child(div().ml_auto().child(mono_text(format!("{:.3}", cur.score), 11.5, ACCENT_SOFT))),
                    )
                    .child(div().text_size(px(12.5)).line_height(rems(1.5)).text_color(c(CELL)).child(cur.text.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .font_family(mono())
                            .text_size(px(11.))
                            .text_color(c(SUBTLE))
                            .child(format!("{} ·", cur.id))
                            .child(
                                div()
                                    .text_color(c(if cur.outdated.is_some() { YELLOW } else { BRIGHT }))
                                    .child(cur.source.clone()),
                            )
                            .child(format!("· {} tokens", cur.tokens)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(20.))
                    .bottom(px(16.))
                    .flex()
                    .flex_wrap()
                    .items_center()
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
                            .h(px(26.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(0x22242B))
                            .bg(c(PANEL))
                            .text_color(c(CELL))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG)))
                            .child(if self.color_by_source { "Color by neighbors" } else { "Color by source" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.color_by_source = !this.color_by_source;
                                cx.notify();
                            })),
                    ),
            )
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
        let open_label = format!("Open {} in the data viewer →", cur.id);

        div()
            .id("neighbors")
            .w(px(330.))
            .flex_none()
            .h_full()
            .px(px(12.))
            .py(px(14.))
            .border_l_1()
            .border_color(c(DIVIDER))
            .bg(c(PANEL))
            .flex()
            .flex_col()
            .gap(px(12.))
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(0x2A2C40))
                    .bg(c(0x0F1018))
                    .child(div().text_color(c(ACCENT_SOFT)).font_weight(FontWeight::MEDIUM).child("Diagnosis"))
                    .child(div().text_size(px(12.5)).line_height(rems(1.5)).text_color(c(CELL)).child(diagnosis))
                    .when(outdated > 0 || !self.excluded_sources.is_empty(), |el| {
                        el.child(
                            div().flex().child(
                                div()
                                    .id("toggle-outdated")
                                    .h(px(28.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(c(0x2A2C40))
                                    .text_color(c(ACCENT_SOFT))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(CHIP_HOVER)))
                                    .child(if self.excluded_sources.is_empty() {
                                        "Exclude outdated sources"
                                    } else {
                                        "Include them again"
                                    })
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
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if on { c(ITEM_SEL) } else { ca(0) })
                    .when(!on, |el| el.hover(|s| s.bg(c(ITEM_HOVER))))
                    .child(
                        div()
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(c(if chunk.outdated.is_some() { YELLOW } else { ACCENT2 })),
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
                            .child(if self.show_sql { "▾ Query" } else { "▸ Query" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_sql = !this.show_sql;
                                cx.notify();
                            })),
                    )
                    .when(self.show_sql, |el| el.child(code_block().rounded(px(8.)).child(sql_text(sql))))
                    .child(
                        div()
                            .id("open-in-data")
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(ACCENT2))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(0xB4BAF2)))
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
            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Vector explorer"))
            .child(mono_text(
                format!("{} · {} vector(1536) · 12,480 rows", self.table, self.column),
                12.,
                SUBTLE,
            ))
            .child(div().ml_auto().child(text("HNSW index · text-embedding-3-small", 12., SUBTLE)));

        let result = self.result.clone();
        let current = result.as_ref().and_then(|r| self.current(r).cloned());
        let body: AnyElement = match (&self.error, &result, &current) {
            (Some(err), _, _) => div()
                .p(px(20.))
                .child(notice(0xEB57570F, Some(0xEB575759)).child(text(err.clone(), 13., RED_SOFT)))
                .into_any_element(),
            (None, Some(result), Some(cur)) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(self.render_toolbar(cx))
                        .child(self.render_plot(result, cur, cx)),
                )
                .child(self.render_neighbors(result, cur, cx))
                .into_any_element(),
            _ => div().p(px(20.)).child(text("Searching…", 13., SUBTLE)).into_any_element(),
        };

        div().size_full().flex().flex_col().child(header).child(body)
    }
}
