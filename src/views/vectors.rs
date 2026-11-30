//! Vector explorer: pgvector projection with nearest neighbors and a
//! diagnosis of where retrieval goes wrong.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::{StrataApp, View};
use crate::data::{self, DOCS, Doc};
use crate::theme::*;
use crate::ui::*;

impl StrataApp {
    pub fn vector_search(&mut self, cx: &mut Context<Self>) {
        self.vectors.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(450)).await;
            this.update(cx, |this, cx| {
                this.vectors.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_vectors(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let v = &self.vectors;
        let adj = match v.metric {
            "l2" => -0.11,
            "ip" => 0.03,
            _ => 0.,
        };
        let metric = v.metric;
        let fmt = move |b: f32| {
            let s = b + adj;
            if metric == "l2" { format!("{:.3}", 1.4 - s) } else { format!("{s:.3}") }
        };
        let pool: Vec<&Doc> = DOCS.iter().filter(|d| !v.filtered || !d.stale).collect();
        let shown: Vec<&Doc> = pool.into_iter().take(v.k).collect();
        let cur = *shown.iter().find(|d| d.id == v.sel).unwrap_or(&shown[0]);
        let stale_count = DOCS.iter().take(v.k).filter(|d| d.stale).count();
        let metric_name = match metric {
            "l2" => "L2",
            "ip" => "Inner product",
            _ => "Cosine",
        };
        let op = match metric {
            "l2" => "<->",
            "ip" => "<#>",
            _ => "<=>",
        };
        let proj_name = if v.umap { "UMAP" } else { "PCA" };
        let diag = if v.filtered {
            "faq_v1 is excluded: every neighbor now comes from current sources, and they agree on 14 days.".to_string()
        } else if stale_count > 0 {
            format!(
                "{stale_count} of {} neighbors come from faq_v1 (2024), which says 30 days. The current FAQ says 14 days, so retrieval is mixing both versions.",
                shown.len()
            )
        } else {
            "All neighbors come from current sources.".to_string()
        };
        let sql = format!(
            "SELECT id, title, embedding {op} $1 AS distance\nFROM public.documents\n{}ORDER BY embedding {op} $1\nLIMIT {};",
            if v.filtered { "WHERE source <> 'faq_v1'\n" } else { "" },
            v.k
        );

        let header = pane_header()
            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Vector explorer"))
            .child(mono_text("public.documents · embedding vector(1536) · 12,480 rows", 12., SUBTLE))
            .child(div().ml_auto().child(text("HNSW index · text-embedding-3-small", 12., SUBTLE)));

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

        let form = div()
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
                    Input::new(&v.query)
                        .h(px(36.))
                        .prefix(icon(IconName::Search, 14., SUBTLE))
                        .suffix(text("⌘↵", 11., SUBTLE)),
                ),
            )
            .child(
                btn_primary("vsearch", if v.busy { "Searching…" } else { "Search" })
                    .h(px(36.))
                    .on_click(cx.listener(|this, _, _, cx| this.vector_search(cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(cycle("metric", "Metric", metric_name.into()).on_click(cx.listener(|this, _, _, cx| {
                        this.vectors.metric = match this.vectors.metric {
                            "cos" => "l2",
                            "l2" => "ip",
                            _ => "cos",
                        };
                        cx.notify();
                    })))
                    .child(cycle("proj", "Projection", proj_name.into()).on_click(cx.listener(|this, _, _, cx| {
                        this.vectors.umap = !this.vectors.umap;
                        cx.notify();
                    })))
                    .child(cycle("kk", "k", v.k.to_string()).on_click(cx.listener(|this, _, _, cx| {
                        this.vectors.k = match this.vectors.k {
                            5 => 8,
                            8 => 12,
                            _ => 5,
                        };
                        cx.notify();
                    }))),
            );

        // Projection
        let cloud = data::cloud(v.umap).into_iter().map(|(x, y, src)| {
            let color = if v.by_source { ca((data::source_color(src) << 8) | 0x88) } else { c(0x33353D) };
            div()
                .absolute()
                .left(relative(x / 100.))
                .top(relative(y / 100.))
                .size(px(5.))
                .rounded_full()
                .bg(color)
        });
        let hits = shown.iter().map(|d| {
            let on = d.id == cur.id;
            let size = if on { 14. } else { 10. };
            let ring = if on {
                STRONG
            } else if d.stale {
                YELLOW
            } else {
                ACCENT2
            };
            let id = d.id;
            div()
                .id(SharedString::from(format!("pt-{}", d.id)))
                .absolute()
                .left(relative(d.x / 100.))
                .top(relative(d.y / 100.))
                .ml(px(-size / 2.))
                .mt(px(-size / 2.))
                .size(px(size))
                .rounded_full()
                .border_2()
                .border_color(c(ring))
                .bg(c(if d.stale { BG } else { ACCENT2 }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.vectors.sel = id;
                    cx.notify();
                }))
        });
        let legend: Vec<(String, u32, u32)> = if v.by_source {
            [("faq_v2", "faq_v2"), ("faq_v1 (2024)", "faq_v1"), ("cgv_2026", "cgv_2026"), ("blog", "blog")]
                .into_iter()
                .map(|(l, s)| (l.to_string(), data::source_color(s), data::source_color(s)))
                .collect()
        } else {
            vec![
                ("Neighbors".into(), ACCENT2, ACCENT2),
                ("Outdated source".into(), BG, YELLOW),
                ("Other chunks".into(), 0x33353D, 0x33353D),
            ]
        };
        let score = fmt(cur.base);
        let plot = div()
            .relative()
            .flex_1()
            .min_h(px(420.))
            .overflow_hidden()
            .bg(c(BG))
            .opacity(if v.busy { 0.4 } else { 1. })
            .children(cloud)
            .children(hits)
            // the query itself
            .child(
                div()
                    .absolute()
                    .left(relative(0.55))
                    .top(relative(0.44))
                    .ml(px(-8.))
                    .mt(px(-8.))
                    .child(icon(IconName::Diamond, 16., STRONG)),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(cur.x / 100.))
                    .top(relative(cur.y / 100.))
                    .ml(px(if cur.x > 52. { -296. } else { 16. }))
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
                            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child(cur.title))
                            .child(div().ml_auto().child(mono_text(score.clone(), 11.5, ACCENT_SOFT))),
                    )
                    .child(div().text_size(px(12.5)).line_height(rems(1.5)).text_color(c(CELL)).child(cur.text))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .font_family(mono())
                            .text_size(px(11.))
                            .text_color(c(SUBTLE))
                            .child(format!("{} ·", cur.id))
                            .child(div().text_color(c(if cur.stale { YELLOW } else { BRIGHT })).child(cur.source))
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
                            .child(if v.by_source { "Color by neighbors" } else { "Color by source" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.vectors.by_source = !this.vectors.by_source;
                                cx.notify();
                            })),
                    ),
            );

        let neighbors = shown.iter().map(|d| {
            let on = d.id == cur.id;
            let id = d.id;
            div()
                .id(SharedString::from(format!("nb-{}", d.id)))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if on { c(ITEM_SEL) } else { ca(0) })
                .when(!on, |el| el.hover(|s| s.bg(c(ITEM_HOVER))))
                .child(div().size(px(6.)).flex_none().rounded_full().bg(c(if d.stale { YELLOW } else { ACCENT2 })))
                .child(div().flex_1().min_w_0().truncate().text_color(c(if on { STRONG } else { TEXT })).child(d.title))
                .when(d.stale, |el| el.child(mono_text("2024", 10.5, YELLOW)))
                .child(mono_text(fmt(d.base), 11.5, MUTED))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.vectors.sel = id;
                    cx.notify();
                }))
        });

        let aside = div()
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
                    .child(div().text_size(px(12.5)).line_height(rems(1.5)).text_color(c(CELL)).child(diag))
                    .child(
                        div().flex().child(
                            div()
                                .id("toggle-filter")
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
                                .child(if v.filtered { "Include faq_v1 again" } else { "Exclude faq_v1" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.vectors.filtered = !this.vectors.filtered;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .px(px(4.))
                    .child(text(format!("{} nearest neighbors", shown.len()), 12., SUBTLE))
                    .child(div().ml_auto().child(text(metric_name, 12., SUBTLE))),
            )
            .child(div().flex().flex_col().gap(px(1.)).children(neighbors))
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("vq-toggle")
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(STRONG)))
                            .child(if v.show_sql { "▾ Query" } else { "▸ Query" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.vectors.show_sql = !this.vectors.show_sql;
                                cx.notify();
                            })),
                    )
                    .when(v.show_sql, |el| el.child(code_block().rounded(px(8.)).child(sql_text(sql))))
                    .child(
                        div()
                            .id("open-in-data")
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(ACCENT2))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(0xB4BAF2)))
                            .child(format!("Open {} in the data viewer →", cur.id))
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::Data, cx))),
                    ),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(form).child(plot))
                    .child(aside),
            )
    }
}
