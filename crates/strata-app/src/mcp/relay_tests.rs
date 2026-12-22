//! `strata mcp` against the real server: what an agent sees with the app
//! closed, opened later, and quitting mid-call.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::watch;

use crate::backend::MockBackend;

/// A config directory of its own, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("strata-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn socket(&self) -> PathBuf {
        strata_mcp::socket_path(&self.0)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Strata, serving agents on `dir` until dropped.
fn open_app(dir: &Path) -> Runtime {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (changed, _) = watch::channel(0);
    let served = dir.to_path_buf();
    runtime.spawn(async move { super::socket::serve(&served, Arc::new(MockBackend::new()), Arc::new(changed)).await.unwrap() });
    for _ in 0..200 {
        if UnixStream::connect(strata_mcp::socket_path(dir)).is_ok() {
            return runtime;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the app never listened");
}

/// Quit the app as a crash would: connections drop, the socket file stays.
fn quit_app(app: Runtime) {
    app.shutdown_background();
}

/// An agent running `strata mcp`.
struct Agent {
    input: std::io::PipeWriter,
    lines: Receiver<Value>,
    next: u64,
}

impl Agent {
    fn launch(socket: &Path) -> Self {
        let (relay_in, input) = std::io::pipe().unwrap();
        let (output, relay_out) = std::io::pipe().unwrap();
        let socket = socket.to_path_buf();
        std::thread::spawn(move || strata_mcp::relay(BufReader::new(relay_in), relay_out, Some(socket)).unwrap());
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if send.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        Agent { input, lines, next: 0 }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input, "{message}").unwrap();
    }

    /// Send a request without waiting: its id.
    fn ask(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }));
        self.next
    }

    /// The answer to request `id`.
    fn answer(&mut self, id: u64) -> Value {
        loop {
            let message = self.lines.recv_timeout(Duration::from_secs(10)).expect("no answer within 10 s");
            if message["id"] == id {
                return message;
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.ask(method, params);
        self.answer(id)
    }

    /// Call a tool: its text, and whether it is an error.
    fn call(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let result = self.request("tools/call", json!({ "name": name, "arguments": arguments }))["result"].clone();
        (result["content"][0]["text"].as_str().unwrap_or_default().to_string(), result["isError"] == true)
    }
}

/// What the app itself answers to the last of `requests`, sent in order on
/// one connection to `socket`.
fn app_answer(socket: &Path, requests: &[Value]) -> Value {
    let mut stream = UnixStream::connect(socket).unwrap();
    for request in requests {
        writeln!(stream, "{request}").unwrap();
    }
    let id = &requests.last().unwrap()["id"];
    for line in BufReader::new(stream).lines() {
        let answer: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if answer["id"] == *id {
            return answer;
        }
    }
    panic!("the app closed without answering");
}

fn initialize(version: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "codex-mcp-client", "version": "1" } }
    })
}

/// A request on the protocol without a handshake: who asks rides in `_meta`.
fn inline(method: &str, params: Value) -> Value {
    let mut params = params;
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "codex-mcp-client", "version": "1" }
    });
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
}

#[test]
fn with_the_app_closed_the_relay_answers_as_the_app_would() {
    let dir = Dir::new("relay-offline");
    let app = open_app(&dir.0);
    let socket = dir.socket();
    let handshake = || vec![initialize("2025-06-18"), json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })];
    let after_handshake = |method: &str, params: Value| {
        let mut requests = handshake();
        requests.push(json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params }));
        requests
    };
    // A call the app refuses, to compare the shape of a failed call.
    let refused = json!({ "name": "query", "arguments": { "connection": "nowhere", "sql": "SELECT 1" } });
    let asked = [
        vec![initialize("2025-06-18")],
        vec![initialize("2024-11-05")],
        vec![initialize("2026-07-28")],
        vec![initialize("1999-01-01")],
        after_handshake("tools/list", json!({})),
        after_handshake("tools/call", refused.clone()),
        after_handshake("ping", json!({})),
        after_handshake("resources/list", json!({})),
        vec![inline("server/discover", json!({}))],
        vec![inline("tools/list", json!({}))],
        vec![inline("tools/call", refused)],
        vec![inline("ping", json!({}))],
        vec![inline("resources/list", json!({}))],
    ];
    let expected: Vec<Value> = asked.iter().map(|requests| app_answer(&socket, requests)).collect();
    quit_app(app);
    for (requests, mut expected) in asked.into_iter().zip(expected) {
        let request = requests.last().unwrap();
        if request["method"] == "tools/call" {
            assert_eq!(expected["result"]["isError"], true, "{expected}");
            expected["result"]["content"][0]["text"] = json!(strata_mcp::APP_NOT_RUNNING);
        }
        assert_eq!(strata_mcp::offline(request).as_ref(), Some(&expected), "{request}");
    }
    let known: Vec<&str> = rmcp::model::ProtocolVersion::KNOWN_VERSIONS.iter().map(|v| v.as_str()).collect();
    assert_eq!(known, strata_mcp::PROTOCOL_VERSIONS);
}

#[test]
fn an_agent_started_before_strata_works_once_it_opens_and_hears_when_it_quits() {
    let dir = Dir::new("relay-cycle");
    let mut agent = Agent::launch(&dir.socket());

    // Strata isn't open: the handshake and the tool list still work.
    let init = agent.request("initialize", initialize("2025-06-18")["params"].clone());
    assert_eq!(init["result"]["serverInfo"]["name"], "strata");
    agent.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let tools = agent.request("tools/list", json!({}));
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), strata_mcp::tools().len());
    assert_eq!(agent.call("list_connections", json!({})), (strata_mcp::APP_NOT_RUNNING.into(), true));

    // Strata opens: the next call reaches it, as Codex (its session is visible).
    let app = open_app(&dir.0);
    let (text, error) = agent.call("get_session", json!({ "session_id": "cx" }));
    assert!(!error, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["status"], "pending");

    // Strata quits while the agent waits for the user: it hears so at once.
    let waiting = agent.ask("tools/call", json!({ "name": "get_session", "arguments": { "session_id": "cx", "wait_seconds": 30 } }));
    std::thread::sleep(Duration::from_millis(300));
    quit_app(app);
    let answer = agent.answer(waiting);
    assert_eq!(answer["result"]["content"][0]["text"], strata_mcp::APP_NOT_RUNNING);
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(agent.call("list_connections", json!({})), (strata_mcp::APP_NOT_RUNNING.into(), true));

    // And it opens again.
    let _app = open_app(&dir.0);
    let (text, error) = agent.call("get_session", json!({ "session_id": "cx" }));
    assert!(!error, "{text}");
}

#[test]
fn an_agent_without_a_handshake_is_known_by_each_request() {
    let dir = Dir::new("relay-inline");
    let _app = open_app(&dir.0);
    let mut agent = Agent::launch(&dir.socket());
    let mut request = inline("tools/call", json!({ "name": "get_session", "arguments": { "session_id": "cx" } }));
    request["id"] = json!(7);
    agent.send(&request);
    let answer = agent.answer(7);
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert_ne!(answer["result"]["isError"], true, "{text}");
    assert_eq!(serde_json::from_str::<Value>(text).unwrap()["status"], "pending", "{text}");
}
