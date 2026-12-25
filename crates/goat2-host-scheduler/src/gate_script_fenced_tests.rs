use goat2_engine_api::vault_fence::fence_for_this_thread;
use goat2_host_kit::fenced_start::test_support::FakeFence;

use super::*;

async fn gate(script: &str, folder: &Path, timeout_ms: u64) -> GateDecision {
    run_gate_script(GateExecutionRequest {
        task_id: "sched_1",
        firing_id: "fire_1",
        script,
        cwd: folder,
        timeout_ms: Some(timeout_ms),
        effective_runtime_mode: &RuntimeMode::FullAccess,
    })
    .await
}

fn said(text: &str) -> GateDecision {
    GateDecision::Proceed {
        output: Some(text.to_owned()),
    }
}

#[tokio::test]
async fn a_gate_runs_behind_the_fence_with_the_same_few_variables() {
    let dir = tempfile::tempdir().unwrap();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let script = "echo \"$TEST_BEHIND_THE_FENCE $GOAT_SCHEDULE_TASK_ID $GOAT_SCHEDULE_FIRING_ID\
        ${CARGO_MANIFEST_DIR:+ more}\"";
    assert_eq!(
        gate(script, dir.path(), 20_000).await,
        said("1 sched_1 fire_1")
    );
    let skipped = gate("exit 1", dir.path(), 20_000).await;
    assert!(matches!(skipped, GateDecision::SkipNoop { .. }));
    assert_eq!((fence.asked().len(), fence.starts().len()), (2, 2));
}

/// The launcher ends with 1, which from a script means that there is nothing to do.
#[tokio::test]
async fn a_refused_gate_has_failed_and_is_no_quiet_pass() {
    let dir = tempfile::tempdir().unwrap();
    for (fence, code) in [
        (
            FakeFence::refusing("installation_unusable"),
            "installation_unusable",
        ),
        (FakeFence::launcher_refuses(), "kernel_too_old"),
        (FakeFence::with_launcher("exit 1"), "without an answer"),
    ] {
        let (_fence, _seen) = fence.on_this_thread();
        match gate("touch ran", dir.path(), 20_000).await {
            GateDecision::Failed { error } => assert!(error.contains(code), "{error}"),
            other => panic!("{code}: {other:?}"),
        }
        assert!(!dir.path().join("ran").exists());
    }
}

#[tokio::test]
async fn the_limit_of_a_gate_starts_when_the_launcher_answered() {
    let dir = tempfile::tempdir().unwrap();
    let (_fence, _seen) = FakeFence::with_launcher("sleep 3").on_this_thread();
    assert_eq!(gate("echo work", dir.path(), 2_500).await, said("work"));
}

#[tokio::test]
async fn without_a_fence_a_gate_starts_as_it_did_before() {
    use std::os::unix::process::CommandExt;
    let _none = fence_for_this_thread(None);
    let dir = tempfile::tempdir().unwrap();
    let facts = "env | sort | cksum; [ -c /dev/stdin ] && echo null; \
        [ \"$(/bin/ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo leads";
    let mut before = std::process::Command::new("sh");
    before.args(["-c", facts]).current_dir(dir.path());
    before.stdin(Stdio::null()).process_group(0).env_clear();
    for key in [
        "PATH", "HOME", "TMPDIR", "TEMP", "TMP", "LANG", "LC_ALL", "TZ",
    ] {
        before.envs(std::env::var_os(key).map(|value| (key, value)));
    }
    before.env("GOAT_SCHEDULE_TASK_ID", "sched_1");
    before.env("GOAT_SCHEDULE_FIRING_ID", "fire_1");
    let output = before.output().unwrap();
    let before = String::from_utf8(output.stdout).unwrap();
    assert!(before.ends_with("null\nleads\n"), "{before}");
    assert_eq!(gate(facts, dir.path(), 20_000).await, said(before.trim()));
}
