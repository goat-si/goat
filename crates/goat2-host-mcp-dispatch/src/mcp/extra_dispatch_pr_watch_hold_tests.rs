//! Pull request watch updates and a running turn (owner bugs 2026-12-07, 2026-12-09): watch updates
//! never become queued follow-up rows while a turn runs. An engine that steers takes them steered
//! into the turn, one input for every update waiting then. Elsewhere (the tests below pin an engine
//! without steering) they wait in `pr-watches.json`, a newer state of a PR replaces its older
//! pending update, and the thread gets them together as one input when the turn ends. Delivery
//! stays exactly once across a restart, and unwatching drops a held update.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use goat2_contracts::{InputSource, LogEvent, PullRequestState, RuntimeMode, ThreadId};
use serde_json::{Value, json};

use super::test_support::*;
use super::tests::{check, empty_activity, forge_config, pr_detail, start_thread, watch_inputs};
use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::forge::protocol::{PullRequestActivity, PullRequestDetail, PullRequestRemark};
use crate::stall::StallRecorder;

fn url(number: u32) -> String {
    format!("https://github.com/acme/repo/pull/{number}")
}

#[derive(Clone, Default)]
struct Prs {
    prs: Arc<StdMutex<HashMap<u32, (PullRequestDetail, PullRequestActivity)>>>,
    /// Every activity read fails (a transient host error).
    fail_activity: Arc<std::sync::atomic::AtomicBool>,
}

impl Prs {
    fn add(&self, number: u32) {
        let summary = fallback_pr_summary(&parse_pr_url(&url(number)).unwrap());
        let detail = pr_detail(summary, vec![check("pending")]);
        let activity = empty_activity();
        self.prs.lock().unwrap().insert(number, (detail, activity));
    }
    fn edit(&self, number: u32, f: impl FnOnce(&mut PullRequestDetail, &mut PullRequestActivity)) {
        let mut prs = self.prs.lock().unwrap();
        let (detail, activity) = prs.get_mut(&number).unwrap();
        f(detail, activity);
    }
    fn get(&self, pr: &crate::forge::PullRequestRef) -> (PullRequestDetail, PullRequestActivity) {
        self.prs.lock().unwrap()[&pr.number.get()].clone()
    }
}

#[async_trait::async_trait]
impl crate::forge::ForgeBackend for Prs {
    async fn read_pull_request(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
        Ok(self.get(pr).0.summary)
    }
    async fn read_detail(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestDetail, crate::forge::ForgeBackendError> {
        Ok(self.get(pr).0)
    }
    async fn read_activity(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestActivity, crate::forge::ForgeBackendError> {
        if self.fail_activity.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Box::new(crate::forge::ForgeError::Transport));
        }
        Ok(self.get(pr).1)
    }
}

fn comment(id: &str, body: &str) -> PullRequestRemark {
    PullRequestRemark {
        id: id.into(),
        kind: "issue-comment".into(),
        author: Some(goat2_contracts::PullRequestActor {
            login: "reviewer".into(),
            name: None,
            avatar_url: None,
            is_bot: None,
        }),
        body: body.into(),
        created_at: "2099-01-01T00:00:00Z".into(),
        edited_at: None,
        url: None,
        path: None,
        review_state: None,
    }
}

async fn watch_host(numbers: &[u32]) -> (Prs, Host, FakeEngine, tempfile::TempDir) {
    let prs = Prs::default();
    for &number in numbers {
        prs.add(number);
    }
    let (host, engine, dir) =
        make_host_with_forge(None, None, Some(forge_config(prs.clone()))).await;
    (prs, host, engine, dir)
}

async fn reopen_watch_host(prs: &Prs, dir: &tempfile::TempDir, cwd: &str) -> Host {
    let opts = HostOptions {
        forge: Some(forge_config(prs.clone())),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_owned(), 2, "ui-token".into(), cwd.to_owned())
    };
    let store = reopen_store(dir.path()).await;
    Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap()
}

fn retain_human_remarks(host: &Host) {
    use goat2_contracts::PullRequestWatchWakeMode;
    host.settings_store()
        .update(|settings| {
            settings.pull_request_watch_policy.human_remarks =
                PullRequestWatchWakeMode::KeepAsContext
        })
        .unwrap();
}

async fn watch(host: &Host, caller: &Caller, number: u32) {
    let result = handle_host(
        host,
        caller,
        "pull_request.watch",
        json!({"url": url(number)}),
    )
    .await
    .unwrap();
    assert!(result.is_ok(), "{result:?}");
}

/// Queued inputs a host wake left waiting (the queue rows the owner saw).
fn queued_system_rows(host: &Host, tid: &ThreadId) -> usize {
    host.store().fold(tid).map_or(0, |fold| {
        fold.queued_inputs
            .iter()
            .filter(|q| matches!(q.source, InputSource::System))
            .count()
    })
}

async fn wait_for_watch_inputs(host: &Host, tid: &ThreadId, count: usize) {
    let start = Instant::now();
    while watch_inputs(host, tid).len() < count {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "expected {count} watch inputs, saw {:?}",
            watch_inputs(host, tid)
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core mcp/extra_dispatch_pr_watch_hold_tests.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_idle(host: &Host, tid: &ThreadId) {
    let start = Instant::now();
    // A run that is still starting shows as Queued with no active run yet.
    while host.store().card(tid).is_some_and(|card| {
        card.active_run_id.is_some()
            || matches!(
                card.status,
                goat2_contracts::ThreadStatus::Queued | goat2_contracts::ThreadStatus::Running
            )
    }) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the run never ended"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core mcp/extra_dispatch_pr_watch_hold_tests.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn watches_file(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join("pr-watches.json")
}

#[tokio::test]
async fn a_watch_update_the_engine_refuses_to_steer_waits_for_the_next_turn() {
    use goat2_engine_api::SteerResult;
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-refused", &cwd).await;
    watch(&host, &caller, 7).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    codex.push_steer_result(
        &tid,
        SteerResult::RefusedUnowned {
            reason: "not owned".into(),
        },
    );
    prs.edit(7, |detail, _| {
        detail.summary.state = PullRequestState::Merged
    });
    let start = Instant::now();
    while watch_inputs(&host, &tid).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the update was never sent"
        );
        crate::core::pr_watch::sweep(&host).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll until the update is sent
    }
    // Refused by the engine, the terminal update is not dropped: it waits as a follow-up row.
    assert_eq!(queued_system_rows(&host, &tid), 1);
    assert!(codex.finish_turn(&tid, "done"));
    let start = Instant::now();
    while !codex.calls().into_iter().any(|call| {
        matches!(call, crate::engine::fake::FakeCall::Turn { thread_id, texts, .. }
            if thread_id == tid && texts.iter().any(|t| t.contains("was merged")))
    }) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the update never ran"
        );
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll for the next turn
    }
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(watch_inputs(&host, &tid).len(), 1, "sent exactly once");
    host.shutdown().await;
}

#[tokio::test]
async fn watch_updates_steer_into_a_running_turn_as_one_block_exactly_once() {
    use goat2_contracts::{DeliveredAs, DeliveryOutcome};
    let (prs, host, codex, dir) = watch_host(&[7, 8]).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-steer", &cwd).await;
    watch(&host, &caller, 7).await;
    watch(&host, &caller, 8).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    prs.edit(8, |_, activity| {
        activity
            .comments
            .push(comment("c1", "Please rename the flag."))
    });
    // The turn may still be starting: a sweep then holds the updates, a later one steers them.
    let start = Instant::now();
    while watch_inputs(&host, &tid).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no update was steered"
        );
        crate::core::pr_watch::sweep(&host).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll until the steer lands
    }
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let inputs = watch_inputs(&host, &tid);
    assert_eq!(inputs.len(), 1, "both PRs in one input: {inputs:?}");
    assert!(crate::core::pr_watch::is_block(&inputs[0].0), "{inputs:?}");
    assert!(inputs[0].1.contains("Please rename the flag."));
    let steered = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .any(|line| {
            matches!(line.event, LogEvent::InputDelivered(d)
            if d.delivered_as == DeliveredAs::Steer && d.outcome == DeliveryOutcome::Accepted)
        });
    assert!(steered, "the block was steered into the running turn");
    assert_eq!(queued_system_rows(&host, &tid), 0);
    assert!(codex.active_turn(&tid).is_some(), "the turn kept running");
    let watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    assert!(
        watches
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["pending"].is_null()),
        "{watches}"
    );
    assert!(codex.finish_turn(&tid, "done"));
    wait_idle(&host, &tid).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(
        watch_inputs(&host, &tid).len(),
        1,
        "nothing is sent again after the turn"
    );
    host.shutdown().await;
}

/// A person's turn is not interrupted by routine watch news: a comment update waits and arrives
/// when the turn ends, while failed checks still steer into it at once.
#[tokio::test]
async fn a_comment_update_waits_for_the_persons_turn_while_failed_checks_steer() {
    use goat2_contracts::{DeliveredAs, DeliveryOutcome};
    let (prs, host, engine, dir) = watch_host(&[7, 8]).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &engine, "watch-person", &cwd).await;
    watch(&host, &caller, 7).await;
    watch(&host, &caller, 8).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let steered = |host: &Host| {
        host.store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter(|line| {
                matches!(&line.event, LogEvent::InputDelivered(d)
                    if d.delivered_as == DeliveredAs::Steer && d.outcome == DeliveryOutcome::Accepted)
            })
            .count()
    };
    // Failed checks steer into the person's turn (the turn may still be starting at first).
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    let start = Instant::now();
    while steered(&host) == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the failed checks were never steered"
        );
        crate::core::pr_watch::sweep(&host).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll until the steer lands
    }
    assert!(watch_inputs(&host, &tid)[0].1.contains("Checks failed"));
    // A comment while the same turn runs waits for it to end.
    prs.edit(8, |_, activity| {
        activity
            .comments
            .push(comment("c1", "Please rename the flag."))
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(watch_inputs(&host, &tid).len(), 1, "the comment waits");
    assert_eq!(steered(&host), 1);
    assert_eq!(queued_system_rows(&host, &tid), 0);
    assert!(engine.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 2).await;
    let inputs = watch_inputs(&host, &tid);
    assert!(
        inputs[1].1.contains("Please rename the flag."),
        "{inputs:?}"
    );
    assert_eq!(steered(&host), 1, "the comment arrived as its own turn");
    host.shutdown().await;
}

#[tokio::test]
async fn watch_context_waits_for_a_later_wake_without_repeating() {
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-context", &cwd).await;
    retain_human_remarks(&host);
    watch(&host, &caller, 7).await;
    prs.edit(7, |_, activity| {
        activity
            .comments
            .push(comment("held", "Please consider this."))
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert!(watch_inputs(&host, &tid).is_empty());
    let persisted = std::fs::read_to_string(watches_file(&host)).unwrap();
    assert_eq!(persisted.matches("Please consider this.").count(), 1);
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("success")]));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    let inputs = watch_inputs(&host, &tid);
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].1.contains("All 1 required check passed"));
    assert_eq!(inputs[0].1.matches("Please consider this.").count(), 1);
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(watch_inputs(&host, &tid).len(), 1);
}

#[tokio::test]
async fn retained_progress_reset_survives_repeated_busy_poll_rebuilds() {
    use goat2_contracts::PullRequestWatchWakeMode;
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-progress-rebuild", &cwd).await;
    host.settings_store()
        .update(|settings| {
            settings.pull_request_watch_policy.checks_failed =
                PullRequestWatchWakeMode::KeepAsContext
        })
        .unwrap();
    watch(&host, &caller, 7).await;
    let path = watches_file(&host);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved[0]["comment_wakes"] = json!(9);
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    prs.edit(7, |detail, activity| {
        detail.checks = Some(vec![check("failure")]);
        activity
            .comments
            .push(comment("comment", "Please review this."));
    });
    for _ in 0..3 {
        crate::core::pr_watch::sweep(&host).await.unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved[0]["comment_wakes"], 1, "{saved}");
        assert_eq!(saved[0]["pending"]["ended"], false, "{saved}");
        assert_eq!(
            saved[0]["retained_context"].as_array().unwrap().len(),
            1,
            "{saved}"
        );
    }
    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    let text = &watch_inputs(&host, &tid)[0].1;
    assert!(text.contains("Please review this."));
    assert!(text.contains("Checks failed"));
    assert!(!text.contains("stopped watching after 10"));
    host.shutdown().await;
}

#[tokio::test]
async fn retained_context_survives_rebuild_and_terminal_replacement() {
    let (prs, host, codex, dir) = watch_host(&[7, 8]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "context-rebuild", &cwd).await;
    retain_human_remarks(&host);
    for number in [7, 8] {
        watch(&host, &caller, number).await;
    }
    for number in [7, 8] {
        prs.edit(number, |detail, activity| {
            detail.checks = Some(vec![check("failure")]);
            activity
                .comments
                .push(comment("held", "Retain this comment."));
        });
    }
    crate::core::pr_watch::sweep(&host).await.unwrap();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let repeated: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    for watch in repeated.as_array().unwrap() {
        assert_eq!(
            watch["retained_context"].as_array().unwrap().len(),
            1,
            "{repeated}"
        );
    }
    for number in [7, 8] {
        prs.edit(number, |detail, activity| {
            detail.checks = Some(vec![check("success")]);
            activity.comments.clear();
        });
    }
    prs.edit(8, |detail, _| {
        detail.summary.state = PullRequestState::Closed
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let file: Value = serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    for watch in file.as_array().unwrap() {
        assert_eq!(
            watch["retained_context"]
                .to_string()
                .matches("Retain this comment.")
                .count(),
            1,
            "{file}"
        );
        assert_eq!(
            watch["pending"]["text"]
                .as_str()
                .unwrap()
                .matches("Retain this comment.")
                .count(),
            1,
            "{file}"
        );
    }
    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    let text = &watch_inputs(&host, &tid)[0].1;
    assert_eq!(text.matches("Retain this comment.").count(), 2, "{text}");
    host.shutdown().await;
}

#[tokio::test]
async fn retained_context_is_persisted_independently_before_restart() {
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "context-restart", &cwd).await;
    retain_human_remarks(&host);
    watch(&host, &caller, 7).await;
    prs.edit(7, |detail, activity| {
        detail.checks = Some(vec![check("failure")]);
        activity
            .comments
            .push(comment("restart", "Remember across restart."));
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    assert!(saved[0]["pending"].is_object());
    assert!(
        saved[0]["retained_context"]
            .to_string()
            .contains("Remember across restart."),
        "{saved}"
    );
    host.shutdown().await;
    drop(host);
    let persisted: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("pr-watches.json")).unwrap())
            .unwrap();
    assert!(
        persisted[0]["retained_context"]
            .to_string()
            .contains("Remember across restart.")
    );
    let restarted = reopen_watch_host(&prs, &dir, &cwd).await;
    restarted.start(&[]).await.unwrap();
    wait_idle(&restarted, &tid).await;
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    wait_for_watch_inputs(&restarted, &tid, 1).await;
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    let all = watch_inputs(&restarted, &tid);
    assert_eq!(
        all.iter()
            .map(|(_, text)| text.matches("Remember across restart.").count())
            .sum::<usize>(),
        1,
        "{all:?}"
    );
    restarted.shutdown().await;
}

#[tokio::test]
async fn watch_updates_wait_for_the_turn_and_arrive_as_one_block_with_the_newest_state() {
    let (prs, host, codex, dir) = watch_host(&[7, 8, 9]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-hold", &cwd).await;
    for number in [7, 8, 9] {
        watch(&host, &caller, number).await;
    }
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert!(watch_inputs(&host, &tid).is_empty());

    // Three PR events while the agent's turn runs.
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    prs.edit(8, |_, activity| {
        activity
            .comments
            .push(comment("c1", "Please rename the flag."))
    });
    prs.edit(9, |detail, _| {
        detail.summary.state = PullRequestState::Merged
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    // A newer state of PR 7 (a new head whose checks pass) replaces its older update.
    prs.edit(7, |detail, _| {
        detail.head_sha = Some("def".into());
        detail.checks = Some(vec![check("success")]);
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();

    assert!(
        watch_inputs(&host, &tid).is_empty(),
        "no watch update reaches the thread while its turn runs: {:?}",
        watch_inputs(&host, &tid)
    );
    assert_eq!(queued_system_rows(&host, &tid), 0);

    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    // Later sweeps add nothing: the block carried every update.
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let inputs = watch_inputs(&host, &tid);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    let text = &inputs[0].1;
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?} in {text}"))
    };
    assert!(at("pull request #7") < at("pull request #8"));
    assert!(at("pull request #8") < at("Pull request #9"));
    assert!(text.contains("All 1 required check passed on def."));
    assert!(!text.contains("Checks failed"), "{text}");
    assert!(text.contains("Please rename the flag."));
    assert!(text.contains("was merged, so GOAT stopped watching it."));
    assert_eq!(
        text.matches("End your turn when you are done").count(),
        1,
        "one closing note for the whole block: {text}"
    );
    let watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    assert_eq!(
        watches.as_array().unwrap().len(),
        2,
        "the merged PR's watch ended"
    );
    assert!(
        watches
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["pending"].is_null())
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_held_watch_update_is_delivered_once_across_a_restart() {
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-restart", &cwd).await;
    watch(&host, &caller, 7).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("success")]));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert!(
        watch_inputs(&host, &tid).is_empty(),
        "held while the turn runs"
    );
    let held: Value = serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    assert!(held[0]["pending"].is_object(), "the held update is on disk");
    host.shutdown().await;
    drop(host);

    let open = || reopen_watch_host(&prs, &dir, &cwd);
    let restarted = open().await;
    restarted.start(&[]).await.unwrap();
    wait_idle(&restarted, &tid).await;
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    wait_for_watch_inputs(&restarted, &tid, 1).await;
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    let inputs = watch_inputs(&restarted, &tid);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert!(inputs[0].1.contains("All 1 required check passed on abc."));

    // A crash after the thread took the update but before the watch recorded it: the file still
    // names the delivery. The next sweep records it and sends nothing again.
    let mut crashed = held.clone();
    crashed[0]["pending"]["batch"] = json!(inputs[0].0);
    std::fs::write(
        watches_file(&restarted),
        serde_json::to_vec(&crashed).unwrap(),
    )
    .unwrap();
    restarted.shutdown().await;
    drop(restarted);
    let again = open().await;
    again.start(&[]).await.unwrap();
    wait_idle(&again, &tid).await;
    crate::core::pr_watch::sweep(&again).await.unwrap();
    crate::core::pr_watch::sweep(&again).await.unwrap();
    assert_eq!(watch_inputs(&again, &tid).len(), 1);
    let watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&again)).unwrap()).unwrap();
    assert!(watches[0]["pending"].is_null(), "{watches}");
    assert!(
        watches[0]["delivered_wakes"]
            .as_array()
            .unwrap()
            .contains(&json!(inputs[0].0))
    );
    again.shutdown().await;
}

#[tokio::test]
async fn unwatching_drops_a_held_watch_update() {
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-unwatch", &cwd).await;
    watch(&host, &caller, 7).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let removed = handle_host(
        &host,
        &caller,
        "pull_request.unwatch",
        json!({"url": url(7)}),
    )
    .await
    .unwrap();
    assert!(matches!(removed, SurfaceResult::Ok { ref value, .. } if value["wasWatching"] == true));
    assert!(codex.finish_turn(&tid, "done"));
    wait_idle(&host, &tid).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core mcp/extra_dispatch_pr_watch_hold_tests.rs
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        watch_inputs(&host, &tid).is_empty(),
        "{:?}",
        watch_inputs(&host, &tid)
    );
    assert_eq!(queued_system_rows(&host, &tid), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn a_block_on_its_way_is_refused_once_one_of_its_prs_is_unwatched() {
    let (prs, host, codex, dir) = watch_host(&[7, 8]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-shared", &cwd).await;
    watch(&host, &caller, 7).await;
    watch(&host, &caller, 8).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    prs.edit(8, |detail, _| detail.checks = Some(vec![check("success")]));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    // Both updates are on their way to the thread as one input.
    let shared = "pr-watch:progress:shared";
    let mut watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    for w in watches.as_array_mut().unwrap() {
        w["pending"]["batch"] = json!(shared);
        w["pending"]["batch_of"] = json!(2);
    }
    std::fs::write(watches_file(&host), serde_json::to_vec(&watches).unwrap()).unwrap();
    assert!(crate::core::pr_watch::pending_wake(&host, &tid, shared).unwrap());
    let removed = handle_host(
        &host,
        &caller,
        "pull_request.unwatch",
        json!({"url": url(7)}),
    )
    .await
    .unwrap();
    assert!(removed.is_ok(), "{removed:?}");
    assert!(
        !crate::core::pr_watch::pending_wake(&host, &tid, shared).unwrap(),
        "the thread no longer takes a block that carries an unwatched PR"
    );
    // The turn ends: the remaining update goes alone, under a new id.
    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let inputs = watch_inputs(&host, &tid);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert!(inputs[0].1.contains("pull request #8"));
    assert!(!inputs[0].1.contains("pull request #7"), "{}", inputs[0].1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_activity_read_keeps_the_comments_of_a_waiting_update() {
    let (prs, host, codex, dir) = watch_host(&[7]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-read-fail", &cwd).await;
    watch(&host, &caller, 7).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.edit(7, |_, activity| {
        activity.comments.push(comment("c1", "Please add a test."))
    });
    crate::core::pr_watch::sweep(&host).await.unwrap();
    prs.fail_activity
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    watches[0]["retry_at_ms"] = json!(0);
    std::fs::write(watches_file(&host), serde_json::to_vec(&watches).unwrap()).unwrap();
    assert!(crate::core::pr_watch::sweep(&host).await.is_err());
    let watches: Value =
        serde_json::from_slice(&std::fs::read(watches_file(&host)).unwrap()).unwrap();
    assert!(
        watches[0]["pending"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("Please add a test.")),
        "{watches}"
    );
    assert!(codex.finish_turn(&tid, "done"));
    wait_for_watch_inputs(&host, &tid, 1).await;
    assert!(
        watch_inputs(&host, &tid)[0]
            .1
            .contains("Please add a test.")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_held_queue_takes_watch_updates_one_by_one_and_unwatch_cancels_just_one() {
    use goat2_contracts::InputChanged;
    let (prs, host, codex, dir) = watch_host(&[7, 8]).await;
    codex.without_steering();
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-held", &cwd).await;
    watch(&host, &caller, 7).await;
    watch(&host, &caller, 8).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    // A provider sign-out holds the queue with no run and keeps the watches.
    let (tx, rx) = tokio::sync::oneshot::channel();
    assert!(host.send(&tid, crate::core::actor::Msg::StopForProviderLogout(tx)));
    assert!(rx.await.unwrap());
    prs.edit(7, |detail, _| detail.checks = Some(vec![check("failure")]));
    prs.edit(8, |detail, _| detail.checks = Some(vec![check("success")]));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let inputs = watch_inputs(&host, &tid);
    assert_eq!(inputs.len(), 2, "one queued row per PR: {inputs:?}");
    assert!(
        inputs
            .iter()
            .all(|(id, _)| !crate::core::pr_watch::is_block(id))
    );
    assert_eq!(queued_system_rows(&host, &tid), 2);
    let parsed = parse_pr_url(&url(7)).unwrap();
    let pr7 = goat2_contracts::PullRequestRef {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
    };
    assert!(
        crate::core::pr_watch::unregister_ui(&host, &tid, &pr7)
            .await
            .unwrap()
    );
    let queued: Vec<String> = host
        .store()
        .fold(&tid)
        .unwrap()
        .queued_inputs
        .iter()
        .map(|q| q.text.clone())
        .collect();
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert!(queued[0].contains("pull request #8"));
    let cancelled = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..
                })
            )
        })
        .count();
    assert_eq!(cancelled, 1);
    host.shutdown().await;
}

#[path = "watch_batch_tests.rs"]
mod watch_batch_tests;
