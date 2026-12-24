//! What a host does when nobody is working: host status, the expiry pass and the decision inbox
//! copy no full card set, and status neither copies the providers list nor holds it while it asks
//! which provider can start.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use goat2_contracts::{LogEvent, RequestOpened, ThreadId, ThreadKind};
use goat2_host_engines::{ProvidersHost, SigninLink};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::ThreadStore;
use crate::test_store::{Counting, created};

fn open(dir: &std::path::Path, dev: Option<&std::path::Path>) -> (Host, Arc<Counting>) {
    let store = Arc::new(Counting::open(dir));
    let mut opts = HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string());
    opts.bot_proposals_enabled = false;
    opts.dev_data_dir = dev.map(Into::into);
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    (host, store)
}

/// An agent's question that is not due yet.
fn open_ask(id: &str) -> LogEvent {
    LogEvent::RequestOpened(
        serde_json::from_value::<RequestOpened>(serde_json::json!({
            "requestId": id, "kind": "question", "summary": "Which one?", "origin": "agent",
            "expiresAt": "2999-01-01T00:00:00Z"
        }))
        .unwrap(),
    )
}

/// Opening a host reads the cards once to adopt older worktrees: wait until that is over.
async fn opened(host: &Host) {
    let adopted = host.inner.forge.adoption_done().notified();
    tokio::time::timeout(Duration::from_secs(60), adopted)
        .await
        .expect("worktree adoption");
}

fn threads(store: &Counting, count: usize) -> Vec<ThreadId> {
    (0..count)
        .map(|n| {
            let id = ThreadId::new(format!("thread-{n}"));
            store.create(&id, created()).unwrap();
            id
        })
        .collect()
}

#[test]
fn dev_import_status_copies_no_card() {
    let (dir, dev) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(dev.path().join("settings.json"), "{}").unwrap();
    let (host, store) = open(dir.path(), Some(dev.path()));
    let offered = || {
        store.take_card_copies();
        let status = Host::dev_import_status(&host).unwrap();
        assert_eq!(store.take_card_copies(), 0, "status copied every card");
        status.offer_prompt
    };
    // The default main bot, untouched, leaves the host fresh.
    let mut bot = created();
    bot.kind = ThreadKind::Bot;
    bot.bot_id = Some("goat".into());
    store.create(&ThreadId::new("main"), bot).unwrap();
    assert!(offered());
    threads(&store, 5);
    assert!(!offered());
}

#[tokio::test]
async fn host_status_copies_neither_the_cards_nor_the_providers() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path(), None);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.providers_ready(Duration::from_secs(10))
        .await
        .expect("the first provider list");
    opened(&host).await;
    threads(&store, 5);
    store.take_card_copies();
    let providers = &host.inner.providers;
    providers.take_list_copies();
    for _ in 0..3 {
        assert!(crate::git_text::ready(&host));
        assert!(WsHost::host_status(&host).unwrap().git_text_generation);
        WsHost::dev_import_status(&host);
    }
    assert_eq!(providers.take_list_copies(), 0, "providers list copies");
    assert_eq!(store.take_card_copies(), 0, "card set copies");
}

/// A pinned text model that can run answers alone: status does not prepare the home folder of any
/// other instance. Without it the fallbacks are asked.
#[tokio::test]
async fn status_with_a_pinned_text_model_prepares_no_other_provider_home() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("provider-instances.json"),
        serde_json::json!([
            { "instanceId": "codex", "driver": "codex", "enabled": true },
            { "instanceId": "codex-2", "driver": "codex", "enabled": true }
        ])
        .to_string(),
    )
    .unwrap();
    let (host, _store) = open(dir.path(), None);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let listed = host
        .providers_ready(Duration::from_secs(10))
        .await
        .expect("the first provider list");
    assert!(listed.iter().any(|p| p.instance_id.as_str() == "codex-2"));
    let pin = |instance: &str| {
        let selection = goat2_contracts::ModelSelection {
            instance_id: instance.into(),
            model: "pinned-model".into(),
            options: None,
        };
        host.inner
            .settings
            .update(|s| s.text_generation_model_selection = selection)
            .unwrap();
    };
    let home = dir.path().join("provider-homes").join("codex-2");
    pin("codex");
    std::fs::remove_dir_all(&home).unwrap();
    assert!(WsHost::host_status(&host).unwrap().git_text_generation);
    assert!(!home.exists(), "status prepared a provider it did not need");
    pin("gone");
    assert!(crate::git_text::ready(&host), "a fallback answers");
    assert!(!home.exists(), "asking the fallbacks prepared a home");
}

/// A running turn asks after every streamed event whether its engine can take a steer. The answer
/// makes and re-protects no folder.
#[tokio::test]
async fn asking_whether_an_engine_steers_prepares_no_provider_home() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("provider-instances.json"),
        serde_json::json!([
            { "instanceId": "codex", "driver": "codex", "enabled": true },
            { "instanceId": "codex-2", "driver": "codex", "enabled": true },
            { "instanceId": "codex-3", "driver": "codex", "enabled": false }
        ])
        .to_string(),
    )
    .unwrap();
    let (host, store) = open(dir.path(), None);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.providers_ready(Duration::from_secs(10))
        .await
        .expect("the first provider list");
    let id = threads(&store, 1).remove(0);
    let mut card = store.card(&id).unwrap();
    let home = dir.path().join("provider-homes").join("codex-2");
    let _ = std::fs::remove_dir_all(&home);
    let steers = |card: &goat2_contracts::ThreadCard| crate::bot::engine_steers(&host, card);
    card.engine.provider_instance_id = "codex".into();
    let default_steers = steers(&card);
    card.engine.provider_instance_id = "codex-2".into();
    for _ in 0..1_000 {
        assert_eq!(steers(&card), default_steers, "one driver, one answer");
    }
    assert!(!home.exists(), "a question prepared the provider's home");
    for refused in ["codex-3", "gone"] {
        card.engine.provider_instance_id = refused.into();
        assert!(!steers(&card), "{refused} cannot start");
    }
    // The start itself still prepares it.
    let start = host.inner.providers.factory_for_start("codex-2");
    assert!(start.is_ok());
    assert!(home.is_dir());
}

#[tokio::test(start_paused = true)]
async fn the_expiry_timer_copies_no_card() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path(), None);
    opened(&host).await;
    let ids = threads(&store, 5);
    store.append(&ids[2], vec![open_ask("ask")]).unwrap();
    assert_eq!(store.card(&ids[2]).unwrap().open_asks, 1);
    store.take_card_copies();
    crate::bot::expiry::start(&host);
    let tick = host.options().bot_guards.expiry_tick;
    for _ in 0..3 {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(tick).await;
    }
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(host.inner.bot.state().expiry.passes() >= 2);
    assert_eq!(crate::bot::expiry::sweep(&host).await, 0, "nothing is due");
    assert_eq!(store.take_card_copies(), 0);
}

#[test]
fn the_decision_inbox_copies_no_card() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path(), None);
    let ids = threads(&store, 5);
    for n in [1, 3] {
        store
            .append(&ids[n], vec![open_ask(&format!("ask-{n}"))])
            .unwrap();
    }
    store.take_card_copies();
    let inbox = crate::bot::decisions::inbox(&host).unwrap();
    assert_eq!(inbox.items.len(), 2);
    assert!(inbox.unreadable.is_empty());
    assert_eq!(store.take_card_copies(), 0);
}

/// Publishes for `host`; its sign-in links are read under the providers state lock, where it waits.
struct PausedPublish {
    host: Host,
    locked: mpsc::Sender<()>,
    go: Mutex<mpsc::Receiver<()>>,
}

#[async_trait::async_trait]
impl ProvidersHost for PausedPublish {
    fn track(&self, task: &tokio::task::JoinHandle<()>) {
        ProvidersHost::track(&self.host, task);
    }
    fn publish_refreshed(&self, id: &ThreadId) -> bool {
        ProvidersHost::publish_refreshed(&self.host, id)
    }
    fn signin_links(&self) -> Vec<SigninLink> {
        self.locked.send(()).unwrap();
        let _ = self
            .go
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10));
        Vec::new()
    }
    fn store(&self) -> &Arc<dyn ThreadStore> {
        ProvidersHost::store(&self.host)
    }
    fn providers(&self) -> &crate::providers::Providers {
        ProvidersHost::providers(&self.host)
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    fn plan_mode_enabled(&self) -> bool {
        self.host.plan_mode_enabled()
    }
    async fn host_skills(
        &self,
        _driver: &str,
        _cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        Vec::new()
    }
    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        self.host.clone_host()
    }
}

/// Publishing holds the providers state and then writes the list. Status needs that state to know
/// which provider can start, so it must not hold the list meanwhile, or the two wait for each other.
#[test]
fn status_beside_a_publish_does_not_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let host = runtime.block_on(async {
        let (host, _store) = open(dir.path(), None);
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("the first provider list");
        host
    });
    let (locked_tx, locked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    let paused = PausedPublish {
        host: host.clone(),
        locked: locked_tx,
        go: Mutex::new(go_rx),
    };
    let published = done_tx.clone();
    std::thread::spawn(move || {
        paused.host.inner.providers.publish(&paused);
        let _ = published.send("publish");
    });
    locked.recv_timeout(Duration::from_secs(10)).unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let (status_host, status_started) = (host.clone(), started.clone());
    std::thread::spawn(move || {
        status_started.store(true, Ordering::SeqCst);
        crate::git_text::ready(&status_host);
        let _ = done_tx.send("status");
    });
    while !started.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    // Status now runs into the state lock the publish holds; it cannot finish before the publish.
    assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
    go.send(()).unwrap();
    let finished = (0..2)
        .filter(|_| done.recv_timeout(Duration::from_secs(10)).is_ok())
        .count();
    if finished < 2 {
        // Dropping either would wait for the stuck threads.
        std::mem::forget((host, runtime));
        panic!("status and publish wait for each other");
    }
}

/// Prints what dev_import_status costs with many cards before and after (run with --nocapture).
#[test]
fn measure_dev_import_status_with_three_thousand_cards() {
    let (dir, dev) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(dev.path().join("settings.json"), "{}").unwrap();
    {
        let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
        for n in 0..3_000 {
            store
                .create(&ThreadId::new(format!("thread-{n}")), created())
                .unwrap();
        }
    }
    let (host, store) = open(dir.path(), Some(dev.path()));
    let median = |ask: &dyn Fn()| {
        let mut times: Vec<Duration> = (0..21)
            .map(|_| {
                let start = std::time::Instant::now();
                ask();
                start.elapsed()
            })
            .collect();
        times.sort();
        times[10]
    };
    let status = || assert!(!Host::dev_import_status(&host).unwrap().offer_prompt);
    let after = median(&status);
    // The card question as it was: copy and sort every card, then look for one.
    let copy = median(&|| {
        assert!(
            store
                .cards()
                .iter()
                .any(|card| card.kind == ThreadKind::User)
        )
    });
    println!("dev_import_status with 3,000 cards: {after:?}, and {copy:?} more with the card copy");
    assert!(after < copy);
}
