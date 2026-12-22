//! UI tests for the welcome screen, in a headless window, over the mock
//! backend.

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, WindowBounds, WindowOptions, px, size};

use super::WelcomeView;
use crate::backend::{self, MockBackend};
use strata_core::connection::Environment;

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<WelcomeView>) {
    let opened = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        backend::install(MockBackend::new(), cx);
        let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1440.), px(900.)) };
        gpui_kit::open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            cx,
            |window, cx| cx.new(|cx| WelcomeView::new(window, cx)),
        )
    });
    let (window, view) = cx.foreground_executor().block_test(opened).expect("open test window");
    cx.run_until_parked();
    (window, view)
}

/// Type `url` and press Enter.
fn plug(handle: AnyWindowHandle, view: &Entity<WelcomeView>, url: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.url.update(cx, |s, cx| s.set_value(url, window, cx));
            v.enter(window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn shown(handle: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> bool {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

#[gpui_kit::test]
fn plugging_in_saves_and_waits_for_another(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    assert!(!shown(handle, "welcome-plugged", cx));
    plug(handle, &view, "postgres://bob:pw@localhost:5439/shop?sslmode=disable", cx);
    plug(handle, &view, "postgres://bob:pw@db.acme.io/billing", cx);
    view.read_with(cx, |v, cx| {
        assert_eq!(v.error, None);
        assert!(v.typed(cx).is_empty(), "ready for another");
        assert_eq!(v.plugged.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["shop", "billing"]);
        assert_eq!(v.taken(), 2);
    });
    assert!(shown(handle, "welcome-plugged", cx));
    let b = cx.update(|cx| backend::get(cx));
    let shop = b.connection_config("shop").unwrap();
    assert_eq!((shop.environment, shop.read_only, shop.ssl_mode.map(|m| m.tag())), (Environment::Local, false, Some("disable")));
    let billing = b.connection_config("billing").unwrap();
    assert_eq!((billing.environment, billing.read_only), (Environment::Prod, true), "an unplaced host is treated as prod");
}

#[gpui_kit::test]
fn a_bad_url_stays_in_the_field_with_the_reason(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    plug(handle, &view, "postgres://bob@localhost", cx);
    view.read_with(cx, |v, cx| {
        assert!(v.error.as_deref().unwrap_or_default().contains("incomplete"));
        assert_eq!(v.typed(cx), "postgres://bob@localhost");
        assert!(!v.is_done());
    });
    assert!(shown(handle, "welcome-error", cx));
}

#[gpui_kit::test]
fn deleting_every_connection_starts_over(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    plug(handle, &view, "postgres://bob:pw@localhost/shop", cx);
    view.update(cx, |v, cx| v.set_channels(vec!["shop".into()], cx));
    assert_eq!(view.read_with(cx, |v, _| v.taken()), 1, "counted once");
    view.update(cx, |v, cx| v.set_channels(vec![], cx));
    assert!(!view.read_with(cx, |v, _| v.is_done()));
}
