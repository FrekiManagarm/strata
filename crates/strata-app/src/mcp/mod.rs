//! The MCP server agents reach through `strata mcp`.
//!
//! It listens on a Unix socket in the config directory
//! ([`strata_mcp::socket_path`]; the directory is the user's alone, the
//! socket too), on a tokio runtime of its own, and answers each client with
//! the [`tools`] over the app's [`Backend`]. Who the agent is comes from the
//! name its client gives when it connects.
//!
//! After a call that changes sessions, the agents screen reloads (see
//! [`watch_sessions`]).

pub mod tools;
#[cfg(all(test, unix))]
mod relay_tests;

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui_kit::{App, Entity, Global};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::Value;
use tokio::sync::watch;

use crate::backend::Backend;
use crate::views::agents::AgentsView;
use strata_core::agent::AgentKind;

/// How long a client has to finish the MCP handshake.
const HANDSHAKE: Duration = Duration::from_secs(30);
/// How often `get_session` looks again while it waits.
const POLL: Duration = Duration::from_secs(1);

/// Bumped after every call that may have changed sessions.
struct SessionsChanged(watch::Receiver<u64>);

impl Global for SessionsChanged {}

/// Serve agents on the config directory's socket, from a thread of its own.
/// Does nothing when another Strata already answers there.
pub fn start(backend: Arc<dyn Backend>, cx: &mut App) {
    let Some(dir) = strata_mcp::config_dir() else {
        tracing::warn!("no config directory: agents can't reach Strata");
        return;
    };
    let (changed, receiver) = watch::channel(0);
    let started = std::thread::Builder::new().name("strata-mcp".into()).spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("strata-mcp").enable_all().build();
        match runtime {
            Ok(runtime) => runtime.block_on(async move {
                if let Err(e) = socket::serve(&dir, backend, Arc::new(changed)).await {
                    tracing::warn!("the MCP server stopped: {e:#}");
                }
            }),
            Err(e) => tracing::warn!("couldn't start the MCP server: {e}"),
        }
    });
    match started {
        Ok(_) => cx.set_global(SessionsChanged(receiver)),
        Err(e) => tracing::warn!("couldn't start the MCP server: {e}"),
    }
}

/// Reload `agents` whenever an agent proposes or withdraws a session.
pub fn watch_sessions(agents: &Entity<AgentsView>, cx: &mut App) {
    let Some(changes) = cx.try_global::<SessionsChanged>() else { return };
    let mut changes = changes.0.clone();
    let agents = agents.downgrade();
    cx.spawn(async move |cx| {
        while changes.changed().await.is_ok() {
            if agents.update(cx, |agents, cx| agents.reload(cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(unix)]
mod socket {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::path::Path;
    use std::sync::Arc;

    use anyhow::{Context, Result, bail};
    use rmcp::ServiceExt;
    use tokio::net::UnixListener;
    use tokio::sync::watch;

    use super::{HANDSHAKE, Server};
    use crate::backend::Backend;

    /// Accept clients until the app quits.
    pub async fn serve(dir: &Path, backend: Arc<dyn Backend>, changed: Arc<watch::Sender<u64>>) -> Result<()> {
        let Some(listener) = listen(dir)? else {
            tracing::info!("another Strata serves agents already");
            return Ok(());
        };
        loop {
            let (stream, _) = listener.accept().await?;
            let server = Server { backend: backend.clone(), changed: changed.clone() };
            tokio::spawn(async move {
                match tokio::time::timeout(HANDSHAKE, server.serve(stream)).await {
                    Ok(Ok(running)) => {
                        let _ = running.waiting().await;
                    }
                    Ok(Err(e)) => tracing::info!("an MCP client left during the handshake: {e}"),
                    Err(_) => tracing::info!("an MCP client never finished the handshake"),
                }
            });
        }
    }

    /// Bind the socket in `dir`, readable by this user only. `None` when
    /// another Strata answers on it; a socket left by one that quit is
    /// replaced.
    fn listen(dir: &Path) -> Result<Option<UnixListener>> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;
        let path = strata_mcp::socket_path(dir);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !meta.file_type().is_socket() {
                bail!("{} isn't a socket: move it away so agents can reach Strata", path.display());
            }
            if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                return Ok(None);
            }
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path).with_context(|| format!("listening on {}", path.display()))?;
        fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        Ok(Some(listener))
    }
}

#[cfg(not(unix))]
mod socket {
    use std::path::Path;
    use std::sync::Arc;

    use tokio::sync::watch;

    use crate::backend::Backend;

    /// Named pipes come later: agents can't reach Strata on this platform yet.
    pub async fn serve(_: &Path, _: Arc<dyn Backend>, _: Arc<watch::Sender<u64>>) -> anyhow::Result<()> {
        anyhow::bail!("agents can't reach Strata on this platform yet")
    }
}

/// One client's connection.
struct Server {
    backend: Arc<dyn Backend>,
    changed: Arc<watch::Sender<u64>>,
}

/// The tools, as rmcp types.
fn tool_list() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        strata_mcp::tools().into_iter().map(|t| serde_json::from_value(t).expect("the tool list is valid MCP")).collect()
    })
}

impl Server {
    /// Run a blocking tool call on a thread that may block.
    async fn blocking<T: Send + 'static>(&self, call: impl FnOnce(&dyn Backend) -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let backend = self.backend.clone();
        tokio::task::spawn_blocking(move || call(backend.as_ref()))
            .await
            .unwrap_or_else(|_| Err("Strata hit an internal error running this tool. Nothing was changed.".into()))
    }

    /// `get_session`, waiting up to `wait_seconds` for the user to decide.
    async fn get_session(&self, agent: AgentKind, args: tools::Args, context: &RequestContext<RoleServer>) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(tools::wait_seconds(&args)?);
        let (agent, args) = (Arc::new(agent), Arc::new(args));
        loop {
            let (a, g) = (agent.clone(), args.clone());
            let (value, pending) = self.blocking(move |b| tools::session(b, &a, &g)).await?;
            if !pending || Instant::now() >= deadline {
                return Ok(value);
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL) => {}
                _ = context.ct.cancelled() => return Ok(value),
            }
        }
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("strata", env!("CARGO_PKG_VERSION")).with_title("Strata"))
            .with_instructions(strata_mcp::INSTRUCTIONS)
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tool_list().to_vec()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tool_list().iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        if self.get_tool(&name).is_none() {
            return Err(ErrorData::invalid_params(format!("Strata has no tool named {name}."), None));
        }
        // From the handshake, or from each request's `_meta` for agents on
        // the protocol without one.
        let agent = AgentKind::from_client(context.client_info().map(|info| info.name).as_deref().unwrap_or_default());
        let args = request.arguments.unwrap_or_default();
        let outcome = match name.as_str() {
            "get_session" => self.get_session(agent, args, &context).await,
            _ => {
                let tool = name.clone();
                let outcome = self.blocking(move |b| tools::call(b, &agent, &tool, &args).unwrap_or_else(|| Err("Unknown tool.".into()))).await;
                if matches!(name.as_str(), "propose_changes" | "withdraw_session") {
                    // Even a refused proposal may have left a blocked session.
                    self.changed.send_modify(|n| *n += 1);
                }
                outcome
            }
        };
        Ok(match outcome {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(serde_json::to_string(&value).unwrap_or_default())]),
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use rmcp::ServiceExt;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};

    use super::*;
    use crate::backend::MockBackend;

    /// An MCP client speaking JSON lines, as `strata mcp` forwards them.
    struct Client {
        write: WriteHalf<DuplexStream>,
        lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
        next: u64,
    }

    impl Client {
        async fn notify(&mut self, method: &str) {
            let line = format!("{}\n", json!({ "jsonrpc": "2.0", "method": method }));
            self.write.write_all(line.as_bytes()).await.unwrap();
        }

        /// Send a request and read its response.
        async fn request(&mut self, method: &str, params: Value) -> Value {
            self.next += 1;
            let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }));
            self.write.write_all(line.as_bytes()).await.unwrap();
            loop {
                let reply: Value = serde_json::from_str(&self.lines.next_line().await.unwrap().unwrap()).unwrap();
                if reply["id"] == self.next {
                    return reply;
                }
            }
        }

        /// Call a tool: its text, and whether it is an error.
        async fn call(&mut self, name: &str, arguments: Value) -> (String, bool) {
            let reply = self.request("tools/call", json!({ "name": name, "arguments": arguments })).await;
            let result = &reply["result"];
            (result["content"][0]["text"].as_str().unwrap_or_default().to_string(), result["isError"] == true)
        }
    }

    #[test]
    fn an_agent_is_known_by_its_client_and_calls_the_tools() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (ours, theirs) = tokio::io::duplex(1 << 20);
            let (changed, mut sessions_changed) = watch::channel(0);
            let server = Server { backend: Arc::new(MockBackend::new()), changed: Arc::new(changed) };
            tokio::spawn(async move { server.serve(theirs).await.unwrap().waiting().await });
            let (read, write) = tokio::io::split(ours);
            let mut client = Client { write, lines: BufReader::new(read).lines(), next: 0 };

            let init = client
                .request(
                    "initialize",
                    json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "codex-mcp-client", "version": "1" } }),
                )
                .await;
            assert_eq!(init["result"]["serverInfo"]["name"], "strata");
            assert!(init["result"]["capabilities"]["tools"].is_object());
            client.notify("notifications/initialized").await;

            let list = client.request("tools/list", json!({})).await;
            assert_eq!(list["result"]["tools"].as_array().unwrap().len(), strata_mcp::tools().len());

            let (text, error) = client.call("list_connections", json!({})).await;
            assert!(!error, "{text}");
            let names: Vec<String> =
                serde_json::from_str::<Value>(&text).unwrap()["connections"].as_array().unwrap().iter().map(|c| c["name"].to_string()).collect();
            assert_eq!(names, ["\"localhost\"", "\"staging\"", "\"prod-eu\""]);

            // Codex sees its own session, not Claude Code's.
            let (text, error) = client.call("get_session", json!({ "session_id": "cx" })).await;
            assert!(!error, "{text}");
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["status"], "pending");
            assert_eq!(client.call("get_session", json!({ "session_id": "cc" })).await, ("Unknown session cc.".into(), true));

            // Failures are tool results the agent reads, not protocol errors.
            let (text, error) = client.call("query", json!({ "connection": "nowhere", "sql": "SELECT 1" })).await;
            assert_eq!((text.as_str(), error), ("Unknown connection “nowhere”.", true));
            let (text, error) = client.call("query", json!({ "connection": "staging" })).await;
            assert!(error && text.contains("“sql” is missing"), "{text}");
            let unknown = client.request("tools/call", json!({ "name": "drop_database", "arguments": {} })).await;
            assert!(unknown["error"].is_object(), "{unknown}");

            // A proposal, even refused, makes the agents screen reload.
            let before = *sessions_changed.borrow_and_update();
            client.call("propose_changes", json!({ "connection": "localhost", "task": "t", "message": "m", "statements": [] })).await;
            assert!(sessions_changed.has_changed().unwrap());
            assert_ne!(*sessions_changed.borrow(), before);
        });
    }

    #[test]
    fn query_results_are_bounded() {
        let backend = MockBackend::new();
        let agent = AgentKind::Codex;
        let args = |v: Value| v.as_object().cloned().unwrap();
        let rows = tools::call(&backend, &agent, "query", &args(json!({ "connection": "staging", "sql": "SELECT * FROM users", "limit": 2 })))
            .unwrap()
            .unwrap();
        assert_eq!((rows["row_count"].as_u64(), rows["more_rows"].as_bool()), (Some(2), Some(true)));
        assert_eq!(rows["columns"].as_array().unwrap().len(), rows["rows"][0].as_array().unwrap().len());
        let err = tools::call(&backend, &agent, "query", &args(json!({ "connection": "staging", "sql": "SELECT 1", "limit": "ten" })))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("whole number"), "{err}");
        let err = tools::call(&backend, &agent, "query", &args(json!({ "connection": "staging", "sql": "UPDATE users SET plan = 'free' WHERE id = 1" })))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("propose_changes"), "{err}");
        assert!(tools::call(&backend, &agent, "nope", &args(json!({}))).is_none());
    }
}
