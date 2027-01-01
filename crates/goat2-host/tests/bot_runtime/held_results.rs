//! Results of background work are held while the bot is silent on purpose
//! (`goat2_host_bot::bot::guards::held_results`).

use super::*;
use goat2_contracts::{ChildResultStatus, NotificationSource};
use goat2_host::bot::guards::held_results::held;

const RAW: &str = "Ported all 3 production axes from koreauni-gta into /srv/opengame at b7528d1e8805a3db66bb2d68c1b3aa9fc409cca9.";

fn fast(o: &mut HostOptions) {
    quiet(o);
    o.child_coalesce = Duration::ZERO;
    o.bot_guards.child_result_fallback_after = Duration::from_millis(1_500);
    o.bot_guards.child_result_streaming_grace = Duration::from_millis(500);
    o.bot_guards.child_result_hold_max = Duration::from_secs(120);
    o.bot_guards.child_failure_hold_max = Duration::from_secs(60);
    // A message that waits for its run through two looks counts as stuck, and a slow disk can hold up a run for a while.
    o.bot_guards.check_every = Duration::from_millis(300);
}

/// The person asks in Korean and the bot hands the work to these workers.
async fn delegated(t: &T, tasks: &[&str]) -> (ThreadId, Vec<ThreadId>) {
    let (_, id) = bot(t);
    say(t, &id, "ask", "관련 논문이랑 가이드도 찾아서 넣어줘").await;
    eventually("bot running", || running(t, &id)).await;
    let me = caller(t, &id).await;
    let mut workers = Vec::new();
    for task in tasks {
        workers.push(start_worker(t, &me, task).await);
    }
    t.fake.finish_turn(&id, "찾아서 넣어둘게요.");
    eventually("bot idle", || !running(t, &id)).await;
    for worker in &workers {
        eventually("worker running", || running(t, worker)).await;
    }
    (id, workers)
}

/// The worker ends, and its report starts a run of the bot.
async fn reports(t: &T, id: &ThreadId, worker: &ThreadId) {
    t.fake.finish_turn(worker, RAW);
    eventually("the report wakes the bot", || running(t, id)).await;
}

async fn ends_turn(t: &T, id: &ThreadId, answer: &str) {
    let ended = finished(t, id).len();
    t.fake.finish_turn(id, answer);
    // The end is in the log: a message sent now starts a run of its own.
    eventually("bot idle", || finished(t, id).len() > ended).await;
    settled(t, id).await;
}

fn results(t: &T, id: &ThreadId) -> Vec<UserNotified> {
    (notified(t, id).into_iter())
        .filter(|n| n.kind == NotifyKind::Result)
        .collect()
}

fn wakes(t: &T, id: &ThreadId) -> Vec<String> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.client_request_id.starts_with("held-results:") => {
                Some(i.text)
            }
            _ => None,
        })
        .collect()
}

async fn past_the_fallback() {
    // discipline-allow: test-fixed-sleep proves that no further line follows: an absence has no event to wait for
    tokio::time::sleep(Duration::from_millis(2_500)).await;
}

fn assert_short_lines(lines: &[UserNotified], workers: &[&ThreadId]) {
    assert_eq!(lines.len(), workers.len(), "{lines:?}");
    for (line, worker) in lines.iter().zip(workers) {
        assert_eq!(line.source, Some(NotificationSource::Fallback));
        assert!(
            !line.text.contains("koreauni") && !line.text.contains("b7528d1e"),
            "{line:?}"
        );
        assert!(!line.text.contains("finished"), "{line:?}");
        let work = line.work.as_ref().expect("names its work");
        assert_eq!(work.thread_id.as_ref(), Some(*worker));
    }
}

/// The reported conversation (2026-12-26): two workers report, the bot reads both and stays
/// silent because it started a third to merge them, and answers when that one is done.
#[tokio::test]
async fn results_the_bot_holds_for_chained_work_never_reach_the_person_raw() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["OpenGame 이식", "논문 조사"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    reports(&t, &id, &workers[1]).await;
    let me = caller(&t, &id).await;
    let merge = start_worker(&t, &me, "결과 합치기").await;
    ends_turn(&t, &id, "NO_REPLY").await;
    past_the_fallback().await;
    assert_eq!(results(&t, &id).len(), before, "{:?}", results(&t, &id));
    assert_eq!(held(&t.host, &id).len(), 2);
    assert!(wakes(&t, &id).is_empty());
    reports(&t, &id, &merge).await;
    ends_turn(&t, &id, "논문과 가이드를 문서에 넣었어요.").await;
    past_the_fallback().await;
    let told = results(&t, &id);
    assert_eq!(told.len(), before + 1, "{told:?}");
    assert_eq!(
        told.last().unwrap().text,
        "논문과 가이드를 문서에 넣었어요."
    );
    assert!(held(&t.host, &id).is_empty());
    assert!(wakes(&t, &id).is_empty());
}

#[tokio::test]
async fn several_held_results_get_one_wake_and_one_answer() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["OpenGame 이식", "논문 조사"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    for worker in &workers {
        reports(&t, &id, worker).await;
        ends_turn(&t, &id, "NO_REPLY").await;
    }
    eventually("the wake runs", || {
        !wakes(&t, &id).is_empty() && running(&t, &id)
    })
    .await;
    let wake = wakes(&t, &id).remove(0);
    assert!(workers.iter().all(|w| wake.contains(w.as_str())), "{wake}");
    assert!(!wake.contains("koreauni"), "{wake}");
    ends_turn(&t, &id, "둘 다 끝났어요.").await;
    past_the_fallback().await;
    let told = results(&t, &id);
    assert_eq!(told.len(), before + 1, "{told:?}");
    assert_eq!(told.last().unwrap().text, "둘 다 끝났어요.");
    assert_eq!(wakes(&t, &id).len(), 1);
    assert!(held(&t.host, &id).is_empty());
}

#[tokio::test]
async fn a_wake_without_an_answer_leaves_one_short_line_for_each_result() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["OpenGame 이식", "논문 조사"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    for worker in &workers {
        reports(&t, &id, worker).await;
        ends_turn(&t, &id, "NO_REPLY").await;
    }
    eventually("the wake runs", || {
        !wakes(&t, &id).is_empty() && running(&t, &id)
    })
    .await;
    ends_turn(&t, &id, "NO_REPLY").await;
    eventually("lines", || held(&t.host, &id).is_empty()).await;
    let told = results(&t, &id);
    assert_short_lines(&told[before..], &[&workers[0], &workers[1]]);
    assert!(
        told[before..].iter().all(|n| n.text.ends_with(" 완료.")),
        "{told:?}"
    );
    past_the_fallback().await;
    assert_eq!(results(&t, &id).len(), before + 2);
    assert_eq!(wakes(&t, &id).len(), 1);
}

#[tokio::test]
async fn a_failed_worker_does_not_wait_behind_other_work() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["빌드", "긴 조사"]).await;
    t.fake.crash(&workers[0], "engine died");
    eventually("the failure wakes the bot", || running(&t, &id)).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    eventually("woken for the failure", || !wakes(&t, &id).is_empty()).await;
    assert!(running(&t, &workers[1]), "other work still runs");
    let wake = wakes(&t, &id).remove(0);
    assert!(wake.contains("(failed, "), "{wake}");
    assert!(wake.contains("Other work is still running"), "{wake}");
}

#[tokio::test]
async fn work_that_never_ends_does_not_hold_a_result_forever() {
    let t = setup_opts(|o| {
        fast(o);
        o.bot_guards.child_result_hold_max = Duration::from_secs(4);
    })
    .await;
    let (id, workers) = delegated(&t, &["이식", "끝나지 않는 일"]).await;
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    past_the_fallback().await;
    assert!(wakes(&t, &id).is_empty(), "held behind the other work");
    eventually("woken at the limit", || !wakes(&t, &id).is_empty()).await;
    assert!(running(&t, &workers[1]));
}

#[tokio::test]
async fn an_answer_to_a_message_in_between_does_not_swallow_a_held_result() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["이식", "조사"]).await;
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    say(&t, &id, "between", "지금 몇 시야?").await;
    eventually("bot running", || running(&t, &id)).await;
    ends_turn(&t, &id, "세 시예요.").await;
    eventually("the answer", || {
        results(&t, &id)
            .last()
            .is_some_and(|n| n.text == "세 시예요.")
    })
    .await;
    assert_eq!(held(&t.host, &id).len(), 1);
    // The next answer about its own work covers it.
    reports(&t, &id, &workers[1]).await;
    reply(&t, &id, "이식과 조사가 끝났어요.").await;
    assert!(held(&t.host, &id).is_empty());
}

#[tokio::test]
async fn a_restart_keeps_held_results() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["이식", "조사"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    let t = reopen_opts(t, fast).await;
    assert!(held(&t.host, &id).iter().any(|h| h.worker_id == workers[0]));
    // Whatever wakes the bot now, it stays silent.
    let start = Instant::now();
    while !held(&t.host, &id).is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "never told");
        if running(&t, &id) {
            t.fake.finish_turn(&id, "NO_REPLY");
        }
        // discipline-allow: test-fixed-sleep poll interval of a loop bounded by 30 s
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let told = results(&t, &id);
    let line = told[before..]
        .iter()
        .find(|n| n.work.as_ref().and_then(|w| w.thread_id.as_ref()) == Some(&workers[0]))
        .expect("the held result is told");
    assert_eq!(
        line.work.as_ref().unwrap().state,
        ChildResultStatus::Completed
    );
    assert!(!line.text.contains("koreauni"), "{line:?}");
}

#[tokio::test]
async fn a_stop_tells_held_results_without_waking_the_bot() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["이식", "조사"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    command(&t, serde_json::json!({"type":"stop_thread", "reqId":"stop", "clientRequestId":"stop", "threadId":id})).await.unwrap();
    eventually("line", || results(&t, &id).len() > before).await;
    assert_short_lines(&results(&t, &id)[before..=before], &[&workers[0]]);
    past_the_fallback().await;
    assert!(wakes(&t, &id).is_empty());
}

#[tokio::test]
async fn an_engine_that_fails_on_the_report_leaves_the_line_alone() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["이식"]).await;
    eventually("the first answer", || !results(&t, &id).is_empty()).await;
    let before = results(&t, &id).len();
    reports(&t, &id, &workers[0]).await;
    t.fake.crash(&id, "engine died");
    eventually("line", || held(&t.host, &id).is_empty()).await;
    let told = results(&t, &id);
    assert_short_lines(&told[before..], &[&workers[0]]);
}

/// Settings under which a busy bot gets its wake soon and has plenty of time for it, on an engine
/// that takes no steers: the wake waits in the queue.
fn eager(o: &mut HostOptions) {
    fast(o);
    o.bot_guards.child_result_fallback_after = Duration::from_secs(20);
    o.bot_guards.child_result_hold_max = Duration::from_millis(500);
    o.bot_guards.child_failure_hold_max = Duration::from_millis(500);
}

fn queued_wakes(t: &T, id: &ThreadId) -> usize {
    (t.host.store().fold(id).unwrap().queued_inputs.iter())
        .filter(|q| q.text.starts_with("[GOAT] The person has not heard"))
        .count()
}

/// ALPHA fails and the bot reads it in silence; BETA's report then starts a run that goes on until
/// the wake for ALPHA waits in the queue.
async fn wake_queued(t: &T) -> (ThreadId, Vec<ThreadId>) {
    let (id, workers) = delegated(t, &["ALPHA", "BETA"]).await;
    t.fake.crash(&workers[0], "engine died");
    eventually("the failure wakes the bot", || running(t, &id)).await;
    eventually("the wake is queued", || queued_wakes(t, &id) == 1).await;
    (id, workers)
}

/// The queue drains and nothing starts the bot again.
async fn stays_quiet(t: &T, id: &ThreadId) {
    eventually("the wake is withdrawn", || queued_wakes(t, id) == 0).await;
    let runs = finished(t, id).len();
    past_the_fallback().await;
    assert!(!running(t, id), "the bot is woken again");
    assert_eq!(finished(t, id).len(), runs);
}

#[tokio::test]
async fn an_answer_about_one_worker_keeps_anothers_failure() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["ALPHA", "BETA"]).await;
    t.fake.crash(&workers[0], "engine died");
    eventually("the failure wakes the bot", || running(&t, &id)).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    reports(&t, &id, &workers[1]).await;
    ends_turn(&t, &id, "BETA는 끝났어요.").await;
    eventually("the answer settles BETA", || {
        held(&t.host, &id).iter().all(|h| h.worker_id != workers[1])
    })
    .await;
    assert_eq!(held(&t.host, &id).len(), 1, "ALPHA's failure is still owed");
    eventually("woken for the failure", || !wakes(&t, &id).is_empty()).await;
    let wake = wakes(&t, &id).remove(0);
    assert!(wake.contains(workers[0].as_str()), "{wake}");
    assert!(!wake.contains(workers[1].as_str()), "{wake}");
}

#[tokio::test]
async fn a_question_about_one_worker_keeps_what_else_is_held() {
    let t = setup_opts(fast).await;
    let (id, workers) = delegated(&t, &["ALPHA", "BETA", "GAMMA"]).await;
    reports(&t, &id, &workers[0]).await;
    ends_turn(&t, &id, "NO_REPLY").await;
    reports(&t, &id, &workers[1]).await;
    let me = caller(&t, &id).await;
    let asked = t
        .host
        .mcp()
        .request_ask(&me, ask_args("BETA를 배포할까요?", None))
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let left: Vec<ThreadId> = (held(&t.host, &id).into_iter())
        .map(|h| h.worker_id)
        .collect();
    assert_eq!(left, vec![workers[0].clone()]);
}

#[tokio::test]
async fn an_answer_withdraws_the_queued_wake() {
    let t = setup_steering_opts(false, eager).await;
    let (id, _) = wake_queued(&t).await;
    ends_turn(&t, &id, "ALPHA가 실패했어요.").await;
    stays_quiet(&t, &id).await;
    assert_eq!(results(&t, &id).last().unwrap().text, "ALPHA가 실패했어요.");
}

#[tokio::test]
async fn the_short_line_withdraws_the_queued_wake() {
    let t = setup_steering_opts(false, |o| {
        eager(o);
        o.bot_guards.child_result_fallback_after = Duration::from_millis(1_500);
    })
    .await;
    let (id, workers) = wake_queued(&t).await;
    eventually("the line", || held(&t.host, &id).is_empty()).await;
    let line = results(&t, &id).pop().unwrap();
    assert_short_lines(&[line], &[&workers[0]]);
    ends_turn(&t, &id, "NO_REPLY").await;
    stays_quiet(&t, &id).await;
}

#[tokio::test]
async fn a_stop_withdraws_the_queued_wake() {
    let t = setup_steering_opts(false, eager).await;
    let (id, workers) = wake_queued(&t).await;
    command(&t, serde_json::json!({"type":"stop_thread", "reqId":"stop", "clientRequestId":"stop", "threadId":id})).await.unwrap();
    eventually("the line", || held(&t.host, &id).is_empty()).await;
    let line = results(&t, &id).pop().unwrap();
    assert_short_lines(&[line], &[&workers[0]]);
    // The person's next message releases the queue: only that message runs.
    eventually("stopped", || !running(&t, &id)).await;
    say(&t, &id, "after-stop", "다른 얘기 하자").await;
    eventually("bot running", || running(&t, &id)).await;
    ends_turn(&t, &id, "좋아요.").await;
    stays_quiet(&t, &id).await;
}

/// The wake waits in the queue while the host restarts: it is delivered once, and the bot has its
/// full time to answer although the host was down.
#[tokio::test]
async fn a_queued_wake_survives_a_restart_and_is_told_once() {
    let t = setup_steering_opts(false, eager).await;
    let (id, workers) = wake_queued(&t).await;
    let before = results(&t, &id).len();
    let t = reopen_opts(t, |o| {
        eager(o);
        // The woken bot has time to answer on a loaded machine.
        o.bot_guards.child_failure_hold_max = Duration::from_secs(20);
    })
    .await;
    t.fake.without_steering();
    let start = Instant::now();
    // The bot answers whatever wakes it.
    while !held(&t.host, &id).is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "never told");
        if running(&t, &id) {
            t.fake.finish_turn(&id, "ALPHA가 실패했어요.");
        }
        tokio::time::sleep(Duration::from_millis(50)).await; // discipline-allow: test-fixed-sleep poll interval of a loop bounded by 30 s
    }
    eventually("idle", || {
        !running(&t, &id) || t.fake.finish_turn(&id, "NO_REPLY")
    })
    .await;
    let alpha = |n: &&UserNotified| {
        (n.work.as_ref()).is_some_and(|w| w.thread_id.as_ref() == Some(&workers[0]))
    };
    let told = results(&t, &id);
    assert!(
        told[before..]
            .iter()
            .any(|n| n.text == "ALPHA가 실패했어요."),
        "{told:?}"
    );
    assert_eq!(told[before..].iter().filter(alpha).count(), 0, "{told:?}");
    eventually("no wake is left", || queued_wakes(&t, &id) == 0).await;
}

/// Its result was told, but the wake was still queued when the host went down.
#[tokio::test]
async fn a_restart_withdraws_a_wake_whose_result_is_settled() {
    let t = setup_steering_opts(false, eager).await;
    let (id, _) = wake_queued(&t).await;
    let queue = t.host.store().fold(&id).unwrap().queued_inputs;
    let wake = queue[0].input_id.clone();
    let t = reopen_opts(t, |o| {
        eager(o);
        let file = o.data_dir.join("bot-held-results.json");
        std::fs::write(file, "{\"held\": []}").unwrap();
    })
    .await;
    eventually("the wake is withdrawn", || queued_wakes(&t, &id) == 0).await;
    let lines = t.host.store().read_after(&id, 0).unwrap();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RunStarted(r) if r.input_ids.contains(&wake))),
        "nothing was left to ask"
    );
}

/// The host was down for ten minutes with a wake in the queue. That time is not the bot's: no line
/// goes out before the bot had its time, and it tells the result itself.
#[tokio::test]
async fn a_long_downtime_does_not_use_up_the_queued_wakes_time() {
    let t = setup_steering_opts(false, eager).await;
    let (id, _) = wake_queued(&t).await;
    let before = results(&t, &id).len();
    let t = reopen_opts(t, |o| {
        eager(o);
        o.bot_guards.child_failure_hold_max = Duration::from_secs(20);
        let file = o.data_dir.join("bot-held-results.json");
        let mut book: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let earlier = |at: &mut serde_json::Value| *at = (at.as_i64().unwrap() - 600_000).into();
        for held in book["held"].as_array_mut().unwrap() {
            earlier(&mut held["reportedAtMs"]);
            earlier(&mut held["wake"]["sentAtMs"]);
        }
        std::fs::write(file, serde_json::to_vec(&book).unwrap()).unwrap();
    })
    .await;
    t.fake.without_steering();
    let lines = |t: &T| {
        (results(t, &id)[before..].iter())
            .filter(|n| n.source == Some(NotificationSource::Fallback))
            .count()
    };
    // discipline-allow: test-fixed-sleep proves that no line goes out: an absence has no event to wait for
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(lines(&t), 0, "a line before the bot had its time");
    let start = Instant::now();
    while !held(&t.host, &id).is_empty() || running(&t, &id) {
        assert!(start.elapsed() < Duration::from_secs(30), "never told");
        if running(&t, &id) {
            t.fake.finish_turn(&id, "ALPHA가 실패했어요.");
        }
        // discipline-allow: test-fixed-sleep poll interval of a loop bounded by 30 s
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(lines(&t), 0, "{:?}", results(&t, &id));
    assert_eq!(results(&t, &id).last().unwrap().text, "ALPHA가 실패했어요.");
    eventually("no wake is left", || queued_wakes(&t, &id) == 0).await;
}
