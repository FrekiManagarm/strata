//! Self-update from GitHub Releases.
//!
//! Each release (`vX.Y.Z`, cut by release-plz) carries one
//! `strata-vX.Y.Z-<target>.tar.gz` per target plus a `SHA256SUMS` asset, built
//! by `.github/workflows/release-plz.yml`. At startup [`UpdateNotice`] asks
//! GitHub, off the UI thread, whether a newer version exists. If one does, a
//! small notice offers to install it, then to restart into the new version.
//!
//! ## Signature
//!
//! Each archive is signed with [zipsign] in the release workflow; the
//! signature sits inside the `.tar.gz` (plain `tar` still reads it) and is
//! bound to the archive's file name. The public key, `keys/release.pub`, is
//! built into the app, and an archive that no key matches is never
//! installed. `SHA256SUMS` alone only catches a corrupted download: anyone
//! able to replace the release assets could replace it too.
//!
//! [zipsign]: https://github.com/Kijewski/zipsign
//!
//! The current version is the workspace version (`[workspace.package]`),
//! baked in at compile time.
//!
//! Self-update is off in debug builds, when `STRATA_NO_UPDATE_CHECK` is set,
//! and inside a `.app` that isn't laid out as `X.app/Contents/MacOS/<bin>`.
//! There are two paths:
//!
//! - A portable binary is replaced in place from its
//!   `strata-vX.Y.Z-<target>.tar.gz`, once the archive's signature and
//!   checksum check out, and restarting re-executes it.
//! - A `Strata.app` is replaced as a whole (replacing only its executable
//!   would break the bundle's code signature) from
//!   `Strata-vX.Y.Z-<arm64|x86_64>.app.tar.gz`. The archive must carry the
//!   zipsign signature above, and the unpacked bundle must pass `codesign`
//!   against `bundle::BUNDLE_REQUIREMENT` (Developer ID, Strata's
//!   identifier, our team) and be exactly the version offered before it
//!   takes the old one's place. Restarting quits, and a detached helper
//!   opens the new bundle once this process is gone. When the folder holding
//!   the app can't be written to (a mounted DMG, an `/Applications` the user
//!   can't write to), or the install fails, the notice links to the release
//!   page.
//!
//! The running process keeps the old code until the user restarts.

use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::*;

mod bundle;

const REPO_OWNER: &str = "FrekiManagarm";
const REPO_NAME: &str = "strata";
const BIN_NAME: &str = "strata";

/// The ed25519 key release archives are signed with (raw, 32 bytes). The
/// signing key is the `STRATA_RELEASE_SIGNING_KEY` secret of the release
/// workflow.
pub(super) const RELEASE_KEY: self_update::VerifyingKey = *include_bytes!("../../keys/release.pub");

/// The version this binary was built as.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How this copy of Strata was installed, which decides what an update replaces.
#[derive(Clone, Debug, PartialEq)]
enum InstallKind {
    /// A portable `strata` executable, replaced in place.
    Binary,
    /// A macOS app bundle (the path of `X.app`), replaced as a whole.
    Bundle(PathBuf),
}

/// How this build was installed, or `None` when it should not look for updates at all.
fn installation() -> Option<InstallKind> {
    let exe = std::env::current_exe().ok();
    install_kind(
        cfg!(debug_assertions),
        std::env::var_os("STRATA_NO_UPDATE_CHECK").is_some(),
        exe.as_deref(),
    )
}

fn install_kind(debug_build: bool, opted_out: bool, exe: Option<&Path>) -> Option<InstallKind> {
    if debug_build || opted_out {
        return None;
    }
    let exe = exe?;
    if let Some(root) = bundle::bundle_root(exe) {
        return Some(InstallKind::Bundle(root));
    }
    // Inside a `.app` but not laid out as `X.app/Contents/MacOS/<bin>`: unknown layout, touch nothing.
    if exe.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".app")) {
        return None;
    }
    Some(InstallKind::Binary)
}

fn updater(tag: Option<&str>) -> self_update::errors::Result<self_update::backends::github::Update> {
    let mut builder = self_update::backends::github::Update::configure();
    builder
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name(BIN_NAME)
        .current_version(CURRENT_VERSION)
        .checksum_from_asset("SHA256SUMS")
        .verifying_keys([RELEASE_KEY])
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
    /// A newer version exists, but the app's folder can't be written to: offer the release page.
    Download(String),
    Installing(String),
    ReadyToRestart(String),
    /// The error, and for a bundle the version whose release page is the way forward.
    Failed(String, Option<String>),
}

/// A button opening the release page of `version`.
fn download_button(version: &str, cx: &mut Context<UpdateNotice>) -> AnyElement {
    let url = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/tag/v{version}");
    btn_primary("update-download", "Download").on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))).into_any_element()
}

/// The bottom-right notice: hidden unless an update is available or underway.
pub struct UpdateNotice {
    state: State,
    kind: Option<InstallKind>,
}

impl UpdateNotice {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let notice = Self { state: State::Idle, kind: installation() };
        if notice.kind.is_some() {
            let task = crate::backend::blocking(cx, check);
            cx.spawn(async move |this, cx| {
                let Some(result) = task.await else { return };
                this.update(cx, |this, cx| {
                    match result {
                        Ok(Some(version)) => {
                            this.state = match &this.kind {
                                Some(InstallKind::Bundle(app)) if !bundle::can_replace(app) => State::Download(version),
                                _ => State::Available(version),
                            }
                        }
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
        let kind = self.kind.clone();
        let is_bundle = matches!(kind, Some(InstallKind::Bundle(_)));
        let task = crate::backend::blocking(cx, move || match kind {
            Some(InstallKind::Bundle(app)) => bundle::install_bundle(&v, &app),
            _ => install(&v),
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|| Err(anyhow::anyhow!("the update stopped unexpectedly")));
            this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(()) => State::ReadyToRestart(version),
                    Err(e) => {
                        tracing::warn!("update to {version} failed: {e:#}");
                        State::Failed(format!("{e:#}"), is_bundle.then_some(version))
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(InstallKind::Bundle(app)) = &self.kind {
            match bundle::relaunch(app) {
                Ok(()) => cx.quit(),
                Err(e) => {
                    self.state = State::Failed(format!("couldn't restart: {e}"), None);
                    cx.notify();
                }
            }
            return;
        }
        // Replaces this process with the new executable; returns only on failure.
        let Err(e) = self_update::restart::restart();
        self.state = State::Failed(format!("couldn't restart: {e}"), None);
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
            State::Download(v) => (format!("Strata {v} is available"), Some(download_button(v, cx))),
            State::Installing(v) => (format!("Installing Strata {v}…"), None),
            State::ReadyToRestart(v) => (
                format!("Strata {v} is installed"),
                Some(
                    btn_primary("update-restart", "Restart")
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                        .into_any_element(),
                ),
            ),
            State::Failed(e, download) => (format!("Update failed: {e}"), download.as_deref().map(|v| download_button(v, cx))),
        };
        let dismissable = !matches!(self.state, State::Installing(_));

        div()
            .absolute()
            .right(px(20.))
            .bottom(px(54.))
            .max_w(px(420.))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(14.))
            .pr(px(8.))
            .py(px(8.))
            .rounded(px(12.))
            .border_1()
            .border_color(c(BORDER))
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
    use super::{install_kind, InstallKind};
    use std::path::Path;

    #[test]
    fn checks_a_portable_release_binary() {
        assert_eq!(install_kind(false, false, Some(Path::new("/Users/me/.local/bin/strata"))), Some(InstallKind::Binary));
    }

    #[test]
    fn never_checks_debug_builds_or_when_opted_out() {
        let exe = Some(Path::new("/usr/local/bin/strata"));
        assert_eq!(install_kind(true, false, exe), None);
        assert_eq!(install_kind(false, true, exe), None);
    }

    #[test]
    fn updates_app_bundles_as_a_whole() {
        let exe = Path::new("/Applications/Strata.app/Contents/MacOS/strata");
        assert_eq!(install_kind(false, false, Some(exe)), Some(InstallKind::Bundle("/Applications/Strata.app".into())));
    }

    #[test]
    fn leaves_unknown_bundle_layouts_alone() {
        let exe = Path::new("/Applications/Strata.app/Contents/Resources/strata");
        assert_eq!(install_kind(false, false, Some(exe)), None);
    }

    /// Signed with the release signing key: proves `keys/release.pub` is
    /// its public half. The signature is bound to the file name.
    #[test]
    fn archives_signed_with_the_release_key_are_accepted() {
        let signed = Path::new(env!("CARGO_MANIFEST_DIR")).join("keys/testdata/strata-v9.9.9-aarch64-apple-darwin.tar.gz");
        self_update::verify_signature(&signed, &[super::RELEASE_KEY]).unwrap();
        let renamed = std::env::temp_dir().join(format!("strata-v9.9.8-renamed-{}.tar.gz", std::process::id()));
        std::fs::copy(&signed, &renamed).unwrap();
        assert!(self_update::verify_signature(&renamed, &[super::RELEASE_KEY]).is_err());
        std::fs::remove_file(renamed).ok();
    }

    #[test]
    fn unsigned_archives_are_refused() {
        let dir = std::env::temp_dir().join(format!("strata-unsigned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("strata"), "not the real thing").unwrap();
        let archive = dir.join("strata-v9.9.9-aarch64-apple-darwin.tar.gz");
        let status = std::process::Command::new("tar")
            .args(["-czf", archive.to_str().unwrap(), "-C", dir.to_str().unwrap(), "strata"])
            .status()
            .unwrap();
        assert!(status.success());
        assert!(self_update::verify_signature(&archive, &[super::RELEASE_KEY]).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn does_not_check_without_a_known_executable() {
        assert_eq!(install_kind(false, false, None), None);
    }
}
