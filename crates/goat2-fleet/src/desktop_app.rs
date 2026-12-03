//! This device's GOAT 2 desktop app for the fleet updater's local row: which app runs a host on a
//! data folder (docs/DECISIONS.md 2026-12-03 desktop channels), where it is installed and its version.

use std::path::{Path, PathBuf};

/// The app of the channel whose data folder is `data_dir` (apps/desktop/src/app/desktopChannel.ts
/// dataDirName). Any other folder (a headless or scratch host) has none.
pub fn bundle_name(data_dir: &Path) -> Option<&'static str> {
    Some(match data_dir.file_name()?.to_str()? {
        ".goat2-dev" => "GOAT 2 (Dev).app",
        ".goat2" => "GOAT 2 (Nightly).app",
        ".goat2-release" => "GOAT 2.app",
        _ => return None,
    })
}

/// `/Applications/<bundle_name>` on macOS; `None` on other systems.
pub fn installed_path(data_dir: &Path) -> Option<PathBuf> {
    let bundle = bundle_name(data_dir)?;
    cfg!(target_os = "macos").then(|| Path::new("/Applications").join(bundle))
}

/// `CFBundleShortVersionString` from an XML `Info.plist` (`None` when absent or binary).
pub fn plist_short_version(plist: &str) -> Option<String> {
    let after_key = plist
        .split("<key>CFBundleShortVersionString</key>")
        .nth(1)?;
    let value = after_key.trim_start().strip_prefix("<string>")?;
    let version = value.split("</string>").next()?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The local desktop row is this host's GOAT 2 app, never GOAT 1's `/Applications/GOAT.app`.
    #[test]
    fn each_desktop_channel_data_folder_names_its_goat_2_app() {
        for (dir, bundle) in [
            ("/Users/u/.goat2-dev", Some("GOAT 2 (Dev).app")),
            ("/Users/u/.goat2", Some("GOAT 2 (Nightly).app")),
            ("/Users/u/.goat2-release", Some("GOAT 2.app")),
            ("/Users/u/.goat", None),
            ("/tmp/x-dev", None),
        ] {
            assert_eq!(bundle_name(Path::new(dir)), bundle, "{dir}");
        }
        let nightly = installed_path(Path::new("/Users/u/.goat2"));
        let want = Path::new("/Applications/GOAT 2 (Nightly).app");
        assert_eq!(
            nightly.as_deref(),
            cfg!(target_os = "macos").then_some(want)
        );
        assert_eq!(installed_path(Path::new("/srv/goat2-host")), None);
    }

    #[test]
    fn the_version_comes_from_cf_bundle_short_version_string() {
        let plist = "<dict><key>CFBundleVersion</key><string>9</string>\n\
                     <key>CFBundleShortVersionString</key>\n  <string>0.4.2</string></dict>";
        assert_eq!(plist_short_version(plist).as_deref(), Some("0.4.2"));
        assert_eq!(plist_short_version("<dict></dict>"), None);
        assert_eq!(plist_short_version("bplist00\u{0}binary"), None);
    }
}
