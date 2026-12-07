//! list_refs against real temporary repositories (git CLI).

use super::*;
use std::path::Path;

/// Runs git for test setup with a fixed identity and no user/system config.
fn sh(dir: &Path, args: &[&str]) -> String {
    sh_at(dir, args, None)
}

fn sh_at(dir: &Path, args: &[&str], date: Option<&str>) -> String {
    let mut command = goat2_host_testkit::git();
    command
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-gitconfig"));
    for name in REPOSITORY_SELECTORS {
        command.env_remove(name);
    }
    if let Some(date) = date {
        command
            .env("GIT_COMMITTER_DATE", date)
            .env("GIT_AUTHOR_DATE", date);
    }
    let out = command.output().expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn commit(dir: &Path, message: &str, unix: u64) {
    let date = format!("@{unix} +0000");
    sh_at(
        dir,
        &["commit", "--allow-empty", "-q", "-m", message],
        Some(&date),
    );
}

fn list(cwd: &Path, edit: impl FnOnce(&mut ListRefsRequest)) -> VcsListRefsResult {
    let mut request = ListRefsRequest {
        cwd: cwd.to_string_lossy().into_owned(),
        ..Default::default()
    };
    edit(&mut request);
    list_refs(&request).expect("list_refs")
}

fn names(result: &VcsListRefsResult) -> Vec<&str> {
    result.refs.iter().map(|r| r.name.as_str()).collect()
}

fn find<'a>(result: &'a VcsListRefsResult, name: &str) -> &'a VcsRef {
    result
        .refs
        .iter()
        .find(|r| r.name.as_str() == name)
        .unwrap_or_else(|| panic!("{name} not in {:?}", names(result)))
}

fn same_path(a: Option<&ProjectText>, b: &Path) -> bool {
    a.is_some_and(|a| {
        std::fs::canonicalize(a.as_str()).unwrap() == std::fs::canonicalize(b).unwrap()
    })
}

/// An "upstream" repository with main (oldest), dev, feature (newest), cloned as "origin" into
/// `clone`, which also has a local-only branch "topic".
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    clone: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let upstream = root.join("upstream");
    std::fs::create_dir(&upstream).unwrap();
    sh(&upstream, &["init", "-q"]);
    commit(&upstream, "main", 1_700_000_000);
    sh(&upstream, &["checkout", "-q", "-b", "dev"]);
    commit(&upstream, "dev", 1_700_000_100);
    sh(&upstream, &["checkout", "-q", "-b", "feature"]);
    commit(&upstream, "feature", 1_700_000_200);
    sh(&upstream, &["checkout", "-q", "main"]);
    sh(&root, &["clone", "-q", "upstream", "clone"]);
    let clone = root.join("clone");
    sh(&clone, &["checkout", "-q", "-b", "topic"]);
    commit(&clone, "topic", 1_700_000_300);
    sh(&clone, &["checkout", "-q", "main"]);
    Fixture {
        _dir: dir,
        root,
        clone,
    }
}

#[test]
fn lists_local_and_remote_refs_with_current_default_and_upstream() {
    let f = fixture();
    let result = list(&f.clone, |_| {});
    assert!(result.is_repo);
    assert!(result.has_primary_remote);
    assert_eq!(
        result.primary_remote.as_ref().map(GitRefName::as_str),
        Some("origin")
    );
    assert_eq!(result.is_at_repository_root, Some(true));
    // Current first, then the default (origin/main hides behind local main), then by recency.
    assert_eq!(
        names(&result),
        ["main", "topic", "origin/feature", "origin/dev"]
    );
    let main = find(&result, "main");
    assert!(main.current && main.is_default);
    assert_eq!(main.is_remote, Some(false));
    assert_eq!(
        main.upstream_ref.as_ref().map(GitRefName::as_str),
        Some("refs/remotes/origin/main")
    );
    assert!(same_path(main.worktree_path.as_ref(), &f.clone));
    let topic = find(&result, "topic");
    assert!(
        !topic.current
            && !topic.is_default
            && topic.upstream_ref.is_none()
            && topic.worktree_path.is_none()
    );
    let dev = find(&result, "origin/dev");
    assert_eq!(
        (
            dev.is_remote,
            dev.remote_name.as_ref().map(GitRefName::as_str)
        ),
        (Some(true), Some("origin"))
    );
    assert!(!dev.current && !dev.is_default && dev.worktree_path.is_none());
    assert_eq!((result.total_count, result.next_cursor), (4, None));

    // includeMatchingRemoteRefs keeps origin/main, and it is the default remote ref.
    let all = list(&f.clone, |r| r.include_matching_remote_refs = true);
    assert_eq!(
        names(&all),
        [
            "main",
            "origin/main",
            "topic",
            "origin/feature",
            "origin/dev"
        ]
    );
    assert!(find(&all, "origin/main").is_default);
    // origin/HEAD is a symbolic ref and never listed.
    assert!(!names(&all).contains(&"origin/HEAD"));
}

#[test]
fn current_branch_follows_checkout_and_default_stays_second() {
    let f = fixture();
    sh(&f.clone, &["checkout", "-q", "topic"]);
    let result = list(&f.clone, |_| {});
    assert_eq!(names(&result)[..2], ["topic", "main"]);
    assert!(find(&result, "topic").current);
    let main = find(&result, "main");
    assert!(!main.current && main.is_default && main.worktree_path.is_none());
}

#[test]
fn ref_kind_query_and_pages() {
    let f = fixture();
    assert_eq!(
        names(&list(&f.clone, |r| r.ref_kind = Some(VcsRefKind::Local))),
        ["main", "topic"]
    );
    assert_eq!(
        names(&list(&f.clone, |r| r.ref_kind = Some(VcsRefKind::Remote))),
        ["origin/feature", "origin/dev"]
    );
    // Remote kind counts origin refs hidden behind a local branch only when asked to keep them.
    let remote_all = list(&f.clone, |r| {
        r.ref_kind = Some(VcsRefKind::Remote);
        r.include_matching_remote_refs = true;
    });
    assert_eq!(
        names(&remote_all),
        ["origin/main", "origin/feature", "origin/dev"]
    );
    // Case-insensitive substring of the name.
    assert_eq!(
        names(&list(&f.clone, |r| r.query = Some("DE".into()))),
        ["origin/dev"]
    );
    assert_eq!(
        names(&list(&f.clone, |r| r.query = Some("origin/".into()))),
        ["origin/feature", "origin/dev"]
    );
    // An option-looking query is only a filter: nothing reaches git, nothing matches.
    let flag = list(&f.clone, |r| r.query = Some("--output=/tmp/x".into()));
    assert!(flag.is_repo && flag.refs.is_empty() && flag.total_count == 0);

    let first = list(&f.clone, |r| r.limit = Some(3));
    assert_eq!(
        (names(&first), first.next_cursor, first.total_count),
        (vec!["main", "topic", "origin/feature"], Some(3), 4)
    );
    let second = list(&f.clone, |r| {
        r.limit = Some(3);
        r.cursor = first.next_cursor;
    });
    assert_eq!(
        (names(&second), second.next_cursor, second.total_count),
        (vec!["origin/dev"], None, 4)
    );
    let past = list(&f.clone, |r| r.cursor = Some(50));
    assert!(past.refs.is_empty() && past.next_cursor.is_none() && past.total_count == 4);
}

#[test]
fn worktrees_carry_their_paths_from_either_checkout() {
    let f = fixture();
    let wt = f.root.join("wt");
    sh(
        &f.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wtbranch",
            wt.to_str().unwrap(),
        ],
    );
    let from_main = list(&f.clone, |r| r.ref_kind = Some(VcsRefKind::Local));
    assert!(same_path(
        find(&from_main, "wtbranch").worktree_path.as_ref(),
        &wt
    ));
    assert!(same_path(
        find(&from_main, "main").worktree_path.as_ref(),
        &f.clone
    ));

    let from_wt = list(&wt, |r| r.ref_kind = Some(VcsRefKind::Local));
    assert_eq!(from_wt.is_at_repository_root, Some(true));
    let wtbranch = find(&from_wt, "wtbranch");
    assert!(wtbranch.current && same_path(wtbranch.worktree_path.as_ref(), &wt));
    assert_eq!(names(&from_wt)[0], "wtbranch");
    let main = find(&from_wt, "main");
    assert!(!main.current && main.is_default && same_path(main.worktree_path.as_ref(), &f.clone));

    // A removed worktree folder no longer names a path.
    std::fs::remove_dir_all(&wt).unwrap();
    let gone = list(&f.clone, |r| r.ref_kind = Some(VcsRefKind::Local));
    assert!(find(&gone, "wtbranch").worktree_path.is_none());
}

#[test]
fn subfolder_is_a_repository_but_not_its_root() {
    let f = fixture();
    let sub = f.clone.join("nested/dir");
    std::fs::create_dir_all(&sub).unwrap();
    let result = list(&sub, |_| {});
    assert!(result.is_repo);
    assert_eq!(result.is_at_repository_root, Some(false));
    assert!(same_path(
        find(&result, "main").worktree_path.as_ref(),
        &f.clone
    ));
}

#[test]
fn repository_without_remote_has_no_default_or_primary_remote() {
    let dir = tempfile::tempdir().unwrap();
    sh(dir.path(), &["init", "-q"]);
    commit(dir.path(), "one", 1_700_000_000);
    sh(dir.path(), &["branch", "side"]);
    let result = list(dir.path(), |_| {});
    assert!(result.is_repo && !result.has_primary_remote);
    assert_eq!(result.primary_remote, None);
    assert_eq!(names(&result), ["main", "side"]);
    assert!(result.refs.iter().all(|r| !r.is_default));
    assert!(find(&result, "main").current);
}

#[test]
fn first_remote_supplies_the_default_without_origin() {
    let f = fixture();
    sh(&f.clone, &["remote", "rename", "origin", "upstream"]);
    let result = list(&f.clone, |r| r.include_matching_remote_refs = true);
    assert!(result.has_primary_remote);
    assert_eq!(
        result.primary_remote.as_ref().map(GitRefName::as_str),
        Some("upstream")
    );
    let main = find(&result, "upstream/main");
    assert!(main.is_default);
    assert_eq!(
        main.remote_name.as_ref().map(GitRefName::as_str),
        Some("upstream")
    );
    // Only origin refs hide behind local branches (v1 dedupe).
    let deduped = list(&f.clone, |_| {});
    assert!(names(&deduped).contains(&"upstream/main"));
}

#[test]
fn unborn_repository_lists_nothing() {
    let dir = tempfile::tempdir().unwrap();
    sh(dir.path(), &["init", "-q"]);
    let result = list(dir.path(), |_| {});
    assert!(result.is_repo && result.refs.is_empty());
    assert_eq!((result.total_count, result.next_cursor), (0, None));
}

#[test]
fn folders_outside_a_repository_answer_is_repo_false() {
    let dir = tempfile::tempdir().unwrap();
    // A plain folder (with GIT_CEILING_DIRECTORIES unset, the temp root is in no repository).
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let missing = dir.path().join("missing");
    let file = dir.path().join("file.txt");
    std::fs::write(&file, "x").unwrap();
    for cwd in [&plain, &missing, &file] {
        let result = list(cwd, |r| r.query = Some("main".into()));
        assert_eq!(
            result,
            VcsListRefsResult {
                is_at_repository_root: None,
                refs: Vec::new(),
                is_repo: false,
                has_primary_remote: false,
                primary_remote: None,
                next_cursor: None,
                total_count: 0,
            },
            "{}",
            cwd.display()
        );
    }
}

#[test]
fn relative_folder_is_refused() {
    let error = list_refs(&ListRefsRequest {
        cwd: "relative/repo".into(),
        ..Default::default()
    })
    .unwrap_err();
    assert!(matches!(error, ListRefsError::RelativeCwd), "{error}");
}

#[test]
fn parsers_match_v1() {
    // Ties on commit time order like JavaScript localeCompare (ICU root), as v1 sorts them.
    let mut names = vec!["z", "é", "e", "Main", "main", "a1", "a_b", "B", "a"];
    names.sort_by(|a, b| locale_compare(a, b));
    assert_eq!(
        names,
        ["a", "a_b", "a1", "B", "e", "é", "main", "Main", "z"]
    );
    assert_eq!(
        default_branch_from_remote_head_ref("refs/remotes/origin/main\n", "origin").as_deref(),
        Some("main")
    );
    assert_eq!(
        default_branch_from_remote_head_ref("refs/remotes/origin/HEAD", "origin"),
        None
    );
    assert_eq!(
        default_branch_from_remote_head_ref("refs/remotes/other/main", "origin"),
        None
    );
    let names = vec!["origin/nested".to_owned(), "origin".to_owned()];
    assert_eq!(
        parse_remote_ref("origin/nested/x", &names),
        Some(("origin/nested", "x"))
    );
    assert_eq!(parse_remote_ref("origin/x", &names), Some(("origin", "x")));
    assert_eq!(parse_remote_ref("origin/", &names), None);
    assert_eq!(
        fallback_default_remote(None, &["up".into(), "fork".into()]).as_deref(),
        Some("up")
    );
    assert_eq!(
        fallback_default_remote(None, &["up".into(), "origin".into()]),
        None
    );
    assert_eq!(fallback_default_remote(Some("main"), &["up".into()]), None);
    let fields = "worktree /a\0HEAD 1\0branch refs/heads/main\0\0worktree /b\0branch refs/heads/old\0prunable gitdir file points to non-existent location\0\0worktree /c\0detached\0\0";
    let map = worktree_branch_paths(fields, '\0');
    assert_eq!(map.len(), 1);
    assert_eq!(map.get("main").map(String::as_str), Some("/a"));
    assert_eq!(local_name_of_remote_ref("origin/feature/x"), "feature/x");
    assert_eq!(local_name_of_remote_ref("plain"), "plain");
    assert!(is_non_repository_stderr(
        "fatal: not a git repository (or any of the parent directories): .git"
    ));
}

#[test]
fn detached_and_slashed_worktrees_and_trimmed_query() {
    let f = fixture();
    let wt_slash = f.root.join("wt-slash");
    sh(
        &f.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/wt-slash",
            wt_slash.to_str().unwrap(),
        ],
    );
    let wt_detached = f.root.join("wt-detached");
    sh(
        &f.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_detached.to_str().unwrap(),
            "HEAD",
        ],
    );

    // Linked worktree on a branch with slashes reports worktree_path from both checkouts.
    let from_main = list(&f.clone, |r| r.ref_kind = Some(VcsRefKind::Local));
    assert!(same_path(
        find(&from_main, "feat/wt-slash").worktree_path.as_ref(),
        &wt_slash
    ));

    // Detached linked worktree: no branch is `current`, main and feat/wt-slash keep their
    // worktree paths, and nothing points at the detached worktree.
    let from_detached = list(&wt_detached, |r| r.ref_kind = Some(VcsRefKind::Local));
    assert!(from_detached.is_repo);
    assert!(from_detached.refs.iter().all(|r| !r.current));
    assert!(same_path(
        find(&from_detached, "main").worktree_path.as_ref(),
        &f.clone
    ));
    assert!(same_path(
        find(&from_detached, "feat/wt-slash").worktree_path.as_ref(),
        &wt_slash
    ));
    assert!(
        from_detached
            .refs
            .iter()
            .all(|r| !same_path(r.worktree_path.as_ref(), &wt_detached))
    );

    // Trimmed whitespace query and defensive limit=0 fallback.
    let trimmed = list(&f.clone, |r| r.query = Some("  wt-slash  ".into()));
    assert_eq!(names(&trimmed), ["feat/wt-slash"]);
    let zero_limit = list(&f.clone, |r| r.limit = Some(0));
    assert!(!zero_limit.refs.is_empty());
    assert_eq!(zero_limit.next_cursor, None);
}

/// The `--git-dir` given to git is the plain form of a canonical Windows path: git for Windows
/// exits 128 on `\\?\C:\...` (WA-6). The conversion is pure, so it is checked on every OS; on
/// Windows the list_refs tests above run through it.
#[test]
fn a_verbatim_git_dir_becomes_plain_for_git() {
    use goat2_engine_api::verbatim::simplify_verbatim;
    assert_eq!(
        simplify_verbatim(r"\\?\C:\Users\super\AppData\Local\Temp\.tmpA1\repo\.git").as_deref(),
        Some(r"C:\Users\super\AppData\Local\Temp\.tmpA1\repo\.git")
    );
    assert_eq!(
        simplify_verbatim(r"\\?\UNC\server\share\repo\.git").as_deref(),
        Some(r"\\server\share\repo\.git")
    );
    assert_eq!(simplify_verbatim(r"C:\repo\.git"), None);
}
