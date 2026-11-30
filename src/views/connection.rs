//! New connection dialog.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::{ConnState, StrataApp, TestStatus};
use crate::theme::*;
use crate::ui::*;

impl StrataApp {
    pub fn open_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut subs = vec![];
        let mut mk = |cx: &mut Context<Self>, value: &str, ph: &str, masked: bool| {
            let (value, ph) = (value.to_string(), ph.to_string());
            let st = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(ph)
                    .masked(masked)
            });
            subs.push(cx.subscribe(&st, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    if let Some(cs) = this.conn.as_mut() {
                        cs.test = TestStatus::Idle;
                    }
                }
                cx.notify();
            }));
            st
        };
        let url = mk(cx, "", "postgres://user:password@host:5432/db", false);
        let name = mk(cx, "analytics", "e.g. analytics", false);
        let host = mk(cx, "db.analytics.internal", "localhost", false);
        let port = mk(cx, "5432", "5432", false);
        let db = mk(cx, "analytics", "postgres", false);
        let user = mk(cx, "readonly", "postgres", false);
        let pass = mk(cx, "", "••••••••", true);
        let ssh_host = mk(cx, "", "bastion.example.com", false);
        let ssh_user = mk(cx, "", "ubuntu", false);
        let ssh_key = mk(cx, "", "~/.ssh/id_ed25519", false);
        self.conn = Some(ConnState {
            url,
            name,
            host,
            port,
            db,
            user,
            pass,
            ssh_host,
            ssh_user,
            ssh_key,
            env: "staging",
            ro: true,
            ssh: false,
            test: TestStatus::Idle,
            saved: false,
            _subs: subs,
        });
        if let Some(cs) = &self.conn {
            cs.url.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    fn parse_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cs) = &self.conn else { return };
        let raw = cs.url.read(cx).value().trim().to_string();
        let Some(rest) = raw
            .strip_prefix("postgresql://")
            .or_else(|| raw.strip_prefix("postgres://"))
        else {
            return;
        };
        let Some((auth, hostpart)) = rest.split_once('@') else { return };
        let (user, pass) = auth.split_once(':').unwrap_or((auth, ""));
        let Some((hostport, dbq)) = hostpart.split_once('/') else { return };
        let (host, port) = hostport.split_once(':').unwrap_or((hostport, "5432"));
        let db = dbq.split('?').next().unwrap_or(dbq);
        let set = |st: &Entity<InputState>, v: &str, window: &mut Window, cx: &mut Context<Self>| {
            let v = v.to_string();
            st.update(cx, |s, cx| s.set_value(v, window, cx));
        };
        set(&cs.user, user, window, cx);
        set(&cs.pass, pass, window, cx);
        set(&cs.host, host, window, cx);
        set(&cs.port, port, window, cx);
        set(&cs.db, db, window, cx);
        set(&cs.name, db, window, cx);
        if let Some(cs) = self.conn.as_mut() {
            cs.test = TestStatus::Idle;
        }
        cx.notify();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let Some(cs) = self.conn.as_mut() else { return };
        cs.test = TestStatus::Testing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            this.update(cx, |this, cx| {
                if let Some(cs) = this.conn.as_mut() {
                    let ok = !cs.pass.read(cx).value().is_empty();
                    cs.test = if ok { TestStatus::Ok } else { TestStatus::Fail };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_connection(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cs = self.conn.as_ref().unwrap();
        let name = cs.name.read(cx).value();
        let user = cs.user.read(cx).value();

        let field = |label: &'static str, st: &Entity<InputState>, fail: bool| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(text(label, 12., MUTED))
                .child(
                    Input::new(st)
                        .h(px(32.))
                        .font_family(mono())
                        .text_size(px(12.))
                        .when(fail, |i| i.border_color(ca(0xEB575799))),
                )
        };

        let body = if cs.saved {
            let note = if cs.env == "prod" {
                "It is read-only and closed to agent writes."
            } else if cs.ro {
                "It is read-only."
            } else {
                "Changes will always go through a draft."
            };
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(20.))
                .pt(px(24.))
                .pb(px(28.))
                .child(div().text_color(c(GREEN_SOFT)).font_weight(FontWeight::MEDIUM).child(format!("Connection “{name}” saved")))
                .child(text(format!("It now shows up in the explorer. {note}"), 13., MUTED))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(btn_primary("conn-open", "Open").on_click(cx.listener(|this, _, _, cx| {
                            this.conn = None;
                            cx.notify();
                        })))
                        .child(btn("conn-again", "Add another").on_click(cx.listener(|this, _, window, cx| {
                            this.open_connection(window, cx);
                            if let Some(cs) = &this.conn {
                                for st in [&cs.name, &cs.host, &cs.db, &cs.user] {
                                    st.update(cx, |s, cx| s.set_value("", window, cx));
                                }
                            }
                        }))),
                )
                .into_any_element()
        } else {
            let fail = cs.test == TestStatus::Fail;
            let engines = [("PostgreSQL", ""), ("MySQL", "soon"), ("SQLite", "soon"), ("Qdrant", "soon")];
            let envs = [
                ("local", "Local", GREEN, "Your machine. Anything goes, always as a draft."),
                ("staging", "Staging", ORANGE, "Shared with the team. Orange banner."),
                ("prod", "Prod", RED, "Read-only by default, extra confirmation, never writable by agents."),
            ];
            let prod = cs.env == "prod";
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .px(px(20.))
                .pt(px(10.))
                .pb(px(4.))
                .child(div().flex().flex_wrap().gap(px(6.)).children(engines.iter().enumerate().map(|(i, (label, note))| {
                    let on = i == 0;
                    div()
                        .h(px(30.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if on { ca(0x8B93E880) } else { c(CONTROL) })
                        .bg(if on { c(TREE_SEL) } else { ca(0) })
                        .text_color(c(if on { STRONG } else { MUTED }))
                        .opacity(if on { 1. } else { 0.5 })
                        .child(*label)
                        .when(!note.is_empty(), |d| d.child(text(*note, 11., SUBTLE)))
                })))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(text("Paste a connection URL (optional)", 12., MUTED))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(div().flex_1().child(Input::new(&cs.url).h(px(32.)).font_family(mono()).text_size(px(12.))))
                                .child(btn("fill-in", "Fill in").h(px(32.)).on_click(cx.listener(|this, _, window, cx| this.parse_url(window, cx)))),
                        ),
                )
                .child(field("Name", &cs.name, false))
                .child(div().flex().gap(px(12.)).child(div().flex_1().child(field("Host", &cs.host, false))).child(field("Port", &cs.port, false)))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(field("Database", &cs.db, false))
                        .child(field("User", &cs.user, false))
                        .child(field("Password", &cs.pass, fail)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(text("Environment", 12., MUTED))
                        .child(div().flex().gap(px(8.)).children(envs.into_iter().map(|(id, label, color, desc)| {
                            let on = cs.env == id;
                            div()
                                .id(id)
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(c(if on { color } else { LINE }))
                                .bg(if on { c(0x14151B) } else { ca(0) })
                                .cursor_pointer()
                                .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                                .child(div().text_color(c(color)).font_weight(FontWeight::MEDIUM).child(label))
                                .child(div().text_size(px(11.5)).line_height(rems(1.45)).text_color(c(SUBTLE)).child(desc))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(cs) = this.conn.as_mut() {
                                        cs.env = id;
                                        if id == "prod" {
                                            cs.ro = true;
                                        }
                                    }
                                    cx.notify();
                                }))
                        }))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(toggle_row(
                            Switch::new("ro").checked(cs.ro).on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(cs) = this.conn.as_mut() {
                                    if cs.env != "prod" {
                                        cs.ro = *on;
                                    }
                                }
                                cx.notify();
                            })),
                            "Read-only",
                            if prod {
                                "Enforced for a prod database. Changes will go through a dedicated confirmation."
                            } else {
                                "No changes possible from Strata."
                            },
                            prod,
                        ))
                        .child(toggle_row(
                            Switch::new("ssh").checked(cs.ssh).on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(cs) = this.conn.as_mut() {
                                    cs.ssh = *on;
                                }
                                cx.notify();
                            })),
                            "SSH tunnel",
                            "Reach the database through a bastion host.",
                            false,
                        )),
                )
                .when(cs.ssh, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p(px(12.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(c(BORDER))
                            .child(div().flex().gap(px(12.)).child(div().flex_1().child(field("Bastion", &cs.ssh_host, false))).child(field("SSH user", &cs.ssh_user, false)))
                            .child(field("Private key", &cs.ssh_key, false)),
                    )
                })
                .when(cs.test == TestStatus::Ok, |el| {
                    el.child(
                        notice(0x62C07314, None).child(mono_text("Connected · PostgreSQL 17.2 · 6 tables in public · 38 ms", 12., GREEN_SOFT)),
                    )
                })
                .when(fail, |el| {
                    el.child(
                        notice(0xEB57570F, Some(0xEB57574D))
                            .gap(px(4.))
                            .child(div().text_color(c(RED_SOFT)).child("Authentication failed"))
                            .child(mono_text(format!("FATAL: password authentication failed for user \"{user}\""), 12., CELL)),
                    )
                })
                .into_any_element()
        };

        let footer = (!cs.saved).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(20.))
                .py(px(14.))
                .mt(px(12.))
                .border_t_1()
                .border_color(c(DIVIDER))
                .child(
                    btn("test-conn", if cs.test == TestStatus::Testing { "Testing…" } else { "Test connection" })
                        .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                )
                .child(div().flex_1().child(text("Password stored in your system keychain.", 12., SUBTLE)))
                .child(btn("conn-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.conn = None;
                    cx.notify();
                })))
                .child(btn_primary("conn-save", "Save").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(cs) = this.conn.as_mut() {
                        cs.saved = true;
                    }
                    cx.notify();
                })))
        });

        backdrop("conn-backdrop", 0xB3)
            .flex()
            .justify_center()
            .items_center()
            .p(px(24.))
            .child(
                dialog(620.)
                    .id("conn-dialog")
                    .max_h_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(20.))
                            .pt(px(18.))
                            .pb(px(6.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child("New connection"),
                            )
                            .child(div().ml_auto().child(icon_btn("conn-close", IconName::X).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.conn = None;
                                    cx.notify();
                                },
                            )))),
                    )
                    .child(body)
                    .children(footer),
            )
    }
}

fn toggle_row(switch: Switch, label: &'static str, desc: &'static str, locked: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .opacity(if locked { 0.6 } else { 1. })
        .child(switch)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_color(c(TEXT)).child(label))
                .child(text(desc, 11.5, SUBTLE)),
        )
}
