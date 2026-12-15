use super::*;

const DAY: i64 = 24 * 60 * 60 * 1000;
const T0: i64 = 1_800_000_000_000;

fn bot() -> BotId {
    BotId::new("bot-a")
}

fn req<'a>(bot: &'a BotId, key: &'a str, id: &'a str) -> SafetyRequest<'a> {
    SafetyRequest {
        bot_id: bot,
        work_key: key,
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: id,
    }
}

/// F04: 32 requests for the same work start it once; every other one shares that start.
#[test]
fn thirty_two_duplicates_start_once_and_share_the_inflight_result() {
    let b = bot();
    let mut claims = InflightClaims::default();
    let ids: Vec<String> = (0..32).map(|i| format!("req-{i}")).collect();
    let verdicts: Vec<_> = ids
        .iter()
        .map(|id| {
            decide(
                &req(&b, "Deploy  Docs", id),
                &[],
                StopFacts::default(),
                &mut claims,
                DAY,
                T0,
            )
        })
        .collect();
    let started = verdicts
        .iter()
        .filter(|v| **v == DispatchVerdict::Proceed)
        .count();
    assert_eq!(started, 1);
    assert!(verdicts[1..].iter().all(|v| matches!(
        v,
        DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: None
        })
    )));
    // Once its worker exists the duplicates name it.
    let worker = ThreadId::new("thr_worker");
    claims.bind(&b, "deploy docs", "req-0", &worker);
    assert_eq!(
        decide(
            &req(&b, "deploy docs", "req-99"),
            &[],
            StopFacts::default(),
            &mut claims,
            DAY,
            T0
        ),
        DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: Some(worker.clone())
        })
    );
    // Only the claim's own request releases it; then the store's live worker answers.
    assert!(!claims.release(&b, "deploy docs", "req-5"));
    assert!(claims.release(&b, "deploy docs", "req-0"));
    assert!(claims.is_empty());
    let live = [KnownWorker::new(worker.clone(), "Deploy docs", true, None)];
    assert_eq!(
        decide(
            &req(&b, "DEPLOY DOCS", "req-100"),
            &live,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0
        ),
        DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: Some(worker)
        })
    );
    assert!(claims.is_empty(), "a dedup claims nothing");
}

/// F05: a worker the person stopped blocks its key for 24 hours for every origin but the
/// person's explicit resume.
#[test]
fn a_person_stop_blocks_the_key_for_a_day_unless_the_person_resumes() {
    let b = bot();
    let stopped = [KnownWorker::new(
        ThreadId::new("thr_s"),
        "Fix CI",
        false,
        Some(T0),
    )];
    for origin in [WorkOrigin::Bot, WorkOrigin::Routine] {
        for resume in [false, true] {
            let mut claims = InflightClaims::default();
            let r = SafetyRequest {
                origin,
                resume,
                ..req(&b, "fix ci", "r1")
            };
            assert_eq!(
                decide(
                    &r,
                    &stopped,
                    StopFacts::default(),
                    &mut claims,
                    DAY,
                    T0 + DAY - 1
                ),
                DispatchVerdict::Guard(DispatchGuard::UserStopCooldown { until_ms: T0 + DAY }),
                "{origin:?} resume={resume}"
            );
            assert!(claims.is_empty());
        }
    }
    // The person's own resume passes.
    let mut claims = InflightClaims::default();
    let person = SafetyRequest {
        origin: WorkOrigin::Person,
        resume: true,
        ..req(&b, "fix ci", "r2")
    };
    assert_eq!(
        decide(
            &person,
            &stopped,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0 + 1
        ),
        DispatchVerdict::Proceed
    );
    // A resume recorded after the stop lifts it for everyone; one from before does not.
    let mut claims = InflightClaims::default();
    let resumed = StopFacts {
        recorded_until_ms: None,
        resumed_at_ms: Some(T0 + 5),
    };
    assert_eq!(
        decide(
            &req(&b, "fix ci", "r3"),
            &stopped,
            resumed,
            &mut claims,
            DAY,
            T0 + 10
        ),
        DispatchVerdict::Proceed
    );
    let mut claims = InflightClaims::default();
    let earlier = StopFacts {
        recorded_until_ms: None,
        resumed_at_ms: Some(T0 - 5),
    };
    assert!(matches!(
        decide(
            &req(&b, "fix ci", "r4"),
            &stopped,
            earlier,
            &mut claims,
            DAY,
            T0 + 10
        ),
        DispatchVerdict::Guard(_)
    ));
    // After the cooldown the key is free again.
    let mut claims = InflightClaims::default();
    assert_eq!(
        decide(
            &req(&b, "fix ci", "r5"),
            &stopped,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0 + DAY
        ),
        DispatchVerdict::Proceed
    );
}

#[test]
fn a_recorded_stop_blocks_and_the_latest_stop_wins() {
    let b = bot();
    let mut claims = InflightClaims::default();
    let recorded = StopFacts {
        recorded_until_ms: Some(T0 + 2 * DAY),
        resumed_at_ms: None,
    };
    let older = [KnownWorker::new(
        ThreadId::new("thr_o"),
        "x",
        false,
        Some(T0),
    )];
    assert_eq!(
        decide(
            &req(&b, "x", "r"),
            &older,
            recorded,
            &mut claims,
            DAY,
            T0 + 1
        ),
        DispatchVerdict::Guard(DispatchGuard::UserStopCooldown {
            until_ms: T0 + 2 * DAY
        })
    );
    // A worker of another key, or one that runs again, never blocks.
    let other = [
        KnownWorker::new(ThreadId::new("thr_y"), "y", false, Some(T0)),
        KnownWorker::new(ThreadId::new("thr_x"), "x", true, Some(T0)),
    ];
    assert_eq!(
        decide(
            &req(&b, "x", "r"),
            &other,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0 + 1
        ),
        DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: Some(ThreadId::new("thr_x"))
        })
    );
}

#[test]
fn claims_are_per_bot_and_key() {
    let (a, b) = (BotId::new("a"), BotId::new("b"));
    let mut claims = InflightClaims::default();
    assert_eq!(
        decide(
            &req(&a, "k", "1"),
            &[],
            StopFacts::default(),
            &mut claims,
            DAY,
            T0
        ),
        DispatchVerdict::Proceed
    );
    assert_eq!(
        decide(
            &req(&b, "k", "2"),
            &[],
            StopFacts::default(),
            &mut claims,
            DAY,
            T0
        ),
        DispatchVerdict::Proceed
    );
    assert_eq!(
        decide(
            &req(&a, "other", "3"),
            &[],
            StopFacts::default(),
            &mut claims,
            DAY,
            T0
        ),
        DispatchVerdict::Proceed
    );
    assert_eq!(claims.len(), 3);
    assert!(claims.get(&a, " K ").is_some());
}

#[test]
fn ledger_admissions_map_to_the_safety_verdicts() {
    let t = ThreadId::new("thr_1");
    assert_eq!(
        Admission::JoinedNote {
            existing_thread_id: Some(t.clone())
        }
        .safety_verdict(),
        Some(DispatchVerdict::Dedup(
            DispatchDedup::SharedInflightResult {
                existing_thread_id: Some(t)
            }
        ))
    );
    assert_eq!(
        Admission::StoppedAgain { until_ms: 5 }.safety_verdict(),
        Some(DispatchVerdict::Guard(DispatchGuard::UserStopCooldown {
            until_ms: 5
        }))
    );
    assert_eq!(Admission::Queued { position: 1 }.safety_verdict(), None);
    assert_eq!(
        Admission::Start {
            work_key: "k".into()
        }
        .safety_verdict(),
        None
    );
    assert_eq!(
        Admission::FanoutPaused { until_ms: 1 }.safety_verdict(),
        None
    );
}
/// The person resumed stopped work and let it finish: an older stop of the same key no longer
/// blocks, because only the newest ended worker tells the person's latest decision.
#[test]
fn a_newer_finished_worker_lifts_an_older_stop() {
    let b = bot();
    let workers = [
        KnownWorker::new(ThreadId::new("thr_old"), "fix ci", false, Some(T0)),
        KnownWorker::new(ThreadId::new("thr_new"), "fix ci", false, None).ended_at(Some(T0 + 10)),
    ];
    let mut claims = InflightClaims::default();
    assert_eq!(
        decide(
            &req(&b, "fix ci", "r"),
            &workers,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0 + 20
        ),
        DispatchVerdict::Proceed
    );
    // A stop newer than the last finish still blocks.
    let workers = [
        KnownWorker::new(ThreadId::new("thr_old"), "fix ci", false, None).ended_at(Some(T0)),
        KnownWorker::new(ThreadId::new("thr_new"), "fix ci", false, Some(T0 + 10)),
    ];
    let mut claims = InflightClaims::default();
    assert!(matches!(
        decide(
            &req(&b, "fix ci", "r"),
            &workers,
            StopFacts::default(),
            &mut claims,
            DAY,
            T0 + 20
        ),
        DispatchVerdict::Guard(_)
    ));
}
