//! SQL console: an editor, the result of the last statement (rows, query
//! plan, server messages) and the query history.
//!
//! Statements go to [`crate::backend::Backend::run_sql`]. Writes never run
//! from here: the backend intercepts them and turns them into a draft.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::keymap::Command;
use crate::backend::{self, HistoryEntry, HistoryStatus};
use strata_core::console::{QueryError, QueryOutcome, ResultSet};
use strata_core::changeset::{DraftAction, DraftProposal};
use strata_core::sql::{StatementKind, classify};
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
    /// Text to put in the editor at the next render (setting it needs a
    /// window, which background callbacks don't have).
    pending_text: Option<String>,
    /// Connection statements run on: the one of the last table opened.
    /// Empty means the backend's default (first saved connection).
    connection: String,
    /// Vertical scroll of the result rows, which are virtualized.
    rows_scroll: UniformListScrollHandle,
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}

impl ConsoleView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).language("sql").indent_guides(false));
        // Opens on the most recent query, already run, like the design.
        backend::spawn(
            cx,
            |b| (b.query_history(), b.saved_queries()),
            |this: &mut Self, (history, saved), cx| {
                this.history = history;
                this.saved = saved;
                if let Some(first) = this.history.first().cloned() {
                    this.active_history = Some(first.id);
                    // Nobody asked for this one: it must not draft anything.
                    if classify(&first.sql) == StatementKind::Read {
                        this.run_sql(first.sql.clone(), cx);
                    }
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
            pending_text: None,
            connection: String::new(),
            rows_scroll: UniformListScrollHandle::new(),
        }
    }

    /// Put `sql` in the editor and run it.
    pub fn load_and_run(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    /// The connection the next statements run on (empty: the default).
    pub fn connection(&self) -> &str {
        &self.connection
    }

    /// Ask the server to stop the running statement. The run then ends with
    /// Postgres's cancel error, like any failed statement.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.running {
            return;
        }
        let connection = self.connection.clone();
        backend::spawn(cx, move |b| b.cancel_query(&connection), |_this: &mut Self, result, _cx| {
            if let Err(e) = result {
                tracing::warn!("couldn't cancel the statement: {e:#}");
            }
        });
    }

    /// Run the next statements on `connection`.
    pub fn set_connection(&mut self, connection: String) {
        self.connection = connection;
    }

    fn run_sql(&mut self, sql: String, cx: &mut Context<Self>) {
        self.running = true;
        self.tab = Tab::Result;
        cx.notify();
        let connection = self.connection.clone();
        backend::spawn(cx, move |b| b.run_sql(&connection, &sql), |this, result, cx| {
            this.running = false;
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
                .child(empty_state(
                    IconName::SquareTerminal,
                    "No result yet",
                    "Write a query or pick one from the history, then run it with ⌘↵.",
                ))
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
        div()
            .id("history")
            .size_full()
            .px(px(8.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scrollbar()
            .child(div().px(px(8.)).pb(px(4.)).child(lab("History")))
            .children(self.history.iter().map(|h| {
                let on = self.active_history.as_deref() == Some(&h.id);
                let detail_color = match h.status {
                    HistoryStatus::Ok => SUBTLE,
                    HistoryStatus::Failed => RED_SOFT,
                    HistoryStatus::Drafted => ACCENT2,
                };
                let (id, sql) = (h.id.clone(), h.sql.clone());
                div()
                    .id(SharedString::from(format!("hist-{}", h.id)))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if on { c(ITEM_SEL) } else { ca(0) })
                    .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                    .child(
                        div()
                            .truncate()
                            .font_family(mono())
                            .text_size(px(12.))
                            .text_color(c(TEXT))
                            .child(h.title.clone()),
                    )
                    .child(text(h.detail.clone(), 11.5, detail_color))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_text(&sql, window, cx);
                        this.active_history = Some(id.clone());
                        cx.notify();
                    }))
            }))
            .child(div().px(px(8.)).pt(px(16.)).pb(px(4.)).child(lab("Saved")))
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
            _ => false,
        }
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The first history entry arrives from a background task without a
        // window; it is written into the editor on the next render.
        if let Some(sql) = self.pending_text.take() {
            self.set_text(&sql, window, cx);
        }
        let summary = if self.running {
            String::new()
        } else {
            self.outcome.as_ref().map(|o| o.summary()).unwrap_or_default()
        };

        let on = if self.connection.is_empty() { "the default connection".to_string() } else { self.connection.clone() };
        let header = pane_header()
            .pr(px(10.))
            .child(screen_title(format!("on {on}"), "SQL console"))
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
