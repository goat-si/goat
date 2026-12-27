//! Pool join: the four cases, the main claim race and a cut-off run at every durable point.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::{BotProfile, BotRole, ClientFrame, LogEvent};
use goat2_control::state::{Command, ControlEntry, ControlState, Response};

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::stall::StallRecorder;

/// The replicated record as every voter applies it: one ControlState, entries in commit order.
#[derive(Default)]
struct SharedRecord {
    state: Mutex<(u64, ControlState)>,
    /// An older leader: every Pool command is answered Unsupported (format 1 only).
    old_leader: std::sync::atomic::AtomicBool,
}

impl SharedRecord {
    fn apply(&self, cmd: &Command) -> Response {
        let mut guard = self.state.lock().unwrap();
        guard.0 += 1;
        let index = guard.0;
        let mut entry = ControlEntry::new(1_000 + index, cmd);
        if self.old_leader.load(std::sync::atomic::Ordering::SeqCst) {
            // What an older build does with an entry newer than it reads.
            entry.v = goat2_control::state::ENTRY_VERSION + 1;
        }
        guard.1.apply(index, &entry)
    }

    fn pool(&self) -> goat2_control::state::PoolBots {
        self.state.lock().unwrap().1.pool.clone()
    }
}

impl PoolRecord for SharedRecord {
    async fn propose(&self, cmd: Command) -> Result<Response, String> {
        // Let two joins interleave as two machines' proposals do.
        tokio::task::yield_now().await;
        Ok(self.apply(&cmd))
    }

    async fn main(&self) -> Option<MainRef> {
        self.pool().main.map(|m| MainRef {
            bot_id: m.bot_id,
            machine: m.machine,
        })
    }

    async fn prepare(&self) -> Result<(), String> {
        Ok(())
    }

    async fn declare_worker(&self, machine: &str) -> Result<(), String> {
        self.apply(&Command::DesiredSet {
            key: goat2_control::state::pool_worker_key(machine),
            spec_json: "1".into(),
            expected: None,
        });
        Ok(())
    }

    async fn declare_no_main(&self, node: u64) -> Result<(), String> {
        self.apply(&Command::DesiredSet {
            key: goat2_control::state::pool_no_main_key(node),
            spec_json: "1".into(),
            expected: None,
        });
        Ok(())
    }
}

async fn open_host(dir: &Path) -> Host {
    open_host_switched(dir, None).await
}

/// [`open_host`] whose start takes the Pool switch `pinned` instead of `GOAT2_POOL` (`None`
/// reads the env, as production does).
async fn open_host_switched(dir: &Path, pinned: Option<bool>) -> Host {
    open_host_as(dir, pinned, None).await
}

async fn open_host_as(dir: &Path, pinned: Option<bool>, identity: Option<&str>) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    if let Some(device) = identity {
        host.set_machine(goat2_contracts::MachineRef {
            node_id: device.into(),
            name: device.into(),
        });
    }
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    if let Some(on) = pinned {
        host.bot_services().pool_switch.set(on).unwrap();
    }
    host.start(&[]).await.unwrap();
    host
}

async fn restart(host: Host, dir: &Path) -> Host {
    host.shutdown().await;
    drop(host);
    open_host(dir).await
}

/// Each test machine's node in the record.
fn node_of(machine: &str) -> u64 {
    match machine {
        "m-founder" => 1,
        "m-a" => 11,
        "m-b" => 12,
        "m-w" => 13,
        _ => 99,
    }
}

fn ctx(machine: &str, label: &str) -> JoinCtx {
    JoinCtx {
        node: node_of(machine),
        machine: machine.into(),
        label: label.into(),
        pooled: true,
    }
}

fn main_of(host: &Host) -> Option<BotProfile> {
    host.bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn log(host: &Host, bot: &BotProfile) -> Vec<LogEvent> {
    host.store()
        .read_after(&bot.session_thread_id, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect()
}

/// A person's message to the main bot, answered by the fake engine.
async fn talk_to_main(host: &Host, text: &str) {
    talk_to(host, &main_of(host).unwrap(), text).await;
}

async fn talk_to(host: &Host, main: &BotProfile, text: &str) {
    talk_on(host, &main.session_thread_id, text).await;
}

fn talk_command(host: &Host, thread: &goat2_contracts::ThreadId, text: &str) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: format!("talk-{text}"),
        thread_id: thread.clone(),
        text: text.into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: host
            .host_status()
            .and_then(|status| status.pool_owner)
            .map(|owner| {
                Box::new(goat2_contracts::ExpectedPoolOwner {
                    cluster_id: owner.cluster_id,
                    generation: owner.generation,
                    roster_revision: owner.roster_revision,
                    node_id: owner.node_id,
                })
            }),
        model_override: None,
        quoted_message: None,
    }
}

/// A person's message on one chat of a bot (its session thread or a chat tab), answered.
async fn talk_on(host: &Host, thread: &goat2_contracts::ThreadId, text: &str) {
    let finished = || {
        host.store()
            .read_after(thread, 0)
            .unwrap()
            .into_iter()
            .filter(|l| matches!(l.event, LogEvent::RunFinished(_)))
            .count()
    };
    let before = finished();
    host.command(talk_command(host, thread, text))
        .await
        .unwrap();
    eventually("the bot answered", || finished() > before).await;
}

async fn create_member(host: &Host, name: &str) -> BotProfile {
    let reply = host
        .command(create_member_frame(name))
        .await
        .expect("create member bot");
    host.bot(&reply.bot_id.unwrap()).unwrap()
}

fn create_member_frame(name: &str) -> ClientFrame {
    ClientFrame::CreateBot {
        runtime_mode: None,
        final_confirm: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("create-{name}"),
        name: name.into(),
        purpose: "Test".into(),
        face: goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "#225588".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        model_selection: goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        },
        approved_fallbacks: None,
    }
}

/// A record whose main bot is already the founder's, with the founder's member "Ops".
fn founded_record() -> Arc<SharedRecord> {
    let record = Arc::new(SharedRecord::default());
    assert!(matches!(
        record.apply(&Command::PoolMainClaim {
            bot_id: "goat".into(),
            machine: "m-founder".into(),
            node: 1,
        }),
        Response::PoolMain { won: true, .. }
    ));
    assert!(matches!(
        record.apply(&Command::PoolMemberImport {
            machine: "m-founder".into(),
            machine_label: "home".into(),
            bot_id: "bot-ops".into(),
            name: "Ops".into(),
        }),
        Response::PoolMember { created: true, .. }
    ));
    record
}

/// The join notices in a thread (the bot's own replies are `user.notified` lines too).
fn notices(events: &[LogEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            LogEvent::UserNotified(n) if n.text.starts_with("This machine joined a Pool") => {
                Some(n.text.clone())
            }
            _ => None,
        })
        .collect()
}

fn said(events: &[LogEvent], text: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, LogEvent::InputAccepted(i) if i.text == text))
}

#[tokio::test]
async fn case_a_empty_local_main_is_removed_and_start_creates_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let main = main_of(&host).expect("a fresh machine has its main bot");

    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(
        report.local_main,
        LocalMain::Discarded {
            bot_id: main.bot_id.clone()
        }
    );
    assert!(host.bots_snapshot().is_empty(), "no bot is left");
    assert!(!dir.path().join("bots/goat.json").exists());
    assert!(host.store().card(&main.session_thread_id).is_none());
    assert_eq!(record.pool().main.unwrap().machine, "m-founder");

    // Start does not make a new local main while the Pool main is elsewhere.
    let host = restart(host, dir.path()).await;
    assert!(main_of(&host).is_none());
    host.shutdown().await;
}

/// A main bot that talked only in a chat tab (its session thread is empty) is not empty: it is
/// archived whole with the tab, never deleted with it.
#[tokio::test]
async fn case_b_a_main_bot_that_talked_only_in_a_chat_tab_is_archived_with_the_tab() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let main = main_of(&host).unwrap();
    let opened = host
        .command(ClientFrame::BotChatTab {
            machine: None,
            expected_pool_owner: None,
            req_id: "r-tab".into(),
            client_request_id: "c-tab".into(),
            bot_id: main.bot_id.clone(),
            action: goat2_contracts::BotChatTabAction::Open {
                title: None,
                model_selection: None,
            },
        })
        .await
        .expect("open a chat tab");
    let tab = opened.thread_id.expect("the tab's thread");
    talk_on(&host, &tab, "said only in the second tab").await;
    assert!(
        log(&host, &main)
            .iter()
            .all(|e| !matches!(e, LogEvent::InputAccepted(_))),
        "the session thread itself holds no message"
    );

    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(
        report.local_main,
        LocalMain::Archived {
            bot_id: main.bot_id.clone(),
            name: "GOAT archive (studio)".into()
        }
    );
    let archived = host.bot(&main.bot_id).expect("archived, not deleted");
    assert!(archived.owns_chat(&tab));
    let tab_log: Vec<LogEvent> = host
        .store()
        .read_after(&tab, 0)
        .expect("the tab's thread is kept")
        .into_iter()
        .map(|l| l.event)
        .collect();
    assert!(said(&tab_log, "said only in the second tab"));
    host.shutdown().await;
}

#[tokio::test]
async fn case_b_main_with_conversation_is_archived_whole_with_one_notice() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    talk_to_main(&host, "remember the deploy key rotation").await;
    let main = main_of(&host).unwrap();
    let before = log(&host, &main);

    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    let name = "GOAT archive (studio)".to_owned();
    assert_eq!(
        report.local_main,
        LocalMain::Archived {
            bot_id: main.bot_id.clone(),
            name: name.clone()
        }
    );
    let archived = host.bot(&main.bot_id).expect("kept");
    assert_eq!(archived.role, BotRole::Member);
    assert_eq!(archived.name, name);
    assert!(archived.archived_at.is_some());
    assert_eq!(archived.session_thread_id, main.session_thread_id);
    let after = log(&host, &archived);
    assert_eq!(
        &after[..before.len()],
        &before[..],
        "the conversation is kept as it was"
    );
    assert!(said(&after, "remember the deploy key rotation"));
    assert_eq!(notices(&after), vec![archive_notice(&name)]);
    assert!(main_of(&host).is_none());

    // A restart and another run change nothing: no new main, no second notice.
    let host = restart(host, dir.path()).await;
    assert!(main_of(&host).is_none());
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    let archived = host.bot(&main.bot_id).expect("still kept");
    assert_eq!(notices(&log(&host, &archived)).len(), 1);
    assert!(said(
        &log(&host, &archived),
        "remember the deploy key rotation"
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn case_c_members_are_imported_once_and_a_taken_name_gets_one_machine_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let ops = create_member(&host, "Ops").await;
    let docs = create_member(&host, "Docs").await;

    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(
        report.renamed,
        vec![(ops.bot_id.clone(), "Ops (studio)".to_owned())]
    );
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Ops (studio)");
    assert_eq!(host.bot(&docs.bot_id).unwrap().name, "Docs");
    assert_eq!(record.pool().members.len(), 3);

    // Retries, and a run that lost its journal's member list, add nothing and never nest.
    for _ in 0..2 {
        reconcile(&host, &*record, &ctx("m-b", "studio"))
            .await
            .unwrap();
    }
    let mut journal = read_journal(dir.path()).unwrap();
    journal.members.clear();
    write_journal(dir.path(), &journal).unwrap();
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Ops (studio)");
    let pool = record.pool();
    assert_eq!(pool.members.len(), 3);
    let mut names: Vec<&str> = pool.members.values().map(|m| m.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["Docs", "Ops", "Ops (studio)"]);
    host.shutdown().await;
}

#[tokio::test]
async fn case_d_a_worker_creates_no_main_bot_and_never_claims() {
    let dir = tempfile::tempdir().unwrap();
    remember_role(dir.path(), parse_role("headless")).unwrap();
    let host = open_host(dir.path()).await;
    assert!(
        main_of(&host).is_none(),
        "a worker starts without a main bot"
    );
    assert!(!dir.path().join("bots/goat.json").exists());

    let record = SharedRecord::default();
    reconcile(&host, &record, &ctx("m-w", "rack"))
        .await
        .unwrap();
    assert_eq!(record.pool().main, None, "a worker never claims the main");
    let host = restart(host, dir.path()).await;
    assert!(main_of(&host).is_none(), "the role is remembered");
    host.shutdown().await;

    // A desktop machine that never joined a Pool still gets its main bot, with no journal.
    let desk = tempfile::tempdir().unwrap();
    let host = open_host(desk.path()).await;
    assert!(main_of(&host).is_some());
    assert!(!journal_path(desk.path()).exists());
    host.shutdown().await;
}

#[tokio::test]
async fn two_machines_claiming_at_once_leave_exactly_one_main() {
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let record = SharedRecord::default();
    let a = open_host(dir_a.path()).await;
    let b = open_host(dir_b.path()).await;
    let (ctx_a, ctx_b) = (ctx("m-a", "alpha"), ctx("m-b", "beta"));
    let (ra, rb) = tokio::join!(
        reconcile(&a, &record, &ctx_a),
        reconcile(&b, &record, &ctx_b),
    );
    let outcomes = [ra.unwrap().local_main, rb.unwrap().local_main];
    assert_eq!(
        outcomes.iter().filter(|o| **o == LocalMain::Kept).count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, LocalMain::Discarded { .. }))
            .count(),
        1
    );
    let mains = [main_of(&a).is_some(), main_of(&b).is_some()];
    assert_eq!(mains.iter().filter(|m| **m).count(), 1);
    let winner = record.pool().main.unwrap();
    assert_eq!(main_of(&a).is_some(), winner.machine == "m-a");
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn an_older_leader_changes_nothing_here() {
    let dir = tempfile::tempdir().unwrap();
    let record = SharedRecord::default();
    record
        .old_leader
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let host = open_host(dir.path()).await;
    let err = reconcile(&host, &record, &ctx("m-b", "studio"))
        .await
        .unwrap_err();
    assert!(err.contains("does not run Pool commands"), "{err}");
    assert!(main_of(&host).is_some());
    assert_eq!(
        read_journal(dir.path()).unwrap().local_main,
        LocalMain::Undecided
    );
    assert_eq!(record.pool(), Default::default());
    host.shutdown().await;
}

#[tokio::test]
async fn a_single_machine_record_keeps_its_main_and_names() {
    let dir = tempfile::tempdir().unwrap();
    let record = SharedRecord::default();
    let host = open_host(dir.path()).await;
    let first = create_member(&host, "Ops").await;
    let second = create_member(&host, "Ops").await;
    let alone = JoinCtx {
        pooled: false,
        ..ctx("m-a", "alpha")
    };
    let report = reconcile(&host, &record, &alone).await.unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    assert!(main_of(&host).is_some());
    assert_eq!(host.bot(&first.bot_id).unwrap().name, "Ops");
    assert_eq!(host.bot(&second.bot_id).unwrap().name, "Ops");
    assert!(record.pool().members.is_empty());
    host.shutdown().await;
}

/// The machine of a cut-off run: conversation (or none) on the main bot, a member "Ops".
async fn joining_machine(dir: &Path, talk: bool) -> (Host, BotProfile, BotProfile) {
    let host = open_host(dir).await;
    if talk {
        talk_to_main(&host, "keep this").await;
    }
    let main = main_of(&host).unwrap();
    let ops = create_member(&host, "Ops").await;
    (host, main, ops)
}

#[tokio::test]
async fn a_join_cut_off_at_any_point_finishes_on_restart_without_loss_or_duplicates() {
    let archive_points = [
        Point::Claimed,
        Point::Decided,
        Point::Demoted,
        Point::Noticed,
        Point::MemberProposed,
        Point::MemberRenamed,
    ];
    for point in archive_points {
        let dir = tempfile::tempdir().unwrap();
        let record = founded_record();
        let (host, main, ops) = joining_machine(dir.path(), true).await;
        let err = reconcile_with(&host, &*record, &ctx("m-b", "studio"), &|p| p == point)
            .await
            .unwrap_err();
        assert!(err.contains("cut off"), "{point:?}: {err}");
        let host = restart(host, dir.path()).await;
        assert!(
            main_of(&host).is_none() || point == Point::Claimed || point == Point::Decided,
            "{point:?}: a demoted main is never made again"
        );
        reconcile(&host, &*record, &ctx("m-b", "studio"))
            .await
            .unwrap();
        // And once more, as a later start would.
        reconcile(&host, &*record, &ctx("m-b", "studio"))
            .await
            .unwrap();

        assert!(main_of(&host).is_none(), "{point:?}: no local main");
        let archived = host.bot(&main.bot_id).expect("archived main kept");
        assert!(archived.archived_at.is_some(), "{point:?}");
        let events = log(&host, &archived);
        assert!(said(&events, "keep this"), "{point:?}: conversation kept");
        assert_eq!(notices(&events).len(), 1, "{point:?}: one notice");
        let pool = record.pool();
        assert_eq!(pool.main.unwrap().machine, "m-founder", "{point:?}");
        let mine: Vec<_> = pool
            .members
            .values()
            .filter(|m| m.machine == "m-b")
            .collect();
        assert_eq!(mine.len(), 1, "{point:?}: one import");
        assert_eq!(mine[0].name, "Ops (studio)");
        assert_eq!(
            host.bot(&ops.bot_id).unwrap().name,
            "Ops (studio)",
            "{point:?}"
        );
        host.shutdown().await;
    }

    for point in [Point::Decided, Point::Demoted, Point::ArchivedBeforeDelete] {
        let dir = tempfile::tempdir().unwrap();
        let record = founded_record();
        let (host, main, _) = joining_machine(dir.path(), false).await;
        reconcile_with(&host, &*record, &ctx("m-b", "studio"), &|p| p == point)
            .await
            .unwrap_err();
        let host = restart(host, dir.path()).await;
        let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
            .await
            .unwrap();
        assert_eq!(
            report.local_main,
            LocalMain::Discarded {
                bot_id: main.bot_id.clone()
            },
            "{point:?}"
        );
        assert!(host.bot(&main.bot_id).is_none(), "{point:?}");
        let host = restart(host, dir.path()).await;
        assert!(main_of(&host).is_none(), "{point:?}: never made again");
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_message_after_the_discard_decision_turns_it_into_an_archive() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let main = main_of(&host).unwrap();
    reconcile_with(&host, &*record, &ctx("m-b", "studio"), &|p| {
        p == Point::Decided
    })
    .await
    .unwrap_err();
    assert!(matches!(
        read_journal(dir.path()).unwrap().local_main,
        LocalMain::Discard { .. }
    ));
    talk_to_main(&host, "arrived late").await;
    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert!(matches!(report.local_main, LocalMain::Archived { .. }));
    let archived = host.bot(&main.bot_id).expect("kept");
    assert!(said(&log(&host, &archived), "arrived late"));
    host.shutdown().await;
}

#[test]
fn roles_parse() {
    assert_eq!(parse_role("worker"), Some(PoolRole::Worker));
    assert_eq!(parse_role(" Headless "), Some(PoolRole::Worker));
    assert_eq!(parse_role("desktop"), Some(PoolRole::Desktop));
    assert_eq!(parse_role("main"), None);
}

#[test]
fn an_unreadable_journal_creates_no_main() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!suppresses_local_main(dir.path()));
    std::fs::create_dir_all(dir.path().join("pool")).unwrap();
    std::fs::write(journal_path(dir.path()), b"{not json").unwrap();
    assert!(suppresses_local_main(dir.path()));
}

#[tokio::test]
async fn a_lost_journal_never_writes_a_new_main_over_the_archived_one() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    talk_to_main(&host, "precious").await;
    let main = main_of(&host).unwrap();
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    std::fs::remove_file(journal_path(dir.path())).unwrap();
    let host = restart(host, dir.path()).await;
    let kept = host
        .bot(&main.bot_id)
        .expect("the archived bot is still there");
    assert_eq!(kept.role, BotRole::Member);
    assert!(said(&log(&host, &kept), "precious"));
    assert!(main_of(&host).is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn a_name_the_person_gives_after_the_import_stays() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let ops = create_member(&host, "Ops").await;
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Ops (studio)");
    registry::update_bot(&host, &ops.bot_id, |b| b.name = "Deploys".into()).unwrap();
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Deploys");
    host.shutdown().await;
}

#[tokio::test]
async fn a_member_name_too_long_for_the_record_is_skipped_and_the_rest_import() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let long = create_member(
        &host,
        &"L".repeat(goat2_control::MAX_METADATA_STRING_BYTES + 1),
    )
    .await;
    let ops = create_member(&host, "Ops").await;
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Ops (studio)");
    assert_eq!(
        host.bot(&long.bot_id).unwrap().name.len(),
        goat2_control::MAX_METADATA_STRING_BYTES + 1
    );
    assert_eq!(record.pool().members.len(), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn a_worker_gives_up_its_existing_main_bot_at_once() {
    for talk in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        if talk {
            talk_to_main(&host, "from my desktop days").await;
        }
        let main = main_of(&host).unwrap();
        remember_role(dir.path(), Some(PoolRole::Worker)).unwrap();
        // No Pool main anywhere yet: a worker still never keeps one.
        let record = SharedRecord::default();
        let report = reconcile(&host, &record, &ctx("m-w", "rack"))
            .await
            .unwrap();
        assert!(main_of(&host).is_none(), "talk={talk}");
        assert_eq!(record.pool().main, None, "a worker never claims");
        if talk {
            assert!(matches!(report.local_main, LocalMain::Archived { .. }));
            let kept = host.bot(&main.bot_id).unwrap();
            assert!(said(&log(&host, &kept), "from my desktop days"));
        } else {
            assert!(matches!(report.local_main, LocalMain::Discarded { .. }));
        }
        let host = restart(host, dir.path()).await;
        assert!(main_of(&host).is_none(), "talk={talk}");
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_rename_between_a_cut_off_import_and_its_retry_stays() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let ops = create_member(&host, "Ops").await;
    reconcile_with(&host, &*record, &ctx("m-b", "studio"), &|p| {
        p == Point::MemberRenamed
    })
    .await
    .unwrap_err();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Ops (studio)");
    registry::update_bot(&host, &ops.bot_id, |b| b.name = "Deploys".into()).unwrap();
    let host = restart(host, dir.path()).await;
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Deploys");
    host.shutdown().await;
}

/// A run cut off after the record committed the import but before the journal said so: the
/// person renames the bot, and the retry (sending the new name) must leave it, as the rename
/// after a journaled import does.
#[tokio::test]
async fn a_rename_between_an_unjournaled_import_and_its_retry_stays() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let ops = create_member(&host, "Ops").await;
    // What the cut-off run committed.
    assert!(matches!(
        record.apply(&Command::PoolMemberImport {
            machine: "m-b".into(),
            machine_label: "studio".into(),
            bot_id: ops.bot_id.to_string(),
            name: "Ops".into(),
        }),
        Response::PoolMember { created: true, .. }
    ));
    registry::update_bot(&host, &ops.bot_id, |b| b.name = "Deploys".into()).unwrap();
    reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(host.bot(&ops.bot_id).unwrap().name, "Deploys");
    let j = read_journal(dir.path()).unwrap();
    assert_eq!(j.members[ops.bot_id.as_str()].source_name, "Ops");
    host.shutdown().await;
}

/// The journal says the machine enrolled before its first claim goes out: a run cut off before the
/// claim's answer is saved leaves a machine its brain gate treats as in a Pool.
#[tokio::test]
async fn a_machine_is_enrolled_before_its_first_claim() {
    let dir = tempfile::tempdir().unwrap();
    let record = SharedRecord::default();
    record
        .old_leader
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let host = open_host(dir.path()).await;
    reconcile(&host, &record, &ctx("m-a", "alpha"))
        .await
        .unwrap_err();
    let j = read_journal(dir.path()).unwrap();
    assert!(j.enrolled);
    assert_eq!(j.main, None);
    host.shutdown().await;
}

/// A worker says so in the record, so the record never gives it the brain.
#[tokio::test]
async fn a_worker_is_recorded_as_one_and_never_gets_the_brain() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    remember_role(dir.path(), Some(PoolRole::Worker)).unwrap();
    let host = open_host(dir.path()).await;
    reconcile(&host, &*record, &ctx("m-w", "rack"))
        .await
        .unwrap();
    assert_eq!(
        record.apply(&Command::PoolBrainAcquire {
            machine: "m-w".into(),
            node: node_of("m-w"),
            ttl_ms: 15_000,
            wall_ms: 1_000,
            waited_ms: 0,
        }),
        Response::PoolRefused {
            reason: goat2_control::state::PoolRefusal::Worker
        }
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_message_after_the_demotion_archives_it_under_one_name() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    let main = main_of(&host).unwrap();
    reconcile_with(&host, &*record, &ctx("m-b", "studio"), &|p| {
        p == Point::Demoted
    })
    .await
    .unwrap_err();
    let demoted = host.bot(&main.bot_id).unwrap();
    assert_eq!(demoted.name, "GOAT archive (studio)");
    talk_to(&host, &demoted, "after the demotion").await;
    let report = reconcile(&host, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(
        report.local_main,
        LocalMain::Archived {
            bot_id: main.bot_id.clone(),
            name: "GOAT archive (studio)".into()
        }
    );
    let kept = host.bot(&main.bot_id).unwrap();
    assert_eq!(kept.name, "GOAT archive (studio)");
    assert!(said(&log(&host, &kept), "after the demotion"));
    host.shutdown().await;
}

/// The live path: the server installs the control plane after host start; the join task then
/// records this build's entry format and claims the main bot on the real control node.
#[tokio::test]
async fn the_host_claims_its_main_bot_once_its_control_plane_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    // Host start with the switch as an unset GOAT2_POOL gives it: on.
    let host = open_host_switched(
        dir.path(),
        Some(goat2_control::node::pool_switch_from(None)),
    )
    .await;
    assert!(
        host.bot_services()
            .pool_on
            .load(std::sync::atomic::Ordering::Relaxed)
    );
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let node = cp.node().unwrap();
    let start = Instant::now();
    loop {
        let main = node.read(|s| s.pool.main.clone()).await;
        if let Some(main) = main {
            assert_eq!(main.machine, "m-solo");
            assert_eq!(main.bot_id, "goat");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no claim");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    eventually("the journal says kept", || {
        read_journal(dir.path()).is_ok_and(|j| j.local_main == LocalMain::Kept)
    })
    .await;
    assert!(main_of(&host).is_some(), "the founder keeps its main bot");
    assert_eq!(
        node.read(|s| s.entry_format_of(node.id())).await,
        goat2_control::state::ENTRY_VERSION
    );
    host.shutdown().await;
    cp.shutdown().await;
}

/// Host start takes the Pool switch from GOAT2_POOL (on unless it says `0` / `false` / `off`)
/// unless a test pinned it, the same switch the control node reads.
#[tokio::test]
async fn host_start_takes_the_pool_switch_from_goat2_pool_unless_a_test_pins_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    assert_eq!(
        host.bot_services()
            .pool_on
            .load(std::sync::atomic::Ordering::Relaxed),
        goat2_control::node::pool_switch_from_env()
    );
    assert_eq!(switch(&host), goat2_control::node::pool_switch_from_env());
    host.shutdown().await;
    for pinned in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host_switched(dir.path(), Some(pinned)).await;
        assert_eq!(
            host.bot_services()
                .pool_on
                .load(std::sync::atomic::Ordering::Relaxed),
            pinned
        );
        host.shutdown().await;
    }
}

/// A record that the machine with node 1 formed alone: it is the founder, nothing claimed yet.
fn record_founded_by_node_1() -> Arc<SharedRecord> {
    let record = Arc::new(SharedRecord::default());
    record.apply(&Command::DesiredSet {
        key: goat2_control::state::POOL_FOUNDER_KEY.into(),
        spec_json: "1".into(),
        expected: None,
    });
    record
}

#[tokio::test]
async fn a_joiner_faster_than_the_founder_changes_nothing_until_the_founder_claims() {
    let (dir_f, dir_j) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let record = record_founded_by_node_1();
    let founder = open_host(dir_f.path()).await;
    talk_to_main(&founder, "the founder's history").await;
    let joiner = open_host(dir_j.path()).await;
    let joiner_main = main_of(&joiner).unwrap();

    // The joiner runs first: it waits, its main bot stays as it is.
    let err = reconcile(&joiner, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap_err();
    assert!(err.contains("waiting for the Pool's founder"), "{err}");
    assert_eq!(main_of(&joiner).unwrap(), joiner_main);
    assert_eq!(
        read_journal(dir_j.path()).unwrap().local_main,
        LocalMain::Undecided
    );
    assert_eq!(record.pool().main, None);

    // The founder keeps its main; the joiner then gives its (empty) one up.
    let report = reconcile(&founder, &*record, &ctx("m-founder", "home"))
        .await
        .unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    assert!(said(
        &log(&founder, &main_of(&founder).unwrap()),
        "the founder's history"
    ));
    let report = reconcile(&joiner, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert!(matches!(report.local_main, LocalMain::Discarded { .. }));
    assert!(main_of(&joiner).is_none());
    founder.shutdown().await;
    joiner.shutdown().await;
}

#[tokio::test]
async fn a_founder_that_is_a_worker_lets_the_first_joiner_hold_the_main() {
    let (dir_w, dir_j) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let record = record_founded_by_node_1();
    remember_role(dir_w.path(), Some(PoolRole::Worker)).unwrap();
    let worker = open_host(dir_w.path()).await;
    reconcile(&worker, &*record, &ctx("m-founder", "rack"))
        .await
        .unwrap();
    let joiner = open_host(dir_j.path()).await;
    let report = reconcile(&joiner, &*record, &ctx("m-b", "studio"))
        .await
        .unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    assert_eq!(record.pool().main.unwrap().machine, "m-b");
    worker.shutdown().await;
    joiner.shutdown().await;
}

#[tokio::test]
async fn a_machine_that_holds_the_main_keeps_it_when_it_becomes_a_worker() {
    let dir = tempfile::tempdir().unwrap();
    let record = SharedRecord::default();
    let host = open_host(dir.path()).await;
    talk_to_main(&host, "still mine").await;
    let report = reconcile(&host, &record, &ctx("m-a", "alpha"))
        .await
        .unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    remember_role(dir.path(), Some(PoolRole::Worker)).unwrap();
    let host = restart(host, dir.path()).await;
    let report = reconcile(&host, &record, &ctx("m-a", "alpha"))
        .await
        .unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    let main = main_of(&host).expect("the Pool's main bot stays");
    assert!(said(&log(&host, &main), "still mine"));
    assert_eq!(record.pool().main.unwrap().machine, "m-a");
    host.shutdown().await;
}

#[tokio::test]
async fn with_the_switch_off_an_active_control_plane_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    // GOAT2_POOL=0 at host start.
    let host = open_host_switched(dir.path(), Some(false)).await;
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-off".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let tasks = host.tracked_tasks();
    start_with(&host, false);
    assert_eq!(host.tracked_tasks(), tasks, "no join task starts");
    // discipline-allow: test-fixed-sleep absence check: no join task may run within this window (moved verbatim from goat2-host-core)
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let node = cp.node().unwrap();
    assert_eq!(node.read(|s| s.pool.clone()).await, Default::default());
    assert!(!journal_path(dir.path()).exists());
    assert!(main_of(&host).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

/// What clients are told about the Pool (pool_view), on the same record and hosts as the join.
#[path = "pool_view_tests.rs"]
mod view;

#[path = "pool_6135_tests.rs"]
mod issue_6135;

#[path = "pool_6215_tests.rs"]
mod issue_6215;
#[path = "pool_proactive_tests.rs"]
mod pool_proactive_tests;

#[path = "pool_6312_tests.rs"]
mod issue_6312;

#[tokio::test]
async fn auto_hub_rolling_upgrade_chooses_real_history_and_preserves_stale_main() {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let secondary = open_host_as(a.path(), Some(true), Some("first")).await;
    let owner = open_host_as(b.path(), Some(true), Some("second")).await;
    talk_to_main(&secondary, "Older local plan").await;
    let old = main_of(&secondary).unwrap();
    let first = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        a.path().to_owned(),
        "first".into(),
    ))
    .await
    .unwrap();
    assert!(
        first.is_active(),
        "fresh production config must start the local Hub"
    );
    assert!(secondary.control_plane_slot().set(first.clone()).is_ok());
    eventually("initial local Home", || {
        first.fleet_home_device_id().as_deref() == Some("first")
    })
    .await;
    let member = create_member(&owner, "Planner").await;
    talk_to_main(&owner, "Current plan").await;
    talk_to(&owner, &member, "Latest activity").await;
    let second = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        b.path().to_owned(),
        "second".into(),
    ))
    .await
    .unwrap();
    assert!(owner.control_plane_slot().set(second.clone()).is_ok());
    eventually("second local Home", || {
        second.fleet_home_device_id().as_deref() == Some("second")
    })
    .await;
    assert_ne!(
        first.health_snapshot().await.cluster_id,
        second.health_snapshot().await.cluster_id
    );
    let _mesh = crate::bot::auto_hub::tests::link(&secondary, &owner).await;
    eventually("secondary archives the original", || {
        secondary
            .bot(&old.bot_id)
            .is_some_and(|profile| profile.archived_at.is_some() && profile.role == BotRole::Member)
    })
    .await;
    eventually("secondary sees the owner", || {
        super::super::pool_view::for_clients(&secondary).is_some_and(|v| v.node_id == "second")
    })
    .await;
    assert_eq!(
        first.health_snapshot().await.cluster_id,
        second.health_snapshot().await.cluster_id
    );
    assert_eq!(first.fleet_home_device_id().as_deref(), Some("second"));
    assert!(said(&log(&secondary, &old), "Older local plan"));
    assert!(said(&log(&owner, &member), "Latest activity"));
    crate::bot::auto_hub::tests::move_home(&secondary, &owner).await;
    eventually("installed roster is available", || {
        secondary.roster_main().is_some()
    })
    .await;
    let moved = secondary.roster_main().unwrap();
    assert_eq!(main_of(&secondary).unwrap().bot_id, moved.bot_id);
    assert_ne!(moved.session_thread_id, old.session_thread_id);
    assert!(said(&log(&secondary, &moved), "Current plan"));
    assert!(said(&log(&secondary, &old), "Older local plan"));
    let planner = secondary
        .bots_snapshot()
        .into_iter()
        .find(|bot| bot.name == "Planner" && bot.archived_at.is_none())
        .unwrap();
    assert!(said(&log(&secondary, &planner), "Latest activity"));
    assert_eq!(second.fleet_home_device_id().as_deref(), Some("first"));
    // The new owner must wait at least one full lease TTL on its own
    // monotonic clock after observing a lapsed lease, then a keeper tick.
    let prior_ttl = first
        .node()
        .unwrap()
        .read(|s| s.pool.brain_lease.as_ref().unwrap().ttl_ms)
        .await;
    tokio::time::timeout(
        Duration::from_millis(prior_ttl) + 4 * crate::bot::pool_brain::BRAIN_RENEW_EVERY,
        async {
            let mut updates = secondary.watch_host_status();
            while !(secondary
                .host_status()
                .and_then(|status| status.pool_owner)
                .is_some_and(|owner| owner.phase == goat2_contracts::PoolOwnerPhase::Ready)
                && crate::bot::pool_brain::held(&secondary).is_some())
            {
                updates
                    .changed()
                    .await
                    .expect("status stream closed during handover");
            }
        },
    )
    .await
    .expect("new Hub ready for an addressed turn");
    talk_to(&secondary, &moved, "Continue the plan").await;
    assert!(said(&log(&secondary, &moved), "Continue the plan"));
    assert!(!said(&log(&secondary, &old), "Continue the plan"));
    secondary.shutdown().await;
    owner.shutdown().await;
}

#[tokio::test]
async fn fresh_solo_can_update_main_before_the_first_periodic_renewal() {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_as(dir.path(), Some(true), Some("first")).await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        dir.path().to_owned(),
        "first".into(),
    ))
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let node = cp.node().unwrap();
    eventually("committed solo roster", || {
        node.try_read(|s| s.hub.as_ref().is_some_and(|h| h.ready())) == Some(true)
    })
    .await;
    let write = host.bot_runtime().begin_bot_write(&host).await.unwrap();
    assert!(crate::bot::pool_brain::held(&host).is_some());
    write.finish(&host).await.unwrap();
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn assigned_member_never_reverts_to_an_unfenced_local_bot_on_restart() {
    use crate::control_plane::ControlPlaneHandle;
    for failed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let original = open_host_as(dir.path(), Some(true), Some("first")).await;
        let member = create_member(&original, "Planner").await;
        talk_to(&original, &member, "Existing plan").await;
        original.shutdown().await;
        drop(original);
        std::fs::write(
            dir.path().join("fleet-assignment.json"),
            br#"{"mesh":"fixture","founder":"first","origin":"first","cluster":"00367b68-60ef-4499-831b-c9af71b92617","operation":"00367b68-60ef-4499-831b-c9af71b92618"}"#,
        ).unwrap();
        let host = open_host_as(dir.path(), Some(failed), Some("first")).await;
        let cp = if failed {
            ControlPlaneHandle::failed("unreadable cluster".into())
        } else {
            ControlPlaneHandle::disabled()
        };
        assert!(host.control_plane_slot().set(cp.clone()).is_ok());
        let send = host
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "stale".into(),
                client_request_id: "stale".into(),
                thread_id: member.session_thread_id.clone(),
                text: "Stale write".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await;
        assert!(send.is_err(), "former owner accepted a stale member write");
        assert!(host.roster_bots().is_empty());
        assert!(
            host.command(ClientFrame::ArchiveBot {
                req_id: "archive".into(),
                client_request_id: "archive".into(),
                machine: None,
                bot_id: member.bot_id.clone(),
            })
            .await
            .is_err()
        );
        assert!(host.bot(&member.bot_id).unwrap().archived_at.is_none());
        let personal: ClientFrame = serde_json::from_value(serde_json::json!({
            "type":"start_thread","reqId":"personal","clientRequestId":"personal",
            "kind":"user","title":"Personal","modelSelection":{"instanceId":"codex","model":"gpt-5"},
            "cwd":dir.path()
        })).unwrap();
        let id = host.command(personal).await.unwrap().thread_id.unwrap();
        talk_on(&host, &id, "Unrelated work").await;
        assert!(host.bot_runtime().begin_bot_write(&host).await.is_err());
        assert!(
            crate::bot::pool_brain::output_allowed(&host, &member.session_thread_id)
                .await
                .is_err()
        );
        assert!(said(&log(&host, &member), "Existing plan"));
        assert!(!said(&log(&host, &member), "Stale write"));
        host.shutdown().await;
        cp.shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_owner_accepts_messages_while_three_voters_lack_replica_rpc() {
    three_voters(false).await;
}

#[tokio::test]
async fn auto_hub_follower_owner_can_write_without_the_leaders_application_rpc() {
    three_voters(true).await;
}

async fn solo_hosts(
    names: &[&str],
) -> (
    Vec<tempfile::TempDir>,
    std::collections::BTreeMap<String, Host>,
) {
    let mut dirs = Vec::new();
    let mut hosts = std::collections::BTreeMap::new();
    for &name in names {
        let dir = tempfile::tempdir().unwrap();
        let host = solo_host(dir.path(), name).await;
        hosts.insert(name.to_owned(), host);
        dirs.push(dir);
    }
    (dirs, hosts)
}

#[tokio::test]
async fn auto_hub_legacy_learner_cannot_lock_out_board_writes() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::legacy_learner(&hosts, async |text| {
        talk_to_main(&hosts["first"], text).await;
    })
    .await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_mixed_learners_keep_the_compatible_board_receipt() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::mixed_learners(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_remote_leader_keeps_the_board_receipt_with_a_legacy_peer() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::remote_leader_keeps_board_receipt(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_remote_leader_keeps_a_legacy_replica_without_boards() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::remote_leader_keeps_a_legacy_replica_without_boards(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn standby_off(names: &[&str]) {
    use crate::bot::auto_hub::standby_tests as standby;
    let (_dirs, hosts) = solo_hosts(names).await;
    let owner = &hosts["first"];
    standby::off_on_off(&hosts, async |text| {
        talk_to_main(owner, text).await;
        eventually("turn released its Hub write", || {
            owner.bot_admission().drained_for_tests()
        })
        .await;
    })
    .await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_standby_is_off_until_a_person_turns_it_on_with_a_learner() {
    standby_off(&["first", "second"]).await;
}

#[tokio::test]
async fn auto_hub_standby_is_off_until_a_person_turns_it_on_with_three_voters() {
    standby_off(&["first", "second", "third"]).await;
}

#[tokio::test]
async fn auto_hub_standby_follows_the_chosen_list_whoever_leads() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third", "alpha"]).await;
    crate::bot::auto_hub::standby_tests::chosen_list(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_device_replacement_moves_the_hub_it_coordinates() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::replacement::tests::moves_the_hub_it_coordinates(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_idle_passes_send_no_heartbeats() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::idle_passes_send_no_heartbeats(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_standby_copies_only_to_the_chosen_machine() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::standby_tests::chosen_machine(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_oversized_attachment_cannot_poison_future_writes() {
    use crate::bot::auto_hub::tests::{clean, connect_learner, join_learners};
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    let (_locks, _) = join_learners(&hosts).await;
    let _peers = connect_learner(&hosts);
    let owner = &hosts["first"];
    let thread = main_of(owner).unwrap().session_thread_id;
    let size = 33 * 1024 * 1024;
    let uploads = owner.attachment_uploads();
    let url = uploads
        .create(
            Some(&thread),
            "large",
            goat2_contracts::AttachmentUploadRequest::File {
                name: "large.bin".into(),
                mime_type: "application/octet-stream".into(),
                size_bytes: size,
            },
        )
        .unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let file = uploads
        .put_stream(
            token,
            size,
            futures_util::stream::once(async move { Ok(vec![0; size as usize]) }),
        )
        .await
        .unwrap();
    clean(owner).await;
    let mut frame = talk_command(owner, &thread, "oversized");
    let ClientFrame::SendInput { attachments, .. } = &mut frame else {
        unreachable!()
    };
    *attachments = Some(vec![file]);
    let refused = owner.command(frame).await.unwrap_err();
    let next = owner
        .command(talk_command(owner, &thread, "after refusal"))
        .await;
    assert!(
        next.is_ok(),
        "first refusal: {refused:?}, later send: {:?}",
        next.err()
    );
    assert_eq!(refused.reason, "payload_too_large");
    assert!(!said(&log(owner, &main_of(owner).unwrap()), "oversized"));
    clean(owner).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn three_voters(move_leader: bool) {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    let owner = &hosts["first"];
    let member = create_member(owner, "Planner").await;
    crate::bot::auto_hub::tests::with_unavailable_replicas(&hosts, move_leader, async |text| {
        talk_to_main(owner, text).await;
        assert!(said(&log(owner, &main_of(owner).unwrap()), text));
        if !move_leader && !said(&log(owner, &member), "member while disconnected") {
            talk_to(owner, &member, "member while disconnected").await;
            assert!(said(&log(owner, &member), "member while disconnected"));
        }
        // A send confirms local acceptance. The test takes an exclusive seal after this turn.
        eventually("turn released its Hub write", || {
            owner.bot_admission().drained_for_tests()
        })
        .await;
    })
    .await;
    // The third voter is already down. A cached permit must stop working as soon as
    // the remaining owner loses contact with the second voter.
    if !move_leader {
        use crate::bot::pool_brain as brain;
        let thread = &member.session_thread_id;
        brain::output_allowed(owner, thread).await.unwrap();
        let node = owner.control_plane().node().unwrap();
        hosts["second"].control_plane().shutdown().await;
        eventually("owner loses quorum", || {
            let view = node.metrics_view();
            view.leader.is_none() || (view.leading && !view.quorum_fresh)
        })
        .await;
        assert!(brain::output_still_valid(owner, thread).is_err());
        issue_6135::assert_reason(
            brain::output_allowed(owner, thread).await.unwrap_err(),
            "quorum",
        );
    }
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_expired_permit_during_seal_reconfirms_the_same_lease() {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_as(dir.path(), Some(true), Some("first")).await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        dir.path().to_owned(),
        "first".into(),
    ))
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    eventually("solo lease", || {
        crate::bot::pool_brain::held(&host).is_some()
    })
    .await;
    let main = main_of(&host).unwrap();
    crate::bot::auto_hub::tests::expire_during_seal(
        &host,
        &main.session_thread_id,
        talk_to_main(&host, "after long seal"),
    )
    .await;
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn issue_6135_slow_replica_does_not_block_finishing_or_new_writes() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::slow_replica(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_flush_admits_bot_writes_while_a_receiver_is_slow() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::flush_admits_writes(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_stalled_receiver_delays_no_other_copy_and_gives_up() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::stalled_receiver(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_copies_only_to_the_voter_quorum() {
    let names = ["first", "second", "third", "alpha", "bravo", "charlie"];
    let (_dirs, hosts) = solo_hosts(&names).await;
    crate::bot::auto_hub::tests::copies_only_to_the_quorum(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn issue_6394_sleeps_not_auto_promoted_and_voters_demote_and_repromote() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::voters::tests::issue_6394_voter_policy_demote_and_repromote(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn issue_6135_multivoter_timer_claim_must_have_a_free_seal() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::timer_admission(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn issue_6470_multivoter_timer_claim_blocks_on_remaining_receiver_and_refuses_no_replica() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::tests::timer_admission_with_offline_peers(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn timers_6212_ignore_non_hub_learner() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::ineligible_learner(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn prune_6212_keeps_bound_and_restores_solo_writes_after_forget() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::prune_forgotten(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn solo_host(dir: &Path, name: &str) -> Host {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};

    let host = open_host_as(dir, Some(true), Some(name)).await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig {
        mode: ControlPlaneMode::Auto,
        ..ControlPlaneConfig::standalone(dir.to_owned(), name.into())
    })
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    eventually("solo Hub lease", || {
        crate::bot::pool_brain::held(&host).is_some()
    })
    .await;
    host
}

#[tokio::test]
async fn offline_6212_claims_during_write_and_reseals() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::offline_timers(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn solo_edits(owner: &Host, name: &str) {
    let bot = create_member(owner, name).await;
    owner
        .command(ClientFrame::ArchiveBot {
            machine: None,
            req_id: "archive".into(),
            client_request_id: format!("archive-{name}"),
            bot_id: bot.bot_id.clone(),
        })
        .await
        .unwrap();
    assert!(owner.bot(&bot.bot_id).unwrap().archived_at.is_some());
    owner
        .command(ClientFrame::RestoreBot {
            machine: None,
            req_id: "restore".into(),
            client_request_id: format!("restore-{name}"),
            bot_id: bot.bot_id.clone(),
        })
        .await
        .unwrap();
    assert!(owner.bot(&bot.bot_id).unwrap().archived_at.is_none());
    crate::bot::auto_hub::tests::solo_ack(owner).await;
}

#[tokio::test]
async fn clean_6212_last_replica_allows_roster_and_ack_after_restart() {
    let (dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::remove_last(&hosts, false).await;
    solo_edits(&hosts["first"], "Before").await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
    drop(hosts);
    let owner = solo_host(dirs[0].path(), "first").await;
    solo_edits(&owner, "After").await;
    owner.shutdown().await;
    owner.control_plane().shutdown().await;
}

#[tokio::test]
async fn dirty_6212_last_replica_allows_ack_but_refuses_roster() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::tests::remove_last(&hosts, true).await;
    let owner = &hosts["first"];
    crate::bot::auto_hub::tests::solo_ack(owner).await;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        owner.command(create_member_frame("Unavailable")),
    )
    .await
    .unwrap();
    let Err(err) = result else {
        panic!("published unsealed roster")
    };
    assert_eq!(err.reason, "brain_fenced");
    assert!(err.message.contains("standby computer"), "{}", err.message);
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn prune_case(binding: Option<bool>, formatted: bool, delayed: bool) {
    let (_dirs, hosts) = solo_hosts(&["first"]).await;
    let owner = &hosts["first"];
    crate::bot::auto_hub::tests::check_prune(owner, binding, formatted, delayed).await;
    owner.shutdown().await;
    owner.control_plane().shutdown().await;
}

#[tokio::test]
async fn prune_6212_keeps_delayed_binding() {
    prune_case(Some(false), true, true).await;
}
#[tokio::test]
async fn prune_6212_keeps_broken_store() {
    prune_case(None, false, false).await;
}
#[tokio::test]
async fn prune_6212_removes_unbound_after_grace() {
    prune_case(Some(false), true, false).await;
}
#[tokio::test]
async fn prune_6212_removes_bound_stranded_join() {
    prune_case(Some(true), false, false).await;
}

#[tokio::test]
async fn prune_6212_never_matched_desktop_rejoins() {
    let (_dirs, hosts) = solo_hosts(&["first", "lost"]).await;
    crate::bot::auto_hub::tests::rejoin_after_prune(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn prune_6212_rechecks_binding_under_gate() {
    let (_dirs, hosts) = solo_hosts(&["first"]).await;
    let owner = &hosts["first"];
    crate::bot::auto_hub::tests::rebind_during_prune(owner).await;
    owner.shutdown().await;
    owner.control_plane().shutdown().await;
}

#[tokio::test]
async fn auto_hub_6828_idle_check_leaves_hub_clean_and_allows_create_bot() {
    use crate::bot::auto_hub::tests::{clean, full_mesh_voters, hub_state};
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    let (_locks, _peers) = full_mesh_voters(&hosts).await;
    let owner = &hosts["first"];
    let thread = main_of(owner).unwrap().session_thread_id;

    // Run one real bot write and seal Clean so we have a clean baseline revision.
    let write = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    write.finish(owner).await.unwrap();
    let receipt = clean(owner).await;
    let before = hub_state(owner).await.unwrap();
    assert!(before.dirty.is_none() && before.clean.is_some());
    assert_eq!(before.revision, receipt.revision);

    // Trigger repeated no-op Msg::IdleCheck ticks directly on the main bot actor mailbox.
    for gen_ in 0..10u64 {
        owner.send(&thread, goat2_host_core::core::actor::Msg::IdleCheck(gen_));
    }
    // discipline-allow: test-fixed-sleep allow no-op IdleCheck ticks to drain without enqueueing a write-reserving barrier message
    tokio::time::sleep(Duration::from_millis(150)).await;

    let after = hub_state(owner).await.unwrap();
    assert!(
        after.dirty.is_none() && after.clean.is_some(),
        "repeated no-op IdleCheck ticks must leave Hub clean: {after:?}"
    );
    assert_eq!(
        after.revision, before.revision,
        "repeated no-op IdleCheck ticks must not bump Hub revision"
    );

    // CreateBot succeeds immediately without hitting Reason::BrainFenced.
    let created = owner
        .command(create_member_frame("AfterIdle"))
        .await
        .expect("CreateBot must succeed after repeated IdleCheck ticks");
    assert!(created.bot_id.is_some());

    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_6828_create_bot_flushes_dirty_hub_instead_of_fencing() {
    use crate::bot::auto_hub::tests::{full_mesh_voters, hub_state};
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    let (_locks, _peers) = full_mesh_voters(&hosts).await;
    let owner = &hosts["first"];

    // Simulate a finished real bot turn whose dirty revision has not yet been sealed by tick().
    let write = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    write.finish(owner).await.unwrap();
    let dirty_state = hub_state(owner).await.unwrap();
    assert!(dirty_state.dirty.is_some() && dirty_state.clean.is_none());

    let created = owner
        .command(create_member_frame("WhileDirty"))
        .await
        .expect("CreateBot must flush pending dirty Hub revision cleanly");
    let bot_id = created.bot_id.expect("created bot_id");
    assert!(owner.roster_bot(&bot_id).is_some());

    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_7510_standby_off_releases_a_leftover_revision_without_a_copy() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::standby_tests::off_releases_a_leftover_revision(&hosts, async |name| {
        let bot = create_member(&hosts["first"], name).await;
        assert!(hosts["first"].roster_bot(&bot.bot_id).is_some());
    })
    .await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

async fn standby_off_ends_a_copy(create: bool) {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    let owner = &hosts["first"];
    let create = create.then_some(async |name: &'static str| {
        let bot = create_member(owner, name).await;
        assert!(owner.roster_bot(&bot.bot_id).is_some());
    });
    crate::bot::auto_hub::standby_tests::off_ends_a_copy_under_way(&hosts, create).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_7510_standby_off_ends_a_copy_that_holds_a_new_bot() {
    standby_off_ends_a_copy(true).await;
}

#[tokio::test]
async fn auto_hub_7510_standby_off_ends_a_copy_that_holds_a_timer() {
    standby_off_ends_a_copy(false).await;
}

#[tokio::test]
async fn auto_hub_7510_standby_off_ends_a_claim_under_way() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::standby_tests::off_ends_a_claim_under_way(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

/// A refusal after the wait says what held the edit, and a later try passes (#7510).
#[tokio::test]
async fn auto_hub_7510_an_edit_held_by_other_bot_work_says_so() {
    let (_dirs, hosts) = solo_hosts(&["first"]).await;
    let owner = &hosts["first"];
    let producer = owner.roster_writer().unwrap();
    let refused = owner.command(create_member_frame("Held")).await;
    let refused = refused.expect_err("another producer holds the roster");
    assert_eq!(refused.reason, "brain_fenced");
    assert!(refused.message.contains("busy"), "{}", refused.message);
    drop(producer);
    create_member(owner, "Later").await;
    owner.shutdown().await;
    owner.control_plane().shutdown().await;
}

#[tokio::test]
async fn auto_hub_7510_standby_on_still_certifies_before_a_new_bot() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::standby_tests::on_keeps_the_clean_barrier(&hosts, async |name| {
        let made = hosts["first"].command(create_member_frame(name)).await;
        made.map(drop).map_err(|e| e.message)
    })
    .await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_7510_standby_off_releases_a_leftover_revision_beside_an_absent_learner() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    crate::bot::auto_hub::standby_tests::off_releases_beside_an_absent_learner(
        &hosts,
        async |name| drop(create_member(&hosts["first"], name).await),
    )
    .await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_7510_a_release_keeps_an_unfinished_archive() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    let owner = &hosts["first"];
    let bot = create_member(owner, "Leaving").await.bot_id;
    crate::bot::auto_hub::standby_tests::off_release_keeps_an_unfinished_archive(
        &hosts,
        async || {
            let frame = ClientFrame::ArchiveBot {
                machine: None,
                req_id: "a".into(),
                client_request_id: "archive-leaving".into(),
                bot_id: bot.clone(),
            };
            owner.command(frame).await.expect_err("no copy is taken");
        },
        async |name| drop(create_member(owner, name).await),
    )
    .await;
    assert!(owner.roster_bot(&bot).is_none());
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn auto_hub_7510_released_receipts_are_no_copies() {
    let (_dirs, hosts) = solo_hosts(&["first", "second", "third"]).await;
    crate::bot::auto_hub::standby_tests::released_receipts_are_no_copies(&hosts).await;
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}
