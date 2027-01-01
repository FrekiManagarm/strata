<div align="center">

# Strata

**A native database client where agents propose and you approve.**

Built in Rust on [GPUI](https://gpui-kit.com). Every write, yours or an agent's, lands as a draft first.
Nothing touches your database until you've seen the diff and pressed Apply.

[![CI](https://github.com/FrekiManagarm/strata/actions/workflows/ci.yml/badge.svg)](https://github.com/FrekiManagarm/strata/actions/workflows/ci.yml)
![Rust 2024](https://img.shields.io/badge/rust-2024_edition-orange?logo=rust)
![Postgres](https://img.shields.io/badge/postgres-native-336791?logo=postgresql&logoColor=white)
![Status](https://img.shields.io/badge/status-early_preview-yellow)

<img src="docs/screenshots/data.png" alt="Strata data viewer: connections and tables in the sidebar, the filter field, the grid and the selected row's details" width="100%">

</div>

## Why Strata

Coding agents are good at SQL. Letting them run it against a real database is a different story.
Strata sits between them and Postgres:

- **Drafts, not writes.** Edits in the grid, rows added there, `INSERT`s, `UPDATE`s and `DELETE`s typed in the console, and changes from agents all go into a change set.
  You review the diff row by row, then Apply runs it in one transaction.
- **Prod is read-only.** Every connection has an environment (`local`, `staging`, `prod`). Prod, or any connection
  with no environment, can't be written to, and agents can never be given write access to it.
- **Reads stay reads.** Grid queries and filters run inside `READ ONLY` transactions, and a free-form `WHERE`
  is parsed with the real Postgres parser before it runs, so it can't smuggle in a second statement.
- **No secrets on disk.** Saved connections live in a TOML file; passwords live in the system keychain
  (or come from a `password_command`).
- **Native and fast.** A GPU-rendered UI, a virtualized grid that pages 500 rows at a time with keyset pagination,
  and no Electron.

## A tour

<table>
<tr>
<td width="50%"><img src="docs/screenshots/agents.png" alt="Agent review screen"></td>
<td width="50%"><img src="docs/screenshots/console.png" alt="SQL console"></td>
</tr>
<tr>
<td><b>Agent review.</b> Each agent session shows its message and the exact rows it wants to delete or change.
Pick which changes to keep, then apply or reject. Per-connection access: Off, Read or Draft (prod never goes past Read).</td>
<td><b>SQL console.</b> Editor with highlighting, result grid, query plan, history and saved queries.
Writes typed here are intercepted and turned into drafts.</td>
</tr>
<tr>
<td><img src="docs/screenshots/vectors.png" alt="Vector explorer"></td>
<td><img src="docs/screenshots/palette.png" alt="Command palette"></td>
</tr>
<tr>
<td><b>Vector explorer.</b> Run a query against a <code>pgvector</code> column, see its nearest neighbors
on a 2D projection, and spot retrieval problems such as outdated sources. On demo data only for now.</td>
<td><b>Command palette.</b> <kbd>⌘K</kbd> to jump to any table, column or action.</td>
</tr>
</table>

## Status

Strata is an early preview. Here's where each part stands:

| Area | State |
| --- | --- |
| Data viewer: browse, filter, sort, paginate, add, edit and delete rows, Apply | Works against real Postgres |
| Saved connections, keychain, environments, read-only prod | Works |
| SQL console with write interception | Works |
| Agent review and per-connection access | Works: sessions and access are saved |
| Vector explorer | Hidden until it searches real tables; try it on fixtures with `STRATA_BACKEND=mock` |
| `strata mcp`, the relay agents connect to | Works on macOS and Linux; Windows later |
| MySQL, SQLite | Not planned yet |

Developed and tested on macOS. CI also runs the core crates on Linux.

## Getting started

### Install

Download `Strata-vX.Y.Z-arm64.dmg` (Apple silicon) or `Strata-vX.Y.Z-x86_64.dmg` (Intel) from the [latest release](https://github.com/FrekiManagarm/strata/releases/latest), open it and drag Strata onto Applications.
The app is signed and notarized. When a newer version is out, Strata offers to install it and restarts into it.
Versions up to 0.3.5 can't do that: install the newer DMG over them once.

The same releases carry a bare `strata` binary per target (`strata-vX.Y.Z-<target>.tar.gz`), which updates itself too.

### Build from source

You need a recent stable Rust toolchain (edition 2024, so 1.85 or newer) and a C compiler (for `pg_query`).

```sh
git clone https://github.com/FrekiManagarm/strata
cd strata
cargo run --release
```

No database at hand? Run it on fixtures:

```sh
STRATA_BACKEND=mock cargo run
```

Connections are saved to `connections.toml` in your OS config directory (override with `STRATA_CONFIG_DIR`).
What you run in the SQL console is kept next to it in `console_history.json`, as typed and not encrypted, readable by you only; **Clear** in the console removes it.
Queries you save there are plain `.sql` files in the `queries` folder next to it, shared by every connection: open them in another
editor or keep them in git.
Paste a `postgres://` URL on the welcome screen or in New connection (<kbd>⌘N</kbd>). Strata finds the servers running on this
machine from Docker and open local ports only; it never reads `.env` files.

### Connecting an agent

Add Strata to your agent as an MCP server that runs `strata mcp`. With Claude Code:

```sh
claude mcp add strata -- /Applications/Strata.app/Contents/MacOS/strata mcp
```

Use `strata mcp` instead if the bare `strata` binary is on your `PATH`.

The relay forwards to the running app over a local socket, readable by you only. The app owns connections, drafts
and the review queue, so an agent can't go around you. Agents see no connection until you give it READ or DRAFT
access on the Agents screen. If Strata isn't open, the agent still sees the tools, and each call answers that
Strata isn't running; it works as soon as you open Strata, without restarting the agent.

## Keyboard

| Keys | Action |
| --- | --- |
| <kbd>⌘K</kbd> | Command palette |
| <kbd>⌘P</kbd> | Filter the sidebar's tables |
| <kbd>⌘E</kbd> | SQL console |
| <kbd>⌘↵</kbd> | Run, save or search (the screen's main action) |
| <kbd>⌘S</kbd> | Apply pending changes, or save the query in the SQL console (<kbd>⌘⇧S</kbd>: under another name) |
| <kbd>⌘I</kbd> | New row in the table |
| <kbd>⌘D</kbd> | Duplicate the selected row |
| <kbd>⌘\\</kbd> | Split the data viewer: a second table side by side, from any connection |
| <kbd>⌃1</kbd>…<kbd>⌃9</kbd> | Switch to a connection |
| <kbd>⌘N</kbd> | New connection |
| <kbd>⌘O</kbd> | All connections, by environment: type to filter |
| <kbd>⌃Tab</kbd> | Recent places: hold <kbd>⌃</kbd>, tap Tab to step to older places (<kbd>⇧</kbd> the other way), let go to switch |
| <kbd>⌘B</kbd> | Show or hide the sidebar |
| <kbd>Esc</kbd> | Close the overlay, cancel the edit |

## How it's built

One Cargo workspace, one binary. Everything depends inwards:

```text
strata-app      the GPUI app: window, screens, design tokens, Backend trait
strata-mcp      `strata mcp`, the stdio ↔ local socket relay
strata-db       Postgres driver on its own tokio runtime: introspection, READ ONLY reads, Apply
strata-drafts   SQL analysis with pg_query: statement classification, Apply SQL
strata-core     plain Rust types and rules: tables, change sets, connections, agents
```

The full picture, including data flow and how to add a screen, is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Tests

```sh
scripts/test-all.sh
```

This starts a throwaway Postgres (local binaries or Docker) unless `STRATA_TEST_DATABASE_URL` is set, then runs:

- unit tests in every crate
- `insta` snapshots of every generated SQL statement
- property tests that round-trip identifiers, literals and cursors through the real parser, and check grid filters can't escape
- live Postgres tests: 33 column types, awkward names, pagination, optimistic concurrency on Apply, read-only enforcement, injection, timeouts
- backend rules: prod and unknown environments never apply, agents never write to prod, no secrets on disk
- headless UI tests that drive the real grid: virtualization, scrolling, stale pages, filters, sort, delete and restore, Apply

The live tests create and drop their own `strata_*` schemas. Never point them at a database you care about.

## Contributing

Issues and pull requests are welcome. Commits follow [Conventional Commits](https://www.conventionalcommits.org)
(`feat:`, `fix:`, `test:`, `chore:`), and CI must be green.
