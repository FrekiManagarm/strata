//! Agent review (MCP): sessions of changes proposed by coding agents, which
//! the user applies (all or some) or rejects with a message, plus the access
//! level agents get on each connection.

use std::collections::HashSet;

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend::{self, AgentAccessEntry};
use strata_core::agent::{Access, AgentSession, Cell, ChangeKind, ProposedChange, Resolution, SessionStatus, display};
use strata_core::sql;
use crate::ui::*;
use crate::views::CommandTarget;

pub enum AgentsEvent {
    /// Number of sessions waiting for review changed (sidebar badge).
    PendingChanged(usize),
}

pub struct AgentsView {
    sessions: Vec<AgentSession>,
    selected: Option<String>,
    /// Proposed changes (by id) the user unticked.
    excluded: HashSet<String>,
    reject_open: bool,
    reject_message: Entity<TextareaState>,
    show_sql: bool,
    access: Vec<AgentAccessEntry>,
    /// Last backend error, shown above the session.
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AgentsEvent> for AgentsView {}

impl AgentsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reject_message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("e.g. don't touch accounts created this month")
        });
        let subscriptions = vec![cx.subscribe(&reject_message, |_, _, _: &InputEvent, cx| cx.notify())];
        let mut this = Self {
            sessions: vec![],
            selected: None,
            excluded: HashSet::new(),
            reject_open: false,
            reject_message,
            show_sql: false,
            access: vec![],
            error: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// Reload sessions and access levels from the backend.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| (b.agent_sessions(), b.agent_access()), |this, (sessions, access), cx| {
            match sessions {
                Ok(s) => this.sessions = s,
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            this.access = access;
            if this.selected.is_none() {
                this.selected = this.sessions.first().map(|s| s.id.clone());
            }
            cx.emit(AgentsEvent::PendingChanged(this.pending_count()));
            cx.notify();
        });
    }

    pub fn pending_count(&self) -> usize {
        self.sessions.iter().filter(|s| s.status == SessionStatus::Pending).count()
    }

    fn current(&self) -> Option<&AgentSession> {
        let id = self.selected.as_deref()?;
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Changes of the current session that are ticked.
    fn chosen(&self) -> Vec<&ProposedChange> {
        self.current()
            .map(|s| s.changes.iter().filter(|c| !self.excluded.contains(&c.id)).collect())
            .unwrap_or_default()
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.reject_open = false;
        self.show_sql = false;
        cx.notify();
    }

    fn toggle_change(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.current().is_some_and(|s| s.status == SessionStatus::Pending) && !self.excluded.remove(id) {
            self.excluded.insert(id.to_string());
        }
        cx.notify();
    }

    /// Send the user's decision, then mirror it locally.
    fn resolve(&mut self, resolution: Resolution, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let sid = id.clone();
        backend::spawn(cx, move |b| b.resolve_session(&sid, resolution), move |this, result, cx| {
            match result {
                Ok(status) => {
                    if let Some(s) = this.sessions.iter_mut().find(|s| s.id == id) {
                        s.status = status;
                    }
                    this.error = None;
                    this.reject_open = false;
                    cx.emit(AgentsEvent::PendingChanged(this.pending_count()));
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    fn apply_selected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.chosen().iter().map(|c| c.id.clone()).collect();
        if !ids.is_empty() {
            self.resolve(Resolution::Apply(ids), cx);
        }
    }

    fn send_reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.reject_message.read(cx).value().trim().to_string();
        let message = if message.is_empty() { "Rejected without comment.".to_string() } else { message };
        self.reject_message.update(cx, |s, cx| s.set_value("", window, cx));
        self.resolve(Resolution::Reject(message), cx);
    }

    fn set_access(&mut self, connection: String, access: Access, cx: &mut Context<Self>) {
        let conn = connection.clone();
        backend::spawn(cx, move |b| b.set_agent_access(&conn, access), move |this, result, cx| {
            match result {
                Ok(()) => {
                    if let Some(e) = this.access.iter_mut().find(|e| e.connection == connection) {
                        e.access = access;
                    }
                }
                Err(e) => this.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    // ------------------------------------------------------------ rendering

    fn render_change(&self, change: &ProposedChange, pending: bool, applied: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let on = if pending { !self.excluded.contains(&change.id) } else { applied };
        let is_delete = change.kind == ChangeKind::Delete;
        let widths: Vec<f32> = change
            .columns
            .iter()
            .map(|n| match n.as_str() {
                "id" => 100.,
                "email" => 220.,
                _ => 170.,
            })
            .collect();
        let id = change.id.clone();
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
                            .id(SharedString::from(format!("include-{}", change.id)))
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
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_change(&id, cx))),
                    )
                    .child(mono_text(change.kind.keyword(), 12., if is_delete { RED } else { ACCENT2 }))
                    .child(mono_text(change.table.clone(), 12., CELL))
                    .child(text(change.summary.clone(), 13., SUBTLE))
                    .child(div().ml_auto().child(mono_text(format!("{} row(s)", change.rows.len()), 11., SUBTLE))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .font_family(mono())
                    .text_size(px(11.5))
                    .child(div().flex().h(px(30.)).border_b_1().border_color(c(HAIR)).children(
                        change.columns.iter().zip(&widths).map(|(name, w)| {
                            div()
                                .w(px(*w))
                                .flex_none()
                                .flex()
                                .items_center()
                                .px(px(14.))
                                .text_color(c(SUBTLE))
                                .child(name.clone())
                        }),
                    ))
                    .children(change.rows.iter().map(|row| {
                        div().flex().h(px(30.)).border_b_1().border_color(c(ROWLINE)).children(row.iter().zip(&widths).map(
                            |(cell, w)| {
                                let el = div().w(px(*w)).flex_none().flex().items_center().gap(px(6.)).px(px(14.));
                                match cell {
                                    Cell::Diff { from, to } => el
                                        .child(div().text_color(c(GONE)).line_through().child(display(from).to_string()))
                                        .child(div().text_color(c(GONE)).child("→"))
                                        .child(div().text_color(c(ACCENT_SOFT)).child(display(to).to_string())),
                                    Cell::Plain(v) => el.child(
                                        div()
                                            .text_color(c(if is_delete { SUBTLE } else { TEXT }))
                                            .when(is_delete, |d| d.line_through())
                                            .child(display(v).to_string()),
                                    ),
                                }
                            },
                        ))
                    })),
            )
    }

    fn render_session(&self, session: &AgentSession, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = session.status == SessionStatus::Pending;
        let applied = session.status == SessionStatus::Applied;
        let (state, state_color) = status_style(&session.status);
        let changes: Vec<AnyElement> = session
            .changes
            .iter()
            .map(|ch| self.render_change(ch, pending, applied, cx).into_any_element())
            .collect();

        div()
            .id("agent-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(20.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(self.error.clone().map(|e| notice(0xEB57570F, Some(0xEB575759)).child(text(e, 13., RED_SOFT))))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_color(c(STRONG))
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(session.task.clone()),
                    )
                    .child(mono_text(
                        format!("{} · {} · {}", session.agent.name(), session.connection, session.age),
                        12.,
                        SUBTLE,
                    ))
                    .child(div().ml_auto().child(text(state, 12., state_color))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(agent_badge(session, 28.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .min_w_0()
                            .child(text("Agent message", 12., SUBTLE))
                            .child(div().line_height(rems(1.6)).text_color(c(TEXT)).child(session.message.clone())),
                    ),
            )
            .when(session.status == SessionStatus::Blocked, |el| {
                el.child(
                    notice(0xEB57570D, Some(0xEB575759))
                        .gap(px(8.))
                        .child(
                            div()
                                .text_color(c(RED_SOFT))
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("Write blocked on {}", session.connection)),
                        )
                        .child(text(
                            "Agents can only read this connection. No query was run. You can ask the agent to propose its changes on staging and review them there.",
                            13.,
                            CELL,
                        ))
                        .child(div().flex().child(btn_primary("replay", "Ask to replay on staging").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.resolve(
                                    Resolution::Reject("Propose these changes on staging, I will review them there.".into()),
                                    cx,
                                )
                            }),
                        ))),
                )
            })
            .children(changes)
            .when(applied && !session.changes.is_empty(), |el| {
                el.child(notice(0x62C07314, None).child(text(
                    "Applied in one transaction. The agent got the confirmation.",
                    13.,
                    GREEN_SOFT,
                )))
            })
            .when(session.status == SessionStatus::Stale, |el| {
                el.child(notice(0x121317FF, None).child(text(
                    "Not applied: some of these rows changed since the agent read them. Nothing was written. The agent is told to read them again and propose again.",
                    13.,
                    CELL,
                )))
            })
            .children(match &session.status {
                SessionStatus::Rejected(message) => Some(
                    notice(0x121317FF, None).child(
                        div()
                            .text_color(c(CELL))
                            .child(format!("Rejected. Your message was sent back to the agent: “{message}”")),
                    ),
                ),
                _ => None,
            })
            .when(self.reject_open && pending, |el| {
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
                        .child(Textarea::new(&self.reject_message))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(
                                    btn("send-reject", "Reject and reply")
                                        .on_click(cx.listener(|this, _, window, cx| this.send_reject(window, cx))),
                                )
                                .child(btn("cancel-reject", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                                    this.reject_open = false;
                                    cx.notify();
                                }))),
                        ),
                )
            })
    }

    fn render_footer(&self, session: &AgentSession, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen();
        let rows: usize = chosen.iter().map(|c| c.rows.len()).sum();
        let statements: Vec<String> = chosen.iter().map(|c| c.to_sql()).collect();
        div()
            .flex()
            .flex_none()
            .flex_col()
            .border_t_1()
            .border_color(c(DIVIDER))
            .when(self.show_sql, |el| {
                el.child(
                    div()
                        .px(px(20.))
                        .pt(px(10.))
                        .child(code_block().child(sql_text(sql::transaction(&statements)))),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(20.))
                    .py(px(10.))
                    .child(text(
                        format!("{} of {} selected · {rows} row(s)", chosen.len(), session.changes.len()),
                        12.,
                        MUTED,
                    ))
                    .child(btn_ghost("agent-sql", if self.show_sql { "Hide SQL" } else { "SQL" }).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.show_sql = !this.show_sql;
                            cx.notify();
                        }),
                    ))
                    .child(div().ml_auto())
                    .child(btn("open-reject", "Reject").on_click(cx.listener(|this, _, _, cx| {
                        this.reject_open = true;
                        cx.notify();
                    })))
                    .child(
                        btn_primary("apply-agent", format!("Apply selected ({})", chosen.len()))
                            .disabled(chosen.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.apply_selected(cx))),
                    ),
            )
    }

    fn render_sessions_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self.sessions.iter().map(|s| {
            let on = self.selected.as_deref() == Some(&s.id);
            let (state, state_color) = status_style(&s.status);
            let count = match (&s.status, s.changes.len()) {
                (_, n) if n > 0 => format!("{n} change(s)"),
                (SessionStatus::Blocked, _) => "write blocked".into(),
                _ => "done".into(),
            };
            let id = s.id.clone();
            div()
                .id(SharedString::from(format!("session-{}", s.id)))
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
                        .child(agent_badge(s, 20.))
                        .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child(s.agent.name().to_string()))
                        .child(div().ml_auto().child(text(state, 11., state_color))),
                )
                .child(div().text_color(c(CELL)).child(s.task.clone()))
                .child(mono_text(format!("{} · {count}", s.connection), 11., SUBTLE))
                .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
        });

        let access = self.access.iter().map(|entry| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(mono_text(entry.connection.clone(), 12., TEXT))
                        .child(text(entry.environment.tag(), 11., env_color(entry.environment))),
                )
                .child(seg_group().children(Access::ALL.into_iter().map(|level| {
                    let allowed = level.allowed_on(entry.environment);
                    let connection = entry.connection.clone();
                    seg(
                        SharedString::from(format!("access-{}-{}", entry.connection, level.label())),
                        level.label(),
                        entry.access == level,
                    )
                    .flex_1()
                    .h(px(24.))
                    .text_size(px(11.5))
                    .when(!allowed, |d| d.opacity(0.35).cursor_not_allowed())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if allowed {
                            this.set_access(connection.clone(), level, cx);
                        }
                    }))
                })))
        });

        div()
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
                    .children(access)
                    .child(text(
                        "In draft mode, agent writes land here and nothing runs until you approve. A prod database can never be opened to agent writes.",
                        11.,
                        SUBTLE,
                    )),
            )
    }
}

impl CommandTarget for AgentsView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Dismiss if self.reject_open => {
                self.reject_open = false;
                cx.notify();
                true
            }
            _ => false,
        }
    }
}

impl Render for AgentsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = pane_header()
            .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Agent review"))
            .child(mono_text(format!("{} pending · MCP", self.pending_count()), 12., SUBTLE))
            .child(
                div()
                    .ml_auto()
                    .child(text("Agents never write directly. Every change waits here.", 12., SUBTLE)),
            );
        let current = self.current().cloned();
        let main: AnyElement = match &current {
            Some(session) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_session(session, cx))
                .when(session.status == SessionStatus::Pending, |el| el.child(self.render_footer(session, cx)))
                .into_any_element(),
            None => div().p(px(20.)).child(text("No agent session yet.", 13., SUBTLE)).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(main))
            .child(self.render_sessions_panel(cx))
    }
}

/// Label and color of a session status.
fn status_style(status: &SessionStatus) -> (&'static str, u32) {
    let color = match status {
        SessionStatus::Pending => ACCENT_SOFT,
        SessionStatus::Blocked => RED,
        SessionStatus::Applied => GREEN,
        SessionStatus::Rejected(_) | SessionStatus::Stale | SessionStatus::Withdrawn => SUBTLE,
    };
    (status.label(), color)
}

/// The agent's initials on its tint.
fn agent_badge(session: &AgentSession, size: f32) -> impl IntoElement {
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size / 4.))
        .bg(c(agent_tint(&session.agent)))
        .text_color(c(STRONG))
        .text_size(px(if size > 24. { 11. } else { 10. }))
        .font_weight(FontWeight::SEMIBOLD)
        .child(session.agent.initials())
}
