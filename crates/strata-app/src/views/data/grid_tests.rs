//! UI tests for the data grid, in a headless GPUI window: real rendering,
//! real wheel events, a fake backend serving a 1200-row table.

use std::sync::Mutex;

use anyhow::{Result, bail};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Entity, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, point, px, size};

use super::DataView;
use crate::backend::{self, AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, StartView};
use strata_core::agent::{Access, AgentSession, Resolution, SessionStatus};
use strata_core::catalog::CatalogNode;
use strata_core::changeset::ChangeSet;
use strata_core::connection::{ConnectionConfig, ServerInfo};
use strata_core::console::QueryOutcome;
use strata_core::query::{Page, Sort, TableQuery};
use strata_core::table::{Column, ColumnKind, Reference, Row, TableData, TableRef, TableStats};
use strata_core::vectors::{NeighborQuery, VectorSearch};

const TOTAL: usize = 1200;

/// Serves `public.big`: ids 1..=1200, paged like Postgres would. Records
/// every query it receives. A few other names serve awkward tables (see
/// [`awkward`]).
#[derive(Default)]
struct BigTable {
    queries: Mutex<Vec<TableQuery>>,
    start: Option<StartView>,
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
        if let Some(data) = awkward(table) {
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
    fn apply(&self, _: &TableRef, _: &ChangeSet) -> Result<ApplyReport> {
        bail!("not in this test")
    }
    fn run_sql(&self, _: &str, _: &str) -> Result<QueryOutcome> {
        bail!("not in this test")
    }
    fn query_history(&self) -> Vec<HistoryEntry> {
        vec![]
    }
    fn saved_queries(&self) -> Vec<String> {
        vec![]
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
    view.update(cx, |v, cx| {
        assert_eq!(v.changes.changes(&v.data.as_ref().unwrap().columns).len(), 1);
        v.review(cx);
        assert!(matches!(&v.toast, Some(super::Toast::Error(e)) if e.contains("user_id must be a number")));
    });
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
