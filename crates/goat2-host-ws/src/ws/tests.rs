mod remote_cards {
    include!("remote_cards_tests.rs");
}
mod peer_router {
    include!("peer_tests.rs");
}
mod phones_feed {
    include!("phones_feed_tests.rs");
}
mod push_budget {
    include!("push_tests.rs");
}
mod bot_no_reply {
    include!("bot_no_reply_tests.rs");
}
mod genui_validation {
    include!("genui_validation_tests.rs");
}
use super::*;

fn test_selection() -> goat2_contracts::ModelSelection {
    goat2_contracts::ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
        options: None,
    }
}
use crate::{
    api::{BotProfile, Command, CommandReply, CommandValue, Reason, StreamingItem, command_error},
    store::LaneAStore,
};
use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, ThreadCard, ThreadChanged, ThreadCreated, ThreadKind,
};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage};
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type OnWatch = std::sync::Mutex<Option<Box<dyn FnOnce(&Fake) + Send>>>;
struct Fake {
    store: Arc<LaneAStore>,
    cards: broadcast::Sender<CardUpdate>,
    /// What [WsHost::bots] answers (none unless a test sets them).
    bot_list: std::sync::Mutex<Vec<BotProfile>>,
    /// What [WsHost::bot_work_rows] answers per bot.
    work_rows: std::sync::Mutex<HashMap<BotId, Vec<goat2_contracts::BotWorkRow>>>,
    /// What [WsHost::serves_bot_work_ledger] answers.
    serves_work: std::sync::atomic::AtomicBool,
    serves_stall_stop: std::sync::atomic::AtomicBool,
    test_host_status: std::sync::Mutex<Option<crate::api::HostStatusValue>>,
    lines: broadcast::Sender<ThreadLive>,
    inject_line: std::sync::atomic::AtomicBool,
    stalled_ms: std::sync::atomic::AtomicU64,
    terminals: Option<Arc<crate::terminal::TerminalService>>,
    cursor: Arc<crate::cursor::CursorHub>,
    /// Calls of [WsHost::cards_caught_up].
    caught_up: std::sync::atomic::AtomicUsize,
    caught_up_signal: tokio::sync::Notify,
    /// The providers list; refresh_providers publishes on it and answers at once.
    providers: tokio::sync::watch::Sender<crate::providers::ProviderList>,
    /// What [WsHost::running_items] answers, in order; [WsHost::item_is_running] checks it.
    running: std::sync::Mutex<Vec<Arc<TurnItem>>>,
    /// What [WsHost::live_work] answers.
    live_work: std::sync::Mutex<Option<Arc<goat2_contracts::ThreadLiveWork>>>,
    /// What [WsHost::prompt_suggestion] answers.
    suggestion: std::sync::Mutex<Option<goat2_contracts::PromptSuggestion>>,
    /// Streams [WsHost::live_streams] answers as ended (every other one is live).
    ended_streams: std::sync::Mutex<HashSet<u64>>,
    /// Optional snapshot items override for [WsHost::watch_thread].
    snapshot_items: std::sync::Mutex<Option<Vec<StreamingItem>>>,
    /// Run once right after [WsHost::watch_thread] subscribes (before the replay reads).
    on_watch: OnWatch,
    /// Run once inside [WsHost::wait_operational] (P4-B recovery cards regression tests).
    on_wait_operational: OnWatch,
    /// How restart recovery ended, as [WsHost::wait_operational] answers it once it is set; None
    /// while recovery runs (P4-B). Recovered at once unless a test holds it.
    recovery: tokio::sync::watch::Sender<Option<Result<(), String>>>,
    /// What [WsHost::remote_cards] answers (R-D).
    remote: std::sync::Mutex<Option<Arc<RemoteCards>>>,
    /// The inbox list; served by [WsHost::watch_inbox] only while `serves_inbox` is set.
    inbox: tokio::sync::watch::Sender<crate::core::inbox_feed::InboxState>,
    serves_inbox: std::sync::atomic::AtomicBool,
    /// This fake host's own overflow trigger (never shared with another test's host).
    overflow: Arc<OverflowTrigger>,
    /// The attention log, its newest sequence and the newest sequence a page returned; served by
    /// [WsHost::watch_attention].
    attention: std::sync::Mutex<Vec<goat2_contracts::ChannelAttentionEvent>>,
    attention_seq: tokio::sync::watch::Sender<u64>,
    attention_served: std::sync::atomic::AtomicU64,
    /// [WsHost::attention_after] fails (an unreadable event store in the real host).
    attention_fails: std::sync::atomic::AtomicBool,
    /// Lost ranges (inclusive) the store recorded, oldest first, as P2-E's store keeps them,
    /// and how many pages were read.
    attention_lost: std::sync::Mutex<Vec<(u64, u64)>>,
    attention_reads: std::sync::atomic::AtomicUsize,
    /// Non-zero: stop_thread answers a thread id of this many bytes starting with
    /// [ANSWER_MARK] (C5-28 frame cap tests); zero: "t".
    answer_bytes: std::sync::atomic::AtomicUsize,
    /// What [WsHost::store] answers instead of `store` while set.
    store_override: std::sync::Mutex<Option<Arc<dyn ThreadStore>>>,
    /// The desktop tab relay (P3-S).
    screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// Optional browser live-view frames hub for queue/control unit tests.
    /// The notification_dismissed feed (N-2).
    dismissals: goat2_host_kit::notification_dismiss::DismissHub,
    browser_preview_frames:
        std::sync::Mutex<Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>>>,
    /// What [WsHost::search_index] answers (P5-S `search_threads`).
    search: std::sync::Mutex<Option<Arc<crate::search::SearchIndex>>>,
    /// Optional fleet snapshot for `subscribe_fleet` / `subscribe_fleet_summary` tests.
    fleet_snapshot: std::sync::Mutex<Option<Result<goat2_contracts::FleetSnapshot, String>>>,
    fleet_calls: std::sync::atomic::AtomicUsize,
    offload_facts:
        std::sync::Mutex<HashMap<String, goat2_host_service::offload_fleet::OffloadTargetFacts>>,
    /// What [WsHost::fleet_usage] answers (lane goat2_p6_fleet_usage); None: not served.
    fleet_usage: std::sync::Mutex<Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>>>,
    host_status_tick: tokio::sync::watch::Sender<u64>,
    /// What [WsHost::read_refreshed_since] answers from: (thread, newest cardSeq at the mark).
    read_refreshed: std::sync::Mutex<Vec<(ThreadId, u64)>>,
    /// What [WsHost::lan_connections_status] answers, and the watch that wakes host_status on its changes.
    lan_connections: std::sync::Mutex<Option<goat2_contracts::LanConnectionsStatus>>,
    lan_tick: tokio::sync::watch::Sender<u64>,
}
/// The start of the large answers the fake host gives, so a test can tell content in a log.
const ANSWER_MARK: &str = "ANSWER-CONTENT-";
#[async_trait]
impl WsHost for Fake {
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn host_status(&self) -> Option<crate::api::HostStatusValue> {
        self.test_host_status.lock().unwrap().clone()
    }
    fn serves_bot_stall_stop(&self) -> bool {
        self.serves_stall_stop
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
        self.read_refreshed
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, head)| *head >= card_seq)
            .map(|(id, _)| id.clone())
            .collect()
    }
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        self.search.lock().unwrap().clone()
    }
    fn remote_cards(&self) -> Option<Arc<RemoteCards>> {
        self.remote.lock().unwrap().clone()
    }
    fn overflow_trigger(&self) -> Option<Arc<OverflowTrigger>> {
        Some(self.overflow.clone())
    }
    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.screen_relay.clone())
    }
    fn notification_dismissals(&self) -> Option<crate::api::DismissReceiver> {
        Some(self.dismissals.subscribe())
    }
    fn browser_preview_frames(
        &self,
    ) -> Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>> {
        self.browser_preview_frames.lock().unwrap().clone()
    }
    fn this_machine(&self) -> Option<MachineRef> {
        serde_json::from_value(json!({"nodeId": "this-host", "name": "This host"})).ok()
    }
    async fn query_usage(&self, _: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(crate::providers::usage_ledger::empty_wire_snapshot())
    }
    fn cards_caught_up(&self) {
        self.caught_up
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.caught_up_signal.notify_one();
    }
    async fn wait_operational(&self) -> Result<(), String> {
        let hook = self.on_wait_operational.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(self);
        }
        let mut recovery = self.recovery.subscribe();
        let outcome = recovery
            .wait_for(Option::is_some)
            .await
            .expect("the fake host holds the recovery sender")
            .clone();
        outcome.expect("wait_for returns a set outcome")
    }
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        self.cursor.subscribe(thread_id)
    }
    fn ui_token(&self) -> String {
        "secret".into()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        match self.store_override.lock().unwrap().clone() {
            Some(store) => store,
            None => self.store.clone(),
        }
    }
    fn bots(&self) -> Vec<BotProfile> {
        self.bot_list.lock().unwrap().clone()
    }
    fn serves_bot_work_ledger(&self) -> bool {
        self.serves_work.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn bot_work_rows(&self, bot_id: &BotId) -> Vec<goat2_contracts::BotWorkRow> {
        self.work_rows
            .lock()
            .unwrap()
            .get(bot_id)
            .cloned()
            .unwrap_or_default()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.cards.subscribe()
    }
    fn live_streams(&self, _: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        let ended = self.ended_streams.lock().unwrap();
        streams
            .iter()
            .copied()
            .filter(|s| !ended.contains(s))
            .collect()
    }
    fn watch_thread(&self, _: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let rx = self.lines.subscribe();
        let hook = self.on_watch.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(self);
        }
        if self
            .inject_line
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            let line = self
                .store
                .read_after(&ThreadId::from("t"), 0)
                .unwrap()
                .pop()
                .unwrap();
            self.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
        let items = self
            .snapshot_items
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| {
                vec![StreamingItem {
                    item_id: ItemId::from("item"),
                    stream: 1,
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    base: 0,
                    text: "hello".into(),
                }]
            });
        (rx, items)
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<TurnItem>> {
        self.running.lock().unwrap().clone()
    }
    fn live_work(&self, _: &ThreadId) -> Option<Arc<goat2_contracts::ThreadLiveWork>> {
        self.live_work.lock().unwrap().clone()
    }
    fn prompt_suggestion(&self, _: &ThreadId) -> Option<goat2_contracts::PromptSuggestion> {
        self.suggestion.lock().unwrap().clone()
    }
    fn item_is_running(&self, _: &ThreadId, item: &Arc<TurnItem>) -> bool {
        self.running.lock().unwrap().iter().any(|r| r.id == item.id)
    }
    fn stalled_ms_since(&self, _: Instant) -> u64 {
        self.stalled_ms.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        self.terminals.clone()
    }
    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        self.providers.subscribe()
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        self.host_status_tick.subscribe()
    }
    fn lan_connections_status(&self) -> Option<goat2_contracts::LanConnectionsStatus> {
        self.lan_connections.lock().unwrap().clone()
    }
    fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.lan_tick.subscribe())
    }
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        self.fleet_calls.fetch_add(1, Ordering::SeqCst);
        self.fleet_snapshot.lock().unwrap().clone()
    }
    fn offload_target_facts(
        &self,
        node_id: &str,
    ) -> Option<goat2_host_service::offload_fleet::OffloadTargetFacts> {
        self.offload_facts.lock().unwrap().get(node_id).copied()
    }
    fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        self.fleet_usage.lock().unwrap().clone()
    }
    fn serves_fleet_usage(&self) -> bool {
        self.fleet_usage.lock().unwrap().is_some()
    }
    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.serves_inbox
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| self.inbox.subscribe())
    }
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        self.attention_seq.subscribe()
    }
    fn attention_after(
        &self,
        sequence: u64,
    ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
        if self
            .attention_fails
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(crate::bot::alerts::AlertsError::Read);
        }
        // As P2-E's store builds a page (alerts::page_of): the next lost range is the gap when
        // nothing deliverable lies before it; then the kept events after it, up to the
        // following range. Otherwise the kept events up to the next range, gap next time.
        let events = self.attention.lock().unwrap();
        let ranges = self.attention_lost.lock().unwrap();
        self.attention_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let next = ranges.iter().find(|r| r.1 > sequence).copied();
        let gap_next = next.filter(|&(start, _)| {
            start <= sequence + 1
                || !events
                    .iter()
                    .any(|e| e.sequence > sequence && e.sequence < start)
        });
        let (gap, from, until) = match (gap_next, next) {
            (Some((start, end)), _) => {
                let after = ranges.iter().find(|r| r.0 > end).map(|r| r.0);
                (
                    Some(goat2_contracts::AttentionGap {
                        from: start.max(sequence + 1),
                        to: end,
                    }),
                    end,
                    after,
                )
            }
            (None, Some((start, _))) => (None, sequence, Some(start)),
            (None, None) => (None, sequence, None),
        };
        let page: Vec<_> = events
            .iter()
            .filter(|e| e.sequence > from && until.is_none_or(|u| e.sequence < u))
            .take(crate::bot::alerts::PAGE_SIZE)
            .cloned()
            .collect();
        if let Some(last) = page.last() {
            self.attention_served
                .fetch_max(last.sequence, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(crate::api::AttentionPage { gap, events: page })
    }
    async fn command(&self, command: Command) -> CommandReply {
        if matches!(command, Command::RenameThread { .. }) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        match command {
            Command::StopThread { .. } => {
                let bytes = self.answer_bytes.load(std::sync::atomic::Ordering::SeqCst);
                let thread_id = if bytes == 0 {
                    "t".to_owned()
                } else {
                    format!(
                        "{ANSWER_MARK}{}",
                        "x".repeat(bytes.saturating_sub(ANSWER_MARK.len()))
                    )
                };
                Ok(CommandValue {
                    thread_id: Some(ThreadId::new(thread_id)),
                    ..Default::default()
                })
            }
            Command::RefreshProviders { .. } => {
                // Only the first refresh changes the list; later ones find it unchanged
                // and must still put a providers frame before their answer.
                self.providers.send_if_modified(|list| {
                    let first = list.is_none();
                    list.get_or_insert_with(Vec::new);
                    first
                });
                Ok(CommandValue::default())
            }
            _ => Err(command_error(Reason::NotAllowed, "refused")),
        }
    }
}
pub(super) fn created() -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        parent: None,
        launched_by: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: test_selection(),
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}
fn host_status_fixture() -> crate::api::HostStatusValue {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
    ))
    .unwrap();
    crate::api::HostStatusValue {
        pressure: serde_json::from_value(fixture["pressure"].clone()).unwrap(),
        disk: serde_json::from_value(fixture["disk"].clone()).unwrap(),
        admission: serde_json::from_value(fixture["admission"].clone()).unwrap(),
        screen_relay_ready: false,
        provider_routes: Vec::new(),
        git_text_generation: false,
        folders_not_responding: Vec::new(),
        pool_owner: None,
        pool_main: None,
        pool_brain: None,
        vault_fence: None,
    }
}

#[tokio::test]
async fn host_status_forwards_auto_hub_roster_only_changes() {
    let (_dir, host, url) = setup().await;
    let mut status = host_status_fixture();
    status.pool_main = goat2_contracts::PoolMainBot::new("mapped", "b");
    status.pool_owner = Some(goat2_contracts::PoolOwner {
        v: 1,
        cluster_id: "0531f674-e63c-46ca-97ec-c80bbde81c3a".into(),
        generation: u64::MAX,
        roster_revision: 1,
        node_id: "b".into(),
        phase: goat2_contracts::PoolOwnerPhase::Ready,
        roster: [("a/goat".into(), "mapped".into())].into(),
    });
    *host.test_host_status.lock().unwrap() = Some(status.clone());
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "s"}),
    )
    .await;
    let first = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(first["executionMachineDefaults"], true);
    assert_eq!(first["poolMain"]["botId"], "mapped");
    assert_eq!(first["poolOwner"]["generation"], u64::MAX.to_string());
    assert_eq!(first["poolOwner"]["rosterRevision"], "1");
    let owner = status.pool_owner.as_mut().unwrap();
    owner.roster_revision += 1;
    owner.roster.insert("a/helper".into(), "helper".into());
    *host.test_host_status.lock().unwrap() = Some(status);
    host.host_status_tick.send_modify(|n| *n += 1);
    let next = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(next["poolOwner"]["rosterRevision"], "2");
    assert_eq!(next["poolOwner"]["roster"]["a/helper"], "helper");
}

/// It names threads, so neither a phone nor another machine gets it.
#[tokio::test]
async fn only_a_window_of_this_host_hears_of_the_vault_fence() {
    let (_dir, host, _url) = setup().await;
    let mut status = host_status_fixture();
    status.vault_fence = Some(goat2_contracts::VaultFenceHostStatus {
        enforced: 2,
        ..Default::default()
    });
    *host.test_host_status.lock().unwrap() = Some(status);
    for local in [true, false] {
        let (sender, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tx = outgoing::Tx::new(sender, 64 << 20).for_subscription();
        let changes = tokio::sync::watch::channel(0).1;
        let scope = feeds_status::StatusScope {
            push: false,
            local,
            thread_groups: false,
            external_jobs: false,
            phone_admits: None,
        };
        let feed =
            feeds_status::host_status(host.clone(), changes, tx, "s".into(), scope, Arc::default());
        let feed = tokio::spawn(feed);
        let first = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;
        let first = format!("{:?}", first.unwrap().unwrap());
        assert_eq!(first.contains("enforced"), local, "{first}");
        feed.abort();
    }
}

// pen-lan-off slice 2b review r1: a change of connections on this network alone (a lease, Pen's report) sends a
// new host_status; it is part of the value the loop compares.
#[tokio::test]
async fn host_status_sends_a_lan_connections_change_on_its_own_watch() {
    let (_dir, host, url) = setup().await;
    *host.test_host_status.lock().unwrap() = Some(host_status_fixture());
    let lan = |leased: bool| goat2_contracts::LanConnectionsStatus {
        enabled: leased,
        setting: Some(false),
        mode: Some(goat2_contracts::DirectMode::Off),
        leased,
        reason: None,
        relay_only: false,
        direct: Some("off".into()),
        direct_error: None,
    };
    *host.lan_connections.lock().unwrap() = Some(lan(false));
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: Vec::new(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "s"}),
    )
    .await;
    let first = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(first["executionMachineDefaults"], true);
    assert_eq!(first["lanConnections"]["enabled"], false, "{first}");
    // P15-10: every status names the frame contract level the web's feature slots gate on.
    assert_eq!(
        first["contractsVersion"],
        goat2_contracts::HOST_CONTRACTS_VERSION,
        "{first}"
    );
    *host.lan_connections.lock().unwrap() = Some(lan(true));
    host.lan_tick.send_modify(|n| *n += 1);
    let next = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(next["lanConnections"]["leased"], true, "{next}");
}

#[tokio::test]
async fn host_status_announces_stall_stop_only_when_the_handler_serves_it() {
    let (_dir, host, url) = setup().await;
    *host.test_host_status.lock().unwrap() = Some(host_status_fixture());
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: Vec::new(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    for enabled in [false, true] {
        host.serves_stall_stop
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type": "subscribe_host_status", "subId": "s"}),
        )
        .await;
        let status = read_until(&mut ws, |f| f["type"] == "host_status").await;
        assert_eq!(
            status
                .get("botStallStop")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            enabled
        );
    }
}

async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with(None).await
}
async fn setup_with(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with_pause(terminals, None).await
}
async fn setup_with_pause(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
    pause: Option<Arc<WriterPause>>,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    store.create(&ThreadId::from("t"), created()).unwrap();
    let (cards, _) = broadcast::channel(256);
    let (lines, _) = broadcast::channel(256);
    let host = Arc::new(Fake {
        store,
        cards,
        bot_list: Default::default(),
        work_rows: Default::default(),
        serves_work: std::sync::atomic::AtomicBool::new(false),
        serves_stall_stop: std::sync::atomic::AtomicBool::new(false),
        test_host_status: Default::default(),
        lines,
        inject_line: std::sync::atomic::AtomicBool::new(false),
        stalled_ms: std::sync::atomic::AtomicU64::new(0),
        terminals,
        cursor: crate::cursor::CursorHub::new(),
        caught_up: std::sync::atomic::AtomicUsize::new(0),
        caught_up_signal: tokio::sync::Notify::new(),
        providers: tokio::sync::watch::channel(None).0,
        running: Default::default(),
        live_work: Default::default(),
        suggestion: Default::default(),
        ended_streams: Default::default(),
        snapshot_items: Default::default(),
        on_watch: Default::default(),
        on_wait_operational: Default::default(),
        recovery: tokio::sync::watch::channel(Some(Ok(()))).0,
        remote: Default::default(),
        read_refreshed: Default::default(),
        overflow: Default::default(),
        inbox: tokio::sync::watch::channel(Ok(Arc::default())).0,
        serves_inbox: std::sync::atomic::AtomicBool::new(false),
        attention: Default::default(),
        attention_seq: tokio::sync::watch::channel(0).0,
        attention_served: std::sync::atomic::AtomicU64::new(0),
        attention_fails: std::sync::atomic::AtomicBool::new(false),
        attention_lost: Default::default(),
        attention_reads: Default::default(),
        answer_bytes: std::sync::atomic::AtomicUsize::new(0),
        store_override: std::sync::Mutex::new(None),
        search: Default::default(),
        fleet_snapshot: std::sync::Mutex::new(None),
        fleet_calls: std::sync::atomic::AtomicUsize::new(0),
        offload_facts: std::sync::Mutex::new(HashMap::new()),
        fleet_usage: std::sync::Mutex::new(None),
        host_status_tick: tokio::sync::watch::channel(0).0,
        lan_connections: std::sync::Mutex::new(None),
        lan_tick: tokio::sync::watch::channel(0).0,
        screen_relay: Arc::new(crate::screen::relay::TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        )),
        browser_preview_frames: std::sync::Mutex::new(None),
        dismissals: Default::default(),
    });
    tokio::spawn(host.cursor.clone().run());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router_paused(host.clone(), WsOptions::default(), pause);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (dir, host, format!("ws://{addr}/ws"))
}
async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(format!("{url}?token=secret"))
        .await
        .unwrap()
        .0
}
/// [connect] with a 4 KB receive buffer: the socket buffers then hold little of what the host
/// sends a client that stops reading, so a few hundred KB of frames fill the host's queue (a
/// card frame is under 1 KB; autotuned loopback buffers take several MB).
async fn connect_slow_reader(url: &str) -> Socket {
    let addr: std::net::SocketAddr = url
        .trim_start_matches("ws://")
        .trim_end_matches("/ws")
        .parse()
        .unwrap();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let stream = socket.connect(addr).await.unwrap();
    tokio_tungstenite::client_async(format!("{url}?token=secret"), MaybeTlsStream::Plain(stream))
        .await
        .unwrap()
        .0
}
async fn write(ws: &mut Socket, value: Value) {
    ws.send(ClientMessage::Text(value.to_string().into()))
        .await
        .unwrap();
}
/// The next frame other than the host's heartbeat, which is answered and skipped
/// ([super::test_ping]).
async fn read(ws: &mut Socket) -> Value {
    loop {
        let frame = read_with_pings(ws).await;
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}
/// The next frame, pings included, for the tests of the heartbeat itself.
async fn read_with_pings(ws: &mut Socket) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}
/// The next frame before `deadline`, else a panic with `stalled()`'s account: one deadline for
/// a whole phase whose time grows with its frames, where read's 2 s per frame would fire while
/// a loaded machine has the host serialize thousands of frames before the first goes out.
/// Pings are answered and skipped as in [read].
async fn read_by(
    ws: &mut Socket,
    deadline: tokio::time::Instant,
    stalled: impl FnOnce() -> String,
) -> Value {
    loop {
        let Ok(msg) = tokio::time::timeout_at(deadline, ws.next()).await else {
            panic!("{}", stalled());
        };
        let msg = msg.unwrap().unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}
#[tokio::test]
async fn oauth_handoff_push_is_local_to_one_data_dir_and_carries_no_identity() {
    let (dir, host, _) = setup().await;
    let other = tempfile::tempdir().unwrap();
    let app =
        super::router_with_tickets_and_data_dir(host, Default::default(), dir.path().to_owned());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = connect(&format!("ws://{addr}/ws")).await;
    crate::account_http::SharedAccountCaches::for_data_dir(Some(other.path())).changed();
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"1","clientRequestId":"one","threadId":"t"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["type"], "command_result");
    crate::account_http::SharedAccountCaches::for_data_dir(Some(dir.path())).changed();
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"sign_in_changed","kind":"account"})
    );
    task.abort();
}

#[tokio::test]
async fn auth_commands_bad_frame_and_page() {
    let (_dir, _host, url) = setup().await;
    let err = tokio_tungstenite::connect_async(format!("{url}?token=bad"))
        .await
        .unwrap_err();
    assert!(matches!(err,tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status()==401));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"1","clientRequestId":"one","threadId":"t"}),
    )
    .await;
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"command_result","reqId":"1","ok":true,"value":{"threadId":"t"}})
    );
    write(
        &mut ws,
        json!({"type":"resume_queue","reqId":"2","clientRequestId":"two","threadId":"t"}),
    )
    .await;
    let refused = read(&mut ws).await;
    assert_eq!(refused["error"]["code"], "permission_denied");
    assert_eq!(refused["error"]["reason"], "not_allowed");
    write(&mut ws, json!({"type":"garbage"})).await;
    assert_eq!(read(&mut ws).await["code"], "bad_frame");
    // A malformed frame's error never quotes its input: serde would echo a credentials value.
    let secret = "SECRET_SENTINEL_ws";
    for frame in [
        json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
            "flowId":"f","interactionId":"i","response":{"type":"credentials","values":secret}}),
        json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
            "flowId":"f","interactionId":"i","response":{"type":"terminal","data":secret,"size":secret}}),
        json!({"type":"send_input","reqId":"s","clientRequestId":"s","threadId":7,"text":secret,"mode":secret}),
    ] {
        write(&mut ws, frame).await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame");
        assert!(!reply.to_string().contains(secret), "{reply}");
    }
    // A send whose only fault is its mode is that command's invalid_params (the sender hears
    // back on its reqId), never quoting the mode (P0 2026-12-03, mode "queue").
    for mode in [json!(secret), json!("queue"), json!(7)] {
        write(
            &mut ws,
            json!({"type":"send_input","reqId":"m","clientRequestId":"m","threadId":"t","text":secret,"mode":mode}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["type"], "command_result", "{reply}");
        assert_eq!(reply["reqId"], "m", "{reply}");
        assert_eq!(reply["error"]["code"], "invalid_request", "{reply}");
        assert_eq!(reply["error"]["reason"], "invalid_params", "{reply}");
        assert!(!reply.to_string().contains(secret), "{reply}");
        assert!(!reply.to_string().contains("queue"), "{reply}");
    }
    ws.send(ClientMessage::Text(
        format!("{{\"values\":\"{secret}").into(),
    ))
    .await
    .unwrap();
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame");
    assert!(!reply.to_string().contains(secret), "{reply}");
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"3","threadId":"t","before":10,"limit":1}),
    )
    .await;
    let page = read(&mut ws).await;
    assert_eq!(page["type"], "page");
    assert_eq!(page["lines"].as_array().unwrap().len(), 1);
    assert_eq!(page["hasMore"], false);
}
#[tokio::test]
async fn oversized_request_id_gets_small_non_echoing_error() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    let id = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES - 128);
    write(
        &mut ws,
        json!({"type":"update_settings","reqId":id,"clientRequestId":"c"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame");
    assert!(reply.get("reqId").is_none());
    assert!(reply.to_string().len() < 256);
}
#[tokio::test]
async fn bad_frame_preserves_valid_req_id_and_sub_id() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    // Unknown future frame type with reqId echoes reqId so callers fail fast instead of hanging.
    write(
        &mut ws,
        json!({"type":"future_client_frame","reqId":"req-future-1","clientRequestId":"c"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame", "{reply}");
    assert_eq!(reply["reqId"], "req-future-1", "{reply}");
    assert!(reply.get("subId").is_none(), "{reply}");

    // Unknown future subscription frame echoes subId.
    write(
        &mut ws,
        json!({"type":"subscribe_future_feed","subId":"sub-future-1"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame", "{reply}");
    assert_eq!(reply["subId"], "sub-future-1", "{reply}");
    assert!(reply.get("reqId").is_none(), "{reply}");

    // Known closed frame with an additive unknown field echoes reqId (and subId if present).
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"req-additive-1","subId":"sub-both-1","cwd":"/tmp","futureField":true}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame", "{reply}");
    assert_eq!(reply["reqId"], "req-additive-1", "{reply}");
    assert_eq!(reply["subId"], "sub-both-1", "{reply}");

    // Oversized subId is never echoed back.
    let big_sub = "s".repeat(300);
    write(
        &mut ws,
        json!({"type":"subscribe_future_feed","subId":big_sub}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame", "{reply}");
    assert!(reply.get("subId").is_none(), "{reply}");
    assert!(reply.to_string().len() < 256, "{reply}");
}
#[tokio::test]
async fn search_threads_answers_from_the_index_outside_the_command_path() {
    let (dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    // No index on this host: not_available.
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s1","clientRequestId":"k1","query":"test"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["reqId"].as_str(),
            reply["ok"].as_bool(),
            reply["error"]["reason"].as_str()
        ),
        (Some("s1"), Some(false), Some("not_available")),
        "{reply}"
    );
    let index = crate::search::SearchIndex::open(dir.path()).unwrap();
    index.rebuild(&*host.store).unwrap();
    *host.search.lock().unwrap() = Some(index);
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s2","clientRequestId":"k1","query":" test ","limit":10}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["type"].as_str(),
            reply["reqId"].as_str(),
            reply["ok"].as_bool()
        ),
        (Some("command_result"), Some("s2"), Some(true)),
        "{reply}"
    );
    let found = &reply["value"]["searchThreads"];
    assert_eq!(found["matches"][0]["threadId"], "t", "{reply}");
    assert_eq!(found["matches"][0]["source"], "title", "{reply}");
    assert_eq!(found["matches"][0]["snippet"], "test", "{reply}");
    assert_eq!(
        (
            found["total"].as_u64(),
            found["hasMore"].as_bool(),
            found["indexComplete"].as_bool()
        ),
        (Some(1), Some(false), Some(true)),
        "{reply}"
    );
    assert!(found["nextOffset"].is_null(), "{reply}");
    // Another query under its own key (the real host reserves keys, tests/search_threads.rs).
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s3","clientRequestId":"k2","query":"nothing like it"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["searchThreads"]["total"], 0, "{reply}");
    // v1 query bounds (2..=200 UTF-16 units once trimmed), limit 1..=50 and null options are
    // the frame's own (serde): a bad frame, never a search.
    for frame in [
        json!({"type":"search_threads","reqId":"b1","clientRequestId":"k","query":" a "}),
        json!({"type":"search_threads","reqId":"b2","clientRequestId":"k","query":"x".repeat(201)}),
        json!({"type":"search_threads","reqId":"b3","clientRequestId":"k","query":"test","limit":51}),
        json!({"type":"search_threads","reqId":"b4","clientRequestId":"k","query":"test","limit":0}),
        json!({"type":"search_threads","reqId":"b5","clientRequestId":"k","query":"test","limit":null}),
    ] {
        write(&mut ws, frame.clone()).await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["type"], "error", "{frame} -> {reply}");
    }
}
#[tokio::test]
async fn list_refs_answers_the_folders_refs_or_is_repo_false() {
    let (dir, _host, url) = setup().await;
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "one",
        ],
        &["branch", "dev"],
    ] {
        let status = goat2_host_testkit::git()
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", repo.join(".no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let mut ws = connect(&url).await;
    let cwd = repo.to_string_lossy().into_owned();
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l1","clientRequestId":"k1","cwd":cwd}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["type"].as_str(),
            reply["reqId"].as_str(),
            reply["ok"].as_bool()
        ),
        (Some("command_result"), Some("l1"), Some(true)),
        "{reply}"
    );
    let list = &reply["value"]["listRefs"];
    assert_eq!(list["isRepo"], true);
    assert_eq!(list["hasPrimaryRemote"], false);
    assert_eq!(list["isAtRepositoryRoot"], true);
    let names: Vec<_> = list["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["main", "dev"]);
    assert_eq!(list["refs"][0]["current"], true);
    assert_eq!(
        (list["totalCount"].as_u64(), list["nextCursor"].is_null()),
        (Some(2), true)
    );
    // Same clientRequestId, different arguments: a read is answered afresh, never replayed or refused.
    write(&mut ws, json!({"type":"list_refs","reqId":"l2","clientRequestId":"k1","cwd":cwd,"limit":1,"refKind":"local"})).await;
    let page = read(&mut ws).await;
    assert_eq!(
        page["value"]["listRefs"]["refs"].as_array().unwrap().len(),
        1,
        "{page}"
    );
    assert_eq!(page["value"]["listRefs"]["nextCursor"], 1);
    let plain = dir.path().join("missing").to_string_lossy().into_owned();
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l3","clientRequestId":"k3","cwd":plain}),
    )
    .await;
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"command_result","reqId":"l3","ok":true,"value":{"listRefs":{"refs":[],"isRepo":false,"hasPrimaryRemote":false,"nextCursor":null,"totalCount":0}}})
    );
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l4","clientRequestId":"k4","cwd":"relative/repo"}),
    )
    .await;
    let refused = read(&mut ws).await;
    assert_eq!(
        (refused["ok"].as_bool(), refused["error"]["reason"].as_str()),
        (Some(false), Some("invalid_request")),
        "{refused}"
    );
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l5","clientRequestId":"k5","cwd":cwd,"limit":0}),
    )
    .await;
    let bad = read(&mut ws).await;
    assert_eq!(
        (bad["code"].as_str(), bad["message"].as_str()),
        (Some("bad_frame"), Some("not a valid list_refs frame")),
        "{bad}"
    );
}
/// S5 review R1 P1: a cards answer (a new subscription, or one answered again after a lag or
/// an overflow) carries each bot's work rows, so a missed bot_work_changed comes back.
#[tokio::test]
async fn a_cards_answer_carries_the_bots_work_rows() {
    let (_dir, host, url) = setup().await;
    let bot = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        connectors: None,
        bot_id: "b".into(),
        name: "Ops".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "round".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        role: goat2_contracts::BotRole::Member,
        session_thread_id: "t".into(),
        default_model_selection: test_selection(),
        approved_fallbacks: Vec::new(),
        chat_tabs: Vec::new(),
        instructions: None,
        archived_at: None,
        exclude_shared_memory: false,
        final_confirm: false,
        capabilities: None,
        trust_origin: Default::default(),
        tools: None,
    };
    let idle = BotProfile {
        bot_id: "c".into(),
        session_thread_id: "t2".into(),
        ..bot.clone()
    };
    host.bot_list.lock().unwrap().extend([bot, idle]);
    host.serves_work
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let row: goat2_contracts::BotWorkRow = serde_json::from_value(json!({
        "workKey": "deploy", "threadId": "w1", "title": "Deploy",
        "state": "waiting_for_you", "since": "2027-01-15T08:00:00.000Z"
    }))
    .unwrap();
    host.work_rows
        .lock()
        .unwrap()
        .insert(BotId::new("b"), vec![row]);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let mut frames = Vec::new();
    loop {
        let frame = read(&mut ws).await;
        let done = frame["type"] == "cards_caught_up";
        frames.push(frame);
        if done {
            break;
        }
    }
    let work = frames
        .iter()
        .find(|f| f["type"] == "bot_work_changed" && f["botId"] == "b")
        .unwrap_or_else(|| panic!("no bot_work_changed in {frames:?}"));
    assert_eq!(work["rows"][0]["state"], "waiting_for_you");
    // A bot with no rows gets its empty list, clearing rows a lagged client still shows.
    let idle = frames
        .iter()
        .find(|f| f["type"] == "bot_work_changed" && f["botId"] == "c")
        .unwrap_or_else(|| panic!("no empty bot_work_changed in {frames:?}"));
    assert_eq!(idle["rows"], json!([]));
}
#[tokio::test]
async fn cards_initial_live_and_epoch_reset() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"c","after":{"epoch":"old","cardSeq":0}}),
    )
    .await;
    assert_eq!(read(&mut ws).await["reason"], "epoch_changed");
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("next".into()),
                ..Default::default()
            }))],
        )
        .unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(result.card)))
        .unwrap();
    assert_eq!(read(&mut ws).await["card"]["title"], "next");
    let bot = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        tools: None,
        connectors: None,
        bot_id: "b".into(),
        name: "bot".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "round".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        role: goat2_contracts::BotRole::Member,
        session_thread_id: "t".into(),
        default_model_selection: test_selection(),
        instructions: None,
        archived_at: None,
        exclude_shared_memory: false,
        final_confirm: false,
        capabilities: None,
        trust_origin: Default::default(),
        approved_fallbacks: Vec::new(),
        chat_tabs: Vec::new(),
    };
    host.cards
        .send(CardUpdate::BotChanged(Arc::new(bot)))
        .unwrap();
    assert_eq!(read(&mut ws).await["bot"]["botId"], "b");
    host.cards
        .send(CardUpdate::BotRemoved { bot_id: "b".into() })
        .unwrap();
    assert_eq!(read(&mut ws).await["botId"], "b");
    let card_seq = host.store.cards_after(None).cursor.card_seq + 1;
    host.store.delete(&ThreadId::from("t")).unwrap();
    host.cards
        .send(CardUpdate::Removed {
            thread_id: "t".into(),
            card_seq,
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["type"], "card_removed");
    // Reconnecting with a cursor from before the deletion resets instead of a delta.
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c2","after":{"epoch":host.store.index_epoch(),"cardSeq":1}}),
    )
    .await;
    let reset = read(&mut again).await;
    assert_eq!(reset["type"], "cards_reset");
    // The store's reason for a cursor older than a deletion (lane A DESIGN.md cursor table).
    assert_eq!(reset["reason"], "thread_missing");
}
/// The host's card relay missed cards across a deletion (core::card_forward): a live
/// subscription answers its client's cursor again, as after an overflow. That cursor is from
/// before the deletion, so the store answers cards_reset with its reason and every card; a
/// second relay reset, with nothing missed past the new cursor, sends no cards_reset.
#[tokio::test]
async fn a_relay_reset_answers_the_client_cursor_again() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    // Changes the relay missed: no live frame reaches the subscription for them.
    host.store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let reset = read(&mut ws).await;
    assert_eq!(
        (reset["type"].as_str(), reset["reason"].as_str()),
        (Some("cards_reset"), Some("thread_missing")),
        "{reset}"
    );
    assert_eq!(read(&mut ws).await["card"]["id"], "t");
    let caught_up = read(&mut ws).await;
    assert_eq!(caught_up["type"], "cards_caught_up");
    assert_eq!(card_cursor(&caught_up), host.store.cards_after(None).cursor);
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let again = read(&mut ws).await;
    assert_eq!(again["type"], "cards_caught_up", "{again}");
    assert_eq!(card_cursor(&again), host.store.cards_after(None).cursor);
}
/// A live card the store answer already covered arrives after it (the card relay runs behind
/// the store): a thread the answer showed deleted is not brought back after cards_caught_up.
#[tokio::test]
async fn a_late_card_of_a_thread_the_answer_showed_deleted_is_not_sent() {
    let (_dir, host, url) = setup().await;
    let gone = host
        .store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["card"]["id"], "t");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    // The relay hands on the deleted thread's last card only now, then a real change.
    host.cards
        .send(CardUpdate::Changed(Arc::new(gone.card)))
        .unwrap();
    let next = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("next".into()),
                ..Default::default()
            }))],
        )
        .unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(next.card)))
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["type"].as_str(), v["card"]["id"].as_str()),
        (Some("card_changed"), Some("t")),
        "{v}"
    );
}

/// P5-S: background work held back from start-up (the search backfill) starts only once the
/// socket writer has written a cards subscription's first frames (every card, then
/// `cards_caught_up`); queueing them is not enough.
#[tokio::test]
async fn cards_caught_up_is_signalled_after_the_first_cards_frames() {
    use std::sync::atomic::Ordering::SeqCst;
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    assert_eq!(host.caught_up.load(SeqCst), 0);
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    tokio::time::timeout(Duration::from_secs(2), host.caught_up_signal.notified())
        .await
        .expect("signalled once the frames were written");
    assert_eq!(host.caught_up.load(SeqCst), 1);
}

/// Regression for #4719 (P4-B): a local card created while `cards_answer` awaits
/// `wait_operational()` (such as the default main GOAT bot thread on a fresh host) must be
/// delivered before `cards_caught_up`, advance the `cards_caught_up` cursor, and never be
/// re-emitted as a duplicate live `card_changed` afterwards.
#[tokio::test]
async fn cards_created_during_wait_operational_arrive_before_cards_caught_up_without_duplicates() {
    let (_dir, host, url) = setup().await;
    *host.on_wait_operational.lock().unwrap() = Some(Box::new(|fake| {
        let bot_thread = ThreadId::from("bot-boot");
        fake.store.create(&bot_thread, created()).unwrap();
        let bot_card = fake.store.card(&bot_thread).unwrap();
        let _ = fake.cards.send(CardUpdate::Changed(Arc::new(bot_card)));
        fake.bot_list.lock().unwrap().push(
            serde_json::from_value(json!({
                "botId": "goat",
                "name": "GOAT",
                "purpose": "Your main bot",
                "face": {"shape": "goat", "color": "#0169CC", "goat": false},
                "role": "main",
                "sessionThreadId": "bot-boot",
                "defaultModelSelection": {"instanceId": "codex", "model": "gpt-6-astra"}
            }))
            .unwrap(),
        );
    }));

    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;

    let mut card_ids_before_caught_up = Vec::new();
    let mut saw_bot = false;
    let caught_up = loop {
        let frame = read(&mut ws).await;
        match frame["type"].as_str() {
            Some("card_changed") => {
                card_ids_before_caught_up.push(frame["card"]["id"].as_str().unwrap().to_owned());
            }
            Some("bot_changed") => {
                saw_bot = true;
            }
            Some("cards_caught_up") => break frame,
            other => panic!("unexpected frame before cards_caught_up: {other:?} ({frame})"),
        }
    };
    assert_eq!(card_ids_before_caught_up, vec!["t", "bot-boot"]);
    assert!(saw_bot);
    let expected_seq = host
        .store
        .card(&ThreadId::from("bot-boot"))
        .unwrap()
        .card_seq;
    assert_eq!(caught_up["cursor"]["cardSeq"].as_u64(), Some(expected_seq));

    // The live broadcast emitted during wait_operational() must be deduplicated by `seen`.
    let trailing = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let msg = ws.next().await.unwrap().unwrap();
            let value: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if !test_ping::answered_ping(&mut ws, &value).await {
                return value;
            }
        }
    })
    .await;
    assert!(
        trailing.is_err(),
        "bot-boot card must not be re-emitted after cards_caught_up: {trailing:?}"
    );
}

/// Lane D, Part 1 demo criterion 2: cards are published after the store append, outside any
/// lock, so thread X's card can reach a subscription after thread Y's newer one. X's card
/// still goes out; only an older card of the same thread is dropped.
#[tokio::test]
async fn a_card_published_after_another_threads_newer_card_still_goes_out() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let first = read(&mut ws).await;
    assert_eq!(first["type"], "card_changed");
    let base: ThreadCard = serde_json::from_value(first["card"].clone()).unwrap();
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    let card = |id: &str, seq: u64, title: &str| {
        let mut c = base.clone();
        c.id = ThreadId::from(id);
        c.card_seq = seq;
        c.title = title.into();
        CardUpdate::Changed(Arc::new(c))
    };
    // Y's card 60 overtakes X's card 50.
    host.cards.send(card("y", 60, "y queued")).unwrap();
    host.cards.send(card("x", 50, "x queued")).unwrap();
    let got = read(&mut ws).await;
    assert_eq!(
        (got["card"]["id"].clone(), got["card"]["cardSeq"].clone()),
        (json!("y"), json!(60))
    );
    let got = read(&mut ws).await;
    assert_eq!(got["card"]["title"], "x queued", "{got}");
    // An older card of the same thread is still dropped.
    host.cards.send(card("x", 45, "x stale")).unwrap();
    host.cards.send(card("x", 51, "x running")).unwrap();
    assert_eq!(read(&mut ws).await["card"]["title"], "x running");
    // A removal follows the same per-thread rule.
    host.cards
        .send(CardUpdate::Removed {
            thread_id: "y".into(),
            card_seq: 61,
        })
        .unwrap();
    host.cards.send(card("y", 59, "y stale")).unwrap();
    host.cards.send(card("x", 52, "x done")).unwrap();
    assert_eq!(read(&mut ws).await["type"], "card_removed");
    assert_eq!(read(&mut ws).await["card"]["title"], "x done");
}

#[test]
fn cards_seen_judges_each_thread_by_its_own_last_card() {
    let x = ThreadId::from("x");
    let y = ThreadId::from("y");
    let mut seen = CardsSeen::from_cursor(10);
    assert!(!seen.fresh(&x, 9), "in the client's cache at its cursor");
    assert!(seen.fresh(&y, 60));
    assert!(
        seen.fresh(&x, 50),
        "another thread's newer card does not hide it"
    );
    assert!(!seen.fresh(&x, 50));
    assert!(!seen.fresh(&x, 45));
}

#[tokio::test]
async fn browser_owners_replay_and_stream_on_thread_subscription() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let (_dir, host, url) = setup().await;
    let relay = &host.screen_relay;
    relay.set_environment("env".into());
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        Arc::new(|_, _| true),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
        generation: 1,
    };
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent)
    ));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread", "subId":"s", "threadId":"t"}),
    )
    .await;
    loop {
        if read(&mut ws).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut ws).await["text"], "hello");
    let replay = tokio::time::timeout(Duration::from_secs(1), read(&mut ws))
        .await
        .unwrap_or_default();
    assert_eq!(replay["type"], "browser_tab_owner");
    assert_eq!(replay["owner"], "agent");
    let owner_marker = read(&mut ws).await;
    assert_eq!(owner_marker["type"], "browser_tab_owners_caught_up");
    assert_eq!(owner_marker["ownerEpoch"], relay.owner_epoch());
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Human)
    ));
    let live = read(&mut ws).await;
    assert_eq!(live["owner"], "person");
    assert!(live["sequence"].as_u64().unwrap() > replay["sequence"].as_u64().unwrap());
    relay.detach(seq);
    assert_eq!(read(&mut ws).await["owner"], "unknown");
}

#[tokio::test]
async fn owner_broadcast_lag_replays_owners_and_keeps_thread_stream_live() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let (_dir, host, _url) = setup().await;
    let relay = &host.screen_relay;
    relay.set_environment("env".into());
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        Arc::new(|_, _| true),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
        generation: 1,
    };
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent)
    ));
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 64 << 20).for_subscription();
    let (_resync, resync_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(thread(
        host.clone(),
        tx,
        "s".into(),
        ThreadId::new("t"),
        None,
        TailBudget::from_subscribe(None, None, None),
        false,
        false,
        resync_rx,
        Coalesce {
            every: Duration::from_millis(50),
            bytes: 1024,
        },
        super::prompt_suggestion::Reader::Client,
    ));
    loop {
        let item = receiver
            .recv()
            .await
            .expect("initial subscription remains open");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        if value["type"] == "browser_tab_owners_caught_up" {
            break;
        }
    }
    // This current-thread test does not yield during the burst: it deterministically exceeds
    // the relay broadcast's 4096-entry capacity before the subscription can receive.
    for _ in 0..4097 {
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human)
        ));
    }
    let mut caught_up = false;
    let mut replay = false;
    let mut fenced = false;
    loop {
        let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("recovery must answer")
            .expect("thread subscription survives owner lag");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        if value["code"] == "owner_stream_lagged" {
            fenced = true;
        }
        if value["type"] == "thread_caught_up" || value["type"] == "browser_tab_owner" {
            assert!(fenced, "fence precedes replay");
        }
        caught_up |= value["type"] == "thread_caught_up";
        replay |= value["type"] == "browser_tab_owner" && value["owner"] == "person";
        if value["type"] == "browser_tab_owners_caught_up" {
            break;
        }
    }
    assert!(
        fenced && caught_up && replay,
        "recovery fences, then replays thread and current owner"
    );
    let line = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap()
        .lines
        .remove(0);
    host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .expect("later live line must arrive")
        .expect("subscription remains live");
    let value: Value = serde_json::from_str(&item.into_text()).unwrap();
    assert_eq!(value["type"], "thread_event");
    assert_eq!(value["line"]["seq"], 2);
    handle.abort();
}

#[tokio::test]
async fn dropped_owner_under_queue_pressure_fences_then_resumes_thread() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let (_dir, host, _url) = setup().await;
    let relay = &host.screen_relay;
    relay.set_environment("env".into());
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        Arc::new(|_, _| true),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
        generation: 1,
    };
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent)
    ));
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 64 << 20).for_subscription();
    let pressure = tx.clone();
    let (_resync, resync_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(thread(
        host.clone(),
        tx,
        "s".into(),
        ThreadId::new("t"),
        None,
        TailBudget::from_subscribe(None, None, None),
        false,
        false,
        resync_rx,
        Coalesce {
            every: Duration::from_millis(50),
            bytes: 1024,
        },
        super::prompt_suggestion::Reader::Client,
    ));
    loop {
        let item = receiver
            .recv()
            .await
            .expect("initial subscription remains open");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        if value["type"] == "browser_tab_owners_caught_up" {
            break;
        }
    }
    pressure.queued.store(128 << 20, Ordering::SeqCst);
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Human)
    ));
    let fence = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .expect("fence must arrive")
        .expect("subscription remains open");
    let fence: Value = serde_json::from_str(&fence.into_text()).unwrap();
    assert_eq!(fence["code"], "owner_stream_lagged");
    // The real socket writer accounts for draining; release the artificial pressure.
    pressure.unreserve(pressure.queued.load(Ordering::SeqCst));
    let mut replay = false;
    loop {
        let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("replay must arrive")
            .expect("subscription remains open");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        replay |= value["type"] == "browser_tab_owner" && value["owner"] == "person";
        if value["type"] == "browser_tab_owners_caught_up" {
            break;
        }
    }
    assert!(
        replay,
        "the dropped owner comes back from the relay snapshot"
    );
    let line = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap()
        .lines
        .remove(0);
    host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .expect("later live line must arrive")
        .expect("subscription remains live");
    let value: Value = serde_json::from_str(&item.into_text()).unwrap();
    assert_eq!(value["type"], "thread_event");
    handle.abort();
}

#[tokio::test]
async fn non_local_thread_subscription_does_not_send_browser_owners() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let (_dir, host, _url) = setup().await;
    let relay = &host.screen_relay;
    relay.set_environment("env".into());
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        Arc::new(|_, _| true),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
        generation: 1,
    };
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent)
    ));
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 1 << 20).for_subscription();
    let (_resync, resync_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(thread(
        host.clone(),
        tx,
        "s".into(),
        ThreadId::new("t"),
        None,
        TailBudget::from_subscribe(None, None, None),
        false,
        false,
        resync_rx,
        Coalesce {
            every: Duration::from_millis(50),
            bytes: 1024,
        },
        super::prompt_suggestion::Reader::Peer { suggestions: false },
    ));
    let mut seen_caught_up = false;
    loop {
        let outgoing = receiver.recv().await.unwrap();
        let frame: serde_json::Value = serde_json::from_str(&outgoing.into_text()).unwrap();
        assert_ne!(frame["type"], "browser_tab_owner");
        assert_ne!(frame["type"], "browser_tab_owners_caught_up");
        seen_caught_up |= frame["type"] == "thread_caught_up";
        if seen_caught_up && frame["text"] == "hello" {
            break;
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receiver.recv())
            .await
            .is_err()
    );
    relay.event_with_controller(
        seq,
        &key,
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Human),
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receiver.recv())
            .await
            .is_err()
    );
    handle.abort();
}

#[tokio::test]
async fn agent_cursor_replays_after_caught_up_then_streams_coalesced_until_the_end() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup().await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let point = |fx| goat2_contracts::AgentCursorPoint { fx, fy: 0.5 };
    let _call = phases.track(&target, 1.into());
    phases.pointed(&target, point(0.25), false);
    tokio::time::sleep(Duration::from_millis(100)).await; // the held move goes out
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        if read(&mut ws).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut ws).await["text"], "hello");
    // The replay: the live target's latest snapshot, with its point.
    let replay = read(&mut ws).await;
    assert_eq!(replay["type"], "agent_cursor");
    assert_eq!(
        (replay["subId"].as_str(), replay["threadId"].as_str()),
        (Some("s"), Some("t"))
    );
    assert_eq!(replay["snapshot"]["phase"], "moving");
    assert_eq!(replay["snapshot"]["point"]["fx"], 0.25);
    // Live: a burst of moves arrives coalesced, the last point last.
    for i in 0..10 {
        phases.pointed(&target, point(0.5 + i as f64 / 100.0), false);
    }
    let mut last = read(&mut ws).await;
    while last["snapshot"]["point"]["fx"] != 0.59 {
        last = read(&mut ws).await;
    }
    assert_eq!(last["type"], "agent_cursor");
    // A thread reset replays the thread; the live cursor comes back in that burst.
    let epoch = host.store.thread_epoch(&ThreadId::from("t")).unwrap();
    host.lines
        .send(ThreadLive::Reset {
            epoch,
            reason: ResetReason::TooFarBehind,
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["type"], "thread_reset");
    loop {
        if read(&mut ws).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut ws).await["text"], "hello");
    let again_after_reset = read(&mut ws).await;
    assert_eq!(again_after_reset["type"], "agent_cursor");
    assert_eq!(again_after_reset["snapshot"]["point"]["fx"], 0.59);
    // The end: a final hidden snapshot, so a reconnect draws nothing stale.
    phases.ended(&target, CursorHideReason::Ended);
    let end = read(&mut ws).await;
    assert_eq!(end["snapshot"]["phase"], "hidden");
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_thread","subId":"s2","threadId":"t"}),
    )
    .await;
    loop {
        if read(&mut again).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut again).await["text"], "hello");
    assert!(
        tokio::time::timeout(Duration::from_millis(150), again.next())
            .await
            .is_err(),
        "no stale cursor replayed"
    );
}
#[tokio::test]
async fn thread_replay_cursors_stream_resync_and_page() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();
    for _ in 0..3 {
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":2}})).await;
    assert_eq!(read(&mut ws).await["line"]["seq"], 3);
    assert_eq!(read(&mut ws).await["line"]["seq"], 4);
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    assert_eq!(read(&mut ws).await["text"], "hello");
    // Resumed after a cursor: the client may still show a suggestion from before, and there is none now.
    let gone = read(&mut ws).await;
    assert_eq!(
        (&gone["type"], &gone["suggestion"]),
        (&json!("prompt_suggestion"), &Value::Null)
    );
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("item"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 5,
            text: "!".into(),
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["offset"], 5);
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"item"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["text"], "hello!");
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":2}),
    )
    .await;
    assert_eq!(read(&mut ws).await["hasMore"], true);
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"missing","threadId":"missing"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["reason"], "thread_missing");
    for (sub, cursor, reason) in [
        ("old", json!({"epoch":"old","seq":1}), "epoch_changed"),
        ("invalid", json!({"epoch":epoch,"seq":99}), "invalid_cursor"),
    ] {
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":"t","after":cursor}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], reason);
        for _ in 0..4 {
            assert_eq!(read(&mut ws).await["type"], "thread_event");
        }
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        let _ = read(&mut ws).await;
        assert_eq!(read(&mut ws).await["type"], "prompt_suggestion");
    }
    write(&mut ws,json!({"type":"subscribe_thread","subId":"equal","threadId":"t","after":{"epoch":epoch,"seq":4}})).await;
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    let _ = read(&mut ws).await;
}
#[tokio::test]
async fn too_far_behind_resets() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();
    host.store
        .append(
            &id,
            (0..129)
                .map(|_| LogEvent::ThreadChanged(Box::default()))
                .collect(),
        )
        .unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":1}})).await;
    assert_eq!(read(&mut ws).await["reason"], "too_far_behind");
}
/// A store whose first read after `trigger` appends `then` right after reading: a run finishing (and its
/// checkpoint landing) in the middle of a resume replay.
struct Racing {
    inner: Arc<LaneAStore>,
    trigger: u64,
    then: std::sync::Mutex<Option<Vec<LogEvent>>>,
    /// Epochs to answer first, in order (a recreate seen between reads), then the real one.
    epochs: std::sync::Mutex<Vec<Epoch>>,
    /// What the next read_page answers instead of the store, once (a page the real store
    /// cannot hold: one line over the host frame cap).
    page: std::sync::Mutex<Option<(Vec<LogLine>, bool)>>,
}

impl crate::store::ThreadStore for Racing {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(
        &self,
        id: &ThreadId,
        c: ThreadCreated,
    ) -> crate::store::StoreResult<crate::store::Appended> {
        self.inner.create(id, c)
    }
    fn append(
        &self,
        id: &ThreadId,
        e: Vec<LogEvent>,
    ) -> crate::store::StoreResult<crate::store::Appended> {
        self.inner.append(id, e)
    }
    fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(&self, a: Option<&goat2_contracts::CardCursor>) -> crate::store::CardsAfter {
        self.inner.cards_after(a)
    }
    fn subscribe_cards(
        &self,
        a: Option<&goat2_contracts::CardCursor>,
    ) -> (
        crate::store::CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(a)
    }
    fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        let mut queued = self.epochs.lock().unwrap();
        if queued.is_empty() {
            self.inner.thread_epoch(id)
        } else {
            Some(queued.remove(0))
        }
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
        let lines = self.inner.read_after(id, after)?;
        if after == self.trigger
            && let Some(events) = self.then.lock().unwrap().take()
        {
            self.inner.append(id, events)?;
        }
        Ok(lines)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
        if let Some(page) = self.page.lock().unwrap().take() {
            return Ok(page);
        }
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(
        &self,
        id: &ThreadId,
        b: &goat2_contracts::BlobRef,
    ) -> crate::store::StoreResult<Vec<u8>> {
        self.inner.read_blob(id, b)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(
        &self,
        id: &ThreadId,
    ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> crate::store::StoreResult<()> {
        self.inner.flush()
    }
}

/// Review P2: a run that finishes during a resume replay writes a checkpoint past the
/// replay's end; the history still folds from a checkpoint inside the replay's range.
#[test]
fn a_run_finishing_during_a_resume_keeps_the_native_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let id = ThreadId::from("t");
    store.create(&id, created()).unwrap();
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let agent = |run: &str, sub: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": format!("item-{sub}"), "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": sub, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": "p", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
    };
    let run = |n: &str, input: &str| {
        vec![
            ev(
                json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
            ),
            ev(
                json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            ),
        ]
    };
    let mut events = run("r1", "i1");
    events.push(agent("r1", "earlier"));
    events.push(ev(
        json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
    ));
    events.extend(run("r2", "i2"));
    events.push(agent("r2", "running"));
    store.append(&id, events).unwrap();
    let cursor = ThreadCursor {
        epoch: store.thread_epoch(&id).unwrap(),
        seq: store.last_seq(&id).unwrap(),
    };
    let racing = Racing {
        inner: store.clone(),
        trigger: cursor.seq,
        then: std::sync::Mutex::new(Some(vec![ev(
            json!({"type": "run.finished", "runId": "r2", "outcome": "completed"}),
        )])),
        epochs: std::sync::Mutex::new(Vec::new()),
        page: std::sync::Mutex::new(None),
    };
    let replay = super::replay(
        &racing,
        &id,
        Some(cursor),
        None,
        super::TailBudget::default(),
    )
    .unwrap();
    let mut subs: Vec<String> = replay
        .native
        .agents
        .iter()
        .map(|a| a.subagent_id.clone())
        .collect();
    subs.sort();
    assert_eq!(subs, ["earlier", "running"]);
    assert_eq!(replay.native.from, Some(1));
}

/// Review P3: an epoch that moved between the reads (a recreate under the same id) makes
/// the replay read again, so it answers one thread's state, never a mix.
#[test]
fn an_epoch_moving_during_the_replay_reads_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let id = ThreadId::from("t");
    store.create(&id, created()).unwrap();
    let real = store.thread_epoch(&id).unwrap();
    let racing = Racing {
        inner: store.clone(),
        trigger: u64::MAX,
        then: std::sync::Mutex::new(None),
        // The first read sees an old epoch; the check after it sees the real one.
        epochs: std::sync::Mutex::new(vec![Epoch::new("old")]),
        page: std::sync::Mutex::new(None),
    };
    let replay = super::replay(&racing, &id, None, None, super::TailBudget::default()).unwrap();
    assert_eq!(
        replay.epoch, real,
        "read again with the thread's current epoch"
    );
}

/// G28: reopening a finished thread shows its latest turns. The run-end checkpoint and late
/// items after it are not enough: the fresh replay starts at the checkpoint before the latest
/// ten turns' inputs (queued ones too), taking turns before the latest only within 1 MiB
/// (v1 TimelineHistoryControl.tsx:4-20, threadHistoryPaging.ts:16-21 @ 916b5ccc1b2).
#[tokio::test]
async fn a_reopened_finished_thread_replays_its_latest_turns() {
    let (_dir, host, url) = setup().await;
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let input = |id: &str| {
        ev(
            json!({"type": "input.accepted", "inputId": id, "from": {"kind": "user"},
            "mode": "followup", "text": format!("question {id}"), "attachments": [],
            "clientRequestId": format!("cr-{id}"), "startsRun": false}),
        )
    };
    let started = |run: &str, inputs: &[&str]| {
        ev(
            json!({"type": "run.started", "runId": run, "inputIds": inputs, "generation": 1,
            "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
        )
    };
    let finished =
        |run: &str| ev(json!({"type": "run.finished", "runId": run, "outcome": "completed"}));
    let item = |run: &str, item_id: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": item_id, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": "task", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
    };
    // The replayed lines of a fresh subscribe, up to thread_caught_up.
    let fresh = |thread: &'static str| {
        let url = url.clone();
        async move {
            let mut ws = connect(&url).await;
            write(
                &mut ws,
                json!({"type":"subscribe_thread","subId":"s","threadId":thread}),
            )
            .await;
            let mut lines = Vec::new();
            loop {
                let v = read(&mut ws).await;
                match v["type"].as_str() {
                    Some("thread_event") => lines.push(v["line"].clone()),
                    Some("thread_caught_up") => break lines,
                    _ => {}
                }
            }
        }
    };
    let kinds = |lines: &[serde_json::Value]| {
        lines
            .iter()
            .map(|l| {
                let k = l["type"].as_str().unwrap().to_owned();
                match l["inputId"].as_str().or(l["runId"].as_str()) {
                    Some(of) if k != "checkpoint" => format!("{k}:{of}"),
                    _ => k,
                }
            })
            .collect::<Vec<_>>()
    };
    let turn = |thread: &ThreadId, n: usize, items: Vec<LogEvent>| {
        let (i, r) = (format!("i{n}"), format!("r{n}"));
        let mut events = vec![input(&i), started(&r, &[i.as_str()])];
        events.extend(items);
        events.push(finished(&r));
        host.store.append(thread, events).unwrap();
    };
    let first_input = |shown: &[String]| {
        shown
            .iter()
            .find(|k| k.starts_with("input.accepted:"))
            .cloned()
            .unwrap_or_default()
    };
    // Short history: two turns open whole, from the log's start.
    let simple = ThreadId::from("t");
    for n in 1..=2 {
        turn(&simple, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
    }
    let shown = kinds(&fresh("t").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("thread.created"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i1");
    // Eleven turns and late items of the last after its checkpoint: the replay opens with
    // the latest ten (v1's 10 turns), from the checkpoint before the second, then the late
    // items.
    let long = ThreadId::from("l");
    host.store.create(&long, created()).unwrap();
    for n in 1..=11 {
        turn(&long, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
    }
    host.store
        .append(&long, vec![item("r11", "late-1"), item("r11", "late-2")])
        .unwrap();
    let shown = kinds(&fresh("l").await);
    assert_eq!(
        shown[..3].to_vec(),
        vec!["checkpoint", "input.accepted:i2", "run.started:r2"],
        "{shown:?}"
    );
    assert!(
        !shown.contains(&"input.accepted:i1".to_owned()),
        "{shown:?}"
    );
    assert_eq!(
        shown[shown.len() - 3..].to_vec(),
        vec!["checkpoint", "item.completed:r11", "item.completed:r11"],
        "the late items after the last checkpoint"
    );
    // The oldest of the ten took an input queued during the run before it: the replay
    // reaches back to the checkpoint before that input, so its question shows.
    let queued = ThreadId::from("q");
    host.store.create(&queued, created()).unwrap();
    turn(&queued, 0, vec![]);
    host.store
        .append(
            &queued,
            vec![
                input("i1"),
                started("r1", &["i1"]),
                input("i2"),
                finished("r1"),
            ],
        )
        .unwrap();
    host.store
        .append(&queued, vec![started("r2", &["i2"]), finished("r2")])
        .unwrap();
    for n in 3..=11 {
        turn(&queued, n, vec![]);
    }
    let shown = kinds(&fresh("q").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("checkpoint"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i1");
    assert!(shown.contains(&"input.accepted:i2".to_owned()), "{shown:?}");
    assert!(
        !shown.contains(&"input.accepted:i0".to_owned()),
        "{shown:?}"
    );
    // Older turns only while they fit 1 MiB (v1 threadHistoryPaging.ts:21): two turns of
    // ~600 KB each before a small latest one open with the latest and one of them.
    let big = ThreadId::from("b");
    host.store.create(&big, created()).unwrap();
    let heavy = |run: &str| {
        (0..15)
            .map(|k| {
                ev(json!({"type": "item.completed", "runId": run, "item": {
                    "id": format!("{run}-{k}"), "threadId": "b", "runId": run,
                    "providerThreadId": null, "providerTurnId": "turn-1",
                    "nativeItemRef": null, "parentItemId": null, "ordinal": k,
                    "status": "completed", "title": null, "startedAt": null,
                    "completedAt": "2026-11-30T00:00:00Z",
                    "updatedAt": "2026-11-30T00:00:00Z",
                    "type": "subagent", "subagentId": format!("{run}-{k}"),
                    "origin": "provider_native", "driver": "codex",
                    "providerInstanceId": "codex", "childThreadId": null,
                    "prompt": "w".repeat(40 * 1024), "result": null,
                }, "engineLocator": {"turnId": "turn-1", "itemId": format!("{run}-{k}")}}))
            })
            .collect::<Vec<_>>()
    };
    turn(&big, 1, heavy("r1"));
    turn(&big, 2, heavy("r2"));
    turn(&big, 3, vec![]);
    let shown = kinds(&fresh("b").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("checkpoint"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i2");
}

/// Track 1: single-pass replay + compact mobile tail + batched replay frames on a 250-turn
/// thread and on a huge single latest turn (400 KiB across 200 items).
#[tokio::test]
async fn single_pass_compact_and_batched_replay_on_250_turns_and_huge_latest_turn() {
    struct CountingStore {
        inner: Arc<LaneAStore>,
        page_sized: AtomicUsize,
        page_cursor: AtomicUsize,
        read_after: AtomicUsize,
        latest_checkpoint: AtomicUsize,
    }
    impl CountingStore {
        fn reset_counts(&self) {
            self.page_sized.store(0, Ordering::SeqCst);
            self.page_cursor.store(0, Ordering::SeqCst);
            self.read_after.store(0, Ordering::SeqCst);
            self.latest_checkpoint.store(0, Ordering::SeqCst);
        }
    }
    impl ThreadStore for CountingStore {
        fn index_epoch(&self) -> Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            created: goat2_contracts::ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, created)
        }
        fn append(
            &self,
            id: &ThreadId,
            events: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn card_and_fold(
            &self,
            id: &ThreadId,
        ) -> Option<(goat2_contracts::ThreadCard, goat2_contracts::Fold)> {
            self.inner.card_and_fold(id)
        }
        fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(&self, after: Option<&CardCursor>) -> crate::store::CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            self.inner.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
            self.read_after.fetch_add(1, Ordering::SeqCst);
            self.inner.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
            self.inner.read_page(id, before, limit)
        }
        fn read_page_cursor(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
            self.page_cursor.fetch_add(1, Ordering::SeqCst);
            self.inner.read_page_cursor(id, before, limit)
        }
        fn read_page_sized(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
            self.page_sized.fetch_add(1, Ordering::SeqCst);
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            blob: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.latest_checkpoint.fetch_add(1, Ordering::SeqCst);
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    let (_dir, host, url) = setup().await;
    let unsynced_dir = tempfile::tempdir().unwrap();
    let raw_store = Arc::new(LaneAStore::open_unsynced(unsynced_dir.path()).unwrap().0);
    let counting = Arc::new(CountingStore {
        inner: raw_store.clone(),
        page_sized: AtomicUsize::new(0),
        page_cursor: AtomicUsize::new(0),
        read_after: AtomicUsize::new(0),
        latest_checkpoint: AtomicUsize::new(0),
    });
    *host.store_override.lock().unwrap() = Some(counting.clone());

    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let make_input = |id: &str, text: String| {
        ev(
            json!({"type": "input.accepted", "inputId": id, "from": {"kind": "user"},
            "mode": "followup", "text": text, "attachments": [],
            "clientRequestId": format!("cr-{id}"), "startsRun": false}),
        )
    };
    let make_started = |run: &str, input_id: &str| {
        ev(
            json!({"type": "run.started", "runId": run, "inputIds": [input_id], "generation": 1,
            "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
        )
    };
    let make_finished =
        |run: &str| ev(json!({"type": "run.finished", "runId": run, "outcome": "completed"}));
    let make_assistant = |thread: &str, run: &str, item_id: &str, ord: u32, text: String| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": item_id, "threadId": thread, "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": ord, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "assistant_message", "messageId": item_id, "text": text, "streaming": false,
        }}))
    };

    // Build a 250-turn thread (~5 lines/turn + 1 checkpoint/turn = ~1,500 lines, ~500+ KiB).
    let long_id = ThreadId::from("t250");
    raw_store.create(&long_id, created()).unwrap();
    for n in 1..=250usize {
        let inp = format!("i{n}");
        let run = format!("r{n}");
        raw_store
            .append(
                &long_id,
                vec![
                    make_input(&inp, format!("question {n}: {}", "q".repeat(120))),
                    make_started(&run, &inp),
                    make_assistant(
                        "t250",
                        &run,
                        &format!("m{n}_a"),
                        1,
                        format!("answer {n}: {}", "a".repeat(2000)),
                    ),
                    make_assistant(
                        "t250",
                        &run,
                        &format!("m{n}_b"),
                        2,
                        format!("details {n}: {}", "d".repeat(2000)),
                    ),
                    make_finished(&run),
                ],
            )
            .unwrap();
    }
    let long_head = raw_store.last_seq(&long_id).unwrap();

    struct SubOutcome {
        reset_reason: Option<String>,
        event_frames: usize,
        batch_frames: usize,
        batch_sizes: Vec<(usize, usize)>,
        lines: Vec<Value>,
        wire_bytes: usize,
        cursor: Value,
        caught_up: Value,
    }
    let subscribe = |frame: Value| {
        let url = url.clone();
        async move {
            let mut ws = connect(&url).await;
            write(&mut ws, frame).await;
            let mut reset_reason = None;
            let mut event_frames = 0usize;
            let mut batch_frames = 0usize;
            let mut batch_sizes = Vec::new();
            let mut lines = Vec::new();
            let mut wire_bytes = 0usize;
            let caught_up = loop {
                let raw = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
                    .into_text()
                    .unwrap();
                wire_bytes += raw.len();
                let v: Value = serde_json::from_str(&raw).unwrap();
                match v["type"].as_str() {
                    Some("ping") => continue,
                    Some("thread_reset") => {
                        reset_reason = v["reason"].as_str().map(str::to_owned);
                    }
                    Some("thread_event") => {
                        event_frames += 1;
                        lines.push(v["line"].clone());
                    }
                    Some("thread_event_batch") => {
                        batch_frames += 1;
                        let arr = v["lines"].as_array().unwrap();
                        let raw_sum: usize = arr
                            .iter()
                            .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
                            .sum();
                        batch_sizes.push((arr.len(), raw_sum));
                        lines.extend(arr.iter().cloned());
                    }
                    Some("thread_caught_up") => break v,
                    other => panic!("unexpected frame {other:?}: {v}"),
                }
            };
            let cursor = caught_up["cursor"].clone();
            SubOutcome {
                reset_reason,
                event_frames,
                batch_frames,
                batch_sizes,
                lines,
                wire_bytes,
                cursor,
                caught_up,
            }
        }
    };

    // 1. Desktop subscribe (default): 10 turns, single backward pass, individual thread_event frames.
    counting.reset_counts();
    let desktop = subscribe(json!({
        "type": "subscribe_thread", "subId": "d1", "threadId": "t250", "after": null
    }))
    .await;
    assert_eq!(desktop.batch_frames, 0);
    assert_eq!(desktop.event_frames, desktop.lines.len());
    assert_eq!(desktop.cursor["seq"], long_head);
    assert_eq!(
        counting.page_sized.load(Ordering::SeqCst),
        1,
        "desktop fresh replay must complete in 1 page read"
    );
    assert_eq!(counting.latest_checkpoint.load(Ordering::SeqCst), 0);
    assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);
    assert_eq!(counting.page_cursor.load(Ordering::SeqCst), 0);
    let desktop_runs = desktop
        .lines
        .iter()
        .filter(|l| l["type"] == "run.started")
        .count();
    assert_eq!(desktop_runs, 10);

    // 2. Desktop subscribe with acceptBatches: true -> chunked frames, identical lines.
    counting.reset_counts();
    let desktop_batched = subscribe(json!({
        "type": "subscribe_thread", "subId": "d2", "threadId": "t250", "after": null,
        "acceptBatches": true
    }))
    .await;
    assert_eq!(desktop_batched.event_frames, 0);
    assert!(desktop_batched.batch_frames >= 1);
    assert!(desktop_batched.batch_frames < desktop.event_frames);
    for &(count, bytes) in &desktop_batched.batch_sizes {
        assert!((1..=limits::REPLAY_BATCH_MAX_EVENTS).contains(&count));
        if count > 1 {
            assert!(
                bytes <= limits::REPLAY_BATCH_MAX_BYTES,
                "batch bytes {bytes}"
            );
        }
    }
    assert_eq!(desktop_batched.lines, desktop.lines);
    assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);

    // 3. Mobile compact subscribe (unbatched vs batched): <= 3 turns, <= 128 KiB, 1 page read.
    counting.reset_counts();
    let compact_unbatched = subscribe(json!({
        "type": "subscribe_thread", "subId": "m1", "threadId": "t250", "after": null,
        "compactWindow": true, "acceptBatches": false
    }))
    .await;
    assert_eq!(compact_unbatched.batch_frames, 0);
    assert_eq!(
        compact_unbatched.event_frames,
        compact_unbatched.lines.len()
    );
    assert_eq!(compact_unbatched.cursor["seq"], long_head);
    assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);
    assert_eq!(counting.latest_checkpoint.load(Ordering::SeqCst), 0);
    assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);
    let compact_runs = compact_unbatched
        .lines
        .iter()
        .filter(|l| l["type"] == "run.started")
        .count();
    assert_eq!(compact_runs, 3);
    let compact_raw_bytes: usize = compact_unbatched
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(
        compact_raw_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
        "compact raw bytes {compact_raw_bytes}"
    );
    assert!(compact_unbatched.wire_bytes < desktop.wire_bytes);

    counting.reset_counts();
    let compact_batched = subscribe(json!({
        "type": "subscribe_thread", "subId": "m2", "threadId": "t250", "after": null,
        "compactWindow": true, "acceptBatches": true
    }))
    .await;
    assert_eq!(compact_batched.event_frames, 0);
    assert!(compact_batched.batch_frames >= 1);
    assert_eq!(compact_batched.lines, compact_unbatched.lines);
    assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);

    // 4. Custom maxTurns override & clamping (0 -> 1, 5 -> 5).
    let clamped_zero = subscribe(json!({
        "type": "subscribe_thread", "subId": "c0", "threadId": "t250", "after": null,
        "compactWindow": true, "maxTurns": 0
    }))
    .await;
    assert_eq!(
        clamped_zero
            .lines
            .iter()
            .filter(|l| l["type"] == "run.started")
            .count(),
        1
    );
    let five_turns = subscribe(json!({
        "type": "subscribe_thread", "subId": "c5", "threadId": "t250", "after": null,
        "compactWindow": true, "maxTurns": 5
    }))
    .await;
    assert_eq!(
        five_turns
            .lines
            .iter()
            .filter(|l| l["type"] == "run.started")
            .count(),
        5
    );

    // 5. Cursor resume too far behind (seq 1 on 250-turn thread): stops early + resets.
    counting.reset_counts();
    let stale_epoch = raw_store.thread_epoch(&long_id).unwrap();
    let too_far = subscribe(json!({
        "type": "subscribe_thread", "subId": "r1", "threadId": "t250",
        "after": {"epoch": stale_epoch, "seq": 1},
        "compactWindow": true, "acceptBatches": true
    }))
    .await;
    assert_eq!(too_far.reset_reason.as_deref(), Some("too_far_behind"));
    assert_eq!(too_far.lines, compact_batched.lines);
    assert!(
        counting.page_sized.load(Ordering::SeqCst) <= 2,
        "too_far_behind should read at most 1 page for bounded check + 1 for fresh tail, got {}",
        counting.page_sized.load(Ordering::SeqCst)
    );
    assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);

    // 6. Huge single latest turn (~400 KiB across 200 items): compact bounds strictly to <= 128 KiB
    //    and ReadPage scroll-back fetches the rest seamlessly!
    let huge_id = ThreadId::from("huge_turn");
    raw_store.create(&huge_id, created()).unwrap();
    let mut huge_events = vec![
        make_input("hi1", "big turn".into()),
        make_started("hr1", "hi1"),
    ];
    for k in 0..200u32 {
        huge_events.push(make_assistant(
            "huge_turn",
            "hr1",
            &format!("hi_{k}"),
            k,
            "x".repeat(1800),
        ));
    }
    huge_events.push(make_finished("hr1"));
    raw_store.append(&huge_id, huge_events).unwrap();
    let huge_head = raw_store.last_seq(&huge_id).unwrap();

    let huge_desktop = subscribe(json!({
        "type": "subscribe_thread", "subId": "hd", "threadId": "huge_turn", "after": null
    }))
    .await;
    let huge_desktop_bytes: usize = huge_desktop
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(
        huge_desktop_bytes > 350 * 1024,
        "desktop keeps latest turn whole ({huge_desktop_bytes} bytes)"
    );

    let huge_compact = subscribe(json!({
        "type": "subscribe_thread", "subId": "hc", "threadId": "huge_turn", "after": null,
        "compactWindow": true, "acceptBatches": true
    }))
    .await;
    let huge_compact_bytes: usize = huge_compact
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(!huge_compact.lines.is_empty());
    assert!(
        huge_compact_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
        "compact replay exceeded 128 KiB on huge latest turn: {huge_compact_bytes}"
    );
    assert_eq!(huge_compact.cursor["seq"], huge_head);
    let first_replayed_seq = huge_compact.lines[0]["seq"].as_u64().unwrap();
    assert!(first_replayed_seq > 1);

    // Scroll back via ReadPage from first_replayed_seq to verify all earlier lines are reachable.
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({
            "type": "read_page", "reqId": "pg1", "threadId": "huge_turn",
            "before": first_replayed_seq, "limit": 250
        }),
    )
    .await;
    let page = read(&mut ws).await;
    assert_eq!(page["type"], "page");
    let older_lines = page["lines"].as_array().unwrap();
    assert!(!older_lines.is_empty());
    assert_eq!(
        older_lines.last().unwrap()["seq"].as_u64().unwrap(),
        first_replayed_seq - 1
    );

    // 7. Single newest line > maxBytes (20 KiB line with maxBytes = 4096): compact still admits
    //    >= 1 line so cursor never deadlocks.
    let giant_id = ThreadId::from("giant_line");
    raw_store.create(&giant_id, created()).unwrap();
    raw_store
        .append(&giant_id, vec![make_input("g1", "z".repeat(20 * 1024))])
        .unwrap();
    let giant_head = raw_store.last_seq(&giant_id).unwrap();
    let giant_compact = subscribe(json!({
        "type": "subscribe_thread", "subId": "gc", "threadId": "giant_line", "after": null,
        "compactWindow": true, "maxBytes": 4096, "acceptBatches": true
    }))
    .await;
    assert_eq!(giant_compact.lines.len(), 1);
    assert_eq!(giant_compact.lines[0]["seq"], giant_head);
    assert_eq!(giant_compact.cursor["seq"], giant_head);
    // Finished 250-turn compact replay includes a checkpoint, so card/fold stay omitted.
    assert!(compact_batched.caught_up.get("card").is_none());
    assert!(compact_batched.caught_up.get("fold").is_none());

    // 8. Running ~400 KiB turn with request.opened before the 128 KiB compact window:
    //    replay stays <= 128 KiB and thread_caught_up carries card + fold so the phone keeps
    //    thread metadata, active run status, and pre-window pending requests.
    let running_id = ThreadId::from("running_huge_turn");
    raw_store.create(&running_id, created()).unwrap();
    let mut running_events = vec![
        make_input("ri1", "long running turn".into()),
        make_started("run-live", "ri1"),
        LogEvent::RequestOpened(goat2_contracts::RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            code_cell_approval: None,
            request_id: "req-early".into(),
            run_id: Some("run-live".into()),
            item_id: Some("item-req-early".into()),
            kind: goat2_contracts::RequestKind::Approval,
            summary: "Approve deploy".into(),
            context: Some("Production rollout".into()),
            options: None,
            item: None,
            origin: None,
            opened_at: Some("2026-12-01T00:00:01Z".into()),
            expires_at: None,
            secret: None,
            computer_use_app: None,
            recommended: None,
            handoff: None,
        }),
    ];
    for k in 0..200u32 {
        running_events.push(make_assistant(
            "running_huge_turn",
            "run-live",
            &format!("ri_{k}"),
            k,
            "r".repeat(1800),
        ));
    }
    raw_store.append(&running_id, running_events).unwrap();
    let running_head = raw_store.last_seq(&running_id).unwrap();

    let running_compact = subscribe(json!({
        "type": "subscribe_thread", "subId": "rc", "threadId": "running_huge_turn", "after": null,
        "compactWindow": true, "acceptBatches": true
    }))
    .await;
    let running_compact_bytes: usize = running_compact
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(
        running_compact_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
        "running compact replay exceeded 128 KiB: {running_compact_bytes}"
    );
    assert_eq!(running_compact.cursor["seq"], running_head);
    assert!(
        !running_compact
            .lines
            .iter()
            .any(|l| l["type"] == "checkpoint" || l["type"] == "thread.created")
    );
    assert_eq!(running_compact.caught_up["card"]["title"], "test");
    assert_eq!(running_compact.caught_up["card"]["engine"]["cwd"], "/tmp");
    assert_eq!(running_compact.caught_up["fold"]["activeRunId"], "run-live");
    let open_reqs = running_compact.caught_up["fold"]["openRequests"]
        .as_array()
        .expect("openRequests on caught_up.fold");
    assert_eq!(open_reqs.len(), 1);
    assert_eq!(open_reqs[0]["requestId"], "req-early");

    println!(
        "TRACK1_METRICS 250_turns: desktop_lines={} desktop_frames={} desktop_wire_bytes={} desktop_batched_frames={} compact_lines={} compact_frames={} compact_batched_frames={} compact_wire_bytes={} compact_batched_wire_bytes={} | huge_turn: desktop_lines={} desktop_bytes={} compact_lines={} compact_bytes={} compact_batches={}",
        desktop.lines.len(),
        desktop.event_frames,
        desktop.wire_bytes,
        desktop_batched.batch_frames,
        compact_unbatched.lines.len(),
        compact_unbatched.event_frames,
        compact_batched.batch_frames,
        compact_unbatched.wire_bytes,
        compact_batched.wire_bytes,
        huge_desktop.lines.len(),
        huge_desktop_bytes,
        huge_compact.lines.len(),
        huge_compact_bytes,
        huge_compact.batch_frames,
    );
}

/// The native agent history rides on thread_caught_up from the fold the snapshot stands for:
/// an agent finished before the latest checkpoint (whose line the replay does not resend)
/// is still listed, on a fresh subscribe and on a resume from a cursor (lane C C5-8).
#[tokio::test]
async fn thread_caught_up_carries_native_agents_from_before_the_checkpoint() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let item = |run: &str, item_id: &str, sub: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": format!("title {sub}"),
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": sub, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": format!("task {sub}"), "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
    };
    let run = |n: &str, input: &str| {
        vec![
            ev(
                json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
            ),
            ev(
                json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            ),
        ]
    };
    // No checkpoint yet (one run in progress): the fold starts at thread.created.
    let mut only = run("r0", "i0");
    only.push(item("r0", "a0", "first-run"));
    host.store.append(&id, only).unwrap();
    let mut early = connect(&url).await;
    write(
        &mut early,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let none_yet = loop {
        let v = read(&mut early).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
    };
    assert_eq!(
        (
            none_yet["nativeAgents"][0]["subagentId"].clone(),
            none_yet["nativeAgentsFrom"].clone()
        ),
        (json!("first-run"), json!(1))
    );
    assert!(none_yet.get("lastSettledTurnId").is_none(), "{none_yet}");
    host.store
        .append(
            &id,
            vec![ev(
                json!({"type": "run.finished", "runId": "r0", "outcome": "completed"}),
            )],
        )
        .unwrap();
    let mut first = run("r1", "i1");
    first.push(item("r1", "a1", "before-checkpoint"));
    first.push(ev(
        json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
    ));
    host.store.append(&id, first).unwrap();
    // Ten more finished turns, so a fresh replay (the latest ten turns, G28) starts past r1's
    // checkpoint and does not resend the agent finished before it.
    for n in 0..10 {
        let (r, i) = (format!("f{n}"), format!("fi{n}"));
        let mut filler = run(&r, &i);
        filler.push(ev(
            json!({"type": "run.finished", "runId": r, "outcome": "completed"}),
        ));
        host.store.append(&id, filler).unwrap();
    }
    let mut second = run("r2", "i2");
    second.push(item("r2", "a2", "after-checkpoint"));
    host.store.append(&id, second).unwrap();
    let caught_up = |v: &serde_json::Value| {
        let mut subs: Vec<String> = v["nativeAgents"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|a| a["subagentId"].as_str().unwrap().to_owned())
            .collect();
        subs.sort();
        (subs, v["nativeAgentsFrom"].clone())
    };
    let expected = (
        vec![
            "after-checkpoint".to_owned(),
            "before-checkpoint".to_owned(),
            "first-run".to_owned(),
        ],
        json!(1),
    );
    // Fresh subscribe: the replay starts at the checkpoint (seq of r1's finish + 1).
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let mut seqs = Vec::new();
    let done = loop {
        let v = read(&mut ws).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
        if let Some(seq) = v["line"]["seq"].as_u64() {
            seqs.push(seq);
        }
    };
    assert!(
        seqs.first().is_some_and(|s| *s > 1),
        "replayed from the checkpoint: {seqs:?}"
    );
    assert_eq!(caught_up(&done), expected);
    // r2 is still running: the turn that settled last is the filler before it.
    assert_eq!(done["lastSettledTurnId"], "f9", "{done}");
    // Resume from that cursor: nothing to replay, same history.
    let cursor = done["cursor"].clone();
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":cursor}),
    )
    .await;
    let resumed = loop {
        let v = read(&mut again).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
    };
    assert_eq!(caught_up(&resumed), expected);
    assert_eq!(resumed["lastSettledTurnId"], "f9", "{resumed}");
}

#[tokio::test]
async fn replay_deduplicates_buffered_live_lines_and_none_replays() {
    let (_dir, host, url) = setup().await;
    host.inject_line
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["line"]["seq"], 1);
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    assert_eq!(read(&mut ws).await["offset"], 0);
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap();
    host.lines
        .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
        .unwrap();
    assert_eq!(read(&mut ws).await["line"]["seq"], 2);
}
/// Perf review r5 P3: a live log line larger than the room left always went through the
/// capped sender, dropped, and forced a reset and a replay on a client that keeps up.
#[tokio::test]
async fn a_large_live_line_reaches_a_client_that_keeps_up_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                context_records: Vec::new(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: goat2_contracts::InputId::new("in_large"),
                from: goat2_contracts::InputSource::User,
                kind: None,
                source: None,
                request_hash: None,
                mode: goat2_contracts::InputMode::Followup,
                text: "w".repeat(40 * 1024),
                attachments: Vec::new(),
                client_request_id: "large".into(),
                starts_run: false,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
    let seq = result.lines[0].seq;
    assert!(serde_json::to_string(&result.lines[0]).unwrap().len() > 32 * 1024);
    host.lines
        .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
        .unwrap();
    loop {
        let v = read(&mut ws).await;
        assert_ne!(v["type"], "thread_reset", "no reset for one large line");
        if v["type"] == "thread_event" && v["line"]["seq"] == seq {
            break;
        }
    }
}

/// Perf review r5 P3: each resync answer queued the whole item outside the cap, so a client
/// that kept asking without reading grew the queue without bound. Past the room for an
/// answer the subscription resumes (its burst carries the item's snapshot), never resets.
#[tokio::test]
async fn repeated_resync_requests_without_reading_resume_instead_of_queueing() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let big = "r".repeat(20 * 1024);
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("item"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 5,
            text: big.clone(),
        })
        .unwrap();
    let mut got = 0;
    while got < big.len() {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            got += v["text"].as_str().unwrap().len();
        }
    }
    // The client stops reading and asks for the item 300 times (about 6 MB of answers).
    for _ in 0..300 {
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"item"}),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut bytes = 0usize;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        bytes < 2 * 1024 * 1024,
        "{bytes} bytes for 300 resync answers"
    );
    // The resume's burst carries the item's snapshot (offset 0), the answer to the request.
    let snapshot = read(&mut ws).await;
    assert_eq!(
        (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
        (Some("text_append"), Some(0))
    );
}

#[test]
fn utf16_snapshot_deduplication() {
    assert!(text_matches_at("A😀B", 1, "😀"));
    assert!(!text_matches_at("A😀B", 1, "X"));
    assert!(!text_matches_at("A😀B", 4, "C"));
}
#[tokio::test]
async fn slow_command_does_not_block_subscriptions() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"rename_thread","reqId":"slow","clientRequestId":"slow-key","threadId":"t","title":"x"}),
    )
    .await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    assert_eq!(read(&mut ws).await["reqId"], "slow");
}
#[tokio::test]
async fn ping_timeout_excludes_host_stall() {
    let (_dir, host, _url) = setup().await;
    host.stalled_ms
        .store(1000, std::sync::atomic::Ordering::SeqCst);
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let app = router_with(
        host.clone(),
        WsOptions {
            ping_interval: Duration::from_millis(30),
            ..WsOptions::default()
        },
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = connect(&format!("ws://{addr}/ws")).await;
    for _ in 0..4 {
        assert_eq!(read_with_pings(&mut ws).await["type"], "ping");
    }
    host.stalled_ms
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let message = tokio::time::timeout(Duration::from_secs(1), ws.next())
        .await
        .unwrap();
    assert!(
        message.is_none()
            || matches!(message, Some(Err(_)))
            || matches!(message, Some(Ok(ClientMessage::Close(_))))
    );
}
#[tokio::test]
async fn checkpoint_is_first_replayed_line() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
        .unwrap();
    // The store writes a checkpoint after every run.finished (seq 6 here).
    let run: goat2_contracts::RunId = "run_1".into();
    host.store
        .append(
            &id,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
    host.store
        .append(
            &id,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                stopped_by: None,
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    // The replay starts at the checkpoint before the latest ten turns (G28): run_1's, once
    // ten more runs have finished after it.
    let checkpoint = host.store.latest_checkpoint_seq(&id).unwrap().unwrap();
    for n in 2..=11 {
        let run: goat2_contracts::RunId = format!("run_{n}").into();
        host.store
            .append(
                &id,
                vec![
                    LogEvent::RunStarted(goat2_contracts::RunStarted {
                        run_id: run.clone(),
                        input_ids: vec![],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(goat2_contracts::RunFinished {
                        stopped_by: None,
                        run_id: run,
                        outcome: goat2_contracts::RunOutcome::Completed,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
    }
    host.store
        .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
        .unwrap();
    let head = host.store.last_seq(&id).unwrap();
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let first = read(&mut ws).await;
    assert_eq!(first["line"]["seq"], checkpoint);
    assert_eq!(first["line"]["type"], "checkpoint");
    let mut seq = checkpoint;
    loop {
        let v = read(&mut ws).await;
        if v["type"] == "thread_caught_up" {
            // The rule that chose this start rides along, so a client drops lines it kept
            // under another (G28).
            assert_eq!(v["replayRule"], json!(super::REPLAY_RULE), "{v}");
            assert_eq!(super::REPLAY_RULE, 5);
            break;
        }
        seq += 1;
        assert_eq!(v["line"]["seq"], seq, "every line after it, in order");
    }
    assert_eq!(seq, head);
}
#[tokio::test]
async fn bearer_header_authorizes_upgrade() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (_dir, _host, url) = setup().await;
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Authorization", "Bearer secret".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
}

/// The next frame matching `want` (pings and other frames in between are skipped).
/// The workspace tests wait on the OS watcher and on blocking-pool work, which a loaded
/// `cargo test --workspace` can slow past read's 2 s per frame: one 15 s deadline for the whole wait.
#[cfg(target_os = "linux")]
async fn read_ws_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    let end = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut seen = Vec::new();
    loop {
        // Checked before each read: frames that are always ready cannot keep it past the deadline.
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
        }
        let Ok(msg) = tokio::time::timeout(left, ws.next()).await else {
            panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
        };
        let msg = msg.unwrap().unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if want(&frame) {
            return frame;
        }
        seen.push(frame);
    }
}

fn live_run_started(run: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })
}
/// Run A ends with a cut-off item (its item.completed then run.finished), as the host
/// writes them.
fn live_run_end(store: &LaneAStore, run: &str, cut: Option<&str>) -> Vec<LogLine> {
    let id = ThreadId::from("t");
    let mut events = Vec::new();
    if let Some(item_id) = cut {
        let mut item =
            crate::engine::fake::assistant_item(&id, &ItemId::from(item_id), "turn", "x");
        item.run_id = Some(run.into());
        item.status = goat2_contracts::TurnItemStatus::Interrupted;
        events.push(LogEvent::ItemCompleted(Box::new(
            goat2_contracts::ItemCompleted {
                run_id: run.into(),
                item,
                engine_locator: None,
                blob: None,
                full_item: None,
            },
        )));
    }
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.into(),
        outcome: goat2_contracts::RunOutcome::Interrupted,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    store.append(&id, events).unwrap().lines
}
/// Frames until one matches, waiting up to 10 s for each: these tests write the store (with
/// fsync) inside the subscribe, which a loaded machine can slow past [read]'s 2 s. Pings are
/// answered as in [read].
async fn read_until_slow(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("a frame within 10 s")
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if !test_ping::answered_ping(ws, &v).await && want(&v) {
            return v;
        }
    }
}
/// A later line through the live feed; returns the next frame the client gets.
async fn next_after_a_line(host: &Fake, ws: &mut Socket) -> Value {
    let lines = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap()
        .lines;
    for line in lines {
        host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    }
    read(ws).await
}
/// Run A's delta (past the coalescing size: it flushes as soon as it is taken) reaches the
/// live feed after the subscribe; A then ends (its stream leaves the live set, its cut item,
/// run.finished, the checkpoint) and run B starts, all before the replay reads. The full
/// replay holds both runs. The queued delta's stream is not live: it is never sent.
#[tokio::test]
async fn a_queued_delta_of_a_stream_that_ended_before_the_replay_is_never_sent() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![live_run_started("run_1")])
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("a1"),
                stream: 7,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "x".repeat(5_000),
            })
            .unwrap();
        host.ended_streams.lock().unwrap().insert(7);
        let mut lines = live_run_end(&host.store, "run_1", Some("a1"));
        lines.extend(
            host.store
                .append(&ThreadId::from("t"), vec![live_run_started("run_2")])
                .unwrap()
                .lines,
        );
        host.lines
            .send(ThreadLive::TextDone {
                item_id: ItemId::from("a1"),
            })
            .unwrap();
        for line in lines {
            host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    // The replay opens with both runs (G28: up to ten turns), from the log's start; the first
    // frame is a log line, never the queued delta.
    let first = read_until_slow(&mut ws, |_| true).await;
    assert_eq!(first["line"]["type"], "thread.created", "{first}");
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// The same for a command's output: no item.completed is ever written for it, the run's end
/// ends it. Its queued delta is not sent either.
#[tokio::test]
async fn a_queued_command_output_delta_of_an_ended_run_is_never_sent() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![live_run_started("run_1")])
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("cmd"),
                stream: 8,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
                text: "y".repeat(5_000),
            })
            .unwrap();
        host.ended_streams.lock().unwrap().insert(8);
        let lines = live_run_end(&host.store, "run_1", None);
        host.lines
            .send(ThreadLive::TextDone {
                item_id: ItemId::from("cmd"),
            })
            .unwrap();
        for line in lines {
            host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// A captured snapshot whose stream ended before it is sent is not sent.
#[tokio::test]
async fn a_snapshot_of_a_stream_that_ended_is_never_sent() {
    let (_dir, host, url) = setup().await;
    host.ended_streams.lock().unwrap().insert(1);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// resync_item for an item whose stream ended (its TextDone still queued): no text.
#[tokio::test]
async fn a_resync_of_a_stream_that_ended_sends_no_text() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    assert_eq!(read(&mut ws).await["text"], "hello");
    host.ended_streams.lock().unwrap().insert(1);
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"item"}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// Guards: a stream still live is sent after the replay, and once the subscription is past
/// its replay, a stream that ends in order flushes its last text before its ending line.
#[tokio::test]
async fn live_streams_and_streams_ending_in_order_are_still_sent() {
    let (_dir, host, url) = setup().await;
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("live"),
                stream: 9,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "still going".into(),
            })
            .unwrap();
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let live = next_after_a_line(&host, &mut ws).await;
    assert_eq!(
        (live["type"].as_str(), live["text"].as_str()),
        (Some("text_append"), Some("still going")),
        "{live}"
    );
    assert_eq!(read(&mut ws).await["line"]["type"], "thread.changed");
    // Past the replay: a quick item streams and ends (its stream leaves the live set and its
    // TextDone comes before its item.completed, as the host orders them).
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("quick"),
            stream: 10,
            offset: 0,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "done fast".into(),
        })
        .unwrap();
    host.ended_streams.lock().unwrap().insert(10);
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("quick"),
        })
        .unwrap();
    let quick = next_after_a_line(&host, &mut ws).await;
    assert_eq!(
        (quick["type"].as_str(), quick["text"].as_str()),
        (Some("text_append"), Some("done fast")),
        "{quick}"
    );
}

async fn read_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = read(ws).await;
        if want(&frame) {
            return frame;
        }
    }
}

/// Lane P3-F, final review probe on 7f53ed3: an open folder reached through a symbolic link that is
/// pointed elsewhere is watched at its new target.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_retargeted_folder_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["", "link"]));
    std::fs::remove_file(root.join("link")).unwrap();
    std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
    // A re-resolve can land while the link is missing (a "not watched" frame) before the new one.
    let rearmed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
    })
    .await;
    assert_eq!(
        rearmed["directories"],
        json!(["link"]),
        "watched again at its new target"
    );
    std::fs::write(root.join("b/new.rs"), "x").unwrap();
    // The root's own (late) event for the new link can share the frame: ["", "link"].
    read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
}

/// A frame of `kind` naming the open folder "link" (other folders may share it).
#[cfg(target_os = "linux")]
fn names_link(frame: &Value, kind: &str) -> bool {
    frame["type"] == kind
        && frame["directories"]
            .as_array()
            .is_some_and(|dirs| dirs.contains(&json!("link")))
}

/// The workspace tests share the process's files service and count its watches.
static WORKSPACE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Final review on 892d781: a spelling new to the set, for a folder already watched under another
/// one, is still reported as watched, so the client reads it under that name.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_reports_a_new_spelling_of_a_watched_folder() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src"]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src","src/"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["src/"]), "{watching}");
}

/// Final reviews on 1125d60, 01a614c and a13fa2c: a folder asked for as "link/" (and again as a
/// detour out of the workspace and back) is stored as "link"; the retry tick (running here because
/// the folder is a link) must not report the healthy watch as failed, and every frame names the
/// folder as the client asked for it, under each spelling.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_keeps_a_folder_asked_for_under_another_spelling() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("plain")).unwrap();
    std::os::unix::fs::symlink(root.join("plain"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let detour = format!("../{}/link", root.file_name().unwrap().to_str().unwrap());
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link/",detour]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert!(watching.get("failed").is_none(), "{watching}");
    let mut named: Vec<String> = serde_json::from_value(watching["directories"].clone()).unwrap();
    named.sort();
    let mut expected = vec![String::new(), "link/".to_owned(), detour.clone()];
    expected.sort();
    assert_eq!(named, expected, "watched under the names asked for");
    // Several retry ticks (LOST_RETRY is 200 ms under test).
    let end = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(msg)) = tokio::time::timeout_at(end, ws.next()).await {
        let frame: Value = serde_json::from_str(msg.unwrap().to_text().unwrap()).unwrap();
        assert!(
            frame.get("failed").is_none(),
            "a healthy folder reported failed: {frame}"
        );
    }
    std::fs::write(root.join("plain/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    let dirs = changed["directories"].as_array().unwrap();
    assert!(
        dirs.contains(&json!("link/"))
            && dirs.contains(&json!(detour))
            && !dirs.contains(&json!("link")),
        "{changed}"
    );
}

/// Lane P3-F, final review probe on 7e3b065: an open folder link whose target goes through a second link
/// in an unopened folder; retargeting that second link moves the watch.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_chained_folder_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::create_dir_all(root.join("hidden")).unwrap();
    std::os::unix::fs::symlink(root.join("a"), root.join("hidden/inner")).unwrap();
    std::os::unix::fs::symlink(root.join("hidden/inner"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(root.join("hidden/inner")).unwrap();
    std::os::unix::fs::symlink(root.join("b"), root.join("hidden/inner")).unwrap();
    let moved = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
    })
    .await;
    assert!(moved.get("failed").is_none(), "{moved}");
    std::fs::write(root.join("b/new.rs"), "x").unwrap();
    read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
}

/// Lane P3-F, final review probe on 62103b2: the workspace moved away by a rename of an unwatched folder
/// above it and gone for a while: the tab is warned, then the workspace is watched again when it is back.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_warns_while_the_root_is_gone_and_recovers() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let cwd = base.join("top/ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::rename(base.join("top"), base.join("away")).unwrap();
    let warned = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["failed"] == json!([""])
    })
    .await;
    assert_eq!(warned["directories"], json!([]));
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f.get("failed").is_none()
    })
    .await;
    assert!(back["directories"].as_array().is_some(), "{back}");
    std::fs::write(base.join("top/ws/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_changed" && f["directories"] == json!([""])
    })
    .await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on a5123e6: the workspace's link removed for longer than a retry tick
/// and made again pointing elsewhere: the tab is warned meanwhile and the new target is watched.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_root_link_removed_then_made_again() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
    let cwd = base.join("ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(base.join("ws")).unwrap();
    let warned = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["failed"] == json!([""])
    })
    .await;
    assert_eq!(warned["directories"], json!([]));
    std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!([""])
    })
    .await;
    assert!(
        back.get("failed").is_none(),
        "nothing left unwatched: {back}"
    );
    std::fs::write(base.join("b/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on b4a9754: when one of two missing folders comes back, the host still
/// names the other, so the tab keeps its "Live updates stopped" warning.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_keeps_naming_folders_still_missing() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","x","y"]}),
    )
    .await;
    let first = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(first["failed"], json!(["x", "y"]));
    std::fs::create_dir_all(root.join("x")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["x"])
    })
    .await;
    assert_eq!(back["failed"], json!(["y"]), "y is still not watched");
}

/// Lane P3-F, final review probe on 65311fc: a workspace opened through a symbolic link follows the link
/// when it is pointed elsewhere.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_retargeted_root_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
    let cwd = base.join("ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(base.join("ws")).unwrap();
    std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
    // A retry that lands between the unlink and the new link reports the root missing first
    // (failed [""]); the frame that counts is the one watching the new target (R-L2: 1 in 10
    // under load took the interim frame).
    let rearmed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!([""])
    })
    .await;
    assert!(
        rearmed.get("failed").is_none(),
        "watched at the new target: {rearmed}"
    );
    std::fs::write(base.join("b/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on 2d18c07: a workspace made after the tab subscribed is watched once
/// it exists (retried every LOST_RETRY while missing).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_starts_when_a_missing_root_appears() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    let root = base.join("later");
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["failed"], json!([""]));
    std::fs::create_dir_all(&root).unwrap();
    let started = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(
        started["directories"],
        json!([""]),
        "watched once it exists"
    );
    std::fs::write(root.join("new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F slice 3: a read answers afresh for a reused clientRequestId (never replayed); a host
/// without an asset service refuses asset URLs (saves and minting through the real host:
/// tests/workspace_files.rs).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_file_frames_read_afresh_and_mint_asset_urls() {
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::write(root.join("a.txt"), "one").unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r1","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
    let first = read_ws_until(&mut ws, result("r1")).await;
    assert_eq!(
        first["value"]["workspaceFile"]["contents"], "one",
        "{first}"
    );
    std::fs::write(root.join("a.txt"), "two").unwrap();
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r2","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
    let second = read_ws_until(&mut ws, result("r2")).await;
    assert_eq!(
        second["value"]["workspaceFile"]["contents"], "two",
        "{second}"
    );
    assert!(second["value"].get("deduped").is_none());
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r3","clientRequestId":"k3","cwd":cwd,"relativePath":"../x"})).await;
    let outside = read_ws_until(&mut ws, result("r3")).await;
    assert_eq!(
        outside["error"]["reason"], "workspace_path_outside_root",
        "{outside}"
    );
    // This test host has no asset service: refused, never replayed (the real host mints one,
    // tests/workspace_files.rs).
    write(&mut ws, json!({"type":"workspace_asset_url","reqId":"u1","clientRequestId":"k5","cwd":cwd,"relativePath":"a.txt"})).await;
    let asset = read_ws_until(&mut ws, result("u1")).await;
    assert_eq!(asset["error"]["reason"], "not_available", "{asset}");
    // The tree's git colours: a read, answered afresh for the same key (here: not a work tree, so
    // no entries, then one after git init). The key's reservation is the real host's
    // (tests/workspace_files.rs).
    write(
        &mut ws,
        json!({"type":"workspace_git_status","reqId":"g1","clientRequestId":"k6","cwd":cwd}),
    )
    .await;
    let plain = read_ws_until(&mut ws, result("g1")).await;
    assert_eq!(
        plain["value"]["workspaceGitStatus"],
        json!({"entries": [], "truncated": false}),
        "{plain}"
    );
    let init = goat2_host_testkit::git()
        .args(["init", "-q"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(init.success());
    // Hermetic: the machine's global excludes must not hide a.txt (lane G 2026-11-30).
    std::fs::write(root.join(".git/no-global-excludes"), b"").unwrap();
    let config = goat2_host_testkit::git()
        .args(["config", "core.excludesFile"])
        .arg(root.join(".git/no-global-excludes"))
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(config.success());
    write(
        &mut ws,
        json!({"type":"workspace_git_status","reqId":"g2","clientRequestId":"k6","cwd":cwd}),
    )
    .await;
    let repo = read_ws_until(&mut ws, result("g2")).await;
    assert_eq!(
        repo["value"]["workspaceGitStatus"]["entries"],
        json!([{"path": "a.txt", "status": "untracked"}]),
        "{repo}"
    );
}

/// Lane P3-F: list a folder, watch it, hear a change, and drop the watch on unsubscribe.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_frames_list_watch_change_and_unwatch() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.rs"), "x").unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, host, url) = setup_with(None).await;
    let files = host.files();
    let base = files.hub.watch_count();
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

    write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l1","clientRequestId":"k1","cwd":cwd,"directoryPath":"src"})).await;
    let listed = read_ws_until(&mut ws, result("l1")).await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(
        listed["value"]["workspaceListing"]["entries"],
        json!([{"path":"src/a.rs","kind":"file"}])
    );
    write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l2","clientRequestId":"k2","cwd":cwd,"directoryPath":"../.."})).await;
    let refused = read_ws_until(&mut ws, result("l2")).await;
    assert_eq!(
        refused["error"]["reason"], "directory_list_failed",
        "{refused}"
    );

    write(&mut ws, json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["","src","nope"]})).await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["", "src"]));
    assert_eq!(watching["failed"], json!(["nope"]));
    assert_eq!(files.hub.watch_count(), base + 2);
    std::fs::write(root.join("src/b.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!(["src"]), "{changed}");
    // Closing a folder: the same subId with a smaller set.
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":[""]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!([]));
    assert_eq!(files.hub.watch_count(), base + 1);
    write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
    for _ in 0..50 {
        if files.hub.watch_count() == base {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        files.hub.watch_count(),
        base,
        "unsubscribe drops every watch"
    );
    // A subId reused right after unsubscribe starts a new subscription.
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["src"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["src"]));
    write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
}

#[cfg(unix)]
#[tokio::test]
async fn local_thread_guard_refuses_remote_terminal_before_start() {
    use crate::terminal::fake_core::FakeCore;
    let core = FakeCore::start(vec![]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (_dir, _host, url) = setup_with(Some(terminals)).await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"terminal_open","reqId":"remote","clientRequestId":"remote","threadId":"other-machine","cwd":"/tmp","cols":80,"rows":24})).await;
    let refused = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "remote"
    })
    .await;
    assert_eq!(refused["error"]["reason"], "thread_not_found");
    assert!(core.run_envs().is_empty());
    write(&mut ws, json!({"type":"terminal_open","reqId":"local","clientRequestId":"local","threadId":"t","cwd":"/tmp","cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "local"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(core.run_envs().len(), 1);
}

#[tokio::test]
async fn local_thread_guard_refuses_workspace_reads_before_touching_files() {
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("a.txt"), b"private").unwrap();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"workspace_read_file", "reqId":"r", "clientRequestId":"k",
        "cwd":work.path().to_str().unwrap(), "relativePath":"a.txt", "threadId":"unknown-thread"}),
    )
    .await;
    let result = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r"
    })
    .await;
    assert_eq!(result["error"]["reason"], "thread_not_found");
    assert!(result.get("value").is_none());
    assert_eq!(
        std::fs::read(work.path().join("a.txt")).unwrap(),
        b"private"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_frames_open_stream_type_list_and_close_and_refuse_foreign_terminals() {
    use crate::terminal::fake_core::{FakeCore, record};
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (_dir, _host, url) = setup_with(Some(terminals)).await;
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

    write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, result("o1")).await;
    assert_eq!(opened["ok"], true, "{opened}");
    let terminal = opened["value"]["terminal"].clone();
    assert_eq!(
        terminal["cwd"], "/tmp",
        "the thread's folder is the default"
    );
    assert_eq!(terminal["threadId"], "t");
    let id = terminal["terminalId"].as_str().unwrap().to_string();

    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut shown = String::new();
    while !shown.contains("PAINT") {
        let out = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert!(out["cursor"]["epoch"].is_u64());
        shown.push_str(out["data"].as_str().unwrap());
    }
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
    assert_eq!(echo["data"], "echo:ls\r");

    write(
        &mut ws,
        json!({"type":"terminal_list","reqId":"l1","clientRequestId":"k2","threadId":"t"}),
    )
    .await;
    let listed = read_until(&mut ws, result("l1")).await;
    assert_eq!(
        listed["value"]["terminals"].as_array().unwrap().len(),
        1,
        "{listed}"
    );

    // A person's own terminal: refused, and input to it is an error frame.
    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c0","clientRequestId":"k3","terminalId":"t1"}),
    )
    .await;
    let refused = read_until(&mut ws, result("c0")).await;
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["error"]["reason"], "not_allowed");
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":"t1","data":"rm -rf /\r"}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["code"], "terminal_error");

    // terminal_clear: refused for a person's own terminal, accepted for GOAT's with a reset view.
    write(
        &mut ws,
        json!({"type":"terminal_clear","reqId":"x0","clientRequestId":"k5","terminalId":"t1"}),
    )
    .await;
    let refused = read_until(&mut ws, result("x0")).await;
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    write(
        &mut ws,
        json!({"type":"terminal_clear","reqId":"x1","clientRequestId":"k6","terminalId":id}),
    )
    .await;
    // The view's reset and the answer come in either order.
    let (mut accepted, mut reset) = (false, false);
    while !(accepted && reset) {
        let f = read_until(&mut ws, |f| {
            result("x1")(f) || f["type"] == "terminal_output"
        })
        .await;
        accepted |= f["value"]["accepted"] == true;
        reset |= f["reset"] == true && f["data"] == "";
    }

    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
    )
    .await;
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "killed");
    assert_eq!(exited["subId"], "s1");
    assert!(
        core.log().iter().all(|l| l.split(' ').nth(1) != Some("t1")),
        "{:?}",
        core.log()
    );

    // terminal_restart: v1's grid bounds, then the same terminal under a new id.
    write(&mut ws, json!({"type":"terminal_open","reqId":"o2","clientRequestId":"k7","threadId":"t","cols":80,"rows":24})).await;
    let id = read_until(&mut ws, result("o2")).await["value"]["terminal"]["terminalId"].clone();
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r0","clientRequestId":"k8","terminalId":id,"cols":0,"rows":24})).await;
    assert_eq!(
        read_until(&mut ws, result("r0")).await["error"]["reason"],
        "invalid_request"
    );
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r1","clientRequestId":"k9","terminalId":id,"cols":100,"rows":30})).await;
    let restarted = read_until(&mut ws, result("r1")).await;
    let terminal = &restarted["value"]["terminal"];
    assert_ne!(terminal["terminalId"], id, "{restarted}");
    assert_eq!(
        (terminal["cwd"].clone(), terminal["cols"].clone()),
        (json!("/tmp"), json!(100))
    );
}

#[cfg(unix)]
async fn open_and_watch(ws: &mut Socket) -> String {
    write(ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(ws, |f| f["type"] == "command_result" && f["reqId"] == "o1").await;
    let id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_string();
    write(
        ws,
        json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut shown = String::new();
    while !shown.contains("PAINT") {
        shown.push_str(
            read_until(ws, |f| f["type"] == "terminal_output").await["data"]
                .as_str()
                .unwrap(),
        );
    }
    id
}

#[cfg(unix)]
async fn terminal_setup() -> (
    crate::terminal::fake_core::FakeCore,
    tempfile::TempDir,
    String,
) {
    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (dir, _host, url) = setup_with(Some(terminals)).await;
    (core, dir, url)
}

#[cfg(unix)]
#[tokio::test]
async fn a_terminal_that_loses_goats_labels_ends_its_stream_with_not_owned() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.relabel(&id, json!({}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "not_owned");
}

#[cfg(unix)]
#[tokio::test]
async fn output_split_inside_a_character_arrives_whole() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.emit(&id, &[0xEA, 0xB0]);
    core.emit(&id, &[0x80, b'!']);
    let mut shown = String::new();
    while !shown.contains('!') {
        shown.push_str(
            read_until(&mut ws, |f| f["type"] == "terminal_output").await["data"]
                .as_str()
                .unwrap(),
        );
    }
    assert_eq!(shown, "가!");
}

#[cfg(unix)]
#[tokio::test]
async fn a_kept_terminal_reports_its_loss_once_then_follows_the_new_shell() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "signaled");
    // Several restart waits pass with nothing sent (the test build waits 300 ms each).
    let quiet = tokio::time::timeout(
        Duration::from_millis(1_200),
        read_until(&mut ws, |f| f["type"] != "ping"),
    )
    .await;
    assert!(
        quiet.is_err(),
        "nothing while the new shell starts: {quiet:?}"
    );
    core.refuse_attach(false);
    core.event("restarted", &id);
    let fresh = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
    assert_eq!(fresh["reset"], true, "{fresh}");
    assert!(fresh["data"].as_str().unwrap().contains("PAINT"));
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| {
        f["type"] == "terminal_output" && f["data"] != ""
    })
    .await;
    assert_eq!(echo["data"], "echo:pwd\r");
}

#[cfg(unix)]
#[tokio::test]
async fn a_kept_terminal_the_core_gives_up_on_reports_its_final_reason() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.finish(&id, "exited", Some(0));
    let last = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(
        (last["reason"].clone(), last["exitCode"].clone()),
        (json!("exited"), json!(0))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn subscribe_with_a_zero_size_is_refused() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"s9","terminalId":"t1","cols":0,"rows":24}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["subId"], "s9");
}

#[cfg(unix)]
#[tokio::test]
async fn out_of_bounds_input_and_resize_are_refused_naming_only_the_terminal() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    let secret = "hunter2-".repeat(8193); // 65,544 units, over v1's 65,536
    for (frame, problem) in [
        (
            json!({"type":"terminal_input","terminalId":id,"data":""}),
            "empty",
        ),
        (
            json!({"type":"terminal_input","terminalId":id,"data":secret}),
            "65536",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":1001,"rows":24}),
            "at most",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":80,"rows":501}),
            "at most",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":0,"rows":24}),
            "at least",
        ),
    ] {
        write(&mut ws, frame).await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        let message = err["message"].as_str().unwrap();
        assert!(message.starts_with(&format!("{id}: ")), "{message}");
        assert!(message.contains(problem), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
        assert!(err.get("subId").is_none());
    }
    // Nothing refused reached the shell, and input still works afterwards.
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| {
        f["type"] == "terminal_output" && f["data"] != ""
    })
    .await;
    assert_eq!(echo["data"], "echo:pwd\r");
}

#[cfg(unix)]
#[tokio::test]
async fn a_message_over_the_size_cap_closes_the_connection() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let big = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES + 1);
    let _ = ws.send(ClientMessage::Text(big.into())).await;
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "connection stayed open after an oversized message"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_takeover_while_the_shell_restarts_ends_with_not_owned_at_once() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.relabel(&id, json!({}));
    let last = tokio::time::timeout(
        Duration::from_millis(150),
        read_until(&mut ws, |f| {
            f["type"] == "terminal_exited" || f["type"] == "error"
        }),
    )
    .await
    .expect("before the next restart check (300 ms in tests)");
    assert_eq!(
        (last["type"].clone(), last["reason"].clone()),
        (json!("terminal_exited"), json!("not_owned"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_core_finishing_a_restarting_terminal_reports_the_final_reason_at_once() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.finish(&id, "killed", None);
    core.event_with(
        "finished",
        &id,
        json!({"reason": "killed", "exit_code": null, "signal": null, "finished_ms": 1}),
    );
    let last = tokio::time::timeout(
        Duration::from_millis(150),
        read_until(&mut ws, |f| f["type"] == "terminal_exited"),
    )
    .await
    .expect("before the next restart check (300 ms in tests)");
    assert_eq!(last["reason"], "killed");
}

#[cfg(unix)]
#[tokio::test]
async fn a_repeated_terminal_open_says_deduped() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    for (req, deduped) in [("o1", serde_json::Value::Null), ("o2", json!(true))] {
        write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":"same","threadId":"t","cols":80,"rows":24})).await;
        let reply = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(reply["value"]["deduped"], deduped, "{reply}");
    }
}

async fn setup_with_options(options: WsOptions) -> (tempfile::TempDir, Arc<Fake>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    setup_on(dir, store, options).await
}

/// [setup_with_options] over a store the caller opened in `dir`.
async fn setup_on(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_served(dir, store, options, None).await
}

/// [setup] with every connection's socket writer under a test's [WriterPause].
async fn setup_paused() -> (tempfile::TempDir, Arc<Fake>, String, Arc<WriterPause>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let pause = Arc::new(WriterPause::default());
    let (dir, host, url) =
        setup_served(dir, store, WsOptions::default(), Some(pause.clone())).await;
    (dir, host, url, pause)
}

async fn setup_served(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
    pause: Option<Arc<WriterPause>>,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    store.create(&ThreadId::from("t"), created()).unwrap();
    let (cards, _) = broadcast::channel(256);
    let (lines, _) = broadcast::channel(256);
    let host = Arc::new(Fake {
        store,
        cards,
        bot_list: Default::default(),
        work_rows: Default::default(),
        serves_work: std::sync::atomic::AtomicBool::new(false),
        serves_stall_stop: std::sync::atomic::AtomicBool::new(false),
        test_host_status: Default::default(),
        lines,
        inject_line: std::sync::atomic::AtomicBool::new(false),
        stalled_ms: std::sync::atomic::AtomicU64::new(0),
        terminals: None,
        cursor: crate::cursor::CursorHub::new(),
        caught_up: std::sync::atomic::AtomicUsize::new(0),
        caught_up_signal: tokio::sync::Notify::new(),
        providers: tokio::sync::watch::channel(None).0,
        running: Default::default(),
        live_work: Default::default(),
        suggestion: Default::default(),
        ended_streams: Default::default(),
        snapshot_items: Default::default(),
        on_watch: Default::default(),
        on_wait_operational: Default::default(),
        recovery: tokio::sync::watch::channel(Some(Ok(()))).0,
        remote: Default::default(),
        read_refreshed: Default::default(),
        overflow: Default::default(),
        inbox: tokio::sync::watch::channel(Ok(Arc::default())).0,
        serves_inbox: std::sync::atomic::AtomicBool::new(false),
        attention: Default::default(),
        attention_seq: tokio::sync::watch::channel(0).0,
        attention_served: std::sync::atomic::AtomicU64::new(0),
        attention_fails: std::sync::atomic::AtomicBool::new(false),
        attention_lost: Default::default(),
        attention_reads: Default::default(),
        answer_bytes: std::sync::atomic::AtomicUsize::new(0),
        store_override: std::sync::Mutex::new(None),
        search: Default::default(),
        fleet_snapshot: std::sync::Mutex::new(None),
        fleet_calls: std::sync::atomic::AtomicUsize::new(0),
        offload_facts: std::sync::Mutex::new(HashMap::new()),
        fleet_usage: std::sync::Mutex::new(None),
        host_status_tick: tokio::sync::watch::channel(0).0,
        lan_connections: std::sync::Mutex::new(None),
        lan_tick: tokio::sync::watch::channel(0).0,
        screen_relay: Arc::new(crate::screen::relay::TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        )),
        browser_preview_frames: std::sync::Mutex::new(None),
        dismissals: Default::default(),
    });
    tokio::spawn(host.cursor.clone().run());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router_paused(host.clone(), options, pause);
    tokio::spawn(async move { super::tcp_drain::serve(listener, router).await.unwrap() });
    (dir, host, format!("ws://{addr}/ws"))
}

/// Subscribes to thread "t" and reads up to the streaming snapshot ("hello").
async fn subscribe_to_snapshot(ws: &mut Socket) {
    write(
        ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        let v = read(ws).await;
        if v["type"] == "text_append" {
            assert_eq!(v["text"], "hello");
            return;
        }
    }
}

#[tokio::test]
async fn text_deltas_are_coalesced_per_item_with_utf16_offsets() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    // 100 deltas of one emoji (2 UTF-16 units each), sent at once.
    for i in 0..100u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + 2 * i,
                text: "😀".into(),
            })
            .unwrap();
    }
    let (mut text, mut frames, mut next) = (String::new(), 0, 5u64);
    while text.chars().count() < 100 {
        let v = read(&mut ws).await;
        assert_eq!(v["type"], "text_append");
        assert_eq!(v["offset"], next, "offsets continue in UTF-16 units");
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        text.push_str(chunk);
        frames += 1;
    }
    assert_eq!(text, "😀".repeat(100));
    assert!(frames <= 5, "{frames} frames for 100 deltas");
}

#[tokio::test]
async fn widget_html_uses_adaptive_120ms_8kib_coalescing_and_256kib_cap() {
    assert_eq!(WIDGET_COALESCE_EVERY, Duration::from_millis(120));
    assert_eq!(WIDGET_COALESCE_BYTES, 8 * 1024);

    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;

    // 1. Small widget_html deltas coalesce into a single frame on the 120ms tick.
    let kind = goat2_contracts::ContentStreamKind::WidgetHtml;
    let parts = ["<div class=\"card\">", "<span>Hello</span>", "</div>"];
    let mut off = 0u64;
    for part in parts {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("widget-1"),
                stream_kind: kind,
                offset: off,
                text: part.into(),
            })
            .unwrap();
        off += part.encode_utf16().count() as u64;
    }
    let frame = read(&mut ws).await;
    assert_eq!(frame["type"], "text_append");
    assert_eq!(frame["itemId"], "widget-1");
    assert_eq!(frame["streamKind"], "widget_html");
    assert_eq!(frame["offset"], 0);
    assert_eq!(
        frame["text"],
        "<div class=\"card\"><span>Hello</span></div>"
    );

    // 2. Exceeding 256 KiB caps the live widget buffer with the truncation marker
    // and drops subsequent deltas without desyncing offsets.
    let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
    let chunk = "x".repeat(64 * 1024);
    let mut w_off = 0u64;
    for _ in 0..5 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("widget-big"),
                stream_kind: kind,
                offset: w_off,
                text: chunk.clone(),
            })
            .unwrap();
        w_off += chunk.encode_utf16().count() as u64;
    }
    let mut received = String::new();
    while !received.contains(WIDGET_TRUNCATED_MARKER) {
        let v = read(&mut ws).await;
        assert_eq!(v["type"], "text_append");
        assert_eq!(v["itemId"], "widget-big");
        assert_eq!(v["streamKind"], "widget_html");
        if v["replace"] == true {
            received.clear();
        }
        received.push_str(v["text"].as_str().unwrap());
    }
    assert!(
        received.len() <= cap,
        "capped widget stream {} must be <= {cap}",
        received.len()
    );
    assert!(received.ends_with(WIDGET_TRUNCATED_MARKER));

    // 3. Requesting resync_item returns a replace:true snapshot still capped at 256 KiB.
    write(
        &mut ws,
        json!({"type": "resync_item", "subId": "s", "itemId": "widget-big"}),
    )
    .await;
    let snap = read(&mut ws).await;
    assert_eq!(snap["type"], "text_append");
    assert_eq!(snap["itemId"], "widget-big");
    assert_eq!(snap["streamKind"], "widget_html");
    assert_eq!(snap["replace"], true);
    let snap_text = snap["text"].as_str().unwrap();
    assert!(snap_text.len() <= cap);
    assert!(snap_text.ends_with(WIDGET_TRUNCATED_MARKER));
}

#[tokio::test]
async fn widget_html_coalesces_fresh_burst_after_idle_gap() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;

    let kind = goat2_contracts::ContentStreamKind::WidgetHtml;
    for (item_id, body) in [
        ("widget-after-idle-1", "<p>Burst 1</p>"),
        ("widget-after-idle-2", "<p>Burst 2</p>"),
    ] {
        // Stay idle past one full 120ms coalescing interval before starting a fresh burst;
        // the first delta must re-arm the 120ms window instead of flushing on an expired tick.
        tokio::time::sleep(WIDGET_COALESCE_EVERY + Duration::from_millis(40)).await;
        let parts = ["<section>", body, "</section>"];
        let mut off = 0u64;
        for part in parts {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from(item_id),
                    stream_kind: kind,
                    offset: off,
                    text: part.into(),
                })
                .unwrap();
            off += part.encode_utf16().count() as u64;
        }
        let frame = read(&mut ws).await;
        assert_eq!(frame["type"], "text_append");
        assert_eq!(frame["itemId"], item_id);
        assert_eq!(frame["streamKind"], "widget_html");
        assert_eq!(frame["offset"], 0);
        assert_eq!(frame["text"], format!("<section>{body}</section>"));
    }
}

/// Item B (v1 CommandOutputHub.ts): the subscription snapshot is a replace append, and a
/// subscriber more than COMMAND_OUTPUT_BEHIND_UTF16 behind on a command's output gets the
/// command's tail (a replace from its base) instead of every append.
#[tokio::test]
async fn a_command_far_behind_gets_its_tail_as_a_replace() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            assert_eq!(
                (v["offset"].as_u64(), v["replace"].as_bool()),
                (Some(0), Some(true))
            );
            break;
        }
    }
    let kind = goat2_contracts::ContentStreamKind::CommandOutput;
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 0,
            text: "start\n".into(),
        })
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["itemId"].as_str(), v["offset"].as_u64()),
        (Some("cmd"), Some(0))
    );
    assert_eq!(v.get("replace"), None, "an ordinary append");
    // One delta far larger than the far-behind threshold.
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 6,
            text: "y".repeat(100_000),
        })
        .unwrap();
    let tail = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
    let base = 100_006 - tail;
    let first = read(&mut ws).await;
    assert_eq!(first["replace"], true);
    assert_eq!(first["offset"].as_u64(), Some(base));
    let mut text = first["text"].as_str().unwrap().to_owned();
    let mut next = base + text.encode_utf16().count() as u64;
    while (text.len() as u64) < tail {
        let v = read(&mut ws).await;
        assert_eq!(v["type"], "text_append");
        assert_eq!(v.get("replace"), None);
        assert_eq!(v["offset"].as_u64(), Some(next));
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        text.push_str(chunk);
    }
    assert_eq!(text, "y".repeat(tail as usize), "exactly the tail");
    // Appends continue from the whole stream's length.
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 100_006,
            text: "end".into(),
        })
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["offset"].as_u64(), v["text"].as_str()),
        (Some(100_006), Some("end"))
    );
    assert_eq!(v.get("replace"), None);
    // resync_item answers with the tail from its base (base > 0), sliced to the limit.
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"cmd"}),
    )
    .await;
    let resync_base = 100_009 - tail;
    let first = read(&mut ws).await;
    assert_eq!(first["replace"], true);
    assert_eq!(first["offset"].as_u64(), Some(resync_base));
    let mut text = first["text"].as_str().unwrap().to_owned();
    while (text.encode_utf16().count() as u64) < tail {
        let v = read(&mut ws).await;
        assert_eq!(v.get("replace"), None);
        text.push_str(v["text"].as_str().unwrap());
    }
    assert!(text.ends_with("yend") && text.encode_utf16().count() as u64 == tail);
    // A repeated old delta whose overlap with the kept tail differs is a divergence: the
    // subscription resumes, which resends the host's snapshot as replace appends (this
    // fake's snapshot holds only "item").
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            // Starts below the subscription's kept tail (cut at the large delta, base
            // 100_006 - tail) and overlaps it by two units.
            offset: 100_006 - tail - 2,
            text: "zzzz".into(),
        })
        .unwrap();
    let resumed = loop {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            break v;
        }
    };
    assert_eq!(resumed["replace"], true, "{resumed}");
}

#[tokio::test]
async fn a_client_that_stops_reading_resumes_instead_of_an_unbounded_queue() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    // The client stops reading while about 8 MB of text streams.
    let chunk = "y".repeat(4096);
    for i in 0..2000u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + i * 4096,
                text: chunk.clone(),
            })
            .unwrap();
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // Reading again: the subscription resumes from the client's last line instead of
    // delivering everything queued, and without a thread_reset (PRD perf.md #14 invariant 6).
    let mut bytes = 0usize;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        bytes < 2 * 1024 * 1024,
        "{bytes} bytes delivered for 8 MB of deltas"
    );
    // The connection itself still answers.
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":2,"limit":1}),
    )
    .await;
    loop {
        let v = read(&mut ws).await;
        if v["reqId"] == "p" {
            break;
        }
    }
}

/// A write that waits keeps the connection loop from its heartbeat check, so nothing else would notice this client.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_client_that_never_reads_again_loses_its_connection() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        ping_interval: Duration::from_millis(500),
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect_slow_reader(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    assert_eq!(host.lines.receiver_count(), 1);
    let chunk = "y".repeat(4096);
    let gone = tokio::time::timeout(Duration::from_secs(20), async {
        let mut offset = 5;
        // Sending fails once the subscription went with its connection.
        while host
            .lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset,
                text: chunk.clone(),
            })
            .is_ok()
        {
            offset += 4096;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    gone.await.expect("the connection is still there");
    drop(ws);
}

#[tokio::test]
async fn a_replay_larger_than_the_cap_still_catches_up() {
    // A thread whose replay alone is over the queue cap: the reset's replay goes out whole
    // instead of dropping its own frames and resetting forever.
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 4 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    for _ in 0..400 {
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let (mut resets, mut events) = (0, 0);
    // Bounded: on the old behaviour this loops on resets and never catches up.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let v = read(&mut ws).await;
            match v["type"].as_str() {
                Some("thread_reset") => resets += 1,
                Some("thread_event") => events += 1,
                Some("thread_caught_up") => break,
                _ => {}
            }
        }
    })
    .await
    .expect("caught up");
    assert_eq!(resets, 0);
    assert!(events >= 400, "{events} lines replayed");
}

#[tokio::test]
async fn live_frames_after_a_replay_larger_than_the_cap_do_not_reset_it() {
    // The replay is far over the cap and the thread keeps streaming: the first live frames
    // after it must not count the unread replay against the cap (review: 47 resets in 5 s).
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 32 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    for _ in 0..1000 {
        host.store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("t".repeat(150)),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let producer = {
        let host = host.clone();
        tokio::spawn(async move {
            for i in 0..600u64 {
                // A new item each time (offset 0): the fake host's snapshot never holds it.
                let _ = host.lines.send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::new(format!("live{i}")),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 0,
                    text: "z".into(),
                });
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    };
    let (mut resets, mut caught_up) = (0, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        match v["type"].as_str() {
            Some("thread_reset") => resets += 1,
            Some("thread_caught_up") => caught_up += 1,
            _ => {}
        }
    }
    producer.abort();
    assert_eq!((resets, caught_up), (0, 1));
}

/// Jun's Dev report ("The host did not send its provider list for the refresh."): the web
/// port reads the refresh answer as "the refreshed list is here". The fake publishes the list
/// and answers at once; on this single-threaded runtime the command task would send its answer
/// before the subscription task runs, unless the answer waits for every providers subscription
/// to send the current list first (each subscription's task is the only sender of its frames,
/// so a list never arrives after a newer one: item 3 review r2 P1).
#[tokio::test]
async fn a_refresh_answer_comes_after_the_refreshed_list() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_providers","subId":"p"})).await;
    for round in 0..3 {
        let req = format!("rf{round}");
        write(
            &mut ws,
            json!({"type":"refresh_providers","reqId":req,"clientRequestId":req}),
        )
        .await;
        let mut before = Vec::new();
        let answer = loop {
            let v = read(&mut ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                break v;
            }
            before.push(v);
        };
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(
            before.iter().any(|f| f["type"] == "providers"
                && f["subId"] == "p"
                && f["providers"] == json!([])),
            "round {round}: no providers frame before the answer: {before:?}"
        );
    }
}

/// Review round 4 P1: deltas larger than a flush piece went out as bursts without any
/// bound, so a client that stopped reading queued everything (41 MB at a 64 KB cap).
#[tokio::test]
async fn a_client_that_stops_reading_large_deltas_resumes_too() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let chunk = "y".repeat(20 * 1024);
    for i in 0..400u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + i * 20 * 1024,
                text: chunk.clone(),
            })
            .unwrap();
        // Past the 25 ms coalescing window, so every flush is one large item.
        if i % 4 == 0 {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    let mut bytes = 0usize;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        bytes < 2 * 1024 * 1024,
        "{bytes} bytes delivered for 8 MB of large deltas"
    );
}

fn test_bot(bot_id: &str, instructions: Option<String>) -> BotProfile {
    BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        tools: None,
        connectors: None,
        bot_id: bot_id.into(),
        name: "bot".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "round".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        role: goat2_contracts::BotRole::Member,
        session_thread_id: "t".into(),
        default_model_selection: test_selection(),
        instructions,
        archived_at: None,
        exclude_shared_memory: false,
        final_confirm: false,
        capabilities: None,
        trust_origin: Default::default(),
        approved_fallbacks: Vec::new(),
        chat_tabs: Vec::new(),
    }
}

fn retitle(host: &Fake, id: &str, title: &str) -> goat2_contracts::ThreadCard {
    retitle_in(&host.store, id, title)
}

/// [retitle] on the store alone, for fixture threads.
fn retitle_in(store: &LaneAStore, id: &str, title: &str) -> goat2_contracts::ThreadCard {
    store
        .append(
            &ThreadId::from(id),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some(title.into()),
                ..Default::default()
            }))],
        )
        .unwrap()
        .card
}

fn card_cursor(frame: &Value) -> CardCursor {
    assert_eq!(frame["type"], "cards_caught_up");
    serde_json::from_value(frame["cursor"].clone()).unwrap()
}

/// PRD perf.md #14 invariant 6: a cards client the queue cap cut off resumes from its cursor
/// (the last cards_caught_up it was sent): no cards_reset, only the cards changed since that
/// cursor, bot_removed for a bot it may still show, then a new cards_caught_up.
#[tokio::test]
async fn a_slow_cards_client_resumes_from_its_cursor_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    for i in 0..5 {
        host.store
            .create(&ThreadId::new(format!("a{i}")), created())
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
    // The client stops reading while about 8 MB of bot changes go by (the fake host lists no
    // bots, so this bot is gone when the client is answered again).
    let big = "b".repeat(4096);
    for i in 0..2000u64 {
        let bot = test_bot("flood", Some(big.clone()));
        host.cards
            .send(CardUpdate::BotChanged(Arc::new(bot)))
            .unwrap();
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // Two cards change while it is cut off.
    for id in ["t", "a1"] {
        let card = retitle(&host, id, "changed");
        host.cards
            .send(CardUpdate::Changed(Arc::new(card)))
            .unwrap();
    }
    let end = host.store.cards_after(None).cursor;
    let mut frames = Vec::new();
    let resumed = loop {
        let v = read(&mut ws).await;
        if v["type"] == "cards_caught_up" && card_cursor(&v).card_seq == end.card_seq {
            break card_cursor(&v);
        }
        frames.push(v);
    };
    assert_eq!(resumed.epoch, cursor.epoch);
    assert!(
        frames.iter().all(|v| v["type"] != "cards_reset"),
        "no cards_reset for an overflow"
    );
    let mut changed: Vec<(String, u64)> = frames
        .iter()
        .filter(|v| v["type"] == "card_changed")
        .map(|v| {
            let card: goat2_contracts::ThreadCard =
                serde_json::from_value(v["card"].clone()).unwrap();
            (card.id.to_string(), card.card_seq)
        })
        .collect();
    changed.sort();
    changed.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(
        changed
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["a1", "t"],
        "only the cards changed since the cursor; untouched cards stay out"
    );
    assert!(changed.iter().all(|(_, seq)| *seq > cursor.card_seq));
    assert!(
        frames
            .iter()
            .any(|v| v["type"] == "bot_removed" && v["botId"] == "flood"),
        "a bot the client may still show and the host no longer has is removed"
    );
}

/// A client cut off from the host reconnects with its cursor: only the cards changed since
/// then, no cards_reset. Its cursor came from a cold subscribe right after a deletion, so
/// the cursor must cover that deletion (the store keeps no tombstones and resets any cursor
/// from before one).
#[tokio::test]
async fn a_cards_client_that_reconnects_with_its_cursor_gets_only_the_changes_since() {
    let (_dir, host, url) = setup().await;
    for i in 0..3 {
        host.store
            .create(&ThreadId::new(format!("a{i}")), created())
            .unwrap();
    }
    host.store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
    drop(ws);
    let card = retitle(&host, "a1", "changed");
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c2","after":cursor}),
    )
    .await;
    let changed = read(&mut again).await;
    assert_eq!(
        (changed["type"].as_str(), changed["card"]["id"].as_str()),
        (Some("card_changed"), Some("a1")),
        "{}",
        changed["type"]
    );
    let resumed = card_cursor(&read(&mut again).await);
    assert_eq!(resumed, host.store.cards_after(None).cursor);
    assert_eq!(resumed.card_seq, card.card_seq);
}

/// A read mark serves `unread` again at the same cardSeq: a cards client that was away then
/// (another machine's card link, the phone) gets that card again when it resumes from its
/// cursor, though no card moved past the cursor; a client whose cursor is past the mark does not.
#[tokio::test]
async fn a_cards_client_resuming_after_a_read_mark_gets_that_card_again() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
    drop(ws);
    // The mark happens while the client is away; no card changes.
    let head = host.store.cards_after(None).cursor.card_seq;
    host.read_refreshed
        .lock()
        .unwrap()
        .push((ThreadId::from("t"), head));
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c2","after":cursor}),
    )
    .await;
    let changed = read(&mut again).await;
    assert_eq!(
        (changed["type"].as_str(), changed["card"]["id"].as_str()),
        (Some("card_changed"), Some("t")),
        "{changed}"
    );
    assert_eq!(read(&mut again).await["type"], "cards_caught_up");
    // A mark made before this client's cursor is not sent again.
    host.read_refreshed.lock().unwrap().clear();
    host.read_refreshed
        .lock()
        .unwrap()
        .push((ThreadId::from("t"), head.saturating_sub(1)));
    let mut later = connect(&url).await;
    write(
        &mut later,
        json!({"type":"subscribe_cards","subId":"c3","after":cursor}),
    )
    .await;
    assert_eq!(read(&mut later).await["type"], "cards_caught_up");
}

/// PRD perf.md #14 invariant 6 for a thread stream: a client the queue cap cut off resumes
/// from the last line it was sent. No thread_reset, every line exactly once and in order, then
/// the streaming snapshot again and a hide for an agent cursor whose own hiding snapshot was
/// dropped with the overflow (without a thread_reset the client keeps what it drew).
#[tokio::test]
async fn a_slow_thread_client_resumes_from_its_last_line_without_a_reset() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _call = phases.track(&target, 1.into());
    phases.pointed(
        &target,
        goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
        false,
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let drawn = read(&mut ws).await;
    assert_eq!(
        (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
        (Some("agent_cursor"), Some("moving"))
    );
    let id = ThreadId::from("t");
    let start = host.store.last_seq(&id).unwrap();
    let append_line = || {
        let result = host
            .store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        let _ = host
            .lines
            .send(ThreadLive::Line(Arc::new(result.lines[0].clone())));
        result.lines[0].seq
    };
    // The client stops reading while about 8 MB of text and 48 lines go by. A new item each
    // time (offset 0): the fake host's snapshot never holds it, so no delta diverges from it.
    let chunk = "y".repeat(4096);
    for i in 0..2000u64 {
        let _ = host.lines.send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::new(format!("live{i}")),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 0,
            text: chunk.clone(),
        });
        if i % 41 == 40 {
            append_line();
        }
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // The last line and the cursor's end come after the overflow and drop with it.
    let last_seq = append_line();
    phases.ended(&target, CursorHideReason::Ended);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (mut seqs, mut bytes) = (Vec::new(), 0usize);
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_event" {
            seqs.push(v["line"]["seq"].as_u64().unwrap());
        }
        if v["type"] == "thread_caught_up" && v["cursor"]["seq"] == last_seq {
            break;
        }
    }
    assert_eq!(
        seqs,
        ((start + 1)..=last_seq).collect::<Vec<_>>(),
        "every line once, in order: the replay starts after the last line sent"
    );
    assert!(bytes < 2 * 1024 * 1024, "{bytes} bytes delivered");
    // The rest of the resume's burst: the streaming item's snapshot, then the hide.
    let snapshot = read(&mut ws).await;
    assert_eq!(
        (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
        (Some("text_append"), Some(0))
    );
    let hide = read(&mut ws).await;
    assert_eq!(hide["type"], "agent_cursor");
    assert_eq!(hide["snapshot"]["phase"], "hidden");
    assert_eq!(hide["snapshot"]["identity"]["targetId"], "tab");
    assert!(hide["snapshot"]["point"].is_null());
}

/// Final review of 2930037 P2: the live cursor arm forgot a drawn target before sending its
/// hide, so a hide dropped over the cap (the subscription's first dropped frame) was never
/// sent again: the resume's replay had no drawn target to hide and the relay had forgotten
/// it, and the client kept a stale cursor. The queue is filled past the cap with frames that
/// are never dropped (the connection's own error replies), so the hide is the frame that drops.
#[tokio::test]
async fn a_cursor_hide_dropped_over_the_cap_is_sent_again_on_resume() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _call = phases.track(&target, 1.into());
    phases.pointed(
        &target,
        goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
        false,
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut ws = connect_slow_reader(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let drawn = read(&mut ws).await;
    assert_eq!(
        (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
        (Some("agent_cursor"), Some("moving"))
    );
    // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
    // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
    for _ in 0..20_000 {
        write(&mut ws, json!({"type":"no_such_frame"})).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The hide is the subscription's next frame: over the cap, it drops.
    phases.ended(&target, CursorHideReason::Ended);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Reading again: the error replies, then the resume's burst (thread_caught_up, the
    // streaming snapshot, the agent cursors), which must hide the tab.
    let mut resumed = false;
    loop {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await
        else {
            panic!("no hidden snapshot for the tab (resumed: {resumed})");
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            resumed = true;
        }
        if v["type"] == "agent_cursor" {
            assert!(resumed, "the hide went out live: it was not dropped ({v})");
            if v["snapshot"]["phase"] == "hidden" {
                assert_eq!(v["snapshot"]["identity"]["targetId"], "tab");
                break;
            }
        }
    }
}

/// A running command item of thread "t" (the item_started fixture's shape).
fn running_item(id: &str) -> Arc<TurnItem> {
    Arc::new(
        serde_json::from_value(json!({
            "completedAt": null, "id": id, "nativeItemRef": null, "ordinal": 1,
            "parentItemId": null, "providerThreadId": null, "providerTurnId": null,
            "runId": "run-1", "startedAt": "2026-11-29T10:00:00Z", "status": "running",
            "threadId": "t", "title": null, "updatedAt": "2026-11-29T10:00:00Z",
            "type": "command_execution", "input": format!("run {id}")
        }))
        .unwrap(),
    )
}

/// P3-R running tool rows across an overflow (PRD perf.md #14 invariant 6): the resume's burst
/// sends item_started for each item still running when it is sent, where a fresh subscription
/// gets them (after thread_caught_up and the streaming snapshot). An item that completed while
/// the client was away is not started again; one that started meanwhile (its live
/// item_started was the frame dropped over the cap) is. Its thread_caught_up carries the native
/// agent history of the fold as of the resumed cursor (lane C C5-8): an agent finished before
/// the subscription and one logged while the client was away.
#[tokio::test]
async fn running_items_are_sent_again_on_resume_but_not_completed_ones() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let agent = |sub: &str| {
        ev(json!({"type": "item.completed", "runId": "r1", "item": {
            "id": format!("item-{sub}"), "threadId": "t", "runId": "r1",
            "providerThreadId": null, "providerTurnId": "turn-1", "nativeItemRef": null,
            "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z", "type": "subagent", "subagentId": sub,
            "origin": "provider_native", "driver": "codex", "providerInstanceId": "codex",
            "childThreadId": null, "prompt": "p", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
    };
    host.store
        .append(
            &id,
            vec![
                ev(
                    json!({"type": "input.accepted", "inputId": "i1", "from": {"kind": "user"},
                    "mode": "followup", "text": "x", "attachments": [],
                    "clientRequestId": "cr-i1", "startsRun": false}),
                ),
                ev(
                    json!({"type": "run.started", "runId": "r1", "inputIds": ["i1"],
                    "generation": 1, "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
                ),
                agent("before"),
            ],
        )
        .unwrap();
    let (a, b, c) = (running_item("a"), running_item("b"), running_item("c"));
    *host.running.lock().unwrap() = vec![a.clone(), b.clone()];
    let mut ws = connect_slow_reader(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    for want in ["a", "b"] {
        let v = read(&mut ws).await;
        assert_eq!(
            (v["type"].as_str(), v["item"]["id"].as_str()),
            (Some("item_started"), Some(want)),
            "{v}"
        );
    }
    // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
    // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
    for _ in 0..20_000 {
        write(&mut ws, json!({"type":"no_such_frame"})).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Meanwhile another native agent finishes (logged, its live line never sent), b completes
    // and c starts; c's live item_started is the subscription's next frame: over the cap, it
    // drops.
    let away = host.store.append(&id, vec![agent("away")]).unwrap();
    *host.running.lock().unwrap() = vec![a.clone(), c.clone()];
    host.lines.send(ThreadLive::ItemStarted(c.clone())).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (mut caught_up, mut snapshot, mut started) = (None, false, Vec::new());
    loop {
        let wait = if started.len() < 2 { 10_000 } else { 500 };
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(wait), ws.next()).await
        else {
            break;
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        match v["type"].as_str() {
            Some("thread_reset") => panic!("an overflow resets nothing: {v}"),
            Some("thread_caught_up") => caught_up = Some(v),
            Some("text_append") if caught_up.is_some() && v["offset"] == 0 => snapshot = true,
            Some("item_started") => {
                assert!(
                    caught_up.is_some() && snapshot,
                    "item_started before the resume's caught_up and snapshot (the live \
                     frame was not dropped?): {v}"
                );
                started.push(v["item"]["id"].as_str().unwrap().to_owned());
            }
            _ => {}
        }
    }
    let caught_up = caught_up.expect("no resume");
    assert_eq!(
        started,
        ["a", "c"],
        "the items running at the resume, once each"
    );
    assert_eq!(
        caught_up["cursor"]["seq"],
        away.lines.last().unwrap().seq,
        "{caught_up}"
    );
    let mut agents: Vec<&str> = caught_up["nativeAgents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["subagentId"].as_str().unwrap())
        .collect();
    agents.sort();
    assert_eq!(agents, ["away", "before"], "{caught_up}");
    assert_eq!(caught_up["nativeAgentsFrom"], 1, "{caught_up}");
}

/// Review round 4 P2: the burst allowance was per subscription but the queue is per
/// connection, so one subscription's unread replay made the other's live frames drop and
/// reset, and that reset's replay did the same back.
#[tokio::test]
async fn two_subscriptions_with_large_replays_do_not_reset_each_other() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 32 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    for _ in 0..1000 {
        host.store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("t".repeat(150)),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
    let mut ws = connect(&url).await;
    for sub in ["a", "b"] {
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":"t"}),
        )
        .await;
    }
    let producer = {
        let host = host.clone();
        tokio::spawn(async move {
            for i in 0..600u64 {
                let _ = host.lines.send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::new(format!("live{i}")),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 0,
                    text: "z".into(),
                });
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    };
    let (mut resets, mut caught_up) = (0, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        match v["type"].as_str() {
            Some("thread_reset") => resets += 1,
            Some("thread_caught_up") => caught_up += 1,
            _ => {}
        }
    }
    producer.abort();
    assert_eq!((resets, caught_up), (0, 2));
}

#[test]
fn pieces_cut_at_char_boundaries() {
    let text = "ab😀cd😀".repeat(3);
    let parts = pieces(&text, 5);
    assert_eq!(parts.concat(), text);
    assert!(parts.iter().all(|p| p.len() <= 5));
    assert_eq!(pieces("😀", 2), vec!["😀"]);
    assert!(pieces("", 4).is_empty());
}

#[tokio::test]
async fn a_live_delta_larger_than_the_cap_arrives_in_pieces_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 32 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let big = "é".repeat(50 * 1024);
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("big"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 0,
            text: big.clone(),
        })
        .unwrap();
    let (mut got, mut frames, mut next) = (String::new(), 0, 0u64);
    while got.len() < big.len() {
        let v = read(&mut ws).await;
        assert_ne!(v["type"], "thread_reset", "no reset");
        if v["type"] != "text_append" || v["itemId"] != "big" {
            continue;
        }
        assert_eq!(v["offset"], next);
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        got.push_str(chunk);
        frames += 1;
    }
    assert_eq!(got, big);
    assert!(frames > 1, "sent in pieces");
}

// v1 Manager.ts:2699-2707: a write to an exited session returns quietly; an unknown one fails, and so does
// one to a session a person closed (v1 closeSession deletes it, Manager.ts:1912; S13 follow-up 1: the host
// removes a closed terminal from the core).
#[cfg(unix)]
#[tokio::test]
async fn typing_into_an_ended_terminal_is_ignored_but_an_unknown_terminal_is_refused() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.finish(&id, "exited", Some(0));
    core.close_streams(&id, json!({"reason": "exited", "exit_code": 0}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "exited");
    for frame in [
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
        json!({"type":"terminal_resize","terminalId":id,"cols":100,"rows":30}),
        // One queue serves the connection in order: this refusal comes after the two above.
        json!({"type":"terminal_input","terminalId":"t999","data":"x"}),
    ] {
        write(&mut ws, frame).await;
    }
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["code"], "terminal_error");
    assert_eq!(err["message"], "t999: terminal t999 is not attached");

    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
    )
    .await;
    let closed = read_until(&mut ws, |f| f["reqId"] == "c1").await;
    assert_eq!(closed["ok"], true, "{closed}");
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(
        err["message"],
        format!("{id}: terminal {id} is not attached")
    );
    assert!(
        !core
            .log()
            .iter()
            .any(|l| l.starts_with(&format!("input {id} ls"))),
        "{:?}",
        core.log()
    );
}

// v1 Manager.ts:1401-1413 (assertValidCwd, run first by every open, :2162) and its messages
// (contracts terminal.ts:415-417, 426-428).
#[cfg(unix)]
#[tokio::test]
async fn terminal_open_refuses_a_missing_folder_or_a_file_with_v1s_message() {
    let (core, dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let missing = dir.path().join("gone").display().to_string();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "x").unwrap();
    let file = file.display().to_string();
    for (req, cwd, message) in [
        (
            "o1",
            &missing,
            format!(
                "Terminal folder does not exist: {missing}. Restore the folder at this path before retrying."
            ),
        ),
        (
            "o2",
            &file,
            format!("Terminal cwd is not a directory: {file}"),
        ),
    ] {
        write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":req,"threadId":"t","cwd":cwd,"cols":80,"rows":24})).await;
        let reply = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["reason"], "invalid_request", "{reply}");
        assert_eq!(reply["error"]["message"], message, "{reply}");
    }
    assert!(
        !core.log().iter().any(|l| l.starts_with("run")),
        "{:?}",
        core.log()
    );
    let folder = dir.path().display().to_string();
    write(&mut ws, json!({"type":"terminal_open","reqId":"o3","clientRequestId":"o3","threadId":"t","cwd":folder,"cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "o3"
    })
    .await;
    assert_eq!(opened["value"]["terminal"]["cwd"], folder, "{opened}");
}

// v1 projectScriptRuntimeEnv (packages/shared/src/projectScripts.ts:96-108, legacy names
// legacyT3Names.ts) on every drawer terminal (useThreadTerminalActions.ts:110): the host derives
// it from the thread's workspace, so a terminal_open carries no environment.
#[cfg(unix)]
#[tokio::test]
async fn terminal_open_sets_v1s_project_env_from_the_threads_workspace() {
    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (dir, host, url) = setup_with(Some(terminals)).await;
    let root = dir.path().display().to_string();
    let worktree = dir.path().join("wt");
    std::fs::create_dir(&worktree).unwrap();
    let worktree = worktree.display().to_string();
    for (id, mode, worktree_path) in [
        (
            "w",
            goat2_contracts::ThreadEnvMode::Worktree,
            Some(worktree.clone()),
        ),
        ("l", goat2_contracts::ThreadEnvMode::Local, None),
    ] {
        let mut thread = created();
        thread.engine.cwd = worktree_path.clone().unwrap_or_else(|| root.clone());
        thread.workspace = Some(goat2_contracts::ThreadWorkspace {
            mode,
            root: root.clone(),
            worktree_path,
            branch: None,
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        host.store.create(&ThreadId::from(id), thread).unwrap();
    }
    let mut ws = connect(&url).await;
    let mut ids = Vec::new();
    for thread in ["w", "l", "t"] {
        write(&mut ws, json!({"type":"terminal_open","reqId":thread,"clientRequestId":thread,"threadId":thread,"cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == thread
        })
        .await;
        assert_eq!(opened["ok"], true, "{opened}");
        ids.push(opened["value"]["terminal"]["terminalId"].clone());
    }
    // terminal_restart runs the terminal again with its thread's environment, as terminal_open.
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r","clientRequestId":"r","terminalId":ids[0],"cols":80,"rows":24})).await;
    let restarted = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r"
    })
    .await;
    assert_eq!(restarted["ok"], true, "{restarted}");
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let default_wt_dir = std::path::Path::new("/Users/test/.goat2-dev").join("worktrees");
    let worktree_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &default_wt_dir,
        std::path::Path::new(&worktree),
    )
    .unwrap()
    .to_string_lossy()
    .into_owned();
    let root_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &default_wt_dir,
        std::path::Path::new(&root),
    )
    .unwrap()
    .to_string_lossy()
    .into_owned();
    let worktree_env = json!({
        "GOAT_PROJECT_ROOT": root,
        "GOAT_SCRATCH": worktree_scratch,
        "GOAT_WORKTREE_PATH": worktree,
    });
    let mut run_envs = core.run_envs();
    for env in &mut run_envs {
        // Every terminal gets an empty one.
        env.as_object_mut().unwrap().remove("HC_SOCKET");
    }
    assert_eq!(
        run_envs,
        vec![
            worktree_env.clone(),
            json!({
                "GOAT_PROJECT_ROOT": root,
                "GOAT_SCRATCH": root_scratch,
            }),
            json!({}),
            worktree_env,
        ],
        "worktree thread, local project thread, thread without a workspace, restarted worktree terminal"
    );
}

fn decision(id: &str, context: &str) -> goat2_contracts::DecisionItem {
    goat2_contracts::DecisionItem {
        machine: None,
        id: id.into(),
        source: goat2_contracts::DecisionSource::Decision,
        kind: Some(goat2_contracts::RequestKind::Decision),
        bot_id: None,
        counted: true,
        dock: None,
        from: goat2_contracts::DecisionFrom::default(),
        title: format!("{id}?"),
        context: context.into(),
        options: Vec::new(),
        recommended: None,
        expires_at: None,
        status: goat2_contracts::DecisionStatus::Open,
        answer: None,
        answered_by: None,
        answered_by_label: None,
        created_at: "2026-11-30T00:00:00Z".into(),
        updated_at: "2026-11-30T00:00:00Z".into(),
        human_required: false,
        routed_to: Some(goat2_contracts::DecisionRoute::Person),
        escalation: None,
        pending: None,
        truncated: false,
        approval_origin: None,
        external_send_warning: None,
    }
}

fn inbox_ids(frame: &Value) -> Vec<String> {
    frame["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Frames until the answer to a stop_thread sent now, after giving the inbox task time to
/// send anything it would: the inbox frames among them.
async fn inbox_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut inbox = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return inbox;
        }
        if v["type"] == "inbox" {
            inbox.push(v);
        }
    }
}

/// subscribe_inbox (docs/structure/71 I-1): the current list at once, one frame per published
/// change, nothing for a list equal to the one sent, one subscription per subId (a repeat
/// replaces it) and nothing after unsubscribe.
#[tokio::test]
async fn inbox_sends_the_list_then_each_change_once_per_subscription() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let first = read(&mut ws).await;
    assert_eq!(
        (&first["type"], &first["subId"]),
        (&json!("inbox"), &json!("in"))
    );
    assert_eq!(inbox_ids(&first), ["d1"]);
    let parsed: HostFrame = serde_json::from_value(first.clone()).unwrap();
    assert!(
        matches!(parsed, HostFrame::Inbox { ref items, .. } if items.len() == 1),
        "{first}"
    );

    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![decision("d2", ""), decision("d1", "")].into(),
    )));
    let changed = read(&mut ws).await;
    assert_eq!(inbox_ids(&changed), ["d2", "d1"]);
    assert!(
        inbox_frames_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    // An equal list (a new value with the same items) sends nothing.
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![decision("d2", ""), decision("d1", "")].into(),
    )));
    assert!(
        inbox_frames_before_a_command(&mut ws, "q2")
            .await
            .is_empty(),
        "an unchanged list was sent again"
    );

    // A second subscribe_inbox with the same subId replaces the first: one current list,
    // then one frame per change.
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let again = read(&mut ws).await;
    assert_eq!(inbox_ids(&again), ["d2", "d1"]);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
    let frames = inbox_frames_before_a_command(&mut ws, "q3").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d2"]);

    write(&mut ws, json!({"type":"unsubscribe","subId":"in"})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = host.inbox.send_replace(Ok(Arc::new(Vec::new().into())));
    assert!(
        inbox_frames_before_a_command(&mut ws, "q4")
            .await
            .is_empty(),
        "an inbox frame after unsubscribe"
    );
}

/// A host without an inbox refuses subscribe_inbox with its subId.
#[tokio::test]
async fn inbox_without_a_feed_is_refused_with_its_sub_id() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let err = read(&mut ws).await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["code"], "not_available", "{err}");
    assert_eq!(err["subId"], "in", "{err}");
    assert_eq!(err["message"], "this host has no inbox feed", "{err}");
    write(&mut ws, json!({"type":"subscribe_phones","subId":"ph"})).await;
    let err = read(&mut ws).await;
    assert_eq!(err["code"], "not_available", "{err}");
    assert_eq!(err["subId"], "ph", "{err}");
    assert_eq!(err["message"], "this host does not serve phones", "{err}");
}

/// P4-B: the host starts its inbox feed in restart recovery, after its listener answers. A
/// subscribe_inbox made while recovery runs is neither refused nor answered; once recovery has
/// started the feed and opened the barrier, the subscription gets the list.
#[tokio::test]
async fn subscribe_inbox_while_recovery_runs_waits_for_the_feed() {
    let (_dir, host, url) = setup().await;
    host.recovery.send_replace(None);
    let entered = signal_wait_operational(&host);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("the subscription waits for recovery")
        .unwrap();
    assert_no_frame_for(&mut ws, "in", "probe").await;
    // Recovery starts the feed, then opens the barrier.
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    host.recovery.send_replace(Some(Ok(())));
    let first = read(&mut ws).await;
    assert_eq!(
        (&first["type"], &first["subId"]),
        (&json!("inbox"), &json!("in")),
        "{first}"
    );
    assert_eq!(inbox_ids(&first), ["d1"]);
}

/// P4-B: a subscribe_inbox unsubscribed while it waits for recovery sends nothing once recovery
/// has started the feed (unsubscribing aborts the waiting task like any subscription).
#[tokio::test]
async fn subscribe_inbox_unsubscribed_while_recovery_runs_sends_nothing() {
    let (_dir, host, url) = setup().await;
    host.recovery.send_replace(None);
    let entered = signal_wait_operational(&host);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("the subscription waits for recovery")
        .unwrap();
    write(&mut ws, json!({"type":"unsubscribe","subId":"in"})).await;
    // The router reads frames in order: once the probe is answered the unsubscribe is done.
    assert_no_frame_for(&mut ws, "in", "probe-1").await;
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    host.recovery.send_replace(Some(Ok(())));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_no_frame_for(&mut ws, "in", "probe-2").await;
}

/// Signals once something waits in [WsHost::wait_operational].
fn signal_wait_operational(host: &Fake) -> tokio::sync::oneshot::Receiver<()> {
    let (entered, waiting) = tokio::sync::oneshot::channel();
    *host.on_wait_operational.lock().unwrap() = Some(Box::new(move |_| {
        let _ = entered.send(());
    }));
    waiting
}

/// Sends a stop_thread probe and reads up to its answer, asserting no frame for `sub` comes first.
async fn assert_no_frame_for(ws: &mut Socket, sub: &str, probe: &str) {
    write(
        ws,
        json!({"type":"stop_thread","reqId":probe,"clientRequestId":probe,"threadId":"t"}),
    )
    .await;
    loop {
        let frame = read(ws).await;
        assert_ne!(frame["subId"], sub, "no frame for {sub}: {frame}");
        if frame["type"] == "command_result" && frame["reqId"] == probe {
            return;
        }
    }
}

/// P4-B: a recovery that failed never started the inbox feed; subscribe_inbox is refused with
/// the recovery error (what /health and refused writes say), not as a feed that has not shipped.
#[tokio::test]
async fn subscribe_inbox_after_a_failed_recovery_is_refused_with_the_recovery_error() {
    let (_dir, host, url) = setup().await;
    let why = "recovery: the bots folder is not a folder";
    host.recovery.send_replace(Some(Err(why.to_owned())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let err = read(&mut ws).await;
    assert_eq!(
        (&err["type"], &err["code"], &err["subId"]),
        (&json!("error"), &json!("not_available"), &json!("in")),
        "{err}"
    );
    assert_eq!(err["message"], why, "{err}");
}

/// A client that stops reading while the inbox changes 300 times gets the newest list once
/// it reads again, never the backlog: each frame is a whole list, so the feed waits for the
/// queue to drain and skips the lists published meanwhile.
#[tokio::test]
async fn a_slow_inbox_client_gets_the_latest_list_not_a_backlog() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    // About 16 KB per list, 4.8 MB in all while the client does not read.
    let pad = "x".repeat(16 * 1024);
    const VERSIONS: usize = 300;
    for v in 0..VERSIONS {
        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![decision(&format!("v{v:03}"), &pad)].into(),
        )));
        // Time for the subscription task to see each list: without its drain wait it would
        // queue every one.
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let last = format!("v{:03}", VERSIONS - 1);
    let mut seen = Vec::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the newest list never arrived")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if frame["type"] != "inbox" {
            continue;
        }
        let ids = inbox_ids(&frame);
        assert_eq!(ids.len(), 1, "{ids:?}");
        seen.push(ids[0].clone());
        if ids[0] == last {
            break;
        }
    }
    assert!(
        seen.windows(2).all(|w| w[0] < w[1]),
        "lists out of order: {seen:?}"
    );
    assert!(
        seen.len() < VERSIONS / 4,
        "{} of {VERSIONS} lists were queued for a client that did not read",
        seen.len()
    );
    assert!(inbox_frames_before_a_command(&mut ws, "q").await.is_empty());
}

/// Lane E decision (until lane C's chunked inbox contract): a list whose frame is larger than
/// a WebSocket message is never sent and never cut; the subscription is told once with
/// not_available, and the next list that fits goes out as usual.
#[tokio::test]
async fn an_inbox_too_large_for_one_frame_is_refused_not_sent() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    // 600 items of 16 KB: about 9.6 MB, over the 8 MiB message cap.
    let pad = "x".repeat(16 * 1024);
    let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(huge.clone().into())));
    let refused = read(&mut ws).await;
    assert_eq!(
        refused["type"],
        "error",
        "{}",
        &refused.to_string()[..200.min(refused.to_string().len())]
    );
    assert_eq!(refused["subId"], "in");
    assert_eq!(refused["code"], "not_available");
    assert_eq!(
        refused["message"],
        "the inbox is too large to send in one frame"
    );
    // Still too large (another change): no second refusal, no frame.
    let mut bigger = huge;
    bigger.push(decision("h600", &pad));
    let _ = host.inbox.send_replace(Ok(Arc::new(bigger.into())));
    let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
    assert!(frames.is_empty(), "{} inbox frames", frames.len());
    // A list that fits goes out again.
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("small", "")].into())));
    let back = read(&mut ws).await;
    assert_eq!(back["type"], "inbox");
    assert_eq!(inbox_ids(&back), ["small"]);
}

/// `subscribe_inbox` merges remote peer items from `RemoteCards` with accurate `machine`
/// attribution, refreshes live on peer card changes, drops items when a peer goes unreachable
/// or leaves without blocking local inbox delivery, and suppresses duplicate frames on
/// non-inbox remote card churn (B-F08).
#[tokio::test]
async fn subscribe_inbox_merges_remote_peers_live_and_degrades_gracefully_when_offline() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);

    // Seed one local inbox item.
    let mut local_item = decision("decision:t:local-1", "Local approval");
    local_item.created_at = "2026-12-06T10:00:00Z".into();
    local_item.updated_at = "2026-12-06T10:00:00Z".into();
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![local_item.clone()].into())));

    // Attach a remote peer hub with one reachable peer and one offline peer.
    let hub = RemoteCards::new(std::num::NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    let peer_a: MachineRef =
        serde_json::from_value(json!({"nodeId": "node-alpha", "name": "Alpha"})).unwrap();
    let peer_b: MachineRef =
        serde_json::from_value(json!({"nodeId": "node-beta", "name": "Beta"})).unwrap();

    let card_json =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");
    let make_card = |id: &str, title: &str, seq: u64| -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(card_json).unwrap();
        c.id = ThreadId::new(id);
        c.title = title.into();
        c.card_seq = seq;
        c.updated_at = "2026-12-06T09:00:00Z".into();
        c.needs_you = None;
        c.needs_you_at = None;
        c.parent = None;
        c.bot_id = None;
        c
    };

    let mut feed_a = hub.attach(peer_a.clone()).unwrap();
    let mut card_a = make_card("thr-alpha-1", "Alpha Thread", 1);
    card_a.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: "Run remote migration".into(),
        request_id: None,
    });
    card_a.needs_you_at = Some("2026-12-06T12:00:00Z".into());
    feed_a.apply(|p| {
        let mut out = p.changed(card_a.clone());
        out.extend(p.caught_up(Epoch::new("ep-a"), 1));
        (out, ())
    });

    // Peer B starts offline/unreachable — must NOT block or break initial SubscribeInbox.
    let mut feed_b = hub.attach(peer_b.clone()).unwrap();
    let mut card_b = make_card("thr-beta-1", "Beta Thread", 1);
    card_b.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Handoff,
        summary: "Take over Beta browser".into(),
        request_id: None,
    });
    card_b.needs_you_at = Some("2026-12-06T13:00:00Z".into());
    feed_b.apply(|p| {
        let mut out = p.changed(card_b.clone());
        out.extend(p.caught_up(Epoch::new("ep-b"), 1));
        (out, ())
    });
    feed_b.set_reachable(false);

    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;

    let first = read(&mut ws).await;
    assert_eq!(first["type"], "inbox", "{first}");
    let items = first["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "expected remote alpha + local: {first}");
    assert_eq!(items[0]["machine"]["nodeId"], "node-alpha");
    assert_eq!(items[0]["machine"]["name"], "Alpha");
    assert_eq!(items[0]["title"], "Run remote migration");
    assert_eq!(items[0]["kind"], "approval");
    assert_eq!(items[0]["humanRequired"], true);
    assert_eq!(items[0]["counted"], true);
    assert_eq!(items[0]["routedTo"], "person");
    assert_eq!(items[0]["truncated"], true);
    assert!(items[1].get("machine").is_none());
    assert_eq!(items[1]["id"], "decision:t:local-1");

    // Non-inbox remote card churn (no needs_you) must NOT push a redundant inbox frame.
    let idle_a = make_card("thr-alpha-idle", "Alpha Idle", 2);
    feed_a.apply(|p| (p.changed(idle_a), ()));
    assert!(
        inbox_frames_before_a_command(&mut ws, "idle-check")
            .await
            .is_empty(),
        "unrelated remote card update must not emit duplicate inbox frame"
    );

    // Bringing Peer B online pushes a live inbox update including Beta's handoff.
    feed_b.set_reachable(true);
    let second = read(&mut ws).await;
    assert_eq!(second["type"], "inbox", "{second}");
    let items2 = second["items"].as_array().unwrap();
    assert_eq!(items2.len(), 3, "{second}");
    assert_eq!(items2[0]["machine"]["nodeId"], "node-beta");
    assert_eq!(items2[0]["kind"], "handoff");

    // Peer A resolves its open ask live -> disappears from SubscribeInbox immediately.
    let mut resolved_a = card_a;
    resolved_a.card_seq = 3;
    resolved_a.needs_you = None;
    resolved_a.needs_you_at = None;
    feed_a.apply(|p| (p.changed(resolved_a), ()));
    let third = read(&mut ws).await;
    assert_eq!(third["type"], "inbox", "{third}");
    let items3 = third["items"].as_array().unwrap();
    assert_eq!(items3.len(), 2, "{third}");
    assert_eq!(items3[0]["machine"]["nodeId"], "node-beta");
    assert!(items3[1].get("machine").is_none());

    // Peer B leaves the mesh -> local inbox stays intact and continues delivering updates.
    drop(feed_b);
    let fourth = read(&mut ws).await;
    assert_eq!(fourth["type"], "inbox", "{fourth}");
    let items4 = fourth["items"].as_array().unwrap();
    assert_eq!(items4.len(), 1, "{fourth}");
    assert!(items4[0].get("machine").is_none());
    assert_eq!(items4[0]["id"], "decision:t:local-1");
}

/// C5-20: `subscribe_inbox` with `acceptParts: true` splits snapshots exceeding 1 MiB into
/// back-to-back `part` frames at `INBOX_PART_MAX_BYTES`, preserves exact item order across
/// snapshots with distinct `snapshotId`s, and never cuts a single oversized item.
#[tokio::test]
async fn subscribe_inbox_with_accept_parts_chunks_large_snapshots_at_one_mib() {
    // One deadline per phase, never per frame: a loaded machine serializes the whole
    // snapshot before its first part goes out.
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    let first = read_by(&mut ws, phase, || "no first list".into()).await;
    assert_eq!(first["type"], "inbox");
    assert!(first.get("part").is_none());
    assert!(inbox_ids(&first).is_empty());

    // 1. 600 items of 16 KB (~9.6 MB, over the 8 MiB single-frame limit) chunked at 1 MiB.
    let pad = "x".repeat(16 * 1024);
    let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(huge.into())));

    let mut parts = Vec::new();
    let phase = tokio::time::Instant::now() + PHASE;
    loop {
        let frame = read_by(&mut ws, phase, || {
            "the 600-item snapshot did not finish".into()
        })
        .await;
        assert_eq!(frame["type"], "inbox", "{frame}");
        assert_eq!(frame["subId"], "in");
        let last = frame["part"]["last"].as_bool().expect("part.last");
        parts.push(frame);
        if last {
            break;
        }
    }
    assert!(parts.len() >= 9, "expected >= 9 parts, got {}", parts.len());
    let snap1 = parts[0]["part"]["snapshotId"].as_str().unwrap().to_owned();
    let mut collected = Vec::new();
    for (idx, frame) in parts.iter().enumerate() {
        assert_eq!(frame["part"]["snapshotId"], snap1);
        assert_eq!(frame["part"]["index"].as_u64(), Some(idx as u64));
        assert_eq!(
            frame["part"]["last"].as_bool(),
            Some(idx + 1 == parts.len())
        );
        let items_bytes = serde_json::to_string(&frame["items"]).unwrap().len();
        assert!(
            items_bytes <= limits::INBOX_PART_MAX_BYTES,
            "part {idx} items exceeded 1 MiB: {items_bytes}"
        );
        let ids = inbox_ids(frame);
        assert!(!ids.is_empty(), "non-empty list must not emit empty part");
        collected.extend(ids);
    }
    let expected: Vec<String> = (0..600).map(|n| format!("h{n}")).collect();
    assert_eq!(collected, expected);

    // 2. A single item larger than 1 MiB travels alone in its own part (never cut), with a
    // fresh snapshotId never reused from snapshot 1.
    let giant_pad = "z".repeat(limits::INBOX_PART_MAX_BYTES + 1024);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![
            decision("before", "a"),
            decision("giant", &giant_pad),
            decision("after", "b"),
        ]
        .into(),
    )));
    let mut giant_parts = Vec::new();
    let phase = tokio::time::Instant::now() + PHASE;
    loop {
        let frame = read_by(&mut ws, phase, || {
            "the giant-item snapshot did not finish".into()
        })
        .await;
        assert_eq!(frame["type"], "inbox");
        let last = frame["part"]["last"].as_bool().expect("part.last");
        giant_parts.push(frame);
        if last {
            break;
        }
    }
    assert_eq!(giant_parts.len(), 3);
    let snap2 = giant_parts[0]["part"]["snapshotId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(snap1, snap2, "snapshotId must never repeat");
    assert_eq!(inbox_ids(&giant_parts[0]), ["before"]);
    assert_eq!(inbox_ids(&giant_parts[1]), ["giant"]);
    assert_eq!(inbox_ids(&giant_parts[2]), ["after"]);

    // 3. A part over the host frame cap ends the snapshot and the subscription (C5-28 rule 4):
    // an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription.
}

/// An inbox frame joined from shared items JSON ([inbox_frame]) is the frame serde writes,
/// whole or as a part, with and without C5-31 `unreadable`, for ids that hold quotes,
/// backslashes, the `"items":[]` key itself and control characters.
#[test]
fn an_inbox_frame_joined_from_shared_items_is_the_serialized_frame() {
    let items = vec![decision("d1", ""), decision("d2", "\"items\":[]\\")];
    let shared: Arc<str> = serde_json::to_string(&items).unwrap().into();
    let part = goat2_contracts::InboxPart {
        snapshot_id: "s-1".into(),
        index: 2,
        last: true,
    };
    for sub_id in ["in", "\"items\":[]", "a\\", "x\"y", "\u{fc}\u{1}\n", ""] {
        let damaged = crate::core::inbox_feed::unreadable_of(vec![ThreadId::new(r#"t"items":[]"#)]);
        for (part, unreadable) in [
            (None, None),
            (Some(part.clone()), None),
            (None, damaged.clone()),
            (Some(part.clone()), damaged),
        ] {
            let expected = serde_json::to_string(&HostFrame::Inbox {
                sub_id: sub_id.into(),
                items: items.clone(),
                part: part.clone(),
                unreadable: unreadable.clone(),
            })
            .unwrap();
            let frame = inbox_frame(sub_id, part, unreadable, &shared).expect("an inbox frame");
            assert!(matches!(frame.body, Body::Inbox { .. }));
            assert_eq!(frame.len(), expected.len());
            assert_eq!(frame.into_text(), expected, "subId {sub_id:?}");
        }
    }
}

/// Eight subscriptions (half with acceptParts) to a 3 MB inbox, each on its own connection
/// queue that nobody reads: the list is serialized once, every queued frame shares that one
/// copy of its items, and the bytes held stay at one list plus its parts however many
/// subscriptions there are; the frames still read as the list in order.
#[tokio::test]
async fn many_subscriptions_to_a_large_inbox_share_one_copy_of_it() {
    const SUBSCRIPTIONS: usize = 8;
    let pad = "x".repeat(16 * 1024);
    let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let list_bytes = serde_json::to_string(&items).unwrap().len();
    assert!(list_bytes > 3 * limits::INBOX_PART_MAX_BYTES && list_bytes < INBOX_FRAME_MAX_BYTES);
    let (feed, _) = tokio::sync::watch::channel(Ok(Arc::new(items.into())));
    let wires = Arc::new(InboxWires::default());
    let mut queues = Vec::new();
    let mut tasks = Vec::new();
    for n in 0..SUBSCRIPTIONS {
        let (raw, rx) = mpsc::unbounded_channel();
        let tx = Tx::new(raw, 64 << 20).for_subscription();
        let sub = inbox(
            feed.subscribe(),
            tx,
            format!("s{n}"),
            n % 2 == 0,
            wires.clone(),
        );
        tasks.push(tokio::spawn(sub));
        queues.push(rx);
    }
    // (items JSON pointer, bytes) of every frame by its place in the snapshot, and the bytes
    // each frame holds of its own (ids and part fields).
    let mut shared: HashMap<(bool, usize), (*const u8, usize)> = HashMap::new();
    let (mut own_bytes, mut wire_bytes) = (0, 0);
    for (n, rx) in queues.iter_mut().enumerate() {
        let parts = n % 2 == 0;
        let mut ids = Vec::new();
        for index in 0.. {
            let out = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                .await
                .expect("a frame")
                .expect("open");
            let Body::Inbox { head, items, tail } = &out.body else {
                panic!("subscription {n} queued its own copy of the list: {out:?}");
            };
            let at = shared
                .entry((parts, index))
                .or_insert((items.as_ptr(), items.len()));
            assert_eq!(
                *at,
                (items.as_ptr(), items.len()),
                "subscription {n}, frame {index}"
            );
            own_bytes += head.len() + tail.len();
            wire_bytes += out.len();
            let frame: Value = serde_json::from_str(&out.into_text()).unwrap();
            assert_eq!(frame["subId"], format!("s{n}"));
            ids.extend(inbox_ids(&frame));
            if !parts || frame["part"]["last"] == true {
                assert_eq!(parts, frame.get("part").is_some(), "{n}");
                break;
            }
        }
        let expected: Vec<String> = (0..200).map(|n| format!("h{n}")).collect();
        assert_eq!(ids, expected, "subscription {n}");
    }
    assert_eq!(
        wires.built.load(Ordering::SeqCst),
        1,
        "the list is serialized once"
    );
    assert!(
        shared.len() > 3,
        "the parts subscriptions got parts: {}",
        shared.len()
    );
    let held = shared.values().map(|(_, bytes)| bytes).sum::<usize>() + own_bytes;
    assert!(wire_bytes >= SUBSCRIPTIONS * list_bytes);
    assert!(
        held <= 2 * list_bytes + 64 * 1024,
        "{held} bytes held for {SUBSCRIPTIONS} subscriptions to a {list_bytes}-byte list"
    );
    for task in tasks {
        task.abort();
    }
}

/// Until this router's connections have queued more than `bytes` in all; then that total.
async fn queued_past(pause: &WriterPause, bytes: u64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let queued = pause.queued();
        if queued > bytes {
            return queued;
        }
        assert!(Instant::now() < deadline, "nothing was queued");
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// With the socket writer held, `subscribe` (its subId "s") queues frames, then the same
/// frame replaces it and the new subscription queues its own; the writer resumes. The frames
/// of "s" up to the answer of a command sent after that.
async fn frames_of_a_replaced_subscription(
    ws: &mut Socket,
    pause: &WriterPause,
    subscribe: Value,
) -> Vec<Value> {
    pause.hold(true);
    let before = pause.queued();
    write(ws, subscribe.clone()).await;
    let first = queued_past(pause, before).await;
    write(ws, subscribe).await;
    queued_past(pause, first).await;
    pause.hold(false);
    write(
        ws,
        json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut frames = Vec::new();
    loop {
        let v = read_by(ws, deadline, || format!("no answer after {frames:?}")).await;
        if v["type"] == "command_result" && v["reqId"] == "q" {
            return frames;
        }
        if v["subId"] == "s" {
            frames.push(v);
        }
    }
}

fn types(frames: &[Value]) -> Vec<&str> {
    frames.iter().map(|f| f["type"].as_str().unwrap()).collect()
}

/// The frames of subscription "in" up to the answer of a command sent now.
async fn frames_of_in_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["subId"] == "in" {
            frames.push(v);
        }
    }
}

/// C5-30: a failed inbox read is one store_error for the subscription, which stays open; a
/// failure that changes kind in the same episode sends nothing more; the next list read goes
/// out; a later failure is a new episode with its own store_error.
#[tokio::test]
async fn an_unreadable_inbox_is_one_store_error_and_the_subscription_stays_open() {
    use crate::bot::decisions::InboxError;
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);

    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
    let failed = read(&mut ws).await;
    assert_eq!(
        (&failed["type"], &failed["subId"], &failed["code"]),
        (&json!("error"), &json!("in"), &json!("store_error")),
        "{failed}"
    );
    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Fold)));
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert!(
        frames_of_in_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
    let frames = frames_of_in_before_a_command(&mut ws, "q2").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d2"]);

    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
    let frames = frames_of_in_before_a_command(&mut ws, "q3").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["code"], "store_error");
}

/// C5-31: the threads a list leaves out ride on every whole list; absent when every thread
/// was read.
#[tokio::test]
async fn inbox_unreadable_rides_on_the_whole_list_and_is_absent_when_every_thread_reads() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(read(&mut ws).await.get("unreadable").is_none());
    let damaged =
        crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("b"), ThreadId::new("a")]);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
            items: vec![decision("d1", "")],
            unreadable: damaged,
        })));
    let frame = read(&mut ws).await;
    assert_eq!(inbox_ids(&frame), ["d1"]);
    assert_eq!(
        frame["unreadable"],
        json!({"threadIds":["a","b"],"total":2})
    );
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let frame = read(&mut ws).await;
    assert_eq!(inbox_ids(&frame), ["d1"]);
    assert!(frame.get("unreadable").is_none(), "{frame}");
}

/// C5-31 with C5-20: a split snapshot carries unreadable on its last part only.
#[tokio::test]
async fn inbox_unreadable_rides_only_on_the_last_part() {
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    read_by(&mut ws, phase, || "no first list".into()).await;
    let pad = "x".repeat(16 * 1024);
    let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
            items,
            unreadable: crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("a")]),
        })));
    let phase = tokio::time::Instant::now() + PHASE;
    let mut parts = Vec::new();
    loop {
        let frame = read_by(&mut ws, phase, || "the snapshot did not finish".into()).await;
        let last = frame["part"]["last"].as_bool().expect("a part");
        parts.push(frame);
        if last {
            break;
        }
    }
    assert!(parts.len() > 1, "split into parts");
    let (last, rest) = parts.split_last().unwrap();
    assert_eq!(last["unreadable"], json!({"threadIds":["a"],"total":1}));
    assert!(rest.iter().all(|p| p.get("unreadable").is_none()));
}

/// C5-30 (lane F clears its "couldn't refresh" state on it): after a failure, the list read
/// next is sent even when it equals the one sent before the failure.
#[tokio::test]
async fn a_recovered_list_equal_to_the_last_one_is_sent_again() {
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert_eq!(read(&mut ws).await["code"], "store_error");
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d1"]);
}

/// The same for a list sent in parts: the recovered list goes out again whole, as a new
/// snapshot.
#[tokio::test]
async fn a_recovered_split_list_equal_to_the_last_one_is_sent_again_as_a_new_snapshot() {
    use crate::core::inbox_feed::InboxReadFailed;
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let pad = "x".repeat(16 * 1024);
    let list: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(list.clone().into())));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    async fn snapshot(ws: &mut Socket) -> (String, Vec<String>) {
        let phase = tokio::time::Instant::now() + PHASE;
        let mut ids = Vec::new();
        loop {
            let frame = read_by(ws, phase, || "the snapshot did not finish".into()).await;
            let id = frame["part"]["snapshotId"]
                .as_str()
                .expect("a part")
                .to_owned();
            ids.extend(inbox_ids(&frame));
            if frame["part"]["last"] == true {
                return (id, ids);
            }
        }
    }
    let (first, ids) = snapshot(&mut ws).await;
    assert_eq!(ids.len(), 200);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert_eq!(read(&mut ws).await["code"], "store_error");
    let _ = host.inbox.send_replace(Ok(Arc::new(list.into())));
    let (again, ids_again) = snapshot(&mut ws).await;
    assert_ne!(first, again, "a new snapshot");
    assert_eq!(ids_again, ids);
}

/// A snapshot's wire form lives only while a subscription holds it: once the subscription
/// has moved on to a newer list, and once it has ended, the earlier wire is freed without
/// waiting for another lookup.
#[tokio::test]
async fn a_snapshots_wire_is_freed_once_no_subscription_holds_it() {
    let a: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("a", "")].into());
    let (feed, _) = tokio::sync::watch::channel(Ok(a.clone()));
    let wires = Arc::new(InboxWires::default());
    let (raw, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw, 1 << 20).for_subscription();
    let task = tokio::spawn(inbox(
        feed.subscribe(),
        tx,
        "in".into(),
        false,
        wires.clone(),
    ));
    let next = |rx: &mut mpsc::UnboundedReceiver<Outgoing>| {
        let frame = rx.try_recv().map(|out| out.into_text());
        frame.ok()
    };
    async fn freed(wire: &std::sync::Weak<InboxWireCell>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while wire.strong_count() > 0 {
            assert!(Instant::now() < deadline, "the wire was kept");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while next(&mut rx).is_none() {
        assert!(Instant::now() < deadline, "no first list");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let wire_a = Arc::downgrade(&wires.wire(&a).expect("a's wire"));
    drop(a);
    let b: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("b", "")].into());
    let _ = feed.send_replace(Ok(b.clone()));
    freed(&wire_a).await;
    let wire_b = Arc::downgrade(&wires.wire(&b).expect("b's wire"));
    task.abort();
    let _ = task.await;
    freed(&wire_b).await;
}

/// A client that subscribes while the inbox cannot be read gets store_error, never an empty
/// list, then the list once it is read.
#[tokio::test]
async fn a_subscriber_during_a_failure_gets_store_error_then_the_list() {
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
    assert_eq!(types(&frames), ["error"], "{frames:?}");
    assert_eq!(frames[0]["code"], "store_error");
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
}

/// A replaced inbox subscription's queued list is never written: one list for "s".
#[tokio::test]
async fn a_replaced_inbox_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_inbox","subId":"s"}),
    )
    .await;
    assert_eq!(types(&frames), ["inbox"], "{frames:?}");
}

/// A replaced cards subscription's queued answer is never written: one answer for "s".
#[tokio::test]
async fn a_replaced_cards_subscription_sends_nothing_it_had_queued() {
    let (_dir, _host, url, pause) = setup_paused().await;
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_cards","subId":"s"}),
    )
    .await;
    assert_eq!(
        types(&frames),
        ["card_changed", "cards_caught_up"],
        "{frames:?}"
    );
}

/// A replaced attention subscription's queued page is never written: one page for "s".
#[tokio::test]
async fn a_replaced_attention_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_attention","subId":"s"}),
    )
    .await;
    assert_eq!(types(&frames), ["attention"], "{frames:?}");
    assert_eq!(sequences(&frames[0]), [1, 2, 3]);
}

/// A replaced thread subscription's queued frames are never written: the frames of "s" are
/// one subscription's, its opening frame once.
#[tokio::test]
async fn a_replaced_thread_subscription_sends_nothing_it_had_queued() {
    let (_dir, _host, url, pause) = setup_paused().await;
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let opening = frames.first().expect("the subscription's frames")["type"].clone();
    let openings = frames.iter().filter(|f| f["type"] == opening).count();
    assert_eq!(openings, 1, "{:?}", types(&frames));
}

/// Until a held writer counts more than `frames` on its terminal and workspace channels.
async fn side_past(pause: &WriterPause, frames: usize) -> usize {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let held = pause.side();
        if held > frames {
            return held;
        }
        assert!(Instant::now() < deadline, "nothing was held");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// The frames of "s" until `done` says every barrier frame arrived. Each outgoing channel
/// keeps its own order but the writer interleaves them, so a test sends one barrier through
/// each channel whose frames it checks.
async fn frames_of_s_until(ws: &mut Socket, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut frames = Vec::new();
    loop {
        let v = read_by(ws, deadline, || format!("no barrier after {frames:?}")).await;
        let last = done(&v);
        if v["subId"] == "s" {
            frames.push(v);
        }
        if last {
            return frames;
        }
    }
}

/// A replaced terminal subscription's queued output (on the connection's terminal channel) is
/// never written: the terminal's first screen reaches "s" once, from the new subscription.
#[cfg(unix)]
#[tokio::test]
async fn a_replaced_terminal_subscription_sends_nothing_it_had_queued() {
    use crate::terminal::fake_core::{FakeCore, record};
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(Some(terminals), Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "o1"
    })
    .await;
    let id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let subscribe =
        json!({"type":"subscribe_terminal","subId":"s","terminalId":id,"cols":80,"rows":24});
    pause.hold(true);
    write(&mut ws, subscribe.clone()).await;
    let first = side_past(&pause, 0).await;
    write(&mut ws, subscribe).await;
    side_past(&pause, first).await;
    pause.hold(false);
    // The barrier on the terminal channel: a third view, subscribed after both, whose first
    // screen comes after everything the two had queued.
    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"z","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut barrier = String::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["subId"] == "z" && v["type"] == "terminal_output" {
            barrier.push_str(v["data"].as_str().unwrap());
        }
        barrier.contains("PAINT")
    })
    .await;
    let shown: String = frames
        .iter()
        .filter(|f| f["type"] == "terminal_output")
        .map(|f| f["data"].as_str().unwrap())
        .collect();
    assert_eq!(shown.matches("PAINT").count(), 1, "{frames:?}");
}

/// A workspace subscription whose subId a cards subscription takes over (another feed):
/// the workspace frame it had queued (on the connection's workspace channel) is never
/// written, and "s" gets the cards answer alone.
#[tokio::test]
async fn a_workspace_subscription_taken_over_by_another_feed_sends_nothing_it_had_queued() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    let cwd = cwd.to_str().unwrap().to_owned();
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    pause.hold(true);
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
    )
    .await;
    side_past(&pause, 0).await;
    let before = pause.queued();
    write(&mut ws, json!({"type":"subscribe_cards","subId":"s"})).await;
    queued_past(&pause, before).await;
    pause.hold(false);
    // One barrier per channel: a command answer on the main queue (after the cards answer),
    // and a terminal command's answer on the terminal/workspace channel (this host has no
    // terminals, so it is refused there, after the workspace frame).
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
    )
    .await;
    write(
        &mut ws,
        json!({"type":"terminal_list","reqId":"b","clientRequestId":"b","threadId":"t"}),
    )
    .await;
    let mut answered = HashSet::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["type"] == "command_result" {
            answered.insert(v["reqId"].as_str().unwrap_or_default().to_owned());
        }
        answered.contains("q") && answered.contains("b")
    })
    .await;
    assert_eq!(
        types(&frames),
        ["card_changed", "cards_caught_up"],
        "{frames:?}"
    );
}

/// A repeated subscribe_workspace with the same subId is the same subscription with a new
/// folder set (contract: "Sending it again with the same subId replaces the set"), and the host
/// confirms only the folders new to the set. So the frames it queued for the first set are
/// still owed: the client gets the first set's confirmation, then the added folder's.
#[tokio::test]
async fn a_repeated_workspace_subscribe_keeps_the_frames_it_owes() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("x")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    pause.hold(true);
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
    )
    .await;
    let first = side_past(&pause, 0).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":["","x"]}),
    )
    .await;
    side_past(&pause, first).await;
    pause.hold(false);
    let mut confirmed: Vec<Value> = Vec::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["subId"] == "s" && v["type"] == "workspace_watching" {
            confirmed.push(v["directories"].clone());
        }
        confirmed.len() == 2
    })
    .await;
    assert_eq!(confirmed, [json!([""]), json!(["x"])], "{frames:?}");
}

/// An unsubscribed subscription's queued frames are never written either.
#[tokio::test]
async fn an_unsubscribed_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    pause.hold(true);
    let before = pause.queued();
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"s"})).await;
    let subscribed = queued_past(&pause, before).await;
    write(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
    // The unsubscribe is read while the writer is held: a command's answer is queued after it.
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"q0","clientRequestId":"q0","threadId":"t"}),
    )
    .await;
    queued_past(&pause, subscribed).await;
    pause.hold(false);
    let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
    assert!(frames.is_empty(), "{frames:?}");
}

/// [InboxWires] keeps a snapshot's wire only while something holds the snapshot.
#[test]
fn an_inbox_wire_is_released_with_its_snapshot() {
    let wires = InboxWires::default();
    let first: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d1", "")].into());
    let wire = wires.wire(&first).expect("a wire");
    assert!(Arc::ptr_eq(
        &wire,
        &wires.wire(&first).expect("the same wire")
    ));
    drop(first);
    let second: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d2", "")].into());
    wires.wire(&second).expect("a wire");
    assert_eq!(
        wires.wires.lock().unwrap().len(),
        1,
        "the first snapshot's entry is gone"
    );
    assert_eq!(wires.built.load(Ordering::SeqCst), 2);
}

thread_local! {
    /// Over-cap warnings [over_cap_refusal] logged on this thread: the check of "it was
    /// logged" that does not depend on tracing's callsite interest cache.
    pub(super) static OVER_CAP_WARNINGS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Warnings logged on this thread while the guard lives (a tokio test runs the host's tasks
/// on its own thread).
///
/// tracing-core caches each callsite's interest process-wide. While one dispatcher is
/// registered it takes a shortcut: a callsite first hit on another thread (another test, no
/// subscriber there) asks only that thread's default, caches `never`, and this capture then
/// never sees the event (tracing-core 0.1.36 `callsite.rs`, `Dispatchers::rebuilder` /
/// `has_just_one`). [interest_keeper] keeps two more dispatchers registered, so every
/// rebuild asks all live dispatchers, this capture included.
#[derive(Clone, Default)]
struct WarnLog(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for WarnLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl WarnLog {
    fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        interest_keeper();
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// Dispatchers registered for the whole test process and enabled for nothing (see [WarnLog]):
/// with them tracing-core never takes its one-dispatcher shortcut, also between two captures
/// (`goat2_host_testkit::keep_tracing_callsites_live`, shared with the other crates' captures).
fn interest_keeper() {
    goat2_host_testkit::keep_tracing_callsites_live();
}

/// The over-cap warning of a command answer (reqId "big") reaches the capture with its type,
/// size and ids, never its content; asserted on this thread's counter first.
fn assert_an_over_cap_answer_is_logged_without_its_content(log: &WarnLog) {
    let warnings = OVER_CAP_WARNINGS.with(std::cell::Cell::get);
    let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
    let id_bytes = bytes - stop_answer_overhead("big");
    let value = CommandValue {
        thread_id: Some(ThreadId::new(format!(
            "{ANSWER_MARK}{}",
            "x".repeat(id_bytes - ANSWER_MARK.len())
        ))),
        ..Default::default()
    };
    let text = serde_json::to_string(&HostFrame::command_ok("big", value)).unwrap();
    assert_eq!(text.len(), bytes);
    let sent: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
    assert_eq!(sent["error"]["reason"], "payload_too_large", "{sent}");
    assert_eq!(
        OVER_CAP_WARNINGS.with(std::cell::Cell::get),
        warnings + 1,
        "the refusal logs one warning"
    );
    let log = log.text();
    assert!(
        log.contains("frame_type=command_result")
            && log.contains(&format!("bytes={bytes}"))
            && log.contains("req_id=Some(\"big\")"),
        "{log}"
    );
    assert!(
        !log.contains(ANSWER_MARK) && !log.contains("xxxxxxxx"),
        "the log holds frame content: {}",
        &log[..log.len().min(500)]
    );
}

#[test]
fn subagent_detail_frame_at_and_over_the_backstop() {
    let fixture = include_str!(
        "../../../goat2-contracts/tests/fixtures/host_frame/command_result_subagent_activity.json"
    );
    let mut frame: HostFrame = serde_json::from_str(fixture).unwrap();
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let item = value.turn_item.as_mut().unwrap();
    let goat2_contracts::TurnItemBody::Subagent {
        prompt, progress, ..
    } = &mut item.body
    else {
        panic!()
    };
    *prompt = String::new();
    *progress = Some(String::new());
    let base = serde_json::to_string(&frame).unwrap().len();
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let goat2_contracts::TurnItemBody::Subagent { prompt, .. } =
        &mut value.turn_item.as_mut().unwrap().body
    else {
        panic!()
    };
    *prompt = "x".repeat(limits::HOST_FRAME_MAX_BYTES - base);
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
    assert_eq!(within_frame_cap(text.clone()), text);
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let goat2_contracts::TurnItemBody::Subagent { progress, .. } =
        &mut value.turn_item.as_mut().unwrap().body
    else {
        panic!()
    };
    progress.as_mut().unwrap().push('x');
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES + 1);
    let refused: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
    assert_eq!(refused["error"]["reason"], "payload_too_large");
    assert!(refused.get("value").is_none());
}

/// The fixed refusal of a subscription's frame over the host frame cap (C5-28).
fn over_cap_error(sub: &str) -> Value {
    json!({"type":"error","subId":sub,"code":"payload_too_large","message":FRAME_TOO_LARGE})
}

/// Bytes of a stop_thread answer to `req` around its thread id (the fake host's
/// [Fake::answer_bytes] sets the id's length).
fn stop_answer_overhead(req: &str) -> usize {
    let value = CommandValue {
        thread_id: Some(ThreadId::new("")),
        ..Default::default()
    };
    serde_json::to_string(&HostFrame::command_ok(req, value))
        .unwrap()
        .len()
}

/// Frames for `sub` until the answer to a stop_thread sent now, after giving the host time to
/// send anything it would.
async fn frames_for_before_a_command(ws: &mut Socket, sub: &str, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["subId"] == sub {
            frames.push(v);
        }
    }
}

/// C5-28 rules 2 and 3: a subscription frame over the host frame cap (here one card) is never
/// sent, cut or whole; the subscription gets payload_too_large for its subId and its next
/// frame goes out. Default options: the queue cap equals the frame cap, so the refusal must
/// come before the queue's overflow drop, and the over-cap update is not in the store, so a
/// recovery from the cursor would never tell the client (review r1 P1).
#[tokio::test]
async fn a_subscription_frame_over_the_cap_is_refused_and_the_subscription_goes_on() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    read_until(&mut ws, |v| v["type"] == "cards_caught_up").await;
    let mut huge = retitle(&host, "t", "first");
    huge.title = "x".repeat(limits::HOST_FRAME_MAX_BYTES);
    host.cards
        .send(CardUpdate::Changed(Arc::new(huge)))
        .unwrap();
    let wanted = |v: &Value| v["type"] == "error" || v["type"] == "card_changed";
    assert_eq!(read_until_slow(&mut ws, wanted).await, over_cap_error("c"));
    let next = retitle(&host, "t", "second");
    host.cards
        .send(CardUpdate::Changed(Arc::new(next)))
        .unwrap();
    let frame = read_until_slow(&mut ws, wanted).await;
    assert_eq!(
        (&frame["type"], &frame["subId"], &frame["card"]["title"]),
        (&json!("card_changed"), &json!("c"), &json!("second"))
    );
}

/// C5-28: a command answer over the cap becomes command_result resource_exhausted /
/// payload_too_large for the same reqId, and the connection goes on.
#[tokio::test]
async fn a_command_answer_over_the_cap_gets_payload_too_large() {
    let (_dir, host, url) = setup().await;
    let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
    host.answer_bytes.store(
        bytes - stop_answer_overhead("big"),
        std::sync::atomic::Ordering::SeqCst,
    );
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"big","clientRequestId":"big","threadId":"t"}),
    )
    .await;
    assert_eq!(
        read_until_slow(&mut ws, |v| v["reqId"] == "big").await,
        json!({"type":"command_result","reqId":"big","ok":false,"error":{
            "code":"resource_exhausted","reason":"payload_too_large",
            "message":ANSWER_TOO_LARGE,"retryable":false}})
    );
    host.answer_bytes
        .store(0, std::sync::atomic::Ordering::SeqCst);
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"small","clientRequestId":"small","threadId":"t"}),
    )
    .await;
    let small = read_until(&mut ws, |v| v["reqId"] == "small").await;
    assert_eq!(small["ok"], true, "{small}");
}

/// C5-28: the refusal's warning names the frame type, its size and its ids, never the
/// content. A direct call on this thread, so the capture does not depend on which task logs.
#[test]
fn an_over_cap_frame_is_logged_without_its_content() {
    let (log, _guard) = WarnLog::capture();
    assert_an_over_cap_answer_is_logged_without_its_content(&log);
}

/// The flake behind the test above (lane G, goat2 03e13d051347): the capture is the only
/// dispatcher and another thread, with no subscriber, hits the warning's callsite first.
/// Without [interest_keeper] tracing caches `never` for it and the capture stays empty.
/// Deterministic only in a process where nothing hit the callsite yet:
/// `cargo test -p goat2-host --lib -- --exact ws::tests::the_over_cap_warning_is_captured_after_another_thread_registers_it`.
#[test]
fn the_over_cap_warning_is_captured_after_another_thread_registers_it() {
    let (log, _guard) = WarnLog::capture();
    std::thread::spawn(|| {
        over_cap_refusal(Some("command_result"), 0, None, Some("elsewhere".into()));
    })
    .join()
    .unwrap();
    assert_an_over_cap_answer_is_logged_without_its_content(&log);
}

/// C5-28: a frame exactly at the cap goes out whole.
#[tokio::test]
async fn a_frame_exactly_at_the_cap_goes_out() {
    let (_dir, host, url) = setup().await;
    let id_bytes = limits::HOST_FRAME_MAX_BYTES - stop_answer_overhead("at");
    host.answer_bytes
        .store(id_bytes, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"at","clientRequestId":"at","threadId":"t"}),
    )
    .await;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the answer within 10 s")
            .unwrap()
            .unwrap();
        let text = msg.to_text().unwrap();
        let v: Value = serde_json::from_str(text).unwrap();
        if v["reqId"] == "at" {
            assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
            assert_eq!(v["ok"], true);
            assert_eq!(v["value"]["threadId"].as_str().unwrap().len(), id_bytes);
            break;
        }
    }
}

/// C5-28: a request answered by its own frame (read_page's page) whose first line alone is
/// over the cap is never cut: the request gets an error with its reqId (payload_too_large),
/// which settles the client's waiter, and the connection goes on.
#[tokio::test]
async fn a_read_page_answer_over_the_cap_is_an_error_with_its_req_id() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let mut line = host.store.read_after(&id, 0).unwrap().remove(0);
    line.event = LogEvent::ThreadChanged(Box::new(ThreadChanged {
        title: Some("x".repeat(limits::HOST_FRAME_MAX_BYTES)),
        ..Default::default()
    }));
    *host.store_override.lock().unwrap() = Some(Arc::new(Racing {
        inner: host.store.clone(),
        trigger: u64::MAX,
        then: std::sync::Mutex::new(None),
        epochs: std::sync::Mutex::new(Vec::new()),
        page: std::sync::Mutex::new(Some((vec![line], false))),
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":100,"limit":10}),
    )
    .await;
    assert_eq!(
        read_until_slow(&mut ws, |v| v["reqId"] == "p").await,
        json!({"type":"error","reqId":"p","code":"payload_too_large","message":ANSWER_TOO_LARGE})
    );
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p2","threadId":"t","before":100,"limit":10}),
    )
    .await;
    let page = read_until(&mut ws, |v| v["reqId"] == "p2").await;
    assert_eq!(page["type"], "page", "{page}");
    assert_eq!(page["lines"].as_array().unwrap().len(), 1, "{page}");
}

/// C5-28 rule 4 with C5-20: an inbox part over the cap is never sent and never skipped. The
/// parts before it go out, then the payload_too_large error for the subId, then nothing more
/// on that subId: its task has ended (it holds no inbox receiver any more), so no later part
/// and no later list can come; a new subscription gets the list.
#[tokio::test]
async fn an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    let pad = "q".repeat(limits::HOST_FRAME_MAX_BYTES);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![
            decision("before", "a"),
            decision("over_cap", &pad),
            decision("after", "b"),
        ]
        .into(),
    )));
    let part0 = read_until_slow(&mut ws, |v| v["subId"] == "in").await;
    assert_eq!(part0["type"], "inbox", "{part0}");
    assert_eq!(part0["part"]["index"], 0, "{part0}");
    assert_eq!(part0["part"]["last"], false, "{part0}");
    assert_eq!(inbox_ids(&part0), ["before"]);
    assert_eq!(
        read_until_slow(&mut ws, |v| v["subId"] == "in").await,
        over_cap_error("in")
    );
    // The subscription's task ended: it dropped its receiver (bounded wait, 10 s).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while host.inbox.receiver_count() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the inbox subscription still runs after its refusal"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("later", "")].into())));
    let rest = frames_for_before_a_command(&mut ws, "in", "q").await;
    assert!(rest.is_empty(), "frames after the refusal: {rest:?}");
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in2","acceptParts":true}),
    )
    .await;
    let again = read_until(&mut ws, |v| v["subId"] == "in2").await;
    assert_eq!(inbox_ids(&again), ["later"]);
}

fn attention_event(sequence: u64, pad: &str) -> goat2_contracts::ChannelAttentionEvent {
    goat2_contracts::ChannelAttentionEvent {
        bot_id: "bot".into(),
        thread_id: ThreadId::from("t"),
        request_id: None,
        request: None,
        event_id: format!("t:1:finished:{sequence}"),
        sequence,
        kind: goat2_contracts::ChannelAttentionKind::Finished,
        generation: 1,
        occurred_at: "2026-11-30T00:00:00Z".into(),
        bot_name: format!("GOAT{pad}"),
    }
}

/// Adds events `from..=to` to the fake's attention log and wakes the feed.
fn add_attention(host: &Fake, from: u64, to: u64, pad: &str) {
    let mut events = host.attention.lock().unwrap();
    events.extend((from..=to).map(|s| attention_event(s, pad)));
    host.attention_seq.send_replace(to);
}

fn sequences(frame: &Value) -> Vec<u64> {
    frame["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["sequence"].as_u64().unwrap())
        .collect()
}

/// Attention frames until the answer to a stop_thread sent now (after giving the feed time
/// to send what it would).
async fn attention_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["type"] == "attention" || v["subId"] == "att" {
            frames.push(v);
        }
    }
}

/// subscribe_attention (docs/structure/71 I-2): every stored event in pages, oldest first; from
/// afterSequence when given; then each new event once; nothing for a wake without new
/// events; a second subscribe with the same subId replaces the first; nothing after
/// unsubscribe.
#[tokio::test]
async fn attention_pages_then_live_events_without_repeats() {
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1, 120, "");
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let pages: Vec<Vec<u64>> = [
        read(&mut ws).await,
        read(&mut ws).await,
        read(&mut ws).await,
    ]
    .iter()
    .inspect(|f| {
        assert_eq!(
            (&f["type"], &f["subId"]),
            (&json!("attention"), &json!("att"))
        )
    })
    .map(sequences)
    .collect();
    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [50, 50, 20]);
    assert_eq!(pages.concat(), (1..=120).collect::<Vec<u64>>());
    assert!(
        attention_frames_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    add_attention(&host, 121, 121, "");
    assert_eq!(sequences(&read(&mut ws).await), [121]);
    // A wake with nothing new sends nothing.
    host.attention_seq.send_replace(121);
    assert!(
        attention_frames_before_a_command(&mut ws, "q2")
            .await
            .is_empty()
    );

    // From afterSequence, on a second subscription id.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"att2","afterSequence":110}),
    )
    .await;
    let from = read(&mut ws).await;
    assert_eq!(from["subId"], "att2");
    assert_eq!(sequences(&from), (111..=121).collect::<Vec<u64>>());
    write(&mut ws, json!({"type":"unsubscribe","subId":"att2"})).await;

    // Replacing "att" (after 121): the old one ends, the new one sends each event once.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"att","afterSequence":121}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    add_attention(&host, 122, 122, "");
    let frames = attention_frames_before_a_command(&mut ws, "q3").await;
    assert_eq!(
        frames.iter().map(sequences).collect::<Vec<_>>(),
        [vec![122]]
    );

    write(&mut ws, json!({"type":"unsubscribe","subId":"att"})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    add_attention(&host, 123, 123, "");
    assert!(
        attention_frames_before_a_command(&mut ws, "q4")
            .await
            .is_empty()
    );
}

/// A client that stops reading while 2,000 events (about 1 KB each) are written: the feed
/// stops reading pages once the queue is half full (no backlog), and once the client reads
/// again it gets every event exactly once, in order, resuming after the last one it was sent.
#[tokio::test]
async fn a_slow_attention_client_catches_up_without_gaps_or_repeats() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let pad = "x".repeat(1000);
    const EVENTS: u64 = 2000;
    for s in (1..=EVENTS).step_by(10) {
        add_attention(&host, s, s + 9, &pad);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let served = host
        .attention_served
        .load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        served < EVENTS / 2,
        "events up to {served} of {EVENTS} were read for a client that does not read"
    );
    let mut seen = Vec::new();
    while seen.last() != Some(&EVENTS) {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the feed never caught up")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if frame["type"] == "attention" {
            seen.extend(sequences(&frame));
        }
    }
    assert_eq!(seen, (1..=EVENTS).collect::<Vec<u64>>());
}

/// Attention review r1 P2: a page read that fails (a panic in the store read) ends the
/// subscription with a store_error for its subId instead of leaving it silent; the
/// connection goes on.
#[tokio::test]
async fn a_failed_attention_read_ends_the_subscription_with_an_error() {
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    assert_eq!(sequences(&read(&mut ws).await), [1, 2, 3]);
    host.attention_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 4, 4, "");
    let err = read(&mut ws).await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["subId"], "att", "{err}");
    assert_eq!(err["code"], "store_error", "{err}");
    host.attention_fails
        .store(false, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 5, 5, "");
    assert!(
        attention_frames_before_a_command(&mut ws, "q")
            .await
            .is_empty()
    );
}

/// C5-22: events the host pruned before a subscription got them arrive as `gap {from, to}`
/// on the next frame, measured from the client's position (its afterSequence, 0 included, or
/// the last sent event): once for a live subscription that fell behind, for a cursor below
/// the retention floor, and with no events when every later event aged out; never without a
/// position, never when nothing was lost.
#[tokio::test]
async fn attention_gaps_report_pruned_events() {
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    // No afterSequence: every kept event, no gap.
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let first = read(&mut ws).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![1, 2, 3], None));
    // Nothing pruned: contiguous events, no gap.
    add_attention(&host, 4, 4, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![4], None));
    // 5..=9 pruned (retention drops the oldest first, so 1..=9 go) before this live
    // subscription got them: exactly one gap, then the kept events, then contiguous events
    // without a gap.
    add_attention(&host, 5, 12, "");
    host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
    host.attention_lost.lock().unwrap().push((1, 9));
    host.attention_seq.send_replace(12);
    let frames = attention_frames_before_a_command(&mut ws, "q1").await;
    let gaps: Vec<_> = frames.iter().filter_map(gap_of).collect();
    assert_eq!(gaps, [(5, 9)], "{frames:?}");
    let sent: Vec<u64> = frames.iter().flat_map(sequences).collect();
    assert_eq!(sent, [10, 11, 12]);
    add_attention(&host, 13, 13, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![13], None));
    // Sequences skipped without pruning (a block lost to a failed append or a restart: 14
    // and 15 were never events) are no gap: the store's oldest kept is the measure.
    add_attention(&host, 16, 16, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![16], None));
    // An explicit cursor below the retention floor (0 included) gets a gap to the oldest kept.
    host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
    for (sub, after) in [("two", 2u64), ("zero", 0)] {
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":sub,"afterSequence":after}),
        )
        .await;
        let frame = read(&mut ws).await;
        assert_eq!(frame["subId"], sub);
        assert_eq!(
            (sequences(&frame), gap_of(&frame)),
            (vec![10, 11, 12, 13, 16], Some((after + 1, 9)))
        );
    }
    // Every event after the cursor aged out: a gap with no events (up to the newest sequence
    // ever handed out), and nothing more until a new event.
    host.attention.lock().unwrap().clear();
    host.attention_lost.lock().unwrap().push((10, 16));
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"aged","afterSequence":12}),
    )
    .await;
    let aged = read(&mut ws).await;
    assert_eq!(aged["subId"], "aged");
    assert_eq!((sequences(&aged), gap_of(&aged)), (vec![], Some((13, 16))));
    // Without a cursor an emptied store sends nothing at all.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"none"}),
    )
    .await;
    let quiet = attention_frames_before_a_command(&mut ws, "q2").await;
    assert!(
        !quiet
            .iter()
            .any(|f| f["subId"] == "none" || f["subId"] == "aged"),
        "{quiet:?}"
    );
}

/// C5-20: a snapshot in parts is never abandoned: a list published while one is on its way
/// comes after that snapshot's last part, with no other inbox frame of the subscription in
/// between. One deadline per phase (no per-frame timeout).
#[tokio::test]
async fn an_inbox_snapshot_in_parts_is_finished_before_the_next_list() {
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    let first = read_by(&mut ws, phase, || "no first list".into()).await;
    assert!(inbox_ids(&first).is_empty());
    let pad = "x".repeat(16 * 1024);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        (0..300)
            .map(|n| decision(&format!("a{n:03}"), &pad))
            .collect::<Vec<_>>()
            .into(),
    )));
    let phase = tokio::time::Instant::now() + PHASE;
    let part0 = read_by(&mut ws, phase, || "no first part".into()).await;
    assert_eq!(part0["part"]["index"], 0, "{}", part0["part"]);
    assert_eq!(part0["part"]["last"], false);
    let snapshot = part0["part"]["snapshotId"].clone();
    // B is published while A's other parts are on their way.
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("b", "")].into())));
    let mut a_ids = inbox_ids(&part0);
    let mut next = 1;
    loop {
        let frame = read_by(&mut ws, phase, || "A never finished".into()).await;
        assert_eq!(frame["type"], "inbox", "{frame}");
        assert_eq!(frame["part"]["snapshotId"], snapshot, "A was interrupted");
        assert_eq!(frame["part"]["index"], next, "A's parts out of order");
        a_ids.extend(inbox_ids(&frame));
        next += 1;
        if frame["part"]["last"] == true {
            break;
        }
    }
    assert_eq!(a_ids.len(), 300);
    let b = read_by(&mut ws, phase, || "B never came".into()).await;
    assert_eq!(b["type"], "inbox", "{b}");
    assert_ne!(b["part"]["snapshotId"], snapshot);
    assert_eq!(inbox_ids(&b), ["b"]);
}

/// Lane E decision on C5-22: a gap covers only lost events (removed by retention or dropped
/// from the store's queue), never numbers a lost reservation block skipped. A client at 1
/// whose event 1 aged out while a restart skipped 2..=128 gets no gap, then event 129; a
/// client at 1 whose event 2 was dropped from the queue gets gap {2, 2}, then event 3.
#[tokio::test]
async fn attention_gaps_follow_lost_events_not_skipped_numbers() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1, 1, "");
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"skip"}),
    )
    .await;
    assert_eq!(sequences(&read(&mut ws).await), [1]);
    // A restart skipped 2..=128 (never events); event 1 aged out; 129 is kept.
    host.attention.lock().unwrap().clear();
    host.attention_lost.lock().unwrap().push((1, 1));
    add_attention(&host, 129, 129, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![129], None));

    let (_dir2, host2, url2) = setup().await;
    add_attention(&host2, 1, 3, "");
    // Event 2 was dropped from the store's queue.
    host2.attention.lock().unwrap().retain(|e| e.sequence != 2);
    host2.attention_lost.lock().unwrap().push((2, 2));
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"drop","afterSequence":1}),
    )
    .await;
    let frame = read(&mut ws2).await;
    assert_eq!((sequences(&frame), gap_of(&frame)), (vec![3], Some((2, 2))));
}

/// Review r1 (C5-22): a loss inside what would be one page is reported where it is (the page
/// stops before it: events 1, then gap {2, 2} with 3), and a drop after skipped numbers is a
/// gap only for the dropped number (1, then 129 with no gap for the skipped 2..=128, then gap
/// {130, 130} with 131).
#[tokio::test]
async fn attention_gaps_sit_where_events_were_lost() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1, 3, "");
    host.attention.lock().unwrap().retain(|e| e.sequence != 2);
    host.attention_lost.lock().unwrap().push((2, 2));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"in","afterSequence":0}),
    )
    .await;
    let first = read(&mut ws).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![1], None));
    let second = read(&mut ws).await;
    assert_eq!(
        (sequences(&second), gap_of(&second)),
        (vec![3], Some((2, 2)))
    );

    let (_dir2, host2, url2) = setup().await;
    add_attention(&host2, 1, 1, "");
    add_attention(&host2, 129, 131, "");
    host2
        .attention
        .lock()
        .unwrap()
        .retain(|e| e.sequence != 130);
    host2.attention_lost.lock().unwrap().push((130, 130));
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"skip","afterSequence":1}),
    )
    .await;
    let first = read(&mut ws2).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![129], None));
    let second = read(&mut ws2).await;
    assert_eq!(
        (sequences(&second), gap_of(&second)),
        (vec![131], Some((130, 130)))
    );
}

/// P2-E's page_after (goat2 020a96eccc0): the next lost range is the gap even when only
/// never-used numbers lie between (position 5, range 1001..=1002, kept 1003: gap (1001, 1002)
/// with [1003]); a page can be a gap with no events, and the feed moves past it (ranges
/// 2..=3 and 10..=11, kept 12: gap (2, 3) alone, then gap (10, 11) with [12], each page
/// read once).
#[tokio::test]
async fn attention_gap_only_pages_move_the_position() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    add_attention(&host, 1003, 1003, "");
    host.attention_lost.lock().unwrap().push((1001, 1002));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"far","afterSequence":5}),
    )
    .await;
    let far = read(&mut ws).await;
    assert_eq!(
        (sequences(&far), gap_of(&far)),
        (vec![1003], Some((1001, 1002)))
    );

    let (_dir2, host2, url2) = setup().await;
    add_attention(&host2, 12, 12, "");
    host2
        .attention_lost
        .lock()
        .unwrap()
        .extend([(2, 3), (10, 11)]);
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"two","afterSequence":1}),
    )
    .await;
    let frames = attention_frames_before_a_command(&mut ws2, "q").await;
    let seen: Vec<_> = frames.iter().map(|f| (sequences(f), gap_of(f))).collect();
    assert_eq!(
        seen,
        [(vec![], Some((2, 3))), (vec![12], Some((10, 11)))],
        "{frames:?}"
    );
    // Positions 1, 3 and 11 are each read once (the last read finds nothing new).
    assert_eq!(
        host2
            .attention_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
}

/// Review (C5-22): a subscription without afterSequence drops the store's gap but still
/// moves past it: lost 1, skipped 2..=128, lost 129, kept 130 -> one frame [130], no gap
/// (the gap-only first page is skipped, never repeated).
#[tokio::test]
async fn attention_without_a_cursor_moves_past_a_gap_only_page() {
    let (_dir, host, url) = setup().await;
    add_attention(&host, 130, 130, "");
    host.attention_lost
        .lock()
        .unwrap()
        .extend([(1, 1), (129, 129)]);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"all"})).await;
    let frames = attention_frames_before_a_command(&mut ws, "q").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(sequences(&frames[0]), [130]);
    assert!(frames[0].get("gap").is_none(), "{}", frames[0]);
}

#[tokio::test]
async fn browser_owner_metadata_is_never_forwarded() {
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let mut desktop = connect(&url).await;
    write(&mut desktop, json!({"type":"desktop_screen_attach","reqId":"a","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential})).await;
    assert_eq!(
        read_until(&mut desktop, |f| f["type"] == "command_result").await["ok"],
        true
    );
    let mut subscriber = connect(&url).await;
    write(
        &mut subscriber,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut subscriber, |f| {
        f["type"] == "browser_tab_owners_caught_up"
    })
    .await;
    for (controller, owner) in [("agent", "agent"), ("human", "person"), ("none", "unknown")] {
        write(&mut desktop, json!({"type":"screen_tab_event", "threadKey":"env:t", "tabRef":{"threadId":"env:t", "tabId":"tab", "generation":1}, "kind":"state", "controller":controller, "title":"Example", "url":"https://example.test/"})).await;
        let received = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = subscriber.next().await.unwrap().unwrap();
                let frame: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                if frame["type"] == "browser_tab_owner" {
                    break frame;
                }
            }
        })
        .await;
        assert!(
            received.is_ok(),
            "desktop owner event must reach the subscriber"
        );
        let received = received.unwrap();
        assert_eq!(received["owner"], owner);
        assert!(
            received.get("title").is_none(),
            "live owner must omit title"
        );
        assert!(received.get("url").is_none(), "live owner must omit URL");
    }
}

/// #7090: host_status advertises screenRelayCapUpdate and same-connection same-epoch
/// desktop_screen_attach updates tabs_unavailable in place without detaching live requests.
#[tokio::test]
async fn screen_relay_in_place_cap_update_advertised_and_non_destructive() {
    let (_dir, host, url) = setup().await;
    *host.test_host_status.lock().unwrap() = Some(host_status_fixture());
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let mut desktop = connect(&url).await;
    write(
        &mut desktop,
        json!({"type":"subscribe_host_status","subId":"hs"}),
    )
    .await;
    let status = read_until(&mut desktop, |f| f["type"] == "host_status").await;
    assert_eq!(status["screenRelay"], true);
    assert_eq!(status["screenRelayCapUpdate"], true);

    let epoch = "0123456789abcdef0123456789abcdef";
    write(
        &mut desktop,
        json!({"type":"desktop_screen_attach","reqId":"a1","version":2,"epoch":epoch,"relayCredential":credential,"capabilities":["blocked_browser_hosts"]}),
    )
    .await;
    assert_eq!(
        read_until(&mut desktop, |f| f["type"] == "command_result"
            && f["reqId"] == "a1")
        .await["ok"],
        true
    );
    assert!(host.screen_relay.tabs_available());

    // Same connection + same epoch updates capabilities in place without detaching.
    write(
        &mut desktop,
        json!({"type":"desktop_screen_attach","reqId":"a2","version":2,"epoch":epoch,"relayCredential":credential,"capabilities":["blocked_browser_hosts","tabs_unavailable"]}),
    )
    .await;
    assert_eq!(
        read_until(&mut desktop, |f| f["type"] == "command_result"
            && f["reqId"] == "a2")
        .await["ok"],
        true
    );
    assert!(host.screen_relay.is_attached());
    assert!(!host.screen_relay.tabs_available());

    // Recovering clears tabs_unavailable in place.
    write(
        &mut desktop,
        json!({"type":"desktop_screen_attach","reqId":"a3","version":2,"epoch":epoch,"relayCredential":credential,"capabilities":["blocked_browser_hosts"]}),
    )
    .await;
    assert_eq!(
        read_until(&mut desktop, |f| f["type"] == "command_result"
            && f["reqId"] == "a3")
        .await["ok"],
        true
    );
    assert!(host.screen_relay.tabs_available());
}

/// P3-S relay: desktop_screen_attach is answered from the raw frame, credential first and
/// then version (a missing credential is not_authorized, never a parse error), and nothing of
/// the frame is echoed. Replies count only from the attached connection, and a newer attach
/// replaces the older one, whose request in flight ends without an answer.
#[tokio::test]
async fn the_desktop_screen_relay_attaches_with_its_credential_only() {
    use crate::screen::relay::{TabPort, TabSend};
    use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabOutcome, ScreenTabRequest};
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let wrong = crate::screen::relay::new_credential();
    let epoch = "0123456789abcdef0123456789abcdef";
    let attach = |req: &str, version: Value, credential: Option<&str>| {
        let mut frame =
            json!({"type":"desktop_screen_attach","reqId":req,"version":version,"epoch":epoch});
        if let Some(c) = credential {
            frame["relayCredential"] = json!(c);
        }
        frame
    };
    async fn answer(ws: &mut Socket, frame: Value) -> Value {
        write(ws, frame).await;
        read_until(ws, |f| f["type"] == "command_result").await
    }
    let mut ws = connect(&url).await;
    for (req, version, sent, reason) in [
        ("a1", json!(2), None, "not_authorized"),
        ("a2", json!(7), Some(wrong.as_str()), "not_authorized"),
        (
            "a3",
            json!(1),
            Some(credential.as_str()),
            "version_unsupported",
        ),
    ] {
        let result = answer(&mut ws, attach(req, version, sent)).await;
        assert_eq!(result["reqId"], req);
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"]["reason"], reason, "{result}");
        assert!(!result.to_string().contains(&credential) && !result.to_string().contains(&wrong));
    }
    assert!(!host.screen_relay.is_attached());
    let result = answer(&mut ws, attach("a4", json!(2), Some(&credential))).await;
    assert_eq!(result["ok"], true, "{result}");
    assert!(!result.to_string().contains(&credential));

    let open = || ScreenTabRequest::Open {
        url: ScreenRelayUrl::new("http://localhost:3000").unwrap(),
    };
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(5);
    let relay = host.screen_relay.clone();
    let sent =
        tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
    let request = read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
    assert_eq!(request["threadKey"], "env:t", "{request}");
    assert_eq!(request["request"]["op"], "open");
    let reply = json!({"type":"screen_tab_reply","id":request["id"],"outcome":{"kind":"ok"}});

    let mut other = connect(&url).await;
    write(&mut other, reply.clone()).await;
    let refused = read_until(&mut other, |f| f["type"] == "error").await;
    assert_eq!(refused["code"], "not_authorized");
    write(&mut ws, reply).await;
    assert!(matches!(
        sent.await.unwrap(),
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    let relay = host.screen_relay.clone();
    let pending =
        tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
    read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
    let result = answer(&mut other, attach("b1", json!(2), Some(&credential))).await;
    assert_eq!(result["ok"], true, "{result}");
    assert!(matches!(pending.await.unwrap(), TabSend::NoAnswer));
    drop(ws);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        host.screen_relay.is_attached(),
        "the replaced connection's close keeps the newer one"
    );
    drop(other);
    let deadline_end = tokio::time::Instant::now() + Duration::from_secs(5);
    while host.screen_relay.is_attached() {
        assert!(
            tokio::time::Instant::now() < deadline_end,
            "the closed attachment detaches"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Review r2 P1 (05a7a2cd): a relay request whose write is still stuck at its deadline (the
/// desktop stopped reading) never completes late: the host drops the connection, and every
/// request ends without an answer or unsent (none answered).
#[tokio::test]
async fn a_relay_write_stuck_past_its_deadline_drops_the_connection() {
    use crate::screen::relay::{TabPort, TabSend};
    use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabRequest};
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let mut ws = connect_slow_reader(&url).await;
    write(
        &mut ws,
        json!({"type":"desktop_screen_attach","reqId":"a","version":2,
        "epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential}),
    )
    .await;
    let attached = read_until(&mut ws, |f| f["type"] == "command_result").await;
    assert_eq!(attached["ok"], true, "{attached}");
    // From here the desktop reads nothing. Requests go out in waves until one write is stuck
    // past its deadline and the host drops the connection: a loaded machine may admit only a
    // few frames per wave, and those can all fit in the socket buffers (E2 flake, load 40),
    // so the test keeps adding bytes rather than assume the first burst fills every buffer.
    let long = format!("http://x.test/{}", "a".repeat(7_900));
    let gone_by = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut sends = Vec::new();
    while host.screen_relay.is_attached() {
        assert!(
            tokio::time::Instant::now() < gone_by,
            "the host drops a connection whose relay write outlived its deadline"
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        sends.extend((0..200).map(|_| {
            let relay = host.screen_relay.clone();
            let url = ScreenRelayUrl::new(long.clone()).unwrap();
            tokio::spawn(async move {
                relay
                    .send(
                        &ThreadId::from("t"),
                        ScreenTabRequest::Open { url },
                        deadline,
                    )
                    .await
            })
        }));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // None is answered: unwritten (NotSent), written but unanswered (NoAnswer), or sent after
    // the drop to a host with no desktop attached (Unavailable, nothing sent).
    for send in sends {
        let ended = send.await.unwrap();
        assert!(
            matches!(
                ended,
                TabSend::NoAnswer | TabSend::NotSent | TabSend::Unavailable
            ),
            "{ended:?}"
        );
    }
    drop(ws);
}

fn test_fleet_machine(
    node_id: &str,
    name: &str,
    running: u32,
    attention: u32,
    cpu_percent: u32,
) -> goat2_contracts::FleetMachine {
    goat2_contracts::FleetMachine {
        status: goat2_contracts::MachineStatus {
            machine: MachineRef {
                node_id: node_id.into(),
                name: name.into(),
            },
            state: goat2_contracts::MachineState::Online,
            enabled: None,
            hidden: None,
            path: Some(goat2_contracts::MachinePath::Direct),
            direct_route: None,
            link: None,
            last_seen_at: Some("2026-12-01T12:00:00Z".into()),
            version: Some("0.9.0".into()),
        },
        sample: Some(goat2_contracts::HostSample {
            cpu_percent,
            memory_used_bytes: 1024 * 1024 * (cpu_percent as u64 + 1),
            memory_total_bytes: 16 * 1024 * 1024 * 1024,
            load_per_core: Some(0.5),
            disk: goat2_contracts::HostDiskPressure {
                level: goat2_contracts::HostPressureLevel::Ok,
                since: "2026-12-01T12:00:00Z".into(),
                available_bytes: 100_000_000_000,
                total_bytes: 200_000_000_000,
            },
            max_threads: Some(16),
            heavy_slots: 2,
            pressure: goat2_contracts::HostPressure {
                level: goat2_contracts::HostPressureLevel::Ok,
                hard_hold: None,
                since: "2026-12-01T12:00:00Z".into(),
                reasons: Vec::new(),
                load_per_core: Some(0.5),
                event_loop_delay_ms: Some(1),
            },
            admission: goat2_contracts::HostAdmission {
                running,
                waiting: attention,
                waiting_thread_ids: Vec::new(),
                max_runs: None,
            },
            folders_not_responding: Vec::new(),
            availability: None,
            top_agents: Vec::new(),
            offload_plan: None,
        }),
        cached: None,
        work: Some(goat2_contracts::FleetMachineWork {
            running,
            attention,
            agents: if running > 0 {
                vec![goat2_contracts::FleetAgentWork {
                    instance_id: "codex".into(),
                    running,
                    attention,
                }]
            } else {
                Vec::new()
            },
            counters: None,
        }),
        live_heads: None,
        pen_node_id: None,
    }
}

#[test]
fn project_fleet_summary_falls_back_to_sample_admission_and_omits_unknown_counts() {
    let mut m_b = test_fleet_machine("node-b", "Node B", 3, 2, 20);
    m_b.work = None; // exercises admission fallback (running + waiting)
    let mut m_c = test_fleet_machine("node-c", "Node C", 0, 0, 0);
    m_c.work = None;
    m_c.sample = None; // unknown counts stay None, never fabricated 0
    let m_a = test_fleet_machine("node-a", "Node A", 2, 1, 10);
    let snap = goat2_contracts::FleetSnapshot {
        machines: vec![m_c, m_b, m_a],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    };
    let (summaries, alerts) = super::project_fleet_summary(&snap);
    assert_eq!(alerts, 0);
    assert_eq!(summaries.len(), 3);
    assert_eq!(summaries[0].machine.node_id, "node-a");
    assert_eq!(summaries[0].running, Some(2));
    assert_eq!(summaries[0].waiting, Some(1));
    assert_eq!(summaries[0].threads, Some(3));
    assert_eq!(summaries[0].agents, Some(1));
    assert_eq!(summaries[1].machine.node_id, "node-b");
    assert_eq!(summaries[1].running, Some(3));
    assert_eq!(summaries[1].waiting, Some(2));
    assert_eq!(summaries[1].threads, Some(5));
    assert_eq!(summaries[1].agents, None);
    assert_eq!(summaries[2].machine.node_id, "node-c");
    assert_eq!(summaries[2].running, None);
    assert_eq!(summaries[2].waiting, None);
    assert_eq!(summaries[2].threads, None);
    assert_eq!(summaries[2].agents, None);
}

/// P1: the summary carries the machine's authoritative counters, and a counter step alone is a delta (a heartbeat
/// alone still is not).
#[test]
fn fleet_summary_carries_thread_counters_and_a_counter_step_is_a_delta() {
    let counters = |seq: u64, completed: u32| goat2_contracts::ThreadCounters {
        store_epoch: goat2_contracts::Epoch::new("e1"),
        counter_seq: seq,
        running: 2,
        attention: 1,
        completed,
        completed_unread: 1,
        failed: 0,
        total: completed + 3,
    };
    let mut m = test_fleet_machine("node-a", "Node A", 2, 1, 10);
    m.work.as_mut().unwrap().counters = Some(counters(7, 4));
    let snap = |m: &goat2_contracts::FleetMachine| goat2_contracts::FleetSnapshot {
        machines: vec![m.clone()],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    };
    let (before, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(before[0].counters, Some(counters(7, 4)));
    let prev: BTreeMap<String, goat2_contracts::FleetMachineSummary> = before
        .iter()
        .map(|s| (s.machine.node_id.clone(), s.clone()))
        .collect();

    let mut heartbeat = m.clone();
    heartbeat.status.last_seen_at = Some("2026-12-08T00:00:00Z".into());
    let (same, _) = super::project_fleet_summary(&snap(&heartbeat));
    let same: BTreeMap<_, _> = same
        .into_iter()
        .map(|s| (s.machine.node_id.clone(), s))
        .collect();
    assert!(super::diff_fleet_summary(&prev, 0, &same, 0).is_none());

    m.work.as_mut().unwrap().counters = Some(counters(8, 5));
    let (after, _) = super::project_fleet_summary(&snap(&m));
    let after: BTreeMap<_, _> = after
        .into_iter()
        .map(|s| (s.machine.node_id.clone(), s))
        .collect();
    let (updated, removed, _) = super::diff_fleet_summary(&prev, 0, &after, 0).expect("a delta");
    assert!(removed.is_empty());
    assert_eq!(updated[0].counters, Some(counters(8, 5)));
}

/// #4778: the summary carries whether a machine is switched on here, so a summary-fed client reads a machine switched
/// Off (still `online` while Pen sees it) as switched off before the full fleet sync; flipping the switch is a delta.
#[test]
fn fleet_summary_carries_the_machine_switch_and_a_flip_is_a_delta() {
    let mut m = test_fleet_machine("node-a", "Node A", 2, 1, 10);
    let snap = |m: &goat2_contracts::FleetMachine| goat2_contracts::FleetSnapshot {
        machines: vec![m.clone()],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    };
    let keyed = |s: Vec<goat2_contracts::FleetMachineSummary>| -> BTreeMap<String, _> {
        s.into_iter()
            .map(|s| (s.machine.node_id.clone(), s))
            .collect()
    };
    // A host without the switch sends no `enabled`.
    m.status.enabled = None;
    let (legacy, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(legacy[0].enabled, None);
    assert!(
        serde_json::to_value(&legacy[0])
            .unwrap()
            .get("enabled")
            .is_none()
    );

    m.status.enabled = Some(true);
    let (on, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(on[0].enabled, Some(true));
    let prev = keyed(on);

    m.status.enabled = Some(false);
    let (off, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(off[0].state, goat2_contracts::MachineState::Online);
    assert_eq!(off[0].enabled, Some(false));
    assert_eq!(
        serde_json::to_value(&off[0]).unwrap()["enabled"],
        json!(false)
    );
    let (updated, removed, _) =
        super::diff_fleet_summary(&prev, 0, &keyed(off), 0).expect("switching Off is a delta");
    assert!(removed.is_empty());
    assert_eq!(updated[0].enabled, Some(false));
}

/// #4438: the summary carries whether this hub hides a machine (the phone keeps only the summary feed); a hide is a delta.
#[test]
fn fleet_summary_carries_hidden_and_a_hide_is_a_delta() {
    let mut m = test_fleet_machine("node-a", "Node A", 2, 1, 10);
    let snap = |m: &goat2_contracts::FleetMachine| goat2_contracts::FleetSnapshot {
        machines: vec![m.clone()],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    };
    let keyed = |s: Vec<goat2_contracts::FleetMachineSummary>| -> BTreeMap<String, _> {
        s.into_iter()
            .map(|s| (s.machine.node_id.clone(), s))
            .collect()
    };
    m.status.hidden = None;
    let (shown, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(shown[0].hidden, None);
    assert!(
        serde_json::to_value(&shown[0])
            .unwrap()
            .get("hidden")
            .is_none()
    );
    let prev = keyed(shown);
    m.status.hidden = Some(true);
    let (hidden, _) = super::project_fleet_summary(&snap(&m));
    assert_eq!(
        serde_json::to_value(&hidden[0]).unwrap()["hidden"],
        json!(true)
    );
    let (updated, _, _) =
        super::diff_fleet_summary(&prev, 0, &keyed(hidden), 0).expect("a hide is a delta");
    assert_eq!(updated[0].hidden, Some(true));
}

fn test_machine_usage(node: &str, used: f64) -> goat2_contracts::FleetMachineUsage {
    let usage: goat2_contracts::ProviderWireUsage = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "checkedAt": "2026-12-05T10:00:00Z",
        "windows": [{"id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": used}],
        "accountKey": "acct1_209ea5a025a585fb35f58fc2277231cf",
        "accountLabel": "d\u{2022}\u{2022}\u{2022}@example.com"
    }))
    .unwrap();
    goat2_contracts::FleetMachineUsage {
        machine: MachineRef {
            node_id: node.into(),
            name: node.into(),
        },
        state: goat2_contracts::MachineState::Online,
        last_seen_at: None,
        providers: vec![goat2_contracts::FleetProviderUsage {
            instance_id: "codex".into(),
            driver: "codex".into(),
            display_name: None,
            usage,
        }],
    }
}

/// Lane goat2_p6_fleet_usage: a host that does not serve the feed refuses it.
#[tokio::test]
async fn subscribe_fleet_usage_is_refused_where_not_served() {
    let (_dir, host, url) = setup().await;
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: Vec::new(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_fleet_usage", "subId": "fu"}),
    )
    .await;
    let refused = read_until(&mut ws, |f| f["type"] == "error" && f["subId"] == "fu").await;
    assert_eq!(refused["code"], "not_available", "{refused}");
}

/// Lane goat2_p6_fleet_usage: 100 machines go out whole once; then a wake that changes no
/// reading sends nothing, one machine's new reading sends that machine alone, and a machine
/// whose readings went is removed.
#[tokio::test]
async fn subscribe_fleet_usage_100_machines_sends_only_changed_machines() {
    let (_dir, host, url) = setup().await;
    let fleet = |changed: Option<u32>, dropped: Option<u32>| {
        (0..100u32)
            .filter(|i| Some(*i) != dropped)
            .map(|i| {
                let used = if Some(i) == changed { 90.0 } else { 10.0 };
                test_machine_usage(&format!("node-{i:03}"), used)
            })
            .collect::<Vec<_>>()
    };
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: Vec::new(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(None, None)));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_fleet_usage", "subId": "fu"}),
    )
    .await;
    let first = read_until(&mut ws, |f| {
        f["type"] == "fleet_usage" && f["subId"] == "fu"
    })
    .await;
    assert_eq!(first["seq"], 1);
    let machines = first["machines"].as_array().unwrap();
    assert_eq!(machines.len(), 100);
    assert_eq!(machines[0]["machine"]["nodeId"], "node-000");
    assert_eq!(
        machines[0]["providers"][0]["usage"]["accountKey"],
        "acct1_209ea5a025a585fb35f58fc2277231cf"
    );
    let whole_bytes = first.to_string().len();
    assert!(
        whole_bytes < 100 * 1024,
        "100 machines in {whole_bytes} bytes"
    );

    // Unchanged readings: wakes send nothing (the next delta is seq 2), also when every
    // machine was just read again (lastSeenAt moves on each 15 s status read; review r1 P1).
    host.host_status_tick.send_modify(|n| *n += 1);
    let mut seen_again = fleet(None, None);
    for machine in &mut seen_again {
        machine.last_seen_at = Some("2026-12-05T10:00:15Z".into());
    }
    *host.fleet_usage.lock().unwrap() = Some(Ok(seen_again));
    host.host_status_tick.send_modify(|n| *n += 1);
    tokio::time::sleep(Duration::from_millis(50)).await;

    *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(Some(42), None)));
    host.host_status_tick.send_modify(|n| *n += 1);
    let delta = read_until(&mut ws, |f| {
        f["type"] == "fleet_usage_delta" && f["subId"] == "fu"
    })
    .await;
    assert_eq!(
        delta["seq"], 2,
        "unchanged wakes must send nothing: {delta}"
    );
    let updated = delta["updated"].as_array().unwrap();
    assert_eq!(updated.len(), 1, "{delta}");
    assert_eq!(updated[0]["machine"]["nodeId"], "node-042");
    assert!(delta.get("removed").is_none(), "{delta}");
    assert!(delta.to_string().len() < whole_bytes / 20, "{delta}");

    *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(Some(42), Some(7))));
    host.host_status_tick.send_modify(|n| *n += 1);
    let removed = read_until(&mut ws, |f| {
        f["type"] == "fleet_usage_delta" && f["subId"] == "fu" && f["seq"] == 3
    })
    .await;
    assert_eq!(removed["removed"], json!(["node-007"]), "{removed}");
    assert!(removed.get("updated").is_none(), "{removed}");
    let parsed: HostFrame = serde_json::from_value(removed).unwrap();
    assert!(matches!(parsed, HostFrame::FleetUsageDelta { seq: 3, .. }));
}

#[tokio::test]
async fn subscribe_fleet_summary_30_machines_delta_removal_and_zero_churn_on_telemetry() {
    let (_dir, host, url) = setup().await;
    // Seed 30 machines in reverse order to verify deterministic sorting by node_id.
    let mut machines: Vec<goat2_contracts::FleetMachine> = (0..30u32)
        .rev()
        .map(|i| {
            test_fleet_machine(
                &format!("node-{i:02}"),
                &format!("Machine {i:02}"),
                i % 3,
                0,
                15,
            )
        })
        .collect();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_fleet_summary", "subId": "fs-30"}),
    )
    .await;

    // 1. Initial FleetSummary has all 30 machines sorted by node_id and seq == 1.
    let first = read_until(&mut ws, |f| {
        f["type"] == "fleet_summary" && f["subId"] == "fs-30"
    })
    .await;
    assert_eq!(first["seq"], 1, "{first}");
    assert_eq!(first["alertCount"], 0, "{first}");
    let arr = first["machines"].as_array().unwrap();
    assert_eq!(arr.len(), 30);
    assert_eq!(arr[0]["machine"]["nodeId"], "node-00");
    assert_eq!(arr[29]["machine"]["nodeId"], "node-29");
    let parsed: HostFrame = serde_json::from_value(first).expect("valid HostFrame::FleetSummary");
    assert!(matches!(parsed, HostFrame::FleetSummary { seq: 1, .. }));

    // 2. Telemetry-only and lastSeenAt-only ticks on all 30 machines -> 0 delta frames!
    for m in &mut machines {
        m.status.last_seen_at = Some("2026-12-01T12:00:15Z".into());
        if let Some(s) = m.sample.as_mut() {
            s.cpu_percent = 88;
            s.memory_used_bytes += 4096;
        }
    }
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    // Send a ping-like marker? Use an unsubscribe of a non-existent id or a command to flush,
    // or assert no frame arrives before the next real delta (and verify seq == 2 on next delta!).
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 3. Mutate 1 machine (node-12) -> FleetDelta with seq == 2 and ONLY 1 updated entry (not 30!).
    let target = machines
        .iter_mut()
        .find(|m| m.status.machine.node_id == "node-12")
        .unwrap();
    target.work.as_mut().unwrap().running = 7;
    target.work.as_mut().unwrap().attention = 2;
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let delta1 = read_until(&mut ws, |f| {
        f["type"] == "fleet_delta" && f["subId"] == "fs-30"
    })
    .await;
    assert_eq!(
        delta1["seq"], 2,
        "telemetry-only tick must NOT have bumped seq or emitted a frame: {delta1}"
    );
    let updated = delta1["updated"].as_array().unwrap();
    assert_eq!(
        updated.len(),
        1,
        "only 1 changed machine in delta: {delta1}"
    );
    assert_eq!(updated[0]["machine"]["nodeId"], "node-12");
    assert_eq!(updated[0]["running"], 7);
    assert_eq!(updated[0]["waiting"], 2);
    assert_eq!(updated[0]["threads"], 9);
    assert!(delta1.get("removed").is_none());
    assert!(delta1.get("alertCount").is_none());

    // 4. Remove 1 machine (node-05) and add 1 alert -> FleetDelta with seq == 3.
    machines.retain(|m| m.status.machine.node_id != "node-05");
    let alert = goat2_contracts::FleetAlert {
        kind: goat2_contracts::FleetAlertKind::Identity,
        tone: goat2_contracts::FleetAlertTone::Warning,
        machine: MachineRef {
            node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            name: "Unknown machine".into(),
        },
        key: "aaaaaaaaaaaaaaaaaaaaaaaaaa:identity".into(),
        label: "Unknown machine".into(),
        detail: "Refused".into(),
        action: None,
        lines: None,
        holder: None,
        settings_deep_link: None,
    };
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: vec![alert],
        control_plane: None,
        home: None,
        relay: None,
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let delta2 = read_until(&mut ws, |f| {
        f["type"] == "fleet_delta" && f["subId"] == "fs-30" && f["seq"] == 3
    })
    .await;
    assert!(delta2.get("updated").is_none(), "{delta2}");
    assert_eq!(delta2["removed"], json!(["node-05"]));
    assert_eq!(delta2["alertCount"], 1);
    let parsed_delta: HostFrame =
        serde_json::from_value(delta2).expect("valid HostFrame::FleetDelta");
    assert!(matches!(parsed_delta, HostFrame::FleetDelta { seq: 3, .. }));
}

/// H6: on the person's host a refusal from the thread's machine closes the relay's gate, so a
/// picture still queued is replaced by the wipe and one mid-write is cancelled; a full
/// subscription queue never swallows the slot's wakeup (the wipe would be lost with it).
#[test]
fn a_relayed_preview_refusal_replaces_the_queued_picture_and_closes_its_gate() {
    let (raw, mut rx) = mpsc::unbounded_channel();
    // A queue already over its cap: a dropping subscription sender would drop every frame.
    let tx = Tx::new(raw, 0).for_subscription();
    enqueue(&tx, Outgoing::text("x".repeat(16)));
    assert!(rx.try_recv().is_err(), "the subscription queue is full");
    let relay = PreviewRelay::new("pf-1".into(), ThreadId::new("t-1"));
    let picture = |seq| HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Frame {
            seq,
            width: 100,
            height: 80,
            viewport_width: None,
            viewport_height: None,
            mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(1_000),
            age_ms: Some(2),
            cursor: None,
            cursor_state: None,
            window_id: None,
        },
    };
    let private = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Unavailable {
            reason: goat2_contracts::PreviewFrameNoPicture::Private,
        },
    };
    // Queued picture, then private before the writer gets to it: only the wipe is written.
    relay.put(&tx, picture(1));
    relay.put(&tx, private.clone());
    let Body::PreviewFrame { slot } = rx.try_recv().expect("one slot wakeup").body else {
        panic!("expected the preview slot");
    };
    assert!(rx.try_recv().is_err(), "one wakeup for the slot");
    let (text, cancel, _) = slot.take_admitted().expect("the wipe");
    assert!(text.contains(r#""reason":"private""#), "{text}");
    assert!(cancel.is_none());

    // A picture being written when the next refusal arrives: its gate closes.
    relay.put(&tx, picture(2));
    let Body::PreviewFrame { slot } = rx.try_recv().expect("slot wakeup").body else {
        panic!("expected the preview slot");
    };
    let (text, cancel, _) = slot.take_admitted().expect("the picture");
    assert!(text.contains(r#""type":"frame""#), "{text}");
    let Some(WriteCancel::PreviewGate(signal, expected)) = cancel else {
        panic!("a picture is written under the gate");
    };
    assert_eq!(signal.generation(), expected);
    relay.put(&tx, private);
    assert_ne!(
        signal.generation(),
        expected,
        "the in-flight picture's gate closed"
    );
}

#[test]
fn ws_preview_frame_slot_drops_stale_jpeg_on_gate_generation_bump() {
    let signal = crate::cua::live_frames::LiveStateSignal::new();
    let slot = PreviewFrameSlot::new(signal.clone(), "pf-1".into(), ThreadId::new("t-1"));
    let gen0 = signal.generation();

    let frame1 = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Frame {
            seq: 1,
            width: 100,
            height: 80,
            viewport_width: None,
            viewport_height: None,
            mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(1_000),
            age_ms: Some(2),
            cursor: None,
            cursor_state: None,
            window_id: None,
        },
    };
    let frame2 = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Frame {
            seq: 2,
            width: 100,
            height: 80,
            viewport_width: None,
            viewport_height: None,
            mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(2_000),
            age_ms: Some(3),
            cursor: None,
            cursor_state: None,
            window_id: None,
        },
    };
    // First put schedules a wakeup; second put overwrites in place without another wakeup.
    assert!(slot.put(frame1, gen0, false));
    assert!(!slot.put(frame2, gen0, false));

    // Synchronous control-state bump (Pause / Private / Revoke) invalidates the queued JPEG
    // right before socket write, even before any Unavailable event replaces it.
    let gen1 = signal.bump();
    assert!(slot.take_admitted().is_none());

    // An Unavailable(Private) refusal is preserved against subsequent Paused/Stopped refusals
    // AND against slow-writer `Private -> fresh JPEG -> Stop` before the socket writes!
    let private_refusal = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Unavailable {
            reason: goat2_contracts::PreviewFrameNoPicture::Private,
        },
    };
    let fresh_jpeg = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Frame {
            seq: 3,
            width: 100,
            height: 80,
            viewport_width: None,
            viewport_height: None,
            mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(3_000),
            age_ms: Some(1),
            cursor: None,
            cursor_state: None,
            window_id: None,
        },
    };
    let stopped_refusal = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: goat2_contracts::PreviewFrameEvent::Unavailable {
            reason: goat2_contracts::PreviewFrameNoPicture::Stopped,
        },
    };

    // Case A: Private -> fresh JPEG -> Stop (generation bumps before Stopped even arrives):
    // slot drops the invalidated fresh JPEG and MUST still emit the undelivered Private wipe.
    assert!(slot.put(private_refusal.clone(), gen1, true));
    assert!(!slot.put(fresh_jpeg.clone(), gen1, false));
    let gen2 = signal.bump();
    let (text, cancel, commit) = slot
        .take_admitted()
        .expect("undelivered Private wipe must be emitted when replacement JPEG is invalidated");
    assert!(cancel.is_none());
    assert!(text.contains("\"reason\":\"private\""), "{text}");
    // Do NOT confirm write yet: if Stopped now enters before confirm, Private is still preserved.
    assert!(slot.put(stopped_refusal.clone(), gen2, false));
    let (text2, cancel2, commit2) = slot
        .take_admitted()
        .expect("Private must stay preserved until written");
    assert!(cancel2.is_none());
    assert!(text2.contains("\"reason\":\"private\""), "{text2}");
    commit.expect("commit").confirm();
    commit2.expect("commit2").confirm();

    // Once the wipe is confirmed written, a subsequent Stopped refusal is delivered normally.
    assert!(slot.put(stopped_refusal, gen2, false));
    let (text3, _, _) = slot.take_admitted().expect("stopped after wipe confirmed");
    assert!(text3.contains("\"reason\":\"stopped\""), "{text3}");
}

#[tokio::test]
async fn ws_preview_frame_write_cancels_when_gate_closes_mid_send() {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct StalledSink {
        started: Arc<tokio::sync::Notify>,
        completed: Arc<std::sync::atomic::AtomicBool>,
    }

    impl futures_util::Sink<Message> for StalledSink {
        type Error = ();
        fn poll_ready(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
            self.started.notify_waiters();
            Poll::Pending
        }
        fn start_send(self: Pin<&mut Self>, _item: Message) -> Result<(), ()> {
            self.completed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
            Poll::Pending
        }
        fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
            Poll::Ready(Ok(()))
        }
    }

    // Drive through a real LiveFramesHub so we also verify helper-detected Private (no
    // control-provider change) bumps LiveStateSignal and cancels a stalled in-flight JPEG.
    struct HubProvider(Arc<crate::cua::live_frames::LiveStateSignal>);
    #[async_trait::async_trait]
    impl crate::cua::live_frames::LiveControlProvider for HubProvider {
        async fn snapshot(
            &self,
            watch: &crate::cua::live_frames::PreviewFrameWatch,
        ) -> crate::cua::live_frames::LiveControlSnapshot {
            crate::cua::live_frames::LiveControlSnapshot {
                enabled: true,
                frames_supported: true,
                emergency_stopped: false,
                session_locked: false,
                paused: false,
                secure_input_active: false,
                private_mode_enabled: true,
                approved_apps: Some(vec!["com.apple.Notes".into()]),
                target: Some(crate::cua::live_frames::LiveTargetInfo {
                    thread_id: watch.thread_id.clone(),
                    pid: 500,
                    window_id: 77,
                    app_id: "com.apple.Notes".into(),
                    bundle_id: Some("com.apple.Notes".into()),
                    app_name: Some("Notes".into()),
                    window_title: Some("Draft".into()),
                    updated_at_ms: 1_000,
                }),
                run_active: true,
            }
        }
        fn state_signal(&self) -> Arc<crate::cua::live_frames::LiveStateSignal> {
            self.0.clone()
        }
    }

    struct InjectSource {
        sink: std::sync::Mutex<
            Option<tokio::sync::mpsc::UnboundedSender<crate::cua::live_frames::HelperFrameMessage>>,
        >,
        active: std::sync::Mutex<Option<(u64, String)>>,
        ready: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl crate::cua::live_frames::FrameCaptureSource for InjectSource {
        fn supports_frames(&self) -> bool {
            true
        }
        async fn set_targets(
            &self,
            frames_id: u64,
            targets: Vec<crate::cua::live_frames::CaptureTarget>,
            _private_mode: bool,
            sink: tokio::sync::mpsc::UnboundedSender<crate::cua::live_frames::HelperFrameMessage>,
        ) -> Result<(), String> {
            *self.sink.lock().unwrap() = Some(sink);
            if let Some(first) = targets.first() {
                *self.active.lock().unwrap() = Some((frames_id, first.key.clone()));
                self.ready.notify_waiters();
            }
            Ok(())
        }
        async fn stop(&self) {}
    }

    let signal = crate::cua::live_frames::LiveStateSignal::new();
    let source = Arc::new(InjectSource {
        sink: std::sync::Mutex::new(None),
        active: std::sync::Mutex::new(None),
        ready: tokio::sync::Notify::new(),
    });
    let hub = crate::cua::live_frames::LiveFramesHub::new(
        Arc::new(HubProvider(signal.clone())),
        source.clone(),
    );

    let watch = crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("t-1"),
        bundle_id: Some("com.apple.Notes".into()),
        target: Some("Notes".into()),
        ask: crate::cua::live_frames::ViewerAsk::clamped(Some(480), Some(500)),
    };
    let ready = source.ready.notified();
    tokio::pin!(ready);
    ready.as_mut().enable();
    let mut sub = hub.subscribe(watch);
    tokio::time::timeout(Duration::from_secs(2), ready)
        .await
        .expect("hub registered target");
    let (frames_id, key) = source
        .active
        .lock()
        .unwrap()
        .clone()
        .expect("active target");

    // Emit a valid JPEG through the hub.
    let jpeg_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        [0xFFu8, 0xD8, 0xFF, 0xD9],
    );
    source
        .sink
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .send(crate::cua::live_frames::HelperFrameMessage::Frame {
            frames_id,
            key: key.clone(),
            width: 100,
            height: 80,
            data: jpeg_b64,
            captured_at: Some(1_000),
        })
        .unwrap();

    let (event, gate_gen, carry_private) =
        tokio::time::timeout(Duration::from_secs(2), sub.next_stamped())
            .await
            .expect("frame timeout")
            .expect("frame event");
    assert!(matches!(
        event,
        goat2_contracts::PreviewFrameEvent::Frame { .. }
    ));

    let slot = PreviewFrameSlot::new(sub.state_signal(), "pf-1".into(), ThreadId::new("t-1"));
    assert!(slot.put(
        HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event,
        },
        gate_gen,
        carry_private,
    ));
    let (text, cancel, _) = slot.take_admitted().expect("admitted frame");
    assert!(matches!(cancel, Some(WriteCancel::PreviewGate(_, g)) if g == gate_gen));

    let started = Arc::new(tokio::sync::Notify::new());
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut sink = StalledSink {
        started: started.clone(),
        completed: completed.clone(),
    };
    let send_started = started.notified();
    tokio::pin!(send_started);
    send_started.as_mut().enable();

    let writer =
        tokio::spawn(async move { write_frame_with_cancel(&mut sink, text, cancel).await });
    tokio::time::timeout(Duration::from_secs(2), send_started)
        .await
        .expect("sink poll_ready reached");

    // Inject helper-detected Private (e.g. live Private Browsing title in Frames.swift)
    // through the hub WITHOUT any engine/control change: hub MUST bump LiveStateSignal and
    // cancel the stalled in-flight JPEG write immediately!
    source
        .sink
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .send(crate::cua::live_frames::HelperFrameMessage::Unavailable {
            frames_id,
            key,
            reason: goat2_contracts::PreviewFrameNoPicture::Private,
        })
        .unwrap();

    let res = tokio::time::timeout(Duration::from_secs(2), writer)
        .await
        .expect("helper-detected Private must cancel stalled JPEG write immediately")
        .expect("writer join");
    assert!(
        res.is_err(),
        "stalled JPEG write must be abandoned on helper Private"
    );
    assert!(
        !completed.load(std::sync::atomic::Ordering::SeqCst),
        "stalled sink must never complete a revoked JPEG"
    );

    let (priv_ev, _, _) = tokio::time::timeout(Duration::from_secs(2), sub.next_stamped())
        .await
        .expect("private event timeout")
        .expect("private event");
    assert_eq!(
        priv_ev,
        goat2_contracts::PreviewFrameEvent::Unavailable {
            reason: goat2_contracts::PreviewFrameNoPicture::Private,
        }
    );
}

fn artifact_update(n: u32) -> goat2_host_ports::api::ArtifactUpdate {
    goat2_host_ports::api::ArtifactUpdate {
        artifact: goat2_contracts::ArtifactRecord {
            artifact_id: goat2_contracts::ArtifactId::new(format!("art_{n:032x}")),
            title: format!("Artifact {n} {}", "t".repeat(120)),
            kind: goat2_contracts::ArtifactKind::Html,
            status: goat2_contracts::ArtifactStatus::Active,
            project_id: None,
            thread_id: None,
            latest_version: 1,
            latest_version_id: goat2_contracts::ArtifactVersionId::new(format!("artv_{n:032x}")),
            capabilities: Default::default(),
            origin: Default::default(),
            starred: false,
            version_count: None,
            pinned_count: 0,
            purpose: None,
            purpose_source: None,
            source_kind: None,
            source_id: None,
            archived_at_ms: None,
            last_opened_at_ms: None,
            created_at_ms: u64::from(n),
            updated_at_ms: u64::from(n),
        },
        deleted: false,
    }
}

fn frames(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    while let Ok(frame) = rx.try_recv() {
        out.push(serde_json::from_str(&frame.into_text()).unwrap());
    }
    out
}

/// GOAT Artifacts P1-B: a stalled client's artifact frames stay under the queue cap, and once it
/// reads its queue down it is told to re-list (`artifacts_resync`) instead of staying stale.
#[tokio::test]
async fn artifacts_feed_bounds_a_stalled_client_and_asks_it_to_resync() {
    let cap = 4_096usize;
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, cap).for_subscription();
    let (updates, sub_rx) = tokio::sync::broadcast::channel(1_024);
    let feed = tokio::spawn(artifacts_feed(sub_rx, tx.clone(), "a".into()));
    for n in 0..200 {
        updates.send(artifact_update(n)).unwrap();
    }
    // The feed stops sending once a frame was dropped over the cap (bounded wait, no sleep race).
    let start = std::time::Instant::now();
    while !tx.behind() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the feed never fell behind"
        );
        tokio::task::yield_now().await;
    }
    assert!(
        tx.queued.load(Ordering::SeqCst) <= cap,
        "the queue stays bounded"
    );
    // The client reads its queue down: the feed asks it to resync and ends.
    let mut seen = frames(&mut rx);
    tx.unreserve(tx.queued.load(Ordering::SeqCst));
    tokio::time::timeout(Duration::from_secs(10), feed)
        .await
        .expect("the feed ends after asking for a resync")
        .unwrap();
    seen.extend(frames(&mut rx));
    let updated = seen
        .iter()
        .filter(|f| f["type"] == "artifact_updated")
        .count();
    assert!(updated > 0 && updated < 200, "{updated}");
    let last = seen.last().unwrap();
    assert_eq!(
        (
            last["type"].as_str(),
            last["code"].as_str(),
            last["subId"].as_str()
        ),
        (Some("error"), Some(ARTIFACTS_RESYNC), Some("a")),
        "{last}"
    );
}

/// A subscriber that lagged behind the host channel is told to resync, never skipped ahead silently.
#[tokio::test]
async fn artifacts_feed_asks_a_lagged_subscriber_to_resync() {
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, 8 * 1024 * 1024).for_subscription();
    let (updates, sub_rx) = tokio::sync::broadcast::channel(4);
    for n in 0..10 {
        updates.send(artifact_update(n)).unwrap();
    }
    tokio::time::timeout(
        Duration::from_secs(10),
        artifacts_feed(sub_rx, tx, "a".into()),
    )
    .await
    .expect("the feed ends");
    let seen = frames(&mut rx);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["code"], ARTIFACTS_RESYNC);
    assert_eq!(seen[0]["subId"], "a");
}

#[test]
fn bounded_git_progress_sink_caps_memory_for_noisy_hook_on_stalled_client() {
    let cap = 4_096usize;
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, cap);
    let sink = make_bounded_git_progress_sink(
        tx.clone(),
        "req-noisy".to_owned(),
        "/repo".to_owned(),
        goat2_contracts::GitStackedAction::Commit,
        None,
    );

    // Simulate a noisy hook emitting 5,000 output lines to a completely stalled client.
    sink(goat2_contracts::GitActionProgressEvent::HookStarted {
        hook_name: "pre-commit".to_owned(),
    });
    for i in 0..5_000 {
        sink(goat2_contracts::GitActionProgressEvent::HookOutput {
            hook_name: Some("pre-commit".to_owned()),
            stream: goat2_contracts::GitActionProgressStream::Stderr,
            text: format!("noisy line {i:05} {}", "x".repeat(120)),
        });
    }
    // HookOutput must never grow the queue past half the cap.
    let queued_after_flood = tx.queued.load(Ordering::SeqCst);
    assert!(
        queued_after_flood <= cap / 2,
        "HookOutput exceeded half queue cap: {queued_after_flood} > {}",
        cap / 2
    );

    // Lifecycle frames still fit in the reserved upper half of `tx.cap`.
    sink(goat2_contracts::GitActionProgressEvent::HookFinished {
        hook_name: "pre-commit".to_owned(),
        exit_code: Some(0),
        duration_ms: Some(12),
    });
    assert!(tx.queued.load(Ordering::SeqCst) <= cap);

    let mut saw_started = false;
    let mut saw_finished = false;
    let mut output_frames = 0usize;
    while let Ok(frame) = rx.try_recv() {
        let v: serde_json::Value = serde_json::from_str(&frame.into_text()).unwrap();
        match v["event"]["kind"].as_str() {
            Some("hook_started") => saw_started = true,
            Some("hook_finished") => saw_finished = true,
            Some("hook_output") => output_frames += 1,
            _ => {}
        }
    }
    assert!(saw_started, "hook_started must be delivered");
    assert!(saw_finished, "hook_finished must survive hook_output flood");
    assert!(
        output_frames > 0 && output_frames < 50,
        "got {output_frames}"
    );
}

#[tokio::test]
async fn live_view_control_queue_full_never_drops_explicit_release_or_unsubscribe() {
    use crate::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
    use crate::screen::relay::TabSend;
    use goat2_contracts::screen_relay::{
        ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
    };
    use goat2_contracts::{LiveViewInputEvent, PreviewFrameSurface};

    struct BlockingInputPort {
        input_started: Arc<tokio::sync::Notify>,
        input_release: Arc<tokio::sync::Notify>,
        block_first_input: std::sync::atomic::AtomicBool,
        ops: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl BrowserLiveFramePort for BlockingInputPort {
        fn enabled(&self) -> bool {
            true
        }
        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("env:{}", thread_id.as_str()))
        }
        fn resolve_live_tab(
            &self,
            thread_id: &ThreadId,
            tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            Some(ScreenTabRef {
                thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
                tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
                generation: 1,
            })
        }
        fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
        async fn send_live_frame(
            &self,
            thread_id: &ThreadId,
            request: ScreenTabRequest,
            _deadline: tokio::time::Instant,
        ) -> TabSend {
            match request {
                ScreenTabRequest::HumanTakeControl { .. } => {
                    self.ops
                        .lock()
                        .unwrap()
                        .push(format!("take:{}", thread_id.as_str()));
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({
                            "viewportWidth": 800,
                            "viewportHeight": 600
                        })),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanReleaseControl { .. } => {
                    self.ops
                        .lock()
                        .unwrap()
                        .push(format!("release:{}", thread_id.as_str()));
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanInput { .. } => {
                    self.ops
                        .lock()
                        .unwrap()
                        .push(format!("input:{}", thread_id.as_str()));
                    if self
                        .block_first_input
                        .swap(false, std::sync::atomic::Ordering::SeqCst)
                    {
                        self.input_started.notify_waiters();
                        self.input_release.notified().await;
                    }
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    })
                }
                _ => TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::CaptureTimeout,
                    receipt: None,
                    diagnostic: None,
                }),
            }
        }
    }

    let input_started = Arc::new(tokio::sync::Notify::new());
    let input_release = Arc::new(tokio::sync::Notify::new());
    let port = Arc::new(BlockingInputPort {
        input_started: input_started.clone(),
        input_release: input_release.clone(),
        block_first_input: std::sync::atomic::AtomicBool::new(true),
        ops: std::sync::Mutex::new(Vec::new()),
    });
    let hub = BrowserLiveFramesHub::new(port.clone());

    let (_dir, host, _url) = setup().await;
    *host.browser_preview_frames.lock().unwrap() = Some(hub.clone());

    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, 1024 * 1024);
    let conn_id = hub.alloc_control_conn_id();
    let conn_alive = Arc::new(AtomicBool::new(true));
    let queue = LiveViewControlQueue::spawn(host.clone(), tx, conn_id, None);

    let t1 = ThreadId::new("t-flood-1");
    let t2 = ThreadId::new("t-flood-2");
    let tab = ScreenRelayTabId::new("tab-1");

    // 1. Take control on t1 and wait for command_result ok.
    queue.enqueue_take(
        "take-1".into(),
        None,
        conn_alive.clone(),
        t1.clone(),
        PreviewFrameSurface::Browser,
        tab.clone(),
    );
    let take_reply = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("take reply timeout")
        .expect("take reply");
    let take_v: Value = serde_json::from_str(&take_reply.into_text()).unwrap();
    assert_eq!(take_v["reqId"], "take-1");
    assert_eq!(take_v["ok"], true);
    assert!(hub.is_human_takeover(&t1, "tab-1"));

    // 2. Start 1 slow input that blocks the worker task.
    let started_wait = input_started.notified();
    tokio::pin!(started_wait);
    queue.enqueue_input(
        "in-block".into(),
        None,
        t1.clone(),
        PreviewFrameSurface::Browser,
        tab.clone(),
        LiveViewInputEvent::Probe { x: 1, y: 1 },
    );
    tokio::time::timeout(Duration::from_secs(2), started_wait)
        .await
        .expect("worker did not enter blocking input");

    // 3. Saturate all 64 queue slots: 63 inputs on t1 + 1 queued Take on t2.
    for i in 0..(LIVE_VIEW_CONTROL_QUEUE_CAP - 1) {
        queue.enqueue_input(
            format!("in-flood-{i}"),
            None,
            t1.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
            LiveViewInputEvent::Probe { x: 2, y: 2 },
        );
    }
    queue.enqueue_take(
        "take-t2-queued".into(),
        None,
        conn_alive.clone(),
        t2.clone(),
        PreviewFrameSurface::Browser,
        tab.clone(),
    );
    // Confirm queue is indeed full: an extra input returns "overloaded".
    queue.enqueue_input(
        "in-overflow".into(),
        None,
        t1.clone(),
        PreviewFrameSurface::Browser,
        tab.clone(),
        LiveViewInputEvent::Probe { x: 3, y: 3 },
    );
    let overflow_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("overflow reply")
        .expect("overflow reply");
    let overflow_v: Value = serde_json::from_str(&overflow_msg.into_text()).unwrap();
    assert_eq!(overflow_v["reqId"], "in-overflow");
    assert_eq!(overflow_v["error"]["reason"], "overloaded");

    // 4. Explicit "Give back" on full queue MUST synchronously release t1 and reply ok (NEVER overloaded!).
    queue.enqueue_release(
        "rel-explicit".into(),
        t1.clone(),
        PreviewFrameSurface::Browser,
        tab.clone(),
    );
    assert!(
        !hub.is_human_takeover(&t1, "tab-1"),
        "explicit release on full queue must synchronously clear human_takeover"
    );
    let rel_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("release reply")
        .expect("release reply");
    let rel_v: Value = serde_json::from_str(&rel_msg.into_text()).unwrap();
    assert_eq!(rel_v["reqId"], "rel-explicit");
    assert_eq!(
        rel_v["ok"], true,
        "release must never fail overloaded: {rel_v}"
    );
    assert_eq!(rel_v["value"]["liveViewControl"]["controller"], "agent");

    // 5. Peer Unsubscribe on t2 while Take for t2 is still sitting at the back of the full queue
    // MUST synchronously cancel that queued Take so it never acquires control when drained.
    let _ = queue.release_thread_now(&t2, PreviewFrameSurface::Browser, None);

    // Unblock the worker and drain all queued replies.
    input_release.notify_waiters();
    let mut saw_t2_cancelled = false;
    let mut t1_flood_errors = 0usize;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !saw_t2_cancelled {
            let frame = rx.recv().await.expect("drained reply");
            let v: Value = serde_json::from_str(&frame.into_text()).unwrap();
            let req = v["reqId"].as_str().unwrap_or("");
            if req.starts_with("in-flood-") {
                assert_eq!(v["ok"], false, "post-release queued input must fail: {v}");
                assert_eq!(v["error"]["reason"], "not_in_control");
                t1_flood_errors += 1;
            } else if req == "take-t2-queued" {
                assert_eq!(v["ok"], false, "unsubscribed queued take must fail: {v}");
                assert_eq!(v["error"]["reason"], "not_in_control");
                saw_t2_cancelled = true;
            }
        }
    })
    .await
    .expect("queue drain timeout");

    assert_eq!(t1_flood_errors, LIVE_VIEW_CONTROL_QUEUE_CAP - 1);
    assert!(!hub.is_human_takeover(&t1, "tab-1"));
    assert!(!hub.is_human_takeover(&t2, "tab-1"));
    let ops = port.ops.lock().unwrap().clone();
    assert!(
        !ops.iter().any(|op| op == "take:t-flood-2"),
        "cancelled queued take on t2 must never touch the browser: {ops:?}"
    );
    assert!(
        ops.iter().any(|op| op == "release:t-flood-1"),
        "synchronous full-queue release must drain HumanReleaseControl: {ops:?}"
    );
}

#[tokio::test]
async fn notification_dismissed_reaches_only_presence_registered_connections() {
    let (_dir, host, url) = setup().await;
    let mut registered = connect(&url).await;
    let mut silent = connect(&url).await;
    write(
        &mut registered,
        json!({"type": "set_client_presence", "seq": 1, "deviceKind": "desktop", "focused": true,
               "visible": true, "activeThreadIds": [], "voiceActive": false, "bannersDeliverable": true}),
    )
    .await;
    // set_client_presence has no answer: emit until the forwarder it starts delivers one (bounded).
    let emitter = {
        let host = host.clone();
        tokio::spawn(async move {
            for _ in 0..80 {
                host.dismissals.emit(
                    &ThreadId::from("t"),
                    Some(goat2_contracts::RequestId::from("req_1")),
                    goat2_contracts::NotificationDismissReason::RequestResolved,
                    0,
                    Some(2),
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
    };
    let frame = read(&mut registered).await;
    emitter.abort();
    assert_eq!(frame["type"], "notification_dismissed");
    assert_eq!(frame["threadId"], "t");
    assert_eq!(frame["requestId"], "req_1");
    assert_eq!(frame["reason"], "request_resolved");
    assert_eq!(frame["threadOpenAsks"], 0);
    assert_eq!(frame["badgeCount"], 2);
    assert!(frame.get("subId").is_none());
    // The connection that never sent set_client_presence hears nothing.
    let quiet = tokio::time::timeout(Duration::from_millis(300), async {
        loop {
            let msg = silent.next().await.unwrap().unwrap();
            let value: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if !test_ping::answered_ping(&mut silent, &value).await {
                return value;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "unexpected frame {quiet:?}");
}

/// subscribe_thread.foldSettledTurns over the WebSocket replay (Perf-R3).
mod browser_tab_list;
mod fold_settled;
mod last_settled;
mod live_view_close_tab;
mod live_view_frame_cap;
mod live_view_remote;
mod live_work;
mod page_budget;
mod prompt_suggestion;
mod replay_batch;
mod replay_gap;

/// query_usage with machine or fleet (host status remoteUsageLedger): the answer carries the report naming the
/// machines its ledger covers; a peer this host cannot reach is reported as such, never filled with this host's
/// numbers; machine and fleet together are refused; a plain query_usage keeps its old shape.
#[tokio::test]
async fn scoped_query_usage_reports_the_machines_its_ledger_covers() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;

    write(&mut ws, json!({"type":"query_usage","reqId":"plain"})).await;
    let plain = read(&mut ws).await;
    assert_eq!(plain["ok"], true, "{plain}");
    assert!(plain["value"]["usageLedger"].is_object(), "{plain}");
    assert!(plain["value"].get("usageLedgerScope").is_none(), "{plain}");

    write(
        &mut ws,
        json!({"type":"query_usage","reqId":"fleet","fleet":true}),
    )
    .await;
    let fleet = read(&mut ws).await;
    assert_eq!(fleet["ok"], true, "{fleet}");
    assert!(fleet["value"]["usageLedger"]["all"].is_object(), "{fleet}");
    let machines = fleet["value"]["usageLedgerScope"]["machines"]
        .as_array()
        .expect("machines");
    assert_eq!(machines.len(), 1, "{fleet}");
    assert_eq!(machines[0]["machine"]["nodeId"], "this-host");
    assert_eq!(machines[0]["status"], "reporting");
    assert!(machines[0]["totals"]["week7d"].is_object(), "{fleet}");
    assert_eq!(fleet["value"]["usageLedgerScope"]["omittedMachines"], 0);

    write(
        &mut ws,
        json!({"type":"query_usage","reqId":"self","machine":{"nodeId":"this-host","name":"This host"}}),
    )
    .await;
    let own = read(&mut ws).await;
    assert_eq!(
        own["value"]["usageLedgerScope"]["machines"][0]["status"], "reporting",
        "{own}"
    );

    write(
        &mut ws,
        json!({"type":"query_usage","reqId":"peer","machine":{"nodeId":"studio-1","name":"studio"}}),
    )
    .await;
    let peer = read(&mut ws).await;
    assert_eq!(peer["ok"], true, "{peer}");
    let report = &peer["value"]["usageLedgerScope"]["machines"][0];
    assert_eq!(report["machine"]["nodeId"], "studio-1", "{peer}");
    assert_eq!(report["status"], "unreachable", "{peer}");
    assert!(report.get("totals").is_none(), "{peer}");
    assert_eq!(
        peer["value"]["usageLedger"]["all"]["totals"]["totalTokens"], 0,
        "{peer}"
    );

    write(
        &mut ws,
        json!({"type":"query_usage","reqId":"both","fleet":true,"machine":{"nodeId":"studio-1","name":"studio"}}),
    )
    .await;
    let both = read(&mut ws).await;
    assert_eq!(both["ok"], false, "{both}");
    assert_eq!(both["error"]["reason"], "invalid_request", "{both}");
}

#[tokio::test]
async fn local_cards_keep_archived_settings_profile_until_delete() {
    let (_dir, host, url) = setup().await;
    let mut bot = test_bot("archived", None);
    host.bot_list.lock().unwrap().push(bot.clone());
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    read_until(&mut ws, |f| f["type"] == "cards_caught_up").await;
    let removed = || CardUpdate::BotRemoved {
        bot_id: "archived".into(),
    };
    bot.archived_at = Some("2026-12-14T00:00:00Z".into());
    host.bot_list.lock().unwrap()[0] = bot;
    host.cards.send(removed()).unwrap();
    let change = read(&mut ws).await;
    assert_eq!(change["type"], "bot_changed");
    assert_eq!(change["bot"]["archivedAt"], "2026-12-14T00:00:00Z");
    write(&mut ws, json!({"type":"subscribe_cards","subId":"d"})).await;
    let cold = read_until(&mut ws, |f| f["type"] == "bot_changed").await;
    assert_eq!(cold["bot"], change["bot"]);
    read_until(&mut ws, |f| f["type"] == "cards_caught_up").await;
    host.bot_list.lock().unwrap().clear();
    host.cards.send(removed()).unwrap();
    assert_eq!(read(&mut ws).await["type"], "bot_removed");
}

#[tokio::test]
async fn branched_fresh_replay_includes_old_active_branch_after_twelve_newer_runs() {
    use goat2_contracts::{
        Actor, BranchExecutionMode, BranchSwitched, CreationSource, EngineConfig, FollowUpMode,
        InputAccepted, InputId, InputMode, InputSource, LogEvent, ModelSelection,
        ProviderInstanceId, RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadCreated,
        ThreadKind,
    };
    let (_dir, host, url) = setup().await;
    let id = ThreadId::new("t-branch-replay");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "branch-replay".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    host.store.create(&id, created).unwrap();
    let append_turn = |run: &str, input: &str, text: &str| {
        host.store
            .append(
                &id,
                vec![
                    LogEvent::InputAccepted(InputAccepted {
                        input_id: InputId::new(input),
                        from: InputSource::User,
                        mode: InputMode::Steer,
                        text: text.into(),
                        attachments: vec![],
                        context_records: vec![],
                        client_request_id: format!("cr-{input}"),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: true,
                        created_by: Some(Actor::User),
                        sender_thread_id: None,
                        creation_source: Some(CreationSource::Web),
                        model_override: None,
                        quoted_message: None,
                        trigger: None,
                    }),
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId::new(run),
                        input_ids: vec![InputId::new(input)],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId::new(run),
                        outcome: RunOutcome::Completed,
                        reason: None,
                        stopped_by: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
    };
    append_turn("r1", "in1", "Original branch one prompt");
    // Rewind to root, then append 12 newer turns on branch 2.
    host.store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: None,
                previous_head_run_id: Some(RunId::new("r1")),
                rewound_before_run_id: Some(RunId::new("r1")),
                execution_mode: BranchExecutionMode::FreshRoot,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    for i in 2..=13 {
        append_turn(
            &format!("r{i}"),
            &format!("in{i}"),
            &format!("Branch two turn {i}"),
        );
    }
    // Switch back to branch 1 (r1), which is now >10 chronological runs behind the tail.
    host.store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("r1")),
                previous_head_run_id: Some(RunId::new("r13")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();

    *host.test_host_status.lock().unwrap() = Some(host_status_fixture());
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_host_status","subId":"hs"}),
    )
    .await;
    let status = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(status["conversationBranching"], true, "{status}");

    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s1","threadId":id,"foldSettledTurns":true}),
    )
    .await;
    let mut saw_r1_input = false;
    let mut saw_r1_run = false;
    let caught = loop {
        let f = read(&mut ws).await;
        if f["type"] == "thread_event" {
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "in1" {
                saw_r1_input = true;
            }
            if line["type"] == "run.started" && line["runId"] == "r1" {
                saw_r1_run = true;
            }
        } else if f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                if line["type"] == "input.accepted" && line["inputId"] == "in1" {
                    saw_r1_input = true;
                }
                if line["type"] == "run.started" && line["runId"] == "r1" {
                    saw_r1_run = true;
                }
            }
        } else if f["type"] == "thread_caught_up" {
            break f;
        }
    };
    assert!(
        saw_r1_input,
        "fresh replay must include old active branch input in1"
    );
    assert!(
        saw_r1_run,
        "fresh replay must include old active branch run r1"
    );
    assert_eq!(caught["replayRule"], 5, "{caught}");
    assert!(
        caught.get("foldedTurns").is_none()
            || caught["foldedTurns"].as_array().is_some_and(Vec::is_empty),
        "branched fresh replay must disable settled turn folding: {caught}"
    );
}

#[tokio::test]
async fn branched_fresh_replay_preserves_old_active_branch_past_desktop_and_compact_byte_caps() {
    use goat2_contracts::{
        Actor, BranchExecutionMode, BranchSwitched, CreationSource, EngineConfig, FollowUpMode,
        InputAccepted, InputId, InputMode, InputSource, ItemCompleted, ItemId, ModelSelection,
        ProviderInstanceId, RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadCreated,
        ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
    };
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("thr_branch_big");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "Huge Branched Replay".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            cwd: "/tmp".into(),
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: None,
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    host.store.create(&id, created).unwrap();
    let append_turn = |run: &str, input: &str, text: &str, reply: &str| {
        let ts = "2026-12-16T00:00:00Z".to_owned();
        host.store
            .append(
                &id,
                vec![
                    LogEvent::InputAccepted(InputAccepted {
                        input_id: InputId::new(input),
                        from: InputSource::User,
                        mode: InputMode::Steer,
                        text: text.into(),
                        attachments: vec![],
                        context_records: vec![],
                        client_request_id: format!("cr-{input}"),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: true,
                        created_by: Some(Actor::User),
                        sender_thread_id: None,
                        creation_source: Some(CreationSource::Web),
                        model_override: None,
                        quoted_message: None,
                        trigger: None,
                    }),
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId::new(run),
                        input_ids: vec![InputId::new(input)],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: RunId::new(run),
                        item: TurnItem {
                            id: ItemId::new(format!("msg-{run}")),
                            thread_id: id.clone(),
                            run_id: Some(RunId::new(run)),
                            provider_thread_id: None,
                            provider_turn_id: None,
                            native_item_ref: None,
                            parent_item_id: None,
                            ordinal: 1,
                            status: TurnItemStatus::Completed,
                            title: None,
                            started_at: Some(ts.clone()),
                            completed_at: Some(ts.clone()),
                            updated_at: ts,
                            body: TurnItemBody::AssistantMessage {
                                message_id: format!("msg-{run}").into(),
                                text: reply.into(),
                                streaming: false,
                                phase: None,
                                delivery: None,
                                attachments: None,
                            },
                        },
                        engine_locator: None,
                        blob: None,
                        full_item: None,
                    })),
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId::new(run),
                        outcome: RunOutcome::Completed,
                        reason: None,
                        stopped_by: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
    };

    append_turn("r1", "in1", "Branch A prompt", "Branch A reply");
    host.store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: None,
                previous_head_run_id: Some(RunId::new("r1")),
                rewound_before_run_id: Some(RunId::new("r1")),
                execution_mode: BranchExecutionMode::FreshRoot,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    // Append 26 x 50 KB turns (~1.3 MiB) on Branch B, exceeding BOTH 1 MiB desktop & 128 KiB compact caps.
    let big_reply = "B".repeat(50_000);
    for i in 2..=27 {
        append_turn(
            &format!("r{i}"),
            &format!("in{i}"),
            &format!("Branch B turn {i}"),
            &big_reply,
        );
    }
    host.store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("r1")),
                previous_head_run_id: Some(RunId::new("r27")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();

    for (sub_id, compact_window) in [("sub_desktop", false), ("sub_compact", true)] {
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub_id,"threadId":id,"compactWindow":compact_window}),
        )
        .await;
        let (mut saw_in1, mut saw_r1, mut saw_r1_reply, mut saw_sibling_r2) =
            (false, false, false, false);
        loop {
            let f = read(&mut ws).await;
            let mut inspect = |line: &Value| {
                if line["type"] == "input.accepted" && line["inputId"] == "in1" {
                    saw_in1 = true;
                }
                if line["type"] == "run.started" && line["runId"] == "r1" {
                    saw_r1 = true;
                }
                if line["type"] == "item.completed" && line["runId"] == "r1" {
                    saw_r1_reply = true;
                }
                if line["type"] == "run.started" && line["runId"] == "r2" {
                    saw_sibling_r2 = true;
                }
            };
            if f["type"] == "thread_event" {
                inspect(&f["line"]);
            } else if f["type"] == "thread_event_batch" {
                for line in f["lines"].as_array().into_iter().flatten() {
                    inspect(line);
                }
            } else if f["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            saw_in1 && saw_r1 && saw_r1_reply && saw_sibling_r2,
            "compactWindow={compact_window}: expected r1 input/run/reply + sibling r2 marker, got in1={saw_in1} r1={saw_r1} reply={saw_r1_reply} r2={saw_sibling_r2}"
        );
    }

    // Verify a passive subscriber with a sparse replay automatically resets and receives Branch B's
    // payloads when another client appends a live `branch.switched` back to Branch B (r27).
    let mut passive_ws = connect(&url).await;
    write(
        &mut passive_ws,
        json!({"type":"subscribe_thread","subId":"sub_passive","threadId":id,"compactWindow":true}),
    )
    .await;
    let caught_up_before_switch =
        read_until(&mut passive_ws, |f| f["type"] == "thread_caught_up").await;
    let cursor_before_switch = caught_up_before_switch["cursor"].clone();
    let switched = host
        .store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("r27")),
                previous_head_run_id: Some(RunId::new("r1")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    let _ = host
        .lines
        .send(ThreadLive::Line(Arc::new(switched.lines[0].clone())));
    let (mut saw_reset, mut saw_r27_input, mut saw_r27_reply) = (false, false, false);
    let cursor_after_switch = loop {
        let f = read(&mut passive_ws).await;
        if f["type"] == "thread_reset" {
            saw_reset = true;
        } else if f["type"] == "thread_event" {
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "in27" {
                saw_r27_input = true;
            }
            if line["type"] == "item.completed" && line["runId"] == "r27" {
                saw_r27_reply = true;
            }
        } else if f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                if line["type"] == "input.accepted" && line["inputId"] == "in27" {
                    saw_r27_input = true;
                }
                if line["type"] == "item.completed" && line["runId"] == "r27" {
                    saw_r27_reply = true;
                }
            }
        } else if f["type"] == "thread_caught_up" {
            break f["cursor"].clone();
        }
    };
    assert!(
        saw_reset && saw_r27_input && saw_r27_reply,
        "passive sparse subscriber must reset and receive switched branch payloads: reset={saw_reset} in27={saw_r27_input} reply27={saw_r27_reply}"
    );

    // Cursor resume that missed a `branch.switched` must reset and rebuild Branch B (never replay as delta).
    let mut resume_missed_ws = connect(&url).await;
    write(
        &mut resume_missed_ws,
        json!({"type":"subscribe_thread","subId":"sub_resume_missed","threadId":id,"after":cursor_before_switch,"compactWindow":true}),
    )
    .await;
    let (mut missed_reset, mut missed_in27, mut missed_reply27) = (false, false, false);
    loop {
        let f = read(&mut resume_missed_ws).await;
        if f["type"] == "thread_reset" {
            missed_reset = true;
        } else if f["type"] == "thread_event" {
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "in27" {
                missed_in27 = true;
            }
            if line["type"] == "item.completed" && line["runId"] == "r27" {
                missed_reply27 = true;
            }
        } else if f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                if line["type"] == "input.accepted" && line["inputId"] == "in27" {
                    missed_in27 = true;
                }
                if line["type"] == "item.completed" && line["runId"] == "r27" {
                    missed_reply27 = true;
                }
            }
        } else if f["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        missed_reset && missed_in27 && missed_reply27,
        "cursor resume across missed branch.switched must reset and deliver Branch B: reset={missed_reset} in27={missed_in27} reply27={missed_reply27}"
    );

    // Cursor resume at exact cursor (0 deltas) must preserve sparse/reset-on-switch status, AND a
    // subsequent atomic `BranchSwitched` + `InputAccepted` before `run.started` (withheld permit)
    // must reset and include BOTH the target ancestor (`in1`) AND the unassigned edit input (`in_edit`).
    let mut resume_live_ws = connect(&url).await;
    write(
        &mut resume_live_ws,
        json!({"type":"subscribe_thread","subId":"sub_resume_live","threadId":id,"after":cursor_after_switch,"compactWindow":true}),
    )
    .await;
    let _ = read_until(&mut resume_live_ws, |f| f["type"] == "thread_caught_up").await;
    let edit_rewind = host
        .store
        .append(
            &id,
            vec![
                LogEvent::BranchSwitched(Box::new(BranchSwitched {
                    active_head_run_id: Some(RunId::new("r1")),
                    previous_head_run_id: Some(RunId::new("r27")),
                    rewound_before_run_id: Some(RunId::new("r2")),
                    execution_mode: BranchExecutionMode::ContextCarryover,
                    engine_ref: None,
                    restored_checkpoint_turn: None,
                })),
                LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("in_edit_withheld"),
                    client_request_id: "cr_edit_withheld".into(),
                    from: InputSource::User,
                    text: "edited prompt while run permit is withheld".into(),
                    mode: InputMode::Steer,
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    starts_run: true,
                    kind: None,
                    source: None,
                    request_hash: None,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                }),
            ],
        )
        .unwrap();
    for line in &edit_rewind.lines {
        let _ = host.lines.send(ThreadLive::Line(Arc::new(line.clone())));
    }
    let (mut live_reset, mut live_in1, mut live_edit) = (false, false, false);
    loop {
        let f = read(&mut resume_live_ws).await;
        if f["type"] == "thread_reset" {
            live_reset = true;
        } else if f["type"] == "thread_event" {
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "in1" {
                live_in1 = true;
            }
            if line["type"] == "input.accepted" && line["inputId"] == "in_edit_withheld" {
                live_edit = true;
            }
        } else if f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                if line["type"] == "input.accepted" && line["inputId"] == "in1" {
                    live_in1 = true;
                }
                if line["type"] == "input.accepted" && line["inputId"] == "in_edit_withheld" {
                    live_edit = true;
                }
            }
        } else if f["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        live_reset && live_in1 && live_edit,
        "resumed subscriber must reset on live edit-and-resend and include pending unassigned input before run.started: reset={live_reset} in1={live_in1} edit={live_edit}"
    );
}

#[tokio::test]
async fn live_branch_switch_after_600_lines_resets_trimmed_compact_subscriber() {
    use goat2_contracts::{
        Actor, BranchExecutionMode, BranchSwitched, CreationSource, EngineConfig, FollowUpMode,
        InputAccepted, InputId, InputMode, InputSource, ItemCompleted, ItemId, ModelSelection,
        ProviderInstanceId, RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadCreated,
        ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
    };
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("thr_branch_evict_600");
    let ts = "2026-12-16T00:00:00Z".to_owned();
    host.store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "evict 600".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    provider_instance_id: ProviderInstanceId::new("codex"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-6.1-terra".into(),
                        options: None,
                    },
                    cwd: "/tmp/p".into(),
                    runtime_mode: RuntimeMode::FullAccess,
                    interaction_mode: None,
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    host.store
        .append(
            &id,
            vec![
                LogEvent::InputAccepted(InputAccepted {
                    input_id: InputId::new("inA"),
                    client_request_id: "cA".into(),
                    from: InputSource::User,
                    text: "promptA".into(),
                    mode: InputMode::Steer,
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    starts_run: true,
                    kind: None,
                    source: None,
                    request_hash: None,
                    created_by: Some(Actor::User),
                    sender_thread_id: None,
                    creation_source: Some(CreationSource::Web),
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                }),
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("rA"),
                    input_ids: vec![InputId::new("inA")],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: RunId::new("rA"),
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                    item: TurnItem {
                        id: ItemId::new("mA"),
                        thread_id: id.clone(),
                        run_id: Some(RunId::new("rA")),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 1,
                        status: TurnItemStatus::Completed,
                        title: None,
                        started_at: Some(ts.clone()),
                        completed_at: Some(ts.clone()),
                        updated_at: ts.clone(),
                        body: TurnItemBody::AssistantMessage {
                            message_id: "mA".into(),
                            text: "replyA".into(),
                            streaming: false,
                            phase: None,
                            delivery: None,
                            attachments: None,
                        },
                    },
                })),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("rA"),
                    outcome: RunOutcome::Completed,
                    token_usage: None,
                    reason: None,
                    stopped_by: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();

    // Subscribe while the thread is small (seq 1..5 -> full fresh replay, reset_on_branch_switch=false).
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"sub_mobile","threadId":id,"compactWindow":true}),
    )
    .await;
    let _ = read_until(&mut ws, |f| f["type"] == "thread_caught_up").await;

    // Stream >550 lines on Branch B (crossing mobile's 600-line eviction cap), then switch back to A.
    let mut events = vec![
        LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: None,
            previous_head_run_id: Some(RunId::new("rA")),
            rewound_before_run_id: Some(RunId::new("rA")),
            execution_mode: BranchExecutionMode::FreshRoot,
            engine_ref: None,
            restored_checkpoint_turn: None,
        })),
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new("inB"),
            client_request_id: "cB".into(),
            from: InputSource::User,
            text: "promptB".into(),
            mode: InputMode::Steer,
            attachments: Vec::new(),
            context_records: Vec::new(),
            starts_run: true,
            kind: None,
            source: None,
            request_hash: None,
            created_by: Some(Actor::User),
            sender_thread_id: None,
            creation_source: Some(CreationSource::Web),
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new("rB"),
            input_ids: vec![InputId::new("inB")],
            generation: 2,
            engine_ref: None,
        }),
    ];
    for i in 0..610 {
        events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new("rB"),
            engine_locator: None,
            blob: None,
            full_item: None,
            item: TurnItem {
                id: ItemId::new(format!("mB_{i}")),
                thread_id: id.clone(),
                run_id: Some(RunId::new("rB")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: (i + 1) as u32,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(ts.clone()),
                completed_at: Some(ts.clone()),
                updated_at: ts.clone(),
                body: TurnItemBody::AssistantMessage {
                    message_id: format!("mB_{i}").into(),
                    text: format!("step {i}"),
                    streaming: false,
                    phase: None,
                    delivery: None,
                    attachments: None,
                },
            },
        })));
    }
    events.push(LogEvent::RunFinished(RunFinished {
        run_id: RunId::new("rB"),
        outcome: RunOutcome::Completed,
        token_usage: None,
        reason: None,
        stopped_by: None,
        model_unavailable: None,
    }));
    let b_batch = host.store.append(&id, events).unwrap();
    let switch_back = host
        .store
        .append(
            &id,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("rA")),
                previous_head_run_id: Some(RunId::new("rB")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    for line in &b_batch.lines {
        let _ = host.lines.send(ThreadLive::Line(Arc::new(line.clone())));
    }
    let _ = host
        .lines
        .send(ThreadLive::Line(Arc::new(switch_back.lines[0].clone())));

    let (mut saw_reset, mut saw_in_a, mut saw_reply_a, mut replay_line_count) =
        (false, false, false, 0usize);
    loop {
        let f = read(&mut ws).await;
        if f["type"] == "thread_reset" {
            saw_reset = true;
            replay_line_count = 0;
        } else if saw_reset && f["type"] == "thread_event" {
            replay_line_count += 1;
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "inA" {
                saw_in_a = true;
            }
            if line["type"] == "item.completed" && line["runId"] == "rA" {
                saw_reply_a = true;
            }
        } else if saw_reset && f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                replay_line_count += 1;
                if line["type"] == "input.accepted" && line["inputId"] == "inA" {
                    saw_in_a = true;
                }
                if line["type"] == "item.completed" && line["runId"] == "rA" {
                    saw_reply_a = true;
                }
            }
        } else if saw_reset && f["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        saw_reset && saw_in_a && saw_reply_a && replay_line_count <= 500,
        "trimmed compact subscriber must reset on live switch past 500 seqs and deliver <=500 lines with Branch A: reset={saw_reset} inA={saw_in_a} replyA={saw_reply_a} lines={replay_line_count}"
    );

    // Also verify desktop (`compactWindow: false`) caps branched replays below web's 1500-line
    // `MAX_LIVE_THREAD_LINES` ceiling (<= 1200 lines) while keeping Branch A intact.
    let mut extra_b = Vec::new();
    for i in 610..1550 {
        extra_b.push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new("rB"),
            engine_locator: None,
            blob: None,
            full_item: None,
            item: TurnItem {
                id: ItemId::new(format!("mB_{i}")),
                thread_id: id.clone(),
                run_id: Some(RunId::new("rB")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: (i + 1) as u32,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(ts.clone()),
                completed_at: Some(ts.clone()),
                updated_at: ts.clone(),
                body: TurnItemBody::AssistantMessage {
                    message_id: format!("mB_{i}").into(),
                    text: format!("step {i}"),
                    streaming: false,
                    phase: None,
                    delivery: None,
                    attachments: None,
                },
            },
        })));
    }
    host.store.append(&id, extra_b).unwrap();
    let mut desktop_ws = connect(&url).await;
    write(
        &mut desktop_ws,
        json!({"type":"subscribe_thread","subId":"sub_desktop_1500","threadId":id,"compactWindow":false}),
    )
    .await;
    let (mut desktop_in_a, mut desktop_reply_a, mut desktop_lines) = (false, false, 0usize);
    loop {
        let f = read(&mut desktop_ws).await;
        if f["type"] == "thread_event" {
            desktop_lines += 1;
            let line = &f["line"];
            if line["type"] == "input.accepted" && line["inputId"] == "inA" {
                desktop_in_a = true;
            }
            if line["type"] == "item.completed" && line["runId"] == "rA" {
                desktop_reply_a = true;
            }
        } else if f["type"] == "thread_event_batch" {
            for line in f["lines"].as_array().into_iter().flatten() {
                desktop_lines += 1;
                if line["type"] == "input.accepted" && line["inputId"] == "inA" {
                    desktop_in_a = true;
                }
                if line["type"] == "item.completed" && line["runId"] == "rA" {
                    desktop_reply_a = true;
                }
            }
        } else if f["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        desktop_in_a && desktop_reply_a && desktop_lines <= 1_200,
        "desktop branched replay must stay <= 1200 lines (below web MAX_LIVE_THREAD_LINES=1500) and keep Branch A: inA={desktop_in_a} replyA={desktop_reply_a} lines={desktop_lines}"
    );
}

#[tokio::test]
async fn compact_fleet_tracks_home_without_membership_changes() {
    let (_dir, host, url) = setup().await;
    let publish = |home: Option<&str>, fallback: Option<&str>| {
        let mut snapshot = json!({"machines":[]});
        if let Some(node) = home {
            snapshot["home"] = json!({"nodeId":node,"voterCount":1});
        }
        if let Some(node) = fallback {
            snapshot["controlPlane"] =
                json!({"state":"healthy","homeNodeId":node,"voterNodeIds":[node]});
        }
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(serde_json::from_value(snapshot).unwrap()));
        host.host_status_tick.send_modify(|n| *n += 1);
    };
    publish(Some("desk-a"), Some("desk-b"));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_fleet_summary","subId":"home"}),
    )
    .await;
    let summary = read_until(&mut ws, |f| f["type"] == "fleet_summary").await;
    assert_eq!(summary["homeNodeId"], "desk-a");
    for (seq, home, fallback, expected) in [
        (2, None, Some("desk-b"), json!("desk-b")),
        (3, None, None, json!(null)),
        (4, Some("desk-a"), None, json!("desk-a")),
    ] {
        publish(home, fallback);
        let delta = read_until(&mut ws, |f| f["type"] == "fleet_delta").await;
        assert_eq!(delta["seq"], seq);
        assert_eq!(delta.get("homeNodeId"), Some(&expected));
        assert!(delta.get("updated").is_none() && delta.get("removed").is_none());
    }
}

/// Subscriptions waiting for a client that stopped reading each looked at the queue every 10 ms.
#[tokio::test(start_paused = true)]
async fn subscriptions_waiting_for_room_sleep_until_the_client_reads() {
    use futures_util::FutureExt as _;
    use std::task::{Context, Wake, Waker};
    #[derive(Default)]
    struct Wakes(AtomicUsize);
    impl Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let (raw_tx, rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, 1_000);
    tx.queued.store(900, Ordering::SeqCst);
    let subs: Vec<Tx> = (0..30).map(|_| tx.for_subscription()).collect();
    subs.iter().for_each(Tx::mark_behind);
    let wakes = Arc::new(Wakes::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    let mut waits: Vec<_> = subs.iter().map(|sub| sub.wait_drained().boxed()).collect();
    for _ in 0..1_000 {
        for wait in &mut waits {
            assert!(wait.poll_unpin(&mut cx).is_pending());
        }
        if wakes.0.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::advance(Duration::from_millis(10)).await;
    }
    assert_eq!(
        wakes.0.load(Ordering::SeqCst),
        0,
        "ten idle seconds wake nobody"
    );
    // Still over half: not yet.
    tx.release(300);
    assert!(
        waits
            .iter_mut()
            .all(|wait| wait.poll_unpin(&mut cx).is_pending())
    );
    tx.release(200);
    assert!(
        waits
            .iter_mut()
            .all(|wait| wait.poll_unpin(&mut cx).is_ready())
    );
    assert!(subs.iter().all(|sub| !sub.behind()), "each sends again");
    // A closed connection ends the wait too.
    tx.queued.store(900, Ordering::SeqCst);
    let mut wait = subs[0].wait_drained().boxed();
    assert!(wait.poll_unpin(&mut cx).is_pending());
    drop(rx);
    assert!(wait.poll_unpin(&mut cx).is_ready());
}

#[test]
fn cursor_resume_uses_card_fold_without_disk_scan_when_upto_equals_last() {
    struct PageCountingStore {
        inner: Arc<LaneAStore>,
        page_cursor: AtomicUsize,
    }
    impl ThreadStore for PageCountingStore {
        fn index_epoch(&self) -> Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            created: goat2_contracts::ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, created)
        }
        fn append(
            &self,
            id: &ThreadId,
            events: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn card_and_fold(
            &self,
            id: &ThreadId,
        ) -> Option<(goat2_contracts::ThreadCard, goat2_contracts::Fold)> {
            self.inner.card_and_fold(id)
        }
        fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(&self, after: Option<&CardCursor>) -> crate::store::CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            self.inner.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
            self.inner.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
            self.inner.read_page(id, before, limit)
        }
        fn read_page_cursor(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
            self.page_cursor.fetch_add(1, Ordering::SeqCst);
            self.inner.read_page_cursor(id, before, limit)
        }
        fn read_page_sized(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            blob: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let raw = Arc::new(LaneAStore::open_unsynced(dir.path()).unwrap().0);
    let id = ThreadId::new("thr_replay_fast");
    let created: goat2_contracts::ThreadCreated = serde_json::from_value(json!({
        "kind": "user",
        "title": "Replay fast path",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test-model"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        },
        "followUpMode": "steer"
    }))
    .unwrap();
    raw.create(&id, created).unwrap();
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    raw.append(
        &id,
        vec![
            ev(json!({
                "type": "input.accepted",
                "inputId": "in-1",
                "from": {"kind": "user"},
                "mode": "followup",
                "text": "hello",
                "attachments": [],
                "clientRequestId": "cr-1",
                "startsRun": false
            })),
            ev(json!({
                "type": "run.started",
                "runId": "run-1",
                "inputIds": ["in-1"],
                "generation": 1,
                "engineRef": {"driver": "codex", "id": "c-1"}
            })),
            ev(json!({
                "type": "run.finished",
                "runId": "run-1",
                "outcome": "completed"
            })),
            ev(json!({
                "type": "thread.changed",
                "title": "Updated after checkpoint"
            })),
        ],
    )
    .unwrap();
    let (card, fold) = raw.card_and_fold(&id).unwrap();
    let counting = PageCountingStore {
        inner: raw.clone(),
        page_cursor: AtomicUsize::new(0),
    };
    let cursor_at_head = ThreadCursor {
        epoch: card.epoch.clone(),
        seq: card.applied_seq,
    };
    let res_head = super::replay::replay_once(
        &counting,
        &id,
        Some(cursor_at_head),
        None,
        super::replay::TailBudget::default(),
    )
    .unwrap();
    assert_eq!(
        counting.page_cursor.load(Ordering::SeqCst),
        0,
        "cursor resume at head must reuse card_fold without disk scan"
    );
    assert_eq!(res_head.native.last_settled, fold.last_settled_turn_id);
    assert_eq!(res_head.native.from, fold.native_agents_from);

    let cursor_before_tail = ThreadCursor {
        epoch: card.epoch.clone(),
        seq: card.applied_seq - 1,
    };
    let res_delta = super::replay::replay_once(
        &counting,
        &id,
        Some(cursor_before_tail),
        None,
        super::replay::TailBudget::default(),
    )
    .unwrap();
    assert_eq!(
        counting.page_cursor.load(Ordering::SeqCst),
        0,
        "cursor resume with delta ending at last must reuse card_fold without disk scan"
    );
    assert_eq!(res_delta.lines.len(), 1);
    assert_eq!(res_delta.native.last_settled, fold.last_settled_turn_id);
}

#[tokio::test]
async fn fleet_cache_shares_arc_per_tick_reuses_arc_on_unchanged_tick_and_bypasses_gen_zero() {
    let (_dir, host, _url) = setup().await;
    let make = |running: u32| goat2_contracts::FleetSnapshot {
        machines: vec![test_fleet_machine("node-a", "Node A", running, 0, 10)],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    };
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(make(1)));
    let cache = FleetCache::default();

    // gen == 0 bypasses cache so mutations without ticking stay fresh.
    host.fleet_calls.store(0, Ordering::SeqCst);
    let g0_a = cache.get(host.as_ref(), 0, false).unwrap().unwrap();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(make(2)));
    let g0_b = cache.get(host.as_ref(), 0, false).unwrap().unwrap();
    assert_ne!(*g0_a, *g0_b);
    assert_eq!(host.fleet_calls.load(Ordering::SeqCst), 2);

    // gen == 1 builds once and shares the exact Arc across summary & full subscribers.
    host.fleet_calls.store(0, Ordering::SeqCst);
    let s1 = cache.get(host.as_ref(), 1, false).unwrap().unwrap();
    let s2 = cache.get(host.as_ref(), 1, false).unwrap().unwrap();
    assert!(Arc::ptr_eq(&s1, &s2));
    let p1 = cache.get(host.as_ref(), 1, true).unwrap().unwrap();
    let p2 = cache.get(host.as_ref(), 1, true).unwrap().unwrap();
    assert!(Arc::ptr_eq(&p1, &p2));
    assert_eq!(
        host.fleet_calls.load(Ordering::SeqCst),
        1,
        "multiple fleet/summary subscribers at same status_gen must call host.fleet() once"
    );

    // gen == 2 with value-identical snapshot advances gen and reuses the exact same Arc.
    let s3 = cache.get(host.as_ref(), 2, false).unwrap().unwrap();
    assert!(Arc::ptr_eq(&s1, &s3));
    let p3 = cache.get(host.as_ref(), 2, true).unwrap().unwrap();
    assert!(Arc::ptr_eq(&p1, &p3));

    // gen == 3 with unchanged `base` but changed `offload_target_facts` refreshes `with_plans`
    // while keeping `base` Arc reused for summary subscribers (Review P1-3).
    let mut overloaded = test_fleet_machine("node-a", "Node A", 10, 0, 10);
    if let Some(sample) = overloaded.sample.as_mut() {
        sample.pressure.level = goat2_contracts::HostPressureLevel::Critical;
        sample.load_per_core = Some(4.0);
    }
    let mut target = test_fleet_machine("node-b", "Node B", 0, 0, 10);
    if let Some(sample) = target.sample.as_mut() {
        sample.load_per_core = Some(0.1);
        sample.disk.available_bytes = 200_u64 * 1_073_741_824;
    }
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: vec![overloaded, target],
        alerts: Vec::new(),
        control_plane: None,
        home: None,
        relay: None,
    }));
    {
        let mut facts = host.offload_facts.lock().unwrap();
        facts.insert(
            "node-b".into(),
            goat2_host_service::offload_fleet::OffloadTargetFacts {
                drain_state: goat2_fleet::admission::DrainState::Active,
                provider_ready: true,
            },
        );
    }
    let base_before = cache.get(host.as_ref(), 3, false).unwrap().unwrap();
    let plan_before = cache.get(host.as_ref(), 3, true).unwrap().unwrap();
    // Flip node-b to Draining without modifying `fleet_snapshot` (base stays value-identical).
    {
        let mut facts = host.offload_facts.lock().unwrap();
        facts.insert(
            "node-b".into(),
            goat2_host_service::offload_fleet::OffloadTargetFacts {
                drain_state: goat2_fleet::admission::DrainState::Draining,
                provider_ready: true,
            },
        );
    }
    let base_after = cache.get(host.as_ref(), 4, false).unwrap().unwrap();
    let plan_after = cache.get(host.as_ref(), 4, true).unwrap().unwrap();
    assert!(
        Arc::ptr_eq(&base_before, &base_after),
        "unchanged base still reuses Arc for fleet_summary"
    );
    assert!(
        !Arc::ptr_eq(&plan_before, &plan_after),
        "changed offload_target_facts on unchanged base must refresh with_plans"
    );
    assert_ne!(
        plan_before.machines[0]
            .sample
            .as_ref()
            .and_then(|s| s.offload_plan.as_ref()),
        plan_after.machines[0]
            .sample
            .as_ref()
            .and_then(|s| s.offload_plan.as_ref()),
    );
    // Tick again with no further change: `with_plans` reuses `plan_after` Arc cleanly.
    let plan_same = cache.get(host.as_ref(), 5, true).unwrap().unwrap();
    assert!(Arc::ptr_eq(&plan_after, &plan_same));

    // gen == 6 with changed snapshot updates the Arc; stale gen == 1 call never overwrites gen == 6.
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(make(5)));
    let s4 = cache.get(host.as_ref(), 6, false).unwrap().unwrap();
    assert!(!Arc::ptr_eq(&s1, &s4));
    let _stale = cache.get(host.as_ref(), 1, false).unwrap().unwrap();
    let after_stale = cache.get(host.as_ref(), 6, false).unwrap().unwrap();
    assert!(Arc::ptr_eq(&s4, &after_stale));
}

#[tokio::test]
async fn send_child_keys_and_resumed_cards_answer_avoid_redundant_full_store_scans() {
    struct CountingStore {
        inner: Arc<LaneAStore>,
        full_cards: AtomicUsize,
        by_ids: AtomicUsize,
        after_none: AtomicUsize,
    }
    impl ThreadStore for CountingStore {
        fn create(
            &self,
            id: &ThreadId,
            c: ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, c)
        }
        fn append(
            &self,
            id: &ThreadId,
            e: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, e)
        }
        fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn cards(&self) -> Vec<ThreadCard> {
            self.full_cards.fetch_add(1, Ordering::SeqCst);
            self.inner.cards()
        }
        fn cards_by_ids(&self, ids: &[ThreadId]) -> Vec<ThreadCard> {
            self.by_ids.fetch_add(1, Ordering::SeqCst);
            self.inner.cards_by_ids(ids)
        }
        fn cards_after(&self, a: Option<&CardCursor>) -> crate::store::CardsAfter {
            if a.is_none() {
                self.after_none.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.cards_after(a)
        }
        fn subscribe_cards(
            &self,
            a: Option<&CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(a)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            self.inner.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
            self.inner.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
            self.inner.read_page(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            b: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, b)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn index_epoch(&self) -> Epoch {
            self.inner.index_epoch()
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    let (_dir, host, _url) = setup().await;
    let mut ids = Vec::new();
    for i in 0..5 {
        let tid = ThreadId::from(format!("child-{i}"));
        let mut c = created();
        c.title = format!("Child {i}");
        host.store.create(&tid, c).unwrap();
        ids.push(tid);
    }
    let cursor = host.store.cards_after(None).cursor;
    let counting = Arc::new(CountingStore {
        inner: host.store.clone(),
        full_cards: AtomicUsize::new(0),
        by_ids: AtomicUsize::new(0),
        after_none: AtomicUsize::new(0),
    });
    *host.store_override.lock().unwrap() = Some(counting.clone());
    let ws_host: Arc<dyn WsHost> = host.clone();

    // 1. send_child_keys_raw uses targeted cards_by_ids (0 full cards() scans).
    let (sender, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 64 << 20).for_subscription();
    cards_remote::send_child_keys_raw(
        &ws_host,
        None,
        &tx.unbounded(),
        "sub1",
        vec![(None, ids[3].clone()), (None, ids[1].clone())],
    );
    assert_eq!(counting.full_cards.load(Ordering::SeqCst), 0);
    assert_eq!(counting.by_ids.load(Ordering::SeqCst), 1);
    let mut got = Vec::new();
    while let Ok(out) = rx.try_recv() {
        let v: Value = serde_json::from_str(&out.into_text()).unwrap();
        got.push(v["card"]["id"].as_str().unwrap().to_owned());
    }
    assert_eq!(got, vec!["child-1".to_owned(), "child-3".to_owned()]);

    // 2. Repeated resumed cards_answer calls run the cold unread full-store scan at most once.
    let warmed = AtomicBool::new(false);
    for attempt in 0..3 {
        let (sender, _rx) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 64 << 20).for_subscription();
        let mut client = CardsClient {
            local_management: true,
            cursor: Some(cursor.clone()),
            bots: HashSet::new(),
            policy: None,
            pages: None,
            held: push::HeldCards::default(),
            local_sent: None,
            known: None,
            whole_next: true,
            pages_due: None,
        };
        cards_answer(
            &ws_host,
            &tx.unbounded(),
            &format!("sub-{attempt}"),
            &mut client,
            None,
            Some(&warmed),
        )
        .await;
    }
    assert!(warmed.load(Ordering::Acquire));
    assert_eq!(
        counting.after_none.load(Ordering::SeqCst),
        1,
        "cold unread full-store scan must run at most once across repeated resumed reconnects"
    );
}
