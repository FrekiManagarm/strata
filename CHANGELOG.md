# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
