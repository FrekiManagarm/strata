//! The relay itself: MCP from the agent on stdin and stdout, forwarded line
//! by line to the app's socket.
//!
//! The app answers everything while it runs. When it doesn't, the relay
//! answers in its place ([`offline`]): the handshake and the tool list as the
//! app would, and every tool call with [`APP_NOT_RUNNING`]. It tries the
//! socket again on each message, so an agent started before Strata works as
//! soon as Strata opens. A new connection first replays the agent's
//! `initialize`, so the app knows which agent it talks to; the app's answer
//! to that replay stays with the relay.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::{APP_NOT_RUNNING, INSTRUCTIONS, tools};

/// MCP versions the app speaks, oldest first (rmcp's known versions).
pub const PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"];

/// The first version without an `initialize` handshake: from it on, each
/// request carries the agent's identity in its `_meta`.
const NO_INITIALIZE: &str = "2026-07-28";

/// Id of the `initialize` the relay replays to the app. Its answer isn't the
/// agent's, so it isn't passed on.
const REPLAY_ID: &str = "strata-relay-initialize";

/// Where messages to the agent go, from the relay and from the app.
type Out = Arc<Mutex<Box<dyn Write + Send>>>;

/// Relay `input` (the agent's messages, one per line) to the app's socket at
/// `socket`, and the app's answers to `output`, until `input` ends.
/// Without a socket path, the relay answers alone.
pub fn relay(input: impl BufRead, output: impl Write + Send + 'static, socket: Option<PathBuf>) -> io::Result<()> {
    let mut relay = Relay { socket, out: Arc::new(Mutex::new(Box::new(output))), app: None, initialize: None, initialized: false };
    for line in input.lines() {
        let line = line?;
        let line = line.trim();
        if !line.is_empty() {
            relay.handle(line)?;
        }
    }
    Ok(())
}

/// The answer the app would give to `request` if it ran: `None` for
/// notifications and responses, which need no answer.
pub fn offline(request: &Value) -> Option<Value> {
    let id = request.get("id")?.clone();
    let method = request.get("method")?.as_str()?;
    let result = match method {
        "initialize" => json!({
            "protocolVersion": negotiate(request["params"]["protocolVersion"].as_str().unwrap_or_default()),
            "capabilities": capabilities(),
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        }),
        "server/discover" => json!({
            "resultType": "complete",
            "supportedVersions": PROTOCOL_VERSIONS,
            "capabilities": capabilities(),
            "instructions": INSTRUCTIONS,
            "ttlMs": 0,
            "cacheScope": "private",
            "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        }),
        "ping" => json!({}),
        // Results on the protocol without a handshake say they are complete,
        // and lists how long they may be cached.
        "tools/list" if inline(request) => {
            json!({ "resultType": "complete", "ttlMs": 0, "cacheScope": "private", "tools": tools() })
        }
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" if inline(request) => {
            json!({ "resultType": "complete", "content": [{ "type": "text", "text": APP_NOT_RUNNING }], "isError": true })
        }
        "tools/call" => json!({ "content": [{ "type": "text", "text": APP_NOT_RUNNING }], "isError": true }),
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": method },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Whether `request` is on the protocol without a handshake: it names its
/// version in its `_meta`.
fn inline(request: &Value) -> bool {
    request["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str().is_some_and(|v| v >= NO_INITIALIZE)
}

/// The version to answer `initialize` with: the agent's when the app speaks
/// it over a handshake, else the newest one that has a handshake.
fn negotiate(asked: &str) -> &'static str {
    let mut handshake = PROTOCOL_VERSIONS.iter().copied().filter(|v| *v < NO_INITIALIZE);
    let newest = handshake.clone().next_back().expect("a version with a handshake");
    handshake.find(|v| *v == asked).unwrap_or(newest)
}

fn capabilities() -> Value {
    json!({ "tools": {} })
}

fn server_info() -> Value {
    json!({ "name": "strata", "title": "Strata", "version": env!("CARGO_PKG_VERSION") })
}

struct Relay {
    socket: Option<PathBuf>,
    out: Out,
    /// The connection to the app, while it lasts.
    app: Option<App>,
    /// The agent's `initialize`, replayed on each new connection.
    initialize: Option<Value>,
    /// Whether the agent said it finished the handshake.
    initialized: bool,
}

/// One connection to the app.
struct App {
    write: Box<dyn Write + Send>,
    link: Arc<Mutex<Link>>,
}

/// What the relay and the thread reading the app's answers share.
struct Link {
    /// False once the app closed the connection.
    open: bool,
    /// The agent's requests the app hasn't answered yet, by id.
    waiting: HashMap<String, Value>,
}

impl Relay {
    fn handle(&mut self, line: &str) -> io::Result<()> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            if self.forward(line, None, true) {
                return Ok(());
            }
            return send(&self.out, &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
        };
        let method = message.get("method").and_then(Value::as_str);
        let request = (method.is_some() && message.get("id").is_some()).then_some(&message);
        // A new `initialize` replaces the one to replay.
        let forwarded = self.forward(line, request, method != Some("initialize"));
        match method {
            Some("initialize") => (self.initialize, self.initialized) = (Some(message.clone()), false),
            Some("notifications/initialized") => self.initialized = true,
            _ => {}
        }
        match request.filter(|_| !forwarded).and_then(offline) {
            Some(answer) => send(&self.out, &answer),
            None => Ok(()),
        }
    }

    /// Send `line` to the app, connecting first if needed. False when the
    /// app can't take it, and nobody answers `request` yet.
    fn forward(&mut self, line: &str, request: Option<&Value>, replay: bool) -> bool {
        if self.app.as_ref().is_some_and(|app| !lock(&app.link).open) {
            self.app = None;
        }
        if self.app.is_none() {
            self.app = self.connect(replay);
        }
        let Some(app) = &mut self.app else { return false };
        let key = request.map(|r| r["id"].to_string());
        {
            let mut link = lock(&app.link);
            if !link.open {
                drop(link);
                self.app = None;
                return false;
            }
            if let (Some(key), Some(request)) = (&key, request) {
                link.waiting.insert(key.clone(), request.clone());
            }
        }
        if write_line(&mut app.write, line).is_ok() {
            return true;
        }
        // The app went away. If the reading thread already answered the
        // request, it is answered.
        let mut link = lock(&app.link);
        link.open = false;
        let ours = key.is_some_and(|key| link.waiting.remove(&key).is_some());
        drop(link);
        self.app = None;
        !ours
    }

    /// Connect to the app and replay the agent's handshake (unless
    /// `replay` is false). `None` when the app isn't there.
    fn connect(&self, replay: bool) -> Option<App> {
        let (read, mut write) = open(self.socket.as_deref()?)?;
        if let Some(initialize) = self.initialize.as_ref().filter(|_| replay) {
            let mut initialize = initialize.clone();
            initialize["id"] = json!(REPLAY_ID);
            write_line(&mut write, &initialize.to_string()).ok()?;
            if self.initialized {
                write_line(&mut write, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string()).ok()?;
            }
        }
        let link = Arc::new(Mutex::new(Link { open: true, waiting: HashMap::new() }));
        let (shared, out) = (link.clone(), self.out.clone());
        std::thread::Builder::new().name("strata-mcp-app".into()).spawn(move || pass_on(read, &shared, &out)).ok()?;
        Some(App { write, link })
    }
}

/// Pass the app's messages on to the agent until the app closes the
/// connection, then answer what it left unanswered as [`offline`] would.
fn pass_on(read: Box<dyn Read + Send>, link: &Mutex<Link>, out: &Out) {
    for line in BufReader::new(read).lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message = serde_json::from_str::<Value>(line).unwrap_or_default();
        if let Some(id) = message.get("id").filter(|_| message.get("method").is_none()) {
            if id == REPLAY_ID {
                if let Some(error) = message.get("error") {
                    eprintln!("strata mcp: Strata refused the agent's handshake: {error}");
                }
                continue;
            }
            lock(link).waiting.remove(&id.to_string());
        }
        if send_line(out, line).is_err() {
            break;
        }
    }
    let waiting = {
        let mut link = lock(link);
        link.open = false;
        std::mem::take(&mut link.waiting)
    };
    for answer in waiting.values().filter_map(offline) {
        let _ = send(out, &answer);
    }
}

#[cfg(unix)]
fn open(socket: &Path) -> Option<(Box<dyn Read + Send>, Box<dyn Write + Send>)> {
    let stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    Some((Box::new(stream.try_clone().ok()?), Box::new(stream)))
}

/// Named pipes come later: on this platform the relay always answers alone.
#[cfg(not(unix))]
fn open(_: &Path) -> Option<(Box<dyn Read + Send>, Box<dyn Write + Send>)> {
    None
}

fn write_line(write: &mut dyn Write, line: &str) -> io::Result<()> {
    write.write_all(line.as_bytes())?;
    write.write_all(b"\n")?;
    write.flush()
}

fn send_line(out: &Out, line: &str) -> io::Result<()> {
    write_line(&mut **out.lock().unwrap_or_else(|e| e.into_inner()), line)
}

fn send(out: &Out, message: &Value) -> io::Result<()> {
    send_line(out, &message.to_string())
}

fn lock(link: &Mutex<Link>) -> MutexGuard<'_, Link> {
    link.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::PipeWriter;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    use super::*;

    /// An agent's end of a relay: what it writes, and the lines it reads.
    fn launch(socket: Option<PathBuf>) -> (PipeWriter, Receiver<Value>) {
        let (relay_in, agent_out) = std::io::pipe().unwrap();
        let (agent_in, relay_out) = std::io::pipe().unwrap();
        std::thread::spawn(move || relay(BufReader::new(relay_in), relay_out, socket).unwrap());
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(agent_in).lines().map_while(Result::ok) {
                let _ = send.send(serde_json::from_str(&line).unwrap());
            }
        });
        (agent_out, lines)
    }

    fn next(lines: &Receiver<Value>) -> Value {
        lines.recv_timeout(Duration::from_secs(5)).expect("an answer")
    }

    fn nothing_more(lines: &Receiver<Value>) {
        if let Ok(line) = lines.recv_timeout(Duration::from_millis(200)) {
            panic!("unexpected message to the agent: {line}");
        }
    }

    #[test]
    fn alone_it_answers_requests_and_ignores_the_rest() {
        let (mut agent, lines) = launch(None);
        writeln!(agent, r#"{{"jsonrpc":"2.0","id":"a","method":"initialize","params":{{"protocolVersion":"2025-03-26"}}}}"#).unwrap();
        let init = next(&lines);
        assert_eq!((init["id"].as_str(), init["result"]["protocolVersion"].as_str()), (Some("a"), Some("2025-03-26")));
        assert_eq!(init["result"]["instructions"], INSTRUCTIONS);
        // Notifications and the agent's own answers need no reply.
        writeln!(agent, r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();
        writeln!(agent, r#"{{"jsonrpc":"2.0","id":9,"result":{{}}}}"#).unwrap();
        writeln!(agent).unwrap();
        nothing_more(&lines);
        writeln!(agent, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"query"}}}}"#).unwrap();
        let call = next(&lines);
        assert_eq!((call["id"].as_u64(), call["result"]["isError"].as_bool()), (Some(2), Some(true)));
        assert_eq!(call["result"]["content"][0]["text"], APP_NOT_RUNNING);
        writeln!(agent, "not json").unwrap();
        assert_eq!(next(&lines)["error"]["code"], -32700);
    }

    #[test]
    fn versions_without_a_handshake_get_the_newest_one_that_has_it() {
        assert_eq!(negotiate("2025-06-18"), "2025-06-18");
        assert_eq!(negotiate("2026-07-28"), "2025-11-25");
        assert_eq!(negotiate(""), "2025-11-25");
    }

    #[cfg(unix)]
    #[test]
    fn a_new_connection_replays_the_handshake_and_keeps_its_answer() {
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!("strata-relay-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("strata.sock");
        let (mut agent, lines) = launch(Some(socket.clone()));

        // Strata isn't open yet: the relay answers the handshake.
        writeln!(agent, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18","clientInfo":{{"name":"codex"}}}}}}"#).unwrap();
        assert_eq!(next(&lines)["id"], 1);
        writeln!(agent, r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();

        // Strata opens: an app that answers every request with its id.
        let listener = UnixListener::bind(&socket).unwrap();
        let (got, received) = mpsc::channel();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut write = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let message: Value = serde_json::from_str(&line).unwrap();
                if let Some(id) = message.get("id") {
                    writeln!(write, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": { "from": "app" } })).unwrap();
                }
                got.send(message).unwrap();
            }
        });
        writeln!(agent, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"list_connections"}}}}"#).unwrap();
        let replayed = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((replayed["method"].as_str(), &replayed["id"]), (Some("initialize"), &json!(REPLAY_ID)));
        assert_eq!(replayed["params"]["clientInfo"]["name"], "codex");
        assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap()["method"], "notifications/initialized");
        assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap()["id"], 2);
        let answer = next(&lines);
        assert_eq!((&answer["id"], &answer["result"]["from"]), (&json!(2), &json!("app")));
        nothing_more(&lines);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
