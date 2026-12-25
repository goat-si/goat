//! Caches as `ldconfig` writes them.

use std::path::{Path, PathBuf};

use super::*;

/// The current form, with a name and a path in each entry.
pub(in super::super) fn bytes_of(entries: &[(&str, &str)]) -> Vec<u8> {
    let texts = 48 + entries.len() * 24;
    let (mut list, mut strings) = (Vec::new(), Vec::new());
    for (name, path) in entries {
        let name_at = (texts + strings.len()) as u32;
        strings.extend(name.bytes().chain([0]));
        let path_at = (texts + strings.len()) as u32;
        strings.extend(path.bytes().chain([0]));
        for word in [0x303u32, name_at, path_at, 0, 0, 0] {
            list.extend(word.to_le_bytes());
        }
    }
    let mut out = CURRENT.to_vec();
    out.extend((entries.len() as u32).to_le_bytes());
    out.extend((strings.len() as u32).to_le_bytes());
    out.resize(48, 0);
    out.extend(list);
    out.extend(strings);
    out
}

#[test]
fn every_file_of_a_name_is_found_in_both_forms() {
    let current = bytes_of(&[
        ("libz.so.1", "/home/a/lib/libz.so.1"),
        ("libz.so.1", "/lib/libz.so.1"),
        ("libm.so.6", "/lib/libm.so.6"),
    ]);
    // One entry of the older form, and then up to the next multiple of eight.
    let mut both = OLD.to_vec();
    both.resize(12, 0);
    both.extend(1u32.to_le_bytes());
    both.resize(32, 0);
    both.extend(&current);
    for bytes in [current, both] {
        let cached = parse(&bytes).unwrap();
        let named = |name: &str| cached.named(Path::new(name)).to_vec();
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            named("libz.so.1"),
            paths(&["/home/a/lib/libz.so.1", "/lib/libz.so.1"])
        );
        assert_eq!(named("libm.so.6"), paths(&["/lib/libm.so.6"]));
        assert!(named("libnone.so").is_empty());
        let folders: Vec<_> = cached.folders.iter().cloned().collect();
        assert_eq!(folders, paths(&["/home/a/lib", "/lib"]));
    }
}

/// Whatever is in it, a cache gives an answer or none, and one that is cut off gives none.
#[test]
fn a_broken_cache_is_an_error_and_never_a_panic() {
    let whole = bytes_of(&[("liba.so", "/a/liba.so"), ("libb.so", "/b/libb.so")]);
    for end in 0..whole.len() {
        assert!(parse(&whole[..end]).is_none(), "{end}");
    }
    for at in 0..whole.len() {
        for value in [0, 1, 0x7f, 0xff] {
            let mut changed = whole.clone();
            changed[at] = value;
            let _ = parse(&changed);
            let end = (at + 4).min(changed.len());
            changed[at..end].fill(value);
            let _ = parse(&changed);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cache");
    // musl has none.
    assert!(Cache::at(&file).read().unwrap().folders.is_empty());
    std::fs::write(&file, "text").unwrap();
    assert!(Cache::at(&file).read().is_err());
}

#[test]
fn a_new_cache_counts_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cache");
    let cache = Cache::at(&file);
    for path in ["/a/liba.so", "/b/liba.so"] {
        std::fs::write(&file, bytes_of(&[("liba.so", path)])).unwrap();
        let cached = cache.read().unwrap();
        assert_eq!(cached.named(Path::new("liba.so")), [PathBuf::from(path)]);
    }
}

/// The one of this machine, compared with what `ldconfig` says about it.
#[cfg(target_os = "linux")]
#[test]
fn the_cache_of_this_machine_is_read_like_ldconfig_does() {
    let printed = ["/sbin/ldconfig", "/usr/sbin/ldconfig", "/usr/bin/ldconfig"]
        .iter()
        .find_map(|program| std::process::Command::new(program).arg("-p").output().ok())
        .filter(|output| output.status.success());
    let Some(printed) = printed else {
        eprintln!("skipped: no ldconfig with a cache here");
        return;
    };
    let cached = Cache::at("/etc/ld.so.cache").read().unwrap();
    let text = String::from_utf8(printed.stdout).unwrap();
    let mut count = 0;
    for line in text.lines() {
        let Some((name, path)) = line.split_once(" => ") else {
            continue;
        };
        let name = name.trim().split(" (").next().unwrap();
        count += 1;
        let found = cached.named(Path::new(name));
        assert!(found.contains(&PathBuf::from(path)), "{line}: {found:?}");
    }
    assert!(count > 0, "{text}");
}
