# Strata architecture

Strata is a native Postgres client built with [GPUI](https://gpui-kit.com)
through `gpui-kit`. It is a Cargo workspace (`crates/`) producing one binary, `strata`,
with two modes: `strata` opens the app, `strata mcp` is the relay agents launch.
Everything depends inwards:

```text
crates/strata-app/src/    the `strata` binary (GPUI)
  app/      the window: routing, overlays, keyboard shortcuts, sidebar, toolbar
  views/    one GPUI entity per screen (data, console, agents, vectors…)
  ui/       design tokens, shared components, SQL highlighting
  backend/  the `Backend` trait the views call + `MockBackend`
  mcp/      the MCP server agents reach on the local socket (rmcp)
     │
crates/strata-mcp/        `strata mcp`: stdio ↔ local socket relay, and the tool list
     │
crates/strata-db/         Postgres driver: own tokio runtime, introspection,
     │                    reads in READ ONLY transactions, Apply in one transaction
crates/strata-drafts/     SQL analysis (pg_query), writes → drafts, Apply statements
     │
crates/strata-core/       plain Rust: tables, drafts, SQL helpers, connections, agents
```

| Part            | GPUI | tokio | Holds                                                  |
| --------------- | ---- | ----- | ------------------------------------------------------ |
| `strata-core`   | no   | no    | Types and rules. Unit-tested (`cargo test`).           |
| `strata-drafts` | no   | no    | Statement classification and Apply SQL. Unit-tested.   |
| `strata-db`     | no   | yes   | Blocking API over a private tokio runtime.             |
| `strata-mcp`    | no   | no    | Relay to the app's socket, plain threads. Unit-tested. |
| `backend/`      | `spawn` only | no | Data access, run off the UI thread.          |
| `ui/`           | yes  | no    | How things look. No state.                             |
| `views/`        | yes  | no    | Screen state and rendering. Talk to the backend.       |
| `app/`          | yes  | no    | Wiring between screens. No business logic.             |

## Data flow

1. A view calls `backend::spawn(cx, |b| b.some_call(..), |view, result, cx| ..)`.
   The call runs on GPUI's background executor; the callback runs on the UI
   thread with the view, and is dropped if the view is gone.
2. The view stores the result and calls `cx.notify()` to re-render.
3. User actions that concern another screen are emitted as events
   (`DataEvent`, `NavigatorEvent`, `PaletteEvent`…). `app::Workspace` subscribes
   to all of them and decides what happens (navigate, open a dialog, reload the
   navigator). Screens never hold references to each other.

## Drafts and Apply

Edits in the data viewer never write immediately. They go into a
`strata_core::changeset::ChangeSet` (per table), are shown in the grid, and are
sent with `Backend::apply` in one transaction after the user confirms in
`views::data::apply_dialog`. Writes typed in the SQL console are intercepted
by the backend, and the rows they would change join the drafts of their
table (`DataView::stage_draft`), which opens to show them. Agents' changes arrive as `AgentSession`s and are
applied or rejected from the agent review screen.

New rows (`views/data/new_rows.rs`) are a list of their own in the
`ChangeSet`, under provisional keys no stored row can have (`is_new_key`);
`apply_statements` refuses such a key in an `UPDATE` or a `DELETE`. Only the
values given are sent: a column left alone is absent from the `INSERT`, and
the screen shows what Postgres will store (`Column::when_omitted`). Apply runs
updates, deletes, then inserts, and each `INSERT` returns the row as stored,
which the inspector shows even when the page or the filters leave it out.

A typed `INSERT` becomes such rows (`strata_drafts::InsertPlan`): its values,
from `VALUES` or a `SELECT`, are computed in a read-only transaction and cast
to their column's type, and nothing is inserted. Columns left out or given as
`DEFAULT` stay up to Postgres. `ON CONFLICT`, `RETURNING`, `OVERRIDING` and
`nextval()` are refused.

A read-only transaction doesn't stop everything: `strata-drafts` also refuses
functions that act outside it (`pg_terminate_backend()`, `pg_sleep()`,
`dblink()`…) and those that run SQL given as text (`query_to_xml()`,
`ts_stat()`…), wherever they are called. `crosstab()` is allowed when its
queries are plain string constants, checked in turn. A function written by the
user that runs such SQL itself isn't detected.

## Releases and self-update

All crates share `[workspace.package] version`. Work lands on `dev`, and
`main` only receives `dev`. release-plz (`release-plz.toml`,
`.github/workflows/release-plz.yml`) keeps a release PR open on `dev` that
bumps the version and `CHANGELOG.md` from the Conventional Commits. Once it
is merged, the workflow opens a "chore: release vX.Y.Z" PR from `dev` to
`main`. Merging that one tags `vX.Y.Z`, creates the GitHub Release and
attaches `strata-vX.Y.Z-<target>.tar.gz` + `SHA256SUMS`, plus a
`Strata-vX.Y.Z-<arm64|x86_64>.dmg` that `scripts/bundle-macos.sh` builds
around the same binary (Strata.app, signed with Developer ID and
notarized), and that app alone as `Strata-vX.Y.Z-<arm64|x86_64>.app.tar.gz`.

`app::update::UpdateNotice` checks GitHub at startup, off the UI thread, and
offers to install a newer release: download, check the signature, replace
the `strata` executable, then restart. Inside `Strata.app` the whole bundle is
replaced instead (`update/bundle.rs`), after `codesign` has checked it too; if
its folder can't be written to, the notice links to the release page. The
check is off in debug builds and with `STRATA_NO_UPDATE_CHECK=1`.

## Keyboard

`app::keymap` maps keystrokes to `Command`s in the root view's capture phase
(inputs would otherwise swallow `Esc` and `⌘↵`). The workspace handles
`⌘K`, `⌘O`, `⌃Tab` and `Esc` on overlays itself and forwards the rest to
the active screen through the `views::CommandTarget` trait. The recent
places list (`⌃Tab`) works like Alt-Tab: the workspace keeps the last six
navigator places (`navigator::Place`, by node id) and picks the highlighted
one when `⌃` is released (`on_modifiers_changed` on the root view).

## Look of the app

Every color, and the fonts, are in `ui/theme.rs`; screens never write a hex
value. `ui/components.rs` holds the shared parts (buttons, segmented
controls, headers, status bars, popovers, dialogs). A screen is one or more
`pane()`s, white rounded sheets resting on the window's grey ground, `GAP`
apart; inside them, fields and lists use soft fills rather than lines. Interface text is
in the system font; Geist Mono (`assets/fonts`, OFL) is for data, SQL and
identifiers only. The accent marks the main action and drafts, nothing else.

`cargo run -p strata-app --features gallery -- gallery scenes.txt` draws
screens offscreen, on the mock backend, and saves them as PNG (macOS). Each
line of the file is a picture: its path, the window size, the
`STRATA_DEV_OPEN` value, then clicks and keystrokes (`src/gallery.rs`). The
README's pictures are made this way.

## Relations graph

`views/graph.rs` shows one row with the rows it points at and the rows
pointing at it, through single-column foreign keys (`strata_core::graph`).
`Backend::row_graph` does it in one call: `strata_db::introspect::row_graph`
reads the row, follows each outgoing key to its parent, and for each
incoming key counts the referencing rows and fetches the first three, each
titled like the inspector does (`graph::title_column`). Composite keys are
left out. The graph keeps a trail of centered rows for ← Back and ⌫.

## Data grid

- **Pages.** `TableQuery` fetches 500 rows at a time (`page_sql` asks for 501
  to know if more follow). With no sort, or a sort on a single-column primary
  key, the next page starts after the last key (`WHERE id > '500'::bigint`);
  any other sort uses `OFFSET` with the key as a tie-breaker.
- **Virtualized.** `views/data/grid.rs` renders rows through `uniform_list`:
  only visible rows are built. When fewer than 100 loaded rows remain below
  the view, `DataView::load_more_if_needed` fetches the next page. A
  generation counter drops pages that belong to an older table, filter or
  sort.
- **Filters.** Chips plus a free-form `WHERE` field (Enter applies, empty
  clears). Each condition is checked by `strata_drafts::check_condition`
  (a plain expression: no `UNION`, extra clauses, second statement or
  data-modifying CTE) and the whole query by `analyze`, then runs in a
  `READ ONLY` transaction. The statement shown above the grid is
  `TableQuery::to_sql`.
- **New rows.** They are listed above the loaded rows, whatever the sort and
  the filters, until Apply writes them. Grid positions count them first
  (`DataView::key_at`, `position_of`).
- **Read-only tables.** Rows are edited by their primary key, so only
  tables with a single-column one are editable (`TableData::read_only_reason`).
  Composite keys, no key, no columns, or a read-only connection (prod): the
  grid shows a lock badge and offers no edit or delete, and `apply_statements`
  refuses them too. Such rows are identified by position (`#3`), which never
  reaches SQL.
- **Start.** The screen is empty until a table is opened, unless the backend
  supplies a `StartView` (the mock does, for the demo).
- **UI tests.** `views/data/grid_tests.rs` drives the real grid in a headless
  window (`gpui-kit` `test-support`): wheel scrolling, page loading, stale
  pages under randomized task order, the WHERE field.

## Backends

`main.rs` installs `backend::PgBackend` by default, or `MockBackend` with
`STRATA_BACKEND=mock` (fixtures, no server; used by `cook/shoot.sh`).

- `backend/history.rs`: what ran from the console, in `console_history.json`
  (0600, next to `connections.toml`): the last 500 statements, at most 2 MB of
  SQL. An `ALTER ROLE … PASSWORD` stays in memory. Agents' reads aren't in it.
- `backend/queries.rs`: saved queries, one `.sql` file each in `queries/` next
  to `connections.toml`. Other tools may edit them: a file changed since it was
  opened is never overwritten.
- `backend/store.rs`: saved connections in `connections.toml` (OS config
  dir, or `$STRATA_CONFIG_DIR`), passwords in the system keychain
  (`keyring`, service `dev.strata.Strata`). The file never holds a secret.
  The connection screen (`views/connection.rs`) shows and saves every
  setting. A new connection can't take an existing name; editing (the button
  on its row in the sidebar) replaces the connection in place, and an
  empty password field keeps the stored password (a test uses it too).
  Renaming moves its keychain entry, agent access, agent sessions and console history with it, and its open
  tabs follow, drafts included. Deleting (from the same screen, after a
  confirmation) removes its settings, its password and its tabs. Neither is
  allowed while its tables have drafts not yet applied. A missing or unknown `environment` is prod, and prod is
  read-only. Debug builds open the screen at launch with
  `STRATA_DEV_OPEN=connection` or `STRATA_DEV_OPEN=edit:<name>`.
- SSH tunnels (`strata-db/src/tunnel.rs`, russh): a connection with a
  `[connection.ssh]` table reaches Postgres through a `direct-tcpip`
  channel of an SSH session to the bastion, handed to `tokio-postgres` as
  its socket (no local port), TLS on top as usual. The bastion's key must
  already be in `~/.ssh/known_hosts`; an unknown or changed key is refused.
  Authentication tries the private key file, then the keys of `ssh-agent`
  (the only way to use a key with a passphrase).
- `backend/pg.rs`: `PgBackend` maps saved connections to `strata-db`. Tables
  carry their connection (`TableRef::connection`); the console runs on the
  connection picked in its header, else the one of the last table opened
  (first saved one by default). The
  vector explorer only runs on the mock: `Backend::explores_vectors` hides it
  here, and vector tables open in the data viewer.
- Agents: each connection's `agent_access` (`none`, `read` or `draft`) is
  saved in `connections.toml`; missing means `none`, and a read-only
  connection (prod included) never gets more than `read`.
  `Backend::propose_changes` takes an agent's `INSERT`s, `UPDATE`s and
  `DELETE`s and drafts them like the console does (`strata_drafts::analyze`, then the
  preview `SELECT`), so the values shown as "before" come from the database.
  With `read` access the attempt is recorded as `Blocked` and nothing runs.
  `backend/sessions.rs` keeps sessions in `agent_sessions.json` (0600, next
  to the connections; pending ones always, plus the last 200 resolved).
  Apply writes exactly the reviewed rows, by primary key, for every table
  in one transaction (`Db::apply_all`); a row changed since the agent read
  it makes the session `Stale` and nothing is written. Tables are written in
  the order the statements name them, and the keys of the rows inserted are
  kept with the session: `get_session` returns them (`created_keys`).

## Tests

`scripts/test-all.sh` runs everything, starting a throwaway Postgres (local
binaries or Docker) unless `STRATA_TEST_DATABASE_URL` is set, and a
throwaway `sshd` (`scripts/sshd-for-tests.sh`) for the tunnel test when one
is installed. CI
(`.github/workflows/ci.yml`) runs the same on every PR: core crates with a
Postgres service on Linux, the app and its UI tests on macOS.

| Layer | Where | Checks |
| ----- | ----- | ------ |
| Unit | `#[cfg(test)]` in each crate | domain rules, parsing, formatting |
| SQL snapshots | `strata-drafts/tests/sql_snapshots.rs` | every generated statement (`insta`; update with `INSTA_UPDATE=always`, review the diff) |
| Properties / fuzz | `strata-drafts/tests/properties.rs` | identifiers, literals, cursors round-trip through the real parser; grid filters can't escape (`PROPTEST_CASES` for longer runs) |
| Console rules | `strata-drafts/tests/console_classification.rs` | what happens to each kind of statement |
| Live Postgres | `strata-db/tests/live*.rs` | round trip, pagination, 33 types, awkward names, optimistic concurrency, read-only enforcement, injection, timeouts |
| Live SSH | `strata-db/tests/live_ssh.rs` | tunnel to Postgres, unknown and changed host keys, refused keys (needs `STRATA_TEST_SSH`) |
| Backend rules | `strata-app/src/backend/pg.rs` | prod / unknown / read-only never apply, agents never write to prod, no secrets on disk |
| UI | `strata-app/src/views/data/grid_tests.rs` | headless window: virtualization, scrolling, stale pages, WHERE, sort, delete/restore, Apply |

The live tests are skipped without `STRATA_TEST_DATABASE_URL`. Each file
works in its own `strata_*` schema, which it drops and recreates: never
point them at a database you care about.

## Adding a screen

1. Create `views/<name>.rs` with a struct implementing `Render`,
   `EventEmitter<YourEvent>` and `CommandTarget`.
2. Add a `Route` variant and a segment in `render_screens` (`app/shell.rs`).
3. Create the entity in `Workspace::new`, subscribe to its events, and add it
   to the `match` in `Workspace::render` and `Workspace::on_key`.
