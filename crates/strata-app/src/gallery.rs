//! Screenshots of every screen, drawn offscreen with the mock backend: no
//! window opens and nothing takes the focus.
//!
//! ```text
//! cargo run --features gallery -- gallery scenes.txt
//! ```
//!
//! Each line of the file is one picture: `<png path> | <WxH> | <STRATA_DEV_OPEN>`,
//! then any number of `| <driver command>` (see `gpui_kit::driver`), like
//! `click id:apply` or `type hello`.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::driver::Session;
use gpui_kit::{AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions, px, size};

use crate::app::Workspace;
use crate::backend::{self, MockBackend};
use crate::ui;

/// Draw every scene of the file at `path`.
pub fn run(path: &str) {
    let scenes = std::fs::read_to_string(path).unwrap();
    for line in scenes.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut parts = line.split('|').map(str::trim);
        let (png, dimensions, open) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let (w, h) = dimensions.split_once('x').expect("WxH");
        shoot(png, w.parse().unwrap(), h.parse().unwrap(), open, parts.collect());
    }
}

fn shoot(png: &str, w: f32, h: f32, open: &str, commands: Vec<&str>) {
    // SAFETY: no other thread is running yet that reads the environment.
    unsafe { std::env::set_var("STRATA_DEV_OPEN", open) };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(ui::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        ui::theme::install(cx);
        backend::install(MockBackend::new(), cx);
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: Default::default(),
            size: size(px(w), px(h)),
        })),
        ..Default::default()
    };
    let opening = cx.update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx))));
    let settle = |cx: &mut HeadlessAppContext| {
        for _ in 0..12 {
            cx.run_until_parked();
            // The mock's slow calls sleep on their own threads.
            std::thread::sleep(Duration::from_millis(75));
            cx.advance_clock(Duration::from_millis(150));
        }
        cx.run_until_parked();
    };
    settle(&mut cx);
    let handle = cx.update(|cx| cx.windows().last().copied()).expect("the window is open");
    drop(opening);
    let mut session = Session::new();
    session.add_window(handle);
    let run = |session: &mut Session, cx: &mut HeadlessAppContext, command: &str| {
        let reply = cx.update(|cx| session.execute(command, cx)).unwrap_or_default();
        if !reply.contains("\"ok\":true") {
            println!("{png}: {command}: {reply}");
        }
    };
    for command in commands {
        run(&mut session, &mut cx, command);
        settle(&mut cx);
    }
    run(&mut session, &mut cx, "frame");
    run(&mut session, &mut cx, &format!("screenshot '{png}'"));
}
