//! SQL console: an editor, the result of the last statement (rows, query
//! plan, server messages) and the query history.
//!
//! Statements go to [`crate::backend::Backend::run_sql`]. Writes never run
//! from here: the backend intercepts them and turns them into a draft.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend::{self, Backend, HistoryEntry, HistoryStatus};
use strata_core::connection::Environment;
use strata_core::console::{QueryError, QueryOutcome, ResultSet};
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

pub struct ConsoleView {
    editor: Entity<EditorState>,
    running: bool,
    /// Outcome of the last statement that finished.
    outcome: Option<QueryOutcome>,
    /// New rows waiting in the table the last write was for, its own
    /// included.
    waiting: usize,
    tab: Tab,
    history: Vec<HistoryEntry>,
    saved: Vec<String>,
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
        // Opens on the most recent statement. Not run: it may be heavy, on a
        // production database, and nobody asked for it.
        backend::spawn(
            cx,
            |b| (b.query_history(), b.saved_queries()),
            |this: &mut Self, (history, saved), cx| {
                this.history = history;
                this.saved = saved;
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
            history: vec![],
            saved: vec![],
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
        if !self.running {
            return;
        }
        let connection = self.ran_on.clone();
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

    fn run_sql(&mut self, sql: String, cx: &mut Context<Self>) {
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
                QueryOutcome::Failed(QueryError {
                    message: format!("{e:#}"),
                    line: None,
                    context: String::new(),
                    suggestion: None,
                    elapsed_ms: 0,
                })
            }));
            if let Some(QueryOutcome::Intercepted { draft, .. }) = &this.outcome
                && draft.changed_rows() > 0
            {
                cx.emit(ConsoleEvent::Drafted(draft.clone()));
            }
            this.rows_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        });
    }

    fn set_history(&mut self, history: Vec<HistoryEntry>) {
        self.history = history;
        self.clearing = false;
    }

    /// Read the history again: its times are relative to now.
    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| b.query_history(), |this: &mut Self, history, cx| {
            this.set_history(history);
            cx.notify();
        });
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        backend::spawn(cx, |b| (b.clear_history(), b.query_history()), |this: &mut Self, (result, history), cx| {
            this.set_history(history);
            if let Err(e) = result {
                this.outcome = Some(QueryOutcome::Failed(QueryError {
                    message: format!("The history couldn't be cleared: {e:#}"),
                    line: None,
                    context: String::new(),
                    suggestion: None,
                    elapsed_ms: 0,
                }));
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
        self.outcome = Some(QueryOutcome::Failed(QueryError {
            message: why,
            line: None,
            context: String::new(),
            suggestion: None,
            elapsed_ms: 0,
        }));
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

    fn render_plan(&self, rs: &ResultSet) -> AnyElement {
        div()
            .px(px(PAD))
            .py(px(14.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .font_family(mono())
            .text_size(px(12.))
            .children(rs.plan.iter().enumerate().map(|(i, n)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(30.))
                    .pl(px(i as f32 * 22.))
                    .when(i > 0, |d| d.child(icon(IconName::CornerDownRight, 13., FAINT)))
                    .child(div().text_color(c(BRIGHT)).child(n.node.clone()))
                    .child(div().text_color(c(SUBTLE)).child(n.detail.clone()))
                    .child(
                        div()
                            .ml_auto()
                            .text_color(c(if n.costly { YELLOW } else { SUBTLE }))
                            .child(format!("{} ms", n.time_ms)),
                    )
            }))
            .children(
                rs.plan_note
                    .clone()
                    .map(|note| div().mt(px(10.)).font_family(sans()).child(text(note, 12., MUTED))),
            )
            .into_any_element()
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
        if self.running {
            return results
                .child(div().px(px(PAD)).py(px(16.)).flex().flex_col().gap(px(10.)).children(
                    [60., 85., 72., 90., 55., 80.].into_iter().map(|w| {
                        div().h(px(14.)).w(relative(w / 100.)).rounded(px(6.)).bg(c(ITEM_HOVER))
                    }),
                ))
                .into_any_element();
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
            (Tab::Result, QueryOutcome::Rows(rs)) => {
                // The grid scrolls itself, rows virtualized.
                return div().id("results").flex_1().min_h_0().child(self.render_rows(rs, cx)).into_any_element();
            }
            (Tab::Plan, QueryOutcome::Rows(rs)) => results.child(self.render_plan(rs)),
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
            .when(!self.saved.is_empty(), |el| el.child(self.render_saved()))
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
                        this.set_text(&h.sql, window, cx);
                        this.active_history = Some(h.id.clone());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_saved(&self) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(2.))
            .child(div().px(px(8.)).pt(px(8.)).pb(px(4.)).child(lab("Saved")))
            .children(self.saved.iter().map(|name| {
                div()
                    .id(SharedString::from(format!("saved-{name}")))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(c(CELL))
                    .hover(|s| s.bg(c(ITEM_HOVER)))
                    .child(name.clone())
            }))
    }
}

impl CommandTarget for ConsoleView {
    fn handle_command(&mut self, command: Command, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Submit => {
                self.run(cx);
                true
            }
            Command::Dismiss if self.picking => {
                self.picking = false;
                cx.notify();
                true
            }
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
            .child(btn("format", "Format").on_click(cx.listener(|this, _, window, cx| this.format(window, cx))))
            .child(if self.running {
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
                    seg(label, label, self.tab == tab).h(px(22.)).text_size(px(12.)).on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
                },
            )))
            .child(text(if self.running { "Running…".into() } else { summary }, 12., SUBTLE).ml_auto().min_w_0().truncate());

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
    use gpui_kit::{AnyWindowHandle, AppContext, Entity, SharedString, TestAppContext, WindowBounds, WindowOptions, px, size};

    // Not `*`: it would bring gpui's own `test` attribute.
    use super::ConsoleView;
    use crate::backend::{self, MockBackend};
    use strata_core::connection::Environment;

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
