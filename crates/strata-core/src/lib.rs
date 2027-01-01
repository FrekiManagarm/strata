//! Domain model: what Strata is about, with no UI and no I/O.
//!
//! Everything here is plain Rust so it can be unit-tested and shared by the
//! app's backends and views, `strata-db` and `strata-drafts`. Nothing in this
//! crate depends on GPUI, tokio or the network.
//!
//! | Module         | Holds                                                     |
//! | -------------- | --------------------------------------------------------- |
//! | [`table`]      | Tables, columns, rows and cell values                     |
//! | [`query`]      | The `SELECT` behind the data grid (filters, sort, limit)  |
//! | [`changeset`]  | Draft edits and deletes waiting for Apply                 |
//! | [`sql`]        | SQL literals, statement classification, keywords          |
//! | [`json`]       | jsonb parsing and formatting                              |
//! | [`console`]    | Results of statements run from the SQL console            |
//! | [`catalog`]    | The explorer tree (connections, schemas, tables…)         |
//! | [`connection`] | Connection settings, environments, URL parsing            |
//! | [`agent`]      | Agent sessions, proposed changes, MCP access levels       |
//! | [`vectors`]    | Similarity search over pgvector columns                   |

pub mod agent;
pub mod catalog;
pub mod changeset;
pub mod connection;
pub mod console;
pub mod graph;
pub mod json;
pub mod plan;
pub mod query;
pub mod sql;
pub mod table;
pub mod vectors;
