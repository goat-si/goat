//! #5650: git before 2.36 (Ubuntu 22.04 ships 2.34.1) has no `git worktree list -z` and stops with a usage
//! error. The fake git here refuses `-z` the way git 2.34.1 does (its usage on stderr, exit 129) and runs this
//! machine's git for everything else. With `GOAT2_TEST_LEGACY_GIT=<program>` (a real git 2.34, for example
//! a wrapper that sets its exec path) the same tests run against that git instead.

use std::path::{Path, PathBuf};

use super::git::Git;
use super::inventory_core::{InventoryContext, repository_of, scan_repository};
use super::list::list_worktrees;

fn sh(cwd: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("canonical path")
}

/// This machine's git, by absolute path (the fake must not find itself).
fn system_git() -> String {
    let out = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("sh runs");
    let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(path.starts_with('/'), "git on PATH: {path:?}");
    path
}

struct Fixture {
    tmp: tempfile::TempDir,
    main: PathBuf,
}

impl Fixture {
    /// A repository with a branch worktree, a detached one and one locked by GOAT with a reason.
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let main = tmp.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        sh(&main, &["init", "-q"]);
        sh(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        sh(
            &main,
            &["worktree", "add", "-q", "-b", "feat", "../wt-feat"],
        );
        sh(
            &main,
            &["worktree", "add", "-q", "--detach", "../wt-detached"],
        );
        sh(
            &main,
            &["worktree", "add", "-q", "-b", "held", "../wt-held"],
        );
        sh(
            &main,
            &[
                "worktree",
                "lock",
                "--reason",
                "goat2 creating 4242",
                "../wt-held",
            ],
        );
        Self { tmp, main }
    }

    fn path(&self, name: &str) -> PathBuf {
        real(&self.tmp.path().join(name))
    }

    /// A git without `-z`: the fake (refusals counted in `refusals`), or the real legacy git.
    fn legacy_git(&self) -> (Git, Option<PathBuf>) {
        if let Some(program) = std::env::var_os("GOAT2_TEST_LEGACY_GIT") {
            return (Git::new(PathBuf::from(program)), None);
        }
        let refusals = self.tmp.path().join("refusals");
        (Git::new(self.fake_git(true, &refusals)), Some(refusals))
    }

    /// A git that logs each call to `log` and, with `refuse_z`, answers `worktree ... -z` as git 2.34.1.
    fn fake_git(&self, refuse_z: bool, log: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = self
            .tmp
            .path()
            .join(if refuse_z { "git-2.34" } else { "git-logged" });
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\nwt=0; z=0\nfor a in \"$@\"; do case $a in worktree) wt=1;; -z) z=1;; esac; done\nif [ {refuse} = 1 ] && [ $wt = 1 ] && [ $z = 1 ]; then\n printf \"error: unknown switch \\`z'\\nusage: git worktree list [<options>]\\n\" >&2\n exit 129\nfi\nexec '{git}' \"$@\"\n",
            log = log.display(),
            refuse = u8::from(refuse_z),
            git = system_git(),
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }
}

/// The refusals file names at least one `-z` call: the fallback ran, not a git that has `-z`.
fn assert_refused_z(refusals: Option<&Path>) {
    if let Some(log) = refusals {
        let calls = std::fs::read_to_string(log).unwrap_or_default();
        assert!(
            calls
                .lines()
                .any(|c| c.contains("worktree list --porcelain -z")),
            "{calls}"
        );
    }
}

#[tokio::test]
async fn worktrees_are_listed_by_a_git_without_z() {
    let f = Fixture::new();
    let (git, refusals) = f.legacy_git();

    let records = list_worktrees(&git, "test.list", &f.main)
        .await
        .expect("listed without -z");

    assert_refused_z(refusals.as_deref());
    let by_path = |p: &Path| {
        records
            .iter()
            .find(|r| r.path == p)
            .unwrap_or_else(|| panic!("{p:?} in {records:#?}"))
    };
    assert_eq!(records.len(), 4, "{records:#?}");
    assert_eq!(records[0].path, real(&f.main));
    assert_eq!(records[0].branch.as_deref(), Some("main"));
    assert_eq!(by_path(&f.path("wt-feat")).branch.as_deref(), Some("feat"));
    assert!(by_path(&f.path("wt-detached")).detached);
    let held = by_path(&f.path("wt-held"));
    assert_eq!(held.locked.as_deref(), Some("goat2 creating 4242"));
    assert!(
        records
            .iter()
            .all(|r| r.head.as_deref().is_some_and(|h| h.len() >= 40))
    );
}

#[tokio::test]
async fn the_inventory_scans_a_repository_with_a_git_without_z() {
    let f = Fixture::new();
    let (git, refusals) = f.legacy_git();
    let ctx = InventoryContext {
        project_roots: vec![f.main.clone()],
        ..Default::default()
    };

    let facts = scan_repository(&git, &f.main, &ctx).await.expect("scanned");
    let repository = repository_of(&git, &f.path("wt-feat")).await;

    assert_refused_z(refusals.as_deref());
    assert_eq!(facts.len(), 4, "{facts:#?}");
    assert_eq!(repository, Some(real(&f.main)));
}

/// git 2.34 prints a path with a line break as two lines, so the line form cannot be read safely there: the
/// listing is refused (and the inventory sees no repository) instead of guessing records.
#[tokio::test]
async fn a_line_break_in_a_worktree_path_is_refused_without_z() {
    let f = Fixture::new();
    sh(
        &f.main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "nl",
            "../wt\nworktree /victim",
        ],
    );
    let (git, _) = f.legacy_git();

    let err = list_worktrees(&git, "test.list", &f.main)
        .await
        .expect_err("refused");
    let ctx = InventoryContext {
        project_roots: vec![f.main.clone()],
        ..Default::default()
    };

    assert!(err.detail.contains("line break"), "{err:?}");
    assert_eq!(scan_repository(&git, &f.main, &ctx).await, None);
}

/// A git with `-z` that fails for another reason (here: not a repository, exit 128) is not asked again.
#[tokio::test]
async fn a_failed_listing_with_z_is_not_retried() {
    let f = Fixture::new();
    let log = f.tmp.path().join("calls");
    let git = Git::new(f.fake_git(false, &log));
    let outside = f.tmp.path().join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();

    let err = list_worktrees(&git, "test.list", &outside)
        .await
        .expect_err("not a repository");

    assert_eq!(err.exit_code, Some(128), "{err:?}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|c| c.contains("worktree list"))
            .count(),
        1,
        "{calls}"
    );
}

/// git 2.25-2.30 prints the unknown `--path-format=absolute` back: the line form is refused at once, naming the git
/// version needed (that line form also lacks the lock lines GOAT's own worktree locks need).
#[tokio::test]
async fn a_git_before_2_31_is_refused_without_z() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let program = f.tmp.path().join("git-2.25");
    let script = format!(
        "#!/bin/sh\nwt=0; z=0; pf=0\nfor a in \"$@\"; do case $a in worktree) wt=1;; -z) z=1;; --path-format=absolute) pf=1;; esac; done\nif [ $wt = 1 ] && [ $z = 1 ]; then\n printf 'usage: git worktree list [<options>]\\n' >&2\n exit 129\nfi\nif [ $pf = 1 ]; then\n printf -- '--path-format=absolute\\n.git\\n'\n exit 0\nfi\nexec '{}' \"$@\"\n",
        system_git()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

    let err = list_worktrees(&Git::new(program), "test.list", &f.main)
        .await
        .expect_err("refused");

    assert!(
        err.detail.contains("git 2.31 or newer is needed"),
        "{err:?}"
    );
}
