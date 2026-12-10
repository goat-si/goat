//! Pool replication on real hosts over a shared test record: the brain holder's replica reaches
//! the other desktops, a promoted stand-in answers with the replicated conversation and notes, a
//! stale or fenced primary never overwrites a newer primary's replica, and with the Pool off
//! nothing replicates.

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use goat2_contracts::{ClientFrame, InputMode, NotifyKind, ThreadKind, UserNotified};
use goat2_control::node::{BrainFence, FenceCheckError};
use goat2_control::state::{Command, ControlEntry, ControlState, Response};

use super::*;
use crate::api::WsHost;
use crate::bot::pool::{JoinJournal, LocalMain, MainRef, write_journal};
use crate::bot::pool_brain::{BRAIN_TTL_MS, BrainCtx, BrainView, MainRoute, keep_once};
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;

const T0: u64 = 1_000_000;

/// The record every machine shares, with the record clock the test moves.
#[derive(Default)]
struct Shared {
    state: Mutex<(u64, ControlState)>,
    now: AtomicU64,
}

impl Shared {
    fn apply(&self, cmd: Command) -> Response {
        let mut g = self.state.lock().unwrap();
        g.0 += 1;
        let index = g.0;
        g.1.apply(
            index,
            &ControlEntry::new(self.now.load(Ordering::SeqCst), &cmd),
        )
    }

    fn fence(&self) -> u64 {
        self.state
            .lock()
            .unwrap()
            .1
            .pool
            .brain_lease
            .as_ref()
            .unwrap()
            .fence
    }
}

/// One machine's link to the record; `cut` = asleep or offline.
struct Link {
    shared: Arc<Shared>,
    cut: AtomicBool,
}

impl Link {
    fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: shared.clone(),
            cut: AtomicBool::new(false),
        }
    }

    fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::SeqCst);
    }
}

impl BrainRecord for Link {
    async fn view(&self) -> BrainView {
        let g = self.shared.state.lock().unwrap();
        BrainView {
            lease: g.1.pool.brain_lease.clone(),
            primary: g.1.pool_primary().map(str::to_owned),
        }
    }

    async fn acquire(
        &self,
        machine: &str,
        node: u64,
        ttl_ms: u64,
        waited_ms: u64,
    ) -> Result<Response, String> {
        if self.cut.load(Ordering::SeqCst) {
            return Err("unreachable".into());
        }
        Ok(self.shared.apply(Command::PoolBrainAcquire {
            machine: machine.into(),
            node,
            ttl_ms,
            wall_ms: self.shared.now.load(Ordering::SeqCst),
            waited_ms,
        }))
    }

    async fn check(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> Result<BrainFence, FenceCheckError> {
        if self.cut.load(Ordering::SeqCst) {
            return Err(FenceCheckError::Unconfirmed);
        }
        match self.shared.apply(Command::PoolBrainCheck {
            machine: machine.into(),
            fence,
            margin_ms,
            wall_ms: self.shared.now.load(Ordering::SeqCst),
        }) {
            Response::PoolBrainFence {
                live,
                lease,
                checked_at_ms,
            } => Ok(BrainFence {
                live,
                lease,
                checked_at_ms,
            }),
            other => Err(FenceCheckError::Unexpected(other)),
        }
    }
}

/// The monotonic clock in step with the record's test clock.
fn mono_at(t: u64) -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now) + Duration::from_millis(t.saturating_sub(T0))
}

/// One keeper tick at record time `t`.
async fn tick(host: &Host, link: &Link, machine: &str, node: u64, t: u64) -> MainRoute {
    link.shared.now.store(t, Ordering::SeqCst);
    let me = BrainCtx {
        machine: machine.into(),
        node,
        role: PoolRole::Desktop,
    };
    keep_once(host, link, &me, t, &move || mono_at(t))
        .await
        .unwrap_or_else(|e| panic!("{machine} keeper tick: {e}"))
}

/// A desktop of the test Pool: its host, its fake engine, its record link.
struct Desk {
    machine: &'static str,
    host: Host,
    fake: FakeEngine,
    link: Link,
    dir: tempfile::TempDir,
}

/// Opens a desktop. `m-a` holds the Pool's main bot (`goat`); the others lost the claim, so
/// start makes no main bot there.
async fn desk(machine: &'static str, shared: &Arc<Shared>) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let main_here = machine == "m-a";
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some(machine.into()),
            main: Some(MainRef {
                bot_id: "goat".into(),
                machine: "m-a".into(),
            }),
            local_main: if main_here {
                LocalMain::Kept
            } else {
                LocalMain::Absent
            },
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    assert_eq!(
        host.bot(&BotId::new("goat")).is_some(),
        main_here,
        "only the main bot's machine has it"
    );
    host.inner
        .bot
        .state()
        .pool_on
        .store(true, Ordering::Relaxed);
    Desk {
        machine,
        host,
        fake,
        link: Link::new(shared),
        dir,
    }
}

/// Pushes straight into the receiving desks' [`receive_with`], as `pool_replica_push` would.
struct Wire<'a> {
    from: &'static str,
    to: Vec<&'a Desk>,
}

impl ReplicaLink for Wire<'_> {
    async fn targets(&self, me: &str) -> Vec<String> {
        assert_eq!(me, self.from);
        self.to.iter().map(|d| d.machine.to_owned()).collect()
    }

    async fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> Result<PoolReplicaAck, PushError> {
        let desk = self.to.iter().find(|d| d.machine == machine).unwrap();
        if desk.link.cut.load(Ordering::SeqCst) {
            return Err(PushError::Unreachable("asleep".into()));
        }
        receive_with(
            &desk.host,
            Some(&desk.link),
            true,
            self.from,
            replica.clone(),
        )
        .await
        .map_err(|refusal| {
            let (_, reason, retryable) = refusal.wire();
            PushError::Refused {
                reason: reason.into(),
                message: refusal.to_string(),
                retryable,
            }
        })
    }
}

fn the_main_bot(host: &Host) -> BotProfile {
    host.bot(&BotId::new("goat")).unwrap()
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep polling interval of a bounded wait
    }
}

/// The person says `text` on `thread`, and the run it starts is taken (and left running).
async fn say(desk: &Desk, thread: &ThreadId, key: &str, text: &str) {
    desk.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: thread.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
    eventually("the turn started", || {
        desk.fake
            .turn_texts(thread)
            .iter()
            .any(|t| t.contains(text))
    })
    .await;
}

/// What the bot sent the person (`goat_send_to_user` writes this line).
fn bot_said(desk: &Desk, thread: &ThreadId, text: &str) {
    desk.host
        .append(
            thread,
            vec![LogEvent::UserNotified(UserNotified {
                run_id: None,
                kind: NotifyKind::Result,
                text: text.into(),
                source: None,
                stall: None,
            })],
        )
        .unwrap();
}

fn file_bytes(desk: &Desk) -> Option<Vec<u8>> {
    std::fs::read(replica_path(desk.dir.path())).ok()
}

fn kept(desk: &Desk) -> PoolReplica {
    read_file(desk.dir.path())
        .unwrap()
        .replica
        .expect("a replica")
}

/// m-a holds the brain with a conversation and a note in its main bot.
async fn main_with_history(shared: &Arc<Shared>) -> Desk {
    let a = desk("m-a", shared).await;
    let thread = the_main_bot(&a.host).session_thread_id;
    say(&a, &thread, "fav", "what's my favorite drink?").await;
    bot_said(&a, &thread, "Tea, with no sugar.");
    notes::append(
        &notes::notes_path(a.dir.path(), "goat"),
        "Jun likes tea",
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    registry::update_bot(&a.host, &BotId::new("goat"), |b| {
        b.instructions = Some("Answer in Korean.".into());
    })
    .unwrap();
    assert!(matches!(
        tick(&a.host, &a.link, "m-a", 1, T0).await,
        MainRoute::TakeOver { .. }
    ));
    assert!(pool_brain::held(&a.host).is_some(), "m-a holds the brain");
    a
}

/// A record whose Pool main bot is on m-a.
fn pool_record() -> Arc<Shared> {
    let shared = Arc::new(Shared::default());
    shared.now.store(T0, Ordering::SeqCst);
    shared.apply(Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        node: 1,
    });
    shared
}

/// m-a sleeps; m-b takes the brain over (two-phase: it waits one ttl after the lease lapsed).
async fn b_takes_over(a: &Desk, b: &Desk, from: u64) -> u64 {
    a.link.cut(true);
    let lapsed = from + BRAIN_TTL_MS + 1;
    tick(&b.host, &b.link, "m-b", 2, lapsed).await;
    let granted = lapsed + BRAIN_TTL_MS + 1;
    tick(&b.host, &b.link, "m-b", 2, granted).await;
    assert_eq!(
        pool_brain::held(&b.host).map(|h| h.machine),
        Some("m-b".to_owned()),
        "m-b took the brain over"
    );
    granted
}

#[test]
fn admission_takes_only_what_is_newer_than_every_fence_seen_here() {
    let replica = |fence, seq| PoolReplica {
        v: POOL_REPLICA_VERSION,
        bot_id: "goat".into(),
        machine: "m-a".into(),
        fence,
        seq,
        profile: PoolReplicaProfile {
            name: "GOAT".into(),
            purpose: String::new(),
            instructions: None,
            face: None,
        },
        conversation: Vec::new(),
        omitted_messages: 0,
        memory: None,
        memory_omitted: false,
        memory_rev: None,
        memory_base: None,
    };
    let empty = ReplicaFile::default();
    assert_eq!(admit(&empty, None, &replica(3, 1)), Ok(Admit::Apply));
    let holding = ReplicaFile {
        floor: 3,
        replica: Some(replica(3, 10)),
        ..Default::default()
    };
    assert_eq!(admit(&holding, None, &replica(3, 11)), Ok(Admit::Apply));
    assert_eq!(admit(&holding, None, &replica(4, 1)), Ok(Admit::Apply));
    assert_eq!(admit(&holding, None, &replica(3, 10)), Ok(Admit::Duplicate));
    let mut changed = replica(3, 10);
    changed.memory = Some("other".into());
    assert_eq!(
        admit(&holding, None, &changed),
        Err(ReplicaRefusal::Stale {
            held: Mark { fence: 3, seq: 10 }
        })
    );
    assert!(matches!(
        admit(&holding, None, &replica(3, 9)),
        Err(ReplicaRefusal::Stale { .. })
    ));
    // A promoted stand-in raised the floor: the old primary's newest snapshot is still refused.
    let promoted = ReplicaFile {
        floor: 5,
        ..holding.clone()
    };
    assert_eq!(
        admit(&promoted, None, &replica(3, 99)),
        Err(ReplicaRefusal::Fenced { floor: 5 })
    );
    // This machine holds the brain under fence 5: nothing at or under it replaces its state.
    assert_eq!(
        admit(&holding, Some(5), &replica(5, 99)),
        Err(ReplicaRefusal::Fenced { floor: 5 })
    );
    assert_eq!(admit(&holding, Some(5), &replica(6, 1)), Ok(Admit::Apply));
}

/// (a) The brain holder's replica brings its main bot's conversation, notes and profile to the
/// other desktop, again when they change and not otherwise.
#[tokio::test]
async fn the_brain_holder_replicates_the_main_bots_conversation_and_memory() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let b = desk("m-b", &shared).await;
    let wire = Wire {
        from: "m-a",
        to: vec![&b],
    };
    let report = sync_once(&a.host, &wire).await;
    assert_eq!(report.delivered, vec!["m-b".to_owned()], "{report:?}");
    let r = kept(&b);
    assert_eq!((r.bot_id.as_str(), r.machine.as_str()), ("goat", "m-a"));
    assert_eq!(r.fence, shared.fence());
    let said: Vec<(PoolReplicaRole, &str)> = r
        .conversation
        .iter()
        .map(|m| (m.role, m.text.as_str()))
        .collect();
    assert_eq!(
        said,
        vec![
            (PoolReplicaRole::Person, "what's my favorite drink?"),
            (PoolReplicaRole::Bot, "Tea, with no sugar."),
        ]
    );
    assert!(r.memory.as_deref().unwrap().contains("Jun likes tea"));
    assert_eq!(r.profile.instructions.as_deref(), Some("Answer in Korean."));
    let first = Mark::of(&r);

    // Nothing changed: nothing is sent again.
    let again = sync_once(&a.host, &wire).await;
    assert!(
        again.delivered.is_empty() && again.failed.is_empty(),
        "{again:?}"
    );
    assert_eq!(again.published, Some(first));

    // A new message: a newer snapshot under the same fence.
    bot_said(
        &a,
        &the_main_bot(&a.host).session_thread_id,
        "Shall I order some?",
    );
    let third = sync_once(&a.host, &wire).await;
    assert_eq!(third.delivered, vec!["m-b".to_owned()]);
    let r = kept(&b);
    assert!(Mark::of(&r) > first);
    assert_eq!(r.conversation.last().unwrap().text, "Shall I order some?");
    // m-b holds no brain: it publishes nothing and no stand-in answers there.
    let quiet = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert_eq!(quiet, SyncReport::default());
    assert!(b.host.bot(&BotId::new(STANDIN_BOT_ID)).is_none());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// (b) m-a sleeps, m-b takes the brain over: its stand-in answers as the main bot, briefed with
/// the replicated conversation and notes, and only m-b's live lease lets it write.
#[tokio::test]
async fn a_promoted_stand_in_replies_with_the_replicated_conversation_and_memory() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let b = desk("m-b", &shared).await;
    sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    b_takes_over(&a, &b, T0).await;
    let report = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert!(report.standing_in, "{report:?}");
    let standin = b.host.bot(&BotId::new(STANDIN_BOT_ID)).expect("a stand-in");
    assert_eq!(standin.role, BotRole::Main);
    assert!(standin.archived_at.is_none());
    assert_eq!(standin.instructions.as_deref(), Some("Answer in Korean."));
    let thread = standin.session_thread_id.clone();
    assert_eq!(
        pool_brain::main_bot_of(&b.host, &thread).map(|b| b.bot_id),
        Some(standin.bot_id.clone()),
        "the stand-in is fenced as the main bot"
    );
    assert!(
        pool_brain::gate(&b.host, &b.link, "m-b").await.is_ok(),
        "m-b's live lease lets the stand-in write"
    );
    // m-b's floor is its own lease now.
    assert_eq!(read_file(b.dir.path()).unwrap().floor, shared.fence());

    say(&b, &thread, "standin-1", "do you remember what I like?").await;
    let brief = b.fake.turn_texts(&thread).remove(0);
    assert!(
        brief.contains("Person: what's my favorite drink?\nGOAT Bot: Tea, with no sugar."),
        "the stand-in's brief carries the replicated conversation: {brief}"
    );
    assert!(brief.contains("Answer in Korean."), "{brief}");
    // Review R2 P1: a chat tab of the stand-in has its own conversation.
    let mut tab = standin.clone();
    tab.session_thread_id = ThreadId::new("thr_standin_tab");
    assert_eq!(replicated_tail(&b.host, &tab, &[]), None);
    assert!(replicated_tail(&b.host, &standin, &[]).is_some());
    // The main bot's notes reach the stand-in's session as its frozen memory block (L1), which
    // is why the brief's own notes section leaves them out.
    let started = b
        .fake
        .start_instructions()
        .last()
        .cloned()
        .flatten()
        .and_then(|i| i.append_system_prompt)
        .unwrap_or_default();
    assert!(
        started.contains("<goat_memory") && started.contains("Jun likes tea"),
        "the stand-in's session starts with the main bot's notes: {started}"
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// (c) The woken main machine (still holding its old fence) and a replay of an older snapshot
/// never overwrite what a newer primary replicated; a third desktop asks the record and refuses
/// the stale lease too. Once m-a takes the brain back, its replica is taken again and m-b's
/// stand-in steps down.
#[tokio::test]
async fn a_fenced_primary_never_overwrites_a_newer_primarys_replica() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let b = desk("m-b", &shared).await;
    let c = desk("m-c", &shared).await;
    let to_both = Wire {
        from: "m-a",
        to: vec![&b, &c],
    };
    let first = sync_once(&a.host, &to_both).await;
    assert_eq!(first.delivered.len(), 2, "{first:?}");
    let old = kept(&c);

    let granted = b_takes_over(&a, &b, T0).await;
    let b_fence = shared.fence();
    assert!(b_fence > old.fence);
    sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&c],
        },
    )
    .await;
    let b_file = file_bytes(&b).unwrap();
    let c_file = file_bytes(&c).unwrap();
    assert_eq!(kept(&c).fence, b_fence, "m-c took the stand-in's replica");

    // m-a wakes still believing it holds its old lease, and its main bot has a newer message.
    a.link.cut(false);
    bot_said(
        &a,
        &the_main_bot(&a.host).session_thread_id,
        "written while fenced",
    );
    let stale = sync_once(&a.host, &to_both).await;
    assert!(stale.delivered.is_empty(), "{stale:?}");
    for (machine, err) in &stale.failed {
        assert!(
            matches!(err, PushError::Refused { reason, .. } if reason == "brain_fenced"),
            "{machine}: {err:?}"
        );
    }
    assert_eq!(stale.failed.len(), 2);
    assert_eq!(
        file_bytes(&b).unwrap(),
        b_file,
        "m-b's replica is untouched"
    );
    assert_eq!(
        file_bytes(&c).unwrap(),
        c_file,
        "m-c's replica is untouched"
    );

    // A third desktop that never held the brain asks the record: the old lease is not live.
    let mut replay = old.clone();
    replay.seq += 1_000;
    let d = desk("m-d", &shared).await;
    std::fs::create_dir_all(d.dir.path().join("pool")).unwrap();
    std::fs::write(
        replica_path(d.dir.path()),
        serde_json::to_vec(&ReplicaFile {
            v: 1,
            floor: old.fence,
            replica: Some(old.clone()),
            seeded: None,
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    let d_file = file_bytes(&d).unwrap();
    let refused = receive_with(&d.host, Some(&d.link), true, "m-a", replay.clone()).await;
    assert!(
        matches!(refused, Err(ReplicaRefusal::NotLive { holder: Some(ref h) }) if h == "m-b"),
        "{refused:?}"
    );
    // A replay of what it holds changes nothing; an older one and a forged sender are refused.
    assert_eq!(
        receive_with(&d.host, Some(&d.link), true, "m-a", old.clone())
            .await
            .map(|ack| ack.applied),
        Ok(false)
    );
    let mut older = old.clone();
    older.seq -= 1;
    assert!(matches!(
        receive_with(&d.host, Some(&d.link), true, "m-a", older).await,
        Err(ReplicaRefusal::Stale { .. })
    ));
    assert!(matches!(
        receive_with(&d.host, Some(&d.link), true, "m-b", replay).await,
        Err(ReplicaRefusal::Mismatch { .. })
    ));
    assert_eq!(
        file_bytes(&d).unwrap(),
        d_file,
        "m-d's replica is untouched"
    );

    // m-b sleeps; m-a takes the brain back under a newer fence and is taken again.
    b.link.cut(true);
    let lapsed = granted + BRAIN_TTL_MS + 1;
    tick(&a.host, &a.link, "m-a", 1, lapsed).await;
    tick(&a.host, &a.link, "m-a", 1, lapsed + BRAIN_TTL_MS + 1).await;
    assert_eq!(
        pool_brain::held(&a.host).map(|h| h.machine),
        Some("m-a".to_owned())
    );
    assert!(shared.fence() > b_fence);
    // m-b wakes: the keeper finds the brain elsewhere and the stand-in steps down.
    b.link.cut(false);
    tick(&b.host, &b.link, "m-b", 2, lapsed + BRAIN_TTL_MS + 2).await;
    assert!(pool_brain::held(&b.host).is_none());
    let stepped = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert!(!stepped.standing_in);
    let standin = b.host.bot(&BotId::new(STANDIN_BOT_ID)).unwrap();
    assert_eq!(standin.role, BotRole::Member);
    assert!(standin.archived_at.is_some());
    assert!(
        pool_brain::main_bot_of(&b.host, &standin.session_thread_id).is_some(),
        "still fenced by its id"
    );
    let back = sync_once(&a.host, &to_both).await;
    assert_eq!(back.delivered.len(), 2, "{back:?}");
    let r = kept(&b);
    assert_eq!(r.fence, shared.fence());
    assert_eq!(r.conversation.last().unwrap().text, "written while fenced");
    for d in [a, b, c, d] {
        d.host.shutdown().await;
    }
}

/// (d) With the Pool off nothing replicates: a push is refused and writes no file, a sync and a
/// kick do nothing, no stand-in appears, and briefs are as before.
#[tokio::test]
async fn with_the_pool_off_nothing_replicates() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let b = desk("m-b", &shared).await;
    let replica = build_replica(
        &a.host,
        &the_main_bot(&a.host),
        None,
        None,
        "goat",
        "m-a",
        shared.fence(),
        1,
    );
    for desk in [&a, &b] {
        desk.host
            .inner
            .bot
            .state()
            .pool_on
            .store(false, Ordering::Relaxed);
    }
    assert_eq!(
        receive_with(&b.host, Some(&b.link), false, "m-a", replica.clone()).await,
        Err(ReplicaRefusal::PoolOff)
    );
    assert!(!replica_path(b.dir.path()).exists());
    assert_eq!(
        sync_once(
            &a.host,
            &Wire {
                from: "m-a",
                to: vec![&b],
            },
        )
        .await,
        SyncReport::default()
    );
    assert!(!replica_path(b.dir.path()).exists());
    // Even holding a lease with a replica on disk, m-b starts no stand-in while the Pool is off.
    write_file(
        b.dir.path(),
        &ReplicaFile {
            floor: replica.fence,
            replica: Some(replica),
            ..Default::default()
        },
    )
    .unwrap();
    pool_brain::set_held(
        &b.host,
        Some(HeldBrain {
            machine: "m-b".into(),
            lease_seq: 9,
            fence: 99,
            expires_at_ms: u64::MAX,
        }),
    );
    assert_eq!(
        sync_once(
            &b.host,
            &Wire {
                from: "m-b",
                to: vec![&a],
            },
        )
        .await,
        SyncReport::default()
    );
    kick(&b.host);
    assert!(
        !b.host
            .inner
            .bot
            .state()
            .pool_sync_running
            .load(Ordering::SeqCst)
    );
    assert!(b.host.bot(&BotId::new(STANDIN_BOT_ID)).is_none());
    assert_eq!(replicated_tail(&a.host, &the_main_bot(&a.host), &[]), None);
    let main_thread = the_main_bot(&a.host).session_thread_id;
    assert_eq!(
        pool_brain::output_allowed(&a.host, &main_thread).await,
        Ok(()),
        "nothing is gated with the Pool off"
    );
    assert_eq!(
        a.host.store().card(&main_thread).map(|c| c.kind),
        Some(ThreadKind::Bot)
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// m-a holds the brain with history, m-b took it over and its stand-in answers.
async fn standing_in(shared: &Arc<Shared>) -> (Desk, Desk, u64) {
    let a = main_with_history(shared).await;
    let b = desk("m-b", shared).await;
    sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    let granted = b_takes_over(&a, &b, T0).await;
    let report = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert!(report.standing_in, "{report:?}");
    (a, b, granted)
}

fn standin_of(desk: &Desk) -> BotProfile {
    desk.host
        .bot(&BotId::new(STANDIN_BOT_ID))
        .expect("a stand-in")
}

fn notes_text(desk: &Desk, bot: &str) -> String {
    std::fs::read_to_string(notes::notes_path(desk.dir.path(), bot)).unwrap_or_default()
}

/// Review R1 P1: what the person said to the stand-in and what it noted become the main bot's
/// when its machine takes the brain back, and travel on in the main's next replica.
#[tokio::test]
async fn the_main_takes_back_what_its_stand_in_said_and_noted() {
    let shared = pool_record();
    let (a, b, granted) = standing_in(&shared).await;
    let c = desk("m-c", &shared).await;
    let thread = standin_of(&b).session_thread_id;
    say(&b, &thread, "sb-1", "I switched to coffee").await;
    bot_said(&b, &thread, "Noted: coffee now.");
    notes::append(
        &notes::notes_path(b.dir.path(), STANDIN_BOT_ID),
        "Jun drinks coffee now",
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    // m-a wakes (still believing its old lease); the stand-in's replica reaches it.
    a.link.cut(false);
    let sent = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert_eq!(sent.delivered, vec!["m-a".to_owned()], "{sent:?}");
    // m-b sleeps; m-a takes the brain back.
    b.link.cut(true);
    let lapsed = granted + BRAIN_TTL_MS + 1;
    tick(&a.host, &a.link, "m-a", 1, lapsed).await;
    tick(&a.host, &a.link, "m-a", 1, lapsed + BRAIN_TTL_MS + 1).await;
    assert_eq!(
        pool_brain::held(&a.host).map(|h| h.machine),
        Some("m-a".to_owned())
    );
    let main = the_main_bot(&a.host);
    let back = sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&c],
        },
    )
    .await;
    assert_eq!(back.delivered, vec!["m-c".to_owned()], "{back:?}");
    let notes_now = notes_text(&a, "goat");
    assert!(
        notes_now.contains("Jun drinks coffee now") && notes_now.contains("Jun likes tea"),
        "{notes_now}"
    );
    assert!(
        crate::bot::brief::read_record(&a.host, &main).is_none(),
        "the main bot's next message starts a fresh session"
    );
    let said: Vec<String> = kept(&c).conversation.into_iter().map(|m| m.text).collect();
    for text in [
        "what's my favorite drink?",
        "I switched to coffee",
        "Noted: coffee now.",
    ] {
        assert!(said.iter().any(|s| s == text), "{text} in {said:?}");
    }
    let (brief, _) = crate::bot::brief::build(&a.host, &main, "hello again", &[]);
    assert!(
        brief.contains("Person: I switched to coffee\nGOAT Bot: Noted: coffee now."),
        "{brief}"
    );
    // Taken in once: a second step changes nothing more.
    let notes_before = notes_text(&a, "goat");
    sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&c],
        },
    )
    .await;
    assert_eq!(notes_text(&a, "goat"), notes_before);
    for d in [a, b, c] {
        d.host.shutdown().await;
    }
}

#[test]
fn the_main_takes_a_stand_ins_notes_whole_only_when_its_own_did_not_change() {
    let theirs = "# notes\n- tea\n- coffee\n";
    // Unchanged here since the stand-in got them: the stand-in's whole, a withdrawn line included.
    assert_eq!(
        merged_notes("# notes\n- tea\n- old\n", "r1", Some("r1"), theirs),
        theirs
    );
    // Changed on both sides: every stand-in line added, nothing here dropped.
    assert_eq!(
        merged_notes("# notes\n- tea\n- mine", "r2", Some("r1"), theirs),
        "# notes\n- tea\n- mine\n- coffee\n"
    );
    // No notes here then or now: the stand-in's.
    assert_eq!(merged_notes("", "", Some(""), theirs), theirs);
    // Unknown start: both sides' lines kept.
    assert_eq!(
        merged_notes("# notes\n- tea\n", "r1", None, theirs),
        "# notes\n- tea\n- coffee\n"
    );
}

/// Review R1 P1: a live secret value in the profile, the conversation or the notes never leaves
/// the machine in a replica.
#[tokio::test]
async fn a_replica_carries_no_live_secret_value() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let secret = "sk-live-0123456789abcdef-pool";
    let _live = a
        .host
        .inner
        .secrets
        .approval_values()
        .register(secret)
        .unwrap();
    registry::update_bot(&a.host, &BotId::new("goat"), |b| {
        b.instructions = Some(format!("Use the key {secret} for billing."));
        b.purpose = format!("Keeps {secret}");
    })
    .unwrap();
    let thread = the_main_bot(&a.host).session_thread_id;
    bot_said(&a, &thread, &format!("Your key is {secret}"));
    notes::append(
        &notes::notes_path(a.dir.path(), "goat"),
        &format!("billing key {secret}"),
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    let replica = build_replica(
        &a.host,
        &the_main_bot(&a.host),
        None,
        None,
        "goat",
        "m-a",
        1,
        1,
    );
    let wire = serde_json::to_string(&replica).unwrap();
    assert!(!wire.contains(secret), "{wire}");
    assert!(
        replica
            .profile
            .instructions
            .unwrap()
            .contains("Use the key")
    );
    a.host.shutdown().await;
}

/// Review R1 P1: notes a replica does not carry are unknown, never a deletion: the stand-in
/// keeps the notes it has.
#[tokio::test]
async fn a_replica_without_notes_keeps_the_stand_ins_notes() {
    let shared = pool_record();
    let (a, b, _) = standing_in(&shared).await;
    assert!(notes_text(&b, STANDIN_BOT_ID).contains("Jun likes tea"));
    let mut newer = kept(&b);
    newer.seq += 1;
    newer.memory = None;
    newer.memory_omitted = true;
    newer.profile.purpose = "changed".into();
    let mut file = read_file(b.dir.path()).unwrap();
    file.replica = Some(newer);
    write_file(b.dir.path(), &file).unwrap();
    sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert_eq!(
        standin_of(&b).purpose,
        "changed",
        "the newer replica was seeded"
    );
    assert!(
        notes_text(&b, STANDIN_BOT_ID).contains("Jun likes tea"),
        "the stand-in keeps its notes"
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Review R1 P1: a stand-in left answering when the Pool is turned off is refused every write
/// and retired at start.
#[tokio::test]
async fn a_stand_in_left_active_never_answers_with_the_pool_off() {
    let shared = pool_record();
    let (a, b, _) = standing_in(&shared).await;
    let thread = standin_of(&b).session_thread_id;
    b.host
        .inner
        .bot
        .state()
        .pool_on
        .store(false, Ordering::Relaxed);
    assert!(matches!(
        pool_brain::output_allowed(&b.host, &thread).await,
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(pool_brain::output_still_valid(&b.host, &thread).is_err());
    assert!(pool_brain::output_permit(&b.host, &thread).is_err());
    assert!(pool_brain::dispatch_fence(&b.host, &thread).is_err());
    crate::bot::pool::start_with(&b.host, false);
    eventually("the stand-in retired", || {
        let s = standin_of(&b);
        s.role == BotRole::Member && s.archived_at.is_some()
    })
    .await;
    assert!(pool_brain::output_allowed(&b.host, &thread).await.is_err());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Review R2 P1: the main bot's notes that changed after the stand-in's copy (a push that never
/// arrived) survive failback, and the main bot writes nothing until the stand-in's replica is
/// taken in.
#[tokio::test]
async fn failback_keeps_main_notes_the_stand_in_never_got_and_waits_for_them() {
    let shared = pool_record();
    let a = main_with_history(&shared).await;
    let b = desk("m-b", &shared).await;
    sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    // m-a's notes change and the push carrying them never reaches m-b.
    notes::append(
        &notes::notes_path(a.dir.path(), "goat"),
        "Jun likes green tea",
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    b.link.cut(true);
    let lost = sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    assert!(lost.delivered.is_empty(), "{lost:?}");
    b.link.cut(false);
    let granted = b_takes_over(&a, &b, T0).await;
    let to_a = Wire {
        from: "m-b",
        to: vec![&a],
    };
    assert!(sync_once(&b.host, &to_a).await.standing_in);
    assert!(!notes_text(&b, STANDIN_BOT_ID).contains("green tea"));
    notes::append(
        &notes::notes_path(b.dir.path(), STANDIN_BOT_ID),
        "Jun drinks coffee now",
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    a.link.cut(false);
    assert_eq!(
        sync_once(&b.host, &to_a).await.delivered,
        vec!["m-a".to_owned()]
    );
    b.link.cut(true);
    let lapsed = granted + BRAIN_TTL_MS + 1;
    tick(&a.host, &a.link, "m-a", 1, lapsed).await;
    tick(&a.host, &a.link, "m-a", 1, lapsed + BRAIN_TTL_MS + 1).await;
    let main = the_main_bot(&a.host);
    assert!(failback_pending(&a.host, &main));
    let held_back = pool_brain::output_allowed(&a.host, &main.session_thread_id).await;
    assert!(
        matches!(&held_back, Err(pool_brain::BrainRefusal::Unconfirmed(why)) if why.contains("stand-in")),
        "{held_back:?}"
    );
    absorb_now(&a.host).await;
    assert!(!failback_pending(&a.host, &main));
    let notes_now = notes_text(&a, "goat");
    for line in [
        "Jun likes tea",
        "Jun likes green tea",
        "Jun drinks coffee now",
    ] {
        assert!(notes_now.contains(line), "{line} in {notes_now}");
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}
