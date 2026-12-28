//! Helpers for updating a macOS app bundle as a whole.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context as _;

/// `X.app` when `exe` is exactly `X.app/Contents/MacOS/<bin>`; `None` for any other layout.
pub(super) fn bundle_root(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = app.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app).then(|| app.to_path_buf())
}

/// The release asset holding the bundle for `arch` (a `std::env::consts::ARCH` value).
/// Unlike the portable archives, it carries no target triple.
pub(super) fn asset_name(version: &str, arch: &str) -> String {
    let arch = if arch == "aarch64" { "arm64" } else { arch };
    format!("Strata-v{version}-{arch}.app.tar.gz")
}

/// Whether the folder holding `app` lets us swap the bundle: probes by creating and removing a file next to it.
pub(super) fn can_replace(app: &Path) -> bool {
    let Some(parent) = app.parent() else { return false };
    let probe = parent.join(format!(".strata-update-probe-{}", std::process::id()));
    std::fs::write(&probe, b"").and_then(|()| std::fs::remove_file(&probe)).is_ok()
}

/// The code signature a new bundle must carry: Developer ID, Strata's identifier, our team.
pub(super) const BUNDLE_REQUIREMENT: &str =
    r#"anchor apple generic and identifier "com.frekimanagarm.strata" and certificate leaf[subject.OU] = "7F9M4VSS6H""#;

/// Runs `cmd`, turning a failure into an error carrying its stderr; returns its stdout.
fn run(cmd: &mut Command, what: &str) -> anyhow::Result<String> {
    let output = cmd.output().with_context(|| format!("couldn't run {what}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{what}: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The `CFBundleShortVersionString` of the bundle at `app`.
pub(super) fn bundle_version(app: &Path) -> anyhow::Result<String> {
    let plist = app.join("Contents/Info.plist");
    let out = run(
        Command::new("/usr/bin/plutil").args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"]).arg(&plist),
        "couldn't read the bundle version",
    )?;
    Ok(out.trim().to_owned())
}

/// Checks that `app` is intact, signed to satisfy `requirement`, and is exactly `version`.
pub(super) fn verify_bundle(app: &Path, version: &str, requirement: &str) -> anyhow::Result<()> {
    run(
        Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(format!("-R={requirement}")).arg(app),
        "codesign refused the update",
    )?;
    let found = bundle_version(app)?;
    if found != version {
        anyhow::bail!("the update is Strata {found}, not {version}");
    }
    Ok(())
}

/// Replaces `app` with `new_app`, putting the old bundle back if the new one can't move in.
/// Both must sit on the same volume (here, the folder holding `app`).
pub(super) fn swap_bundle(new_app: &Path, app: &Path) -> anyhow::Result<()> {
    let parent = app.parent().context("the app has no parent folder")?;
    let name = app.file_name().context("the app has no file name")?.to_string_lossy();
    let backup = parent.join(format!(".{name}.old-{}", std::process::id()));
    std::fs::rename(app, &backup).with_context(|| format!("couldn't move {} aside", app.display()))?;
    if let Err(e) = std::fs::rename(new_app, app) {
        if let Err(restore) = std::fs::rename(&backup, app) {
            anyhow::bail!(
                "couldn't move the new app into place ({e}) and couldn't put the previous app back ({restore}); it is at {}",
                backup.display()
            );
        }
        return Err(anyhow::Error::new(e).context("couldn't move the new app into place"));
    }
    if let Err(e) = std::fs::remove_dir_all(&backup) {
        tracing::warn!("couldn't remove the previous app at {}: {e}", backup.display());
    }
    Ok(())
}

/// Removes a staging or download folder however the install ends.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// `version` names folders that are later removed: keep it to one plain path component.
fn check_version(version: &str) -> anyhow::Result<()> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-');
    if version.is_empty() || !version.chars().all(plain) || version.chars().all(|c| c == '.') {
        anyhow::bail!("{version:?} is not a valid version");
    }
    Ok(())
}

/// Installs `version` of the bundle at `app` from `archive`: checks the archive's signature
/// against `keys`, unpacks it next to `app`, checks the bundle's code signature against
/// `requirement` and its version, then swaps it in.
pub(super) fn install_from_archive(
    archive: &Path,
    app: &Path,
    version: &str,
    keys: &[self_update::VerifyingKey],
    requirement: &str,
) -> anyhow::Result<()> {
    check_version(version)?;
    self_update::verify_signature(archive, keys).context("the update's signature doesn't match")?;
    let parent = app.parent().context("the app has no parent folder")?;
    let staging = Staging(parent.join(format!(".strata-update-{version}")));
    if staging.0.exists() {
        std::fs::remove_dir_all(&staging.0).with_context(|| format!("couldn't clear {}", staging.0.display()))?;
    }
    std::fs::create_dir(&staging.0).with_context(|| format!("couldn't create {}", staging.0.display()))?;
    // The system tar keeps permissions and symlinks, which the bundle's signature covers.
    run(
        Command::new("/usr/bin/tar").arg("-xzf").arg(archive).arg("-C").arg(&staging.0),
        "couldn't unpack the update",
    )?;
    let new_app = staging.0.join("Strata.app");
    let is_dir = std::fs::symlink_metadata(&new_app).map(|m| m.is_dir()).unwrap_or(false);
    if !is_dir {
        anyhow::bail!("the update doesn't hold a Strata.app folder");
    }
    verify_bundle(&new_app, version, requirement)?;
    swap_bundle(&new_app, app)
}

/// The asset of `release` called `name` (see [`asset_name`]).
pub(super) fn pick_asset(release: &self_update::Release, name: &str) -> anyhow::Result<self_update::ReleaseAsset> {
    if let Some(asset) = release.assets().iter().find(|a| a.name() == name) {
        return Ok(asset.clone());
    }
    let arch = name.strip_suffix(".app.tar.gz").and_then(|s| s.rsplit('-').next()).unwrap_or(name);
    anyhow::bail!("this release has no Strata.app archive for {arch}")
}

/// Downloads the `Strata.app` archive of exactly `version` (the one the user saw) next to
/// `app`, then installs it with [`install_from_archive`].
pub(super) fn install_bundle(version: &str, app: &Path) -> anyhow::Result<()> {
    check_version(version)?;
    sweep_leftovers(app);
    let release = super::updater(None)?.get_release_version(&format!("v{version}"))?;
    let asset = pick_asset(&release, &asset_name(version, std::env::consts::ARCH))?;
    let parent = app.parent().context("the app has no parent folder")?;
    let download = Staging(parent.join(format!(".strata-update-{version}.download")));
    if download.0.exists() {
        std::fs::remove_dir_all(&download.0).with_context(|| format!("couldn't clear {}", download.0.display()))?;
    }
    std::fs::create_dir(&download.0).with_context(|| format!("couldn't create {}", download.0.display()))?;
    // The signature is bound to the file name: keep the asset's exact name.
    let archive = download.0.join(asset.name());
    let file = std::fs::File::create(&archive).with_context(|| format!("couldn't create {}", archive.display()))?;
    self_update::Download::from_url(asset.download_url())
        .request_header("Accept", "application/octet-stream")
        .download_to(file)
        .context("couldn't download the update")?;
    install_from_archive(&archive, app, version, &[super::RELEASE_KEY], BUNDLE_REQUIREMENT)
}

/// Opens the bundle at `app` once this process has exited; the caller quits right after.
/// Waiting matters: a new instance started while this one still holds the MCP socket
/// would leave it to us and never serve agents.
pub(super) fn relaunch(app: &Path) -> std::io::Result<()> {
    use std::process::Stdio;
    relaunch_command(std::process::id(), app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// A detached shell that waits for `pid` to exit, then opens `app`. Both are passed as
/// positional arguments, never spliced into the script.
fn relaunch_command(pid: u32, app: &Path) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open -n "$2""#)
        .arg("sh")
        .arg(pid.to_string())
        .arg(app);
    cmd
}

/// Best effort: removes what a crashed earlier update left next to `app`, the
/// `.<app name>.old-*` backups and `.strata-update-*` staging and download folders.
pub(super) fn sweep_leftovers(app: &Path) {
    let (Some(parent), Some(name)) = (app.parent(), app.file_name()) else { return };
    let backup = format!(".{}.old-", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    for entry in entries.filter_map(Result::ok) {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.starts_with(&backup) && !file_name.starts_with(".strata-update-") {
            continue;
        }
        // `file_type` doesn't follow symlinks: only real folders go.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(entry.path()) {
            tracing::warn!("couldn't remove {}: {e}", entry.path().display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_match_the_release_workflow() {
        assert_eq!(asset_name("0.3.0", "aarch64"), "Strata-v0.3.0-arm64.app.tar.gz");
        assert_eq!(asset_name("0.3.0", "x86_64"), "Strata-v0.3.0-x86_64.app.tar.gz");
        assert!(!asset_name("0.3.0", "aarch64").contains("apple-darwin"));
    }

    fn release(assets: &[&str]) -> self_update::Release {
        self_update::Release::builder()
            .version("0.3.0")
            .assets(assets.iter().map(|name| self_update::ReleaseAsset::new(*name, format!("https://example.invalid/{name}"))))
            .build()
            .unwrap()
    }

    #[test]
    fn missing_bundle_asset_is_reported() {
        let release = release(&["strata-v0.3.0-aarch64-apple-darwin.tar.gz"]);
        let err = pick_asset(&release, &asset_name("0.3.0", "aarch64")).unwrap_err();
        assert_eq!(err.to_string(), "this release has no Strata.app archive for arm64");
    }

    #[test]
    fn picks_the_bundle_asset_for_this_arch() {
        let release = release(&["strata-v0.3.0-aarch64-apple-darwin.tar.gz", "Strata-v0.3.0-arm64.app.tar.gz", "Strata-v0.3.0-x86_64.app.tar.gz"]);
        let asset = pick_asset(&release, &asset_name("0.3.0", "x86_64")).unwrap();
        assert_eq!(asset.name(), "Strata-v0.3.0-x86_64.app.tar.gz");
    }

    #[test]
    fn relaunch_waits_for_this_process_and_passes_paths_as_arguments() {
        let cmd = relaunch_command(4242, Path::new("/A/My \"Apps\"/Strata.app"));
        assert_eq!(cmd.get_program(), "/bin/sh");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[0], "-c");
        assert!(args[1].contains(r#"kill -0 "$1""#) && args[1].contains(r#"open -n "$2""#), "{}", args[1]);
        assert!(!args[1].contains("Strata.app") && !args[1].contains("4242"));
        assert_eq!(args[2..], ["sh", "4242", "/A/My \"Apps\"/Strata.app"]);
    }

    #[test]
    fn sweep_removes_only_update_leftovers() {
        let dir = temp_dir("bundle-sweep");
        let app = dir.join("Strata.app");
        for d in ["Strata.app", ".Strata.app.old-123", ".strata-update-0.3.0", ".strata-update-0.3.0.download", ".other", ".Other.app.old-1"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join(".strata-update-0.3.0.download/x"), "partial").unwrap();
        std::fs::write(dir.join(".strata-update-file"), "not a folder").unwrap();
        sweep_leftovers(&app);
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        std::fs::remove_dir_all(dir).ok();
        assert_eq!(left, [".Other.app.old-1", ".other", ".strata-update-file", "Strata.app"]);
    }

    #[test]
    fn bundle_root_requires_the_exact_layout() {
        assert_eq!(bundle_root(Path::new("/A/Strata.app/Contents/MacOS/strata")), Some("/A/Strata.app".into()));
        assert_eq!(bundle_root(Path::new("/A/Strata.app/Contents/Resources/strata")), None);
        assert_eq!(bundle_root(Path::new("/A/bin/strata")), None);
    }

    #[test]
    fn bundles_in_a_writable_folder_can_be_replaced() {
        let dir = std::env::temp_dir().join(format!("strata-writable-bundle-{}", std::process::id()));
        let app = dir.join("Strata.app");
        std::fs::create_dir_all(&app).unwrap();
        assert!(can_replace(&app));
        let leftovers = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with(".strata-update-probe-")).count();
        assert_eq!(leftovers, 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn bundles_in_a_read_only_folder_cannot_be_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("strata-readonly-bundle-{}", std::process::id()));
        let app = dir.join("Strata.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let replaceable = can_replace(&app);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(dir).ok();
        assert!(!replaceable);
    }

    /// A fresh, empty temp folder for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("strata-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A minimal, unsigned `Strata.app` of `version` inside `dir`.
    #[cfg(target_os = "macos")]
    fn fake_bundle(dir: &Path, version: &str) -> PathBuf {
        let app = dir.join("Strata.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/strata")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>strata</string>
    <key>CFBundleIdentifier</key><string>com.frekimanagarm.strata</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
</dict>
</plist>
"#
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        app
    }

    #[cfg(target_os = "macos")]
    fn sign_ad_hoc(app: &Path) {
        let status = std::process::Command::new("codesign").args(["--force", "--sign", "-"]).arg(app).status().unwrap();
        assert!(status.success());
    }

    /// Names in `dir` left behind by a swap or an install.
    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".old-") || n.starts_with(".strata-update-"))
            .collect()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_the_bundle_version() {
        let dir = temp_dir("bundle-version");
        assert_eq!(bundle_version(&fake_bundle(&dir, "9.9.9")).unwrap(), "9.9.9");
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ad_hoc_bundles_are_refused() {
        let dir = temp_dir("bundle-ad-hoc");
        let app = fake_bundle(&dir, "9.9.9");
        sign_ad_hoc(&app);
        let refused = verify_bundle(&app, "9.9.9", BUNDLE_REQUIREMENT).is_err();
        std::fs::remove_dir_all(dir).ok();
        assert!(refused);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundle_of_another_version_is_refused() {
        let dir = temp_dir("bundle-other-version");
        let app = fake_bundle(&dir, "9.9.9");
        sign_ad_hoc(&app);
        // An ad hoc signature satisfies this requirement, so only the version check can refuse.
        let requirement = r#"identifier "com.frekimanagarm.strata""#;
        verify_bundle(&app, "9.9.9", requirement).unwrap();
        let err = verify_bundle(&app, "9.9.8", requirement).unwrap_err();
        std::fs::remove_dir_all(dir).ok();
        assert!(format!("{err:#}").contains("9.9.9"));
    }

    #[test]
    fn swap_replaces_the_app_and_leaves_no_backup() {
        let dir = temp_dir("bundle-swap");
        let app = dir.join("Strata.app");
        let new_app = dir.join(".staging/Strata.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&new_app).unwrap();
        std::fs::write(app.join("marker"), "old").unwrap();
        std::fs::write(new_app.join("marker"), "new").unwrap();
        swap_bundle(&new_app, &app).unwrap();
        assert_eq!(std::fs::read_to_string(app.join("marker")).unwrap(), "new");
        assert!(!new_app.exists());
        assert_eq!(leftovers(&dir), Vec::<String>::new());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn swap_restores_the_old_app_when_the_new_one_cannot_move_in() {
        let dir = temp_dir("bundle-swap-fails");
        let app = dir.join("Strata.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("marker"), "old").unwrap();
        assert!(swap_bundle(&dir.join("missing/Strata.app"), &app).is_err());
        assert_eq!(std::fs::read_to_string(app.join("marker")).unwrap(), "old");
        assert_eq!(leftovers(&dir), Vec::<String>::new());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn unsigned_bundle_archives_are_refused_before_extraction() {
        let dir = temp_dir("bundle-unsigned");
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("Strata.app/Contents/MacOS")).unwrap();
        std::fs::write(src.join("Strata.app/Contents/MacOS/strata"), "not the real thing").unwrap();
        let archive = dir.join("Strata-v9.9.9-arm64.app.tar.gz");
        let status = std::process::Command::new("tar")
            .args(["-czf", archive.to_str().unwrap(), "-C", src.to_str().unwrap(), "Strata.app"])
            .status()
            .unwrap();
        assert!(status.success());
        let install = dir.join("install");
        std::fs::create_dir_all(install.join("Strata.app")).unwrap();
        let result = install_from_archive(&archive, &install.join("Strata.app"), "9.9.9", &[super::super::RELEASE_KEY], BUNDLE_REQUIREMENT);
        let left = leftovers(&install);
        std::fs::remove_dir_all(dir).ok();
        let err = format!("{:#}", result.unwrap_err());
        assert!(err.contains("signature"), "{err}");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn versions_with_path_separators_are_refused() {
        let dir = temp_dir("bundle-bad-version");
        let app = dir.join("install/Strata.app");
        std::fs::create_dir_all(&app).unwrap();
        let archive = dir.join("Strata-v9.9.9-arm64.app.tar.gz");
        std::fs::write(&archive, "never read").unwrap();
        let results: Vec<_> = ["../x", "1/2", "", ".."]
            .iter()
            .map(|v| install_from_archive(&archive, &app, v, &[super::super::RELEASE_KEY], BUNDLE_REQUIREMENT))
            .collect();
        let left = leftovers(&dir.join("install"));
        let outside = dir.join("x").exists();
        std::fs::remove_dir_all(dir).ok();
        for r in results {
            assert!(format!("{:#}", r.unwrap_err()).contains("not a valid version"));
        }
        assert_eq!(left, Vec::<String>::new());
        assert!(!outside);
    }

    /// End to end against a real archive, e.g. one built by the release workflow and signed
    /// ad hoc. Run with `STRATA_TEST_BUNDLE_ARCHIVE`, `STRATA_TEST_BUNDLE_VERSION` and
    /// `STRATA_TEST_SIGN_REQUIREMENT` set, and `-- --ignored`. `STRATA_TEST_PUBLIC_KEY`, the
    /// path of a zipsign public key, stands in for the release key.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn install_from_a_locally_signed_archive() {
        let archive = PathBuf::from(std::env::var("STRATA_TEST_BUNDLE_ARCHIVE").unwrap());
        let version = std::env::var("STRATA_TEST_BUNDLE_VERSION").unwrap();
        let requirement = std::env::var("STRATA_TEST_SIGN_REQUIREMENT").unwrap();
        let key = match std::env::var("STRATA_TEST_PUBLIC_KEY") {
            Ok(path) => std::fs::read(path).unwrap().try_into().expect("a 32-byte key"),
            Err(_) => super::super::RELEASE_KEY,
        };
        let dir = temp_dir("bundle-install");
        let app = fake_bundle(&dir, "0.0.1");
        install_from_archive(&archive, &app, &version, &[key], &requirement).unwrap();
        let installed = bundle_version(&app).unwrap();
        let left = leftovers(&dir);
        std::fs::remove_dir_all(dir).ok();
        assert_eq!(installed, version);
        assert_eq!(left, Vec::<String>::new());
    }
}
