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

## Adding a real database

`backend/pg.rs` (`PgBackend`, on top of `strata-db`) and `backend/store.rs`
(saved connections + keychain) are written but not declared in
`backend/mod.rs` yet. Wiring them means adding `strata-db`, `serde`, `toml`,
`directories` and `keyring` to the binary and installing `PgBackend` in
`main.rs` instead of `MockBackend`. Nothing in `views/` or `app/` needs to
change. Notes for that implementation:

- `fetch_table` receives a `TableQuery`; build SQL from it with bound
  parameters (`TableQuery::to_sql` and `ChangeSet::to_sql` are for display).
- `run_sql` must classify statements (`strata_drafts::analyze`) and turn writes
  into drafts instead of running them.
- Errors are `anyhow::Error`; their message is shown to the user as is.

## Adding a screen

1. Create `views/<name>.rs` with a struct implementing `Render`,
   `EventEmitter<YourEvent>` and `CommandTarget`.
2. Add a `Route` variant and a nav entry in `app/sidebar.rs`.
3. Create the entity in `Workspace::new`, subscribe to its events, and add it
   to the `match` in `Workspace::render` and `Workspace::on_key`.
