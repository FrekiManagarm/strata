# Strata architecture

Strata is a native Postgres client built with [GPUI](https://gpui-kit.com)
through `gpui-kit`. The code is split into layers that only depend inwards:

```text
app/      the window: routing, overlays, keyboard shortcuts, sidebar
  │
views/    one GPUI entity per screen (data, console, agents, vectors…)
  │
ui/       design tokens, shared components, SQL highlighting
  │
backend/  the `Backend` trait the views call + `MockBackend`
  │
domain/   plain Rust: tables, drafts, SQL, connections, agents, vectors
```

| Layer      | Depends on GPUI | Holds                                                    |
| ---------- | --------------- | -------------------------------------------------------- |
| `domain`   | no              | Types and rules. Unit-tested (`cargo test`).             |
| `backend`  | for `spawn` only| Data access. Blocking methods, run off the UI thread.    |
| `ui`       | yes             | How things look. No state.                               |
| `views`    | yes             | Screen state and rendering. Talk to the backend.         |
| `app`      | yes             | Wiring between screens. No business logic.               |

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
`domain::changeset::ChangeSet` (per table), are shown in the grid, and are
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

Implement `backend::Backend` (for example `backend/postgres.rs`) and install it
in `main.rs` instead of `MockBackend`. Nothing in `views/` or `app/` needs to
change. Notes for that implementation:

- `fetch_table` receives a `TableQuery`; build SQL from it with bound
  parameters (`TableQuery::to_sql` and `ChangeSet::to_sql` are for display).
- `run_sql` must classify statements (`domain::sql::classify`) and turn writes
  into drafts instead of running them.
- Errors are `anyhow::Error`; their message is shown to the user as is.

## Adding a screen

1. Create `views/<name>.rs` with a struct implementing `Render`,
   `EventEmitter<YourEvent>` and `CommandTarget`.
2. Add a `Route` variant and a nav entry in `app/sidebar.rs`.
3. Create the entity in `Workspace::new`, subscribe to its events, and add it
   to the `match` in `Workspace::render` and `Workspace::on_key`.
