//! Self-update from GitHub Releases.
//!
//! Each release (`vX.Y.Z`, cut by release-plz) carries one
//! `strata-vX.Y.Z-<target>.tar.gz` per target plus a `SHA256SUMS` asset, built
//! by `.github/workflows/release-plz.yml`. At startup [`UpdateNotice`] asks
//! GitHub, off the UI thread, whether a newer version exists. If one does, a
//! small notice offers to install it. Installing replaces the `strata`
//! executable on disk (after a checksum check). The running process keeps the
//! old code until the user restarts.
//!
//! The current version is the workspace version (`[workspace.package]`),
//! baked in at compile time.
//!
//! Self-update only applies to the portable binary. It is off in debug builds,
//! inside a macOS `.app` bundle (replacing the executable would break the
//! bundle's signature), and when `STRATA_NO_UPDATE_CHECK` is set.

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::*;

const REPO_OWNER: &str = "FrekiManagarm";
const REPO_NAME: &str = "strata";
const BIN_NAME: &str = "strata";

/// The version this binary was built as.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether this build should look for updates at all.
fn enabled() -> bool {
    let exe = std::env::current_exe().ok();
    should_check(
        cfg!(debug_assertions),
        std::env::var_os("STRATA_NO_UPDATE_CHECK").is_some(),
        exe.as_deref(),
    )
}

fn should_check(debug_build: bool, opted_out: bool, exe: Option<&std::path::Path>) -> bool {
    if debug_build || opted_out {
        return false;
    }
    match exe {
        // Inside `Foo.app/Contents/MacOS/`: the bundle is updated as a whole, not by us.
        Some(path) => !path.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".app")),
        None => false,
    }
}

fn updater(tag: Option<&str>) -> self_update::errors::Result<self_update::backends::github::Update> {
    let mut builder = self_update::backends::github::Update::configure();
    builder
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name(BIN_NAME)
        .current_version(CURRENT_VERSION)
        .checksum_from_asset("SHA256SUMS")
        // The notice is the consent; nothing goes to stdout.
        .no_confirm(true)
        .show_output(false)
        .show_download_progress(false);
    if let Some(tag) = tag {
        builder.release_tag(tag);
    }
    builder.build()
}

/// The newest version on GitHub when it is newer than this build.
fn check() -> anyhow::Result<Option<String>> {
    Ok(updater(None)?.is_update_available()?.map(|r| r.version().to_owned()))
}

/// Download, verify and install exactly `version` (the one the user saw),
/// not whatever is the latest by the time they clicked.
fn install(version: &str) -> anyhow::Result<()> {
    updater(Some(&format!("v{version}")))?.update()?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Idle,
    Available(String),
    Installing(String),
    ReadyToRestart(String),
    Failed(String),
}

/// The bottom-right notice: hidden unless an update is available or underway.
pub struct UpdateNotice {
    state: State,
}

impl UpdateNotice {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let notice = Self { state: State::Idle };
        if enabled() {
            let task = cx.background_spawn(async { check() });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    match result {
                        Ok(Some(version)) => this.state = State::Available(version),
                        Ok(None) => {}
                        // A failed check (offline, rate limit…) is not worth bothering the user.
                        Err(e) => tracing::warn!("update check failed: {e:#}"),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        notice
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let State::Available(version) = self.state.clone() else {
            return;
        };
        self.state = State::Installing(version.clone());
        cx.notify();
        let v = version.clone();
        let task = cx.background_spawn(async move { install(&v) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(()) => State::ReadyToRestart(version),
                    Err(e) => {
                        tracing::warn!("update to {version} failed: {e:#}");
                        State::Failed(format!("{e:#}"))
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        // Replaces this process with the new executable; returns only on failure.
        let Err(e) = self_update::restart::restart();
        self.state = State::Failed(format!("couldn't restart: {e}"));
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.state = State::Idle;
        cx.notify();
    }
}

impl Render for UpdateNotice {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (message, action): (String, Option<AnyElement>) = match &self.state {
            State::Idle => return div().into_any_element(),
            State::Available(v) => (
                format!("Strata {v} is available"),
                Some(
                    btn_primary("update-install", "Install")
                        .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
                        .into_any_element(),
                ),
            ),
            State::Installing(v) => (format!("Installing Strata {v}…"), None),
            State::ReadyToRestart(v) => (
                format!("Strata {v} is installed"),
                Some(
                    btn_primary("update-restart", "Restart")
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                        .into_any_element(),
                ),
            ),
            State::Failed(e) => (format!("Update failed: {e}"), None),
        };
        let dismissable = !matches!(self.state, State::Installing(_));

        div()
            .absolute()
            .right(px(16.))
            .bottom(px(16.))
            .max_w(px(420.))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(14.))
            .pr(px(8.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(LINE))
            .bg(c(MODAL))
            .shadow_lg()
            .child(div().flex_1().min_w_0().truncate().child(text(message, 12.5, TEXT)))
            .children(action)
            .when(dismissable, |d| {
                d.child(btn_ghost("update-dismiss", "Later").on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::should_check;
    use std::path::Path;

    #[test]
    fn checks_a_portable_release_binary() {
        assert!(should_check(false, false, Some(Path::new("/Users/me/.local/bin/strata"))));
    }

    #[test]
    fn never_checks_debug_builds_or_when_opted_out() {
        let exe = Some(Path::new("/usr/local/bin/strata"));
        assert!(!should_check(true, false, exe));
        assert!(!should_check(false, true, exe));
    }

    #[test]
    fn leaves_app_bundles_alone() {
        let exe = Some(Path::new("/Applications/Strata.app/Contents/MacOS/strata"));
        assert!(!should_check(false, false, exe));
    }

    #[test]
    fn does_not_check_without_a_known_executable() {
        assert!(!should_check(false, false, None));
    }
}
