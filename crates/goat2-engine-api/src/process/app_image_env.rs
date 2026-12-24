//! What an AppImage's launcher adds to its environment, taken out again before other programs run.
//!
//! The launcher puts folders of its mount first in the search variables below and sets a few more for its own
//! programs. A vendor installer, node or a system tool that inherits them loads the app's libraries in place of
//! the system's (or finds nothing, once the app quit and its mount is gone), and an exported ARGV0 makes zsh run
//! every command under the app's name. GOAT 1 did this in appImageRuntimeEnv.ts:15-41. Only entries under the
//! mount go: a value the person set stays.

use std::ffi::{OsStr, OsString};

/// Names that describe the running AppImage. pen_node.rs reads APPDIR in the host itself, so the host keeps the
/// two for itself and its children do not get them.
pub const APP_IMAGE_NAMES: &[&str] = &["APPIMAGE", "APPDIR"];
/// Set by the AppImage runtime for its own launcher, of no use after it.
const LAUNCHER_NAMES: &[&str] = &["ARGV0", "OWD"];
/// Folder lists and single folders or files an AppImage points into its mount.
const PATH_NAMES: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "PYTHONHOME",
    "PYTHONPATH",
    "PERLLIB",
    "PERL5LIB",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "GSETTINGS_SCHEMA_DIR",
    "GIO_MODULE_DIR",
    "GIO_EXTRA_MODULES",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GDK_PIXBUF_MODULEDIR",
    "GDK_PIXBUF_MODULE_FILE",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "QT_PLUGIN_PATH",
    "FONTCONFIG_PATH",
    "FONTCONFIG_FILE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// The changes that undo an AppImage launcher in this environment: a new value, or None to remove the name.
/// Nothing for a person whose own APPDIR has nothing to do with one. An entry in the runtime's mount folder
/// (`/tmp/.mount_<name><random>`) goes without an APPDIR too: a PATH saved by an earlier start still names that
/// start's mount.
pub fn app_image_env_edits(
    var: impl Fn(&str) -> Option<OsString>,
) -> Vec<(&'static str, Option<OsString>)> {
    let mount = mount(&var);
    let mut edits: Vec<(&'static str, Option<OsString>)> = LAUNCHER_NAMES
        .iter()
        .filter(|name| mount.is_some() && var(name).is_some())
        .map(|name| (*name, None))
        .collect();
    for name in PATH_NAMES {
        let value = var(name);
        // The loader takes a space between two libraries as well.
        let separators: &[char] = if *name == "LD_PRELOAD" {
            &[':', ' ']
        } else {
            &[':']
        };
        let value = value.as_deref();
        if let Some(edit) = value.and_then(|v| without(v, separators, mount.as_deref())) {
            edits.push((name, edit));
        }
    }
    edits
}

/// The mount folder of the AppImage this environment comes from, without a trailing slash.
fn mount(var: &impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let dir = var("APPDIR")?.into_string().ok()?;
    let dir = dir.trim_end_matches('/');
    let from_image = var("APPIMAGE").is_some_and(|v| !v.is_empty())
        || dir.contains("/.mount_")
        || dir.contains("/appimage_extracted_");
    (dir.starts_with('/') && from_image).then(|| dir.to_owned())
}

/// value without its entries under mount: None when it has none, Some(None) when nothing else is left. The
/// launcher writes "<mount>/usr/lib:$LD_LIBRARY_PATH", so an unset variable leaves an empty entry, which would
/// mean the working folder: only empty entries left counts as nothing left.
fn without(value: &OsStr, separators: &[char], mount: Option<&str>) -> Option<Option<OsString>> {
    let value = value.to_str()?;
    let under = |entry: &str| {
        entry.starts_with("/tmp/.mount_")
            || mount
                .and_then(|mount| entry.strip_prefix(mount))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let entries: Vec<&str> = value.split(separators).collect();
    let kept: Vec<&str> = entries.iter().copied().filter(|e| !under(e)).collect();
    if kept.len() == entries.len() {
        return None;
    }
    let left = kept.iter().any(|entry| !entry.is_empty());
    Some(left.then(|| kept.join(":").into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn edits(env: &[(&str, &str)]) -> BTreeMap<&'static str, Option<String>> {
        let get = |name: &str| {
            let found = env.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| OsString::from(value))
        };
        app_image_env_edits(get)
            .into_iter()
            .map(|(name, value)| (name, value.map(|v| v.into_string().unwrap())))
            .collect()
    }

    const IMAGE: (&str, &str) = ("APPIMAGE", "/home/a/GOAT.AppImage");
    const MOUNT: (&str, &str) = ("APPDIR", "/tmp/.mount_GOATab/");

    #[test]
    fn only_what_the_launcher_added_goes() {
        let got = edits(&[
            IMAGE,
            MOUNT,
            ("ARGV0", "GOAT"),
            ("OWD", "/home/a"),
            (
                "PATH",
                "/tmp/.mount_GOATab:/tmp/.mount_GOATab/usr/sbin:/usr/bin:/bin",
            ),
            ("LD_LIBRARY_PATH", "/tmp/.mount_GOATab/usr/lib:"),
            ("PYTHONHOME", "/tmp/.mount_GOATab/usr"),
            ("PYTHONPATH", "/home/a/lib"),
            (
                "LD_PRELOAD",
                "/tmp/.mount_GOATab/usr/lib/a.so /usr/lib/mine.so",
            ),
            ("XDG_DATA_DIRS", "/tmp/.mount_GOATab/usr/share:/usr/share"),
            ("PERLLIB", "/tmp/mount_GOATab/lib"),
        ]);
        let expected = BTreeMap::from([
            ("ARGV0", None),
            ("OWD", None),
            ("PATH", Some("/usr/bin:/bin".to_owned())),
            ("LD_LIBRARY_PATH", None),
            ("PYTHONHOME", None),
            ("LD_PRELOAD", Some("/usr/lib/mine.so".to_owned())),
            ("XDG_DATA_DIRS", Some("/usr/share".to_owned())),
        ]);
        assert_eq!(got, expected);
    }

    #[test]
    fn a_library_path_the_person_set_stays() {
        let got = edits(&[
            IMAGE,
            MOUNT,
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_GOATab/usr/lib:/opt/cuda/lib",
            ),
        ]);
        assert_eq!(got["LD_LIBRARY_PATH"].as_deref(), Some("/opt/cuda/lib"));
    }

    #[test]
    fn nothing_changes_outside_an_app_image() {
        let own = ("LD_LIBRARY_PATH", "/srv/app/lib");
        for env in [
            &[own, ("ARGV0", "x")][..],
            &[own, ("APPDIR", "/srv/app")],
            &[own, IMAGE, ("APPDIR", "/")],
            &[own, IMAGE, ("APPDIR", "")],
        ] {
            assert!(edits(env).is_empty(), "{env:?}");
        }
        // A PATH saved by an earlier start.
        let saved = [("PATH", "/tmp/.mount_GOATzz/usr/bin:/usr/bin")];
        assert_eq!(edits(&saved)["PATH"].as_deref(), Some("/usr/bin"));
        // An image run by extracting it has no APPIMAGE.
        let extracted = [
            ("APPDIR", "/tmp/appimage_extracted_1f"),
            ("PYTHONHOME", "/tmp/appimage_extracted_1f/usr"),
        ];
        assert_eq!(edits(&extracted), BTreeMap::from([("PYTHONHOME", None)]));
    }
}
