//! Agent review (MCP): sessions of changes proposed by coding agents, which
//! the user applies (all or some) or rejects with a message, plus the access
//! level agents get on each connection (OFF, READ or DRAFT; a prod
//! connection never goes past READ).
//!
//! Laid out as three modules: the proposals queue and the access levels in a
//! column on the left, the selected session on the right.

use std::collections::HashSet;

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
    /// Number of sessions waiting for review changed (the AGENT badge).
    PendingChanged(usize),
}

pub struct AgentsView {
    sessions: Vec<AgentSession>,
    selected: Option<String>,
    /// Proposed changes (by id) the user unticked.
    excluded: HashSet<String>,
    reject_open: bool,
    reject_message: Entity<TextareaState>,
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
        let widths = column_widths(change);
        let id = change.id.clone();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(c(LINE))
            .bg(c(PANEL))
            .opacity(if on || !pending { 1. } else { 0.5 })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .id(SharedString::from(format!("include-{}", change.id)))
                            .size(px(18.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .when(on, |d| d.bg(c(INK)))
                            .when(!on, |d| d.bg(c(PANEL)).border(px(1.5)).border_color(c(0xBDBDB6)))
                            .text_color(c(0xFFFFFF))
                            .text_size(px(11.))
                            .when(pending, |d| d.cursor_pointer())
                            .child(if on { "✓" } else { "" })
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_change(&id, cx))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .bg(c(if is_delete { RED_SOFT } else { INK }))
                            .font_family(mono())
                            .text_size(px(10.5))
                            .text_color(c(0xFFFFFF))
                            .child(change.kind.keyword()),
                    )
                    .child(div().flex_none().font_family(mono()).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(change.table.clone()))
                    .child(div().min_w_0().truncate().font_family(mono()).text_size(px(12.)).text_color(c(MUTED)).child(change.summary.clone()))
                    .child(lab(format!("{} row(s)", change.rows.len())).ml_auto()),
            )
            .child(
                div()
                    .ml(px(30.))
                    .flex()
                    .flex_col()
                    .font_family(mono())
                    .text_size(px(11.5))
                    .child(div().flex().h(px(28.)).border_b_1().border_color(c(BORDER)).children(
                        change.columns.iter().zip(&widths).map(|(name, w)| {
                            div()
                                .w(px(*w))
                                .flex_none()
                                .flex()
                                .items_center()
                                .px(px(CELL_PAD))
                                .overflow_hidden()
                                .text_color(c(SUBTLE))
                                .child(div().min_w_0().truncate().child(name.clone()))
                        }),
                    ))
                    .children(change.rows.iter().map(|row| {
                        div().flex().h(px(30.)).border_b_1().border_color(c(ROWLINE)).children(row.iter().zip(&widths).map(
                            |(cell, w)| {
                                // Too long for the column: cut with an ellipsis.
                                let el = div().w(px(*w)).flex_none().flex().items_center().gap(px(6.)).px(px(CELL_PAD)).overflow_hidden();
                                match cell {
                                    Cell::Diff { from, to } => el
                                        .child(div().min_w_0().truncate().text_color(c(DIFF_OLD)).line_through().child(display(from).to_string()))
                                        .child(div().flex_none().text_color(c(GONE)).child("→"))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(c(DIFF_NEW))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(display(to).to_string()),
                                        ),
                                    Cell::Plain(v) => el.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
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
        let statements: Vec<String> = self.chosen().iter().map(|c| c.to_sql()).collect();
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
            .px(px(18.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(self.error.clone().map(|e| notice(RED_WASH, Some(RED_EDGE)).child(text(e, 13., RED_SOFT))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(c(WELL))
                    .child(lab("Agent says"))
                    .child(div().text_size(px(13.)).line_height(rems(1.5)).text_color(c(TEXT)).child(session.message.clone())),
            )
            .when(session.status == SessionStatus::Blocked, |el| {
                el.child(
                    notice(RED_WASH, Some(RED_EDGE))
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
            .when(pending && !statements.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .rounded(px(12.))
                        .bg(c(CODE_BG))
                        .overflow_hidden()
                        .child(
                            div()
                                .px(px(16.))
                                .py(px(10.))
                                .border_b_1()
                                .border_color(c(0x2A2A27))
                                .child(lab(format!("Runs in one transaction · {} statement(s)", statements.len())).text_color(c(FAINT))),
                        )
                        .child(
                            div()
                                .px(px(16.))
                                .py(px(12.))
                                .font_family(mono())
                                .text_size(px(12.))
                                .text_color(c(CODE_TEXT))
                                .child(sql_text(sql::transaction(&statements))),
                        ),
                )
            })
            .when(applied && !session.changes.is_empty(), |el| {
                el.child(notice(GREEN_WASH, None).child(text(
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
                    notice(0xF4F4F0FF, None).child(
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
        let none = chosen.is_empty();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .min_h(px(48.))
            .px(px(18.))
            .py(px(8.))
            .border_t_1()
            .border_color(c(DIVIDER))
            .bg(c(SHEET))
            .child(lab(format!("{} of {} selected · {rows} row(s)", chosen.len(), session.changes.len())))
            .child(div().flex_1())
            .child(
                footer_btn("open-reject", false)
                    .child("REJECT")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reject_open = true;
                        cx.notify();
                    })),
            )
            .child(
                footer_btn("apply-agent", true)
                    .pr(px(10.))
                    .child(format!("APPLY {}", chosen.len()))
                    .child(kbd("⌘↵").bg(ca(0xFFFFFF38)).border_b_0().text_color(c(0xFFFFFF)))
                    .when(none, |d| d.opacity(0.45).cursor_not_allowed())
                    .when(!none, |d| d.on_click(cx.listener(|this, _, _, cx| this.apply_selected(cx)))),
            )
    }

    /// Environment of `connection`, from the access list.
    fn environment(&self, connection: &str) -> Option<strata_core::connection::Environment> {
        self.access.iter().find(|e| e.connection == connection).map(|e| e.environment)
    }

    fn render_queue(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.pending_count();
        let sessions = self.sessions.iter().map(|s| {
            let on = self.selected.as_deref() == Some(&s.id);
            let (state, state_color) = status_style(&s.status);
            let count = match (&s.status, s.changes.len()) {
                (_, n) if n > 0 => format!("{n} change(s)"),
                (SessionStatus::Blocked, _) => "write blocked".into(),
                _ => "done".into(),
            };
            let env = self.environment(&s.connection).map(env_color).unwrap_or(FAINT);
            let id = s.id.clone();
            div()
                .id(SharedString::from(format!("session-{}", s.id)))
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(3.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(on, |d| d.border(px(1.5)).border_color(c(INK)))
                .when(!on, |d| d.border_1().border_color(c(LINE)).hover(|st| st.bg(c(HAIR))))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(led(env, 7.))
                        .child(lab(s.connection.clone()).text_color(c(MUTED)))
                        .child(lab(state).ml_auto().text_color(c(state_color))),
                )
                .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(s.task.clone()))
                .child(mono_text(format!("{} · {count} · {}", s.agent.name(), s.age), 11., SUBTLE))
                .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
        });
        module()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .child(lab("Proposals"))
                    .when(pending > 0, |d| d.child(lab(format!("{pending} to review")).text_color(c(ACCENT_SOFT)))),
            )
            .child(
                div()
                    .id("sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(8.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(sessions)
                    .when(self.sessions.is_empty(), |d| {
                        d.child(div().p(px(6.)).child(text(
                            "No proposal yet. Agents connect with `strata mcp`, and never write directly: every change waits here until you apply it.",
                            12.,
                            SUBTLE,
                        )))
                    }),
            )
    }

    fn render_access(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.access.iter().map(|entry| {
            let capped = !Access::Draft.allowed_on(entry.environment);
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(led(env_color(entry.environment), 7.))
                .child(div().w(px(84.)).flex_none().truncate().font_family(mono()).text_size(px(12.)).text_color(c(TEXT)).child(entry.connection.clone()))
                .when(capped, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("access-lock-{}", entry.connection)))
                            .child(icon(gpui_kit::assets::IconName::Lock, 11., SUBTLE))
                            .tooltip(tip("Prod can never take agent writes")),
                    )
                })
                .child(
                    seg_group().ml_auto().p(px(2.)).rounded(px(15.)).children(Access::ALL.into_iter().map(|level| {
                        let allowed = level.allowed_on(entry.environment);
                        let connection = entry.connection.clone();
                        seg(
                            SharedString::from(format!("access-{}-{}", entry.connection, level.label())),
                            access_label(level),
                            entry.access == level,
                        )
                        .h(px(24.))
                        .px(px(10.))
                        .when(!allowed, |d| d.opacity(0.35).cursor_not_allowed())
                        .when(allowed, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| this.set_access(connection.clone(), level, cx)))
                        })
                    })),
                )
        });
        module()
            .flex_none()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(lab("Agent access · MCP").pb(px(2.)))
            .children(rows)
            .child(
                div()
                    .pt(px(2.))
                    .text_size(px(11.))
                    .line_height(rems(1.45))
                    .text_color(c(SUBTLE))
                    .child("DRAFT: agent writes wait here until you apply. Prod never goes past READ."),
            )
    }

    /// The selected session's header: where, what, who.
    fn render_session_header(&self, session: &AgentSession) -> impl IntoElement {
        let env = self.environment(&session.connection);
        let (state, state_color) = status_style(&session.status);
        div()
            .flex()
            .flex_none()
            .items_start()
            .gap(px(16.))
            .px(px(18.))
            .pt(px(12.))
            .pb(px(10.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(session.task.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(led(env.map(env_color).unwrap_or(FAINT), 7.))
                            .child(lab(match env {
                                Some(env) => format!("{} · {}", env.label(), session.connection),
                                None => session.connection.clone(),
                            }))
                            .child(div().w(px(1.)).h(px(12.)).bg(c(LINE)))
                            .child(agent_badge(session, 18.))
                            .child(mono_text(format!("{} · {}", session.agent.name(), session.age), 11.5, SUBTLE)),
                    ),
            )
            .child(lab(state).pt(px(4.)).text_color(c(state_color)))
    }
}

/// The access level as the design names it: OFF, READ, DRAFT.
fn access_label(level: Access) -> &'static str {
    match level {
        Access::None => "Off",
        Access::Read => "Read",
        Access::Draft => "Draft",
    }
}

/// A 40px footer button: white outlined, or orange (`primary`).
fn footer_btn(id: &'static str, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(32.))
        .px(px(14.))
        .rounded(px(8.))
        .font_family(mono())
        .text_size(px(11.))
        .cursor_pointer()
        .when(primary, |d| d.bg(c(ACCENT)).text_color(c(0xFFFFFF)).font_weight(FontWeight::SEMIBOLD).hover(|s| s.bg(c(ACCENT_HOVER))))
        .when(!primary, |d| d.bg(c(PANEL)).border_1().border_color(c(CONTROL)).text_color(c(STRONG)).hover(|s| s.bg(c(HAIR))))
}

impl CommandTarget for AgentsView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Dismiss if self.reject_open => {
                self.reject_open = false;
                cx.notify();
                true
            }
            Command::Submit if self.current().is_some_and(|s| s.status == SessionStatus::Pending) && !self.reject_open => {
                self.apply_selected(cx);
                true
            }
            _ => false,
        }
    }
}

impl Render for AgentsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current().cloned();
        let main: AnyElement = match &current {
            Some(session) => module()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(self.render_session_header(session))
                .child(self.render_session(session, cx))
                .when(session.status == SessionStatus::Pending, |el| el.child(self.render_footer(session, cx)))
                .into_any_element(),
            None => module()
                .flex_1()
                .h_full()
                .flex()
                .flex_col()
                .child(div().px(px(18.)).pt(px(12.)).child(screen_title("MCP", "Agent review")))
                .child(div().px(px(18.)).py(px(10.)).child(text("No agent session yet. Proposals from agents show up here for review.", 13., SUBTLE)))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .gap(px(6.))
            .child(
                div()
                    .w(px(300.))
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.render_queue(cx))
                    .child(self.render_access(cx)),
            )
            .child(main)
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

/// The agent's logo on its tint, or its initials when Strata has no logo.
fn agent_badge(session: &AgentSession, size: f32) -> impl IntoElement {
    let badge = div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size / 4.))
        .bg(c(agent_tint(&session.agent)));
    match agent_logo(&session.agent) {
        Some((path, color)) => badge.child(svg().path(path).size(px((size * 0.66).round())).text_color(c(color))).into_any_element(),
        None => badge
            .text_color(c(STRONG))
            .text_size(px(if size > 24. { 11. } else { 10. }))
            .font_weight(FontWeight::SEMIBOLD)
            .child(session.agent.initials())
            .into_any_element(),
    }
}

/// Horizontal padding of a cell in a change's rows.
const CELL_PAD: f32 = 14.;
/// Advance of one character in the rows' monospace font (11.5 px).
const CHAR_W: f32 = 7.;
/// Narrowest and widest a column of a change gets.
const COLUMN_MIN: f32 = 80.;
const COLUMN_MAX: f32 = 360.;

/// Width of each column of `change`, from its longest header or value
/// (`old → new` for a change), so a UUID key fits and one long text doesn't
/// push the others out. GPUI has no auto table layout: fixed widths keep the
/// header aligned with the rows.
fn column_widths(change: &ProposedChange) -> Vec<f32> {
    let chars = |s: &str| s.chars().count();
    change
        .columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let longest = change
                .rows
                .iter()
                .filter_map(|row| row.get(i))
                .map(|cell| match cell {
                    Cell::Plain(v) => chars(display(v)),
                    Cell::Diff { from, to } => chars(display(from)) + chars(display(to)) + 3,
                })
                .fold(chars(name), usize::max);
            (longest as f32 * CHAR_W + 2. * CELL_PAD).clamp(COLUMN_MIN, COLUMN_MAX)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CELL_PAD, CHAR_W, COLUMN_MAX, COLUMN_MIN, column_widths};
    use strata_core::agent::{Cell, ChangeKind, ProposedChange};

    #[test]
    fn columns_fit_their_longest_value_within_bounds() {
        let uuid = "12a56562-0210-409f-9bd1-b421cbb9c668";
        let change = ProposedChange {
            id: "c".into(),
            kind: ChangeKind::Update,
            table: "public.pets".into(),
            summary: String::new(),
            columns: vec!["id".into(), "name".into(), "notes".into()],
            rows: vec![vec![Cell::plain(uuid), Cell::diff("Nala", "Nala (test)"), Cell::plain("x".repeat(500))]],
        };
        let widths = column_widths(&change);
        // The key fits whole, the change shows both values, the long text is capped.
        assert!(widths[0] >= 36. * CHAR_W + 2. * CELL_PAD, "{widths:?}");
        assert!(widths[1] >= (4. + 11. + 3.) * CHAR_W + 2. * CELL_PAD, "{widths:?}");
        assert_eq!(widths[2], COLUMN_MAX);
        let empty = ProposedChange { rows: vec![], ..change };
        assert!(column_widths(&empty).iter().all(|w| *w == COLUMN_MIN));
    }
}
