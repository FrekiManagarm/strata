//! `strata mcp`: the process an agent launches
//! (`claude mcp add strata -- strata mcp`).
//!
//! It will be a thin relay: MCP on stdio from the agent, forwarded to the
//! running Strata app over a local socket (Unix socket on macOS/Linux, named
//! pipe on Windows). The app owns connections, drafts and the review queue,
//! so an agent's writes can never bypass human review. If the app is not
//! running, the relay answers "Open Strata" and does nothing else.
//!
//! Not implemented yet (build step 6): for now it only says so.

/// Message shown when the relay can't reach the app.
pub const APP_NOT_RUNNING: &str = "Strata isn't running. Open Strata, then retry.";

/// Run the relay until stdin closes.
pub fn run() -> anyhow::Result<()> {
    anyhow::bail!("the Strata MCP relay isn't available yet. {APP_NOT_RUNNING}")
}
