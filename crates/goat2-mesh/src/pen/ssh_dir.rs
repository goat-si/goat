//! The ssh folder of a Pen node a host starts, and whether a host starts one at all.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::PenChannel;

/// Turns off the Pen node a host starts and keeps running ("off", "0", "false" or "no"). goat2-host-testkit sets it
/// for every test process, so a test host never runs the goat2-pen installed on the machine.
pub const MANAGED_PEN_ENV: &str = "GOAT2_MANAGED_PEN";

/// Whether [MANAGED_PEN_ENV] turns this host's managed Pen off.
pub fn managed_pen_off() -> bool {
    says_off(std::env::var_os(MANAGED_PEN_ENV).as_deref())
}

fn says_off(value: Option<&OsStr>) -> bool {
    value.and_then(OsStr::to_str).is_some_and(|v| {
        ["off", "0", "false", "no"]
            .iter()
            .any(|off| v.trim().eq_ignore_ascii_case(off))
    })
}

/// The ssh folder of the node at pen_home when it is not this channel's default node under home: <pen home>/ssh, as
/// goat2-pen itself chooses (pen/internal/state/sshfiles.go). None for the default node, which keeps ~/.ssh/goat2-pen
/// current. A goat2-pen from before that rule wrote ~/.ssh whatever its folder was, and replaced the owner's files
/// from a test's node (P0 2026-12-22, docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md).
pub fn isolated_ssh_dir(
    channel: PenChannel,
    pen_home: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let product = match channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    let fold = cfg!(any(target_os = "macos", windows));
    if home.is_some_and(|h| same_folder(pen_home, &h.join(product).join("pen"), fold)) {
        return None;
    }
    let pen_home = std::path::absolute(pen_home).unwrap_or_else(|_| pen_home.to_path_buf());
    Some(pen_home.join("ssh"))
}

/// Two folders as the file system sees them, which need not exist: calling a symlinked or differently cased default
/// folder another one would move a real node's known_hosts.
fn same_folder(a: &Path, b: &Path, fold: bool) -> bool {
    let (a, b) = (resolved(a), resolved(b));
    if fold {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Symlinks resolved through the longest part of p that exists.
fn resolved(p: &Path) -> PathBuf {
    let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    p.ancestors()
        .find_map(|existing| {
            let real = std::fs::canonicalize(existing).ok()?;
            Some(match p.strip_prefix(existing) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            })
        })
        .unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNELS: [(PenChannel, &str); 2] = [
        (PenChannel::Release, ".goat2"),
        (PenChannel::Dev, ".goat2-dev"),
    ];

    #[test]
    fn only_the_default_node_keeps_the_users_ssh_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        for (channel, folder) in CHANNELS {
            let default = home.join(folder).join("pen");
            assert_eq!(isolated_ssh_dir(channel, &default, Some(&home)), None);
            // Before and after the folder exists.
            std::fs::create_dir_all(&default).unwrap();
            assert_eq!(isolated_ssh_dir(channel, &default, Some(&home)), None);
            for other in [
                root.path().join(folder).join("pen"),
                home.join("data").join("pen"),
                default.join("inner"),
            ] {
                assert_eq!(
                    isolated_ssh_dir(channel, &other, Some(&home)),
                    Some(other.join("ssh"))
                );
            }
            assert_eq!(
                isolated_ssh_dir(channel, &default, None),
                Some(default.join("ssh"))
            );
        }
        let (release, dev) = (CHANNELS[0], CHANNELS[1]);
        assert!(isolated_ssh_dir(release.0, &home.join(dev.1).join("pen"), Some(&home)).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_default_folder_is_still_the_default_one() {
        let root = tempfile::tempdir().unwrap();
        let (home, disk) = (root.path().join("home"), root.path().join("disk"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&disk).unwrap();
        for (channel, folder) in CHANNELS {
            std::os::unix::fs::symlink(&disk, home.join(folder)).unwrap();
            assert_eq!(
                isolated_ssh_dir(channel, &disk.join("pen"), Some(&home)),
                None
            );
        }
    }

    #[test]
    fn case_matters_only_where_the_file_system_says_so() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (
            root.path().join("Nope").join("pen"),
            root.path().join("nope").join("pen"),
        );
        assert!(same_folder(&a, &b, true));
        assert!(!same_folder(&a, &b, false));
    }

    #[test]
    fn the_managed_pen_is_off_only_when_told() {
        for off in ["off", " OFF ", "0", "false", "no"] {
            assert!(says_off(Some(OsStr::new(off))), "{off}");
        }
        for on in ["", "on", "1", "true", "yes"] {
            assert!(!says_off(Some(OsStr::new(on))), "{on}");
        }
        assert!(!says_off(None));
    }
}
