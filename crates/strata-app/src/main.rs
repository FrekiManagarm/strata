//! Strata: a native Postgres client where agents propose and you approve.
//!
//! Layers, from the inside out (see `ARCHITECTURE.md`):
//!
//! - [`strata_core`] (crate): plain Rust model and rules (tables, drafts, SQL, agents…)
//! - [`backend`]: the `Backend` trait the UI calls: Postgres, or the mock
//!   with `STRATA_BACKEND=mock`
//! - [`ui`]: design tokens and shared components
//! - [`views`]: one GPUI entity per screen
//! - [`app`]: the window (routing, overlays, shortcuts, sidebar, toolbar)
//! - [`mcp`]: the MCP server agents reach through `strata mcp`

mod app;
mod backend;
#[cfg(all(feature = "gallery", target_os = "macos"))]
mod gallery;
mod mcp;
mod ui;
mod views;

use gpui_kit::*;

use crate::app::Workspace;
use crate::backend::{MockBackend, PgBackend};

gpui_kit::actions!(strata, [Quit]);

fn main() {
    // `strata mcp` is the relay agents launch: no window, no GPUI.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        if let Err(e) = strata_mcp::run() {
            eprintln!("strata mcp: {e}");
            std::process::exit(1);
        }
        return;
    }

    #[cfg(all(feature = "gallery", target_os = "macos"))]
    if std::env::args().nth(1).as_deref() == Some("gallery") {
        return gallery::run(&std::env::args().nth(2).expect("the scenes file"));
    }

    // Build the backend before the window: if it can't start, say why
    // instead of showing an app with nothing behind it.
    let use_mock = std::env::var("STRATA_BACKEND").is_ok_and(|v| v == "mock");
    let pg = if use_mock {
        None
    } else {
        match PgBackend::new() {
            Ok(pg) => Some(pg),
            Err(e) => {
                eprintln!("strata: can't start the Postgres backend: {e:#}");
                std::process::exit(1);
            }
        }
    };

    gpui_kit::application()
        .with_assets(ui::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            ui::theme::install(cx);
            match pg {
                Some(pg) => {
                    backend::install(pg, cx);
                    // Agents only ever reach real connections, never the mock's.
                    mcp::start(backend::get(cx), cx);
                }
                None => backend::install(MockBackend::new(), cx),
            }

            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Strata".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.), px(15.))),
                }),
                window_min_size: Some(size(px(1100.), px(640.))),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Workspace::new(window, cx))
            });
            cx.spawn(async move |_| {
                opened.await.expect("failed to open the Strata window");
            })
            .detach();
            cx.activate(true);
        });
}
