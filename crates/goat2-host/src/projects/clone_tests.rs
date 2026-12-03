//! Host tests for `project.clone` (projects/clone.rs). Clones run against a local repository, so no
//! network is used. v1 @ 916b5ccc1b2: packages/shared/src/cloneUrl.test.ts cases for the protocol rewrite.

use std::path::Path;

use goat2_contracts::ProjectCloneInput;
use serde_json::json;

use super::clone::*;

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository with one commit, and its `file://` URL.
fn source_repo(root: &Path) -> String {
    let src = root.join("src-repo");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README.md"), "hello\n").unwrap();
    git(&src, &["add", "README.md"]);
    git(&src, &["commit", "-q", "-m", "first"]);
    format!("file://{}", src.display())
}

fn input(value: serde_json::Value) -> ProjectCloneInput {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn a_url_is_cloned_into_a_new_folder_and_nothing_is_registered() {
    let tmp = tempfile::tempdir().unwrap();
    let url = source_repo(tmp.path());
    let dest = tmp.path().join("clones/app");
    let result = clone_repository(
        &input(json!({"remoteUrl": url, "destinationPath": dest.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(result.cwd.as_str(), dest.display().to_string());
    assert_eq!(result.remote_url.as_str(), url);
    assert!(result.repository.is_none());
    assert_eq!(
        std::fs::read_to_string(dest.join("README.md")).unwrap(),
        "hello\n"
    );
}

#[tokio::test]
async fn an_empty_existing_folder_is_used_and_a_full_one_or_a_file_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let url = source_repo(tmp.path());
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    clone_repository(
        &input(json!({"remoteUrl": url, "destinationPath": empty.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap();
    let full = tmp.path().join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("keep.txt"), "x").unwrap();
    let err = clone_repository(
        &input(json!({"remoteUrl": url, "destinationPath": full.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.detail,
        "Destination path already exists and is not empty."
    );
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let err = clone_repository(
        &input(json!({"remoteUrl": url, "destinationPath": file.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.detail,
        "Destination path already exists and is not a directory."
    );
}

#[tokio::test]
async fn a_failed_clone_keeps_the_destination_and_reports_git_without_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    // Port 1 on loopback refuses at once: no network is used, and git echoes the URL it tried.
    let missing = "https://user:secret@127.0.0.1:1/o/r.git?token=abc".to_owned();
    let err = clone_repository(
        &input(json!({"remoteUrl": missing, "destinationPath": dest.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(
        !err.detail.contains("secret") && !err.detail.contains("token=abc"),
        "{}",
        err.detail
    );
    assert!(!err.detail.is_empty());
    assert!(dest.is_dir(), "v1 never deletes the destination on failure");
}

#[tokio::test]
async fn a_repository_lookup_without_a_url_is_refused_until_the_forge_lands() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("d").display().to_string();
    let err = clone_repository(
        &input(
            json!({"provider": "github", "repository": "goat-si/goat", "destinationPath": dest}),
        ),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(err.detail.contains("forge module"), "{}", err.detail);
    let err = clone_repository(
        &input(json!({"destinationPath": dest})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.detail,
        "Enter a repository path or clone URL before cloning."
    );
}

#[tokio::test]
async fn a_destination_under_home_is_expanded() {
    let tmp = tempfile::tempdir().unwrap();
    let url = source_repo(tmp.path());
    let result = clone_repository(
        &input(json!({"remoteUrl": url, "destinationPath": "~/code/app"})),
        Some(tmp.path()),
        CloneOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        result.cwd.as_str(),
        tmp.path().join("code/app").display().to_string()
    );
}

#[test]
fn remote_urls_lose_their_credentials() {
    assert_eq!(
        redact_remote_url("https://user:pat@github.com/o/r.git?token=x"),
        "https://github.com/o/r.git"
    );
    assert_eq!(
        redact_remote_url("git@github.com:o/r.git"),
        "git@github.com:o/r.git"
    );
    assert_eq!(
        redact_url_credentials("fatal: unable to access 'https://u:p@h.com/o/r?t=1': 403"),
        // The query is removed through the end of its token, the closing quote included (stricter than v1).
        "fatal: unable to access 'https://h.com/o/r 403"
    );
}

// v1 cloneUrl.test.ts cases.
#[test]
fn clone_urls_switch_protocol_like_v1() {
    use CloneProtocol::{Https, Ssh};
    assert_eq!(
        clone_url_for_protocol("git@github.com:goat-si/goat.git", Https).as_deref(),
        Some("https://github.com/goat-si/goat.git")
    );
    assert_eq!(
        clone_url_for_protocol("https://github.com/goat-si/goat.git", Ssh).as_deref(),
        Some("git@github.com:goat-si/goat.git")
    );
    assert_eq!(
        clone_url_for_protocol("ssh://git@host:2222/o/r.git", Https),
        None
    );
    assert_eq!(
        clone_url_for_protocol("git@ssh.dev.azure.com:v3/org/proj/repo", Https).as_deref(),
        Some("https://dev.azure.com/org/proj/_git/repo")
    );
    assert_eq!(
        clone_url_for_protocol("https://dev.azure.com/org/proj/_git/repo", Ssh).as_deref(),
        Some("git@ssh.dev.azure.com:v3/org/proj/repo")
    );
    assert_eq!(
        clone_url_for_protocol("git@ssh.bitbucket.org:o/r.git", Https).as_deref(),
        Some("https://bitbucket.org/o/r.git")
    );
    assert_eq!(
        clone_url_for_protocol("git@github.com:o/my repo.git", Https).as_deref(),
        Some("https://github.com/o/my%20repo.git")
    );
    assert_eq!(clone_url_protocol("/local/path"), None);
    assert_eq!(clone_url_protocol("git@github.com:o/r"), Some(Ssh));
}

// Admission (P5-M): no side effect, exclusive per destination, and every failure says whether anything happened.

#[test]
fn admission_writes_nothing_and_holds_the_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("not-yet/app");
    let args = input(
        json!({"remoteUrl": "https://example.invalid/o/r.git", "destinationPath": dest.display().to_string()}),
    );
    let permit = admit_clone(&args, None).unwrap();
    assert_eq!(permit.destination(), dest.as_path());
    assert!(
        !tmp.path().join("not-yet").exists(),
        "admission makes no folder"
    );
    let second = admit_clone(&args, None).unwrap_err();
    assert_eq!(second.effect, CloneEffect::None);
    assert!(second.detail.contains("in progress"), "{}", second.detail);
    drop(permit);
    admit_clone(&args, None).unwrap();
}

#[test]
fn admission_refusals_have_no_effect() {
    let tmp = tempfile::tempdir().unwrap();
    let full = tmp.path().join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("x"), "x").unwrap();
    for args in [
        json!({"remoteUrl": "https://example.invalid/o/r.git", "destinationPath": full.display().to_string()}),
        json!({"destinationPath": tmp.path().join("d").display().to_string()}),
    ] {
        let err = admit_clone(&input(args), None).unwrap_err();
        assert_eq!(err.effect, CloneEffect::None, "{}", err.detail);
    }
}

#[tokio::test]
async fn a_destination_filled_after_admission_is_refused_without_effect() {
    let tmp = tempfile::tempdir().unwrap();
    let url = source_repo(tmp.path());
    let dest = tmp.path().join("dest");
    let permit = admit_clone(
        &input(json!({"remoteUrl": url, "destinationPath": dest.display().to_string()})),
        None,
    )
    .unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("late.txt"), "x").unwrap();
    let err = execute_admitted_clone(permit, CloneOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.effect, CloneEffect::None);
    assert_eq!(
        err.detail,
        "Destination path already exists and is not empty."
    );
}

#[tokio::test]
async fn a_failed_git_clone_has_an_unknown_effect() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    let err = clone_repository(
        &input(json!({"remoteUrl": "https://127.0.0.1:1/o/r.git", "destinationPath": dest.display().to_string()})),
        None,
        CloneOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.effect, CloneEffect::Unknown);
}

// Review round 1 (719907e) findings.

#[cfg(unix)]
#[test]
fn two_spellings_of_one_destination_share_one_claim() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let url = "https://example.invalid/o/r.git";
    let first = admit_clone(
        &input(
            json!({"remoteUrl": url, "destinationPath": real.join("new").display().to_string()}),
        ),
        None,
    )
    .unwrap();
    let err = admit_clone(
        &input(
            json!({"remoteUrl": url, "destinationPath": link.join("new").display().to_string()}),
        ),
        None,
    )
    .unwrap_err();
    assert_eq!(err.effect, CloneEffect::None);
    assert!(err.detail.contains("in progress"), "{}", err.detail);
    drop(first);
}

#[test]
fn a_quote_inside_a_url_token_does_not_leave_part_of_the_credential() {
    let text =
        redact_url_credentials("fatal: unable to access 'https://host/repo?token=abc'def': 403");
    assert!(!text.contains("abc") && !text.contains("def"), "{text}");
    assert!(text.contains("https://host/repo"), "{text}");
    let text = redact_url_credentials("fatal: 'https://u:p@host/r' failed");
    assert!(!text.contains("u:p"), "{text}");
}

#[test]
fn a_permit_never_prints_its_urls() {
    let tmp = tempfile::tempdir().unwrap();
    let permit = admit_clone(
        &input(json!({"remoteUrl": "https://user:secret@example.invalid/o/r.git?t=x", "destinationPath": tmp.path().join("d").display().to_string()})),
        None,
    )
    .unwrap();
    let shown = format!("{permit:?}");
    assert!(
        !shown.contains("secret") && !shown.contains("example.invalid"),
        "{shown}"
    );
}

/// A cancelled clone stops git's whole process group before the destination is free again.
#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_clone_stops_git_and_its_helpers_before_releasing_the_destination() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    // A stand-in git: starts a helper that would outlive it, records the helper's pid, then waits.
    let stub = tmp.path().join("git-stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
            tmp.path().join("helper.pid").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let parent = tmp.path().join("clones");
    std::fs::create_dir_all(&parent).unwrap();
    let args = input(
        json!({"remoteUrl": "https://example.invalid/o/r.git", "destinationPath": parent.join("app").display().to_string()}),
    );
    let permit = admit_clone(&args, None).unwrap();
    let options = CloneOptions {
        git: Some(stub),
        ..CloneOptions::default()
    };
    let task = tokio::spawn(execute_admitted_clone(permit, options));
    let pid_file = tmp.path().join("helper.pid");
    let mut waited = 0;
    while !pid_file.exists()
        || std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .is_empty()
    {
        assert!(waited < 100, "the stub never started");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waited += 1;
    }
    let helper: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    // The destination comes free only after the helper is gone (killed with its group, stopped on a detached thread).
    let mut waited = 0;
    let permit = loop {
        match admit_clone(&args, None) {
            Ok(permit) => break permit,
            Err(_) => {
                assert!(waited < 500, "the destination was never released");
                std::thread::sleep(std::time::Duration::from_millis(10));
                waited += 1;
            }
        }
    };
    // SAFETY: signal 0 only checks that the pid exists.
    assert_ne!(
        unsafe { libc::kill(helper, 0) },
        0,
        "the destination was released while a helper still ran"
    );
    drop(permit);
}

// Review round 2 (a631b07) findings.

#[test]
fn a_quote_in_a_url_path_still_loses_the_query() {
    let text = redact_url_credentials(
        "fatal: could not read 'https://user:pw@host/re'po?token=secret': 401",
    );
    assert!(!text.contains("secret") && !text.contains("pw"), "{text}");
    assert!(text.contains("https://host/re'po"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_held_claim_follows_a_folder_above_it_that_changes_later() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let url = "https://example.invalid/o/r.git";
    // "a/new" does not exist yet when the first clone is admitted.
    let first = admit_clone(
        &input(
            json!({"remoteUrl": url, "destinationPath": a.join("new/app").display().to_string()}),
        ),
        None,
    )
    .unwrap();
    // Now a/new becomes a symlink to b: a/new/app and b/app are one folder.
    std::os::unix::fs::symlink(&b, a.join("new")).unwrap();
    let err = admit_clone(
        &input(json!({"remoteUrl": url, "destinationPath": b.join("app").display().to_string()})),
        None,
    )
    .unwrap_err();
    assert_eq!(err.effect, CloneEffect::None);
    assert!(err.detail.contains("in progress"), "{}", err.detail);
    drop(first);
}

/// Helpers that outlive git (output closed, still running) are stopped before the destination is released, also
/// when git succeeds.
#[cfg(unix)]
#[tokio::test]
async fn helpers_left_by_a_finished_git_are_stopped() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let stub = tmp.path().join("git-stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nsleep 30 >/dev/null 2>&1 &\necho $! > '{}'\nexit 0\n",
            tmp.path().join("helper.pid").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let parent = tmp.path().join("clones");
    std::fs::create_dir_all(&parent).unwrap();
    let args = input(
        json!({"remoteUrl": "https://example.invalid/o/r.git", "destinationPath": parent.join("app").display().to_string()}),
    );
    let options = CloneOptions {
        git: Some(stub),
        ..CloneOptions::default()
    };
    clone_repository(&args, None, options).await.unwrap();
    let helper: i32 = std::fs::read_to_string(tmp.path().join("helper.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // No polling: the clone returns only once git's whole group is gone.
    // SAFETY: signal 0 only checks that the pid exists.
    assert_ne!(
        unsafe { libc::kill(helper, 0) },
        0,
        "a helper outlived the finished clone"
    );
}

// Review round 3 (969803b) findings.

#[test]
fn glued_urls_and_a_pathless_query_with_a_slash_keep_no_credential() {
    let text = redact_url_credentials("fatal: 'https://host/a,https://user:secret@host/b' failed");
    assert!(!text.contains("secret") && !text.contains("user"), "{text}");
    assert!(text.contains("https://host/b"), "{text}");
    let text = redact_url_credentials("fatal: 'https://host?token=prefix/secret': 401");
    assert!(
        !text.contains("secret") && !text.contains("prefix"),
        "{text}"
    );
    assert!(text.contains("https://host"), "{text}");
    let text = redact_url_credentials("see https://u:pw@h/r#frag?x and https://h2/r2 too");
    assert_eq!(text, "see https://h/r and https://h2/r2 too");
}

/// A running clone keeps its folder even when a folder above it is renamed and replaced by a symlink after git
/// started: the folder under its new name is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_running_clone_keeps_its_folder_when_a_parent_is_renamed() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    // A stand-in git that says it started, then waits to be released (markers outside the destination).
    let stub = tmp.path().join("git-stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.02; done\nexit 0\n",
            tmp.path().join("started").display(),
            tmp.path().join("release").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir_all(a.join("new")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let url = "https://example.invalid/o/r.git";
    let permit = admit_clone(
        &input(
            json!({"remoteUrl": url, "destinationPath": a.join("new/app").display().to_string()}),
        ),
        None,
    )
    .unwrap();
    let options = CloneOptions {
        git: Some(stub),
        ..CloneOptions::default()
    };
    let task = tokio::spawn(execute_admitted_clone(permit, options));
    let mut waited = 0;
    while !tmp.path().join("started").exists() {
        assert!(waited < 250, "the stub never started");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        waited += 1;
    }
    std::fs::rename(a.join("new"), a.join("old")).unwrap();
    std::os::unix::fs::symlink(&b, a.join("new")).unwrap();
    // a/old/app is the folder git is cloning into (empty but for the stub's marker; the identity check refuses first).
    let err = admit_clone(
        &input(
            json!({"remoteUrl": url, "destinationPath": a.join("old/app").display().to_string()}),
        ),
        None,
    )
    .unwrap_err();
    assert_eq!(err.effect, CloneEffect::None);
    assert!(err.detail.contains("in progress"), "{}", err.detail);
    std::fs::write(tmp.path().join("release"), "").unwrap();
    task.await.unwrap().unwrap();
}

// Review round 4 (9035ac6) findings.

/// The SSH attempt renames the destination's parent and replaces it with a symlink, then fails with an SSH
/// rejection: the HTTPS retry, spawned after the pin, still runs inside the pinned folder.
#[cfg(unix)]
#[tokio::test]
async fn git_works_in_the_pinned_folder_even_after_a_rename_between_pin_and_spawn() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir_all(a.join("new")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let stub = tmp.path().join("git-stub");
    // $8 is the URL after the two protocol restrictions and clone options.
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\ncase \"$8\" in\n  git@*) mv '{new}' '{old}' && ln -s '{b}' '{new}'; echo 'Permission denied (publickey).' >&2; exit 128;;\n  *) touch marker; exit 0;;\nesac\n",
            new = a.join("new").display(),
            old = a.join("old").display(),
            b = b.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = CloneOptions {
        git: Some(stub),
        ..CloneOptions::default()
    };
    let result = clone_repository(
        &input(json!({"remoteUrl": "git@example.invalid:o/r.git", "destinationPath": a.join("new/app").display().to_string()})),
        None,
        options,
    )
    .await
    .unwrap();
    assert_eq!(
        result.remote_url.as_str(),
        "https://example.invalid/o/r.git"
    );
    assert!(
        a.join("old/app/marker").exists(),
        "git ran outside the pinned folder"
    );
    assert!(!b.join("app").exists() && !b.join("marker").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_successful_clone_returns_its_url_without_fragment_or_query() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let stub = tmp.path().join("git-stub");
    std::fs::write(&stub, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = CloneOptions {
        git: Some(stub),
        ..CloneOptions::default()
    };
    let result = clone_repository(
        &input(json!({"remoteUrl": "https://u:pw@host/repo#token=secret", "destinationPath": tmp.path().join("d").display().to_string()})),
        None,
        options,
    )
    .await
    .unwrap();
    assert_eq!(result.remote_url.as_str(), "https://host/repo");
    assert_eq!(
        redact_remote_url("https://host/r.git?x=1#token=secret"),
        "https://host/r.git"
    );
}

#[test]
fn ws_clone_url_validation_accepts_only_supported_transports() {
    use goat2_contracts::{ProjectCloneFailureReason as Reason, SourceControlCloneProtocol};
    for url in [
        "https://example.com/o/r.git",
        "http://example.com/o/r",
        "ssh://git@example.com/o/r",
        "git@example.com:o/r.git",
        "owner/repo",
        "file:///tmp/repo",
    ] {
        assert!(
            validate_and_normalize_ws_clone_url(url, None).is_ok(),
            "{url}"
        );
    }
    assert_eq!(
        validate_and_normalize_ws_clone_url("owner/repo", Some(SourceControlCloneProtocol::Ssh))
            .unwrap()
            .clone_url,
        "git@github.com:owner/repo.git"
    );
    for url in [
        "",
        "-bad",
        "ext::cmd",
        "fd::1",
        "ftp://example.com/o/r",
        "git://example.com/o/r",
        "file://host/path",
        "/tmp/repo",
        "https://example.com/o/../r",
        "https://example.com/o/%2e%2e/r",
        "https://example.com/o/%5cr",
        "git@host:../repo",
        "git@host:/repo",
        "git@-host:repo",
        "owner/repo/extra",
        "owner/ repo",
    ] {
        assert_eq!(
            validate_and_normalize_ws_clone_url(url, None)
                .unwrap_err()
                .reason,
            Reason::InvalidUrl,
            "{url}"
        );
    }
}

#[test]
fn ws_destinations_and_discard_enforce_boundaries() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let data = root.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&named).unwrap();
    let roots = vec![root.to_path_buf()];
    let check = |path: &Path| {
        validate_ws_clone_destination(path.to_str().unwrap(), None, &roots, &data, &named)
    };
    assert!(check(&root.join("new/repo")).is_ok());
    assert!(check(&named.join("repo")).is_ok());
    assert_eq!(
        check(root).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&data.join("state")).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&root.join("../escape")).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    let occupied = root.join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("user"), "keep").unwrap();
    assert_eq!(
        check(&occupied).unwrap_err().reason,
        Reason::DestinationNotEmpty
    );
    assert!(discard_partial_clone(&occupied, true, &roots, &data, &named).is_err());
    assert!(occupied.join("user").exists());
    let file = root.join("file");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(
        check(&file).unwrap_err().reason,
        Reason::DestinationNotDirectory
    );
    #[cfg(unix)]
    {
        let link = root.join("link");
        std::os::unix::fs::symlink(&occupied, &link).unwrap();
        assert_eq!(
            check(&link).unwrap_err().reason,
            Reason::DestinationOutsideAllowedRoots
        );
    }
    let partial = root.join("partial");
    std::fs::create_dir_all(partial.join(".git")).unwrap();
    discard_partial_clone(&partial, false, &roots, &data, &named).unwrap();
    assert!(partial.is_dir());
    assert_eq!(std::fs::read_dir(partial).unwrap().count(), 0);
}

#[test]
fn case_policy_resolves_existing_components_and_enforces_roots() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("Allowed");
    std::fs::create_dir(&root).unwrap();
    let data = base.join("DataDir");
    std::fs::create_dir(&data).unwrap();
    let named = data.join("projects");
    let roots = vec![root.clone(), base.clone()];
    let check = |p: &Path, insensitive| {
        validate_ws_clone_destination_with_policy(
            p.to_str().unwrap(),
            None,
            &roots,
            &data,
            &named,
            insensitive,
        )
    };
    let existing = root.join("myapp");
    std::fs::create_dir(&existing).unwrap();
    assert_eq!(check(&root.join("MyApp"), true).unwrap(), existing);
    std::fs::write(existing.join("file"), "x").unwrap();
    assert_eq!(
        check(&root.join("MyApp"), true).unwrap_err().reason,
        Reason::DestinationNotEmpty
    );
    std::fs::write(root.join("file"), "x").unwrap();
    assert_eq!(
        check(&root.join("FILE"), true).unwrap_err().reason,
        Reason::DestinationNotDirectory
    );
    // Use a non-existent root so host filesystem case behavior (APFS vs ext4) is never consulted.
    let virtual_roots = vec![base.join("Allowed2")];
    let lower = base.join("allowed2/repo");
    assert!(
        validate_ws_clone_destination_with_policy(
            lower.to_str().unwrap(),
            None,
            &virtual_roots,
            &data,
            &named,
            true
        )
        .is_ok()
    );
    assert_eq!(
        validate_ws_clone_destination_with_policy(
            lower.to_str().unwrap(),
            None,
            &virtual_roots,
            &data,
            &named,
            false
        )
        .unwrap_err()
        .reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&base.join("datadir/threads/x"), true)
            .unwrap_err()
            .reason,
        Reason::DestinationOutsideAllowedRoots
    );
    #[cfg(unix)]
    {
        let outside = base.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        for policy in [false, true] {
            assert_eq!(
                validate_ws_clone_destination_with_policy(
                    root.join("link/repo").to_str().unwrap(),
                    None,
                    std::slice::from_ref(&root),
                    &data,
                    &named,
                    policy
                )
                .unwrap_err()
                .reason,
                Reason::DestinationOutsideAllowedRoots
            );
        }
    }
}

#[test]
fn hidden_home_destinations_are_refused_except_projects_and_explicit_roots() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let data = home.join(".goat2");
    let named = data.join("projects");
    std::fs::create_dir_all(&named).unwrap();
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let roots = default_clone_allowed_roots(&named, Some(home));
    let check = |path: &Path| {
        validate_ws_clone_destination(path.to_str().unwrap(), Some(home), &roots, &data, &named)
    };
    for path in [
        ".config/repo",
        ".codex/worktrees/repo",
        ".cache/repo",
        "Library/repo",
        "library/Application Support/repo",
    ] {
        let error = check(&home.join(path)).unwrap_err();
        assert_eq!(
            error.reason,
            Reason::DestinationOutsideAllowedRoots,
            "{path}"
        );
        assert!(
            error.detail.contains(&home.display().to_string()),
            "{path}: {}",
            error.detail
        );
        assert!(
            error.detail.contains(&named.display().to_string()),
            "{path}: {}",
            error.detail
        );
        assert!(
            error.detail.contains("hidden home"),
            "{path}: {}",
            error.detail
        );
    }
    for path in [
        ".ssh/repo",
        ".goat/repo",
        ".goat2/repo",
        ".goat2/threads/repo",
    ] {
        let error = check(&home.join(path)).unwrap_err();
        assert_eq!(
            error.reason,
            Reason::DestinationOutsideAllowedRoots,
            "{path}"
        );
        assert!(
            error.detail.contains("refused because it falls inside"),
            "{path}: {}",
            error.detail
        );
    }
    assert!(check(&named.join("my-repo")).is_ok());
    assert!(check(&home.join("Developer/my-repo")).is_ok());
    #[cfg(unix)]
    {
        std::fs::create_dir(home.join("dev")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("dev/sneaky")).unwrap();
        assert_eq!(
            check(&home.join("dev/sneaky/repo")).unwrap_err().reason,
            Reason::DestinationOutsideAllowedRoots
        );
    }
    // Non-denied hidden roots remain usable when explicitly configured.
    let explicit_hidden = vec![home.join(".custom-hidden-root")];
    assert!(
        validate_ws_clone_destination(
            home.join(".custom-hidden-root/repo").to_str().unwrap(),
            Some(home),
            &explicit_hidden,
            &data,
            &named
        )
        .is_ok()
    );
    // Hard-denylisted credential stores can NEVER be overridden by explicit allowed roots.
    let explicit_ssh = vec![home.join(".ssh")];
    assert_eq!(
        validate_ws_clone_destination(
            home.join(".ssh/repo").to_str().unwrap(),
            Some(home),
            &explicit_ssh,
            &data,
            &named
        )
        .unwrap_err()
        .reason,
        Reason::DestinationOutsideAllowedRoots
    );
}

#[tokio::test]
async fn ws_refusal_after_admission_preserves_unrelated_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    let permit = admit_clone(&input(json!({"remoteUrl": "https://example.com/a/b", "destinationPath": dest.display().to_string()})), None).unwrap();
    std::fs::create_dir_all(dest.join(".git")).unwrap();
    std::fs::write(dest.join("keep.txt"), "keep").unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let result = execute_ws_clone_with_cleanup(
        permit,
        CloneOptions::default(),
        rx,
        vec![tmp.path().to_path_buf()],
        tmp.path().join("data"),
        tmp.path().join("data/projects"),
    )
    .await;
    assert_eq!(result.unwrap_err().0.effect, CloneEffect::None);
    assert!(dest.join(".git").is_dir());
    assert!(dest.join("keep.txt").is_file());
}

#[tokio::test]
async fn local_clone_streams_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let source = source_repo(tmp.path());
    let bare = tmp.path().join("bare.git");
    git(
        tmp.path(),
        &["clone", "--bare", "-q", &source, bare.to_str().unwrap()],
    );
    let dest = tmp.path().join("dest");
    let progress = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = progress.clone();
    let options = CloneOptions {
        on_progress: Some(std::sync::Arc::new(move |line| {
            sink.lock().unwrap().push(line)
        })),
        ..Default::default()
    };
    clone_repository(&input(json!({"remoteUrl": format!("file://{}", bare.display()), "destinationPath": dest.display().to_string()})), None, options).await.unwrap();
    assert!(!progress.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pre_cancelled_clone_reports_ownership_of_its_new_folder() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let source = source_repo(tmp.path());
    let dest = tmp.path().join("dest");
    let permit = admit_clone(
        &input(json!({"remoteUrl": source, "destinationPath": dest.display().to_string()})),
        None,
    )
    .unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(true);
    let (error, created) =
        execute_admitted_clone_with_cancel(permit, CloneOptions::default(), Some(rx))
            .await
            .unwrap_err();
    assert_eq!(error.reason, Reason::Cancelled);
    assert!(created);
    assert!(dest.is_dir());
}
