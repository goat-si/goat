use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

const LIMITS: ScanLimits = ScanLimits {
    depth: 64,
    entries: 100_000,
    time: Duration::from_secs(60),
};

fn entries(entries: usize) -> ScanLimits {
    ScanLimits { entries, ..LIMITS }
}

fn write(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "secret").unwrap();
}

fn scan(root: &Path, granted: &[PathBuf], limits: ScanLimits, other: ScanLimits) -> Found {
    let mut targets = Vec::new();
    scan_folders(
        &[root.to_path_buf()],
        granted,
        &limits,
        &other,
        &mut targets,
    );
    Found(targets)
}

struct Found(Vec<CredentialMaskTarget>);

impl Found {
    fn hides(&self, path: &Path) -> bool {
        self.0.iter().any(|target| match target.kind {
            CredentialMaskKind::Directory => path.starts_with(&target.path),
            CredentialMaskKind::File => path == target.path,
        })
    }

    fn folders(&self) -> Vec<&Path> {
        let is_folder =
            |target: &&CredentialMaskTarget| target.kind == CredentialMaskKind::Directory;
        let folders = self.0.iter().filter(is_folder);
        folders.map(|target| target.path.as_path()).collect()
    }
}

/// 100 folders with 30 files each, and one 50 folders deep. Answers the credential files.
fn large_tree(root: &Path) -> Vec<PathBuf> {
    let mut secrets = Vec::new();
    for folder in 0..100 {
        let folder = root.join(format!("folder-{folder}"));
        std::fs::create_dir_all(&folder).unwrap();
        for file in 0..30 {
            std::fs::write(folder.join(format!("{file}.txt")), "").unwrap();
        }
        secrets.push(folder.join("vault.psafe3"));
    }
    let deep = (0..50).fold(root.to_path_buf(), |path, _| path.join("d"));
    secrets.push(deep.join("team-recovery-codes.txt"));
    secrets.iter().for_each(|path| write(path));
    secrets
}

#[test]
fn a_large_tree_is_read_to_its_end_within_the_limits() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = large_tree(dir.path());
    let found = scan(dir.path(), &[], LIMITS, LIMITS);
    assert_eq!(found.0.len(), secrets.len(), "nothing else is hidden");
    assert!(secrets.iter().all(|path| found.hides(path)));
}

#[test]
fn what_a_limit_leaves_unread_is_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = large_tree(dir.path());
    let no_time = ScanLimits {
        time: Duration::ZERO,
        ..LIMITS
    };
    let shallow = ScanLimits {
        depth: 10,
        ..LIMITS
    };
    for limits in [
        entries(0),
        entries(1),
        entries(60),
        entries(700),
        entries(3000),
        no_time,
        shallow,
    ] {
        for granted in [vec![], vec![dir.path().to_path_buf()]] {
            let found = scan(dir.path(), &granted, limits, limits);
            assert!(!found.folders().is_empty(), "{limits:?}");
            for secret in &secrets {
                assert!(found.hides(secret), "{limits:?} shows {secret:?}");
            }
        }
    }
    // Only the part that is too deep is lost.
    let found = scan(dir.path(), &[], shallow, shallow);
    let deep = (0..11).fold(dir.path().to_path_buf(), |path, _| path.join("d"));
    assert_eq!(found.folders(), [deep]);
}

#[test]
fn a_great_many_unread_folders_become_one() {
    let dir = tempfile::tempdir().unwrap();
    for folder in 0..=MAX_UNREAD_FOLDERS {
        std::fs::create_dir(dir.path().join(folder.to_string())).unwrap();
    }
    let limits = entries(MAX_UNREAD_FOLDERS + 2);
    let found = scan(dir.path(), &[], limits, limits);
    assert_eq!(found.folders(), [dir.path()]);
}

/// A program keeps its workspace when the rest of the home is too large to look through.
#[test]
fn granted_folders_are_read_before_the_others() {
    let dir = tempfile::tempdir().unwrap();
    large_tree(dir.path());
    let workspace = dir.path().join("code/project");
    let secret = workspace.join("app/.npmrc");
    write(&secret);
    let found = scan(
        dir.path(),
        std::slice::from_ref(&workspace),
        LIMITS,
        entries(0),
    );
    assert!(found.hides(&secret));
    assert!(!found.hides(&workspace) && !found.hides(&workspace.join("app/main.rs")));
    assert!(found.hides(&dir.path().join("folder-0/0.txt")), "not read");
}

#[cfg(unix)]
#[test]
fn a_linked_content_folder_is_read_first_under_its_own_name() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("disk");
    large_tree(&real);
    write(&real.join("project/.npmrc"));
    let link = dir.path().join("Documents");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    // The policy names the real place.
    let found = scan(&link, &[real.join("project")], LIMITS, entries(0));
    assert!(found.hides(&link.join("project/.npmrc")));
    assert!(!found.hides(&link.join("project/main.rs")));
}

#[cfg(unix)]
#[test]
fn links_below_a_content_folder_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Documents");
    write(&root.join("a/x.macaroon"));
    std::os::unix::fs::symlink(&root, root.join("a/again")).unwrap();
    std::os::unix::fs::symlink("/nowhere", root.join("a/link.macaroon")).unwrap();
    let found = scan(&root, &[], LIMITS, LIMITS);
    assert_eq!(found.0.len(), 2, "{:?}", found.0);
    assert!(found.hides(&root.join("a/link.macaroon")));
}

#[test]
fn names_count_in_the_home_itself_and_anywhere_in_its_content_folders() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for path in [
        "work.npmrc",
        "Documents/x.macaroon",
        "documents/a/b/X.MACAROON",
        "Library/a/svc-firebase-adminsdk-1.json",
        "Downloads/_netrc",
    ] {
        assert!(is_named_home_credential(home, &home.join(path)), "{path}");
    }
    for path in [
        "Documents/plan.txt",
        "code/x.macaroon",
        "Documents/my-npmrc",
    ] {
        assert!(!is_named_home_credential(home, &home.join(path)), "{path}");
    }
}

#[test]
fn a_folder_to_hand_over_is_looked_through() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plan.txt"), "").unwrap();
    assert!(!may_hold_credentials(vec![dir.path().to_path_buf()]));
    write(&dir.path().join("a/b/vault.psafe3"));
    assert!(may_hold_credentials(vec![dir.path().to_path_buf()]));
    assert!(may_hold_credentials(vec![dir.path().join("missing")]));
}

/// Opening one of these folders waits for a person on macOS. A folder without permissions shows whether it was
/// opened: then it would be a target.
#[cfg(target_os = "macos")]
#[test]
fn macos_never_opens_the_content_folders() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    for name in USER_CONTENT_FOLDERS {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    write(&dir.path().join("work.npmrc"));
    let mut targets = Vec::new();
    add_home_file_targets(dir.path(), &[], &mut targets);
    let expected = mask(dir.path().join("work.npmrc"), CredentialMaskKind::File);
    assert_eq!(targets, [expected]);

    let documents = dir.path().join("Documents");
    assert_eq!(
        unlisted_content(dir.path(), &documents.join("project")),
        [documents.join("project")]
    );
    assert!(unlisted_content(dir.path(), &dir.path().join("code")).is_empty());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn other_systems_read_the_content_folders() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("Documents/a/x.macaroon");
    write(&secret);
    write(&dir.path().join("code/x.macaroon"));
    let mut targets = Vec::new();
    add_home_file_targets(dir.path(), &[], &mut targets);
    assert_eq!(targets, [mask(secret, CredentialMaskKind::File)]);
    assert!(unlisted_content(dir.path(), &dir.path().join("Documents")).is_empty());
}

#[test]
fn looks_that_never_end_are_refused_and_limited() {
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    let mut open = Vec::new();
    for _ in 0..MAX_WAITING_LOOKS {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let stuck = move || held.recv().is_err();
        assert_eq!(answer_in_time(&WAITING, Duration::ZERO, stuck), None);
        open.push(release);
    }
    let not_started = || panic!("one thread too many");
    assert_eq!(answer_in_time(&WAITING, LIMITS.time, not_started), None);
    assert_eq!(WAITING.load(Ordering::SeqCst), MAX_WAITING_LOOKS);

    // Once they end there is room again.
    drop(open);
    let until = Instant::now() + LIMITS.time;
    while WAITING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::yield_now();
    }
    assert_eq!(answer_in_time(&WAITING, LIMITS.time, || false), Some(false));
    assert_eq!(WAITING.load(Ordering::SeqCst), 0);
}

#[test]
fn letter_case_of_a_content_folder_counts_where_the_system_counts_it() {
    assert!(is_content_folder("Documents"));
    assert_eq!(is_content_folder("documents"), cfg!(windows));
    assert!(!is_content_folder("Projects"));
}

#[test]
fn multi_account_cli_profiles_are_discovered_without_false_positives() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for rel in [
        ".pi-2/token",
        ".grok_work/config",
        ".hermes2/auth",
        ".devin-alt/session",
        ".kimi.work/cred",
        ".omo-2/agent/auth.json",
        ".codex-2/auth.json",
        ".claude_work/.credentials.json",
        ".config/gh-work/hosts.yml",
        ".config/gh-dash/config.yml",
        ".config/github-copilot-2/hosts.json",
        ".local/share/opencode-2/auth.json",
        ".pip/pip.conf",
        ".pi-hole/setupVars.conf",
        ".cursor/worktrees/repo/src/lib.rs",
        ".cursorrules",
    ] {
        write(&home.join(rel));
    }

    let mut targets = Vec::new();
    add_home_file_targets(home, &[], &mut targets);

    for expected_dir in [
        ".pi-2",
        ".grok_work",
        ".hermes2",
        ".devin-alt",
        ".kimi.work",
        ".config/github-copilot-2",
    ] {
        assert!(
            targets.contains(&mask(
                home.join(expected_dir),
                CredentialMaskKind::Directory
            )),
            "missing dir target {expected_dir}: {targets:?}"
        );
    }
    for expected_file in [
        ".omo-2/agent/auth.json",
        ".codex-2/auth.json",
        ".claude_work/.credentials.json",
        ".config/gh-work/hosts.yml",
        ".local/share/opencode-2/auth.json",
    ] {
        assert!(
            targets.contains(&mask(home.join(expected_file), CredentialMaskKind::File)),
            "missing file target {expected_file}: {targets:?}"
        );
    }
    for must_not_mask_dir in [
        ".pip",
        ".pi-hole",
        ".cursor",
        ".cursorrules",
        ".config/gh-work",
        ".config/gh-dash",
    ] {
        assert!(
            !targets
                .iter()
                .any(|t| t.path == home.join(must_not_mask_dir)),
            "{must_not_mask_dir} must not be masked as a whole directory"
        );
    }
}
