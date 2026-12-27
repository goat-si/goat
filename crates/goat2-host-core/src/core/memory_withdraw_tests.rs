//! P0-01.8 (GOAT 1 #3973): memory withdrawal from live engine sessions ([super::memory_withdraw]).
//! The fake engine records every EngineSession::withdraw_memory call and can hold or fail it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, InputMode, MemoryAccessCeiling, ModelSelection, ProviderInstanceId, RuntimeMode,
    ThreadId, ThreadKind,
};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::diagnostics::MemoryWithdrawalCounts;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript, WithdrawalMark};

fn seed_memory(data_dir: &Path) {
    let mem_root = data_dir.join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
}

async fn open_host(data_dir: &Path, opts: Option<HostOptions>) -> (Host, Arc<FakeEngine>) {
    seed_memory(data_dir);
    // Turns run until the test ends: each session stays live.
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
    let (store, _) = crate::store::LaneAStore::open(data_dir).unwrap();
    let host = Host::open(
        opts.unwrap_or_else(|| {
            HostOptions::new(data_dir.to_path_buf(), 1, "t".into(), "/tmp".into())
        }),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.inner.secrets.memory().rebuild_index().await.unwrap();
    (host, fake)
}

async fn new_thread(host: &Host, label: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("{label}-create"),
        kind: ThreadKind::User,
        title: Some(label.into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn send_input(host: &Host, thread: &ThreadId, label: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: format!("{thread}-{label}"),
        thread_id: thread.clone(),
        text: label.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
}

/// Sends one message and waits (bounded) until its turn runs on a live session; answers the
/// instructions that session started with.
async fn start_session(host: &Host, fake: &FakeEngine, thread: &ThreadId) -> String {
    let starts = fake.start_instructions().len();
    send_input(host, thread, "hello").await;
    until("the turn runs", || fake.active_turn(thread).is_some()).await;
    let started = fake.start_instructions();
    assert_eq!(started.len(), starts + 1, "one session start for {thread}");
    started[starts]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} within 10 s"));
}

async fn memory_off(host: &Host, id: &str) {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": id,
        "memoryEnabled": false
    }))
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), host.command(frame))
        .await
        .expect("the memory-off command answers")
        .unwrap();
}

fn withdrawals_of(
    fake: &FakeEngine,
    thread: &ThreadId,
) -> Vec<Option<crate::engine::Instructions>> {
    fake.withdrawals()
        .into_iter()
        .filter(|(t, _)| t == thread)
        .map(|(_, replacement)| replacement)
        .collect()
}

fn shutdowns_of(fake: &FakeEngine, thread: &ThreadId) -> usize {
    fake.calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == thread))
        .count()
}

/// Where the first shutdown of `thread`'s session sits among the fake's calls.
fn first_shutdown_of(fake: &FakeEngine, thread: &ThreadId) -> usize {
    fake.calls()
        .iter()
        .position(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == thread))
        .expect("a shutdown")
}

fn withdrawal_marks_of(fake: &FakeEngine, thread: &ThreadId) -> Vec<WithdrawalMark> {
    fake.withdrawal_marks()
        .into_iter()
        .filter(|mark| &mark.thread_id == thread)
        .collect()
}

/// Review R1 P2-1: the restart before the next turn reaches the actor before
/// Msg::WithdrawMemory (here the ceiling moves in the memory service, which sends no message).
/// The stop still withdraws first: exactly one withdraw_memory, answered before the shutdown.
#[tokio::test]
async fn a_restart_before_the_withdraw_message_withdraws_once_before_the_stop() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    let thread = new_thread(&host, "withdraw-restart").await;
    let started = start_session(&host, &fake, &thread).await;
    host.inner
        .secrets
        .memory()
        .set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    assert!(fake.finish_turn(&thread, "done"));
    send_input(&host, &thread, "again").await;
    until("the next turn runs on a fresh session", || {
        fake.start_instructions().len() == 2 && fake.active_turn(&thread).is_some()
    })
    .await;
    let marks = withdrawal_marks_of(&fake, &thread);
    assert_eq!(marks.len(), 1, "one withdrawal before the stop: {marks:?}");
    let shutdown = first_shutdown_of(&fake, &thread);
    assert!(
        marks[0]
            .answered
            .is_some_and(|answered| answered <= shutdown),
        "the withdrawal answered before the shutdown: {marks:?}, shutdown at {shutdown}"
    );
    assert_memory_free(&withdrawals_of(&fake, &thread)[0], &started);
    assert_eq!(host.memory_withdrawals(), MemoryWithdrawalCounts::default());
    host.shutdown().await;
}

/// Review R1 P2-1: a restart while the withdrawal is in flight waits for it: the engine gets no
/// shutdown (which would cancel its entry write) until the withdrawal answers, and no second
/// withdrawal starts.
#[tokio::test]
async fn a_restart_waits_for_the_withdrawal_in_flight_before_the_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    let thread = new_thread(&host, "withdraw-in-flight").await;
    start_session(&host, &fake, &thread).await;
    let held = fake.hold_withdrawals(&thread);
    memory_off(&host, "withdraw-in-flight-off").await;
    until("the withdrawal reaches the engine", || {
        fake.withdrawals_waiting(&thread) == 1
    })
    .await;
    assert!(fake.finish_turn(&thread, "done"));
    send_input(&host, &thread, "again").await;
    // The restart is due now; it must not stop the session while the withdrawal is held.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        shutdowns_of(&fake, &thread),
        0,
        "no shutdown while the withdrawal is in flight"
    );
    held.release();
    until("the next turn runs on a fresh session", || {
        fake.start_instructions().len() == 2 && fake.active_turn(&thread).is_some()
    })
    .await;
    let marks = withdrawal_marks_of(&fake, &thread);
    assert_eq!(marks.len(), 1, "one withdrawal: {marks:?}");
    let shutdown = first_shutdown_of(&fake, &thread);
    assert!(
        marks[0]
            .answered
            .is_some_and(|answered| answered <= shutdown),
        "the withdrawal answered before the shutdown: {marks:?}, shutdown at {shutdown}"
    );
    assert_eq!(host.memory_withdrawals(), MemoryWithdrawalCounts::default());
    host.shutdown().await;
}

/// The session's instructions built without memory: what it started with, less the trailing
/// memory block.
fn assert_memory_free(replacement: &Option<crate::engine::Instructions>, started: &str) {
    let text = replacement
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .expect("a replacement");
    assert!(
        !text.contains("<goat_memory") && !text.contains("Prefers Rust"),
        "{text}"
    );
    assert!(
        started.starts_with(&text)
            && started[text.len()..]
                .trim_start()
                .starts_with("<goat_memory"),
        "the replacement is the session's instructions less the memory block:\n{text}\n---\n{started}"
    );
    assert_eq!(
        replacement
            .as_ref()
            .and_then(|i| i.first_message_preamble.clone()),
        None
    );
}

/// Memory off: each live session that started with memory withdraws it exactly once, with its
/// instructions built without memory; a session without memory is not called. The command
/// answers while a withdrawal is still held in the engine, and the count shows it pending until
/// it answers.
#[tokio::test]
async fn memory_off_withdraws_each_live_session_with_memory_once_without_waiting_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    let a = new_thread(&host, "withdraw-a").await;
    let b = new_thread(&host, "withdraw-b").await;
    let plain = new_thread(&host, "withdraw-plain").await;
    host.set_thread_ceiling(plain.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    let a_started = start_session(&host, &fake, &a).await;
    let b_started = start_session(&host, &fake, &b).await;
    let plain_started = start_session(&host, &fake, &plain).await;
    assert!(a_started.contains("<goat_memory") && b_started.contains("<goat_memory"));
    assert!(!plain_started.contains("<goat_memory"), "{plain_started}");

    let held = fake.hold_withdrawals(&a);
    memory_off(&host, "withdraw-off").await;
    until("a's withdrawal reaches the engine", || {
        fake.withdrawals_waiting(&a) == 1
    })
    .await;
    until("b's withdrawal ends", || {
        withdrawals_of(&fake, &b).len() == 1 && host.memory_withdrawals().pending == 1
    })
    .await;
    assert_eq!(
        host.memory_withdrawals(),
        MemoryWithdrawalCounts {
            pending: 1,
            failed: 0
        },
        "a is pending while the command has answered"
    );
    held.release();
    until("a's withdrawal ends", || {
        host.memory_withdrawals() == MemoryWithdrawalCounts::default()
    })
    .await;

    let a_calls = withdrawals_of(&fake, &a);
    let b_calls = withdrawals_of(&fake, &b);
    assert_eq!((a_calls.len(), b_calls.len()), (1, 1));
    assert_memory_free(&a_calls[0], &a_started);
    assert_memory_free(&b_calls[0], &b_started);
    assert!(
        withdrawals_of(&fake, &plain).is_empty(),
        "no memory, nothing to withdraw"
    );
    assert_eq!(
        shutdowns_of(&fake, &a) + shutdowns_of(&fake, &b),
        0,
        "both answered: no stop"
    );
    host.shutdown().await;
}

/// A withdrawal held in one engine never delays another's; at the bound the held one counts as
/// failed and its session is stopped, the other session stays.
#[tokio::test]
async fn a_held_withdrawal_never_delays_another_and_stops_its_session_at_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    host.inner
        .secrets
        .memory_withdrawals()
        .set_bound(Duration::from_secs(5));
    let slow = new_thread(&host, "withdraw-slow").await;
    let quick = new_thread(&host, "withdraw-quick").await;
    start_session(&host, &fake, &slow).await;
    start_session(&host, &fake, &quick).await;
    let _held = fake.hold_withdrawals(&slow);
    memory_off(&host, "withdraw-bound-off").await;
    // The held call has reached the engine before anything is judged.
    until("slow's withdrawal reaches the engine", || {
        fake.withdrawals_waiting(&slow) == 1
    })
    .await;
    until("quick's withdrawal ends while slow's is held", || {
        withdrawals_of(&fake, &quick).len() == 1 && host.memory_withdrawals().pending == 1
    })
    .await;
    assert_eq!(fake.withdrawals_waiting(&slow), 1, "slow is still held");
    until("slow times out", || host.memory_withdrawals().failed == 1).await;
    until("slow's session stops", || shutdowns_of(&fake, &slow) == 1).await;
    assert_eq!(
        host.memory_withdrawals(),
        MemoryWithdrawalCounts {
            pending: 0,
            failed: 1
        }
    );
    assert_eq!(shutdowns_of(&fake, &quick), 0, "quick's session stays");
    host.shutdown().await;
}

/// An engine that answers an error: counted failed, its session stopped.
#[tokio::test]
async fn a_failed_withdrawal_counts_as_failed_and_stops_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    let thread = new_thread(&host, "withdraw-fail").await;
    start_session(&host, &fake, &thread).await;
    fake.fail_withdrawals(&thread, true);
    memory_off(&host, "withdraw-fail-off").await;
    until("the session stops", || shutdowns_of(&fake, &thread) == 1).await;
    assert_eq!(
        host.memory_withdrawals(),
        MemoryWithdrawalCounts {
            pending: 0,
            failed: 1
        }
    );
    assert_eq!(withdrawals_of(&fake, &thread).len(), 1);
    // The host.diagnostics snapshot (MCP host.diagnostics, the WS diagnostics read) carries it.
    let snapshot = WsHost::diagnostics_snapshot(&host, Default::default())
        .await
        .expect("diagnostics");
    assert_eq!(
        snapshot.memory_withdrawals,
        Some(MemoryWithdrawalCounts {
            pending: 0,
            failed: 1
        })
    );
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["memoryWithdrawals"],
        serde_json::json!({ "pending": 0, "failed": 1 })
    );
    host.shutdown().await;
}

/// A ceiling change withdraws that thread's session only.
#[tokio::test]
async fn a_ceiling_change_withdraws_that_threads_session() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path(), None).await;
    let narrowed = new_thread(&host, "withdraw-ceiling").await;
    let other = new_thread(&host, "withdraw-ceiling-other").await;
    let started = start_session(&host, &fake, &narrowed).await;
    start_session(&host, &fake, &other).await;
    host.set_thread_ceiling(narrowed.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    until("the withdrawal ends", || {
        withdrawals_of(&fake, &narrowed).len() == 1
            && host.memory_withdrawals() == MemoryWithdrawalCounts::default()
    })
    .await;
    assert_memory_free(&withdrawals_of(&fake, &narrowed)[0], &started);
    assert!(
        withdrawals_of(&fake, &other).is_empty(),
        "another thread's ceiling is unchanged"
    );
    host.shutdown().await;
}

/// A Dev import that turns memory off withdraws every live session's memory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dev_import_that_turns_memory_off_withdraws_live_memory() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let target = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec(&goat2_contracts::HostSettingsFile {
            version: goat2_contracts::HOST_SETTINGS_FILE_VERSION,
            settings: goat2_contracts::HostSettings {
                memory_enabled: false,
                ..Default::default()
            },
        })
        .unwrap(),
    )
    .unwrap();
    let mut opts = HostOptions::new(target.clone(), 1, "t".into(), "/tmp".into());
    opts.dev_data_dir = Some(dev_dir);
    let (host, fake) = open_host(&target, Some(opts)).await;
    let thread = new_thread(&host, "withdraw-import").await;
    let started = start_session(&host, &fake, &thread).await;
    assert!(started.contains("<goat_memory"), "{started}");
    host.import_from_dev().await.expect("the import runs");
    assert!(
        !host.inner.secrets.memory().is_enabled(),
        "the import turned memory off"
    );
    until("the withdrawal ends", || {
        withdrawals_of(&fake, &thread).len() == 1
            && host.memory_withdrawals() == MemoryWithdrawalCounts::default()
    })
    .await;
    assert_memory_free(&withdrawals_of(&fake, &thread)[0], &started);
    host.shutdown().await;
}

fn production_sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut paths = Vec::new();
    for krate in std::fs::read_dir(crates).unwrap().flatten() {
        walk(&krate.path().join("src"), &mut paths);
    }
    paths
        .into_iter()
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            name != "tests.rs" && !name.ends_with("_tests.rs")
        })
        .filter_map(|path| {
            let source = std::fs::read_to_string(&path).ok()?;
            // The production part: up to the first inline top-level test module.
            let mut end = source.len();
            let mut at = 0;
            let mut lines = source.split_inclusive('\n').peekable();
            while let Some(line) = lines.next() {
                if line.trim_end() == "#[cfg(test)]"
                    && lines.peek().is_some_and(|next| {
                        next.starts_with("mod ") && next.trim_end().ends_with('{')
                    })
                {
                    end = at;
                    break;
                }
                at += line.len();
            }
            let code: String = source[..end]
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let rel = path
                .strip_prefix(crates)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            Some((rel, code))
        })
        .collect()
}

/// Every production path that turns memory off withdraws live memory once the change is stored
/// (the paths are listed by every_memory_turn_off_path_revokes_first), and memory ceilings are
/// set only through Host::set_thread_ceiling, which withdraws too.
#[test]
fn every_memory_turn_off_and_ceiling_path_withdraws_live_memory() {
    let sources = production_sources();
    for path in [
        "goat2-host-core/src/core/commands/execute_8_9_14.rs",
        "goat2-host-core/src/dev_import.rs",
    ] {
        let (_, code) = sources
            .iter()
            .find(|(rel, _)| rel == path)
            .expect("the source exists");
        assert!(
            code.contains(".withdraw_live_memory(None)"),
            "{path} can turn memory off but does not withdraw live memory"
        );
    }
    // The receiver forms every_memory_turn_off_path_revokes_first matches (`memory.`, also as
    // `inner.secrets.memory().` or a local binding, and `memory().`), plus a call by path.
    let ceiling_setters: Vec<&str> = sources
        .iter()
        .filter(|(_, code)| {
            code.contains("memory.set_thread_ceiling(")
                || code.contains("memory().set_thread_ceiling(")
                || code.contains("MemoryService::set_thread_ceiling(")
        })
        .map(|(rel, _)| rel.as_str())
        .collect();
    assert_eq!(
        ceiling_setters,
        ["goat2-host-core/src/core/memory_withdraw.rs"],
        "set memory ceilings through Host::set_thread_ceiling (it withdraws live memory)"
    );
}

/// Turning Dreaming approval on takes the memory send fence: while an automatic L1 write holds it
/// the change is refused, so no unreviewed write lands after the person was told approval is on.
#[tokio::test]
async fn dream_approval_turns_on_only_after_a_running_memory_write() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _fake) = open_host(dir.path(), None).await;
    let approval = |id: &str| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": id,
            "memoryDreamRequireL1Approval": true
        }))
        .unwrap()
    };
    let memory = host.inner.secrets.memory().clone();
    let writing = memory.send_fence_read().await;
    let refused = tokio::time::timeout(Duration::from_secs(10), host.command(approval("on-1")))
        .await
        .expect("the approval command answers");
    assert!(refused.is_err());
    assert!(!memory.dream_require_l1_approval());
    assert!(!host.inner.settings.get().memory_dream_require_l1_approval);
    drop(writing);
    host.command(approval("on-2")).await.unwrap();
    assert!(memory.dream_require_l1_approval());
}
