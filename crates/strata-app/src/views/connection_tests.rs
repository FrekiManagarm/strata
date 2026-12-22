//! UI tests for the connection screen, in a headless window, over the mock
//! backend (which keeps what the form saves).

use gpui_kit::test::TestWindowExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, Window, WindowBounds, WindowOptions, px, size};

use std::cell::RefCell;
use std::rc::Rc;

use super::{ConnectionView, ConnectionEvent, Fields};
use crate::backend::{self, MockBackend};
use strata_core::agent::Access;
use strata_core::connection::{ConnectionColor, Environment};

fn open(
    cx: &mut TestAppContext,
    make: impl FnOnce(&mut Window, &mut gpui_kit::Context<ConnectionView>) -> ConnectionView + 'static,
) -> (AnyWindowHandle, Entity<ConnectionView>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        backend::install(MockBackend::new(), cx);
    });
    another(cx, make)
}

/// Another screen over the same backend.
fn another(
    cx: &mut TestAppContext,
    make: impl FnOnce(&mut Window, &mut gpui_kit::Context<ConnectionView>) -> ConnectionView + 'static,
) -> (AnyWindowHandle, Entity<ConnectionView>) {
    let opened = cx.update(|cx| {
        let bounds = gpui_kit::Bounds { origin: Default::default(), size: size(px(1440.), px(900.)) };
        gpui_kit::open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            cx,
            |window, cx| cx.new(|cx| make(window, cx)),
        )
    });
    let (window, view) = cx.foreground_executor().block_test(opened).expect("open test window");
    cx.run_until_parked();
    (window, view)
}

/// Type `value` into the field `pick` selects.
fn set(
    handle: AnyWindowHandle,
    view: &Entity<ConnectionView>,
    pick: fn(&Fields) -> &Entity<InputState>,
    value: &str,
    cx: &mut TestAppContext,
) {
    let value = value.to_string();
    cx.update_window(handle, |_, window, cx| {
        let input = view.read(cx).fields.clone_field(pick);
        input.update(cx, |s, cx| s.set_value(value, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn click(handle: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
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

/// What the screen emits, as text.
fn events(view: &Entity<ConnectionView>, cx: &mut TestAppContext) -> Rc<RefCell<Vec<String>>> {
    let seen = Rc::new(RefCell::new(vec![]));
    let log = seen.clone();
    cx.update(|cx| {
        cx.subscribe(view, move |_, event: &ConnectionEvent, _| {
            log.borrow_mut().push(match event {
                ConnectionEvent::Saved { name, renamed_from } => format!("saved {name} from {renamed_from:?}"),
                ConnectionEvent::Deleted(name) => format!("deleted {name}"),
                ConnectionEvent::Open(name) => format!("open {name}"),
                ConnectionEvent::Dismiss => "dismiss".into(),
            })
        })
        .detach()
    });
    seen
}

impl Fields {
    fn clone_field(&self, pick: fn(&Fields) -> &Entity<InputState>) -> Entity<InputState> {
        pick(self).clone()
    }
}

#[gpui_kit::test]
fn a_new_connection_saves_every_setting(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    click(handle, "advanced", cx);
    assert!(!shown(handle, "conn-ssh-host", cx), "no tunnel unless asked for");

    set(handle, &view, |f| &f.host, "db.acme.io", cx);
    set(handle, &view, |f| &f.port, "6543", cx);
    set(handle, &view, |f| &f.database, "billing", cx);
    set(handle, &view, |f| &f.user, "me", cx);

    // The expiry only makes sense for a command's password.
    assert!(!shown(handle, "conn-expiry", cx));
    set(handle, &view, |f| &f.password_command, "op read op://db/%HOSTNAME%", cx);
    assert!(shown(handle, "conn-expiry", cx));
    set(handle, &view, |f| &f.command_expiry, "900", cx);
    set(handle, &view, |f| &f.project, "Acme", cx);
    set(handle, &view, |f| &f.timeout, "30 s", cx);
    click(handle, "env-local", cx);
    click(handle, "conn-save", cx);

    // Named after the database, every setting kept.
    assert_eq!(view.read_with(cx, |v, _| v.saved.clone()), Some("billing".into()));
    let saved = cx.update(|cx| backend::get(cx).connection_config("billing")).unwrap();
    assert_eq!((saved.host.as_str(), saved.port.as_str()), ("db.acme.io", "6543"));
    assert_eq!(saved.password_command, "op read op://db/%HOSTNAME%");
    assert_eq!(saved.password_ttl_secs, 900);
    assert_eq!(saved.project, "Acme");
    assert_eq!(saved.statement_timeout_secs, Some(30));
    assert_eq!((saved.environment, saved.read_only), (Environment::Local, false));
}

#[gpui_kit::test]
fn an_ssh_tunnel_is_saved_and_loaded_back(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    click(handle, "advanced", cx);
    set(handle, &view, |f| &f.host, "10.0.3.12", cx);
    set(handle, &view, |f| &f.database, "billing", cx);
    set(handle, &view, |f| &f.user, "me", cx);
    click(handle, "ssh", cx);
    assert!(shown(handle, "conn-ssh-host", cx));

    // A bastion without a user can't be saved.
    set(handle, &view, |f| &f.ssh_host, "bastion.acme.io", cx);
    click(handle, "conn-save", cx);
    let error = view.read_with(cx, |v, _| v.error.clone()).unwrap_or_default();
    assert!(error.contains("SSH tunnel"), "{error}");

    set(handle, &view, |f| &f.ssh_user, "ubuntu", cx);
    set(handle, &view, |f| &f.ssh_key, "~/.ssh/id_ed25519", cx);
    click(handle, "conn-save", cx);
    let saved = cx.update(|cx| backend::get(cx).connection_config("billing")).unwrap();
    let ssh = saved.ssh.expect("tunnel saved");
    assert_eq!((ssh.host.as_str(), ssh.user.as_str(), ssh.key_path.as_str()), ("bastion.acme.io", "ubuntu", "~/.ssh/id_ed25519"));

    // Editing shows it again, and turning it off removes it.
    let (handle, view) = another(cx, |w, cx| ConnectionView::edit("billing".into(), false, w, cx));
    assert!(shown(handle, "conn-ssh-host", cx), "edit opens the settings with the tunnel");
    view.read_with(cx, |v, cx| assert_eq!(v.fields.ssh_user.read(cx).value().as_ref(), "ubuntu"));
    click(handle, "ssh", cx);
    click(handle, "conn-save", cx);
    assert_eq!(cx.update(|cx| backend::get(cx).connection_config("billing")).unwrap().ssh, None);
}

#[gpui_kit::test]
fn bad_numbers_and_taken_names_are_refused(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    set(handle, &view, |f| &f.host, "localhost", cx);
    set(handle, &view, |f| &f.database, "app", cx);
    set(handle, &view, |f| &f.timeout, "soon", cx);
    click(handle, "conn-save", cx);
    let error = view.read_with(cx, |v, _| v.error.clone()).unwrap_or_default();
    assert!(error.contains("Statement timeout"), "{error}");
    assert!(view.read_with(cx, |v, _| v.saved.is_none()));

    // A fixture connection already has this name.
    set(handle, &view, |f| &f.timeout, "", cx);
    set(handle, &view, |f| &f.name, "staging", cx);
    click(handle, "conn-save", cx);
    let error = view.read_with(cx, |v, _| v.error.clone()).unwrap_or_default();
    assert!(error.contains("already exists"), "{error}");
    assert!(shown(handle, "conn-error", cx));
}

#[gpui_kit::test]
fn editing_loads_the_saved_settings_and_replaces_them(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    view.read_with(cx, |v, cx| {
        assert!(!v.loading);
        assert_eq!(v.fields.host.read(cx).value().as_ref(), "staging.db.internal");
        assert_eq!(v.environment, Some(Environment::Staging));
    });
    assert!(shown(handle, "conn-name", cx), "the name can be edited");

    set(handle, &view, |f| &f.project, "Platform", cx);
    set(handle, &view, |f| &f.timeout, "", cx);
    click(handle, "conn-save", cx);
    assert_eq!(view.read_with(cx, |v, _| v.saved.clone()), Some("staging".into()));
    let saved = cx.update(|cx| backend::get(cx).connection_config("staging")).unwrap();
    assert_eq!((saved.project.as_str(), saved.statement_timeout_secs), ("Platform", None));
    assert!(saved.password.is_empty(), "an empty field keeps the stored password");
}

#[gpui_kit::test]
fn the_color_is_picked_saved_and_cleared(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    assert_eq!(view.read_with(cx, |v, _| v.color), None, "no color until one is picked");
    click(handle, "color-purple", cx);
    click(handle, "conn-save", cx);
    let saved = cx.update(|cx| backend::get(cx).connection_config("staging")).unwrap();
    assert_eq!(saved.color, Some(ConnectionColor::Purple));

    // It shows in the explorer tree, and editing loads it back.
    let catalog = cx.update(|cx| backend::get(cx).catalog()).unwrap();
    let entry = strata_core::catalog::connections(&catalog).into_iter().find(|c| c.name() == "staging").unwrap();
    assert_eq!((entry.color, entry.environment), (Some(ConnectionColor::Purple), Environment::Staging));
    let (handle, view) = another(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    assert_eq!(view.read_with(cx, |v, _| v.color), Some(ConnectionColor::Purple));

    click(handle, "color-none", cx);
    click(handle, "conn-save", cx);
    assert_eq!(cx.update(|cx| backend::get(cx).connection_config("staging")).unwrap().color, None);
}

#[gpui_kit::test]
fn prod_stays_read_only(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("prod-eu".into(), false, w, cx));
    click(handle, "read-only", cx);
    click(handle, "conn-save", cx);
    let saved = cx.update(|cx| backend::get(cx).connection_config("prod-eu")).unwrap();
    assert!(saved.read_only);
    assert_eq!(view.read_with(cx, |v, _| v.saved.clone()), Some("prod-eu".into()));
}

#[gpui_kit::test]
fn a_pasted_url_fills_the_fields_and_guesses_the_environment(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    // What pasting into any part of the address does.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| v.split_url("postgres://bob:pw@localhost:5433/shop", window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        let f = &v.fields;
        assert_eq!(f.host.read(cx).value().as_ref(), "localhost");
        assert_eq!(f.port.read(cx).value().as_ref(), "5433");
        assert_eq!(f.database.read(cx).value().as_ref(), "shop");
        assert_eq!(f.user.read(cx).value().as_ref(), "bob");
        assert_eq!(f.password.read(cx).value().as_ref(), "pw");
        assert_eq!(v.environment(cx), Environment::Local);
    });
}

#[gpui_kit::test]
fn editing_the_name_renames_the_connection(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    let seen = events(&view, cx);
    set(handle, &view, |f| &f.name, "staging-eu", cx);
    click(handle, "conn-save", cx);
    assert_eq!(*seen.borrow(), ["saved staging-eu from Some(\"staging\")"]);
    assert_eq!(view.read_with(cx, |v, _| v.renamed_from.clone()), Some("staging".into()));
    let b = cx.update(|cx| backend::get(cx));
    assert_eq!(b.connection_config("staging-eu").unwrap().host, "staging.db.internal", "settings kept");
    assert!(b.connection_config("staging").is_err(), "the old name is gone");
    assert!(b.agent_access().iter().any(|e| e.connection == "staging-eu"));
}

#[gpui_kit::test]
fn renaming_onto_a_taken_name_is_refused(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    set(handle, &view, |f| &f.name, "prod-eu", cx);
    click(handle, "conn-save", cx);
    let error = view.read_with(cx, |v, _| v.error.clone()).unwrap_or_default();
    assert!(error.contains("already exists"), "{error}");
    assert!(cx.update(|cx| backend::get(cx).connection_config("staging")).is_ok());
}

#[gpui_kit::test]
fn deleting_asks_first(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), false, w, cx));
    let seen = events(&view, cx);
    click(handle, "conn-delete", cx);
    assert!(shown(handle, "conn-delete-confirm", cx));
    click(handle, "conn-delete-cancel", cx);
    assert!(!shown(handle, "conn-delete-confirm", cx), "kept");
    assert!(cx.update(|cx| backend::get(cx).connection_config("staging")).is_ok());

    click(handle, "conn-delete", cx);
    click(handle, "conn-delete-confirm", cx);
    assert_eq!(*seen.borrow(), ["deleted staging"]);
    let b = cx.update(|cx| backend::get(cx));
    assert!(b.connection_config("staging").is_err());
    assert!(b.agent_access().iter().all(|e| e.connection != "staging"));
}

#[gpui_kit::test]
fn drafts_block_renaming_and_deleting(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, |w, cx| ConnectionView::edit("staging".into(), true, w, cx));
    assert!(!shown(handle, "conn-name", cx), "no name field while drafts are pending");
    click(handle, "conn-delete", cx);
    assert!(!shown(handle, "conn-delete-confirm", cx));
    // Other settings still save, under the same name.
    set(handle, &view, |f| &f.project, "Platform", cx);
    click(handle, "conn-save", cx);
    assert_eq!(view.read_with(cx, |v, _| v.saved.clone()), Some("staging".into()));
}

/// Type `url` in the URL field, as the keyboard would.
fn type_url(handle: AnyWindowHandle, view: &Entity<ConnectionView>, url: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.url.update(cx, |s, cx| s.set_value(url, window, cx));
            v.on_url(url, window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn password(view: &Entity<ConnectionView>, cx: &mut TestAppContext) -> String {
    view.read_with(cx, |v, cx| v.fields.password.read(cx).value().to_string())
}

#[gpui_kit::test]
fn a_typed_url_is_saved_with_its_agent_access(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    type_url(handle, &view, "postgres://bob:pw@localhost:5433/shop", cx);
    click(handle, "agents-draft", cx);
    click(handle, "conn-save", cx);
    assert_eq!(view.read_with(cx, |v, _| (v.saved.clone(), v.error.clone())), (Some("shop".into()), None));
    let b = cx.update(|cx| backend::get(cx));
    assert_eq!(b.connection_config("shop").unwrap().port, "5433");
    let access = |b: &dyn backend::Backend| b.agent_access().into_iter().find(|e| e.connection == "shop").unwrap().access;
    assert_eq!(access(&*b), Access::Draft);

    // Turning it read-only caps what agents may do.
    let (handle, view) = another(cx, |w, cx| ConnectionView::edit("shop".into(), false, w, cx));
    assert_eq!(view.read_with(cx, |v, cx| v.agents(cx)), Access::Draft);
    click(handle, "read-only", cx);
    click(handle, "conn-save", cx);
    assert_eq!(access(&*b), Access::Read);
}

#[gpui_kit::test]
fn agents_get_nothing_unless_asked_and_never_draft_on_prod(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    type_url(handle, &view, "postgres://bob@db.prod.acme.io/shop", cx);
    assert_eq!(view.read_with(cx, |v, cx| v.agents(cx)), Access::None);
    click(handle, "agents-draft", cx);
    assert_eq!(view.read_with(cx, |v, cx| v.agents(cx)), Access::None);
}

#[gpui_kit::test]
fn an_unfinished_url_is_not_saved_as_the_last_whole_one(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    type_url(handle, &view, "postgres://bob@localhost/shop", cx);
    type_url(handle, &view, "postgres://bob@localhost", cx);
    click(handle, "conn-save", cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.saved, None);
        assert!(v.error.as_deref().unwrap_or_default().contains("incomplete"));
    });
}

#[gpui_kit::test]
fn a_password_never_follows_to_another_server(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    type_url(handle, &view, "postgres://bob:p@localhost/shop", cx);
    type_url(handle, &view, "postgres://bob@localhost/shop", cx);
    assert_eq!(password(&view, cx), "", "removed from the URL");

    // Typed in its field, it stays for the same server only.
    click(handle, "where-fields", cx);
    set(handle, &view, |f| &f.password, "pw", cx);
    click(handle, "where-url", cx);
    type_url(handle, &view, "postgres://bob@localhost/billing", cx);
    assert_eq!(password(&view, cx), "pw");
    type_url(handle, &view, "postgres://bob@db.acme.io/billing", cx);
    assert_eq!(password(&view, cx), "");
}

#[gpui_kit::test]
fn a_new_address_is_guessed_anew_but_an_edited_one_keeps_its_environment(cx: &mut TestAppContext) {
    let (handle, view) = open(cx, ConnectionView::new);
    type_url(handle, &view, "postgres://bob@localhost/shop", cx);
    click(handle, "env-staging", cx);
    type_url(handle, &view, "postgres://bob@db.prod.acme.io/shop", cx);
    assert_eq!(view.read_with(cx, |v, cx| v.environment(cx)), Environment::Prod);

    let (handle, view) = another(cx, |w, cx| ConnectionView::edit("prod-eu".into(), false, w, cx));
    click(handle, "where-url", cx);
    type_url(handle, &view, "postgres://bob@localhost:6000/app_prod", cx);
    assert_eq!(view.read_with(cx, |v, cx| v.environment(cx)), Environment::Prod, "a tunnel to prod is still prod");
}
