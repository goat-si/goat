//! Real programs run from the folders, so that Windows itself says what is in use.

use super::*;
use crate::service::windows_stable::point;
use crate::update::activation::{KEEP_NEWEST, Protected, collect_garbage};
use std::time::{Duration, Instant, SystemTime};

struct Install {
    _dir: tempfile::TempDir,
    prefix: PathBuf,
    versions: PathBuf,
}

impl Install {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        for folder in ["current", "bin", "versions"] {
            fs::create_dir_all(prefix.join(folder)).unwrap();
        }
        let versions = prefix.join("versions");
        Self {
            _dir: dir,
            prefix,
            versions,
        }
    }

    fn add(&self, name: &str, hours: u64) -> PathBuf {
        let folder = self.versions.join(name);
        fs::create_dir_all(folder.join("bin")).unwrap();
        let cmd = std::env::var_os("ComSpec").unwrap();
        fs::copy(cmd, folder.join("bin/tool.exe")).unwrap();
        fs::write(folder.join("a-file"), name).unwrap();
        // FILE_GENERIC_READ and FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS for a folder.
        let mut options = fs::OpenOptions::new();
        options.access_mode(0x0012_0189).custom_flags(0x0200_0000);
        let when = SystemTime::now() - Duration::from_secs(3600 * hours);
        let opened = options.open(&folder).unwrap();
        opened.set_modified(when).unwrap();
        folder
    }

    fn is_whole(&self, name: &str) -> bool {
        let folder = self.versions.join(name);
        folder.join("a-file").is_file() && folder.join("bin/tool.exe").is_file()
    }

    /// What a cleanup after an update removes, with these scheduled tasks.
    fn clean(&self, tasks: &[&str]) -> Vec<String> {
        let mut texts = texts_now(&self.versions).unwrap();
        texts.extend(tasks.iter().map(|task| (*task).to_owned()));
        let bin = self.prefix.join("bin");
        let protected = Protected::gather(&self.versions, &bin, None, &[], &texts);
        let now = SystemTime::now();
        let removed = collect_garbage(&self.versions, &protected, KEEP_NEWEST, now);
        let name = |path: &PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
        let mut names: Vec<String> = removed.iter().map(name).collect();
        names.sort();
        names
    }
}

/// Waits for input until it is killed or the test ends.
fn run_from(folder: &Path) -> std::process::Child {
    std::process::Command::new(folder.join("bin/tool.exe"))
        .args(["/d", "/q"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_folder_in_use_stays_whole_and_an_interrupted_cleanup_goes_on() {
    let it = Install::new();
    for (hours, v) in [
        (20, "old-a"),
        (19, "old-b"),
        (18, "old-c"),
        (3, "new-a"),
        (2, "new-b"),
        (1, "new-c"),
    ] {
        it.add(v, hours);
    }
    // old-a runs, old-b runs through a junction that moved on, and old-c holds a link.
    let (unit, outside) = (it.prefix.join("current/unit"), it.prefix.join("outside"));
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "").unwrap();
    point(&it.versions.join("old-c/link"), &outside).unwrap();
    point(&unit, &it.versions.join("old-b")).unwrap();
    let mut children = vec![run_from(&it.versions.join("old-a")), run_from(&unit)];
    point(&unit, &it.versions.join("new-c")).unwrap();
    it.add("old-c", 18);
    assert_eq!(it.clean(&[]), ["old-c"]);
    assert!(outside.join("file").is_file(), "a link is not followed");
    assert!(it.is_whole("old-a") && it.is_whole("old-b"));

    // A program starts, or a service is pointed at it, between the first look and the rename.
    let late = it.add("late", 17);
    let kept = remove_unused_with(&late, &[], || children.push(run_from(&late)));
    assert_eq!((kept, it.is_whole("late")), (Continue(false), true));
    let named = it.add("named", 15);
    let kept = remove_unused_with(&named, &[], || point(&unit, &named).unwrap());
    assert_eq!((kept, it.is_whole("named")), (Continue(false), true));

    // Stopped part way. One in use or named gets its name back, unless files may be missing already.
    let left = |v: &str, to: &str| {
        fs::rename(it.versions.join(v), it.versions.join(format!("{to}{v}"))).unwrap();
    };
    left("old-a", SET_ASIDE);
    left("old-b", DELETING);
    fs::remove_file(it.versions.join(".deleting.old-b/a-file")).unwrap();
    it.add("again", 16);
    left("again", SET_ASIDE);
    children.push(run_from(&it.versions.join(".removing.again")));
    it.add("again", 16);
    it.add("task", 14);
    left("task", SET_ASIDE);
    it.add("free", 13);
    left("free", SET_ASIDE);
    let start = Instant::now();
    // "again" waits for the copy that still has its place.
    assert_eq!(it.clean(&["run TASK"]), [".removing.free"]);
    assert!(start.elapsed() < Duration::from_secs(5), "never waits");
    assert!(it.is_whole("old-a") && it.is_whole("task") && it.is_whole("named"));
    assert!(it.versions.join(".deleting.old-b/bin/tool.exe").is_file());
    assert!(it.is_whole(".removing.again"));
    for child in &mut children {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    point(&unit, &it.versions.join("new-c")).unwrap();
    let rest = [
        ".deleting.old-b",
        ".removing.again",
        "again",
        "late",
        "named",
        "old-a",
        "task",
    ];
    assert_eq!(it.clean(&[]), rest);
}

#[test]
fn a_version_named_in_any_spelling_stays_and_ten_go_at_a_time() {
    let it = Install::new();
    let named = ["by-hop", "by-case", "by-variable", "by-utf16", "by-task"];
    for (i, v) in (0..).zip(named) {
        it.add(v, 90 - i);
    }
    for i in 0..15 {
        it.add(&format!("idle-{i:02}"), 50 - i);
    }
    let (hop, bin) = (it.prefix.join("hop"), it.prefix.join("bin"));
    point(&hop, &it.versions.join("by-hop")).unwrap();
    point(&it.prefix.join("current/unit"), &hop).unwrap();
    fs::write(bin.join("a.cmd"), "cd /d ..\\VERSIONS\\By-Case").unwrap();
    fs::write(bin.join("b.bat"), "set V=by-variable").unwrap();
    let wide = "..\\versions\\by-utf16"
        .encode_utf16()
        .flat_map(u16::to_le_bytes);
    fs::write(bin.join("c.ps1"), wide.collect::<Vec<_>>()).unwrap();
    let tasks = ["<WorkingDirectory>X:/p/versions/BY-TASK</WorkingDirectory>"];
    let first: Vec<String> = (0..10).map(|i| format!("idle-{i:02}")).collect();
    assert_eq!(it.clean(&tasks), first, "the oldest");
    assert_eq!(it.clean(&tasks), ["idle-10", "idle-11"]);
    assert!(named.iter().all(|v| it.is_whole(v)));

    // What cannot be told keeps everything.
    for text in [
        "X:\\versions\\BY-VAR~1\\goat2.exe",
        "..\\versions\\%V%\\goat2.exe",
    ] {
        fs::write(bin.join("d.cmd"), text).unwrap();
        assert!(texts_now(&it.versions).is_err(), "{text}");
    }
    fs::write(
        bin.join("d.cmd"),
        "\"%~dp0..\\versions\\by-case\\goat2.exe\" %~1",
    )
    .unwrap();
    assert!(texts_now(&it.versions).is_ok());
    fs::remove_dir(&hop).unwrap();
    assert!(texts_now(&it.versions).is_err(), "a junction to nothing");
}
