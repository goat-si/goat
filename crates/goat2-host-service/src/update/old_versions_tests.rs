//! Real programs run from the folders, so that Windows itself says what is in use.

use super::*;
use crate::service::windows_stable::point;
use crate::update::activation::{KEEP_NEWEST, Protected, collect_garbage};
use std::time::{Duration, SystemTime};

fn age(path: &Path, by: Duration) {
    // FILE_GENERIC_READ and FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS for a folder.
    let mut options = fs::OpenOptions::new();
    options.access_mode(0x0012_0189).custom_flags(0x0200_0000);
    let folder = options.open(path).unwrap();
    folder.set_modified(SystemTime::now() - by).unwrap();
}

#[test]
fn gc_on_windows_removes_whole_folders_and_none_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let versions = prefix.join("versions");
    let add = |v: &str, hours: u64| {
        let bin = versions.join(v).join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(std::env::var_os("ComSpec").unwrap(), bin.join("tool.exe")).unwrap();
        fs::write(versions.join(v).join("a-file"), v).unwrap();
        age(&versions.join(v), Duration::from_secs(3600 * hours));
    };
    let is_whole = |v: &str| {
        let dir = versions.join(v);
        dir.join("a-file").is_file() && dir.join("bin/tool.exe").is_file()
    };
    // Waits for input until it is killed or this test ends.
    let run_from = |dir: &Path| {
        std::process::Command::new(dir.join("bin/tool.exe"))
            .args(["/d", "/q"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    for (i, v) in (0..).zip(["v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8", "v9"]) {
        add(v, 20 - i);
    }
    // v1 and v9: junctions; v2: a launcher; v3 runs; v4 holds a link; v5 runs through a junction that moved on.
    let (current, bin) = (prefix.join("current"), prefix.join("bin"));
    fs::create_dir(&current).unwrap();
    fs::create_dir(&bin).unwrap();
    let (unit, outside) = (current.join("unit"), prefix.join("outside"));
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "").unwrap();
    point(&versions.join("v4/link"), &outside).unwrap();
    age(&versions.join("v4"), Duration::from_secs(3600 * 17));
    point(&current.join("other"), &versions.join("v1")).unwrap();
    point(&unit, &versions.join("v5")).unwrap();
    let shim = format!("@\"{}\\goat2.exe\" %*", versions.join("v2").display());
    fs::write(bin.join("goat2.cmd"), shim).unwrap();
    let mut children = vec![run_from(&versions.join("v3")), run_from(&unit)];
    point(&unit, &versions.join("v9")).unwrap();
    let clean = || {
        let protected = Protected {
            versions: named_now(&versions).unwrap(),
        };
        assert_eq!(Vec::from_iter(&protected.versions), ["v1", "v2", "v9"]);
        let removed = collect_garbage(&versions, &protected, KEEP_NEWEST, SystemTime::now());
        let names = removed
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy());
        let mut names: Vec<String> = names.map(String::from).collect();
        names.sort();
        names
    };
    assert_eq!(clean(), ["v4", "v6"]);
    assert!(outside.join("file").is_file(), "a link is not followed");
    for v in ["v1", "v2", "v3", "v5", "v7", "v8", "v9"] {
        assert!(is_whole(v), "{v}");
    }

    // A program starts, or a service is pointed at it, between the first look and the rename.
    add("v4", 17);
    let kept = remove_unused_with(&versions.join("v4"), || {
        children.push(run_from(&versions.join("v4")));
    });
    assert_eq!((kept, is_whole("v4")), (ControlFlow::Continue(false), true));
    add("v6", 15);
    let kept = remove_unused_with(&versions.join("v6"), || {
        point(&unit, &versions.join("v6")).unwrap();
    });
    assert_eq!((kept, is_whole("v6")), (ControlFlow::Continue(false), true));
    point(&unit, &versions.join("v9")).unwrap();

    // The cleanup was stopped part way. One in use gets its name back, unless files may be missing already.
    for (v, left) in [
        ("v3", ".removing.v3"),
        ("v5", ".deleting.v5"),
        ("v6", ".removing.v6"),
    ] {
        fs::rename(versions.join(v), versions.join(left)).unwrap();
    }
    fs::remove_file(versions.join(".deleting.v5/a-file")).unwrap();
    assert_eq!(clean(), [".removing.v6"]);
    assert!(is_whole("v3") && is_whole("v4"));
    assert!(versions.join(".deleting.v5/bin/tool.exe").is_file());
    for child in &mut children {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert_eq!(clean(), [".deleting.v5", "v3", "v4"]);

    // A service whose version cannot be read.
    fs::write(current.join("other.txt"), "").unwrap();
    assert!(named_now(&versions).is_err());
}
