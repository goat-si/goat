use std::sync::{Arc, Mutex};

use goat2_contracts::{
    GitActionProgressEvent, GitActionProgressPhase, GitActionProgressStream, GitStackedAction,
};

use super::progress::{ACTIVE_GIT_ACTION_PROGRESS, GitActionProgressSink};
use super::upstream_tests::{repo, run};
use super::*;

struct NoPr;

#[async_trait]
impl ForgePrDriver for NoPr {
    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        _: &Path,
        _: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        panic!("PR not requested")
    }
}

#[cfg(unix)]
fn write_executable_hook(repo_dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hook = repo_dir.join(".git").join("hooks").join(name);
    std::fs::write(&hook, body).expect("write hook");
    let mut perms = std::fs::metadata(&hook).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook, perms).expect("chmod");
}

#[cfg(unix)]
#[tokio::test]
async fn commit_and_push_stream_hook_lifecycle_without_leaking_push_remote_text() {
    let (_dir, _bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/hooks"]);
    let gate_dir = tempfile::TempDir::new().expect("gate tempdir");
    let release_file = gate_dir.path().join("release_pre_commit");
    // Keep pre-commit alive until the sink receives its stderr lines so `child_exit` cannot race
    // async stderr pipe draining under parallel test CPU load.
    write_executable_hook(
        &work,
        "pre-commit",
        &format!(
            "#!/bin/sh\nprintf '\\033[32mlint stdout ok\\033[0m\\n'\nprintf 'hook stderr note\\n' >&2\nwhile [ ! -f '{}' ]; do sleep 0.01; done\nexit 0\n",
            release_file.display()
        ),
    );
    write_executable_hook(
        &work,
        "pre-push",
        "#!/bin/sh\nprintf 'pre-push checking refs\\n' >&2\nexit 0\n",
    );
    std::fs::write(work.join("hooked.txt"), "hello hooks\n").expect("write file");

    let events = Arc::new(Mutex::new(Vec::<GitActionProgressEvent>::new()));
    let captured = Arc::clone(&events);
    let release_path = release_file.clone();
    let sink: GitActionProgressSink = Arc::new(move |ev| {
        if matches!(
            &ev,
            GitActionProgressEvent::HookOutput { text, .. } if text == "hook stderr note"
        ) {
            let _ = std::fs::write(&release_path, "go");
        }
        captured.lock().expect("lock").push(ev);
    });

    let result = ACTIVE_GIT_ACTION_PROGRESS
        .scope(
            sink,
            run_stacked_action(
                &Git::default(),
                &NoPr,
                StackedActionInput {
                    cwd: work.clone(),
                    action: GitStackedAction::CommitPush,
                    commit_message: Some("feat: verify hook progress".to_owned()),
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
            ),
        )
        .await
        .expect("commit_push succeeds");
    assert_eq!(result.commit.status, GitCommitStepStatus::Created);
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);

    let events = events.lock().expect("lock").clone();
    assert!(matches!(
        events.first(),
        Some(GitActionProgressEvent::ActionStarted { phases })
            if phases == &vec![GitActionProgressPhase::Commit, GitActionProgressPhase::Push]
    ));

    let pre_commit_start = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookStarted { hook_name } if hook_name == "pre-commit"))
        .unwrap_or_else(|| panic!("pre-commit hook_started missing: {events:#?}"));
    // Git redirects pre-commit hook stdout into stderr (`stdout_to_stderr`), while git's own
    // commit summary prints on stdout; both arrive via `HookOutput`.
    let pre_commit_stdout = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookOutput { hook_name: Some(h), text, .. } if h == "pre-commit" && text == "lint stdout ok"))
        .unwrap_or_else(|| panic!("pre-commit ANSI-stripped line missing: {events:#?}"));
    let pre_commit_stderr = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookOutput { hook_name: Some(h), stream: GitActionProgressStream::Stderr, text } if h == "pre-commit" && text == "hook stderr note"))
        .unwrap_or_else(|| panic!("pre-commit stderr line missing: {events:#?}"));
    let pre_commit_finish = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookFinished { hook_name, exit_code: Some(0), .. } if hook_name == "pre-commit"))
        .unwrap_or_else(|| panic!("pre-commit hook_finished missing: {events:#?}"));
    assert!(pre_commit_start < pre_commit_stdout);
    assert!(pre_commit_stdout < pre_commit_finish);
    assert!(pre_commit_stderr < pre_commit_finish);
    assert!(
        events.iter().any(|e| matches!(
            e,
            GitActionProgressEvent::HookOutput {
                stream: GitActionProgressStream::Stdout,
                text,
                ..
            } if text.contains("feat: verify hook progress")
        )),
        "expected git commit stdout line in events: {events:#?}"
    );

    let push_phase = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::PhaseStarted { phase: GitActionProgressPhase::Push, label } if label == "Pushing..."))
        .unwrap_or_else(|| panic!("push phase_started missing: {events:#?}"));
    let pre_push_start = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookStarted { hook_name } if hook_name == "pre-push"))
        .unwrap_or_else(|| panic!("pre-push hook_started missing: {events:#?}"));
    let pre_push_finish = events
        .iter()
        .position(|e| matches!(e, GitActionProgressEvent::HookFinished { hook_name, exit_code: Some(0), .. } if hook_name == "pre-push"))
        .unwrap_or_else(|| panic!("pre-push hook_finished missing: {events:#?}"));
    assert!(pre_commit_finish < push_phase);
    assert!(push_phase < pre_push_start);
    assert!(pre_push_start < pre_push_finish);

    // Push must never stream remote URLs or remote server messages as HookOutput.
    for ev in &events[push_phase..] {
        assert!(
            !matches!(ev, GitActionProgressEvent::HookOutput { .. }),
            "push must not stream HookOutput lines: {ev:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn hook_output_redacts_credentials_fail_closed() {
    let (_dir, _bare, work) = repo();
    write_executable_hook(
        &work,
        "pre-commit",
        "#!/bin/sh\nprintf 'Authorization: Bearer ghp_1234567890abcdefghijklmnop\\n' >&2\nexit 0\n",
    );
    std::fs::write(work.join("secret_test.txt"), "data\n").expect("write");

    let events = Arc::new(Mutex::new(Vec::<GitActionProgressEvent>::new()));
    let captured = Arc::clone(&events);
    let sink: GitActionProgressSink = Arc::new(move |ev| {
        captured.lock().expect("lock").push(ev);
    });

    ACTIVE_GIT_ACTION_PROGRESS
        .scope(
            sink,
            run_stacked_action(
                &Git::default(),
                &NoPr,
                StackedActionInput {
                    cwd: work.clone(),
                    action: GitStackedAction::Commit,
                    commit_message: Some("feat: redact secret".to_owned()),
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
            ),
        )
        .await
        .expect("commit succeeds");

    let events = events.lock().expect("lock").clone();
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookOutput { text, .. } if text == "***"
    )));
    for ev in &events {
        if let GitActionProgressEvent::HookOutput { text, .. } = ev {
            assert!(
                !text.contains("ghp_1234567890abcdefghijklmnop"),
                "secret leaked in HookOutput: {text}"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn failing_pre_commit_hook_emits_output_and_non_zero_exit_code() {
    let (_dir, _bare, work) = repo();
    write_executable_hook(
        &work,
        "pre-commit",
        "#!/bin/sh\nprintf 'lint failed on line 10\\n' >&2\nexit 1\n",
    );
    std::fs::write(work.join("broken.txt"), "bad\n").expect("write");

    let events = Arc::new(Mutex::new(Vec::<GitActionProgressEvent>::new()));
    let captured = Arc::clone(&events);
    let sink: GitActionProgressSink = Arc::new(move |ev| {
        captured.lock().expect("lock").push(ev);
    });

    let err = ACTIVE_GIT_ACTION_PROGRESS
        .scope(
            sink,
            run_stacked_action(
                &Git::default(),
                &NoPr,
                StackedActionInput {
                    cwd: work.clone(),
                    action: GitStackedAction::Commit,
                    commit_message: Some("feat: blocked by hook".to_owned()),
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
            ),
        )
        .await
        .expect_err("failing hook must fail commit");
    assert!(matches!(err.error, GitActionError::GitFailed(_)));

    let events = events.lock().expect("lock").clone();
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookOutput { text, .. } if text == "lint failed on line 10"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookFinished { hook_name, exit_code: Some(1), .. } if hook_name == "pre-commit"
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn fast_ungated_pre_commit_hook_emits_lifecycle_and_sanitized_output() {
    let (_dir, _bare, work) = repo();
    write_executable_hook(
        &work,
        "pre-commit",
        "#!/bin/sh\nprintf '\\033[33mfast hook line\\033[0m\\n' >&2\nexit 0\n",
    );
    std::fs::write(work.join("fast.txt"), "fast\n").expect("write");

    let events = Arc::new(Mutex::new(Vec::<GitActionProgressEvent>::new()));
    let captured = Arc::clone(&events);
    let sink: GitActionProgressSink = Arc::new(move |ev| {
        captured.lock().expect("lock").push(ev);
    });

    ACTIVE_GIT_ACTION_PROGRESS
        .scope(
            sink,
            run_stacked_action(
                &Git::default(),
                &NoPr,
                StackedActionInput {
                    cwd: work.clone(),
                    action: GitStackedAction::Commit,
                    commit_message: Some("feat: fast hook".to_owned()),
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
            ),
        )
        .await
        .expect("commit succeeds");

    let events = events.lock().expect("lock").clone();
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookStarted { hook_name } if hook_name == "pre-commit"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookOutput { text, .. } if text == "fast hook line"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        GitActionProgressEvent::HookFinished { hook_name, exit_code: Some(0), .. } if hook_name == "pre-commit"
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn revoked_admission_check_while_waiting_on_repo_lock_fences_mutation() {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::progress::{ACTIVE_GIT_ACTION_ADMISSION_CHECK, GitActionAdmissionCheck};
    use crate::forge::host::{ForgeHost, ForgeHostConfig, ForgeHostError};

    let (_dir, _bare, work) = repo();
    let gate_dir = tempfile::TempDir::new().expect("gate dir");
    let ready_file = gate_dir.path().join("ready");
    let release_file = gate_dir.path().join("release");
    write_executable_hook(
        &work,
        "pre-commit",
        &format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.01; done\nexit 0\n",
            ready_file.display(),
            release_file.display()
        ),
    );
    std::fs::write(work.join("first.txt"), "first\n").expect("write first");
    std::fs::write(work.join("second.txt"), "second\n").expect("write second");

    let forge_dir = tempfile::TempDir::new().expect("forge dir");
    let forge = ForgeHost::open(
        forge_dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            git: Git::default(),
            ..Default::default()
        }),
        None,
    );

    let first_forge = Arc::clone(&forge);
    let first_cwd = work.clone();
    let first_task = tokio::spawn(async move {
        first_forge
            .git_run_action(
                StackedActionInput {
                    cwd: first_cwd,
                    action: GitStackedAction::Commit,
                    commit_message: Some("first commit".to_owned()),
                    feature_branch: false,
                    branch_name: None,
                    file_paths: Some(vec!["first.txt".to_owned()]),
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
                None,
            )
            .await
    });

    // Wait until the first commit's hook proves it holds the per-repo lock.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !ready_file.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first hook should start");

    let allowed = Arc::new(AtomicBool::new(true));
    let check_allowed = Arc::clone(&allowed);
    let admission_check: GitActionAdmissionCheck =
        Arc::new(move || check_allowed.load(Ordering::SeqCst));
    let second_forge = Arc::clone(&forge);
    let second_cwd = work.clone();
    let second_task = tokio::spawn(async move {
        ACTIVE_GIT_ACTION_ADMISSION_CHECK
            .scope(
                admission_check,
                second_forge.git_run_action(
                    StackedActionInput {
                        cwd: second_cwd,
                        action: GitStackedAction::Commit,
                        commit_message: Some("revoked queued commit".to_owned()),
                        feature_branch: false,
                        branch_name: None,
                        file_paths: Some(vec!["second.txt".to_owned()]),
                        pr_title: None,
                        pr_body: None,
                        pr_base_branch: None,
                        pr_template_path: None,
                        pr_target_parent: false,
                        validated_fork_target: None,
                        pr_draft: false,
                    },
                    None,
                ),
            )
            .await
    });

    // Yield briefly so the second task reaches `repo_lock.lock().await`, then revoke and release.
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    allowed.store(false, Ordering::SeqCst);
    std::fs::write(&release_file, "go").expect("release first hook");

    let first_res = first_task.await.expect("first join");
    assert!(
        first_res.is_ok(),
        "first commit must succeed: {first_res:?}"
    );

    let second_err = second_task
        .await
        .expect("second join")
        .expect_err("revoked queued commit must be refused before mutation");
    assert!(!second_err.mutated, "revoked action must not mutate");
    assert!(
        matches!(second_err.error, ForgeHostError::NotAllowed(_)),
        "expected NotAllowed, got {:?}",
        second_err.error
    );
    let log_out = std::process::Command::new("git")
        .current_dir(&work)
        .args(["log", "-1", "--pretty=%s"])
        .output()
        .expect("git log");
    assert_eq!(
        String::from_utf8_lossy(&log_out.stdout).trim(),
        "first commit"
    );
    let status_out = std::process::Command::new("git")
        .current_dir(&work)
        .args(["status", "--porcelain"])
        .output()
        .expect("git status");
    let status = String::from_utf8_lossy(&status_out.stdout);
    assert!(
        status.contains("?? second.txt"),
        "revoked commit must leave second.txt untracked: {status}"
    );
}
