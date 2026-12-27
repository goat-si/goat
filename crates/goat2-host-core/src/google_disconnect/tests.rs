//! A whole confirmed disconnect against a scratch host with a fake engine. Every text is synthetic.

use std::path::Path;

use goat2_contracts::*;
use serde_json::json;

use std::collections::{BTreeMap, BTreeSet};

use goat2_host_ports::connectors::google_purge::{PurgeJournal, PurgePhase, PurgeThread};

use super::*;
use crate::api::Reason;
use crate::core::HostOptions;
use crate::core::actor::NewInput;
use crate::core::commands::ask;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

/// What the connector returned and everything written from it.
const CANARY: &str = "SYNTHETIC-CANARY-dentist-at-noon";

struct Fixture {
    dir: tempfile::TempDir,
    host: Host,
    engine: FakeEngine,
}

fn open(dir: &Path) -> (Host, FakeEngine) {
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(LaneAStore::open(dir).unwrap().0),
        Arc::new(engine.clone()),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    (host, engine)
}

fn id(name: &str) -> ThreadId {
    ThreadId::new(name)
}

fn session(name: &str) -> EngineRef {
    EngineRef {
        driver: EngineDriver::Codex,
        id: format!("session-{name}"),
    }
}

fn created(title: &str) -> ThreadCreated {
    let mut created = crate::test_store::created();
    created.title = title.into();
    created.engine.provider_instance_id = "codex".into();
    created.engine.model_selection.instance_id = "codex".into();
    created.engine.cwd = "/tmp".into();
    created
}

fn item(run: &str, item: &str, body: serde_json::Value) -> LogEvent {
    let mut wire = json!({"id": item, "threadId": "t", "ordinal": 1, "status": "completed",
        "updatedAt": "2026-12-23T00:00:00Z"});
    wire.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    serde_json::from_value(json!({"type": "item.completed", "runId": run, "item": wire})).unwrap()
}

/// A finished run: the person's message, a tool row when `tool` names one, and the answer.
fn run(n: usize, engine: &str, tool: Option<&str>, answer: &str) -> Vec<LogEvent> {
    let (run, input) = (format!("run{n}"), format!("in{n}"));
    let mut events = vec![
        serde_json::from_value(
            json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"},
            "mode": "followup", "text": format!("KEEP person message {n}"), "attachments": [],
            "clientRequestId": input}),
        )
        .unwrap(),
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run.clone()),
            input_ids: vec![InputId::new(input)],
            generation: 1,
            engine_ref: Some(session(engine)),
        }),
        serde_json::from_value(json!({"type": "run.accepted", "runId": run,
            "engineTurnRef": {"driver": "codex", "id": format!("turn-{engine}-{n}")}}))
        .unwrap(),
    ];
    if let Some(tool) = tool {
        events.push(item(
            &run,
            &format!("tool{n}"),
            json!({"type": "dynamic_tool", "toolName": tool, "input": {}, "output": "rows"}),
        ));
    }
    events.push(item(
        &run,
        &format!("answer{n}"),
        json!({"type": "assistant_message", "messageId": format!("m{n}"), "text": answer,
               "streaming": false, "phase": "final_answer"}),
    ));
    events.push(
        serde_json::from_value(json!({"type": "run.finished", "runId": run,
            "outcome": "completed"}))
        .unwrap(),
    );
    events
}

const GMAIL: Option<&str> = Some("mcp__gmail_goat__search_messages");

impl Fixture {
    /// `mail` used Gmail in its second run. `child` was started by it afterwards, `fork` copies it and
    /// `early` was forked before. `drive` used another connector and `plain` none.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (host, engine) = open(dir.path());
        let store = &host.inner.store;
        store.create(&id("mail"), created("mail")).unwrap();
        store
            .append(&id("mail"), run(1, "mail-old", None, "KEEP early answer"))
            .unwrap();
        let before = store.last_seq(&id("mail")).unwrap();
        store
            .append(
                &id("mail"),
                run(2, "mail", GMAIL, &format!("You have {CANARY}")),
            )
            .unwrap();
        store
            .append(
                &id("mail"),
                run(3, "mail", None, &format!("As I said, {CANARY}")),
            )
            .unwrap();
        let after = store.last_seq(&id("mail")).unwrap();
        let epoch = store.thread_epoch(&id("mail")).unwrap();
        let fork = |seq| ThreadCreated {
            forked_from: Some(ForkedFrom {
                thread_id: id("mail"),
                epoch: Some(epoch.clone()),
                seq,
                run_id: None,
            }),
            ..created("fork")
        };
        store.create(&id("early"), fork(before)).unwrap();
        store
            .append(&id("early"), run(1, "early", None, "KEEP early fork"))
            .unwrap();
        store.create(&id("fork"), fork(after)).unwrap();
        store
            .append(&id("fork"), run(1, "fork", None, CANARY))
            .unwrap();
        store
            .create(
                &id("child"),
                ThreadCreated {
                    parent: Some(ParentRef::new(id("mail"), ItemId::new("tool3"))),
                    ..created(CANARY)
                },
            )
            .unwrap();
        store
            .append(&id("child"), run(1, "child", None, CANARY))
            .unwrap();
        for (name, tool) in [
            ("drive", Some("mcp__google_drive_goat__list")),
            ("plain", None),
        ] {
            store.create(&id(name), created(name)).unwrap();
            store
                .append(
                    &id(name),
                    run(1, name, tool, &format!("KEEP {name} answer")),
                )
                .unwrap();
        }
        Self { dir, host, engine }
    }

    fn connectors(&self) -> &Arc<ConnectorService> {
        self.host.inner.mcp.connectors().unwrap()
    }

    fn install(&self, connector: &str) {
        self.connectors()
            .install_from_catalog_human(connector, ConnectorPlacement::RemoteUrl)
            .unwrap();
        let server = serde_json::from_value(
            json!({"transport": "http", "url": "https://synthetic.invalid/mcp"}),
        )
        .unwrap();
        self.host
            .inner
            .settings
            .update(|s| {
                s.mcp_servers.insert(connector.to_owned(), server);
            })
            .unwrap();
    }

    /// Whether the connector's record and its server entry are there.
    fn installed(&self, connector: &str) -> (bool, bool) {
        (
            self.connectors().registry.get(connector).is_some(),
            self.host
                .inner
                .settings
                .get()
                .mcp_servers
                .contains_key(connector),
        )
    }

    fn log(&self, name: &str) -> String {
        let lines = self.host.inner.store.read_after(&id(name), 0).unwrap();
        lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap() + "\n")
            .collect()
    }

    /// The files below the data folder that hold `text`.
    fn files_with(&self, text: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut folders = vec![self.dir.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if std::fs::read(&path)
                    .unwrap_or_default()
                    .windows(text.len())
                    .any(|w| w == text.as_bytes())
                {
                    found.push(path);
                }
            }
        }
        found
    }

    async fn remember(&self, thread: &str, text: &str) {
        self.host
            .inner
            .secrets
            .memory()
            .remember(goat2_memory::RememberRequest {
                taxonomy: None,
                scope: MemoryScope::User,
                text: text.into(),
                memory_id: None,
                project_key: None,
                thread_id: Some(thread.into()),
                source_id: Some(format!("thread:{thread}")),
                actor: format!("thread:{thread}"),
                provenance: None,
            })
            .await
            .unwrap();
    }
}

fn message(text: &str, agent: Option<&str>) -> NewInput {
    NewInput {
        caller_run: None,
        from: InputSource::User,
        created_by: agent.map(|_| Actor::Agent),
        sender_thread_id: agent.map(id),
        creation_source: agent.map(|_| CreationSource::Mcp),
        text: text.into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: format!("req-{text}"),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of host state (20 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_counts_exactly_and_changes_nothing() {
    let f = Fixture::new();
    f.remember("mail", &format!("fact {CANARY}")).await;
    f.remember("plain", "KEEP fact").await;
    let names = ["mail", "child", "fork", "early", "drive", "plain"];
    let before = names.map(|name| f.log(name));

    let preview = f.host.preview("gmail").await.unwrap();
    assert_eq!(preview.affected_threads, 3, "mail, child and fork");
    assert_eq!(preview.affected_child_threads, 2);
    assert_eq!(preview.affected_turns, 4, "two of mail's three, one each");
    assert_eq!(preview.affected_memory_entries, 1);
    assert_eq!(preview.affected_engine_sessions, 3);
    assert!(preview.irreversible && preview.uncertain_threads.is_empty());
    let keys = |list: &[DisconnectNotice]| -> Vec<String> {
        list.iter().map(|notice| notice.key.clone()).collect()
    };
    assert!(keys(&preview.notices).contains(&"ai_context_resets".to_owned()));
    for place in [
        "typed_notes",
        "copied_text",
        "os_backups",
        "historical_logs",
        "engine_memories",
    ] {
        assert!(
            keys(&preview.non_automatic_locations).contains(&place.to_owned()),
            "{place}"
        );
    }

    assert_eq!(names.map(|name| f.log(name)), before);
    assert!(f.connectors().google_purges.all().is_empty());
    assert!(f.engine.removed_sessions().is_empty());
    assert_eq!(
        f.host
            .preview("google-drive")
            .await
            .unwrap()
            .affected_threads,
        1
    );
    assert_eq!(
        f.host.preview("github").await.unwrap_err().code,
        Reason::InvalidRequest
    );
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_disconnect_removes_what_the_data_reached_and_nothing_else() {
    let f = Fixture::new();
    f.remember("mail", &format!("fact {CANARY}")).await;
    f.remember("plain", "KEEP fact").await;
    let saved = |thread| {
        let folder = goat2_host_kit::output_spill::thread_folder(f.dir.path(), thread);
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("output-1.txt")
    };
    std::fs::write(saved("mail"), CANARY).unwrap();
    std::fs::write(saved("plain"), "KEEP saved output").unwrap();
    f.install("gmail");
    f.install("google-drive");
    assert!(!f.files_with(CANARY).is_empty());
    let untouched = ["drive", "plain"].map(|name| f.log(name));
    let old_epoch = f.host.inner.store.thread_epoch(&id("mail")).unwrap();

    let result = f.host.purge("gmail").await.unwrap();
    assert_eq!(result.purged_threads, 3);
    assert_eq!(result.purged_memory_entries, 1);
    assert!(result.kept_engine_sessions.is_empty() && !result.pending_cleanup);

    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    assert_eq!(["drive", "plain"].map(|name| f.log(name)), untouched);
    assert!(!f.files_with("KEEP fact").is_empty());
    assert_eq!(f.files_with("KEEP saved output").len(), 1);
    let mail = f.log("mail");
    for n in 1..=3 {
        assert!(mail.contains(&format!("KEEP person message {n}")), "{n}");
    }
    assert!(mail.contains("KEEP early answer"));
    assert!(mail.contains(CONNECTOR_DISCONNECT_TOMBSTONE_TEXT));
    assert!(f.log("early").contains("KEEP early fork"));

    // Clients read the thread again, and a fork still finds the history it inherited.
    let store = &f.host.inner.store;
    let epoch = store.thread_epoch(&id("mail")).unwrap();
    assert_ne!(epoch, old_epoch);
    for fork in ["early", "fork"] {
        let link = store.card(&id(fork)).unwrap().forked_from.unwrap();
        assert_eq!(link.epoch, Some(epoch.clone()), "{fork}");
    }
    assert!(store.card(&id("mail")).unwrap().engine_ref.is_none());

    // Only sessions that held the data were asked for, with the turns GOAT knows.
    let removed = f.engine.removed_sessions();
    let mut sessions: Vec<_> = removed.iter().map(|r| r.session.id.as_str()).collect();
    sessions.sort_unstable();
    assert_eq!(sessions, ["session-child", "session-fork", "session-mail"]);
    let mail = removed
        .iter()
        .find(|r| r.session.id == "session-mail")
        .unwrap();
    assert!(
        ["turn-mail-2", "turn-mail-3"]
            .iter()
            .all(|turn| mail.history.turns.contains(*turn))
    );
    assert_eq!(mail.history.runs.len(), 3);

    let connectors = f.connectors();
    assert!(connectors.google_purges.all().is_empty());
    assert!(!connectors.google_purges.blocks_sign_in("gmail", None));
    assert_eq!(f.installed("gmail"), (false, false));
    assert_eq!(f.installed("google-drive"), (true, true));
    let again = f.host.preview("gmail").await.unwrap();
    assert_eq!(again.affected_threads, 0);
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_thread_is_stopped_and_only_a_persons_message_waits() {
    let f = Fixture::new();
    let (host, live) = (&f.host, id("live"));
    host.inner.store.create(&live, created("live")).unwrap();
    ask(host, &live, |tx| Msg::Input(message("KEEP go", None), tx))
        .await
        .unwrap();
    eventually("the run starts", || {
        host.runtime_of(&live)
            .is_some_and(|rt| rt.active_run.is_some())
    })
    .await;
    // The gateway's entry alone, before any tool row: the engine may never name the connector.
    f.connectors()
        .google_access
        .record(
            "gmail",
            &live,
            goat2_host_ports::connectors::google_ledger::AccessPoint {
                last_seq: host.inner.store.last_seq(&live),
                ..Default::default()
            },
            &crate::util::now_rfc3339(),
        )
        .unwrap();

    // Hold the disconnect after its first durable step, as a slow stop would.
    let journal = PurgeJournal {
        connector_id: "gmail".into(),
        servers: vec!["gmail".into()],
        confirmed_at: crate::util::now_rfc3339(),
        phase: PurgePhase::Confirmed,
        threads: BTreeMap::from([(
            live.clone(),
            PurgeThread {
                start_seq: None,
                since: String::new(),
                cutoff_seq: 0,
                old_epoch: Epoch::new("e"),
                new_epoch: Epoch::new("e"),
                files: Vec::new(),
                asked: Default::default(),
                inherited_title: false,
                engine_sessions: Vec::new(),
                done: false,
            },
        )]),
        deleted: BTreeMap::new(),
        uncertain: BTreeSet::new(),
    };
    f.connectors().google_purges.put(journal).unwrap();
    let agent = ask(host, &live, |tx| {
        Msg::Input(message("from an agent", Some("plain")), tx)
    });
    assert_eq!(agent.await.unwrap_err().code, Reason::NotAllowed);
    let deleted = ask(host, &live, Msg::Delete).await;
    assert_eq!(deleted.unwrap_err().code, Reason::NotAllowed);
    ask(host, &live, |tx| {
        Msg::Input(message("KEEP later", None), tx)
    })
    .await
    .unwrap();

    host.purge("gmail").await.unwrap();
    let log = f.log("live");
    assert!(log.contains("KEEP go") && log.contains("KEEP later"));
    assert!(!log.contains("from an agent"));
    let turns = || {
        f.engine
            .calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Turn { thread_id, .. } if *thread_id == live))
            .count()
    };
    eventually("the waiting message starts a new run", || turns() == 2).await;
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_cut_short_goes_on_after_a_restart() {
    let f = Fixture::new();
    f.connectors()
        .google_purges
        .put(PurgeJournal {
            connector_id: "gmail".into(),
            servers: vec!["gmail".into()],
            confirmed_at: crate::util::now_rfc3339(),
            phase: PurgePhase::Confirmed,
            threads: BTreeMap::new(),
            deleted: BTreeMap::new(),
            uncertain: BTreeSet::new(),
        })
        .unwrap();
    let Fixture { dir, host, .. } = f;
    host.shutdown().await;
    drop(host);

    let (host, engine) = open(dir.path());
    let f = Fixture { dir, host, engine };
    f.host.resume_google_purges().await;
    assert!(f.connectors().google_purges.all().is_empty());
    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    // Nobody waited for that answer, so the next preview brings it.
    let last = f.host.preview("gmail").await.unwrap().last_result.unwrap();
    assert_eq!((last.purged_threads, last.pending_cleanup), (3, false));
    assert!(f.log("plain").contains("KEEP plain answer"));
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_conversation_that_can_be_restored_loses_its_copy() {
    let f = Fixture::new();
    f.host
        .delete_thread_with_receipt(&id("mail"))
        .await
        .unwrap();
    f.host
        .delete_thread_with_receipt(&id("plain"))
        .await
        .unwrap();
    let preview = f.host.preview("gmail").await.unwrap();
    assert_eq!(preview.lost_recovery_copies, 1);
    assert_eq!(
        preview.affected_threads, 2,
        "what was made from it stays affected"
    );

    assert_eq!(preview.affected_engine_sessions, 3);

    let result = f.host.purge("gmail").await.unwrap();
    assert_eq!(result.removed_recovery_copies, 1);
    // The engine still had the deleted conversation's session.
    let removed = f.engine.removed_sessions();
    let mail = removed
        .iter()
        .find(|r| r.session.id == "session-mail")
        .unwrap();
    assert!(mail.history.turns.contains("turn-mail-2"));
    assert!(!removed.iter().any(|r| r.session.id == "session-plain"));
    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    let receipts = crate::thread_actions::read_delete_receipts(f.dir.path()).unwrap();
    let left: Vec<_> = receipts.iter().map(|r| r.thread_id.as_str()).collect();
    assert_eq!(left, ["plain"]);
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_or_refused_sign_in_deletes_nothing() {
    let f = Fixture::new();
    let connectors = f.connectors();
    connectors
        .install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .unwrap();
    let before = ["mail", "child", "fork"].map(|name| f.log(name));
    connectors.mark_oauth_signed_out("gmail", None).unwrap();
    f.host.resume_google_purges().await;
    assert_eq!(["mail", "child", "fork"].map(|name| f.log(name)), before);
    assert!(connectors.google_purges.all().is_empty());
    assert!(f.engine.removed_sessions().is_empty());
    f.host.shutdown().await;
}

/// The sender was made, wrote to `friend`, used Gmail later and was then deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_from_before_the_data_leaves_its_reader_alone() {
    let f = Fixture::new();
    let store = &f.host.inner.store;
    let pause = async || {
        // discipline-allow: test-fixed-sleep only moves the log's clock forward, nothing is awaited
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    store.create(&id("sender"), created("sender")).unwrap();
    pause().await;
    store.create(&id("friend"), created("friend")).unwrap();
    let mut from_sender = run(1, "friend", None, "KEEP friend answer");
    let LogEvent::InputAccepted(input) = &mut from_sender[0] else {
        panic!()
    };
    input.sender_thread_id = Some(id("sender"));
    store.append(&id("friend"), from_sender).unwrap();
    pause().await;
    store
        .append(&id("sender"), run(1, "sender", GMAIL, CANARY))
        .unwrap();
    f.host
        .delete_thread_with_receipt(&id("sender"))
        .await
        .unwrap();
    let before = f.log("friend");

    let result = f.host.purge("gmail").await.unwrap();
    assert_eq!(result.removed_recovery_copies, 1);
    assert_eq!(f.log("friend"), before);
    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_waits_for_a_fork_that_has_begun() {
    let f = Fixture::new();
    let connectors = f.connectors().clone();
    // The source got an automatic title from the data.
    let titled = ThreadChanged {
        title: Some(CANARY.into()),
        title_source: Some(Some(TitleSource::Auto)),
        ..Default::default()
    };
    let store = &f.host.inner.store;
    store
        .append(&id("mail"), vec![LogEvent::ThreadChanged(Box::new(titled))])
        .unwrap();
    let begun = connectors.google_purges.changes.read().await;
    let host = f.host.clone();
    let purge = tokio::spawn(async move { host.purge("gmail").await });
    eventually("the disconnect is confirmed", || {
        !connectors.google_purges.all().is_empty()
    })
    .await;
    // The forks appear only now, with a copy of the data. A person named the second one.
    let source = store.card(&id("mail")).unwrap();
    for (name, title) in [
        ("late", format!("{CANARY} fork")),
        ("named", "KEEP my fork".into()),
    ] {
        let fork = ThreadCreated {
            forked_from: Some(ForkedFrom {
                thread_id: id("mail"),
                epoch: Some(source.epoch.clone()),
                seq: source.applied_seq,
                run_id: None,
            }),
            engine_ref: Some(session(name)),
            ..created(&title)
        };
        store.create(&id(name), fork).unwrap();
    }
    assert!(!purge.is_finished());
    drop(begun);
    purge.await.unwrap().unwrap();
    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    let removed = f.engine.removed_sessions();
    assert!(removed.iter().any(|r| r.session.id == "session-late"));
    assert_eq!(store.card(&id("named")).unwrap().title, "KEEP my fork");
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_that_is_gone_for_good_is_reported() {
    let f = Fixture::new();
    let connectors = f.connectors();
    connectors
        .google_access
        .record(
            "gmail",
            &id("gone"),
            Default::default(),
            &crate::util::now_rfc3339(),
        )
        .unwrap();
    let preview = f.host.preview("gmail").await.unwrap();
    assert_eq!(preview.uncertain_threads, [id("gone")]);
    let result = f.host.purge("gmail").await.unwrap();
    assert_eq!(result.uncertain_threads, [id("gone")]);
    assert!(connectors.google_access.threads("gmail").is_empty());
    f.host.shutdown().await;
}

/// What an older client sends to sign out: no confirmation, so nothing is deleted, and that is kept
/// and said until a confirmed disconnect.
#[tokio::test(flavor = "multi_thread")]
async fn an_ordinary_sign_out_deletes_nothing_and_says_so_until_the_disconnect() {
    use goat2_host_ports::mcp_oauth::McpOAuthApi;

    let f = Fixture::new();
    f.install("gmail");
    f.remember("mail", &format!("fact {CANARY}")).await;
    let names = ["mail", "child", "fork", "early", "drive", "plain"];
    let before = names.map(|name| f.log(name));
    let files = f.files_with(CANARY);
    let oauth: Arc<dyn McpOAuthApi> = f.host.inner.mcp.oauth().unwrap().clone();

    let _ = oauth.revoke_account("gmail", None).await;
    let _ = oauth.revoke("gmail").await;
    f.host.resume_google_purges().await;
    assert_eq!(names.map(|name| f.log(name)), before);
    assert_eq!(f.files_with(CANARY), files);
    assert!(f.engine.removed_sessions().is_empty());
    let connectors = f.connectors();
    assert!(connectors.google_purges.all().is_empty());
    let pending = oauth.status().google_data_pending_purge;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].connector_id, "gmail");

    // The record outlives a restart, and the disconnect still finds everything afterwards.
    let Fixture { dir, host, .. } = f;
    drop(oauth);
    host.shutdown().await;
    drop(host);
    let (host, engine) = open(dir.path());
    let f = Fixture { dir, host, engine };
    let unpurged = || f.connectors().google_purges.unpurged();
    assert_eq!(unpurged(), pending);
    assert_eq!(f.host.preview("gmail").await.unwrap().affected_threads, 3);
    assert_eq!(unpurged(), pending, "a preview resolves nothing");

    let result = f.host.purge("gmail").await.unwrap();
    assert_eq!(result.purged_threads, 3);
    assert_eq!(f.files_with(CANARY), Vec::<PathBuf>::new());
    assert!(unpurged().is_empty());
    // The same old sign-out again: there is no data left to speak of.
    let oauth: Arc<dyn McpOAuthApi> = f.host.inner.mcp.oauth().unwrap().clone();
    let _ = oauth.revoke("gmail").await;
    assert!(unpurged().is_empty());
    f.host.shutdown().await;
}

/// The person connected again after the disconnect finished. A resume that was waiting must not start
/// another one, and neither must a second click on the same confirmation.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_new_confirmation_starts_a_disconnect() {
    let f = Fixture::new();
    f.install("gmail");
    let purges = &f.connectors().google_purges;
    let journal = PurgeJournal {
        connector_id: "gmail".into(),
        servers: vec!["gmail".into()],
        confirmed_at: crate::util::now_rfc3339(),
        phase: PurgePhase::Confirmed,
        threads: BTreeMap::new(),
        deleted: BTreeMap::new(),
        uncertain: BTreeSet::new(),
    };
    purges.put(journal).unwrap();
    let running = purges.running.lock().await;
    let host = f.host.clone();
    let resume = tokio::spawn(async move { host.resume_google_purges().await });
    // discipline-allow: test-fixed-sleep lets the resume reach the lock, and passing early proves less
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Another request finished it and the connector is in use again.
    purges.finish("gmail").unwrap();
    let before = f.log("mail");
    drop(running);
    resume.await.unwrap();
    assert_eq!(f.log("mail"), before);
    assert_eq!(f.installed("gmail"), (true, true));
    assert!(f.engine.removed_sessions().is_empty());

    // Two requests for one confirmation run once.
    let running = purges.running.lock().await;
    let clicks = [0, 1].map(|_| {
        let host = f.host.clone();
        tokio::spawn(async move { host.purge("gmail").await })
    });
    // discipline-allow: test-fixed-sleep lets both requests reach the lock, and passing early proves less
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(running);
    for click in clicks {
        assert_eq!(click.await.unwrap().unwrap().purged_threads, 3);
    }
    assert_eq!(f.engine.removed_sessions().len(), 3);
    f.host.shutdown().await;
}

/// Each turn of a side chat reads the main thread, so it waits as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_side_chat_waits_while_its_main_thread_is_cleared() {
    let f = Fixture::new();
    let store = &f.host.inner.store;
    let side = ThreadCreated {
        side_chat_of: Some(id("mail")),
        ..created("side")
    };
    store.create(&id("side"), side).unwrap();
    // The side chat reads the mail in the main thread, so its AI needs an agreement.
    use crate::core::actor::google_transfer_tests::{consent, sign_in};
    sign_in(&f.host, "apiKey");
    consent(&f.host, "gmail", true);
    assert!(!f.host.purge_fences(&id("side")));
    // Its run is past the fence and waits for the engine when the disconnect begins.
    f.engine.hold_starts(true);
    let sent = message("KEEP question", None);
    ask(&f.host, &id("side"), |reply| Msg::Input(sent, reply))
        .await
        .unwrap();
    let started = || f.log("side").contains("run.started");
    eventually("the engine is starting", || {
        f.engine.starts_in_flight() == 1
    })
    .await;
    let card = store.card(&id("mail")).unwrap();
    let held = PurgeThread {
        start_seq: None,
        since: String::new(),
        cutoff_seq: 0,
        old_epoch: card.epoch.clone(),
        new_epoch: card.epoch,
        files: Vec::new(),
        asked: Default::default(),
        inherited_title: false,
        engine_sessions: Vec::new(),
        done: false,
    };
    f.connectors()
        .google_purges
        .put(PurgeJournal {
            connector_id: "gmail".into(),
            servers: Vec::new(),
            confirmed_at: crate::util::now_rfc3339(),
            phase: PurgePhase::Confirmed,
            threads: BTreeMap::from([(id("mail"), held)]),
            deleted: BTreeMap::new(),
            uncertain: BTreeSet::new(),
        })
        .unwrap();
    assert!(f.host.purge_fences(&id("side")) && f.host.purge_fences(&id("mail")));
    assert!(!f.host.purge_fences(&id("plain")));
    f.engine.hold_starts(false);
    // discipline-allow: test-fixed-sleep gives a wrong start the time to show, and passing early proves less
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!started(), "no run may read the main thread now");

    f.connectors().google_purges.finish("gmail").unwrap();
    f.host.wake(&id("side"));
    eventually("the message starts afterwards", started).await;
    f.host.shutdown().await;
}
