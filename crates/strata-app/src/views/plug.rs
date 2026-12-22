//! What the welcome screen and the connection screen share: the servers
//! found on this machine, what a typed URL says, and the pieces that show it.

use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::*;
use strata_core::connection::{self, Environment, LocalServer};

/// Placeholder and example of the URL fields.
pub const URL_EXAMPLE: &str = "postgres://user:password@host:5432/database";

/// Why `url` can never work, however it ends: shown while typing.
pub fn wrong_scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.trim().split_once("://")?;
    (!matches!(scheme, "postgres" | "postgresql"))
        .then(|| format!("Strata only speaks PostgreSQL for now, not “{scheme}://”. Try {URL_EXAMPLE}."))
}

/// Why `url` can't be used as it is, once Enter is pressed. `None` when it
/// can.
pub fn url_problem(url: &str) -> Option<String> {
    if connection::parse_url(url).is_some() {
        return None;
    }
    Some(wrong_scheme(url).unwrap_or_else(|| {
        format!("This URL is incomplete: it needs at least a user, a host and a database. It should look like {URL_EXAMPLE}.")
    }))
}

/// How a server found here is called: its container, else its port.
pub fn server_name(server: &LocalServer) -> String {
    if server.from_docker { server.label.clone() } else { format!("port {}", server.port) }
}

/// Where it was found.
pub fn server_kind(server: &LocalServer) -> &'static str {
    if server.from_docker { "Docker" } else { "Open port" }
}

/// The black URL field.
pub fn url_field(input: &Entity<InputState>, id: &'static str, height: f32, wrong: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .h(px(height))
        .px(px(8.))
        .rounded(px(14.))
        .border_2()
        .border_color(c(if wrong { RED } else { INK }))
        .bg(c(INK))
        .child(Input::new(input).id(id).appearance(false).font_family(mono()).text_size(px(14.5)).text_color(c(0xF2F2EE)))
}

/// One part of a URL: `HOST db.acme.io`.
pub fn fact(key: &'static str, value: impl Into<SharedString>) -> Div {
    pill()
        .bg(c(WELL))
        .font_family(mono())
        .text_size(px(12.))
        .text_color(c(STRONG))
        .child(lab(key))
        .child(div().min_w_0().truncate().child(value.into()))
}

/// The guessed environment; `UNKNOWN: TREATED AS PROD` when nothing in the
/// names gave it away.
pub fn env_pill(guess: Option<Environment>) -> Div {
    let label = guess.map_or("unknown: treated as prod", Environment::tag);
    pill()
        .border_1()
        .border_color(c(CONTROL))
        .font_family(mono())
        .text_size(px(11.))
        .text_color(c(STRONG))
        .child(led(env_color(guess.unwrap_or(Environment::Prod)), 7.))
        .child(label.to_uppercase())
}

pub fn read_only_pill() -> Div {
    pill()
        .bg(c(0xFDECEA))
        .font_family(mono())
        .text_size(px(11.))
        .text_color(c(DIFF_OLD))
        .child(icon(IconName::Lock, 11., DIFF_OLD))
        .child("OPENS READ-ONLY")
}

pub fn pill() -> Div {
    div().flex().flex_none().max_w_full().items_center().gap(px(6.)).h(px(30.)).px(px(12.)).rounded(px(15.))
}

/// PostgreSQL servers on this machine: Docker containers first, then
/// common ports nothing else claimed. Blocking: run it off the UI thread.
pub fn discover_local() -> Vec<LocalServer> {
    let mut found = docker_ps().map(|out| connection::postgres_containers(&out)).unwrap_or_default();
    for port in [5432, 5433] {
        if found.iter().any(|f| f.port == port) {
            continue;
        }
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            found.push(LocalServer {
                label: "localhost".into(),
                port,
                from_docker: false,
            });
        }
    }
    found
}

/// `docker ps` output, if Docker is installed and running. Gives up after
/// two seconds (a stopped daemon can hang the CLI).
fn docker_ps() -> Option<String> {
    // Apps opened from the Finder don't get the shell's PATH.
    const BINARIES: [&str; 4] = [
        "docker",
        "/usr/local/bin/docker",
        "/opt/homebrew/bin/docker",
        "/Applications/Docker.app/Contents/Resources/bin/docker",
    ];
    for bin in BINARIES {
        let Ok(mut child) = Command::new(bin)
            .args(["ps", "--format", "{{.Names}}\t{{.Image}}\t{{.Ports}}"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    let mut out = String::new();
                    child.stdout.take()?.read_to_string(&mut out).ok()?;
                    return Some(out);
                }
                Ok(None) if started.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(25)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                _ => return None,
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{url_problem, wrong_scheme};

    #[test]
    fn a_url_is_explained_only_when_it_is_wrong() {
        assert_eq!(url_problem("postgres://bob@localhost/app"), None);
        assert_eq!(wrong_scheme("postgres://bob"), None, "still being typed");
        assert!(url_problem("postgres://bob").unwrap().contains("incomplete"));
        assert!(url_problem("localhost").unwrap().contains("incomplete"));
        assert!(wrong_scheme("mysql://root@localhost/shop").unwrap().contains("mysql://"));
    }
}
