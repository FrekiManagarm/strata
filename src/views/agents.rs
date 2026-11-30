//! Agent review (MCP): proposed changes, approve or reject, agent access.

use gpui_kit::component::input::Textarea;
use gpui_kit::component::Disableable;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::StrataApp;
use crate::data::{Cell, Change};
use crate::theme::*;
use crate::ui::*;

fn state_label(s: &str) -> (&'static str, u32) {
    match s {
        "pending" => ("to review", ACCENT_SOFT),
        "blocked" => ("blocked", RED),
        "applied" => ("applied", GREEN),
        _ => ("rejected", SUBTLE),
    }
}

fn sql_of(c: &Change) -> String {
    let id = |r: &Vec<Cell>| match &r[0] {
        Cell::Plain(v) | Cell::Diff(v, _) => v.to_string(),
    };
    if c.kind == "DELETE" {
        let ids: Vec<String> = c.rows.iter().map(id).collect();
        format!("DELETE FROM {} WHERE id IN ({});", c.table, ids.join(", "))
    } else {
        c.rows
            .iter()
            .map(|r| {
                let set: Vec<String> = c
                    .cols
                    .iter()
                    .zip(r.iter())
                    .filter_map(|(n, v)| match v {
                        Cell::Diff(_, to) => Some(if to.parse::<f64>().is_ok() {
                            format!("{n} = {to}")
                        } else {
                            format!("{n} = '{to}'")
                        }),
                        _ => None,
                    })
                    .collect();
                format!("UPDATE {} SET {} WHERE id = {};", c.table, set.join(", "), id(r))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl StrataApp {
    pub fn render_agents(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = &self.agents;
        let cur = a.sessions.iter().find(|s| s.id == a.sel).unwrap();
        let st = a.status[cur.id];
        let pending = st == "pending";
        let (cur_state, cur_color) = state_label(st);
        let chosen: Vec<&Change> = cur.changes.iter().filter(|c| !a.off.contains(c.id)).collect();
        let n_rows: usize = chosen.iter().map(|c| c.rows.len()).sum();
        let sql = format!(
            "BEGIN;\n{}\nCOMMIT;",
            chosen.iter().map(|c| sql_of(c)).collect::<Vec<_>>().join("\n")
        );
        let pending_total = self.pending_agent_sessions();

        let header = pane_header()
            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Agent review"))
            .child(mono_text(format!("{pending_total} pending · MCP"), 12., SUBTLE))
            .child(
                div()
                    .ml_auto()
                    .child(text("Agents never write directly. Every change waits here.", 12., SUBTLE)),
            );

        let changes = cur.changes.iter().map(|ch| {
            let on = if pending { !a.off.contains(ch.id) } else { st == "applied" };
            let is_del = ch.kind == "DELETE";
            let cid = ch.id;
            let widths: Vec<f32> = ch
                .cols
                .iter()
                .map(|n| match *n {
                    "id" => 100.,
                    "email" => 220.,
                    _ => 170.,
                })
                .collect();
            div()
                .flex_none()
                .rounded(px(10.))
                .border_1()
                .border_color(c(if on && pending { 0x24263A } else { DIVIDER }))
                .bg(c(PANEL))
                .opacity(if on || !pending { 1. } else { 0.55 })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(14.))
                        .py(px(10.))
                        .border_b_1()
                        .border_color(c(DIVIDER))
                        .child(
                            div()
                                .id(SharedString::from(format!("chk-{cid}")))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(c(if on { ACCENT_SOFT } else { FAINT }))
                                .bg(if on { c(ACCENT_SOFT) } else { ca(0) })
                                .text_color(c(BG))
                                .text_size(px(11.))
                                .when(pending, |d| d.cursor_pointer())
                                .child(if on { "✓" } else { "" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.agents.status[this.agents.sel] != "pending" {
                                        return;
                                    }
                                    if !this.agents.off.remove(cid) {
                                        this.agents.off.insert(cid);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(mono_text(ch.kind, 12., if is_del { RED } else { ACCENT2 }))
                        .child(mono_text(ch.table, 12., CELL))
                        .child(text(ch.summary, 13., SUBTLE))
                        .child(div().ml_auto().child(mono_text(format!("{} row(s)", ch.rows.len()), 11., SUBTLE))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .font_family(mono())
                        .text_size(px(11.5))
                        .child(div().flex().h(px(30.)).border_b_1().border_color(c(HAIR)).children(
                            ch.cols.iter().zip(widths.iter()).map(|(n, w)| {
                                div().w(px(*w)).flex_none().flex().items_center().px(px(14.)).text_color(c(SUBTLE)).child(*n)
                            }),
                        ))
                        .children(ch.rows.iter().map(|r| {
                            div().flex().h(px(30.)).border_b_1().border_color(c(ROWLINE)).children(
                                r.iter().zip(widths.iter()).map(|(v, w)| {
                                    let cell = div().w(px(*w)).flex_none().flex().items_center().gap(px(6.)).px(px(14.));
                                    match v {
                                        Cell::Diff(from, to) => cell
                                            .child(div().text_color(c(GONE)).line_through().child(*from))
                                            .child(div().text_color(c(GONE)).child("→"))
                                            .child(div().text_color(c(ACCENT_SOFT)).child(*to)),
                                        Cell::Plain(t) => cell.child(
                                            div()
                                                .text_color(c(if is_del { SUBTLE } else { TEXT }))
                                                .when(is_del, |d| d.line_through())
                                                .child(*t),
                                        ),
                                    }
                                }),
                            )
                        })),
                )
        });

        let reject_sent = a.reject_sent.get(cur.id).cloned().unwrap_or_default();
        let content = div()
            .id("agent-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(20.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(px(10.))
                    .child(div().text_color(c(STRONG)).text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(cur.task))
                    .child(mono_text(format!("{} · {} · {}", cur.agent, cur.conn, cur.when), 12., SUBTLE))
                    .child(div().ml_auto().child(text(cur_state, 12., cur_color))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.))
                            .bg(c(cur.logo_bg))
                            .text_color(c(STRONG))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(cur.logo),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .min_w_0()
                            .child(text("Agent message", 12., SUBTLE))
                            .child(div().line_height(rems(1.6)).text_color(c(TEXT)).child(cur.message)),
                    ),
            )
            .when(st == "blocked", |el| {
                el.child(
                    notice(0xEB57570D, Some(0xEB575759))
                        .gap(px(8.))
                        .child(div().text_color(c(RED_SOFT)).font_weight(FontWeight::MEDIUM).child("Write blocked on prod-eu"))
                        .child(text(
                            "This connection is read-only for agents. No query was run. You can ask the agent to replay its migration on staging and review it there first.",
                            13.,
                            CELL,
                        ))
                        .child(div().flex().child(
                            btn_primary("replay", "Ask to replay on staging").on_click(cx.listener(|this, _, _, cx| {
                                let sel = this.agents.sel;
                                this.agents.reject_sent.insert(sel, "Replay this migration on staging, I will review it there.".into());
                                this.agents.status.insert(sel, "rejected");
                                cx.notify();
                            })),
                        )),
                )
            })
            .children(changes)
            .when(st == "applied" && !cur.changes.is_empty(), |el| {
                el.child(notice(0x62C07314, None).child(text(
                    "Applied in one transaction. The agent got the confirmation.",
                    13.,
                    GREEN_SOFT,
                )))
            })
            .when(st == "rejected", |el| {
                el.child(
                    notice(0x121317FF, None).child(
                        div()
                            .text_color(c(CELL))
                            .child(format!("Rejected. Your message was sent back to the agent: “{reject_sent}”")),
                    ),
                )
            })
            .when(a.reject_open && pending, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .px(px(14.))
                        .py(px(12.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(c(LINE))
                        .bg(c(MODAL))
                        .child(text("Why are you rejecting? The agent will get this message.", 12., MUTED))
                        .child(Textarea::new(&a.reject))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(btn("send-reject", "Reject and reply").on_click(cx.listener(|this, _, window, cx| {
                                    let sel = this.agents.sel;
                                    let msg = this.agents.reject.read(cx).value().to_string();
                                    let msg = if msg.trim().is_empty() { "Rejected without comment.".to_string() } else { msg };
                                    this.agents.reject_sent.insert(sel, msg);
                                    this.agents.status.insert(sel, "rejected");
                                    this.agents.reject_open = false;
                                    this.agents.reject.update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                })))
                                .child(btn("cancel-reject", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                                    this.agents.reject_open = false;
                                    cx.notify();
                                }))),
                        ),
                )
            });

        let footer = pending.then(|| {
            div()
                .flex()
                .flex_none()
                .flex_col()
                .border_t_1()
                .border_color(c(DIVIDER))
                .when(a.show_sql, |el| {
                    el.child(div().px(px(20.)).pt(px(10.)).child(code_block().child(sql_text(sql.clone()))))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(20.))
                        .py(px(10.))
                        .text_size(px(12.))
                        .child(text(
                            format!("{} of {} selected · {} row(s)", chosen.len(), cur.changes.len(), n_rows),
                            12.,
                            MUTED,
                        ))
                        .child(btn_ghost("agent-sql", if a.show_sql { "Hide SQL" } else { "SQL" }).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.agents.show_sql = !this.agents.show_sql;
                                cx.notify();
                            }),
                        ))
                        .child(div().ml_auto())
                        .child(btn("open-reject", "Reject").on_click(cx.listener(|this, _, _, cx| {
                            this.agents.reject_open = true;
                            cx.notify();
                        })))
                        .child(
                            btn_primary("apply-agent", format!("Apply selected ({})", chosen.len()))
                                .disabled(chosen.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let sel = this.agents.sel;
                                    this.agents.status.insert(sel, "applied");
                                    cx.notify();
                                })),
                        ),
                )
        });

        let sessions = a.sessions.iter().map(|s| {
            let on = s.id == a.sel;
            let status = a.status[s.id];
            let (label, color) = state_label(status);
            let count = if !s.changes.is_empty() {
                format!("{} change(s)", s.changes.len())
            } else if status == "blocked" {
                "write blocked".into()
            } else {
                "done".into()
            };
            let sid = s.id;
            div()
                .id(s.id)
                .flex()
                .flex_col()
                .gap(px(5.))
                .p(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .bg(if on { c(ITEM_SEL) } else { ca(0) })
                .when(!on, |d| d.hover(|st| st.bg(c(ITEM_HOVER))))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(c(s.logo_bg))
                                .text_color(c(STRONG))
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(s.logo),
                        )
                        .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child(s.agent))
                        .child(div().ml_auto().child(text(label, 11., color))),
                )
                .child(div().text_color(c(CELL)).child(s.task))
                .child(mono_text(format!("{} · {}", s.conn, count), 11., SUBTLE))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.agents.sel = sid;
                    this.agents.reject_open = false;
                    cx.notify();
                }))
        });

        let perms = [("local", "localhost", "local", GREEN), ("staging", "staging", "staging", ORANGE), ("prod", "prod-eu", "prod", RED)]
            .into_iter()
            .map(|(key, name, env, env_color)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(mono_text(name, 12., TEXT))
                            .child(text(env, 11., env_color)),
                    )
                    .child(seg_group().children(
                        [("none", "None"), ("read", "Read"), ("draft", "Draft")].into_iter().map(|(v, label)| {
                            let locked = key == "prod" && v == "draft";
                            let on = a.perms[key] == v;
                            seg(SharedString::from(format!("perm-{key}-{v}")), label, on)
                                .flex_1()
                                .h(px(24.))
                                .text_size(px(11.5))
                                .when(locked, |d| d.opacity(0.35).cursor_not_allowed())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if locked {
                                        return;
                                    }
                                    this.agents.perms.insert(key, v);
                                    cx.notify();
                                }))
                        }),
                    ))
            });

        let aside = div()
            .id("sessions")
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
            .child(div().px(px(8.)).pb(px(8.)).child(text("Waiting for your review", 12., SUBTLE)))
            .children(sessions)
            .child(
                div()
                    .mt_auto()
                    .px(px(8.))
                    .pt(px(14.))
                    .pb(px(4.))
                    .border_t_1()
                    .border_color(c(DIVIDER))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(text("Agent access (MCP)", 12., SUBTLE))
                    .children(perms)
                    .child(text(
                        "In draft mode, agent writes land here and nothing runs until you approve. A prod database can never be opened to agent writes.",
                        11.,
                        SUBTLE,
                    )),
            );

        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(content)
                    .children(footer),
            )
            .child(aside)
    }
}
