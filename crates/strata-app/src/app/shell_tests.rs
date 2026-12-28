//! UI tests for the shell, in a headless window, over the mock backend.

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, TestAppContext, WindowBounds, WindowOptions, px, size};

use super::{FULLSCREEN_INSET, TRAFFIC_LIGHTS, Workspace};
use crate::backend::{self, MockBackend};

#[gpui_kit::test]
fn the_top_bar_takes_the_traffic_lights_room_in_full_screen(cx: &mut TestAppContext) {
    let opened = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        backend::install(MockBackend::new(), cx);
        let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1440.), px(900.)) };
        gpui_kit::open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            cx,
            |window, cx| cx.new(|cx| Workspace::new(window, cx)),
        )
    });
    let (handle, view) = cx.foreground_executor().block_test(opened).expect("open test window");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        // Without the sidebar, its toggle follows the logo: it moves with it.
        view.update(cx, |w, cx| w.toggle_navigator(cx));
        window.render_frame(cx);
        let windowed = window.find("toggle-navigator").bounds().origin.x;
        assert!(windowed > px(TRAFFIC_LIGHTS));

        window.toggle_fullscreen();
        window.render_frame(cx);
        let full = window.find("toggle-navigator").bounds().origin.x;
        assert_eq!(windowed - full, px(TRAFFIC_LIGHTS - FULLSCREEN_INSET));

        window.toggle_fullscreen();
        window.render_frame(cx);
        assert_eq!(window.find("toggle-navigator").bounds().origin.x, windowed);
    })
    .unwrap();
}
