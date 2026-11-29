//! Files module tests (Linux path here; the watcher seam keeps macOS/Windows behind `notify`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "linux")]
use std::time::Duration;

use goat2_contracts::{WorkspaceEntry, WorkspaceEntryKind};

use super::*;

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .is_ok_and(|o| o.status.success())
}

fn has_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn service() -> Arc<FilesService> {
    FilesService::new(NotifyBackend::factory())
}

/// Changes arriving within `quiet` of each other, for at most `limit` (a gone folder repeats its
/// Missing notice every LOST_RETRY, so a plain drain would never end).
#[cfg(target_os = "linux")]
async fn drain(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Change>,
    quiet: Duration,
    limit: Duration,
) -> Vec<Change> {
    let end = tokio::time::Instant::now() + limit;
    let mut seen = Vec::new();
    while tokio::time::Instant::now() < end {
        match tokio::time::timeout(quiet, rx.recv()).await {
            Ok(Some(change)) => seen.push(change),
            _ => break,
        }
    }
    seen
}

/// The next change that is not a Missing notice.
#[cfg(target_os = "linux")]
async fn next_listing(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Change>) -> Change {
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, rx.recv())
            .await
            .expect("a change within 5 s")
            .expect("open")
        {
            Change::Missing(_) => continue,
            change => return change,
        }
    }
}

fn names(entries: &[WorkspaceEntry]) -> Vec<(String, WorkspaceEntryKind, bool)> {
    entries
        .iter()
        .map(|e| (e.path.clone(), e.kind, e.ignored == Some(true)))
        .collect()
}

#[cfg(unix)]
#[test]
fn lists_one_level_like_v1_with_links_checked_and_git_hidden() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("w");
    write(&root.join("b.txt"), "b");
    write(&root.join("a/inner.txt"), "i");
    write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
    write(&dir.path().join("outside.txt"), "o");
    symlink(root.join("b.txt"), root.join("link-file")).unwrap();
    symlink(root.join("a"), root.join("link-dir")).unwrap();
    symlink(dir.path().join("outside.txt"), root.join("link-out")).unwrap();
    symlink(root.join(".git"), root.join("link-git")).unwrap();
    symlink(root.join("missing"), root.join("link-broken")).unwrap();
    // A link back up to the root would let "Expand all folders" loop.
    symlink(&root, root.join("a/loop")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap();
    let top = svc.list(cwd, "").unwrap();
    assert!(!top.truncated);
    assert_eq!(
        names(&top.entries),
        vec![
            ("a".into(), WorkspaceEntryKind::Directory, false),
            ("b.txt".into(), WorkspaceEntryKind::File, false),
            ("link-dir".into(), WorkspaceEntryKind::Directory, false),
            ("link-file".into(), WorkspaceEntryKind::File, false),
        ]
    );
    let inner = svc.list(cwd, "a").unwrap();
    assert_eq!(
        names(&inner.entries),
        vec![("a/inner.txt".into(), WorkspaceEntryKind::File, false)]
    );
    // Through a link the folder still lists (paths keep the name it was reached by).
    let through = svc.list(cwd, "link-dir").unwrap();
    assert_eq!(through.entries[0].path, "link-dir/inner.txt");
    // Refused: .git, leaving the root, a missing folder.
    for bad in [".git", "link-git", "../", "a/../../x"] {
        assert_eq!(
            svc.list(cwd, bad).unwrap_err().reason(),
            "directory_list_failed",
            "{bad}"
        );
    }
    let missing = svc.list(cwd, "nope").unwrap_err();
    assert_eq!(
        missing.to_command_error().code,
        goat2_contracts::AgentSurfaceErrorCode::NotFound
    );
}

/// v1's own call (`WorkspaceEntries.ts:565-577`): which of `paths` git reports as ignored.
fn check_ignore(
    root: &Path,
    git_root: &str,
    prefix: &str,
    paths: &[String],
) -> Option<Vec<String>> {
    use std::io::Write;
    let mut child = Command::new("git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "check-ignore",
            "-z",
            "--stdin",
        ])
        .current_dir(root.join(git_root))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let input: String = paths
        .iter()
        .map(|p| format!("./{}\0", &p[prefix.len()..]))
        .collect();
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    Some(
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| format!("{prefix}{}", s.trim_start_matches("./")))
            .collect(),
    )
}

/// PRD done criterion 4: ignore labels equal GOAT v1's (git check-ignore) on every listed path.
#[cfg(unix)]
#[test]
fn ignore_labels_equal_git_check_ignore_on_every_listed_path() {
    if !has_git() {
        eprintln!("skipped: git is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    assert!(git(&root, &["init", "-q"]));
    write(
        &root.join(".gitignore"),
        "# build\n/target\nnode_modules/\n*.log\n!keep.log\nbuild/\ndocs/**/*.tmp\n\\#hash\n  \nvendor/*\n!vendor/keep/\nonly-dir/\n",
    );
    write(&root.join(".git/info/exclude"), "secret.env\n");
    write(&root.join("src/main.rs"), "fn main(){}");
    write(&root.join("src/debug.log"), "x");
    write(&root.join("src/keep.log"), "x");
    write(
        &root.join("src/.gitignore"),
        "generated/\n!important.log\n/local-only\n",
    );
    write(&root.join("src/important.log"), "x");
    write(&root.join("src/generated/out.rs"), "x");
    write(&root.join("src/local-only"), "x");
    write(&root.join("src/deep/local-only"), "x");
    write(&root.join("target/debug/app"), "x");
    write(&root.join("node_modules/pkg/index.js"), "x");
    write(
        &root.join("build/tracked.txt"),
        "tracked under an ignored folder",
    );
    write(&root.join("build/untracked.txt"), "x");
    write(&root.join("docs/a/b/c.tmp"), "x");
    write(&root.join("docs/a/b/c.md"), "x");
    write(&root.join("docs/x.tmp"), "x");
    write(&root.join("#hash"), "x");
    write(&root.join("vendor/drop/x.go"), "x");
    write(&root.join("vendor/keep/x.go"), "x");
    write(&root.join("vendor/file.go"), "x");
    write(&root.join("secret.env"), "x");
    write(&root.join("tracked.log"), "tracked though *.log");
    write(&root.join("Mixed.LOG"), "case differs");
    write(
        &root.join("only-dir"),
        "a file named like a folder-only pattern",
    );
    // A nested clone (not linked by the outer index) and a real submodule.
    let nested = root.join("nested-clone");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(git(&nested, &["init", "-q"]));
    write(&nested.join(".gitignore"), "inner.out\n");
    write(&nested.join("inner.out"), "x");
    write(&nested.join("a.log"), "x");
    let upstream = dir.path().join("upstream");
    std::fs::create_dir_all(&upstream).unwrap();
    assert!(git(&upstream, &["init", "-q"]));
    write(&upstream.join(".gitignore"), "*.cache\n");
    write(&upstream.join("lib.rs"), "x");
    assert!(git(&upstream, &["add", "-A"]));
    assert!(git(&upstream, &["commit", "-qm", "u"]));
    assert!(git(
        &root,
        &["submodule", "add", "-q", upstream.to_str().unwrap(), "sub"]
    ));
    write(&root.join("sub/x.cache"), "x");
    write(&root.join("sub/y.log"), "x");
    assert!(git(
        &root,
        &["add", "-f", "build/tracked.txt", "tracked.log"]
    ));
    assert!(git(&root, &["add", "src/main.rs", ".gitignore"]));
    assert!(git(&root, &["commit", "-qm", "c"]));

    let svc = service();
    let cwd = root.to_str().unwrap();
    let mut compared = 0;
    let mut ignored_seen = 0;
    let mut stack = vec![String::new()];
    while let Some(folder) = stack.pop() {
        let listing = svc.list(cwd, &folder).unwrap();
        let paths: Vec<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
        // v1 switched to the submodule's own repository for paths inside it.
        let (git_root, prefix) = if folder == "sub" || folder.starts_with("sub/") {
            ("sub", "sub/")
        } else {
            ("", "")
        };
        let expected = check_ignore(&root, git_root, prefix, &paths).expect("git check-ignore ran");
        for entry in &listing.entries {
            let want = expected.contains(&entry.path);
            assert_eq!(
                entry.ignored == Some(true),
                want,
                "{} (folder {folder:?})",
                entry.path
            );
            compared += 1;
            ignored_seen += usize::from(want);
            if entry.kind == WorkspaceEntryKind::Directory {
                stack.push(entry.path.clone());
            }
        }
    }
    eprintln!("parity: compared {compared} paths, {ignored_seen} ignored");
    assert!(compared >= 40, "compared {compared} paths");
    assert!(ignored_seen >= 15, "only {ignored_seen} ignored paths");
}

#[test]
fn index_reader_handles_versions_two_to_four() {
    if !has_git() {
        return;
    }
    for version in ["2", "3", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(git(root, &["init", "-q"]));
        for path in [
            "a.txt",
            "dir/b.txt",
            "dir/sub/c.txt",
            "dir-x/d.txt",
            "zz/longer/name/e.txt",
        ] {
            write(&root.join(path), "x");
        }
        assert!(git(root, &["add", "-A"]));
        assert!(git(root, &["update-index", "--index-version", version]));
        let repo = ignore_rules::Repo::discover(root).unwrap();
        let data = std::fs::read(repo.git_dir.join("index")).unwrap();
        let index = ignore_rules::Index::parse(&data, 20).unwrap_or_else(|| panic!("v{version}"));
        for tracked in [
            "a.txt",
            "dir",
            "dir/sub",
            "dir/sub/c.txt",
            "dir-x",
            "zz/longer",
        ] {
            assert!(index.tracks(tracked), "v{version} {tracked}");
        }
        for untracked in ["b.txt", "di", "dir/s", "zz/long"] {
            assert!(!index.tracks(untracked), "v{version} {untracked}");
        }
    }
}

/// A backend that records calls, for the hub's sharing rules.
#[derive(Default, Clone)]
struct Recorder(Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<watch::Sink>>>);

impl WatchBackend for Recorder {
    fn watch(&mut self, dir: &Path) -> std::io::Result<()> {
        if dir.ends_with("refuse") {
            return Err(std::io::Error::other("no"));
        }
        self.0.lock().unwrap().push(format!("+{}", dir.display()));
        Ok(())
    }
    fn unwatch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.lock().unwrap().push(format!("-{}", dir.display()));
        Ok(())
    }
}

fn recording_hub() -> (Arc<WatchHub>, Recorder) {
    let rec = Recorder::default();
    let made = rec.clone();
    let hub = WatchHub::new(Box::new(move |sink| {
        *made.1.lock().unwrap() = Some(sink);
        Ok(Box::new(made.clone()) as Box<dyn WatchBackend>)
    }));
    (hub, rec)
}

fn wanted(pairs: &[(&str, &str)]) -> HashMap<String, PathBuf> {
    pairs
        .iter()
        .map(|(r, d)| ((*r).to_owned(), PathBuf::from(d)))
        .collect()
}

/// A recording backend that, like notify's FSEvents one, loses events whenever its set changes.
#[derive(Default, Clone)]
struct LossyRecorder(Recorder);

impl WatchBackend for LossyRecorder {
    fn watch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.watch(dir)
    }
    fn unwatch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.unwatch(dir)
    }
    fn loses_events_on_change(&self) -> bool {
        true
    }
}

/// Owner (R-E, macOS): a backend restart after a watch-set change is not event loss to report as
/// Overflow; every subscriber is told to reread exactly its open folders, on every OS.
#[test]
fn a_lossy_restart_rereads_exactly_the_open_folders_of_each_tab() {
    let rec = LossyRecorder::default();
    let made = rec.clone();
    let hub = WatchHub::new(Box::new(move |sink| {
        *(made.0).1.lock().unwrap() = Some(sink);
        Ok(Box::new(made.clone()) as Box<dyn WatchBackend>)
    }));
    let (mut a, mut a_rx) = hub.subscribe();
    let (mut b, mut b_rx) = hub.subscribe();
    let (_, failed) = a.set(wanted(&[("", "/r"), ("src", "/r/src"), ("x", "/r/refuse")]));
    assert_eq!(failed, vec!["x".to_owned()]);
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()]),
        "a folder that could not be watched is not reread"
    );
    b.set(wanted(&[("lib", "/r/lib")]));
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()])
    );
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["lib".into()]));
    // Unchanged set: no restart, nothing to reread.
    a.set(wanted(&[("", "/r"), ("src", "/r/src")]));
    assert!(a_rx.try_recv().is_err() && b_rx.try_recv().is_err());
    // A real loss the backend reports is still Overflow.
    let sink = (rec.0).1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Overflow);
    assert_eq!(a_rx.try_recv().unwrap(), Change::Overflow);
    assert_eq!(b_rx.try_recv().unwrap(), Change::Overflow);
}

#[test]
fn one_os_watch_per_open_folder_shared_by_tabs_and_none_when_closed() {
    let (hub, rec) = recording_hub();
    assert_eq!(hub.watch_count(), 0, "nothing is watched before a tab asks");
    let (mut a, mut a_rx) = hub.subscribe();
    let (mut b, mut b_rx) = hub.subscribe();
    assert!(
        rec.1.lock().unwrap().is_none(),
        "no OS watcher before the first folder"
    );
    let (added, failed) = a.set(wanted(&[("", "/r"), ("src", "/r/src"), ("x", "/r/refuse")]));
    assert_eq!(
        (added, failed),
        (vec!["".to_owned(), "src".to_owned()], vec!["x".to_owned()])
    );
    let (added, _) = b.set(wanted(&[("src", "/r/src")]));
    assert_eq!(added, vec!["src".to_owned()]);
    assert_eq!(hub.watch_count(), 2);
    assert_eq!(
        rec.0
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with('+'))
            .count(),
        2
    );

    let sink = rec.1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/new.rs")],
        listing: true,
    });
    assert_eq!(a_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    // A file's content changing is not a listing change; its .gitignore neighbour is.
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/new.rs")],
        listing: false,
    });
    assert!(a_rx.try_recv().is_err());
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/.gitignore")],
        listing: false,
    });
    // An ignore file changes labels in every open folder below it.
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()])
    );
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    assert!(b_rx.try_recv().is_err());
    // Unwatched folders say nothing.
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/other/f")],
        listing: true,
    });
    assert!(a_rx.try_recv().is_err());

    // Closing a folder in one tab keeps the watch the other tab still needs.
    a.set(wanted(&[("", "/r")]));
    assert_eq!(hub.watch_count(), 2);
    drop(b);
    assert_eq!(hub.watch_count(), 1);
    drop(a);
    assert_eq!(hub.watch_count(), 0);
    let calls = rec.0.lock().unwrap().clone();
    assert!(
        calls.contains(&"-/r/src".to_owned()) && calls.contains(&"-/r".to_owned()),
        "{calls:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_platform_watcher_reports_changes_in_open_folders_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src/closed")).unwrap();
    let svc = service();
    assert_eq!(svc.hub.watch_count(), 0);
    let cwd = root.to_str().unwrap().to_owned();
    let (resolved, failed) = svc.resolve_watch(&cwd, &["".into(), "src".into(), "gone".into()]);
    assert_eq!(failed, vec!["gone".to_owned()]);
    let (mut sub, mut rx) = svc.hub.subscribe();
    let (added, refused) = sub.set(resolved);
    assert!(refused.is_empty());
    assert_eq!(added, vec!["".to_owned(), "src".to_owned()]);
    assert_eq!(svc.hub.watch_count(), 2);

    std::fs::write(root.join("src/closed/deep.txt"), "x").unwrap();
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["src".into()]),
        "only the open folder hears it"
    );
    std::fs::remove_file(root.join("src/new.rs")).unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Walks every folder of §root§ (no submodules) and checks each label against git; returns
/// (paths compared, ignored).
fn assert_parity(svc: &FilesService, root: &Path) -> (usize, usize) {
    let cwd = root.to_str().unwrap();
    let (mut compared, mut ignored) = (0, 0);
    let mut stack = vec![String::new()];
    while let Some(folder) = stack.pop() {
        let listing = svc.list(cwd, &folder).unwrap();
        let paths: Vec<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
        let expected = check_ignore(root, "", "", &paths).expect("git check-ignore ran");
        for entry in &listing.entries {
            let want = expected.contains(&entry.path);
            assert_eq!(
                entry.ignored == Some(true),
                want,
                "{} (folder {folder:?})",
                entry.path
            );
            compared += 1;
            ignored += usize::from(want);
            if entry.kind == WorkspaceEntryKind::Directory {
                stack.push(entry.path.clone());
            }
        }
    }
    (compared, ignored)
}

fn repo_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(git(dir.path(), &["init", "-q"]));
    for (path, text) in files {
        write(&dir.path().join(path), text);
    }
    dir
}

/// Review probes on 00fd75a: repo-local excludesFile, literal braces, a symlinked .gitignore.
#[cfg(unix)]
#[test]
fn parity_with_repo_excludes_literal_braces_and_symlinked_gitignore() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "a{b}.txt\n{x,y}.md\n"),
        ("a{b}.txt", "x"),
        ("ab.txt", "x"),
        ("x.md", "x"),
        ("{x,y}.md", "x"),
        ("local-excludes", "*.secret\n"),
        ("k.secret", "x"),
        ("linked/real.ignore", "*.dat\n"),
        ("linked/a.dat", "x"),
    ]);
    let root = dir.path();
    std::os::unix::fs::symlink(
        root.join("linked/real.ignore"),
        root.join("linked/.gitignore"),
    )
    .unwrap();
    assert!(git(
        root,
        &["config", "core.excludesFile", "local-excludes"]
    ));
    let svc = service();
    let (compared, ignored) = assert_parity(&svc, root);
    assert!(compared >= 9 && ignored >= 3, "{compared} {ignored}");
}

#[test]
fn parity_follows_a_changed_core_ignorecase() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "*.log\nBuild/\n"),
        ("A.LOG", "x"),
        ("build/x", "x"),
    ]);
    let svc = service();
    assert!(git(dir.path(), &["config", "core.ignorecase", "false"]));
    assert_parity(&svc, dir.path());
    assert!(git(dir.path(), &["config", "core.ignorecase", "true"]));
    let (_, ignored) = assert_parity(&svc, dir.path());
    assert!(
        ignored >= 2,
        "case-insensitive matching now ignores A.LOG and build/"
    );
}

/// Split and sparse indexes are not read here: the listing asks git, so tracked files stay unlabelled.
#[test]
fn parity_with_split_and_sparse_indexes() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "*.log\nout/\n"),
        ("kept.log", "tracked"),
        ("out/t.txt", "tracked"),
        ("b.log", "x"),
        ("cone/x.log", "x"),
    ]);
    let root = dir.path();
    assert!(git(
        root,
        &[
            "add",
            "-f",
            "kept.log",
            "out/t.txt",
            ".gitignore",
            "cone/x.log"
        ]
    ));
    assert!(git(root, &["commit", "-qm", "c"]));
    assert!(git(root, &["update-index", "--split-index"]));
    write(&root.join("new.log"), "x");
    let svc = service();
    assert_parity(&svc, root);
    let listing = svc.list(root.to_str().unwrap(), "").unwrap();
    let kept = listing
        .entries
        .iter()
        .find(|e| e.path == "kept.log")
        .unwrap();
    assert_eq!(kept.ignored, None, "tracked under a split index");
    assert!(git(root, &["update-index", "--no-split-index"]));
    if git(
        root,
        &["sparse-checkout", "set", "--cone", "--sparse-index", "out"],
    ) {
        assert_parity(&svc, root);
    }
}

#[cfg(unix)]
#[test]
fn a_root_inside_git_or_a_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("repo/.git/objects/x"), "x");
    write(&dir.path().join("repo/file.txt"), "x");
    let svc = service();
    let inside = dir.path().join("repo/.git/objects");
    assert_eq!(
        svc.list(inside.to_str().unwrap(), "").unwrap_err().reason(),
        "directory_list_failed"
    );
    let cwd = dir.path().join("repo");
    let (wanted, failed) =
        svc.resolve_watch(cwd.to_str().unwrap(), &["file.txt".into(), "".into()]);
    assert_eq!(failed, vec!["file.txt".to_owned()]);
    assert_eq!(wanted.len(), 1);
}

#[test]
fn an_ancestor_gitignore_edit_reaches_open_descendants() {
    let (hub, rec) = recording_hub();
    let (mut a, mut rx) = hub.subscribe();
    a.set(wanted(&[
        ("", "/r"),
        ("src", "/r/src"),
        ("src/deep", "/r/src/deep"),
    ]));
    let sink = rec.1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/.gitignore")],
        listing: false,
    });
    assert_eq!(
        rx.try_recv().unwrap(),
        Change::Dirs(vec!["src".into(), "src/deep".into()])
    );
}

/// Review probe on 00fd75a: a watched folder removed and made again is watched again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_recreated_folder_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    let set = || svc.resolve_watch(&cwd, &["".into(), "src".into()]).0;
    sub.set(set());
    std::fs::remove_dir(root.join("src")).unwrap();
    let seen = drain(&mut rx, Duration::from_millis(500), Duration::from_secs(2)).await;
    assert!(
        seen.iter()
            .any(|c| *c == Change::Dirs(vec!["".into(), "src".into()])
                || *c == Change::Dirs(vec!["src".into()])),
        "the removal is reported: {seen:?}"
    );
    assert!(
        seen.contains(&Change::Missing(vec!["src".into()])),
        "and src is reported missing: {seen:?}"
    );
    std::fs::create_dir_all(root.join("src")).unwrap();
    // The parent's event names the lost folder: it is registered again and reported, no new set needed.
    let seen = drain(&mut rx, Duration::from_millis(500), Duration::from_secs(2)).await;
    assert!(
        seen.contains(&Change::Dirs(vec!["src".into()])),
        "re-armed and reported so the client reads it again: {seen:?}"
    );
    let (added, failed) = sub.set(set());
    assert!(
        failed.is_empty() && added.is_empty(),
        "nothing left to re-arm"
    );
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
}

/// Review round 2 probes on c0216a1: a BOM, config includes, and config.worktree without worktreeConfig.
#[test]
fn parity_with_bom_config_include_and_inactive_worktree_config() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "\u{feff}*.bom\n"),
        ("a.bom", "x"),
        ("extra.cfg", "[core]\n\texcludesFile = included-excludes\n"),
        ("included-excludes", "*.inc\n"),
        ("b.inc", "x"),
        ("worktree-excludes", "*.wt\n"),
        ("c.wt", "x"),
    ]);
    let root = dir.path();
    assert!(git(root, &["config", "include.path", "../extra.cfg"]));
    // Present but inactive: git reads config.worktree only with extensions.worktreeConfig.
    write(
        &root.join(".git/config.worktree"),
        "[core]\n\texcludesFile = worktree-excludes\n",
    );
    let svc = service();
    let (_, ignored) = assert_parity(&svc, root);
    assert!(
        ignored >= 2,
        "the BOM pattern and the included excludes file apply ({ignored})"
    );
}

/// Review round 2 probe: a watched folder replaced by one atomic rename is watched again at once.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_folder_replaced_by_rename_is_watched_again_without_a_new_set() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("incoming")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["".into(), "src".into()]).0);
    std::fs::rename(root.join("incoming"), root.join("src")).unwrap();
    // Changes for the rename, then the re-arm's own "read src again".
    while tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["src".into()]),
        "the new folder is watched"
    );
    assert_eq!(svc.hub.watch_count(), 2);
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Final review probes on 7181c7c: braces inside a class, an unclosed class.
#[cfg(unix)]
#[test]
fn parity_with_bracket_classes_and_an_unclosed_bracket() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (
            ".gitignore",
            "[{].log\nbroken[\n[!a]x.txt\n[]]y.txt\n[[:digit:]}].dat\nx/***/a.tmp\nq***r.tmp\n",
        ),
        // Review on 10be4bc: a negated leading "**/" keeps its recursion.
        ("keep/.gitignore", "*.tmp\n!**/keep.tmp\n"),
        ("keep/keep.tmp", "x"),
        ("keep/a/b/keep.tmp", "x"),
        ("keep/a/b/other.tmp", "x"),
        // Review on 85722d4: git trims the trailing space first, so "**" is a whole segment.
        ("sp/.gitignore", "x/** \n!x/y/\n"),
        ("sp/x/y/z.txt", "x"),
        ("sp/x/w.txt", "x"),
        ("sp/x/y/q/r.txt", "x"),
        ("esc/.gitignore", "e\\ \n"),
        ("esc/e ", "x"),
        ("esc/e", "x"),
        // Review on 020b81a: "\/" is a plain "/" to git, so "**" before it is still a whole segment.
        ("es2/.gitignore", "x/**\\/a.tmp\nfoo\\/\n"),
        ("es2/x/a.tmp", "x"),
        ("es2/x/y/a.tmp", "x"),
        ("es2/x/y/z/a.tmp", "x"),
        ("es2/foo/f.txt", "x"),
        ("es3/.gitignore", "**\\/b.tmp\n!**\\/keep\\/c.tmp\n*.c\n"),
        ("es3/b.tmp", "x"),
        ("es3/q/b.tmp", "x"),
        ("es3/q/r/b.tmp", "x"),
        ("es3/q/keep/c.tmp", "x"),
        ("es3/q/keep/d.c", "x"),
        // Review on 4535504: a leading "\/" is no anchor to git; such a pattern matches nothing.
        ("es4/.gitignore", "\\/foo\n!\\/bar\n*.b\n"),
        ("es4/foo", "x"),
        ("es4/bar.b", "x"),
        // Review on 1125d60: an escaped backslash before the folder mark names a folder "foo\".
        ("es5/.gitignore", "foo\\\\/\nbar\\\\\n"),
        ("es5/foo\\/f.txt", "x"),
        ("es5/fooX/f.txt", "x"),
        ("es5/foo/f.txt", "x"),
        ("es5/bar\\", "x"),
        ("{.log", "x"),
        ("x/a.tmp", "x"),
        ("x/y/z/a.tmp", "x"),
        ("qzr.tmp", "x"),
        ("\\.log", "x"),
        ("\\.dat", "x"),
        ("1.dat", "x"),
        ("}.dat", "x"),
        ("broken[", "x"),
        ("bx.txt", "x"),
        ("ax.txt", "x"),
        ("]y.txt", "x"),
    ]);
    let svc = service();
    let (compared, ignored) = assert_parity(&svc, dir.path());
    assert!(compared >= 7 && ignored >= 3, "{compared} {ignored}");
}

/// Final review probe on 7181c7c: the only watched folder deleted and made again comes back on its own.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_only_watched_folder_deleted_and_made_again_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["src".into()]).0);
    std::fs::remove_dir(root.join("src")).unwrap();
    let seen = drain(&mut rx, Duration::from_millis(400), Duration::from_secs(2)).await;
    assert!(
        seen.contains(&Change::Missing(vec!["src".into()])),
        "reported missing while gone: {seen:?}"
    );
    assert_eq!(svc.hub.watch_count(), 0);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let back = next_listing(&mut rx).await;
    assert_eq!(
        back,
        Change::Dirs(vec!["src".into()]),
        "re-armed and reported"
    );
    assert_eq!(svc.hub.watch_count(), 1);
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Final review 2 probe on f86cf2b: a watched folder's parent renamed away and a new tree put in its
/// place; open folders below it are watched again (inotify drops descendant watches with the parent).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn open_folders_below_a_replaced_parent_are_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("parent/nested")).unwrap();
    std::fs::create_dir_all(root.join("incoming/nested")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(
        svc.resolve_watch(&cwd, &["".into(), "parent".into(), "parent/nested".into()])
            .0,
    );
    std::fs::rename(root.join("parent"), root.join("old")).unwrap();
    std::fs::rename(root.join("incoming"), root.join("parent")).unwrap();
    while tokio::time::timeout(Duration::from_millis(600), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(root.join("parent/nested/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["parent/nested".into()]),
        "the nested folder is watched again"
    );
    assert_eq!(svc.hub.watch_count(), 3);
}

/// Final review probe on 2d18c07: a watched folder with no watched parent, moved by renaming an
/// unwatched folder above it, is noticed and watched again at its path.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_watched_root_moved_by_an_unwatched_ancestor_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let svc = service();
    let cwd = base.join("top/ws").to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["".into()]).0);
    std::fs::rename(base.join("top"), base.join("old")).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let back = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back, Change::Dirs(vec!["".into()]), "re-armed and reported");
    while tokio::time::timeout(Duration::from_millis(300), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(base.join("old/ws/stale.rs"), "x").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(600), rx.recv())
            .await
            .is_err(),
        "the moved folder no longer reports"
    );
    std::fs::write(base.join("top/ws/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["".into()]));
}

/// Final review probe on 7e3b065: a repository whose .git is a symbolic link to the real git folder.
#[cfg(unix)]
#[test]
fn parity_with_a_symlinked_git_folder() {
    if !has_git() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    assert!(git(&root, &["init", "-q"]));
    write(&root.join(".gitignore"), "*.log\n");
    write(&root.join("generated.log"), "x");
    write(&root.join("kept.txt"), "x");
    std::fs::rename(root.join(".git"), dir.path().join("real-git")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("real-git"), root.join(".git")).unwrap();
    let svc = service();
    let (_, ignored) = assert_parity(&svc, &root);
    assert!(
        ignored >= 1,
        "generated.log is ignored through the linked .git"
    );
}

// ---------------------------------------------------------------------------------------------
// Workspace file reads and writes (lane P3-F slice 3; v1 WorkspaceFileSystem.ts parity).

mod file_io_tests {
    use super::super::file_io::{self, FileFailure};
    use goat2_contracts::limits;
    use goat2_contracts::workspace_files::{
        WorkspaceFileRange, WorkspaceLineEnding, WorkspaceTextEncoding, WorkspaceTextFormat,
    };
    use std::path::Path;

    /// The read budget of a short request id.
    const B: usize = 8 * 1024 * 1024 - 80 * 1024;

    fn ws() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        (dir, cwd)
    }
    fn put(cwd: &str, rel: &str, bytes: &[u8]) {
        let path = Path::new(cwd).join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    fn read(
        cwd: &str,
        rel: &str,
    ) -> Result<goat2_contracts::workspace_files::WorkspaceFile, FileFailure> {
        file_io::read(cwd, rel, false, None, None, B)
    }

    #[test]
    fn a_text_file_reads_with_its_format_and_version() {
        let (_d, cwd) = ws();
        put(&cwd, "src/a.rs", b"\xef\xbb\xbffn a() {}\r\nfn b() {}\r\n");
        let file = read(&cwd, "src/a.rs").unwrap();
        assert_eq!(file.relative_path, "src/a.rs");
        assert_eq!(
            file.contents, "fn a() {}\r\nfn b() {}\r\n",
            "the BOM is not text (v1 TextDecoder)"
        );
        assert_eq!(file.byte_length, 25);
        assert!(!file.truncated);
        let format = file.text_format.unwrap();
        assert!(format.bom);
        assert_eq!(format.encoding, WorkspaceTextEncoding::Utf8);
        assert_eq!(format.line_ending, WorkspaceLineEnding::Crlf);
        assert_eq!(
            file.version.unwrap(),
            file_io::version_of(b"\xef\xbb\xbffn a() {}\r\nfn b() {}\r\n")
        );
        assert_eq!(file.exists, Some(true));
        for (bytes, ending) in [
            (&b"a\nb\n"[..], WorkspaceLineEnding::Lf),
            (b"a\rb\r", WorkspaceLineEnding::Cr),
            (b"a\r\nb\n", WorkspaceLineEnding::Mixed),
            (b"", WorkspaceLineEnding::Lf),
        ] {
            put(&cwd, "e.txt", bytes);
            assert_eq!(
                read(&cwd, "e.txt")
                    .unwrap()
                    .text_format
                    .unwrap()
                    .line_ending,
                ending
            );
        }
    }

    #[test]
    fn binary_invalid_utf8_missing_and_folders_follow_v1() {
        let (_d, cwd) = ws();
        put(&cwd, "bin.dat", b"ab\0cd");
        assert_eq!(read(&cwd, "bin.dat").unwrap_err(), FileFailure::BinaryFile);
        put(&cwd, "latin1.txt", b"caf\xe9\n");
        let file = read(&cwd, "latin1.txt").unwrap();
        assert_eq!(
            file.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert!(file.contents.starts_with("caf"));
        assert_eq!(
            read(&cwd, "nope.txt").unwrap_err(),
            FileFailure::OperationFailed
        );
        let missing = file_io::read(&cwd, "nope/deeper.txt", true, None, None, B).unwrap();
        assert_eq!(
            (
                missing.exists,
                missing.contents.as_str(),
                missing.byte_length
            ),
            (Some(false), "", 0)
        );
        std::fs::create_dir_all(Path::new(&cwd).join("dir")).unwrap();
        assert_eq!(read(&cwd, "dir").unwrap_err(), FileFailure::PathNotFile);
    }

    #[cfg(unix)]
    #[test]
    fn paths_outside_the_workspace_are_refused_and_absolute_paths_read_in_place() {
        let (_d, cwd) = ws();
        let (_o, outside) = ws();
        put(&outside, "secret.txt", b"s");
        assert_eq!(
            read(&cwd, "../x.txt").unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        std::os::unix::fs::symlink(
            Path::new(&outside).join("secret.txt"),
            Path::new(&cwd).join("link.txt"),
        )
        .unwrap();
        assert_eq!(
            read(&cwd, "link.txt").unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // v1: an absolute host path reads in place (an agent's report elsewhere).
        let absolute = Path::new(&outside).join("secret.txt");
        let file = read(&cwd, absolute.to_str().unwrap()).unwrap();
        assert_eq!(file.contents, "s");
        // ...but never the host's own data folder.
        assert_eq!(
            file_io::read(
                &cwd,
                absolute.to_str().unwrap(),
                false,
                None,
                Some(Path::new(&outside)),
                B
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
    }

    #[test]
    fn a_large_file_is_capped_and_paged_on_character_boundaries() {
        let (_d, cwd) = ws();
        let cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
        // "é" is two bytes: the cap falls inside one at an odd offset.
        let mut big = vec![b'a'];
        while big.len() < cap + 10 {
            big.extend_from_slice("é".as_bytes());
        }
        put(&cwd, "big.txt", &big);
        let whole = read(&cwd, "big.txt").unwrap();
        assert!(whole.truncated && whole.version.is_none());
        assert_eq!(whole.byte_length, big.len() as u64);
        assert!(whole.contents.len() <= cap);
        assert_eq!(
            whole.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Utf8,
            "a cut character is dropped"
        );
        let page = |offset: u64, length: u32| {
            file_io::read(
                &cwd,
                "big.txt",
                false,
                Some(WorkspaceFileRange { offset, length }),
                None,
                B,
            )
        };
        let first = page(0, 16 * 1024).unwrap();
        assert_eq!(first.offset, Some(0));
        let next = first.next_offset.unwrap();
        assert!(next <= 16 * 1024 && first.truncated && first.version.is_none());
        assert_eq!(first.contents.len() as u64, next);
        let second = page(next, 16 * 1024).unwrap();
        assert_eq!(second.offset, Some(next));
        assert_eq!(
            page(next + 1, 10).unwrap_err(),
            FileFailure::OperationFailed,
            "inside a character"
        );
        assert_eq!(
            page(big.len() as u64 + 1, 10).unwrap_err(),
            FileFailure::OperationFailed
        );
        assert_eq!(
            page(1, 1).unwrap_err(),
            FileFailure::OperationFailed,
            "smaller than the next character"
        );
        put(&cwd, "small.txt", b"hello");
        let all = file_io::read(
            &cwd,
            "small.txt",
            false,
            Some(WorkspaceFileRange {
                offset: 0,
                length: 100,
            }),
            None,
            B,
        )
        .unwrap();
        assert!(!all.truncated && all.next_offset == Some(5) && all.version.is_some());
    }

    #[test]
    fn the_largest_read_of_control_characters_fits_a_frame() {
        let (_d, cwd) = ws();
        put(
            &cwd,
            "ctl.txt",
            &vec![1u8; limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES + 100],
        );
        let file = read(&cwd, "ctl.txt").unwrap();
        let frame = goat2_contracts::HostFrame::command_ok(
            "r".to_owned(),
            goat2_contracts::CommandValue {
                workspace_file: Some(file),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
    }

    /// Lane C review on 2c8a37e: the whole answer fits a frame whatever the request id and the file
    /// hold; a request id that leaves no room is refused; lossy decoding never grows past the cap.
    #[test]
    fn a_read_answer_fits_a_frame_for_any_request_id_and_any_bytes() {
        let (_d, cwd) = ws();
        let cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
        put(&cwd, "ctl.txt", &vec![1u8; cap]);
        let req_id = "r".repeat(3 * 1024 * 1024);
        let budget = file_io::read_budget(&req_id).unwrap();
        let file = file_io::read(&cwd, "ctl.txt", false, None, None, budget).unwrap();
        assert!(file.truncated && file.version.is_none());
        assert_eq!(file.offset, Some(0));
        assert_eq!(
            file.next_offset,
            Some(file.contents.len() as u64),
            "next unread source byte"
        );
        let frame = goat2_contracts::HostFrame::command_ok(
            req_id.clone(),
            goat2_contracts::CommandValue {
                workspace_file: Some(file),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
        assert!(file_io::read_budget(&"r".repeat(limits::WS_MAX_CLIENT_MESSAGE_BYTES)).is_none());
        // 1 MiB of invalid UTF-8: each byte is one U+FFFD (3 bytes), so the text stops at the cap and
        // says where the next unread byte is.
        put(&cwd, "bad.txt", &vec![0xffu8; cap]);
        let bad = file_io::read(&cwd, "bad.txt", false, None, None, B).unwrap();
        assert!(bad.contents.len() <= cap);
        assert_eq!(
            bad.text_format.clone().unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert!(bad.truncated);
        assert_eq!(bad.next_offset, Some((bad.contents.len() / 3) as u64));
        let frame = goat2_contracts::HostFrame::command_ok(
            "r".to_owned(),
            goat2_contracts::CommandValue {
                workspace_file: Some(bad),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
        // v1 encoding rule for pages too: lossy text marked unsupported, not a refusal.
        put(&cwd, "latin.txt", b"caf\xe9 au lait");
        let page = file_io::read(
            &cwd,
            "latin.txt",
            false,
            Some(WorkspaceFileRange {
                offset: 0,
                length: 64,
            }),
            None,
            B,
        )
        .unwrap();
        assert_eq!(
            page.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert_eq!(page.contents, "caf\u{fffd} au lait");
        assert_eq!(page.next_offset, Some(12));
    }

    /// Lane C review on be147f7: a stray continuation byte at the page offset is invalid text, not a
    /// split character: the page decodes it lossily and paging moves on.
    #[test]
    fn paging_moves_past_a_stray_continuation_byte() {
        let (_d, cwd) = ws();
        put(&cwd, "stray.txt", b"ab\x80cd\xc3\xa9");
        let page = |offset: u64| {
            file_io::read(
                &cwd,
                "stray.txt",
                false,
                Some(WorkspaceFileRange { offset, length: 64 }),
                None,
                B,
            )
        };
        let from_stray = page(2).unwrap();
        assert_eq!(from_stray.contents, "\u{fffd}cd\u{e9}");
        assert_eq!(
            from_stray.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert_eq!(from_stray.next_offset, Some(7));
        assert_eq!(
            page(6).unwrap_err(),
            FileFailure::OperationFailed,
            "inside the é"
        );
    }

    #[test]
    fn a_save_keeps_the_format_and_guards_the_version() {
        let (_d, cwd) = ws();
        put(&cwd, "a.txt", b"one\r\n");
        let read_back = read(&cwd, "a.txt").unwrap();
        let format = read_back.text_format.clone().unwrap();
        let version = read_back.version.clone().unwrap();
        let saved =
            file_io::write(&cwd, "a.txt", "one\ntwo\n", Some(&version), Some(&format)).unwrap();
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("a.txt")).unwrap(),
            b"one\r\ntwo\r\n"
        );
        assert_eq!(
            saved.version.clone().unwrap(),
            file_io::version_of(b"one\r\ntwo\r\n")
        );
        // The old version no longer matches: nothing is written.
        assert_eq!(
            file_io::write(&cwd, "a.txt", "x", Some(&version), None).unwrap_err(),
            FileFailure::ChangedOnDisk
        );
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("a.txt")).unwrap(),
            b"one\r\ntwo\r\n"
        );
        std::fs::remove_file(Path::new(&cwd).join("a.txt")).unwrap();
        assert_eq!(
            file_io::write(&cwd, "a.txt", "x", saved.version.as_deref(), None).unwrap_err(),
            FileFailure::DeletedOnDisk
        );
        // A new file in new folders; a BOM written back.
        let bom = WorkspaceTextFormat {
            encoding: WorkspaceTextEncoding::Utf8,
            bom: true,
            line_ending: WorkspaceLineEnding::Lf,
        };
        file_io::write(&cwd, "n/e/w.md", "# t\r\n", None, Some(&bom)).unwrap();
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("n/e/w.md")).unwrap(),
            b"\xef\xbb\xbf# t\n"
        );
        let mixed = WorkspaceTextFormat {
            line_ending: WorkspaceLineEnding::Mixed,
            ..bom
        };
        assert_eq!(
            file_io::write(&cwd, "m.txt", "x", None, Some(&mixed)).unwrap_err(),
            FileFailure::UnsupportedTextFormat
        );
        // No staging file is left behind.
        let left: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".goat."))
            .collect();
        assert!(left.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn saves_stay_inside_the_workspace_and_out_of_git() {
        let (_d, cwd) = ws();
        let (_o, outside) = ws();
        assert_eq!(
            file_io::write(&cwd, "../x", "x", None, None).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        let absolute = Path::new(&outside).join("x");
        assert_eq!(
            file_io::write(&cwd, absolute.to_str().unwrap(), "x", None, None).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        std::os::unix::fs::symlink(&outside, Path::new(&cwd).join("out")).unwrap();
        assert_eq!(
            file_io::write(&cwd, "out/x", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert!(!Path::new(&outside).join("x").exists());
        std::fs::create_dir_all(Path::new(&cwd).join(".git")).unwrap();
        assert_eq!(
            file_io::write(&cwd, ".git/config", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(
            file_io::write(&cwd, ".GIT./hooks/x", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // A renamed bare repository: HEAD with objects and refs.
        for name in ["bare/HEAD", "bare/objects/x", "bare/refs/x"] {
            put(&cwd, name, b"x");
        }
        assert_eq!(
            file_io::write(&cwd, "bare/config", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // A dangling link is not a missing file.
        std::os::unix::fs::symlink(
            Path::new(&outside).join("gone"),
            Path::new(&cwd).join("dangling"),
        )
        .unwrap();
        assert!(file_io::write(&cwd, "dangling", "x", None, None).is_err());
        assert!(!Path::new(&outside).join("gone").exists());
    }

    #[test]
    fn writes_only_go_to_known_workspaces() {
        let (_d, cwd) = ws();
        let (_o, other) = ws();
        assert!(file_io::known_workspace(
            &cwd,
            &[Path::new(&cwd).to_path_buf()]
        ));
        assert!(file_io::known_workspace(
            &format!("{cwd}/"),
            &[Path::new(&cwd).to_path_buf()]
        ));
        assert!(!file_io::known_workspace(
            &cwd,
            &[Path::new(&other).to_path_buf()]
        ));
        assert!(!file_io::known_workspace(&cwd, &[]));
        assert!(
            !file_io::known_workspace(&cwd, &[Path::new("/").to_path_buf()]),
            "a filesystem root grants nothing"
        );
    }

    #[test]
    fn refusals_never_name_the_path_or_contents() {
        let (_d, cwd) = ws();
        let sentinel = "SENTINEL_P3F_8812";
        put(&cwd, &format!("{sentinel}.bin"), b"\0");
        for failure in [
            read(&cwd, &format!("{sentinel}.bin")).unwrap_err(),
            read(&cwd, &format!("../{sentinel}")).unwrap_err(),
            read(&cwd, &format!("{sentinel}.missing")).unwrap_err(),
            file_io::write(&cwd, &format!("../{sentinel}"), sentinel, None, None).unwrap_err(),
        ] {
            let error = failure.to_command_error();
            assert!(!error.message.contains(sentinel) && !error.reason.contains(sentinel));
        }
    }
}
