//! Mount tables as the kernel writes them, and what a plan makes of them.

use std::collections::BTreeMap;

use super::*;
use crate::vault_fence::{FenceMount, HiddenPath};

/// A table with the line for / that every system has. Each line gives the root, the mount point and the device.
fn table(lines: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut out = String::from("21 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n");
    for (i, (device, root, point)) in lines.iter().enumerate() {
        out.push_str(&format!(
            "{} 21 {device} {root} {point} rw shared:7 master:2 - ext4 /dev/x rw\n",
            30 + i
        ));
    }
    out.into_bytes()
}

/// ~/.goat2 with visible worktrees, and a socket.
fn plan() -> FencePlan {
    let data = PathBuf::from("/home/a/.goat2");
    let hidden = |path: &str, ino| HiddenPath {
        path: path.into(),
        dev: 1,
        ino,
    };
    FencePlan {
        mounts: vec![
            FenceMount::Cover { path: data.clone() },
            FenceMount::Hide {
                path: "/run/bus".into(),
                kind: HiddenKind::File,
            },
            FenceMount::Show {
                path: data.join("worktrees"),
                read_only: false,
                create: true,
            },
            FenceMount::Protect {
                path: "/home/a/apps".into(),
            },
        ],
        hidden: vec![hidden("/home/a/.goat2", 10), hidden("/run/bus", 11)],
        aliases: Vec::new(),
        denied: Vec::new(),
        denied_loopback_ports: Vec::new(),
        host_program: "/opt/goat/goat2-host".into(),
        startup: Vec::new(),
        missing_parents: Vec::new(),
        denied_prefixes: Vec::new(),
    }
}

/// Run with the files that exist at other names, by inode. Returns the added covers.
fn covered(
    mountinfo: &[u8],
    needed: &[&str],
    files: &[(&str, u64)],
) -> Result<Vec<(String, HiddenKind)>, String> {
    let files: BTreeMap<&Path, u64> = [("/home/a/.goat2", 10), ("/run/bus", 11)]
        .iter()
        .chain(files)
        .map(|(path, ino)| (Path::new(*path), *ino))
        .collect();
    let needed: Vec<PathBuf> = needed.iter().map(PathBuf::from).collect();
    let mut plan = plan();
    let before = plan.mounts.len();
    let known = plan.hidden.len();
    add_second_names(&mut plan, mountinfo, &needed, |path| {
        if path.starts_with("/secret-to-us") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(files.get(path).map(|ino| Entry {
            id: (1, *ino),
            kind: if *ino == 11 {
                HiddenKind::File
            } else {
                HiddenKind::Folder
            },
        }))
    })
    .map_err(|refusal| {
        assert_eq!(refusal.reason, FenceUnavailable::SecondMount);
        refusal.detail
    })?;
    let added: Vec<(String, HiddenKind)> = plan.mounts[before..]
        .iter()
        .map(|step| match step {
            FenceMount::Hide { path, kind } => (path.display().to_string(), *kind),
            other => panic!("{other:?}"),
        })
        .collect();
    // The launcher checks each of them while it mounts and afterwards.
    let hidden: Vec<String> = (plan.hidden[known..].iter())
        .map(|hidden| hidden.path.display().to_string())
        .collect();
    assert!(added.iter().map(|(path, _)| path).eq(&hidden));
    Ok(added)
}

#[test]
fn mount_lines_are_read_as_bytes_with_their_escapes() {
    let line = b"36 35 98:0 /a\\040b /mnt/x\\011y\\012z\\134\xff rw - fuse.x src opts";
    let mount = Mount::parse(line).unwrap();
    assert_eq!(mount.device, b"98:0");
    assert_eq!(mount.root, Path::new("/a b"));
    assert_eq!(
        std::os::unix::ffi::OsStrExt::as_bytes(mount.point.as_os_str()),
        b"/mnt/x\ty\nz\\\xff"
    );
    // A namespace kept alive by a mount has a root that is no path.
    let line = b"90 21 0:4 net:[4026532] /run/netns/x rw shared:3 - nsfs nsfs rw";
    assert!(Mount::parse(line).is_some());
    for bad in [
        &b""[..],
        b"36 35 98:0 /",
        b"36 35 98:0 / mnt rw - ext4 x rw",
        b"36 35 98:0 / /mnt rw shared:1 ext4 x rw",
        b"36 35 98 / /mnt rw - ext4 x rw",
        b"36 35 98:0 / /mnt\\04 rw - ext4 x rw",
        b"36 35 98:0 / /mnt\\999 rw - ext4 x rw",
        b"36 35 98:0 / /mnt\\400 rw - ext4 x rw",
    ] {
        assert!(
            Mount::parse(bad).is_none(),
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
}

/// Mounts, files at other names with their inodes, and the covers to expect.
type Case<'a> = (
    &'a [(&'a str, &'a str, &'a str)],
    &'a [(&'a str, u64)],
    &'a [(&'a str, HiddenKind)],
);

#[test]
fn every_other_name_of_a_hidden_path_is_covered() {
    use HiddenKind::{File, Folder};
    let cases: [Case; 9] = [
        (&[], &[], &[]),
        // The whole disk a second time.
        (
            &[("8:1", "/", "/disk")],
            &[("/disk/home/a/.goat2", 10), ("/disk/run/bus", 11)],
            &[("/disk/run/bus", File), ("/disk/home/a/.goat2", Folder)],
        ),
        // A folder above the data folder.
        (
            &[("8:1", "/home", "/data/my\\040home")],
            &[("/data/my home/a/.goat2", 10)],
            &[("/data/my home/a/.goat2", Folder)],
        ),
        // The data folder and the socket themselves.
        (
            &[
                ("8:1", "/home/a/.goat2", "/goat"),
                ("8:1", "/run/bus", "/bus"),
            ],
            &[("/goat", 10), ("/bus", 11)],
            &[("/bus", File), ("/goat", Folder)],
        ),
        // A hidden folder in the data folder, and a visible one, which stays visible.
        (
            &[
                ("8:1", "/home/a/.goat2/claude-home", "/claude"),
                ("8:1", "/home/a/.goat2/worktrees", "/work"),
            ],
            &[
                ("/claude", 12),
                ("/home/a/.goat2/claude-home", 12),
                ("/work", 13),
                ("/home/a/.goat2/worktrees", 13),
            ],
            &[("/claude", Folder)],
        ),
        // Read-only folders could be written to at a second place.
        (
            &[
                ("8:1", "/home/a/apps/goat", "/apps"),
                ("8:1", "/home/a/apps", "/home/a/apps"),
            ],
            &[
                ("/apps", 14),
                ("/home/a/apps/goat", 14),
                ("/home/a/apps", 15),
            ],
            &[("/apps", Folder)],
        ),
        // The home folder is a disk of its own, with a Btrfs subvolume as its root.
        (
            &[("0:30", "/@home", "/home"), ("0:30", "/", "/btrfs")],
            &[("/btrfs/@home/a/.goat2", 10)],
            &[("/btrfs/@home/a/.goat2", Folder)],
        ),
        // A disk mounted in a hidden folder.
        (
            &[
                ("8:9", "/", "/home/a/.goat2/claude-home"),
                ("8:9", "/", "/claude"),
            ],
            &[("/claude", 12), ("/home/a/.goat2/claude-home", 12)],
            &[("/claude", Folder)],
        ),
        // Another disk, a name that something else covers, and one that shows other files.
        (
            &[
                ("8:2", "/", "/other"),
                ("8:1", "/", "/gone"),
                ("8:1", "/", "/covered"),
            ],
            &[("/other/home/a/.goat2", 10), ("/covered/home/a/.goat2", 99)],
            &[],
        ),
    ];
    for (lines, files, expected) in cases {
        let expected: Vec<(String, HiddenKind)> = (expected.iter())
            .map(|(path, kind)| ((*path).to_owned(), *kind))
            .collect();
        assert_eq!(
            covered(&table(lines), &[], files),
            Ok(expected),
            "{lines:?}"
        );
    }
}

#[test]
fn a_name_that_cannot_be_judged_or_covered_refuses() {
    let mut unreadable = table(&[]);
    unreadable.extend(b"nonsense\n");
    assert!(covered(&unreadable, &[], &[]).is_err());
    assert!(covered(b"", &[], &[]).is_err());

    let locked = table(&[("8:1", "/", "/secret-to-us")]);
    let detail = covered(&locked, &[], &[]).unwrap_err();
    assert!(detail.contains("/secret-to-us/home/a/.goat2"), "{detail}");

    // The session works below the second name.
    let second = table(&[("8:1", "/", "/disk")]);
    let files = [("/disk/home/a/.goat2", 10)];
    let inside = ["/elsewhere", "/disk/home/a/.goat2/worktrees/w1"];
    assert!(covered(&second, &inside, &files).is_err());
    assert!(covered(&second, &["/disk/home/a/code"], &files).is_ok());
}
