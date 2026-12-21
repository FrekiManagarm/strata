//! Helpers for updating a macOS app bundle as a whole.

use std::path::{Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_match_the_release_workflow() {
        assert_eq!(asset_name("0.3.0", "aarch64"), "Strata-v0.3.0-arm64.app.tar.gz");
        assert_eq!(asset_name("0.3.0", "x86_64"), "Strata-v0.3.0-x86_64.app.tar.gz");
        assert!(!asset_name("0.3.0", "aarch64").contains("apple-darwin"));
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
}
