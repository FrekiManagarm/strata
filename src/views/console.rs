//! SQL console: editor, results / plan / messages, history.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Editor;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::{ResultTab, RunStatus, StrataApp, View};
use crate::data::PRESETS;
use crate::theme::*;
use crate::ui::*;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Kind {
    Mrr,
    Inactive,
    Error,
    Write,
}

fn kind(sql: &str) -> Kind {
    let s = sql.trim().to_uppercase();
    if s.starts_with("SELEC ") || s.starts_with("SELEC\n") {
        Kind::Error
    } else if s.starts_with("UPDATE") || s.starts_with("DELETE") || s.starts_with("INSERT") {
        Kind::Write
    } else if s.contains("DATE_TRUNC") {
        Kind::Mrr
    } else {
        Kind::Inactive
    }
}

impl StrataApp {
    pub fn run_query(&mut self, cx: &mut Context<Self>) {
        self.console.status = RunStatus::Running;
        self.console.tab = ResultTab::Result;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(550)).await;
            this.update(cx, |this, cx| {
                this.console.ran = this.console.editor.read(cx).value().to_string();
                this.console.status = RunStatus::Done;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_console(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = &self.console;
        let k = kind(&st.ran);
        let done = st.status == RunStatus::Done;

        type ColDef = (&'static str, &'static str, bool, f32);
        let (cols, rows, meta, plan, plan_note): (Vec<ColDef>, Vec<Vec<Option<String>>>, &str, Vec<(&str, &str, &str)>, &str) =
            match k {
                Kind::Mrr => (
                    vec![
                        ("month", "timestamptz", false, 240.),
                        ("paying", "int8", true, 110.),
                        ("mrr_eur", "numeric", true, 130.),
                    ],
                    [
                        ("2026-11-01", "412", "18,940"),
                        ("2026-10-01", "398", "18,120"),
                        ("2026-09-01", "371", "16,870"),
                        ("2026-08-01", "352", "15,990"),
                        ("2026-07-01", "340", "15,210"),
                        ("2026-06-01", "318", "14,380"),
                    ]
                    .iter()
                    .map(|(a, b, c)| vec![Some(format!("{a} 00:00:00+01")), Some(b.to_string()), Some(c.to_string())])
                    .collect(),
                    "6 rows · 14 ms",
                    vec![
                        ("Limit", "rows=6", "0.04 ms"),
                        ("Sort", "Sort Key: (date_trunc(...)) DESC", "0.11 ms"),
                        ("HashAggregate", "Group Key: date_trunc(...)", "12.6 ms"),
                        ("Seq Scan", "on users", "9.8 ms"),
                    ],
                    "Sequential scan over 1.2M rows: an index on created_at would speed this query up.",
                ),
                Kind::Inactive => (
                    vec![
                        ("id", "int8", true, 100.),
                        ("email", "text", false, 200.),
                        ("plan", "plan_t", false, 110.),
                        ("last_seen_at", "timestamptz", false, 240.),
                    ],
                    [
                        ("100228", "ines@example.com", "team", None),
                        ("100236", "nina@example.com", "pro", None),
                        ("100231", "paul@example.com", "pro", Some("2026-10-12 18:04:51+01")),
                        ("100225", "karim@example.com", "team", Some("2026-10-21 09:42:10+01")),
                    ]
                    .iter()
                    .map(|(a, b, c, d)| {
                        vec![Some(a.to_string()), Some(b.to_string()), Some(c.to_string()), d.map(|s| s.to_string())]
                    })
                    .collect(),
                    "4 rows · 9 ms",
                    vec![
                        ("Sort", "Sort Key: last_seen_at NULLS FIRST", "0.02 ms"),
                        ("Index Scan", "using users_last_seen_idx on users", "3.1 ms"),
                    ],
                    "Uses the users_last_seen_idx index. Nothing to optimize.",
                ),
                Kind::Error => (vec![], vec![], "Failed · 2 ms", vec![], ""),
                Kind::Write => (vec![], vec![], "0 rows changed · draft", vec![], ""),
            };
        let messages = match k {
            Kind::Error => "ERROR:  syntax error at or near \"SELEC\"\nLINE 1: SELEC email FROM public.users LIMIT 10;\n        ^".to_string(),
            Kind::Write => "NOTICE: write query intercepted, no data changed.\n4 affected rows added to the public.users draft.".to_string(),
            _ => format!("Query ran read-only.\n{meta}."),
        };
        let has_res = done && matches!(k, Kind::Mrr | Kind::Inactive);
        let tab = st.tab;

        let header = pane_header()
            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("SQL console"))
            .child(mono_text("localhost · app_dev", 12., SUBTLE))
            .child(text("local", 11., GREEN))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(6.))
                    .child(btn("format", "Format").on_click(cx.listener(|this, _, window, cx| {
                        let sql = this.console.editor.read(cx).value().to_string();
                        let formatted = sql
                            .lines()
                            .map(|l| {
                                let lead = l.len() - l.trim_start().len();
                                let body = l.split_whitespace().collect::<Vec<_>>().join(" ");
                                format!("{}{}", &l[..lead.min(l.len())], body)
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        this.console.editor.update(cx, |e, cx| e.set_value(formatted, window, cx));
                        cx.notify();
                    })))
                    .child(
                        Button::new("run")
                            .primary()
                            .icon(IconName::Play)
                            .label(if st.status == RunStatus::Running { "Running…  ⌘↵" } else { "Run  ⌘↵" })
                            .h(px(30.))
                            .px(px(12.))
                            .on_click(cx.listener(|this, _, _, cx| this.run_query(cx))),
                    ),
            );

        let editor = div()
            .flex_none()
            .h(px(220.))
            .bg(c(PANEL))
            .border_b_1()
            .border_color(c(DIVIDER))
            .py(px(10.))
            .child(
                Editor::new(&st.editor)
                    .appearance(false)
                    .h_full()
                    .font_family(mono())
                    .text_size(px(12.5)),
            );

        let tabs = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .px(px(12.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .children(
                [(ResultTab::Result, "Result"), (ResultTab::Plan, "Query plan"), (ResultTab::Messages, "Messages")]
                    .into_iter()
                    .map(|(t, label)| {
                        let on = tab == t;
                        div()
                            .id(label)
                            .h(px(38.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .border_b_2()
                            .border_color(if on { c(STRONG) } else { ca(0) })
                            .text_color(c(if on { STRONG } else { SUBTLE }))
                            .hover(|s| s.text_color(c(STRONG)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.console.tab = t;
                                cx.notify();
                            }))
                    }),
            )
            .child(div().ml_auto().child(mono_text(if done { meta } else { "" }, 11.5, SUBTLE)));

        let mut results = div().id("results").flex_1().min_h_0().overflow_scrollbar();
        if st.status == RunStatus::Running {
            results = results.child(
                div().px(px(20.)).py(px(16.)).flex().flex_col().gap(px(10.)).children(
                    [60., 85., 72., 90., 55., 80.]
                        .into_iter()
                        .map(|w| div().h(px(14.)).w(relative(w / 100.)).rounded(px(4.)).bg(c(ITEM_HOVER))),
                ),
            );
        }
        if has_res && tab == ResultTab::Result {
            let total: f32 = cols.iter().map(|c| c.3).sum();
            results = results.child(
                div()
                    .w(px(total))
                    .flex()
                    .flex_col()
                    .font_family(mono())
                    .text_size(px(12.))
                    .child(div().flex().h(px(34.)).bg(c(PANEL)).border_b_1().border_color(c(BORDER)).children(
                        cols.iter().map(|(name, ty, num, w)| {
                            div()
                                .w(px(*w))
                                .flex_none()
                                .flex()
                                .items_center()
                                .when(*num, |d| d.justify_end())
                                .gap(px(6.))
                                .px(px(14.))
                                .border_r_1()
                                .border_color(c(DIVIDER))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(CELL))
                                .child(*name)
                                .child(div().text_size(px(10.5)).font_weight(FontWeight::NORMAL).text_color(c(FAINT)).child(*ty))
                        }),
                    ))
                    .children(rows.iter().map(|r| {
                        div().flex().h(px(30.)).children(r.iter().zip(cols.iter()).map(|(v, (_, _, num, w))| {
                            let (t, color, italic) = match v {
                                None => ("NULL".to_string(), FAINT, true),
                                Some(s) => (s.clone(), if *num { BRIGHT } else { CELL }, false),
                            };
                            div()
                                .w(px(*w))
                                .flex_none()
                                .flex()
                                .items_center()
                                .when(*num, |d| d.justify_end())
                                .px(px(14.))
                                .border_b_1()
                                .border_r_1()
                                .border_color(c(ROWLINE))
                                .text_color(c(color))
                                .when(italic, |d| d.italic())
                                .child(t)
                        }))
                    })),
            );
        }
        if has_res && tab == ResultTab::Plan {
            results = results.child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .font_family(mono())
                    .text_size(px(12.))
                    .children(plan.iter().enumerate().map(|(i, (node, detail, cost))| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(30.))
                            .pl(px(i as f32 * 22.))
                            .when(i > 0, |d| d.child(div().text_color(c(FAINT)).child("└")))
                            .child(div().text_color(c(BRIGHT)).child(*node))
                            .child(div().text_color(c(SUBTLE)).child(*detail))
                            .child(
                                div()
                                    .ml_auto()
                                    .text_color(c(if *node == "Seq Scan" { YELLOW } else { SUBTLE }))
                                    .child(*cost),
                            )
                    }))
                    .child(div().mt(px(10.)).font_family(sans()).child(text(plan_note, 12., MUTED))),
            );
        }
        if done && tab == ResultTab::Messages {
            results = results.child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .font_family(mono())
                    .text_size(px(12.))
                    .line_height(px(21.6))
                    .text_color(c(MUTED))
                    .child(messages),
            );
        }
        if done && k == Kind::Error && tab != ResultTab::Messages {
            results = results.child(
                div().mx(px(20.)).my(px(16.)).child(
                    notice(0xEB57570F, Some(0xEB575759))
                        .child(div().text_color(c(RED_SOFT)).font_weight(FontWeight::MEDIUM).child("Syntax error on line 1"))
                        .child(mono_text("ERROR: syntax error at or near \"SELEC\"", 12., TEXT))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(c(MUTED))
                                .child("Did you mean")
                                .child(
                                    div()
                                        .id("fix-typo")
                                        .font_family(mono())
                                        .text_color(c(ACCENT2))
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(c(0xB4BAF2)))
                                        .child("SELECT")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let sql = this.console.editor.read(cx).value().to_string();
                                            let fixed = if sql.to_uppercase().starts_with("SELEC ") {
                                                format!("SELECT {}", &sql[6..])
                                            } else {
                                                sql
                                            };
                                            this.console.editor.update(cx, |e, cx| e.set_value(fixed, window, cx));
                                            this.run_query(cx);
                                        })),
                                )
                                .child("?"),
                        ),
                ),
            );
        }
        if done && k == Kind::Write && tab != ResultTab::Messages {
            results = results.child(
                div().mx(px(20.)).my(px(16.)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.))
                        .px(px(14.))
                        .py(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c(0x2A2C40))
                        .bg(c(0x0F1018))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(320.))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().text_color(c(ACCENT_SOFT)).font_weight(FontWeight::MEDIUM).child("Write query moved to draft"))
                                .child(text(
                                    "Strata never runs UPDATE or DELETE directly: the 4 affected rows are marked in the users grid, waiting for you to hit Apply.",
                                    12.,
                                    MUTED,
                                )),
                        )
                        .child(
                            btn_primary("view-grid", "View in grid")
                                .on_click(cx.listener(|this, _, _, cx| this.go(View::Data, cx))),
                        ),
                ),
            );
        }

        let hist = st.hist;
        let history = div()
            .id("history")
            .w(px(300.))
            .flex_none()
            .h_full()
            .px(px(10.))
            .py(px(14.))
            .border_l_1()
            .border_color(c(DIVIDER))
            .bg(c(PANEL))
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scrollbar()
            .child(div().px(px(8.)).pb(px(8.)).child(text("History", 12., SUBTLE)))
            .children(PRESETS.iter().map(|p| {
                let on = hist == p.id;
                let pid = p.id;
                let sql = p.sql;
                div()
                    .id(p.id)
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if on { c(ITEM_SEL) } else { ca(0) })
                    .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                    .child(div().truncate().font_family(mono()).text_size(px(11.5)).text_color(c(TEXT)).child(p.title))
                    .child(text(p.sub, 11., p.sub_color))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.console.editor.update(cx, |e, cx| e.set_value(sql, window, cx));
                        this.console.hist = pid;
                        cx.notify();
                    }))
            }))
            .child(div().px(px(8.)).pt(px(16.)).pb(px(8.)).child(text("Saved", 12., SUBTLE)))
            .children(["mrr_by_month.sql", "inactive_users.sql"].into_iter().map(|f| {
                div()
                    .id(f)
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(c(CELL))
                    .hover(|s| s.bg(c(ITEM_HOVER)))
                    .child(f)
            }));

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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(editor)
                            .child(tabs)
                            .child(results),
                    )
                    .child(history),
            )
    }
}
