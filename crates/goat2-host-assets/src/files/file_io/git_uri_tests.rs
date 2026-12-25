use super::*;
use std::process::Command;

const BUDGET: usize = 1024 * 1024;

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    let out = command
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn put(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn commit(dir: &Path, tag: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", tag]);
    git(dir, &["tag", tag]);
}

/// Two commits, v1 and v2, with a folder "sub".
fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    put(dir.path(), "root.txt", "root one\n");
    put(dir.path(), "sub/a.txt", "one\n");
    commit(dir.path(), "v1");
    put(dir.path(), "root.txt", "root two\n");
    put(dir.path(), "sub/a.txt", "one\ntwo\n");
    commit(dir.path(), "v2");
    dir
}

fn read_in(root: &Path, uri: &str, internal: Option<&Path>) -> Outcome<WorkspaceFile> {
    read_with_scope(
        root.to_str().unwrap(),
        uri,
        false,
        None,
        internal,
        None,
        BUDGET,
    )
    .and_then(checked_preview)
}

fn text(root: &Path, uri: &str) -> String {
    read_in(root, uri, None)
        .unwrap_or_else(|e| panic!("{uri}: {e:?}"))
        .contents
}

#[test]
fn show_reads_a_file_at_a_revision_and_can_never_be_saved() {
    let dir = repo();
    assert_eq!(text(dir.path(), "git://show/v1:sub/a.txt"), "one\n");
    assert_eq!(text(dir.path(), "git://show/HEAD~1:sub/a.txt"), "one\n");
    let file = read_in(dir.path(), "git://show/main:sub/a.txt", None).unwrap();
    assert_eq!(file.contents, "one\ntwo\n");
    assert_eq!(file.version, None);
    assert_eq!(file.relative_path, "git://show/main:sub/a.txt");
}

#[test]
fn a_page_continues_where_the_last_one_ended() {
    let dir = repo();
    let page = |offset| {
        let range = WorkspaceFileRange { offset, length: 4 };
        let root = dir.path().to_str().unwrap();
        read_with_scope(
            root,
            "git://show/v2:sub/a.txt",
            false,
            Some(range),
            None,
            None,
            BUDGET,
        )
        .unwrap()
    };
    let first = page(0);
    assert_eq!((first.contents.as_str(), first.truncated), ("one\n", true));
    let second = page(first.next_offset.unwrap());
    assert_eq!(
        (second.contents.as_str(), second.truncated),
        ("two\n", false)
    );
    assert_eq!(second.version, None);
}

#[test]
fn malformed_addresses_are_refused_before_git_runs() {
    let dir = repo();
    let long = format!("git://show/v1:{}", "a".repeat(5000));
    for uri in [
        "git://",
        "git://log",
        "git://status/",
        "git://status?x",
        "git://show/v1",
        "git://show/:a",
        "git://show/v1:",
        "git://show/v1:/etc/passwd",
        "git://show/v1:../root.txt",
        "git://show/v1:sub/../root.txt",
        "git://show/v1:./root.txt",
        "git://show/v1:sub//a.txt",
        "git://show/v1:.git/config",
        "git://show/v1:.GIT/config",
        "git://show/v1:a\0b",
        "git://show/v1:a\nb",
        "git://show/v1:a\\b",
        "git://show/--output=x:root.txt",
        "git://show/-p:root.txt",
        "git://show/v1^{tree}:root.txt",
        "git://show/@{1}:root.txt",
        "git://show/a..b:root.txt",
        "git://diff/v1",
        "git://diff/v1...v2",
        "git://diff/..v2",
        "git://diff/v1..",
        "git://diff/--output=x..v2",
        "git://diff/v1..--output=x",
        "git://diff/v1..v2 --",
        long.as_str(),
    ] {
        assert_eq!(
            read_in(dir.path(), uri, None).unwrap_err(),
            FileFailure::InvalidGitUri,
            "{uri:?}"
        );
    }
    assert!(!dir.path().join("x").exists());
}

#[test]
fn unknown_revisions_and_files_are_named_as_such() {
    let dir = repo();
    for uri in [
        "git://show/nope:root.txt",
        "git://show/v1:nope.txt",
        "git://diff/v1..nope",
    ] {
        assert_eq!(
            read_in(dir.path(), uri, None).unwrap_err(),
            FileFailure::InvalidGitUri,
            "{uri}"
        );
    }
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(
        read_in(plain.path(), "git://status", None).unwrap_err(),
        FileFailure::InvalidGitUri
    );
}

#[test]
fn folders_and_links_are_not_files() {
    let dir = repo();
    assert_eq!(
        read_in(dir.path(), "git://show/v1:sub", None).unwrap_err(),
        FileFailure::PathNotFile
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("link")).unwrap();
        commit(dir.path(), "v3");
        assert_eq!(
            read_in(dir.path(), "git://show/v3:link", None).unwrap_err(),
            FileFailure::PathNotFile
        );
    }
}

#[test]
fn glob_characters_in_a_path_are_literal() {
    let dir = repo();
    for uri in [
        "git://show/v1:sub/*",
        "git://show/v1:*.txt",
        "git://show/v1::(top)root.txt",
    ] {
        assert_eq!(
            read_in(dir.path(), uri, None).unwrap_err(),
            FileFailure::InvalidGitUri,
            "{uri}"
        );
    }
}

#[test]
fn a_subfolder_workspace_sees_only_itself() {
    let dir = repo();
    let sub = dir.path().join("sub");
    assert_eq!(text(&sub, "git://show/v1:a.txt"), "one\n");
    assert_eq!(
        read_in(&sub, "git://show/v1:root.txt", None).unwrap_err(),
        FileFailure::InvalidGitUri
    );
    let diff = text(&sub, "git://diff/v1..v2");
    assert!(
        diff.contains("+two") && diff.contains("a/a.txt") && !diff.contains("root"),
        "{diff}"
    );
    put(dir.path(), "root.txt", "changed\n");
    put(dir.path(), "sub/new.txt", "new\n");
    let status = text(&sub, "git://status");
    assert!(
        status.contains("new.txt") && !status.contains("root"),
        "{status}"
    );
}

#[test]
fn status_says_when_nothing_changed() {
    let dir = repo();
    assert_eq!(text(dir.path(), "git://status"), "No changes.\n");
    put(dir.path(), "root.txt", "changed\n");
    assert_eq!(text(dir.path(), "git://status"), "modified root.txt\n");
}

#[test]
fn secrets_stay_out_of_show_diff_and_status() {
    let dir = repo();
    put(dir.path(), ".env", "TOKEN=old-canary\n");
    put(dir.path(), "sub/.env.local", "TOKEN=sub-canary\n");
    commit(dir.path(), "v3");
    put(dir.path(), ".env", "TOKEN=new-canary\n");
    put(dir.path(), "root.txt", "root three\n");
    commit(dir.path(), "v4");
    assert_eq!(
        read_in(dir.path(), "git://show/v3:.env", None).unwrap_err(),
        FileFailure::SensitivePathBlocked
    );
    for uri in [
        "git://diff/v2..v3",
        "git://diff/v3..v4",
        "git://diff/v2..v4",
    ] {
        let diff = text(dir.path(), uri);
        assert!(
            !diff.contains("canary") && !diff.contains(".env"),
            "{uri}: {diff}"
        );
        assert!(diff.contains("left out"), "{uri}: {diff}");
    }
    assert!(text(dir.path(), "git://diff/v3..v4").contains("+root three"));
    put(dir.path(), ".env", "TOKEN=third\n");
    assert!(!text(dir.path(), "git://status").contains(".env"));
}

#[test]
fn a_rename_into_or_out_of_a_secret_name_shows_neither_side() {
    let dir = repo();
    let body = "TOKEN=rename-canary\nA=1\nB=2\nC=3\n";
    put(dir.path(), ".env", body);
    commit(dir.path(), "v3");
    fs::rename(dir.path().join(".env"), dir.path().join("conf.txt")).unwrap();
    commit(dir.path(), "v4");
    for uri in ["git://diff/v3..v4", "git://diff/v4..v3"] {
        let diff = text(dir.path(), uri);
        assert!(
            !diff.contains("canary") && !diff.contains("conf.txt"),
            "{uri}: {diff}"
        );
    }
}

#[test]
fn a_root_above_the_data_folder_does_not_reach_into_it() {
    let dir = repo();
    let data = dir.path().join("data");
    put(dir.path(), "data/memory/note.md", "memory-canary\n");
    put(dir.path(), "data/host.txt", "host-canary\n");
    put(
        dir.path(),
        "data/worktrees/p/w/file.txt",
        "worktree-canary\n",
    );
    commit(dir.path(), "v3");
    for path in [
        "data/memory/note.md",
        "data/host.txt",
        "data/worktrees/p/w/file.txt",
    ] {
        let uri = format!("git://show/v3:{path}");
        assert_eq!(
            read_in(dir.path(), &uri, Some(&data)).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot,
            "{path}"
        );
    }
    let diff = read_in(dir.path(), "git://diff/v2..v3", Some(&data))
        .unwrap()
        .contents;
    assert!(
        !diff.contains("canary") && !diff.contains("note.md"),
        "{diff}"
    );
    put(dir.path(), "data/memory/note.md", "changed\n");
    let status = read_in(dir.path(), "git://status", Some(&data))
        .unwrap()
        .contents;
    assert!(!status.contains("note.md"), "{status}");
}

#[test]
fn only_a_managed_worktree_itself_is_a_workspace_inside_the_data_folder() {
    let dir = repo();
    put(dir.path(), "worktrees/p/w/file.txt", "fine\n");
    commit(dir.path(), "v3");
    let read = |root: &str| read_in(&dir.path().join(root), "git://status", Some(dir.path()));
    for root in ["", "worktrees", "worktrees/p"] {
        assert_eq!(
            read(root).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot,
            "{root:?}"
        );
    }
    assert_eq!(read("worktrees/p/w").unwrap().contents, "No changes.\n");
}

#[test]
#[cfg(unix)]
fn programs_the_repository_configures_never_run() {
    let dir = repo();
    let ran = dir.path().join("ran");
    let program = format!("touch {}; cat", ran.display());
    put(
        dir.path(),
        ".gitattributes",
        "*.txt diff=evil filter=evil\n",
    );
    for key in [
        "diff.evil.textconv",
        "diff.evil.command",
        "diff.external",
        "filter.evil.smudge",
        "filter.evil.clean",
        "core.fsmonitor",
    ] {
        git(dir.path(), &["config", key, &program]);
    }
    // Git asks the clean filter only about a file that changed.
    put(dir.path(), "root.txt", "changed\n");
    for uri in [
        "git://show/v2:root.txt",
        "git://diff/v1..v2",
        "git://status",
    ] {
        text(dir.path(), uri);
        assert!(!ran.exists(), "{uri}");
    }
}

#[test]
fn a_blob_over_the_read_limit_is_too_large() {
    let dir = repo();
    put(dir.path(), "big.txt", &"x".repeat(GIT_OUTPUT_MAX + 1));
    commit(dir.path(), "v3");
    assert_eq!(
        read_in(dir.path(), "git://show/v3:big.txt", None).unwrap_err(),
        FileFailure::TooLarge
    );
    assert_eq!(
        read_in(dir.path(), "git://diff/v2..v3", None).unwrap_err(),
        FileFailure::TooLarge
    );
}

#[test]
fn text_git_cannot_decode_does_not_hide_the_rest_of_a_diff() {
    let dir = repo();
    fs::write(dir.path().join("latin.txt"), b"caf\xe9\n").unwrap();
    commit(dir.path(), "v3");
    let diff = text(dir.path(), "git://diff/v2..v3");
    assert!(diff.contains("+caf\u{fffd}"), "{diff}");
    // The first line is an address that later commits do not change.
    let ids = diff.lines().next().unwrap().strip_prefix("Compared: ");
    let fixed = format!("git://diff/{}", ids.unwrap());
    git(dir.path(), &["tag", "-f", "v3", "v1"]);
    assert_eq!(text(dir.path(), &fixed), diff);
    assert_ne!(text(dir.path(), "git://diff/v2..v3"), diff);
}

#[test]
#[cfg(target_os = "linux")]
fn a_secret_name_that_is_not_utf8_is_left_out() {
    use std::os::unix::ffi::OsStrExt;
    let dir = repo();
    let name = std::ffi::OsStr::from_bytes(b".env.\xff");
    fs::write(dir.path().join(name), "TOKEN=canary\n").unwrap();
    commit(dir.path(), "v3");
    let diff = text(dir.path(), "git://diff/v2..v3");
    assert!(
        !diff.contains("canary") && diff.contains("left out"),
        "{diff}"
    );
}

#[test]
fn inherited_pathspec_settings_are_dropped() {
    let dir = repo();
    let command = command(dir.path());
    let removed: Vec<_> = command
        .get_envs()
        .filter(|(_, value)| value.is_none())
        .filter_map(|(name, _)| name.to_str())
        .collect();
    for name in [
        "GIT_LITERAL_PATHSPECS",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
    ] {
        assert!(removed.contains(&name), "{name}");
    }
}
