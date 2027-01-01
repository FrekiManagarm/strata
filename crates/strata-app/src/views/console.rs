//! SQL console: an editor, the result of the last statement (rows, query
//! plan, server messages), the query history and the saved queries
//! ([`saved`]).
//!
//! Statements go to [`crate::backend::Backend::run_sql`]. Writes never run
//! from here: the backend intercepts them and turns them into a draft.

mod saved;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend::{self, Backend, HistoryEntry, HistoryStatus};
use strata_core::connection::Environment;
use strata_core::console::{QueryError, QueryOutcome, ResultSet};
use strata_core::plan::{PlanOutcome, QueryPlan, thousands};
use strata_core::changeset::{DraftAction, DraftProposal};
use strata_core::table::{Column, ColumnKind, TableRef};
use crate::ui::*;
use crate::views::CommandTarget;

pub enum ConsoleEvent {
    /// A write became a draft: it joins the ones of its table.
    Drafted(DraftProposal),
    /// Show the drafts of this table.
    ViewDrafts(TableRef),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Result,
    Plan,
    Messages,
}

/// A statement whose plan was asked for.
#[derive(Clone, PartialEq)]
struct PlanRequest {
    sql: String,
    connection: String,
    /// Run it in full to time it, rather than only estimate it.
    measure: bool,
}

pub struct ConsoleView {
    editor: Entity<EditorState>,
    running: bool,
    /// Outcome of the last statement that finished.
    outcome: Option<QueryOutcome>,
    /// New rows waiting in the table the last write was for, its own
    /// included.
    waiting: usize,
    tab: Tab,
    /// The last plan asked for, and what came back.
    plan: Option<(PlanRequest, PlanOutcome)>,
    /// The plan being asked for.
    explaining: Option<PlanRequest>,
    history: Vec<HistoryEntry>,
    saved: saved::Saved,
    /// History entry loaded in the editor, if the text was not edited since.
    active_history: Option<String>,
    /// Clearing the history asks first: it can't be undone.
    clearing: bool,
    history_scroll: UniformListScrollHandle,
    /// Text to put in the editor at the next render (setting it needs a
    /// window, which background callbacks don't have).
    pending_text: Option<String>,
    /// The saved connections, in the explorer's order.
    connections: Vec<(String, Environment)>,
    /// Connection of the last table opened, which statements run on unless
    /// one was picked. Empty until a table is opened.
    followed: String,
    /// Connection picked by hand: opening a table no longer changes it.
    picked: Option<String>,
    /// The connection picker is open.
    picking: bool,
    /// When a press outside the picker closed it: on its own button, that
    /// press's click must not open it again.
    picker_closed: Option<Instant>,
    /// Connection the last statement was sent to, still the one to cancel it
    /// on when another was picked since.
    ran_on: String,
    /// Vertical scroll of the result rows, which are virtualized.
    rows_scroll: UniformListScrollHandle,
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}

impl ConsoleView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).language("sql").indent_guides(false));
        // A plan shown says when it is no longer the one of this text, a saved
        // query when it has edits.
        cx.observe(&editor, |this: &mut Self, _, cx| {
            if this.tab == Tab::Plan || this.saved.opened.is_some() {
                cx.notify();
            }
        })
        .detach();
        // Opens on the most recent statement. Not run: it may be heavy, on a
        // production database, and nobody asked for it.
        backend::spawn(
            cx,
            |b| (b.query_history(), b.saved_queries()),
            |this: &mut Self, (history, saved), cx| {
                this.history = history;
                this.saved.names = saved;
                if let Some(first) = this.history.first().cloned() {
                    this.active_history = Some(first.id);
                    this.pending_text = Some(first.sql);
                }
                cx.notify();
            },
        );
        Self {
            editor,
            running: false,
            outcome: None,
            waiting: 0,
            tab: Tab::Result,
            plan: None,
            explaining: None,
            history: vec![],
            saved: saved::Saved::new(window, cx),
            active_history: None,
            clearing: false,
            history_scroll: UniformListScrollHandle::new(),
            pending_text: None,
            connections: vec![],
            followed: String::new(),
            picked: None,
            picking: false,
            picker_closed: None,
            ran_on: String::new(),
            rows_scroll: UniformListScrollHandle::new(),
        }
    }

    /// Put `sql` in the editor and run it.
    pub fn load_and_run(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_text = None;
        self.leave_saved(cx);
        self.set_text(sql, window, cx);
        self.active_history = self.history.iter().find(|h| h.sql == sql).map(|h| h.id.clone());
        self.run(cx);
    }

    fn set_text(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sql = sql.to_string();
        self.editor.update(cx, |e, cx| e.set_value(sql, window, cx));
    }

    /// Run what is in the editor.
    fn run(&mut self, cx: &mut Context<Self>) {
        let sql = self.editor.read(cx).value().to_string();
        self.run_sql(sql, cx);
    }

    /// The connection the next statements run on: the one picked, else the
    /// one of the last table opened, else the first saved one. Empty only
    /// while the connections load.
    pub fn connection(&self) -> &str {
        match &self.picked {
            Some(name) => name,
            None if self.followed.is_empty() => self.connections.first().map_or("", |(name, _)| name),
            None => &self.followed,
        }
    }

    /// Ask the server to stop the running statement. The run then ends with
    /// Postgres's cancel error, like any failed statement.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        let connection = match &self.explaining {
            _ if self.running => self.ran_on.clone(),
            Some(asked) => asked.connection.clone(),
            None => return,
        };
        backend::spawn(cx, move |b| b.cancel_query(&connection), |_this: &mut Self, result, _cx| {
            if let Err(e) = result {
                tracing::warn!("couldn't cancel the statement: {e:#}");
            }
        });
    }

    /// The saved connections to choose from.
    pub fn set_connections(&mut self, connections: Vec<(String, Environment)>, cx: &mut Context<Self>) {
        self.connections = connections;
        cx.notify();
    }

    /// A table of `connection` was opened: run the next statements there,
    /// unless a connection was picked by hand.
    pub fn follow(&mut self, connection: String, cx: &mut Context<Self>) {
        self.followed = connection;
        cx.notify();
    }

    /// Whether it has a connection to follow yet.
    pub fn follows(&self) -> bool {
        !self.followed.is_empty()
    }

    /// Run the next statements on `connection` whatever table is opened, or
    /// (`None`) go back to following the open table.
    fn pick(&mut self, connection: Option<String>, cx: &mut Context<Self>) {
        self.picked = connection;
        self.picking = false;
        cx.notify();
    }

    pub fn rename_connection(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        for name in [Some(&mut self.followed), self.picked.as_mut(), Some(&mut self.ran_on)].into_iter().flatten() {
            if name == old {
                *name = new.to_string();
            }
        }
        for (name, _) in &mut self.connections {
            if name == old {
                *name = new.to_string();
            }
        }
        for asked in self.plan.as_mut().map(|(asked, _)| asked).into_iter().chain(self.explaining.as_mut()) {
            if asked.connection == old {
                asked.connection = new.to_string();
            }
        }
        cx.notify();
    }

    pub fn forget_connection(&mut self, name: &str, cx: &mut Context<Self>) {
        self.connections.retain(|(n, _)| n != name);
        if self.followed == name {
            self.followed.clear();
        }
        if self.picked.as_deref() == Some(name) {
            self.picked = None;
        }
        cx.notify();
    }

    /// A statement is being timed: it runs, like one from the editor.
    fn measuring(&self) -> bool {
        self.explaining.as_ref().is_some_and(|asked| asked.measure)
    }

    /// Whether `asked` is for what the editor holds, on the connection
    /// selected.
    fn is_current(&self, asked: &PlanRequest, cx: &App) -> bool {
        asked.connection == self.connection() && asked.sql == self.editor.read(cx).value().trim()
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        // Estimating runs nothing: no need to be asked. Measuring does.
        let known = self.explaining.as_ref().or(self.plan.as_ref().map(|(asked, _)| asked));
        if tab == Tab::Plan && !self.running && !known.is_some_and(|asked| self.is_current(asked, cx)) {
            self.estimate(cx);
        }
        cx.notify();
    }

    /// Ask for the estimated plan of what is in the editor.
    fn estimate(&mut self, cx: &mut Context<Self>) {
        let sql = self.editor.read(cx).value().trim().to_string();
        if sql.is_empty() {
            self.plan = None;
            return cx.notify();
        }
        self.explain(PlanRequest { sql, connection: self.connection().to_string(), measure: false }, cx);
    }

    /// Run the statement whose plan is shown, to time its steps.
    fn measure(&mut self, cx: &mut Context<Self>) {
        if let Some((asked, _)) = &self.plan {
            self.explain(PlanRequest { measure: true, ..asked.clone() }, cx);
        }
    }

    fn explain(&mut self, asked: PlanRequest, cx: &mut Context<Self>) {
        // One statement at a time, so that "Cancel" stops the right one.
        if self.running || self.measuring() {
            return;
        }
        self.explaining = Some(asked.clone());
        cx.notify();
        let ask = {
            let asked = asked.clone();
            move |b: &dyn Backend| b.explain(&asked.connection, &asked.sql, asked.measure)
        };
        backend::spawn(cx, ask, move |this: &mut Self, result, cx| {
            // Renaming its connection changes the request kept, not this one.
            let same = |now: &PlanRequest| (&now.sql, now.measure) == (&asked.sql, asked.measure);
            // Another was asked for since: its answer is on the way.
            let Some(asked) = this.explaining.take_if(|now| same(now)) else { return };
            let outcome = result.unwrap_or_else(|e| PlanOutcome::Failed(failure(format!("{e:#}"))));
            this.plan = Some((asked, outcome));
            cx.notify();
        });
    }

    fn run_sql(&mut self, sql: String, cx: &mut Context<Self>) {
        if self.measuring() {
            return;
        }
        self.running = true;
        self.tab = Tab::Result;
        cx.notify();
        let connection = self.connection().to_string();
        self.ran_on = connection.clone();
        let run = move |b: &dyn Backend| {
            let result = b.run_sql(&connection, &sql);
            (result, b.query_history(), sql)
        };
        backend::spawn(cx, run, |this: &mut Self, (result, history, sql), cx| {
            this.running = false;
            this.set_history(history);
            // Just recorded, so on top, unless it never got to run. The
            // editor may hold something else by now.
            if this.editor.read(cx).value() == sql {
                this.active_history = this.history.first().filter(|h| h.sql == sql).map(|h| h.id.clone());
            }
            this.outcome = Some(result.unwrap_or_else(|e| {
                // A transport error (connection lost…) shows like a server error.
                QueryOutcome::Failed(failure(format!("{e:#}")))
            }));
            if let Some(QueryOutcome::Intercepted { draft, .. }) = &this.outcome
                && draft.changed_rows() > 0
            {
                cx.emit(ConsoleEvent::Drafted(draft.clone()));
            }
            this.rows_scroll.scroll_to_item(0, ScrollStrategy::Top);
            if this.tab == Tab::Plan {
                // Opened while the statement ran.
                this.show_tab(Tab::Plan, cx);
            }
            cx.notify();
        });
    }

    fn set_history(&mut self, history: Vec<HistoryEntry>) {
        self.history = history;
        self.clearing = false;
    }

    /// Read the history again, its times are relative to now, and the saved
    /// queries: their folder is open to other tools.
    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| (b.query_history(), b.saved_queries()), |this: &mut Self, (history, saved), cx| {
            this.set_history(history);
            this.saved.names = saved;
            cx.notify();
        });
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| (b.clear_history(), b.query_history()), |this: &mut Self, (result, history), cx| {
            this.set_history(history);
            if let Err(e) = result {
                this.outcome = Some(QueryOutcome::Failed(failure(format!("The history couldn't be cleared: {e:#}"))));
            }
            cx.notify();
        });
    }

    /// The last write joined the drafts of its table, where `new_rows` rows
    /// now wait to be inserted.
    pub fn draft_staged(&mut self, new_rows: usize, cx: &mut Context<Self>) {
        self.waiting = new_rows;
        cx.notify();
    }

    /// The last write couldn't join the drafts of its table: say why instead.
    pub fn draft_refused(&mut self, why: String, cx: &mut Context<Self>) {
        self.outcome = Some(QueryOutcome::Failed(failure(why)));
        cx.notify();
    }

    /// Collapse runs of spaces inside each line, keeping indentation.
    fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.editor.read(cx).value().to_string();
        let formatted = sql
            .lines()
            .map(|line| {
                let indent = line.len() - line.trim_start().len();
                format!("{}{}", &line[..indent], line.split_whitespace().collect::<Vec<_>>().join(" "))
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.set_text(&formatted, window, cx);
    }

    /// Apply the server's "did you mean" fix to the first occurrence, then run.
    fn apply_suggestion(&mut self, from: &str, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.editor.read(cx).value().to_string();
        let fixed = sql.replacen(from, to, 1);
        self.set_text(&fixed, window, cx);
        self.run(cx);
    }

    // ------------------------------------------------------------ rendering

    /// The connection statements run on, in the color of its environment, and
    /// the list to pick another.
    fn render_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.connection().to_string();
        let environment = self.connections.iter().find(|(name, _)| *name == current).map(|(_, env)| *env);
        let color = environment.map_or(FAINT, env_color);
        let name = if current.is_empty() { "No connection".to_string() } else { current.clone() };
        let about = if self.picked.is_some() { "Statements run here, whatever table is open" } else { "Statements run on the connection of the open table" };
        div()
            .relative()
            .min_w_0()
            .child(
                div()
                    .id("console-connection")
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .bg(ca(color << 8 | 0x17))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(color << 8 | 0x2B)))
                    .text_size(px(12.5))
                    .child(led(color, 7.))
                    .child(div().min_w_0().max_w(px(220.)).truncate().text_color(c(STRONG)).child(name))
                    .children(environment.map(|env| div().flex_none().text_size(px(11.5)).text_color(c(color)).child(env.label())))
                    .child(icon(IconName::ChevronsUpDown, 12., DIM))
                    .tooltip(tip(about))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let just_closed = this.picker_closed.take().is_some_and(|at| at.elapsed() < Duration::from_millis(300));
                        this.picking = !this.picking && !just_closed;
                        cx.notify();
                    })),
            )
            .when(self.picking, |d| {
                let rows = self.connections.iter().map(|(name, env)| {
                    let picked = name.clone();
                    menu_row(SharedString::from(format!("console-on-{name}")), *name == current)
                        .test_support()
                        .child(led(env_color(*env), 7.))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .child(div().flex_none().text_size(px(11.5)).text_color(c(DIM)).child(env.label()))
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(picked.clone()), cx)))
                });
                let panel = popover()
                    .w(px(260.))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.picking = false;
                        this.picker_closed = Some(Instant::now());
                        cx.notify();
                    }))
                    .child(lab("Run on").px(px(8.)).pt(px(5.)).pb(px(4.)))
                    .child(div().id("console-connections").max_h(px(330.)).overflow_y_scrollbar().children(rows).when(self.picked.is_some(), |d| {
                        d.child(div().my(px(4.)).h(px(1.)).bg(c(DIVIDER))).child(
                            menu_row("console-follow", false)
                                .test_support()
                                .child("Follow the open table")
                                .on_click(cx.listener(|this, _, _, cx| this.pick(None, cx))),
                        )
                    }));
                d.child(
                    div()
                        .absolute()
                        .top(px(30.))
                        .left_0()
                        .child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(appear(panel, "console-picker"))).with_priority(1)),
                )
            })
    }

    /// The result grid. Only the rows in view are built (up to 1,000 rows
    /// can come back), and each cell shows a bounded preview of its value.
    fn render_rows(&self, rs: &ResultSet, cx: &mut Context<Self>) -> AnyElement {
        let total: f32 = rs.columns.iter().map(result_width).sum();
        div()
            .id("result-grid")
            .size_full()
            .overflow_x_scrollbar()
            .child(
                div()
                    .w(px(total))
                    .h_full()
                    .flex()
                    .flex_col()
                    .font_family(mono())
                    .text_size(px(12.))
                    .child(
                        div().flex().flex_none().h(px(30.)).border_b_1().border_color(c(DIVIDER)).children(
                            rs.columns.iter().map(|col| {
                                div()
                                    .w(px(result_width(col)))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .when(col.is_number(), |d| d.justify_end())
                                    .gap(px(6.))
                                    .px(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(CELL))
                                    .child(col.name.clone())
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(c(DIM))
                                            .child(col.ty.clone()),
                                    )
                            }),
                        ),
                    )
                    .child(
                        div().id("result-rows").flex_1().min_h_0().vertical_scrollbar(&self.rows_scroll).child(
                            uniform_list(
                                "result-rows-list",
                                rs.rows.len(),
                                cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                                    let Some(QueryOutcome::Rows(rs)) = &this.outcome else { return vec![] };
                                    range.filter_map(|i| rs.rows.get(i).map(|row| result_row(&rs.columns, row))).collect::<Vec<_>>()
                                }),
                            )
                            .size_full()
                            .track_scroll(&self.rows_scroll),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// The plan of the statement in the editor: how it was obtained and what
    /// to do next, then its steps.
    fn render_plan(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((asked, outcome)) = &self.plan else {
            return div()
                .pt(px(48.))
                .child(empty_state(IconName::SquareTerminal, "No plan yet", "Write a query: its plan shows here, without running it."))
                .into_any_element();
        };
        let current = self.is_current(asked, cx);
        let plan = match outcome {
            PlanOutcome::Plan(plan) => Some(plan),
            _ => None,
        };
        let about = match plan.map(|p| p.timing) {
            _ if !current => "The statement or its connection changed since.".to_string(),
            Some(Some(t)) => format!("Measured by running it in full, read-only: {} ms, and {} ms to plan it.", millis(t.execution_ms), millis(t.planning_ms)),
            Some(None) => "Estimated by Postgres: nothing was run.".to_string(),
            None => String::new(),
        };
        let action = if !current || matches!(outcome, PlanOutcome::Failed(_)) {
            Some(small_btn("plan-again", "Explain again", false).test_support().on_click(cx.listener(|this, _, _, cx| this.estimate(cx))))
        } else {
            plan.map(|p| {
                small_btn("plan-measure", if p.timing.is_some() { "Measure again" } else { "Measure" }, false)
                    .test_support()
                    .tooltip(tip("Run the whole statement, read-only, to time each step"))
                    .on_click(cx.listener(|this, _, _, cx| this.measure(cx)))
            })
        };
        let bar = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(28.))
            .px(px(PAD))
            .pt(px(10.))
            .child(text(about, 12., MUTED).flex_1().min_w_0())
            .children(action);
        let body = match outcome {
            PlanOutcome::Plan(plan) => plan_steps(plan).into_any_element(),
            PlanOutcome::Unavailable(why) => div().pt(px(36.)).child(empty_state(IconName::SquareTerminal, "No plan to show", why.clone())).into_any_element(),
            PlanOutcome::Failed(e) => self.render_error(e, cx),
        };
        div().child(bar).child(div().when(!current, |d| d.opacity(0.6)).child(body)).into_any_element()
    }

    fn render_error(&self, e: &QueryError, cx: &mut Context<Self>) -> AnyElement {
        let title = match e.line {
            Some(l) => format!("Syntax error on line {l}"),
            None => "The query failed".into(),
        };
        div()
            .mx(px(PAD))
            .my(px(16.))
            .child(
                notice(RED_WASH, Some(RED_EDGE))
                    .child(div().text_color(c(RED_SOFT)).font_weight(FontWeight::MEDIUM).child(title))
                    .child(mono_text(format!("ERROR: {}", e.message), 12., TEXT))
                    .children(e.suggestion.clone().map(|(from, to)| {
                        let label = to.clone();
                        div()
                            .flex()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .text_color(c(MUTED))
                            .child("Did you mean")
                            .child(
                                div()
                                    .id("apply-suggestion")
                                    .font_family(mono())
                                    .text_color(c(ACCENT2))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(c(ACCENT)))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply_suggestion(&from, &to, window, cx)
                                    })),
                            )
                            .child("?")
                    })),
            )
            .into_any_element()
    }

    fn render_intercepted(&self, table: &TableRef, draft: &DraftProposal, cx: &mut Context<Self>) -> AnyElement {
        let added = draft.rows.iter().filter(|r| matches!(r.action, DraftAction::Insert(_))).count();
        let (title, about) = match draft.changed_rows() {
            n if added > 0 => {
                let rows = if n == 1 { "1 new row is".into() } else { format!("{n} new rows are") };
                let mut about = format!("The console never writes directly. {rows} in the {table} draft, waiting for you to apply {}.", if n == 1 { "it" } else { "them" });
                // Run twice, an INSERT adds its rows twice.
                if self.waiting > added {
                    about.push_str(&format!(" With the ones already there, {} new rows wait.", self.waiting));
                }
                ("This write is now a draft", about)
            }
            0 => ("Nothing to change", format!("This would change no row of {table}: none matches, or they already hold these values. No draft was made.")),
            n => (
                "This write is now a draft",
                format!(
                    "The console never writes directly. {} in the {table} draft, waiting for you to apply {}.",
                    if n == 1 { "1 row is".into() } else { format!("{n} rows are") },
                    if n == 1 { "it" } else { "them" },
                ),
            ),
        };
        let table = table.clone();
        div()
            .mx(px(PAD))
            .my(px(16.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(ca(ACCENT_EDGE))
                    .bg(ca(ACCENT_WASH))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(320.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_color(c(ACCENT_SOFT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(text(about, 12., MUTED)),
                    )
                    .when(draft.changed_rows() > 0, |d| {
                        d.child(
                            btn_primary("view-grid", "View in grid")
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ConsoleEvent::ViewDrafts(table.clone())))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut results = div().id("results").flex_1().min_h_0().overflow_scrollbar();
        if self.running || (self.tab == Tab::Plan && self.explaining.is_some()) {
            return results
                .child(div().px(px(PAD)).py(px(16.)).flex().flex_col().gap(px(10.)).children(
                    [60., 85., 72., 90., 55., 80.].into_iter().map(|w| {
                        div().h(px(14.)).w(relative(w / 100.)).rounded(px(6.)).bg(c(ITEM_HOVER))
                    }),
                ))
                .into_any_element();
        }
        if self.tab == Tab::Plan {
            // Steps shrink to the width there is: only down.
            return div().id("results").flex_1().min_h_0().overflow_y_scrollbar().child(self.render_plan(cx)).into_any_element();
        }
        let Some(outcome) = &self.outcome else {
            return results
                .child(div().pt(px(48.)).child(empty_state(
                    IconName::SquareTerminal,
                    "No result yet",
                    "Write a query or pick one from the history, then run it with ⌘↵.",
                )))
                .into_any_element();
        };
        results = match (self.tab, outcome) {
            (Tab::Messages, o) => results.child(
                div()
                    .px(px(PAD))
                    .py(px(14.))
                    .font_family(mono())
                    .text_size(px(12.))
                    .line_height(px(21.6))
                    .text_color(c(MUTED))
                    .child(o.messages()),
            ),
            (_, QueryOutcome::Rows(rs)) => {
                // The grid scrolls itself, rows virtualized.
                return div().id("results").flex_1().min_h_0().child(self.render_rows(rs, cx)).into_any_element();
            }
            (_, QueryOutcome::Failed(e)) => results.child(self.render_error(e, cx)),
            (_, QueryOutcome::Intercepted { table, draft, .. }) => {
                // Never sideways: a long message wraps instead of pushing the
                // button out.
                let message = self.render_intercepted(table, draft, cx);
                return div().id("results").flex_1().min_h_0().overflow_y_scrollbar().child(message).into_any_element();
            }
        };
        results.into_any_element()
    }

    fn render_history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div().flex().flex_none().items_center().gap(px(4.)).h(px(26.)).px(px(8.)).child(lab("History")).child(div().flex_1());
        let header = if self.clearing {
            header
                .child(small_btn("clear-cancel", "Cancel", false).test_support().on_click(cx.listener(|this, _, _, cx| {
                    this.clearing = false;
                    cx.notify();
                })))
                .child(small_btn("clear-confirm", "Clear all", true).test_support().on_click(cx.listener(|this, _, _, cx| this.clear_history(cx))))
        } else {
            header.when(!self.history.is_empty(), |d| {
                d.child(small_btn("clear-history", "Clear…", false).test_support().on_click(cx.listener(|this, _, _, cx| {
                    this.clearing = true;
                    cx.notify();
                })))
            })
        };
        // Up to 500 entries: only the ones in view are built.
        let list = uniform_list(
            "history-list",
            self.history.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                range.filter_map(|i| this.history.get(i).cloned()).map(|h| this.render_entry(h, cx)).collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.history_scroll);
        div()
            .id("history")
            .size_full()
            .px(px(8.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(header)
            .child(if self.history.is_empty() {
                div().flex_1().min_h_0().px(px(8.)).child(text("What you run shows up here.", 12., SUBTLE)).into_any_element()
            } else {
                div().id("history-rows").flex_1().min_h_0().vertical_scrollbar(&self.history_scroll).child(list).into_any_element()
            })
            .child(self.render_saved(cx))
    }

    /// One statement of the history: its first line, then where it ran, when
    /// and how it went.
    fn render_entry(&self, h: HistoryEntry, cx: &mut Context<Self>) -> AnyElement {
        let on = self.active_history.as_deref() == Some(&h.id);
        let detail_color = match h.status {
            HistoryStatus::Ok => SUBTLE,
            HistoryStatus::Failed => RED_SOFT,
            HistoryStatus::Drafted => ACCENT2,
        };
        let detail = format!("{} · {}", h.connection, h.detail);
        div()
            // Rows of a uniform list all have one height, gap included.
            .h(px(48.))
            .w_full()
            .pb(px(2.))
            .child(
                div()
                    .id(SharedString::from(format!("hist-{}", h.id)))
                    .test_support()
                    .size_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(2.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if on { c(ITEM_SEL) } else { ca(0) })
                    .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                    .child(div().truncate().font_family(mono()).text_size(px(12.)).text_color(c(TEXT)).child(h.title))
                    .child(text(detail.clone(), 11.5, detail_color).truncate())
                    .tooltip(tip(detail))
                    // The connection stays the console's own: running there
                    // what ran elsewhere is for the user to choose.
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.leave_saved(cx);
                        this.set_text(&h.sql, window, cx);
                        this.active_history = Some(h.id.clone());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

impl CommandTarget for ConsoleView {
    fn handle_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Submit => {
                self.run(cx);
                true
            }
            Command::Apply => {
                self.save_query(window, cx);
                true
            }
            Command::SaveAs => {
                self.save_query_as(window, cx);
                true
            }
            Command::Dismiss if self.picking => {
                self.picking = false;
                cx.notify();
                true
            }
            Command::Dismiss => self.dismiss_saved(window, cx),
            _ => false,
        }
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The first history entry arrives from a background task without a
        // window; it is written into the editor on the next render.
        if let Some(sql) = self.pending_text.take()
            && self.editor.read(cx).value().is_empty()
        {
            self.set_text(&sql, window, cx);
        }
        let summary = if self.running {
            "Running…".to_string()
        } else if self.measuring() {
            "Measuring…".to_string()
        } else if self.tab == Tab::Plan {
            // It sums up the result, not the plan.
            String::new()
        } else {
            let summary = self.outcome.as_ref().map(|o| o.summary()).unwrap_or_default();
            // These rows aren't from the connection the header now names.
            if self.outcome.is_some() && !self.ran_on.is_empty() && self.ran_on != self.connection() {
                format!("From {} · {summary}", self.ran_on)
            } else {
                summary
            }
        };

        let header = pane_header()
            .pr(px(10.))
            .gap(px(8.))
            .child(heading("SQL console", 14.).flex_none())
            .child(self.render_picker(cx))
            .child(div().flex_1())
            .child(btn("save-query", "Save").tooltip("⌘S").on_click(cx.listener(|this, _, window, cx| this.save_query(window, cx))))
            .child(btn("format", "Format").on_click(cx.listener(|this, _, window, cx| this.format(window, cx))))
            .child(if self.running || self.measuring() {
                btn("cancel-query", "Cancel").on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
            } else {
                btn_primary("run", "Run").icon(IconName::Play).tooltip("⌘↵").on_click(cx.listener(|this, _, _, cx| this.run(cx)))
            });

        let tabs = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(40.))
            .px(px(12.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(seg_group().children([(Tab::Result, "Result"), (Tab::Plan, "Query plan"), (Tab::Messages, "Messages")].into_iter().map(
                |(tab, label)| {
                    seg(label, label, self.tab == tab)
                        .test_support()
                        .h(px(22.))
                        .text_size(px(12.))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
                },
            )))
            .child(text(summary, 12., SUBTLE).ml_auto().min_w_0().truncate());

        div()
            .size_full()
            .child(
                div()
                    .size_full()
                    .flex()
                    .gap(px(GAP))
                    .child(
                        pane()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(header)
                            .child(
                                div()
                                    .flex_none()
                                    .h(relative(0.38))
                                    .min_h(px(140.))
                                    .px(px(6.))
                                    .py(px(8.))
                                    .border_b_1()
                                    .border_color(c(DIVIDER))
                                    .child(Editor::new(&self.editor).appearance(false).h_full().font_family(mono()).text_size(px(13.))),
                            )
                            .child(tabs)
                            .child(self.render_results(cx)),
                    )
                    .child(pane().w(px(248.)).flex_none().h_full().child(self.render_history(cx))),
            )
    }
}

/// An error that doesn't come from the statement's text.
fn failure(message: String) -> QueryError {
    QueryError { message, line: None, context: String::new(), suggestion: None, elapsed_ms: 0 }
}

/// Milliseconds, more precise the shorter: `0.31`, `12.4`, `1,204`.
fn millis(ms: f64) -> String {
    match ms {
        ms if ms < 10. => format!("{ms:.2}"),
        ms if ms < 100. => format!("{ms:.1}"),
        ms => thousands(ms.round() as u64),
    }
}

/// The steps of a plan, indented under the one they feed, with the rows they
/// give and their share of the work.
fn plan_steps(plan: &QueryPlan) -> Div {
    let measured = plan.timing.is_some();
    let rows = |n: f64| thousands(n.round() as u64);
    let cell = |w: f32| div().w(px(w)).flex_none().flex().justify_end();
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(26.))
        .child(lab("Step").flex_1())
        .child(cell(100.).child(lab(if measured { "Rows" } else { "Rows, est." })))
        .when(measured, |d| d.child(cell(100.).child(lab("Expected"))))
        .child(cell(120.).child(lab(if measured { "Time" } else { "Cost" })));
    div()
        .px(px(PAD))
        .pb(px(14.))
        .child(head)
        .children(plan.nodes.iter().enumerate().map(|(i, n)| {
            let percent = (n.share * 100.).round();
            let color = if n.costly { YELLOW } else { SUBTLE };
            div()
                .id(("plan-step", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(30.))
                .border_t_1()
                .border_color(c(ROWLINE))
                .font_family(mono())
                .text_size(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        // Past some depth the names would have no room left.
                        .pl(px(n.depth.min(12) as f32 * 16.))
                        .when(n.depth > 0, |d| d.child(icon(IconName::CornerDownRight, 13., FAINT)))
                        .child(div().flex_none().text_color(c(BRIGHT)).child(n.node.clone()))
                        .child(div().min_w_0().truncate().text_color(c(SUBTLE)).child(cell_preview(&n.detail))),
                )
                .child(cell(100.).text_color(c(CELL)).child(rows(n.actual_rows.unwrap_or(n.estimated_rows))))
                .when(measured, |d| d.child(cell(100.).text_color(c(SUBTLE)).child(rows(n.estimated_rows))))
                .child(
                    cell(120.)
                        .items_center()
                        .gap(px(8.))
                        .child(div().w(px(60.)).h(px(4.)).rounded_full().bg(c(ITEM_HOVER)).child(div().h_full().rounded_full().w(relative(n.share as f32)).bg(c(color))))
                        .child(div().w(px(40.)).flex().justify_end().text_color(c(color)).child(format!("{percent}%"))),
                )
                .when(!n.detail.is_empty(), |d| d.tooltip(tip(n.detail.clone())))
        }))
        .children(plan.notes.iter().map(|note| div().mt(px(10.)).child(text(note.clone(), 12., MUTED))))
}

fn result_width(c: &Column) -> f32 {
    match c.kind {
        ColumnKind::Timestamp => 240.,
        ColumnKind::Number if c.name == "id" => 100.,
        ColumnKind::Number => 150.,
        _ => 200.,
    }
}

/// One row of the result grid.
fn result_row(columns: &[Column], row: &strata_core::table::Row) -> AnyElement {
    div()
        .flex()
        .h(px(28.))
        .children(row.values.iter().zip(columns).map(|(v, col)| {
            let (t, color) = match v {
                None => (SharedString::from("NULL"), FAINT),
                Some(s) => (cell_preview(s), if col.is_number() { BRIGHT } else { CELL }),
            };
            div()
                .w(px(result_width(col)))
                .flex_none()
                .flex()
                .items_center()
                .when(col.is_number(), |d| d.justify_end())
                .px(px(12.))
                .overflow_hidden()
                .border_b_1()
                .border_color(c(ROWLINE))
                .text_color(c(color))
                .when(v.is_none(), |d| d.italic())
                .child(div().truncate().child(t))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, AppContext, Context, Entity, SharedString, TestAppContext, Window, WindowBounds, WindowOptions, px, size};

    // Not `*`: it would bring gpui's own `test` attribute.
    use super::ConsoleView;
    use crate::app::keymap::Command;
    use crate::views::CommandTarget;
    use crate::backend::{self, MockBackend};
    use strata_core::connection::Environment;
    use strata_core::plan::PlanOutcome;

    fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ConsoleView>) {
        let opened = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::ui::theme::install(cx);
            backend::install(MockBackend::new(), cx);
            let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1200.), px(800.)) };
            gpui_kit::open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                cx,
                |window, cx| cx.new(|cx| ConsoleView::new(window, cx)),
            )
        });
        let (window, view) = cx.foreground_executor().block_test(opened).expect("open test window");
        cx.run_until_parked();
        (window, view)
    }

    fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| window.render_frame(cx)).unwrap();
    }

    fn click(window: AnyWindowHandle, id: &str, cx: &mut TestAppContext) {
        let id = SharedString::from(id.to_string());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        draw(window, cx);
    }

    #[gpui_kit::test]
    fn the_history_follows_what_runs(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        draw(window, cx);
        let text = |cx: &mut TestAppContext| view.read_with(cx, |v, cx| v.editor.read(cx).value().to_string());
        view.read_with(cx, |v, _| assert!(v.outcome.is_none() && !v.running, "the last statement isn't run again"));
        assert!(text(cx).starts_with("SELECT date_trunc"), "but it is there to run");

        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.follow("staging".into(), cx);
                v.load_and_run("SELECT 42", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!((v.history[0].sql.as_str(), v.history[0].connection.as_str()), ("SELECT 42", "staging"));
            assert_eq!(v.active_history.as_ref(), Some(&v.history[0].id));
        });

        // Picking one that ran elsewhere brings its text, not its connection.
        click(window, "hist-idle", cx);
        assert!(text(cx).starts_with("SELECT id, email"));
        view.read_with(cx, |v, _| assert_eq!((v.connection(), v.active_history.as_deref()), ("staging", Some("idle"))));

        // Clearing asks first.
        click(window, "clear-history", cx);
        click(window, "clear-cancel", cx);
        assert_eq!(view.read_with(cx, |v, _| v.history.len()), 5);
        click(window, "clear-history", cx);
        click(window, "clear-confirm", cx);
        assert_eq!(view.read_with(cx, |v, _| v.history.len()), 0);
        assert!(text(cx).starts_with("SELECT id, email"), "the editor keeps its text");
    }

    #[gpui_kit::test]
    fn a_picked_connection_stays_until_it_is_let_go(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let on = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.connection().to_string());
        let follow = |name: &str, cx: &mut TestAppContext| view.update(cx, |v, cx| v.follow(name.into(), cx));
        let saved = [("localhost", Environment::Local), ("staging", Environment::Staging), ("prod-eu", Environment::Prod)];
        view.update(cx, |v, cx| v.set_connections(saved.map(|(n, e)| (n.to_string(), e)).into(), cx));
        assert_eq!(on(cx), "localhost", "the first one, until a table is opened");
        follow("staging", cx);
        assert_eq!(on(cx), "staging");

        // The button opens the list, and closes it.
        let listed = |cx: &mut TestAppContext| cx.update_window(window, |_, window, _| window.try_find("console-on-prod-eu").is_some()).unwrap();
        click(window, "console-connection", cx);
        assert!(listed(cx));
        click(window, "console-connection", cx);
        assert!(!listed(cx));

        click(window, "console-connection", cx);
        assert!(listed(cx));
        click(window, "console-on-prod-eu", cx);
        assert!(!listed(cx));
        follow("localhost", cx);
        assert_eq!(on(cx), "prod-eu", "opening a table doesn't change it");
        cx.update_window(window, |_, window, cx| view.update(cx, |v, cx| v.load_and_run("SELECT 42", window, cx))).unwrap();
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!((v.history[0].connection.as_str(), v.ran_on.as_str()), ("prod-eu", "prod-eu")));

        view.update(cx, |v, cx| v.rename_connection("prod-eu", "prod", cx));
        assert_eq!(on(cx), "prod");

        click(window, "console-connection", cx);
        click(window, "console-follow", cx);
        assert_eq!(on(cx), "localhost", "the table opened meanwhile");

        view.update(cx, |v, cx| v.pick(Some("prod".into()), cx));
        view.update(cx, |v, cx| v.forget_connection("prod", cx));
        assert_eq!(on(cx), "localhost");
    }

    #[gpui_kit::test]
    fn a_plan_is_estimated_then_measured_on_request(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        // (measured, for the text in the editor)
        let shown = |cx: &mut TestAppContext| {
            view.read_with(cx, |v, cx| {
                let (asked, PlanOutcome::Plan(plan)) = v.plan.as_ref()? else { return None };
                assert_eq!(asked.measure, plan.timing.is_some());
                Some((asked.measure, v.is_current(asked, cx)))
            })
        };
        let there = |id: &'static str, cx: &mut TestAppContext| cx.update_window(window, |_, window, _| window.try_find(id).is_some()).unwrap();
        let type_in = |sql: &str, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| view.update(cx, |v, cx| v.set_text(sql, window, cx))).unwrap();
            cx.run_until_parked();
            draw(window, cx);
        };
        draw(window, cx);
        let before = view.read_with(cx, |v, _| v.history.len());

        click(window, "Query plan", cx);
        assert_eq!(shown(cx), Some((false, true)));
        view.read_with(cx, |v, _| assert!(v.outcome.is_none() && v.history.len() == before, "nothing ran"));
        click(window, "plan-measure", cx);
        assert_eq!(shown(cx), Some((true, true)));

        // Another text: the plan says so, and isn't measured by mistake.
        type_in("SELECT 42", cx);
        assert_eq!(shown(cx), Some((true, false)));
        assert!(there("plan-again", cx) && !there("plan-measure", cx));
        click(window, "plan-again", cx);
        assert_eq!(shown(cx), Some((false, true)), "never measured without being asked");

        // So does another connection.
        view.update(cx, |v, cx| v.pick(Some("prod-eu".into()), cx));
        assert_eq!(shown(cx), Some((false, false)));
        click(window, "Query plan", cx);
        view.read_with(cx, |v, _| assert_eq!(v.plan.as_ref().unwrap().0.connection, "prod-eu"));
        view.update(cx, |v, cx| v.rename_connection("prod-eu", "prod", cx));
        assert_eq!(shown(cx), Some((false, true)));

        type_in("DELETE FROM users", cx);
        click(window, "plan-again", cx);
        view.read_with(cx, |v, _| assert!(matches!(v.plan, Some((_, PlanOutcome::Unavailable(_))))));
        assert!(!there("plan-measure", cx) && !there("plan-again", cx));
    }

    #[gpui_kit::test]
    fn nothing_else_runs_while_a_plan_is_measured(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        click(window, "Query plan", cx);
        view.update(cx, |v, cx| {
            v.measure(cx);
            assert!(v.measuring());
            v.run(cx);
            assert!(!v.running);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert!(!v.measuring() && v.plan.as_ref().unwrap().0.measure));
    }

    #[gpui_kit::test]
    fn queries_are_saved_opened_and_keep_their_edits(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let names = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.saved.names.clone());
        let opened = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.saved.opened.as_ref().map(|o| o.name.clone()));
        let text = |cx: &mut TestAppContext| view.read_with(cx, |v, cx| v.editor.read(cx).value().to_string());
        let there = |id: &'static str, cx: &mut TestAppContext| cx.update_window(window, |_, window, _| window.try_find(id).is_some()).unwrap();
        let act = |f: &dyn Fn(&mut ConsoleView, &mut Window, &mut Context<ConsoleView>), cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| view.update(cx, |v, cx| f(v, window, cx))).unwrap();
            cx.run_until_parked();
            draw(window, cx);
        };
        let press = |command: Command, cx: &mut TestAppContext| act(&|v, window, cx| assert!(v.handle_command(command, window, cx)), cx);
        let type_in = |sql: &str, cx: &mut TestAppContext| act(&|v, window, cx| v.set_text(sql, window, cx), cx);
        let name_it = |name: &str, cx: &mut TestAppContext| {
            act(&|v, window, cx| v.saved.name_input.update(cx, |i, cx| i.set_value(name.to_string(), window, cx)), cx);
            press(Command::Apply, cx);
        };
        draw(window, cx);
        assert_eq!(names(cx), ["inactive_users", "mrr_by_month"]);

        // A new one asks for a name, which must be free.
        click(window, "new-query", cx);
        assert_eq!(text(cx), "");
        type_in("SELECT 1", cx);
        press(Command::Apply, cx);
        name_it("mrr_by_month", cx);
        assert!(view.read_with(cx, |v, _| v.saved.error.is_some() && v.saved.naming.is_some()));
        name_it("one.sql", cx);
        assert_eq!((names(cx).len(), opened(cx).as_deref()), (3, Some("one")));
        assert!(!there("edited-one", cx));

        // Left for another text, its edits wait for it.
        type_in("SELECT 11", cx);
        assert!(there("edited-one", cx));
        click(window, "saved-inactive_users", cx);
        assert!(text(cx).starts_with("SELECT id, email") && there("edited-one", cx));
        click(window, "hist-typo", cx);
        assert_eq!(opened(cx), None, "the history isn't a saved query");
        click(window, "saved-one", cx);
        assert_eq!(text(cx), "SELECT 11");
        press(Command::Apply, cx);
        assert!(!there("edited-one", cx));
        let stored = |name: &str, cx: &mut TestAppContext| cx.update(|cx| backend::get(cx).read_query(name)).ok();
        assert_eq!(stored("one", cx).as_deref(), Some("SELECT 11"));

        // Changed by something else: kept, and ours goes under another name.
        cx.update(|cx| backend::get(cx).save_query("one", "elsewhere", Some("SELECT 11"))).unwrap();
        type_in("SELECT 12", cx);
        press(Command::Apply, cx);
        assert_eq!(stored("one", cx).as_deref(), Some("elsewhere"));
        press(Command::Apply, cx);
        assert_eq!((opened(cx).as_deref(), stored("one 2", cx).as_deref()), (Some("one 2"), Some("SELECT 12")));

        // Renaming follows it; Esc backs out of a rename.
        click(window, "rename-one 2", cx);
        press(Command::Dismiss, cx);
        assert!(view.read_with(cx, |v, _| v.saved.naming.is_none()));
        click(window, "rename-one 2", cx);
        name_it("two", cx);
        assert_eq!(opened(cx).as_deref(), Some("two"));

        // Deleting asks first, and leaves the text in the editor.
        click(window, "delete-two", cx);
        click(window, "delete-cancel", cx);
        assert!(names(cx).contains(&"two".to_string()));
        click(window, "delete-two", cx);
        click(window, "delete-confirm", cx);
        assert_eq!((names(cx).len(), opened(cx), text(cx).as_str()), (3, None, "SELECT 12"));
    }

    #[gpui_kit::test]
    fn cancel_goes_where_the_statement_runs(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        view.update(cx, |v, cx| v.follow("staging".into(), cx));
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.load_and_run("SELECT 42", window, cx);
                v.pick(Some("prod-eu".into()), cx);
                assert!(v.running);
                assert_eq!((v.connection(), v.ran_on.as_str()), ("prod-eu", "staging"));
            })
        })
        .unwrap();
        cx.run_until_parked();
    }
}
