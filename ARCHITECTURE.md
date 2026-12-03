# Strata architecture

Strata is a native Postgres client built with [GPUI](https://gpui-kit.com)
through `gpui-kit`. It is a Cargo workspace (`crates/`) producing one binary, `strata`,
with two modes: `strata` opens the app, `strata mcp` is the relay agents launch.
Everything depends inwards:

```text
crates/strata-app/src/    the `strata` binary (GPUI)
  app/      the window: routing, overlays, keyboard shortcuts, sidebar
  views/    one GPUI entity per screen (data, console, agents, vectors…)
  ui/       design tokens, shared components, SQL highlighting
  backend/  the `Backend` trait the views call + `MockBackend`
     │
crates/strata-mcp/        `strata mcp`: stdio ↔ local socket relay (stub for now)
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
| `strata-mcp`    | no   | later | MCP relay to the running app. Stub until step 6.       |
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
   (`DataEvent`, `SidebarEvent`, `PaletteEvent`…). `app::Workspace` subscribes
   to all of them and decides what happens (navigate, open a dialog, reload the
   explorer). Screens never hold references to each other.

## Drafts and Apply

Edits in the data viewer never write immediately. They go into a
`strata_core::changeset::ChangeSet` (per table), are shown in the grid, and are
sent with `Backend::apply` in one transaction after the user confirms in
`views::data::apply_dialog`. Writes typed in the SQL console are intercepted
by the backend the same way. Agents' changes arrive as `AgentSession`s and are
applied or rejected from the agent review screen.

## Keyboard

`app::keymap` maps keystrokes to `Command`s in the root view's capture phase
(inputs would otherwise swallow `Esc` and `⌘↵`). The workspace handles
`⌘K` and `Esc` on overlays itself and forwards the rest to the active screen
through the `views::CommandTarget` trait.

## Backends

`main.rs` installs `backend::PgBackend` by default, or `MockBackend` with
`STRATA_BACKEND=mock` (fixtures, no server; used by `cook/shoot.sh`).

- `backend/store.rs`: saved connections in `connections.toml` (OS config
  dir, or `$STRATA_CONFIG_DIR`), passwords in the system keychain
  (`keyring`, service `dev.strata.Strata`). The file never holds a secret.
  `password_command`, `password_ttl_secs`, `project` and
  `statement_timeout_secs` are file-only for now; saving from the form keeps
  them. A missing or unknown `environment` is prod, and prod is read-only.
- `backend/pg.rs`: `PgBackend` maps saved connections to `strata-db`. Tables
  carry their connection (`TableRef::connection`); the console runs on the
  connection of the last table opened (first saved one by default). Agent
  sessions and the vector explorer are still served by the mock.

### Tests against a real Postgres

```sh
export STRATA_TEST_DATABASE_URL=postgres://user:pw@localhost:5432/scratch
cargo test -p strata-db --test live   # creates the strata_live schema
cargo test -p strata-app              # PgBackend end to end on that schema
```

## Adding a screen

1. Create `views/<name>.rs` with a struct implementing `Render`,
   `EventEmitter<YourEvent>` and `CommandTarget`.
2. Add a `Route` variant and a nav entry in `app/sidebar.rs`.
3. Create the entity in `Workspace::new`, subscribe to its events, and add it
   to the `match` in `Workspace::render` and `Workspace::on_key`.
