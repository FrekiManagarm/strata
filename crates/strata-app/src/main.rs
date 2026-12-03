//! Strata: a native Postgres client where agents propose and you approve.
//!
//! Layers, from the inside out (see `ARCHITECTURE.md`):
//!
//! - [`strata_core`] (crate): plain Rust model and rules (tables, drafts, SQL, agents…)
//! - [`backend`]: the `Backend` trait the UI calls, and its mock implementation
//! - [`ui`]: design tokens and shared components
//! - [`views`]: one GPUI entity per screen
//! - [`app`]: the window (routing, overlays, shortcuts, sidebar)

mod app;
mod backend;
mod ui;
mod views;

use gpui_kit::*;

use crate::app::Workspace;
use crate::backend::MockBackend;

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

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            ui::theme::install(cx);
            // Swap for a real implementation once the Postgres driver lands.
            backend::install(MockBackend::new(), cx);

            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Strata".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(14.))),
                }),
                window_min_size: Some(size(px(1100.), px(640.))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
                .expect("failed to open the Strata window");
            cx.activate(true);
        });
}
