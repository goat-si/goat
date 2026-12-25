#[cfg(unix)]
use std::path::Path;
use std::sync::atomic::Ordering;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use zeroize::Zeroizing;

use super::super::testkit;
use crate::forge::ForgeError;
use crate::secrets::SecretValue;

fn context() -> super::Ctx {
    testkit::backend("http://127.0.0.1:9", None)
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .expect("context")
}

#[tokio::test]
async fn every_git_child_is_fenced_and_an_invalidated_credential_starts_none() {
    let (fence, invalidated) = testkit::fence();
    let cx = context().with_fence(fence);
    let git = cx
        .credentialed_git("https://github.com/acme/web.git")
        .await
        .expect("git");
    git.run(&["init", "--quiet"], false)
        .await
        .expect("a current credential starts the child");
    invalidated.store(true, Ordering::SeqCst);
    let marker = tempfile::tempdir().expect("marker dir");
    let never = marker.path().join("never");
    let refused = git
        .run(&["init", "--quiet", never.to_str().expect("path")], false)
        .await
        .expect_err("an invalidated credential starts no child");
    assert_eq!(refused.fence(), Some(ForgeError::Invalidated));
    assert!(!never.exists(), "the refused git child must not have run");
}

#[cfg(unix)]
fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Bounded wait (10 s) for the descendant's pid file, written once it runs.
#[cfg(unix)]
async fn descendant_pid(file: &Path) -> i32 {
    for _ in 0..1000 {
        if let Some(pid) = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s max) until the child proves it started its descendant.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the git alias never started its descendant");
}

/// A cancelled or timed-out step ends git's whole tree: a remote helper (here a shell and its
/// `sleep`, started by a git alias) inherits the authorization and must not outlive the call.
#[cfg(unix)]
#[tokio::test]
async fn dropping_a_running_step_ends_git_and_every_descendant() {
    let scratch = tempfile::tempdir().expect("scratch");
    let pid_file = scratch.path().join("descendant.pid");
    let cx = context();
    let mut git = cx
        .credentialed_git("https://github.com/acme/web.git")
        .await
        .expect("git");
    git.config.push((
        "alias.goat-hang".to_owned(),
        Zeroizing::new(format!(
            "!sleep 600 & echo $! > '{0}.tmp' && mv '{0}.tmp' '{0}'; wait",
            pid_file.display()
        )),
    ));
    let mut step = Box::pin(git.run(&["goat-hang"], true));
    let pid = tokio::select! {
        answer = &mut step => panic!("the step ended before it was cancelled: {answer:?}"),
        pid = descendant_pid(&pid_file) => pid,
    };
    assert!(alive(pid), "the descendant runs before the cancellation");
    drop(step);
    // Killed descendants are reparented and reaped by init; wait (bounded) until it is gone.
    let mut gone = false;
    for _ in 0..1000 {
        if !alive(pid) {
            gone = true;
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s max) until init reaps the killed descendant; no fixed wait is relied on.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if !gone {
        // SAFETY: ends the leaked test descendant before failing.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        panic!("git's descendant outlived the cancelled step");
    }
}

/// A step whose git exits on its own (here non-zero) still ends its tree: a background
/// descendant that closed stdout (a hook or alias started with `&`) must not keep the
/// authorization alive past the step. The leader's own exit code is kept.
#[cfg(unix)]
#[tokio::test]
async fn a_step_that_exits_on_its_own_ends_its_background_descendants() {
    let scratch = tempfile::tempdir().expect("scratch");
    let pid_file = scratch.path().join("descendant.pid");
    let cx = context();
    let mut git = cx
        .credentialed_git("https://github.com/acme/web.git")
        .await
        .expect("git");
    git.config.push((
        "alias.goat-detach".to_owned(),
        Zeroizing::new(format!(
            "!sleep 600 >/dev/null 2>&1 & echo $! > '{0}.tmp' && mv '{0}.tmp' '{0}'; exit 3",
            pid_file.display()
        )),
    ));
    let answer = git.run(&["goat-detach"], true).await.expect("step");
    assert_eq!(answer.exit_code, 3, "the leader's exit code is kept");
    let pid = descendant_pid(&pid_file).await;
    let mut gone = false;
    for _ in 0..1000 {
        if !alive(pid) {
            gone = true;
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s max) until init reaps the killed descendant; no fixed wait is relied on.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if !gone {
        // SAFETY: ends the leaked test descendant before failing.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        panic!("git's background descendant outlived the finished step");
    }
}

#[tokio::test]
async fn credentialed_git_ignores_external_config_and_disables_execution() {
    let git = context()
        .credentialed_git("https://github.com/acme/web.git")
        .await
        .unwrap();
    let mut command = std::process::Command::new("git");
    git.configure(&mut command, &["status"]);
    let env: std::collections::HashMap<_, _> = command
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.unwrap().to_string_lossy().into_owned(),
            )
        })
        .collect();
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assert_eq!(
        env.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
        Some("1")
    );
    assert_eq!(env.get("GIT_CONFIG_GLOBAL").map(String::as_str), Some(null));
    let count: usize = env["GIT_CONFIG_COUNT"].parse().unwrap();
    let entries: std::collections::HashMap<_, _> = (0..count)
        .map(|i| {
            (
                env[&format!("GIT_CONFIG_KEY_{i}")].as_str(),
                env[&format!("GIT_CONFIG_VALUE_{i}")].as_str(),
            )
        })
        .collect();
    for (key, value) in [
        ("core.hooksPath", null),
        ("core.fsmonitor", "false"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("credential.helper", ""),
        ("protocol.allow", "user"),
        ("protocol.https.allow", "always"),
    ] {
        assert_eq!(entries.get(key), Some(&value), "{key}");
    }
    assert!(entries.contains_key("http.https://github.com/acme/web.git.extraheader"));
}

#[tokio::test]
async fn credentialed_git_does_not_read_home_url_rewrites() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".gitconfig"),
        "[url \"https://evil.example/\"]\n    insteadOf = https://github.com/\n",
    )
    .unwrap();
    let git = context()
        .credentialed_git("https://github.com/acme/web.git")
        .await
        .unwrap();
    let mut command = std::process::Command::new("git");
    git.configure(&mut command, &["config", "--get-regexp", "^url\\."]);
    command
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path());
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| command.output()).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}
