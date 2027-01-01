# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.1](https://github.com/FrekiManagarm/strata/compare/v0.4.0...v0.4.1) - 2027-01-01

### Added

- save queries from the SQL console
- show the query plan in the SQL console
- pick the connection the SQL console runs on

## [0.4.0](https://github.com/FrekiManagarm/strata/compare/v0.3.7...v0.4.0) - 2027-01-01

### Added

- keep the SQL console's history across restarts
- draft INSERT statements from the SQL console and agents
- add and duplicate rows from the data grid

### Fixed

- keep the drafts made by UPDATE and DELETE in the SQL console
- [**breaking**] refuse functions that run SQL given as text
- refuse functions that act outside the transaction wherever a query calls them

## [0.3.7](https://github.com/FrekiManagarm/strata/compare/v0.3.6...v0.3.7) - 2026-12-29

### Added

- [**breaking**] edit rows directly in a new row inspector
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid
- connect coding agents to Strata with `strata mcp`

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.6](https://github.com/FrekiManagarm/strata/compare/v0.3.5...v0.3.6) - 2026-12-29

### Added

- let Strata.app update itself from the update notice
- [**breaking**] edit rows directly in a new row inspector
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid
- connect coding agents to Strata with `strata mcp`

### Fixed

- move the logo to the left edge in full screen
- hide the vector explorer on real databases
- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into fix/fullscreen-logo
- Merge pull request #73 from FrekiManagarm/fix/hide-mock-vectors
- name the Strata.app archive after the tag on manual rebuilds too
- Merge remote-tracking branch 'origin/dev' into feat/bundle-self-update
- relaunch Strata.app only after the old instance quits
- harden the Strata.app swap
- verify and swap in a new Strata.app from a signed archive
- tell portable binaries and app bundles apart in the updater
- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.5](https://github.com/FrekiManagarm/strata/compare/v0.3.4...v0.3.5) - 2026-12-27

### Added

- redesign the app around one sidebar and soft, rounded panes
- [**breaking**] edit rows directly in a new row inspector
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid
- connect coding agents to Strata with `strata mcp`

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.4](https://github.com/FrekiManagarm/strata/compare/v0.3.3...v0.3.4) - 2026-12-22

### Added

- [**breaking**] edit rows directly in a new row inspector
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid
- connect coding agents to Strata with `strata mcp`

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.3](https://github.com/FrekiManagarm/strata/compare/v0.3.2...v0.3.3) - 2026-12-22

### Added

- show the agent's logo on its proposals
- [**breaking**] edit rows directly in a new row inspector
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid
- connect coding agents to Strata with `strata mcp`

### Fixed

- stop sideways scrolling in the data grid from also scrolling rows
- size the columns of a proposed change to their values
- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge pull request #63 from FrekiManagarm/fix/grid-scroll-axis
- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.2](https://github.com/FrekiManagarm/strata/compare/v0.3.1...v0.3.2) - 2026-12-22

### Added

- connect coding agents to Strata with `strata mcp`
- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.1](https://github.com/FrekiManagarm/strata/compare/v0.3.0...v0.3.1) - 2026-12-22

### Added

- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.3.0](https://github.com/FrekiManagarm/strata/compare/v0.2.3...v0.3.0) - 2026-12-22

### Added

- [**breaking**] plug in databases from full-screen welcome and connection screens
- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- make JSON values readable in the row inspector
- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.2.3](https://github.com/FrekiManagarm/strata/compare/v0.2.2...v0.2.3) - 2026-12-21

### Added

- let coding agents reach Strata over MCP while the app is open
- relations graph of a row (parents, children, recenter)
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- fit the top band on one line
- drop the status band at the bottom of the window
- tighten the layout so tables, rows and proposals get more room
- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.2.2](https://github.com/FrekiManagarm/strata/compare/v0.2.1...v0.2.2) - 2026-12-20

### Added

- let coding agents reach Strata over MCP while the app is open
- agent review in the Instrument layout, with OFF/READ/DRAFT access
- relations graph of a row (parents, children, recenter)
- split view as two modules with channel and table pickers
- switchboard (⌘O) and recent contexts (⌃Tab)
- connection channels, a column navigator and a status band
- switch the app to the light "Instrument" design
- save agent access and apply reviewed agent changes to the real database
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge remote-tracking branch 'origin/dev' into feat/mcp-server
- Merge remote-tracking branch 'origin/dev' into feat/agent-review
- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.2.1](https://github.com/FrekiManagarm/strata/compare/v0.2.0...v0.2.1) - 2026-12-12

### Added

- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- cancel a running statement from the console
- free-form WHERE filter above the grid

### Fixed

- bound the console history and skip copying grid rows without drafts
- stop the inspector redoing work on every frame
- keep secrets out of config files, logs and command lines
- quote names and values in the SQL shown for agent changes
- [**breaking**] require TLS for servers off this machine
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.2.0](https://github.com/FrekiManagarm/strata/compare/v0.1.3...v0.2.0) - 2026-12-09

### Added

- cancel a running statement from the console
- pick a color for each connection
- connect through an SSH tunnel
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- free-form WHERE filter above the grid

### Fixed

- only read a stored password for the server it was saved for
- keep slow queries and unreachable hosts from freezing the interface
- stop re-reading the connections file on every query
- bound the console history and skip copying grid rows without drafts
- stop the data grid from growing without limit
- stop the inspector redoing work on every frame
- keep the console responsive on large results
- only install updates signed with the release key
- keep secrets out of config files, logs and command lines
- never send a saved password to a different server
- [**breaking**] require TLS for servers off this machine
- quote names and values in the SQL shown for agent changes
- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction
- close database sessions left unused for 10 minutes
- load grid pages in one round trip after the first
- bound SSH and tunneled logins, and pin standard string quoting
- [**breaking**] refuse functions that act outside the read-only transaction

### Other

- Merge branch 'fix/hardening' into fix/hardening-followup
- Merge remote-tracking branch 'origin/dev' into fix/hardening
- clear clippy warnings
- share the catalog instead of copying it
- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- check the statement timeout without pg_sleep, which is now refused
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.1.3](https://github.com/FrekiManagarm/strata/compare/v0.1.2...v0.1.3) - 2026-12-07

### Added

- rename and delete connections from the edit dialog
- filter each column from its header and redesign the row details panel
- edit connections and save every setting from the dialog
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- free-form WHERE filter above the grid

### Fixed

- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction

### Other

- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.1.2](https://github.com/FrekiManagarm/strata/compare/v0.1.1...v0.1.2) - 2026-12-05

### Added

- edit connections and save every setting from the dialog
- filter each column from its header and redesign the row details panel
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- free-form WHERE filter above the grid

### Fixed

- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction

### Other

- Merge remote-tracking branch 'origin/main' into feat/connection-settings
- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub

## [0.1.1](https://github.com/FrekiManagarm/strata/compare/v0.1.0...v0.1.1) - 2026-12-05

### Added

- filter each column from its header and redesign the row details panel
- welcome screen when no database is connected
- lens navigation for the data viewer
- paginate table reads (keyset on the primary key, OFFSET otherwise)
- wire PgBackend and the keychain store
- free-form WHERE filter above the grid

### Fixed

- harden the data viewer against real-world tables
- optimistic concurrency on Apply, no silent char(n)/bit(n) truncation
- restore workspace build after strata-core extraction

### Other

- push
- Merge pull request #8 from FrekiManagarm/fix/data-viewer-stability
- SQL snapshots, property tests and console classification battery
- Merge branch 'main' of github.com:FrekiManagarm/strata
- add NOSE INSP type
- security, PgBackend rules and grid interaction batteries
- move the app into crates/strata-app, add strata-mcp stub
