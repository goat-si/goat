//! Slack on the host (S4a): the `slack_channel` settings command, the in-process Socket Mode bridge
//! ([super::slack_transport]), inbound Slack messages into per-conversation bot threads,
//! and the bot's notifications back out through the durable outbox.
//!
//! Inbound: the transport hands each routed message over as a `slack_inbound` event; the host admits
//! it ([SlackChannelManager::admit_event]: lease fence, own-message guard, `linked` auth, dedup
//! check), appends it to the conversation's bot thread under a client request id derived from
//! the Slack message (so a redelivery is the same input), records the dedup keys, and only then
//! answers `ok: true`; the transport ACKs Slack after that answer. A failure answers `ok: false` and
//! Slack redelivers.
//!
//! Outbound: every `user.notified` line in a conversation thread becomes outbox rows (3,500-unit
//! chunks, idempotent per line); a flush loop posts them through the transport. A post whose outcome
//! is unknown (timeout, dropped connection, transport lost mid-request) is recorded `ambiguous` and
//! never sent again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ParentRef, ReplyAddress, SlackChannelOp, SlackChannelResult, SlackConnectionConfig,
    SlackConnectionStatus, ThreadId, ThreadKind,
};
use goat2_host_channels::slack::conversations::{SlackConversation, SlackConversationStore};
use goat2_host_channels::slack::lease::InMemoryControlLeaseBackend;
use goat2_host_channels::slack::{
    AcceptedSlackInput, SlackChannelManager, SlackConfigureRequest, SlackInboundEvent,
    SlackIngestOutcome, SlackLeaseRenewOutcome, SlackManagerError, tools,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::api::{CardUpdate, CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{NewThread, ask, create_thread, engine_config};
use crate::store::StoreError;
use goat2_host_channels::slack_agent::live::{SlackHop, SlackLive, SlackLiveState};
#[cfg(test)]
use goat2_host_channels::slack_bridge::delivery_of;
use goat2_host_channels::slack_bridge::{HelperVerifier, REQUEST_TIMEOUT, TransportSlot, post};
pub use goat2_host_channels::slack_bridge::{
    TransportFactory, slack_factory, slack_factory_checked,
};
use goat2_host_channels::slack_transport::{SlackBridgeEvent, SlackTransportError};

use goat2_host_channels::app_event_sink::AppEventSinkSlot;
use goat2_host_channels::slack::SLACK_OWNER_ACCOUNT_ID as OWNER_ACCOUNT_ID;
/// The default Slack connection (the settings page edits one workspace).
pub use goat2_host_channels::slack_oauth::DEFAULT_SLACK_CONNECTION_ID as DEFAULT_CONNECTION_ID;
const LINK_CODE_TTL_MS: u64 = 15 * 60 * 1000;
const LEASE_RENEW_EVERY: Duration = Duration::from_secs(5);
const FLUSH_EVERY: Duration = Duration::from_secs(2);
const FLUSH_BATCH: usize = 20;
const RESTART_AFTER_EXIT: Duration = Duration::from_secs(5);
/// How long host shutdown, once the bridges are stopped, waits for the Slack tasks it aborted and
/// the store reads they started to end and let go of what they hold (the host, and with it the
/// thread store and its lock).
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
const MAIN_BOT: &str = "goat";

struct Bridge {
    lease_seq: u64,
    tasks: Vec<JoinHandle<()>>,
}

/// Slack state of one host.
pub struct SlackRuntime {
    manager: Arc<SlackChannelManager>,
    conversations: Arc<SlackConversationStore>,
    holder: String,
    slot: Arc<TransportSlot>,
    bridges: Mutex<HashMap<String, Bridge>>,
    flush: Arc<Notify>,
    /// Set when [shutdown] takes the runtime: no restart, bridge start or new task after it.
    closing: std::sync::atomic::AtomicBool,
    /// Set first thing at host shutdown ([fence_bridge_starts]): no bridge start or restart after
    /// it, while running bridges keep posting until [shutdown] stops them.
    bridges_fenced: std::sync::atomic::AtomicBool,
    /// Connections with a restart scheduled (at most one each).
    restarting: Mutex<std::collections::HashSet<String>>,
    restart_delay_ms: std::sync::atomic::AtomicU64,
    /// One bridge start at a time, so a start never tears down another start's bridge.
    bridge_ops: tokio::sync::Mutex<()>,
    /// One outbound scan at a time, so two card updates never queue the same lines twice.
    outbound: tokio::sync::Mutex<()>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Tasks aborted and not yet seen to end ([SlackRuntime::retire]). An aborted task drops what
    /// it holds (a Host clone among them) only once it is polled again; shutdown joins them all.
    retired: Mutex<Vec<JoinHandle<()>>>,
    /// Blocking reads of the host's thread store in flight ([SlackRuntime::reading_store]). Each
    /// holds the store, and with it its lock, until it returns, even after the task that started
    /// it was aborted; shutdown waits for them.
    store_reads: Arc<std::sync::atomic::AtomicUsize>,
    /// Slack's agent surface: targets, streams, request cards ([agent]).
    agent: Arc<agent::AgentState>,
    /// The followed conversations: status, progress message, Stop, streams ([live]).
    live: SlackLiveState,
    /// Unregisters the outbound secret egress hold observer when the runtime shuts down.
    egress_observer: Mutex<Option<goat2_host_secrets::EgressHoldObserverGuard>>,
}

/// One blocking read of the host's thread store in flight. It owns the store handle the read
/// uses and lets go of it before it stops being counted, on every path (an unwind included).
pub(super) struct StoreRead {
    store: Option<Arc<dyn crate::store::ThreadStore>>,
    count: Arc<std::sync::atomic::AtomicUsize>,
}

impl StoreRead {
    pub(super) fn store(&self) -> &Arc<dyn crate::store::ThreadStore> {
        self.store.as_ref().expect("held until drop")
    }
}

impl Drop for StoreRead {
    fn drop(&mut self) {
        drop(self.store.take());
        self.count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl SlackRuntime {
    /// True when this host has a Slack transport factory.
    pub fn serves(&self) -> bool {
        self.slot.serves()
    }

    pub fn manager(&self) -> &Arc<SlackChannelManager> {
        &self.manager
    }

    pub fn conversations(&self) -> &Arc<SlackConversationStore> {
        &self.conversations
    }

    pub fn holder(&self) -> &str {
        &self.holder
    }

    pub(crate) fn running_lease(&self, connection_id: &str) -> Option<u64> {
        self.bridges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(connection_id)
            .map(|b| b.lease_seq)
    }

    /// The `slack.*` agent tools on this host's running connections ([tools]).
    pub fn tools(&self) -> tools::SlackToolRuntime<'_> {
        let bridges = self
            .bridges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let running = bridges.iter().map(|(id, b)| (id.clone(), b.lease_seq));
        tools::SlackToolRuntime::new(&self.manager, &*self.slot, &self.agent, running)
    }

    fn closing(&self) -> bool {
        self.closing.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn refuses_bridges(&self) -> bool {
        self.closing()
            || self
                .bridges_fenced
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn reading_store(&self, store: Arc<dyn crate::store::ThreadStore>) -> StoreRead {
        self.store_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        StoreRead {
            store: Some(store),
            count: self.store_reads.clone(),
        }
    }

    /// Aborts `tasks` and keeps them for shutdown to join. Called in the same step that takes
    /// them out of the runtime (no await in between), so an abort of the caller can never lose them.
    pub(super) fn retire(&self, tasks: impl IntoIterator<Item = JoinHandle<()>>) {
        let mut retired = self
            .retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        retired.retain(|task| !task.is_finished());
        for task in tasks {
            task.abort();
            retired.push(task);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_restart_delay(&self, delay: Duration) {
        self.restart_delay_ms.store(
            delay.as_millis() as u64,
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    /// Runs `work` as a task the runtime owns (aborted at shutdown); refused once closing.
    pub(crate) fn spawn_owned(
        &self,
        work: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> bool {
        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closing() {
            return false;
        }
        tasks.retain(|task| !task.is_finished());
        tasks.push(tokio::spawn(work));
        true
    }

    fn running(&self) -> Vec<String> {
        self.bridges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }
}

impl goat2_host_core::channels::slack_runtime::SlackRuntimeHandle for SlackRuntime {
    fn as_any_arc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }

    fn serves(&self) -> bool {
        SlackRuntime::serves(self)
    }

    fn manager(&self) -> &Arc<SlackChannelManager> {
        SlackRuntime::manager(self)
    }

    fn holder(&self) -> &str {
        SlackRuntime::holder(self)
    }

    fn tools(&self) -> tools::SlackToolRuntime<'_> {
        SlackRuntime::tools(self)
    }
}

fn downcast_handle(
    handle: Arc<dyn goat2_host_core::channels::slack_runtime::SlackRuntimeHandle>,
) -> Option<Arc<SlackRuntime>> {
    handle.as_any_arc().downcast::<SlackRuntime>().ok()
}

/// Live progress of this host's personal-bot conversations.
fn live(host: &Host, rt: &Arc<SlackRuntime>) -> SlackLive {
    let (leases, scan) = (rt.clone(), (host.clone(), rt.clone()));
    SlackLive {
        state: rt.live.clone(),
        hop: SlackHop::personal(rt.slot.clone(), move |id| leases.running_lease(id)),
        agent: rt.agent.clone(),
        manager: rt.manager.clone(),
        conversations: Some(rt.conversations.clone()),
        sink: host.channel_sink(),
        scan: Arc::new(move |thread| {
            let (host, rt) = scan.clone();
            let owner = rt.clone();
            owner.spawn_owned(async move { flow::scan_thread(&host, &rt, thread.as_str()).await });
        }),
    }
}

/// The host's Slack runtime, when it opened.
pub fn runtime(host: &Host) -> Option<Arc<SlackRuntime>> {
    let handle = host
        .bot_state()
        .lock_slack()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()?;
    downcast_handle(handle)
}

/// Hook (host start): open the Slack state, start the bridge of every enabled connection, and
/// follow conversation threads for replies.
pub(crate) fn start(host: &Host) {
    // A retired GOAT2_SLACK_NATIVE that asks for the removed engine helper is refused (Node Exit EH-2).
    let check =
        goat2_engine_api::retired_switch::check_env(goat2_engine_api::retired_switch::SLACK);
    install(host, Some(slack_factory_checked(check)));
}

/// [start] with an explicit transport factory (tests pass a fake transport).
pub(crate) fn install(host: &Host, factory: Option<TransportFactory>) -> Option<Arc<SlackRuntime>> {
    install_with_factory(host, move |_| factory)
}

fn install_with_factory(
    host: &Host,
    factory: impl FnOnce(AppEventSinkSlot) -> Option<TransportFactory>,
) -> Option<Arc<SlackRuntime>> {
    let rt = match open(host, factory) {
        Ok(rt) => rt,
        Err(err) => {
            tracing::warn!(%err, "Slack channel state did not open; Slack stays unavailable");
            return None;
        }
    };
    let old = host
        .bot_state()
        .lock_slack()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .replace(
            rt.clone() as Arc<dyn goat2_host_core::channels::slack_runtime::SlackRuntimeHandle>
        );
    if let Some(old) = old.and_then(downcast_handle) {
        abort_all(&old);
    }
    // Hydrate unlocked Vault secrets into the process-wide egress fingerprint registry at host
    // startup BEFORE Slack bridges or unified bot channels begin delivering outbound messages.
    let secrets_dir = host.options().data_dir.join("secrets");
    if secrets_dir.exists()
        && !goat2_host_secrets::is_vault_dir_hydrated(&secrets_dir)
        && let Err(err) = goat2_host_secrets::vault::ManagedSecretsVault::open(
            &secrets_dir,
            Arc::new(|| i64::try_from(now_ms()).unwrap_or(i64::MAX)),
        )
        && !matches!(
            err,
            goat2_host_secrets::vault::VaultError::Locked
                | goat2_host_secrets::vault::VaultError::Unavailable
        )
    {
        tracing::warn!(
            kind = err.kind(),
            "startup Vault egress fingerprint hydration failed"
        );
    }
    if rt.serves() {
        // The connections enabled when the host opened, read now (an in-memory read of the
        // restored state), so a connection saved later is started by its own command only.
        let enabled: Vec<String> = rt
            .manager
            .list_connections(now_ms())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.enabled && c.has_app_token)
            .map(|c| c.connection_id)
            .collect();
        let host = host.clone();
        let started = rt.clone();
        rt.spawn_owned(async move {
            for connection_id in enabled {
                if let Err(err) = start_bridge_if_idle(&host, &started, &connection_id, false).await
                {
                    tracing::warn!(connection = %connection_id, %err, "Slack bridge did not start");
                }
            }
        });
    }
    if host.bot_channels().is_some() {
        host.start_bot_channels();
    }
    Some(rt)
}

/// Hook (first thing at host shutdown): engines, checkpoints and bots stop before [shutdown], and
/// a restart falling due meanwhile must not start a bridge (a new lease) on a host going away.
pub(crate) fn fence_bridge_starts(host: &Host) {
    if let Some(rt) = runtime(host) {
        rt.bridges_fenced
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Hook (host shutdown): stop every bridge (leases released), close the transport, and return only
/// once no Slack task holds the host any more.
pub(crate) async fn shutdown(host: &Host) {
    // Taken: the host serves no Slack command after this, and the runtime (its state, its transport
    // slot) goes with its last task.
    let taken = host
        .bot_state()
        .lock_slack()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .and_then(downcast_handle);
    let Some(rt) = taken else {
        return;
    };
    // Drop the egress-hold observer and any pending replay closures immediately so they release
    // Host/channel runtime handles before store close.
    rt.egress_observer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    goat2_host_secrets::clear_egress_hold_replays();
    // Its tasks reach the host through the scans they start: they end first and are joined.
    rt.live.shutdown().await;
    // Under the tasks lock, so no task is added after this point; then the owned tasks
    // (restarts, handoffs, event loops) end before the bridges are stopped.
    {
        let mut tasks = rt
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        rt.closing.store(true, std::sync::atomic::Ordering::SeqCst);
        rt.retire(tasks.drain(..));
    }
    // Every bridge start holds bridge_ops from its closing check to its registration: once this
    // lock is held, a start in progress has registered (or refused), and any later one refuses.
    let _no_starts = rt.bridge_ops.lock().await;
    for connection_id in rt.running() {
        stop_bridge(&rt, &connection_id, "host shutting down").await;
        let manager = rt.manager.clone();
        let holder = rt.holder.clone();
        let _ = blocking(move || manager.stop_connection(&connection_id, &holder, now_ms())).await;
    }
    abort_all(&rt);
    let transport = rt.slot.close().await;
    if let Some(transport) = transport {
        transport.close().await;
    }
    // An aborted task drops its Host clone (and, with the last one, the thread store and its
    // lock) only when the runtime polls it again, and nothing above has to yield. A caller that
    // reopens the data folder right after host shutdown blocks a current-thread runtime inside
    // that open, so such a task would keep the store locked through it (Err(Locked) on restart).
    // Every task the runtime aborted (here or before, by a task this shutdown aborted) is retired,
    // so this joins them all.
    let deadline = Instant::now() + SHUTDOWN_WAIT;
    loop {
        let batch: Vec<JoinHandle<()>> = rt
            .retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        if batch.is_empty() {
            break;
        }
        let ended = tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            futures_util::future::join_all(batch),
        )
        .await;
        if ended.is_err() {
            tracing::warn!(
                "shutdown: aborted Slack tasks still running after 2 s; the store may stay locked"
            );
            break;
        }
    }
    // A task aborted while it awaited a blocking store read has ended, but the read still holds
    // the store until it returns.
    while rt.store_reads.load(std::sync::atomic::Ordering::SeqCst) > 0 && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    if rt.store_reads.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        tracing::warn!("shutdown: a Slack store read still running after 2 s");
    }
}

/// Aborts (retires) every task of the runtime.
fn abort_all(rt: &SlackRuntime) {
    rt.egress_observer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    rt.live.cancel();
    let owned: Vec<JoinHandle<()>> = rt
        .tasks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain(..)
        .collect();
    rt.retire(owned);
    let bridges: Vec<Bridge> = rt
        .bridges
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain()
        .map(|(_, bridge)| bridge)
        .collect();
    rt.retire(bridges.into_iter().flat_map(|bridge| bridge.tasks));
}

fn open(
    host: &Host,
    factory: impl FnOnce(AppEventSinkSlot) -> Option<TransportFactory>,
) -> Result<Arc<SlackRuntime>, String> {
    let state_dir = host.options().data_dir.join("channels").join("slack");
    let manager = SlackChannelManager::open_at(
        &state_dir,
        state_dir.join("secrets"),
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .map_err(|err| err.to_string())?;
    let factory = factory(manager.app_event_sink_slot());
    let (events_tx, events_rx) = mpsc::unbounded_channel();
    let slot = Arc::new(TransportSlot::new(factory, events_tx));
    let verifier = Arc::new(HelperVerifier::new(
        slot.clone(),
        tokio::runtime::Handle::current(),
    ));
    let manager = manager.with_token_verifier(verifier);
    let conversations = SlackConversationStore::open(state_dir.join("state.sqlite"))
        .map_err(|err| err.to_string())?;
    let (egress_guard, egress_task) = egress_review::spawn(host.clone());
    let rt = Arc::new(SlackRuntime {
        manager: Arc::new(manager),
        conversations: Arc::new(conversations),
        holder: format!("host-{}", uuid::Uuid::new_v4()),
        slot,
        bridges: Mutex::default(),
        flush: Arc::new(Notify::new()),
        outbound: tokio::sync::Mutex::new(()),
        tasks: Mutex::default(),
        closing: std::sync::atomic::AtomicBool::new(false),
        bridges_fenced: std::sync::atomic::AtomicBool::new(false),
        restarting: Mutex::default(),
        restart_delay_ms: std::sync::atomic::AtomicU64::new(RESTART_AFTER_EXIT.as_millis() as u64),
        bridge_ops: tokio::sync::Mutex::new(()),
        retired: Mutex::default(),
        store_reads: Arc::default(),
        agent: Arc::default(),
        live: SlackLiveState::open(&host.options().data_dir),
        egress_observer: Mutex::new(Some(egress_guard)),
    });
    let events = tokio::spawn(event_loop(host.clone(), rt.clone(), events_rx));
    let outbound = tokio::spawn(outbound_loop(host.clone(), rt.clone()));
    rt.tasks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend([events, outbound, egress_task]);
    Ok(rt)
}

/// Runs a manager call on a blocking thread: SQLite, the secret store and the token verifier
/// (which waits on the transport) must never block an async worker.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, SlackManagerError> + Send + 'static,
) -> Result<T, SlackManagerError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(SlackManagerError::SecretStore("slack task failed")))
}

use goat2_host_kit::primitives::now_ms;

mod agent;
mod bridge;
mod command;
mod egress_review;
mod flow;

use bridge::*;
pub(crate) use command::{HostSlackBridge, handle_command};

#[cfg(test)]
use flow::scan_thread;
use flow::{event_loop, outbound_loop, scan_all};

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub fn test_install(host: &Host, factory: Option<TransportFactory>) -> Option<Arc<SlackRuntime>> {
    install(host, factory)
}

#[cfg(any(test, feature = "test-support"))]
pub async fn test_handle_command(host: &Host, request: SlackChannelOp) -> CommandReply {
    handle_command(host, request).await
}

#[cfg(any(test, feature = "test-support"))]
pub async fn test_flush_once(rt: &Arc<SlackRuntime>, connection_id: &str, lease_seq: u64) {
    flush_once(rt, connection_id, lease_seq).await
}

#[cfg(any(test, feature = "test-support"))]
pub async fn test_scan_thread(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    flow::scan_thread(host, rt, thread_id).await
}

#[cfg(any(test, feature = "test-support"))]
impl SlackRuntime {
    pub fn test_running_lease(&self, connection_id: &str) -> Option<u64> {
        self.running_lease(connection_id)
    }

    pub fn test_stream_ok(&self, connection_id: &str) -> bool {
        self.agent.stream_ok(connection_id)
    }
}
