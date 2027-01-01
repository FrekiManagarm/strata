//! UI tests for the data grid, in a headless GPUI window: real rendering,
//! real wheel events, a fake backend serving a 1200-row table.

use std::sync::Mutex;

use anyhow::{Result, bail};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, point, px, size};

use super::DataView;
use crate::app::keymap::Command;
use crate::views::CommandTarget;
use crate::backend::{self, AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, StartView};
use strata_core::agent::{Access, AgentSession, Resolution, SessionStatus};
use strata_core::catalog::CatalogNode;
use strata_core::changeset::{ChangeSet, DraftAction, DraftProposal, DraftRow, RowChange};
use strata_core::connection::{ConnectionConfig, ServerInfo};
use strata_core::console::QueryOutcome;
use strata_core::query::{Page, Sort, TableQuery};
use strata_core::table::{Column, ColumnDefault, ColumnKind, Reference, Row, StoredRow, TableData, TableRef, TableStats};
use strata_core::vectors::{NeighborQuery, VectorSearch};

const TOTAL: usize = 1200;

/// Serves `public.big`: ids 1..=1200, paged like Postgres would. Records
/// every query it receives. A few other names serve awkward tables (see
/// [`awkward`]).
#[derive(Default)]
struct BigTable {
    queries: Mutex<Vec<TableQuery>>,
    start: Option<StartView>,
    /// What Apply was asked to write, when the test lets it.
    applied: Option<Applies>,
    /// The columns `people` has now, once someone altered it.
    altered: std::sync::Arc<Mutex<Option<Vec<Column>>>>,
    /// The connection breaks while Apply commits.
    lost: bool,
}

type Applies = std::sync::Arc<Mutex<Vec<(TableRef, ChangeSet)>>>;

/// A table with every kind of column a new row can meet. `people` has a row,
/// `fresh` has none.
fn people() -> Vec<Column> {
    let expr = |sql: &str| ColumnDefault::Expression(sql.into());
    let mut slug = Column::new("slug", "text", ColumnKind::Text);
    slug.generated = true;
    vec![
        Column::new("id", "int4", ColumnKind::Number).primary_key().not_null().default(ColumnDefault::Auto),
        Column::new("email", "text", ColumnKind::Text).unique().not_null().editable(),
        Column::new("seats", "int4", ColumnKind::Number).default(expr("1")).editable(),
        Column::new("plan", "plan_t", ColumnKind::Enum(vec!["free".into(), "pro".into()])).not_null().default(expr("'free'")).editable(),
        Column::new("note", "text", ColumnKind::Text).editable(),
        slug,
    ]
}

/// Tables Postgres allows but the grid can't edit: `pair` (composite key,
/// same first column), `nokey` (duplicate rows), `nocols` (no columns),
/// `locked` (a read-only connection). And `orders`, whose `user_id` points
/// at `big`.
fn awkward(table: &TableRef) -> Option<TableData> {
    let int = |n: &str| Column::new(n, "int4", ColumnKind::Number).editable();
    let rows = |rs: &[&[&str]]| rs.iter().map(|r| Row { values: r.iter().map(|v| Some(v.to_string())).collect() }).collect();
    let (columns, rows, read_only) = match table.name.as_str() {
        "pair" => (vec![int("a").primary_key(), int("b").primary_key()], rows(&[&["1", "1"], &["1", "2"], &["2", "1"]]), false),
        "nokey" => (vec![int("a"), int("b")], rows(&[&["1", "1"], &["1", "1"]]), false),
        "nocols" => (vec![], rows(&[&[], &[]]), false),
        "locked" => (vec![int("id").primary_key(), int("n")], rows(&[&["1", "10"], &["2", "20"]]), true),
        "orders" => {
            let text = |n: &str| Column::new(n, "text", ColumnKind::Text).editable();
            let columns = vec![Column::new("id", "int4", ColumnKind::Number).primary_key(), int("user_id").references("public", "big", "id"), text("status"), text("note")];
            let mut rows: Vec<Row> = rows(&[&["1", "42", "paid", ""], &["2", "43", "sent", ""]]);
            rows.iter_mut().for_each(|r| r.values[3] = None);
            (columns, rows, false)
        }
        "people" => {
            let mut row: Vec<Row> = rows(&[&["1", "ana@x.y", "3", "pro", "vip", "ana"]]);
            row[0].values[2] = None;
            (people(), row, false)
        }
        "fresh" => (people(), vec![], false),
        _ => return None,
    };
    Some(TableData { table: table.clone(), columns, rows, stats: TableStats::default(), elapsed_ms: 1, has_more: false, read_only })
}

impl Backend for BigTable {
    fn catalog(&self) -> Result<Vec<CatalogNode>> {
        Ok(vec![])
    }
    fn column_values(&self, _: &TableRef, _: &TableQuery, _: &str, _: &str) -> Result<Vec<(Option<String>, u64)>> {
        Ok(vec![(Some("row 1".into()), 1)])
    }
    fn fetch_table(&self, table: &TableRef, query: &TableQuery) -> Result<TableData> {
        self.queries.lock().unwrap().push(query.clone());
        if let Some(mut data) = awkward(table) {
            if let Some(now) = self.altered.lock().unwrap().clone().filter(|_| table.name == "people") {
                for row in &mut data.rows {
                    let old = |c: &Column| data.columns.iter().position(|o| o.name == c.name).and_then(|i| row.values[i].clone());
                    row.values = now.iter().map(old).collect();
                }
                data.columns = now;
            }
            return Ok(data);
        }
        let mut id = Column::new("id", "int8", ColumnKind::Number).primary_key();
        id.sql_type = "bigint".into();
        let columns = vec![id, Column::new("name", "text", ColumnKind::Text)];
        let start = match &query.page {
            Page::First => 0,
            Page::After(last) => last.parse::<usize>()?,
            Page::Offset(n) => *n,
        };
        // Understands one kind of condition, `id > N`; refuses anything
        // with a `;` like strata-db refuses a second statement.
        let mut min = 0;
        for f in &query.filters {
            if f.sql.contains(';') {
                bail!("The filters don't form a valid read query. Nothing was run.");
            }
            if let Some(n) = f.sql.strip_prefix("id > ") {
                min = n.trim().parse()?;
            }
        }
        let mut rows: Vec<Row> = (start.max(min) + 1..=TOTAL)
            .take(query.limit + 1)
            .map(|i| Row { values: vec![Some(i.to_string()), Some(format!("row {i}"))] })
            .collect();
        let has_more = rows.len() > query.limit;
        rows.truncate(query.limit);
        Ok(TableData { table: table.clone(), columns, rows, stats: TableStats::default(), elapsed_ms: 1, has_more, read_only: false })
    }
    fn row_graph(&self, table: &TableRef, _: &str) -> Result<strata_core::graph::RowGraph> {
        bail!("no relations graph for {table}")
    }
    fn references(&self, table: &TableRef, _: &str) -> Result<Vec<Reference>> {
        if awkward(table).is_some_and(|d| d.single_key().is_none()) {
            bail!("asked for references of a table without a single-column key");
        }
        if table.name == "flaky" {
            bail!("permission denied for table orders");
        }
        Ok(vec![])
    }
    fn preview_apply(&self, _: &TableRef, _: &ChangeSet) -> Result<ApplyPreview> {
        Ok(ApplyPreview::default())
    }
    /// Stores nothing the grid could load: inserted rows only come back in
    /// the report, with ids from 900 and their defaults as `stored`.
    fn apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyReport> {
        let Some(applied) = &self.applied else { bail!("not in this test") };
        applied.lock().unwrap().push((table.clone(), changes.clone()));
        if self.lost {
            return Err(strata_db::Error::Unknown("connection closed".into()).into());
        }
        let columns = self.altered.lock().unwrap().clone().unwrap_or_else(|| awkward(table).unwrap().columns);
        let stored = |i: usize, cells: &std::collections::BTreeMap<String, Option<String>>| StoredRow {
            columns: columns.iter().map(|c| c.name.clone()).collect(),
            values: columns
                .iter()
                .map(|c| match cells.get(&c.name) {
                    Some(v) => v.clone(),
                    None if c.primary_key => Some((900 + i).to_string()),
                    None => Some("stored".into()),
                })
                .collect(),
        };
        Ok(ApplyReport {
            inserted: changes.new_rows().iter().enumerate().map(|(i, r)| stored(i, &r.cells)).collect(),
            updated: changes.update_count(),
            deleted: changes.delete_count(),
        })
    }
    fn explain(&self, _: &str, _: &str, _: bool) -> Result<strata_core::plan::PlanOutcome> {
        unimplemented!()
    }
    fn run_sql(&self, _: &str, _: &str) -> Result<QueryOutcome> {
        bail!("not in this test")
    }
    fn query_history(&self) -> Vec<HistoryEntry> {
        vec![]
    }
    fn clear_history(&self) -> Result<()> {
        bail!("not in this test")
    }
    fn saved_queries(&self) -> Vec<String> {
        vec![]
    }
    fn read_query(&self, _: &str) -> Result<String> {
        bail!("not in this test")
    }
    fn save_query(&self, _: &str, _: &str, _: Option<&str>) -> Result<crate::backend::SaveOutcome> {
        bail!("not in this test")
    }
    fn rename_query(&self, _: &str, _: &str) -> Result<String> {
        bail!("not in this test")
    }
    fn delete_query(&self, _: &str) -> Result<()> {
        bail!("not in this test")
    }
    fn test_connection(&self, _: &ConnectionConfig) -> Result<ServerInfo> {
        bail!("not in this test")
    }
    fn connection_config(&self, _: &str) -> Result<ConnectionConfig> {
        bail!("not in this test")
    }
    fn save_connection(&self, _: &ConnectionConfig, _: Option<&str>) -> Result<()> {
        bail!("not in this test")
    }
    fn delete_connection(&self, _: &str) -> Result<()> {
        bail!("not in this test")
    }
    fn agent_sessions(&self) -> Result<Vec<AgentSession>> {
        Ok(vec![])
    }
    fn resolve_session(&self, _: &str, _: Resolution) -> Result<SessionStatus> {
        bail!("not in this test")
    }
    fn agent_access(&self) -> Vec<AgentAccessEntry> {
        vec![]
    }
    fn set_agent_access(&self, _: &str, _: Access) -> Result<()> {
        Ok(())
    }
    fn nearest_neighbors(&self, _: &TableRef, _: &NeighborQuery) -> Result<VectorSearch> {
        bail!("not in this test")
    }
    fn start_view(&self) -> Option<StartView> {
        self.start.clone()
    }
}

fn open(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<DataView>) {
    let (handle, view) = launch(BigTable::default(), cx);
    open_table(handle, &view, "big", cx);
    (handle, view)
}

fn open_table(handle: gpui_kit::AnyWindowHandle, view: &Entity<DataView>, name: &str, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| view.update(cx, |v, cx| v.open_table(TableRef::new("public", name), window, cx)))
        .unwrap();
    cx.run_until_parked();
}

/// The data screen as the app starts it, before any table is opened.
fn launch(backend: BigTable, cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<DataView>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        backend::install(backend, cx);
    });
    let opened = cx.update(|cx| {
        let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1280.), px(800.)) };
        gpui_kit::open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            cx,
            |window, cx| cx.new(|cx| DataView::new(window, cx)),
        )
    });
    let (window, view) = cx.foreground_executor().block_test(opened).expect("open test window");
    let handle: gpui_kit::AnyWindowHandle = window;
    cx.run_until_parked();
    (handle, view)
}

fn loaded(view: &Entity<DataView>, cx: &mut TestAppContext) -> usize {
    view.read_with(cx, |v, _| v.data.as_ref().map_or(0, |d| d.rows.len()))
}

/// Wheel down over the grid, then let the backend answer.
fn scroll_down(handle: gpui_kit::AnyWindowHandle, rows: f32, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.scroll("grid-viewport", ScrollDelta::Pixels(point(px(0.), px(-super::grid::ROW_H * rows))), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn grid_renders_only_visible_rows_and_loads_pages_on_scroll(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);

    // First page: 500 rows loaded, only those on screen are built.
    assert_eq!(loaded(&view, cx), 500);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("r-1").visible());
        assert!(window.try_find("r-300").is_none(), "off-screen rows are not built");
    })
    .unwrap();
    assert_eq!(view.read_with(cx, |v, _| v.next_page.clone().map(|q| q.page)), Some(Page::After("500".into())));

    // Halfway down the first page: still far from the end, nothing fetched.
    scroll_down(handle, 200., cx);
    assert_eq!(loaded(&view, cx), 500);

    // Near the end of what is loaded: the second page comes in.
    scroll_down(handle, 250., cx);
    assert_eq!(loaded(&view, cx), 1000);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("r-1").is_none(), "rows scrolled away are released");
    })
    .unwrap();

    // And the last one; then nothing more to ask for.
    scroll_down(handle, 500., cx);
    assert_eq!(loaded(&view, cx), TOTAL);
    assert!(view.read_with(cx, |v, _| v.next_page.is_none()));
    scroll_down(handle, 500., cx);

    // Every row exactly once, in order.
    view.read_with(cx, |v, _| {
        let ids: Vec<usize> = v.data.as_ref().unwrap().rows.iter().map(|r| r.values[0].as_ref().unwrap().parse().unwrap()).collect();
        assert_eq!(ids, (1..=TOTAL).collect::<Vec<_>>());
    });
}

// Several iterations: GPUI's test executor then runs tasks in a seeded
// random order, so the late page also arrives after the reload.
#[gpui_kit::test(iterations = 30)]
fn a_page_for_an_old_query_is_dropped(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    scroll_down(handle, 450., cx);
    assert_eq!(loaded(&view, cx), 1000);

    // Sorting starts over from the first page, from the top.
    view.update(cx, |v, cx| {
        let id = v.data.as_ref().unwrap().columns[0].clone();
        v.toggle_sort(&id, cx);
    });
    cx.run_until_parked();
    assert_eq!(loaded(&view, cx), 500, "a new query replaces the loaded rows");

    // A reload while a next page is in flight: the late page is ignored.
    view.update(cx, |v, cx| {
        v.load_more_if_needed(usize::MAX - super::LOAD_AHEAD, cx);
        v.reload(cx);
    });
    cx.run_until_parked();
    assert_eq!(loaded(&view, cx), 500);
    view.read_with(cx, |v, _| {
        let last = v.data.as_ref().unwrap().rows.last().unwrap().values[0].clone();
        assert_eq!(last.as_deref(), Some("500"), "no stale rows appended");
        assert!(!v.loading_more);
    });
}

#[gpui_kit::test]
fn typed_where_filters_the_grid_and_errors_show(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let type_where = |text: &str, cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("where", cx);
            window.press("cmd-a", cx);
            window.press("backspace", cx);
            if !text.is_empty() {
                window.input(text, cx);
            }
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
    };

    type_where("id > 1190", cx);
    assert_eq!(loaded(&view, cx), 10);
    view.read_with(cx, |v, _| {
        assert_eq!(v.custom_where, "id > 1190");
        // The statement shown above the grid carries the condition.
        assert!(v.query().to_sql(&v.table).contains("WHERE (id > 1190)"), "{}", v.query().to_sql(&v.table));
        assert!(v.next_page.is_none());
    });

    // Refused by the backend: the error replaces the grid, nothing loaded.
    type_where("1; DROP TABLE users", cx);
    view.read_with(cx, |v, _| {
        assert!(v.data.is_none());
        assert!(v.load_error.as_deref().unwrap_or_default().contains("Nothing was run"));
    });

    // Clearing the field brings every row back.
    type_where("", cx);
    assert_eq!(loaded(&view, cx), 500);
    view.read_with(cx, |v, _| assert!(v.load_error.is_none() && v.custom_where.is_empty()));

    // Another table starts without the condition.
    type_where("id > 1000", cx);
    cx.update_window(handle, |_, window, cx| view.update(cx, |v, cx| v.open_table(TableRef::new("public", "other"), window, cx)))
        .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert!(v.custom_where.is_empty());
        assert_eq!(v.where_input.read(cx).value().as_ref(), "");
    });
    assert_eq!(loaded(&view, cx), 500);
}

#[gpui_kit::test]
fn clicking_a_header_sorts_from_the_first_page(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let click = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let sort = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.sort.clone().map(|s| (s.column, s.descending)));

    click("th-name", cx);
    assert_eq!(sort(cx), Some(("name".into(), false)));
    assert_eq!(loaded(&view, cx), 500);
    // Sorted on a non-key column: pages continue by OFFSET.
    assert_eq!(view.read_with(cx, |v, _| v.next_page.clone().map(|q| q.page)), Some(Page::Offset(500)));

    click("th-name", cx);
    assert_eq!(sort(cx), Some(("name".into(), true)));

    // Back on the key: keyset again.
    click("th-id", cx);
    assert_eq!(view.read_with(cx, |v, _| v.next_page.clone().map(|q| q.page)), Some(Page::After("500".into())));
}

#[gpui_kit::test]
fn delete_restore_and_apply_from_the_grid(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let (handle, view) = open(cx);
    let confirm_asked = Rc::new(Cell::new(false));
    let flag = confirm_asked.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &super::DataEvent, _| {
            if matches!(event, super::DataEvent::ConfirmApply) {
                flag.set(true);
            }
        })
        .detach()
    });
    let act = |f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App), cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let pending = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.changes.pending_count());

    // ⌘S with nothing pending: no confirmation.
    let apply = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
        view.update(cx, |v, cx| {
            crate::views::CommandTarget::handle_command(v, crate::app::keymap::Command::Apply, window, cx);
        })
    };
    act(&apply, cx);
    assert!(!confirm_asked.get());

    act(&|w, cx| {
        w.hover("r-3", cx);
        w.click("del-3", cx);
    }, cx);
    assert!(view.read_with(cx, |v, _| v.changes.is_deleted("3")));
    assert_eq!(pending(cx), 1);

    act(&|w, cx| {
        w.hover("r-3", cx);
        w.click("restore-3", cx);
    }, cx);
    assert_eq!(pending(cx), 0, "restored");

    act(&|w, cx| {
        w.hover("r-4", cx);
        w.click("del-4", cx);
        w.hover("r-5", cx);
        w.click("del-5", cx);
    }, cx);
    assert_eq!(pending(cx), 2);
    // Drafts never reach the backend on their own.
    assert!(view.read_with(cx, |v, _| v.data.as_ref().unwrap().rows.len() == 500));

    act(&apply, cx);
    assert!(confirm_asked.get(), "⌘S asks for confirmation; nothing is applied before that");

    // Loading the next page keeps the drafts.
    scroll_down(handle, 450., cx);
    assert_eq!((loaded(&view, cx), pending(cx)), (1000, 2));
}

#[gpui_kit::test]
fn tabs_keep_their_drafts_and_split_opens_a_read_only_pane(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let act = |f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App), cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let open_table = |name: &'static str| {
        let view = view.clone();
        move |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            view.update(cx, |v, cx| v.open_table(TableRef::new("public", name), window, cx))
        }
    };

    // A draft on `big`, a WHERE, then another tab.
    act(&|w, cx| {
        w.hover("r-3", cx);
        w.click("del-3", cx);
    }, cx);
    view.update(cx, |v, cx| v.apply_where("id > 10".into(), cx));
    cx.run_until_parked();
    act(&open_table("other"), cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.table.name, "other");
        assert!(v.changes.is_empty() && v.custom_where.is_empty());
        assert_eq!(v.tabs.left.len(), 2, "big, other");
    });

    // Back on `big`: its draft and its WHERE are still there.
    act(&open_table("big"), cx);
    view.read_with(cx, |v, _| {
        assert!(v.changes.is_deleted("3"));
        assert_eq!(v.custom_where, "id > 10");
    });

    // A tab with drafts can't be closed.
    let big = TableRef::new("public", "big");
    act(&|w, cx| view.update(cx, |v, cx| v.close_tab(super::tabs::Side::Left, &big, w, cx)), cx);
    view.read_with(cx, |v, _| assert!(v.tabs.left.contains(&big)));

    // Split: another tab goes right, as a read-only pane; closing brings it back.
    act(&|w, cx| view.update(cx, |v, cx| v.toggle_split(w, cx)), cx);
    view.read_with(cx, |v, cx| {
        assert!(v.tabs.split());
        assert_eq!(v.table, big, "the left pane keeps the active tab");
        let side = v.side.as_ref().expect("right pane");
        assert_ne!(*side.read(cx).table(), big);
        assert!(!v.inspector_open, "the right pane takes the details' room");
    });
    act(&|w, cx| view.update(cx, |v, cx| v.toggle_split(w, cx)), cx);
    view.read_with(cx, |v, _| {
        assert!(!v.tabs.split() && v.side.is_none());
        assert_eq!(v.tabs.left.len(), 2);
    });
}

#[gpui_kit::test]
fn starts_empty_until_a_table_is_opened(cx: &mut TestAppContext) {
    let backend = BigTable::default();
    let (handle, view) = launch(backend, cx);

    // Nothing asked of the server: no table is assumed to exist.
    view.read_with(cx, |v, _| {
        assert!(v.current_table().is_none());
        assert!(v.data.is_none() && v.load_error.is_none() && !v.loading);
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("data-empty").visible());
        // Commands have nothing to act on.
        view.update(cx, |v, cx| {
            assert!(!crate::views::CommandTarget::handle_command(v, crate::app::keymap::Command::ToggleSplit, window, cx));
        });
    })
    .unwrap();

    // The first table replaces the empty state instead of joining a phantom tab.
    open_table(handle, &view, "big", cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.tabs.left, vec![TableRef::new("public", "big")]);
        assert_eq!(v.current_table().map(|t| t.name.as_str()), Some("big"));
        assert!(v.parked.is_empty(), "no state kept for the empty screen");
        assert!(v.sort.is_none() && v.column_filters.is_empty(), "no demo defaults on a real table");
    });
    assert_eq!(loaded(&view, cx), 500);
}

#[gpui_kit::test]
fn a_backend_can_choose_the_first_table(cx: &mut TestAppContext) {
    let start = StartView {
        table: TableRef::new("public", "big"),
        column_filters: vec![],
        sort: Some(Sort { column: "name".into(), descending: true }),
        selected: Some("42".into()),
    };
    let (_, view) = launch(BigTable { start: Some(start), ..Default::default() }, cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.current_table().map(|t| t.name.as_str()), Some("big"));
        assert_eq!(v.sort.as_ref().map(|s| s.column.as_str()), Some("name"));
        assert_eq!(v.selected.as_deref(), Some("42"));
        assert_eq!(v.tabs.left.len(), 1);
    });
    assert_eq!(loaded(&view, cx), 500);
}

#[gpui_kit::test]
fn tables_the_grid_cant_edit_are_read_only_and_rows_stay_distinct(cx: &mut TestAppContext) {
    use strata_core::table::ReadOnly;

    let (handle, view) = open(cx);
    for (name, reason) in [
        ("pair", ReadOnly::CompositeKey),
        ("nokey", ReadOnly::NoPrimaryKey),
        ("nocols", ReadOnly::NoColumns),
        ("locked", ReadOnly::Connection),
    ] {
        open_table(handle, &view, name, cx);
        view.read_with(cx, |v, _| {
            assert!(v.load_error.is_none(), "{name}: {:?}", v.load_error);
            assert_eq!(v.read_only(), Some(reason), "{name}");
        });
        let first = view.read_with(cx, |v, _| v.data.as_ref().unwrap().key_at(0));
        let second = view.read_with(cx, |v, _| v.data.as_ref().unwrap().key_at(1));
        assert_ne!(first, second, "{name}: rows sharing a value keep their own identity");

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // Clicking the second row selects it alone.
            window.click(format!("r-{second}"), cx);
            window.render_frame(cx);
            window.hover(format!("r-{second}"), cx);
            window.render_frame(cx);
            assert!(window.try_find(format!("del-{second}")).is_none(), "{name}: no delete button");
            assert!(window.try_find(format!("edit-{second}")).is_none(), "{name}: no edit button");
            assert!(window.try_find("insp-del").is_none(), "{name}: no delete in the inspector");
            assert!(window.find("read-only-badge").visible(), "{name}: says why");
        })
        .unwrap();
        cx.run_until_parked();

        // Even reached another way, edits don't become drafts.
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(v.selected.as_deref(), Some(second.as_str()));
                v.toggle_delete(&second, cx);
                v.start_edit(window, cx);
                assert!(v.changes.is_empty() && v.editor.is_none(), "{name}");
                assert!(v.apply_request().is_none(), "{name}");
            })
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn a_failed_reference_lookup_is_shown_not_hidden(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    open_table(handle, &view, "flaky", cx);
    view.read_with(cx, |v, _| {
        let (key, error) = v.references_error.clone().expect("the error is kept");
        assert_eq!(Some(key), v.selected.clone());
        assert!(error.contains("permission denied"), "{error}");
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("references-error").visible());
    })
    .unwrap();

    // A table where it works clears it.
    open_table(handle, &view, "big", cx);
    view.read_with(cx, |v, _| assert!(v.references_error.is_none()));
}

/// Type `value` in the inspector's text field of `column`.
fn type_in(handle: gpui_kit::AnyWindowHandle, view: &Entity<DataView>, column: usize, value: &str, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let input = view.read(cx).editor.as_ref().expect("the fields are live").text_input(column);
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.replace_all(value.to_string(), window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn typing_in_the_inspector_drafts_only_that_field(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    open_table(handle, &view, "orders", cx);
    type_in(handle, &view, 2, "refunded", cx);
    view.read_with(cx, |v, _| {
        let request = v.apply_request().expect("a draft");
        let changes = request.changes.changes(&request.columns);
        assert_eq!(changes.len(), 1);
        let strata_core::changeset::RowChange::Update { key, cells, .. } = &changes[0] else { panic!("{changes:?}") };
        assert_eq!((key.as_str(), cells.as_slice()), ("1", &[("status".to_string(), Some("refunded".to_string()))][..]), "the NULL note is left alone");
    });

    // A value the column can't hold leaves the draft, and blocks the review.
    type_in(handle, &view, 1, "42x", cx);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            assert_eq!(v.changes.changes(&v.data.as_ref().unwrap().columns).len(), 1);
            v.review(window, cx);
            assert!(matches!(&v.toast, Some(super::Toast::Error(e)) if e.contains("user_id must be a number")));
        })
    })
    .unwrap();
    type_in(handle, &view, 1, "42", cx);

    // The struck-through value puts it back: nothing is pending any more.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("was-status", cx);
    })
    .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.changes.is_empty() && v.originals.is_empty()));
}

#[gpui_kit::test]
fn a_foreign_key_leads_to_the_row_it_points_at(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    open_table(handle, &view, "orders", cx);
    type_in(handle, &view, 2, "refunded", cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("follow-user_id", cx);
    })
    .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.table, TableRef::new("public", "big"));
        assert_eq!(v.custom_where, "id = '42'");
        assert!(v.selected.is_some() && v.load_error.is_none());
        assert!(v.has_drafts(&TableRef::new("public", "orders")), "its draft waits in its tab");
    });
}

#[gpui_kit::test]
fn a_row_marked_for_deletion_locks_its_fields_until_restored(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    open_table(handle, &view, "orders", cx);
    for (button, deleted) in [("insp-del", true), ("insp-restore", false)] {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(button, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
        view.read_with(cx, |v, _| {
            assert_eq!(v.changes.is_deleted("1"), deleted);
            assert_eq!(v.editor.is_none(), deleted, "{button}");
        });
    }
}

#[gpui_kit::test]
fn ticking_a_value_in_a_column_filter_filters_the_grid(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("filter-name", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(("fv", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.column_filters.len(), 1);
        assert_eq!(v.column_filters[0].sql(), "name = 'row 1'");
        assert!(v.popup.is_some(), "the popover stays open to tick more");
    });
}

fn open_on(handle: gpui_kit::AnyWindowHandle, view: &Entity<DataView>, connection: &str, name: &str, cx: &mut TestAppContext) {
    let table = TableRef::new("public", name).on(connection);
    cx.update_window(handle, |_, window, cx| view.update(cx, |v, cx| v.open_table(table, window, cx))).unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_renamed_connection_keeps_its_tabs_and_drafts(cx: &mut TestAppContext) {
    let (handle, view) = launch(BigTable::default(), cx);
    open_on(handle, &view, "a", "big", cx);
    view.update(cx, |v, _| v.changes.toggle_delete("3"));
    open_on(handle, &view, "b", "big", cx);
    assert!(view.read_with(cx, |v, _| v.has_drafts_on("a") && !v.has_drafts_on("b")), "parked drafts count");

    view.update(cx, |v, cx| v.rename_connection("a", "z", cx));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.tabs.left, [TableRef::new("public", "big").on("z"), TableRef::new("public", "big").on("b")]);
        assert!(v.has_drafts_on("z") && !v.has_drafts_on("a"), "the drafts follow");
    });
    open_on(handle, &view, "z", "big", cx);
    view.read_with(cx, |v, _| {
        assert!(v.changes.is_deleted("3"), "back on screen with its draft");
        assert_eq!(v.data.as_ref().map(|d| d.table.connection.as_str()), Some("z"), "reloaded under the new name");
    });
}

#[gpui_kit::test]
fn a_deleted_connection_closes_its_tabs(cx: &mut TestAppContext) {
    let (handle, view) = launch(BigTable::default(), cx);
    open_on(handle, &view, "a", "big", cx);
    open_on(handle, &view, "b", "big", cx);
    open_on(handle, &view, "a", "pair", cx);

    cx.update_window(handle, |_, window, cx| view.update(cx, |v, cx| v.forget_connection("a", window, cx))).unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.tabs.left, [TableRef::new("public", "big").on("b")]);
        assert_eq!(v.table, TableRef::new("public", "big").on("b"), "a remaining tab takes the screen");
        assert!(v.parked.keys().all(|t| t.connection != "a"));
    });
    assert_eq!(loaded(&view, cx), 500);

    cx.update_window(handle, |_, window, cx| view.update(cx, |v, cx| v.forget_connection("b", window, cx))).unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert!(v.blank && v.current_table().is_none(), "nothing left: the blank screen");
        assert!(v.data.is_none() && v.parked.is_empty());
    });
}

#[test]
fn the_grid_stops_loading_at_its_row_limit() {
    let table = TableRef::new("public", "big");
    let page = |rows: usize| TableData {
        table: table.clone(),
        columns: vec![Column::new("id", "int4", ColumnKind::Number).primary_key()],
        rows: (0..rows).map(|i| Row { values: vec![Some(i.to_string())] }).collect(),
        stats: TableStats::default(),
        elapsed_ms: 1,
        has_more: true,
        read_only: false,
    };
    let query = TableQuery::default();
    assert!(super::next_query(&query, &page(500), 500).is_some());
    let full = page(super::MAX_LOADED_ROWS);
    assert!(super::next_query(&query, &full, super::MAX_LOADED_ROWS).is_none());
}

// ---------------------------------------------------------------- new rows

/// The data screen on `table`, with a backend that lets Apply through.
fn open_writable(table: &str, cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<DataView>, Applies) {
    let applies = Applies::default();
    let (handle, view) = launch(BigTable { applied: Some(applies.clone()), ..Default::default() }, cx);
    open_table(handle, &view, table, cx);
    (handle, view, applies)
}

/// Run `f` on the view between two frames, then let the backend answer.
fn with_view<R>(
    handle: gpui_kit::AnyWindowHandle,
    view: &Entity<DataView>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut DataView, &mut gpui_kit::Window, &mut gpui_kit::Context<DataView>) -> R,
) -> R {
    let out = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let out = view.update(cx, |v, cx| f(v, window, cx));
            window.render_frame(cx);
            out
        })
        .unwrap();
    cx.run_until_parked();
    out
}

fn press(handle: gpui_kit::AnyWindowHandle, view: &Entity<DataView>, command: Command, cx: &mut TestAppContext) -> bool {
    with_view(handle, view, cx, |v, window, cx| v.handle_command(command, window, cx))
}

fn click(handle: gpui_kit::AnyWindowHandle, id: &str, cx: &mut TestAppContext) {
    let id = gpui_kit::SharedString::from(id.to_string());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The values given to each new row, by column.
fn given(view: &Entity<DataView>, cx: &mut TestAppContext) -> Vec<Vec<(String, Option<String>)>> {
    view.read_with(cx, |v, _| v.changes.new_rows().iter().map(|r| r.cells.clone().into_iter().collect()).collect())
}

fn cell(name: &str, value: &str) -> (String, Option<String>) {
    (name.to_string(), Some(value.to_string()))
}

fn error(view: &Entity<DataView>, cx: &mut TestAppContext) -> Option<String> {
    view.read_with(cx, |v, _| match &v.toast {
        Some(super::Toast::Error(e)) => Some(e.clone()),
        _ => None,
    })
}

#[gpui_kit::test]
fn a_new_row_is_typed_reviewed_applied_and_shown(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    let (handle, view, applies) = open_writable("people", cx);
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &super::DataEvent, _| {
            if matches!(event, super::DataEvent::ConfirmApply) {
                count.set(count.get() + 1);
            }
        })
        .detach()
    });

    assert!(press(handle, &view, Command::InsertRow, cx));
    let key = view.read_with(cx, |v, _| v.selected.clone().unwrap());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(gpui_kit::SharedString::from(format!("r-{key}"))).visible());
        // The cursor waits in the first required field.
        window.input("new@x.y", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(given(&view, cx), [vec![cell("email", "new@x.y")]], "nothing else is sent");

    // An emptied field goes back to Postgres; here it is then missing.
    type_in(handle, &view, 1, "", cx);
    assert_eq!(given(&view, cx), [vec![]]);
    press(handle, &view, Command::Apply, cx);
    assert_eq!((error(&view, cx).as_deref(), asked.get()), (Some("email is required"), 0));
    cx.update_window(handle, |_, window, cx| window.input("new@x.y", cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(given(&view, cx), [vec![cell("email", "new@x.y")]], "the cursor was put back in the field");

    // The key can be chosen too.
    type_in(handle, &view, 0, "77", cx);
    press(handle, &view, Command::Apply, cx);
    assert_eq!((error(&view, cx), asked.get()), (None, 1));
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));

    assert_eq!(applies.lock().unwrap().len(), 1);
    view.read_with(cx, |v, _| {
        assert!(v.changes.is_empty() && v.originals.is_empty());
        assert!(matches!(&v.toast, Some(super::Toast::Success(m)) if m == "Applied: 1 row added."));
        // The page doesn't hold the row, the inspector shows it all the same.
        assert_eq!(v.data.as_ref().unwrap().rows.len(), 1);
        assert_eq!(v.shown_key().as_deref(), Some("77"));
        assert_eq!(v.stored_row("77").unwrap().values[3].as_deref(), Some("stored"));
    });

    // It can be edited there, and shows the edit once applied.
    type_in(handle, &view, 4, "hello", cx);
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));
    view.read_with(cx, |v, _| {
        assert_eq!(v.shown_key().as_deref(), Some("77"));
        assert_eq!(v.stored_row("77").unwrap().values[4].as_deref(), Some("hello"));
    });
    // A refresh reads the table again: the row isn't there.
    with_view(handle, &view, cx, |v, _, cx| v.reload(cx));
    assert_eq!(view.read_with(cx, |v, _| v.shown_key()).as_deref(), Some("1"));
}

#[gpui_kit::test]
fn a_bad_value_blocks_even_on_a_row_no_longer_selected(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("people", cx);
    press(handle, &view, Command::InsertRow, cx);
    type_in(handle, &view, 1, "a@x.y", cx);
    type_in(handle, &view, 2, "12a", cx);
    let bad = view.read_with(cx, |v, _| v.selected.clone().unwrap());
    click(handle, "r-1", cx);
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()).as_deref(), Some("1"));

    press(handle, &view, Command::Apply, cx);
    assert_eq!(error(&view, cx).as_deref(), Some("seats must be a number"));
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), Some(bad), "back on the row to fix");
    let typed = view.read_with(cx, |v, cx| v.editor.as_ref().unwrap().text_input(2).read(cx).value().to_string());
    assert_eq!(typed, "12a", "what was typed is still there");
}

#[gpui_kit::test]
fn a_new_row_can_ask_for_null_an_empty_text_or_nothing(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("fresh", cx);
    // An empty table: the button adds its first row.
    click(handle, "insert-row", cx);
    assert_eq!(view.read_with(cx, |v, _| v.row_count()), 1);

    click(handle, "set-null-seats", cx);
    click(handle, "set-empty-note", cx);
    click(handle, "choice-3-pro", cx);
    let null = |name: &str| (name.to_string(), None);
    assert_eq!(given(&view, cx), [vec![cell("note", ""), cell("plan", "pro"), null("seats")]]);

    click(handle, "reset-seats", cx);
    click(handle, "reset-note", cx);
    click(handle, "choice-3-pro", cx);
    assert_eq!(given(&view, cx), [vec![]], "all left to Postgres again");
}

#[gpui_kit::test]
fn duplicating_copies_what_is_shown_but_the_key_and_unique_values(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("people", cx);
    type_in(handle, &view, 4, "drafted", cx);
    click(handle, "insp-duplicate", cx);
    let null = |name: &str| (name.to_string(), None);
    let copy = vec![cell("note", "drafted"), cell("plan", "pro"), null("seats")];
    assert_eq!(given(&view, cx), std::slice::from_ref(&copy));

    // A copy of a new row leaves to Postgres what it did.
    click(handle, "reset-seats", cx);
    type_in(handle, &view, 1, "b@x.y", cx);
    assert!(press(handle, &view, Command::DuplicateRow, cx));
    assert_eq!(given(&view, cx)[1], copy[..2]);

    // Removing one keeps the other, and the edit; Discard drops them all.
    click(handle, "insp-del", cx);
    view.read_with(cx, |v, _| {
        assert_eq!((v.changes.insert_count(), v.changes.update_count(), v.changes.delete_count()), (1, 1, 0));
        assert_eq!(v.shown_key().as_deref(), Some("1"));
    });
    with_view(handle, &view, cx, |v, _, cx| v.discard_all(cx));
    view.read_with(cx, |v, _| assert!(v.changes.is_empty() && v.originals.is_empty() && v.row_count() == 1));
}

#[gpui_kit::test]
fn rows_are_never_inserted_twice(cx: &mut TestAppContext) {
    let (handle, view, applies) = open_writable("people", cx);
    press(handle, &view, Command::InsertRow, cx);
    type_in(handle, &view, 1, "a@x.y", cx);

    // Confirmed twice, then another tab, all before the server answers.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.apply(cx);
            v.review(window, cx);
            assert!(matches!(&v.toast, Some(super::Toast::Error(e)) if e.contains("still being applied")));
            v.apply(cx);
            v.insert_row(window, cx);
            assert_eq!(v.changes.insert_count(), 1, "it would be dropped with the others");
            v.open_table(TableRef::new("public", "orders"), window, cx);
            v.toggle_delete("1", cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(applies.lock().unwrap().len(), 1);
    let (people, orders) = (TableRef::new("public", "people"), TableRef::new("public", "orders"));
    view.read_with(cx, |v, _| assert!(!v.has_drafts(&people), "applied, though its tab was left"));

    view.read_with(cx, |v, _| assert!(v.has_drafts(&orders), "these weren't the ones applied"));
}

#[gpui_kit::test]
fn new_rows_stay_through_filters_sorts_and_tabs(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("big", cx);
    press(handle, &view, Command::InsertRow, cx);
    let key = view.read_with(cx, |v, _| v.selected.clone().unwrap());
    let row = gpui_kit::SharedString::from(format!("r-{key}"));
    with_view(handle, &view, cx, |v, _, cx| v.apply_where("id > 1190".into(), cx));
    assert_eq!(view.read_with(cx, |v, _| (v.row_count(), v.key_at(0), v.key_at(1))), (11, Some(key.clone()), Some("1191".into())));

    // Up and down go through both kinds of rows.
    click(handle, "insp-next", cx);
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()).as_deref(), Some("1191"));
    click(handle, "insp-prev", cx);
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), Some(key));

    open_table(handle, &view, "orders", cx);
    assert_eq!(view.read_with(cx, |v, _| v.changes.insert_count()), 0);
    open_table(handle, &view, "big", cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(row).visible());
    })
    .unwrap();

    // Pages still load at the end of the loaded rows, each row once.
    with_view(handle, &view, cx, |v, _, cx| v.apply_where(String::new(), cx));
    scroll_down(handle, 450., cx);
    assert_eq!(loaded(&view, cx), 1000);
}

#[gpui_kit::test]
fn read_only_tables_take_no_new_row(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("people", cx);
    for name in ["pair", "nokey", "nocols", "locked"] {
        open_table(handle, &view, name, cx);
        assert!(!press(handle, &view, Command::InsertRow, cx) && !press(handle, &view, Command::DuplicateRow, cx), "{name}");
        with_view(handle, &view, cx, |v, window, cx| {
            v.insert_row(window, cx);
            v.duplicate_row(window, cx);
            assert!(v.changes.is_empty(), "{name}");
            assert!(window.try_find("insert-row").is_none(), "{name}");
        });
    }
}

/// `people`, after someone dropped `note` and added `extra` in front.
fn altered_people() -> Vec<Column> {
    let mut columns = people();
    columns.retain(|c| c.name != "note");
    columns.insert(0, Column::new("extra", "text", ColumnKind::Text).editable());
    columns
}

#[gpui_kit::test]
fn drafts_survive_a_table_altered_meanwhile(cx: &mut TestAppContext) {
    let altered = std::sync::Arc::<Mutex<Option<Vec<Column>>>>::default();
    let (handle, view) = launch(BigTable { applied: Some(Applies::default()), altered: altered.clone(), ..Default::default() }, cx);
    open_table(handle, &view, "people", cx);
    type_in(handle, &view, 1, "edited@x.y", cx);
    press(handle, &view, Command::InsertRow, cx);
    type_in(handle, &view, 1, "new@x.y", cx);
    type_in(handle, &view, 4, "gone", cx);

    *altered.lock().unwrap() = Some(altered_people());
    with_view(handle, &view, cx, |v, _, cx| v.reload(cx));
    assert_eq!(given(&view, cx), [vec![cell("email", "new@x.y")]]);
    assert!(error(&view, cx).unwrap().contains("note"), "said, not dropped quietly");
    // Both rows are drawn, each value under its column.
    with_view(handle, &view, cx, |v, _, cx| {
        assert_eq!(v.originals["1"].values[..3], [None, Some("1".into()), Some("ana@x.y".into())]);
        v.select("1".into(), cx);
    });
    assert_eq!(view.read_with(cx, |v, _| v.changes.update_count()), 1);
}

#[gpui_kit::test]
fn a_table_altered_before_apply_doesnt_misplace_the_new_row(cx: &mut TestAppContext) {
    let altered = std::sync::Arc::<Mutex<Option<Vec<Column>>>>::default();
    let (handle, view) = launch(BigTable { applied: Some(Applies::default()), altered: altered.clone(), ..Default::default() }, cx);
    open_table(handle, &view, "people", cx);
    press(handle, &view, Command::InsertRow, cx);
    type_in(handle, &view, 1, "new@x.y", cx);
    *altered.lock().unwrap() = Some(altered_people());
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));
    with_view(handle, &view, cx, |v, _, _| {
        assert!(v.changes.is_empty());
        assert_eq!(v.shown_key().as_deref(), Some("1"));
    });
}

#[gpui_kit::test]
fn a_lost_answer_is_not_called_a_failure(cx: &mut TestAppContext) {
    let (handle, view) = launch(BigTable { applied: Some(Applies::default()), lost: true, ..Default::default() }, cx);
    open_table(handle, &view, "people", cx);
    press(handle, &view, Command::InsertRow, cx);
    type_in(handle, &view, 1, "new@x.y", cx);
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));
    let said = error(&view, cx).unwrap();
    assert!(said.contains("check the table") && !said.contains("nothing changed"), "{said}");
    assert_eq!(given(&view, cx).len(), 1, "the draft is kept");
}

#[gpui_kit::test]
fn drafts_are_locked_while_they_are_applied(cx: &mut TestAppContext) {
    let (handle, view, applies) = open_writable("people", cx);
    type_in(handle, &view, 4, "sent", cx);
    cx.update_window(handle, |_, window, cx| {
        let input = view.read(cx).editor.as_ref().unwrap().text_input(4);
        view.update(cx, |v, cx| {
            v.apply(cx);
            v.toggle_delete("1", cx);
            v.discard_all(cx);
        });
        input.update(cx, |s, cx| s.set_value("too late", window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).editor.is_none(), "nothing to type in");
        assert_eq!((view.read(cx).changes.update_count(), view.read(cx).changes.delete_count()), (1, 0));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(applies.lock().unwrap().len(), 1);
    with_view(handle, &view, cx, |v, _, _| assert!(v.changes.is_empty() && v.applying.is_none()));
    view.read_with(cx, |v, _| assert!(v.editor.is_some(), "editable again"));
}

#[gpui_kit::test]
fn an_emptied_field_says_what_will_be_stored(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("fresh", cx);
    press(handle, &view, Command::InsertRow, cx);
    let says = |cx: &mut TestAppContext| view.read_with(cx, |v, cx| v.editor.as_ref().unwrap().text_input(2).read(cx).presentation().placeholder().to_string());
    assert_eq!(says(cx), "1");
    click(handle, "set-null-seats", cx);
    assert_eq!(says(cx), "NULL");
    type_in(handle, &view, 2, "5", cx);
    type_in(handle, &view, 2, "", cx);
    assert_eq!((says(cx).as_str(), given(&view, cx)), ("1", vec![vec![]]), "the default again");
}

#[gpui_kit::test]
fn removing_a_new_row_loads_the_references_of_the_row_shown(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("people", cx);
    press(handle, &view, Command::InsertRow, cx);
    click(handle, "insp-del", cx);
    view.read_with(cx, |v, _| assert_eq!(v.references.as_ref().map(|(k, _)| k.as_str()), Some("1")));
}

#[test]
fn money_and_names_are_left_to_postgres_to_check() {
    let col = |ty: &str| Column::new("c", ty, ColumnKind::Number);
    assert_eq!(super::inspector::parse_text(&col("money"), "$1,234.50"), Ok(Some("$1,234.50".into())));
    assert_eq!(super::inspector::parse_text(&col("regclass"), "users"), Ok(Some("users".into())));
    assert!(super::inspector::parse_text(&col("int4"), "users").is_err());
}

// ------------------------------------------------------- console drafts

/// What a console write on `people` (its one row, id 1) turns into.
fn console_draft(action: DraftAction) -> DraftProposal {
    let data = awkward(&TableRef::new("public", "people")).unwrap();
    DraftProposal { rows: vec![DraftRow { stored: data.rows[0].clone(), action }], table: data.table, columns: data.columns }
}

fn set(name: &str, value: &str) -> DraftAction {
    DraftAction::Update(vec![cell(name, value)])
}

fn stage(handle: gpui_kit::AnyWindowHandle, view: &Entity<DataView>, draft: &DraftProposal, cx: &mut TestAppContext) -> Result<usize, String> {
    with_view(handle, view, cx, |v, window, cx| v.stage_draft(draft, window, cx))
}

#[gpui_kit::test]
fn a_console_draft_opens_its_table_and_is_applied_from_it(cx: &mut TestAppContext) {
    let applies = Applies::default();
    let (handle, view) = launch(BigTable { applied: Some(applies.clone()), ..Default::default() }, cx);
    // No table is open yet.
    stage(handle, &view, &console_draft(set("note", "from sql")), cx).unwrap();
    view.read_with(cx, |v, _| {
        assert_eq!(v.table.name, "people");
        assert_eq!(v.shown_key().as_deref(), Some("1"));
        assert_eq!(v.originals["1"].values, v.data.as_ref().unwrap().rows[0].values);
        assert_eq!(v.apply_request().unwrap().changes.update_count(), 1);
    });
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));
    let sent = applies.lock().unwrap()[0].1.changes(&people());
    let RowChange::Update { key, cells, expected } = &sent[0] else { panic!("{sent:?}") };
    assert_eq!((key.as_str(), cells.as_slice(), expected.as_slice()), ("1", &[cell("note", "from sql")][..], &[cell("note", "vip")][..]));
}

#[gpui_kit::test]
fn a_console_draft_joins_the_ones_already_there(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("people", cx);
    type_in(handle, &view, 1, "typed@x.y", cx);
    press(handle, &view, Command::InsertRow, cx);
    open_table(handle, &view, "orders", cx);
    with_view(handle, &view, cx, |v, _, cx| v.toggle_delete("2", cx));

    stage(handle, &view, &console_draft(set("note", "from sql")), cx).unwrap();
    view.read_with(cx, |v, _| {
        assert_eq!((v.changes.update_count(), v.changes.insert_count()), (1, 1));
        let sent = v.changes.changes(&people());
        let RowChange::Update { cells, .. } = &sent[0] else { panic!("{sent:?}") };
        assert_eq!(cells, &[cell("email", "typed@x.y"), cell("note", "from sql")]);
        assert!(v.has_drafts(&TableRef::new("public", "orders")));
    });

    // Setting the stored values again undoes the edit; a delete wins over one.
    stage(handle, &view, &console_draft(set("note", "vip")), cx).unwrap();
    stage(handle, &view, &console_draft(DraftAction::Delete), cx).unwrap();
    stage(handle, &view, &console_draft(set("note", "again")), cx).unwrap();
    view.read_with(cx, |v, _| assert_eq!((v.changes.update_count(), v.changes.delete_count()), (0, 1)));
}

#[gpui_kit::test]
fn a_console_draft_goes_to_the_pane_that_edits(cx: &mut TestAppContext) {
    let (handle, view, _) = open_writable("orders", cx);
    with_view(handle, &view, cx, |v, window, cx| {
        v.tabs.show_right(TableRef::new("public", "people"));
        v.tabs.focus = super::Side::Right;
        v.sync_tabs(window, cx);
    });
    stage(handle, &view, &console_draft(DraftAction::Delete), cx).unwrap();
    view.read_with(cx, |v, _| {
        assert_eq!((v.table.name.as_str(), v.tabs.split()), ("people", false));
        assert_eq!(v.changes.delete_count(), 1);
    });
}

#[gpui_kit::test]
fn a_console_draft_waits_for_the_apply_in_progress(cx: &mut TestAppContext) {
    let (handle, view, applies) = open_writable("people", cx);
    type_in(handle, &view, 4, "sent", cx);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.apply(cx);
            let why = v.stage_draft(&console_draft(DraftAction::Delete), window, cx).unwrap_err();
            assert!(why.contains("still being applied"), "{why}");
            assert_eq!(v.changes.delete_count(), 0);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(applies.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn a_console_draft_follows_a_table_altered_since_it_was_loaded(cx: &mut TestAppContext) {
    let altered = std::sync::Arc::<Mutex<Option<Vec<Column>>>>::default();
    let (handle, view) = launch(BigTable { applied: Some(Applies::default()), altered: altered.clone(), ..Default::default() }, cx);
    open_table(handle, &view, "people", cx);
    *altered.lock().unwrap() = Some(altered_people());
    let mut draft = console_draft(set("extra", "x"));
    draft.columns = altered_people();
    draft.rows[0].stored.values.remove(4);
    draft.rows[0].stored.values.insert(0, None);
    stage(handle, &view, &draft, cx).unwrap();
    view.read_with(cx, |v, _| {
        assert_eq!(v.originals["1"].values[..3], [None, Some("1".into()), Some("ana@x.y".into())]);
        assert_eq!(v.changes.update_count(), 1);
    });
}

#[gpui_kit::test]
fn console_inserts_wait_as_new_rows(cx: &mut TestAppContext) {
    let (handle, view, applies) = open_writable("orders", cx);
    let blank = Row { values: vec![None; people().len()] };
    let row = |cells: &[(String, Option<String>)]| DraftRow { stored: blank.clone(), action: DraftAction::Insert(cells.to_vec()) };
    let first = [cell("email", "a@x.y"), ("note".to_string(), None)];
    let mut draft = console_draft(DraftAction::Delete);
    draft.rows = vec![row(&first), row(&[cell("note", "no email")])];
    assert_eq!(stage(handle, &view, &draft, cx), Ok(2));
    view.read_with(cx, |v, _| {
        assert_eq!((v.table.name.as_str(), v.row_count(), v.changes.insert_count()), ("people", 3, 2));
        assert_eq!(v.shown_key(), v.key_at(0), "the first one is shown");
        assert!(v.editor.is_some(), "and can be edited");
    });
    assert_eq!(given(&view, cx)[0], first);

    // Run again, they are added again: said, not guessed.
    assert_eq!(stage(handle, &view, &draft, cx), Ok(4));
    // One lacks its email: the review stops on it, like a row typed by hand.
    with_view(handle, &view, cx, |v, window, cx| v.review(window, cx));
    assert_eq!(error(&view, cx).as_deref(), Some("email is required"));
    type_in(handle, &view, 1, "b@x.y", cx);
    with_view(handle, &view, cx, |v, _, cx| v.apply(cx));
    assert_eq!(applies.lock().unwrap()[0].1.insert_count(), 4);
}
