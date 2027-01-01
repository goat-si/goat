//! Real programs run from the folders, so that Windows itself says what is in use.

use super::*;
use crate::service::windows_stable::point;
use std::time::{Duration, Instant, SystemTime};

struct Install {
    prefix: tempfile::TempDir,
    versions: PathBuf,
}

impl Install {
    fn new() -> Self {
        let prefix = tempfile::tempdir().unwrap();
        for folder in ["current", "bin", "versions"] {
            fs::create_dir(prefix.path().join(folder)).unwrap();
        }
        let versions = prefix.path().join("versions");
        Self { prefix, versions }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.prefix.path().join(path)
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
        options.open(&folder).unwrap().set_modified(when).unwrap();
        folder
    }

    fn is_whole(&self, name: &str) -> bool {
        let folder = self.versions.join(name);
        folder.join("a-file").is_file() && folder.join("bin/tool.exe").is_file()
    }

    /// What a cleanup after an update removes with this scheduled task, and what the update says about it.
    fn clean_and_say(&self, task: &str) -> (String, String) {
        let tasks = Ok(vec![("\\goat2-task".to_owned(), task.to_owned())]);
        let (versions, bin) = (&self.versions, self.at("bin"));
        let (mut removed, note) = collect_old(versions, &bin, None, &[], texts(versions, tasks));
        removed.sort();
        let name = |path: &PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
        let names: Vec<_> = removed.iter().map(name).collect();
        (names.join(" "), note.unwrap_or_default())
    }

    fn clean(&self, task: &str) -> String {
        self.clean_and_say(task).0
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
    for v in ["old-a", "old-b", "old-c"] {
        it.add(v, 20);
    }
    for v in ["new-a", "new-b", "new-c"] {
        it.add(v, 1);
    }
    // old-a runs, old-b runs through a junction that moved on, and old-c holds a link.
    let (unit, outside) = (it.at("current/unit"), it.at("outside"));
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "").unwrap();
    point(&it.versions.join("old-c/link"), &outside).unwrap();
    point(&unit, &it.versions.join("old-b")).unwrap();
    let mut children = vec![run_from(&it.versions.join("old-a")), run_from(&unit)];
    point(&unit, &it.versions.join("new-c")).unwrap();
    it.add("old-c", 18);
    let (removed, note) = it.clean_and_say("");
    assert_eq!(removed, "old-c");
    assert!(
        note.starts_with("2 old versions were kept") && note.contains("tool.exe"),
        "{note}"
    );
    assert!(outside.join("file").is_file(), "a link is not followed");
    assert!(it.is_whole("old-a") && it.is_whole("old-b"));

    // A program starts, or a service is pointed at it, between the first look and the rename.
    let late = it.add("late", 17);
    let kept = remove_unused_with(&late, &[], || children.push(run_from(&late)));
    assert!(matches!(kept, Continue(Err(_))) && it.is_whole("late"));
    let named = it.add("named", 15);
    let kept = remove_unused_with(&named, &[], || point(&unit, &named).unwrap());
    assert!(matches!(kept, Continue(Err(_))) && it.is_whole("named"));
    // Its link leads nowhere until it has its name back.
    fs::rename(&named, it.versions.join(".removing.named")).unwrap();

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
    assert_eq!(it.clean("run TASK"), "free");
    assert!(start.elapsed() < Duration::from_secs(5), "never waits");
    assert!(it.is_whole("old-a") && it.is_whole("task") && it.is_whole("named"));
    assert!(it.versions.join(".deleting.old-b/bin/tool.exe").is_file());
    assert!(it.is_whole(".removing.again"));
    for child in &mut children {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    point(&unit, &it.versions.join("new-c")).unwrap();
    let rest = ".deleting.old-b .removing.again again late named old-a task";
    assert_eq!(it.clean(""), rest);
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
    let (hop, bin) = (it.at("hop"), it.at("bin"));
    point(&hop, &it.versions.join("by-hop")).unwrap();
    point(&it.at("current/unit"), &hop).unwrap();
    fs::write(bin.join("a.cmd"), "cd /d ..\\VERSIONS\\By-Case").unwrap();
    fs::write(bin.join("b.bat"), "set V=by-variable").unwrap();
    let wide = "..\\versions\\by-utf16"
        .encode_utf16()
        .flat_map(u16::to_le_bytes);
    fs::write(bin.join("c.ps1"), wide.collect::<Vec<_>>()).unwrap();
    fs::write(bin.join("README"), "versions\\ and 50% of it").unwrap();
    let program = "idle-10 ".repeat(MAX_TEXT as usize / 8 + 1);
    fs::write(bin.join("program.exe"), program).unwrap();
    let task = "<WorkingDirectory>X:/p/versions/BY-TASK</WorkingDirectory>";
    let first: Vec<String> = (0..10).map(|i| format!("idle-{i:02}")).collect();
    assert_eq!(it.clean_and_say(task), (first.join(" "), String::new()));
    assert_eq!(it.clean(task), "idle-10 idle-11");
    assert!(named.iter().all(|v| it.is_whole(v)));

    // What cannot be told keeps everything, and the update says what it was.
    it.add("idle", 50);
    let says = |task: &str, culprit: &str| {
        let (removed, note) = it.clean_and_say(task);
        assert!(removed.is_empty() && note.contains(culprit), "{note}");
    };
    says("X:\\versions\\BY-VAR~1\\goat2", "\\goat2-task");
    let launcher = bin.join("d.CMD");
    fs::write(&launcher, "..\\versions\\%V%\\goat2").unwrap();
    says("", launcher.to_str().unwrap());
    fs::write(&launcher, "%~dp0..\\versions\\by-case\\goat2 %~1").unwrap();
    fs::remove_dir(&hop).unwrap();
    says("", it.at("current").join("unit").to_str().unwrap());
    fs::remove_dir(it.at("current/unit")).unwrap();
    assert!(it.clean(task).contains("idle"));
}
