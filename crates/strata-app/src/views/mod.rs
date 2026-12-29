//! The screens of the app. Each one is a GPUI entity with its own state; it
//! reads and writes data through [`crate::backend`] and talks to the rest of
//! the app only through the events it emits (see [`crate::app::Workspace`]).
//!
//! | Screen / overlay        | Module         |
//! | ----------------------- | -------------- |
//! | Data viewer             | [`data`]       |
//! | SQL console             | [`console`]    |
//! | Agent review (MCP)      | [`agents`]     |
//! | Vector explorer         | [`vectors`]    |
//! | Add or edit a connection | [`connection`] |
//! | Command palette (⌘K)    | [`palette`]    |
//! | Welcome (no connection) | [`welcome`]    |
//!
//! [`plug`] holds what the welcome and connection screens share.

pub mod agents;
pub mod connection;
pub mod console;
pub mod data;
pub mod graph;
pub mod palette;
pub mod plug;
pub mod recent;
pub mod switchboard;
pub mod vectors;
pub mod welcome;

use gpui_kit::{Context, Window};

use crate::app::keymap::Command;

/// A screen that reacts to keyboard [`Command`]s while it is active.
pub trait CommandTarget: Sized {
    /// Handle `command`; return whether it was used (to stop propagation).
    fn handle_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool;
}
