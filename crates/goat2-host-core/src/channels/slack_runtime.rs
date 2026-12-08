//! Slack on the host (S4a): the `slack_channel` settings command, the Socket Mode bridge run by the
//! engine-helper ([super::slack_helper]), inbound Slack messages into per-conversation bot threads,
//! and the bot's notifications back out through the durable outbox.
//!
//! Inbound: the helper hands each routed message over as a `slack_inbound` event; the host admits
//! it ([SlackChannelManager::admit_event]: lease fence, own-message guard, `linked` auth, dedup
//! check), appends it to the conversation's bot thread under a client request id derived from
//! the Slack message (so a redelivery is the same input), records the dedup keys, and only then
//! answers `ok: true`; the helper ACKs Slack after that answer. A failure answers `ok: false` and
//! Slack redelivers.
//!
//! Outbound: every `user.notified` line in a conversation thread becomes outbox rows (3,500-unit
//! chunks, idempotent per line); a flush loop posts them through the helper. A post whose outcome
//! is unknown (timeout, dropped connection, helper gone mid-request) is recorded `ambiguous` and
//! never sent again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotId, ItemId, LogEvent, ParentRef, ReplyAddress, SlackChannelOp, SlackChannelResult,
    SlackConnectionConfig, SlackConnectionStatus, SlackLinkCodeView, SlackLinkedUserView,
    SlackPingView, ThreadId, ThreadKind,
};
use goat2_host_channels::slack::auth::SlackAuthDenyReason;
use goat2_host_channels::slack::conversations::{SlackConversation, SlackConversationStore};
use goat2_host_channels::slack::lease::InMemoryControlLeaseBackend;
use goat2_host_channels::slack::{
    AcceptedSlackInput, SlackChannelError, SlackChannelManager, SlackConfigureRequest,
    SlackCredentialsUpdate, SlackDeliveryResult, SlackInboundEvent, SlackIngestOutcome,
    SlackLeaseRenewOutcome, SlackManagerError, SlackTokenVerifier, VerifiedSlackIdentity,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use super::slack_helper::{
    SlackBridgeEvent, SlackHelperProcess, SlackTransport, SlackTransportError,
};
use crate::api::{CardUpdate, CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{NewThread, ask, create_thread, engine_config};
use crate::store::StoreError;

/// This host's one Slack connection (the settings page edits one workspace).
pub const DEFAULT_CONNECTION_ID: &str = "slack-default";
/// The GOAT account a link code links to: the owner of this host.
const OWNER_ACCOUNT_ID: &str = "owner";
const LINK_CODE_TTL_MS: u64 = 15 * 60 * 1000;
const LEASE_RENEW_EVERY: Duration = Duration::from_secs(5);
const FLUSH_EVERY: Duration = Duration::from_secs(2);
const FLUSH_BATCH: usize = 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const POST_TIMEOUT: Duration = Duration::from_secs(60);
const RESTART_AFTER_EXIT: Duration = Duration::from_secs(5);
/// How long host shutdown, once the bridges are stopped, waits for the Slack tasks it aborted and
/// the store reads they started to end and let go of what they hold (the host, and with it the
/// thread store and its lock).
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
const MAIN_BOT: &str = "goat";

/// Starts the Slack helper on first use.
pub type TransportFactory = Arc<
    dyn Fn(
            mpsc::UnboundedSender<SlackBridgeEvent>,
        ) -> Result<Arc<dyn SlackTransport>, SlackTransportError>
        + Send
        + Sync,
>;

/// The production factory: the engine-helper the host runs Cursor/OpenCode/Muse with. [None] =
/// this host has no engine helper, so Slack is unavailable on it.
pub fn helper_factory_from_env() -> Option<TransportFactory> {
    let launch = goat2_engine_sdk::HelperLaunch::from_env()?;
    Some(Arc::new(move |events| {
        SlackHelperProcess::spawn(&launch, events).map(|p| p as Arc<dyn SlackTransport>)
    }))
}

struct TransportSlot {
    factory: Option<TransportFactory>,
    /// Set at shutdown once the bridges are stopped: no helper is started after it.
    closed: std::sync::atomic::AtomicBool,
    current: tokio::sync::Mutex<Option<Arc<dyn SlackTransport>>>,
    events: mpsc::UnboundedSender<SlackBridgeEvent>,
}

impl TransportSlot {
    async fn get(&self) -> Result<Arc<dyn SlackTransport>, SlackTransportError> {
        let mut current = self.current.lock().await;
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SlackTransportError::NotSent(
                "Slack is shut down on this host".into(),
            ));
        }
        if let Some(transport) = current.as_ref() {
            return Ok(transport.clone());
        }
        let factory = self.factory.as_ref().ok_or_else(|| {
            SlackTransportError::NotSent("this host has no engine helper to run Slack".into())
        })?;
        let transport = factory(self.events.clone())?;
        *current = Some(transport.clone());
        Ok(transport)
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        self.get().await?.request(method, params, timeout).await
    }

    async fn forget(&self) {
        self.current.lock().await.take();
    }
}

/// Token check through the helper (`auth.test` + `apps.connections.open`). The manager calls it
/// on a blocking thread ([blocking]), never on an async worker.
struct HelperVerifier {
    slot: Arc<TransportSlot>,
    handle: tokio::runtime::Handle,
}

impl SlackTokenVerifier for HelperVerifier {
    fn verify(
        &self,
        app_token: &str,
        bot_token: &str,
    ) -> Result<VerifiedSlackIdentity, SlackChannelError> {
        let answer = self.handle.block_on(self.slot.request(
            "slack/auth_test",
            json!({ "appToken": app_token, "botToken": bot_token }),
            REQUEST_TIMEOUT,
        ));
        let value = answer.map_err(|err| SlackManagerError::InvalidToken(err.to_string()))?;
        let field = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Ok(VerifiedSlackIdentity {
            team_id: field("teamId").unwrap_or_default(),
            bot_user_id: field("botUserId").unwrap_or_default(),
            team_name: field("teamName"),
        })
    }
}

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
    /// Set first thing at host shutdown: no restart, bridge start or new task after it.
    closing: std::sync::atomic::AtomicBool,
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
    /// Slack's agent surface: live status, streams, request cards ([agent]).
    agent: Arc<agent::AgentState>,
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
    /// True when this host can run Slack end to end (the engine helper is there).
    pub fn serves(&self) -> bool {
        self.slot.factory.is_some()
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
            .expect("slack bridges")
            .get(connection_id)
            .map(|b| b.lease_seq)
    }

    fn closing(&self) -> bool {
        self.closing.load(std::sync::atomic::Ordering::SeqCst)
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
        let mut retired = self.retired.lock().expect("slack retired tasks");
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
        let mut tasks = self.tasks.lock().expect("slack tasks");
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
            .expect("slack bridges")
            .keys()
            .cloned()
            .collect()
    }
}

/// The host's Slack runtime, when it opened.
pub fn runtime(host: &Host) -> Option<Arc<SlackRuntime>> {
    host.inner.bot.lock_slack().expect("slack runtime").clone()
}

/// Fail closed when a Slack sender is not currently linked or the link store is unavailable.
pub(crate) fn sender_is_linked(host: &Host, connection: &str, team: &str, user: &str) -> bool {
    runtime(host).is_some_and(|rt| {
        rt.manager.list_linked_users(connection).is_ok_and(|links| {
            links
                .iter()
                .any(|link| link.team_id == team && link.slack_user_id == user)
        })
    })
}

/// Hook (host start): open the Slack state, start the bridge of every enabled connection, and
/// follow conversation threads for replies.
pub(crate) fn start(host: &Host) {
    install(host, helper_factory_from_env());
}

/// [start] with an explicit transport factory (tests pass a fake helper).
pub(crate) fn install(host: &Host, factory: Option<TransportFactory>) -> Option<Arc<SlackRuntime>> {
    let rt = match open(host, factory) {
        Ok(rt) => rt,
        Err(err) => {
            tracing::warn!(%err, "Slack channel state did not open; Slack stays unavailable");
            return None;
        }
    };
    let old = host
        .inner
        .bot
        .lock_slack()
        .expect("slack runtime")
        .replace(rt.clone());
    if let Some(old) = old {
        abort_all(&old);
    }
    if rt.serves() {
        // The connections enabled when the host opened, read now (an in-memory read of the
        // restored state), so a connection saved later is started by its own command only.
        let enabled: Vec<String> = rt
            .manager
            .list_connections(now_ms())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.enabled)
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
    Some(rt)
}

/// Hook (host shutdown): stop every bridge (leases released), end the helper, and return only
/// once no Slack task holds the host any more.
pub(crate) async fn shutdown(host: &Host) {
    // Taken: the host serves no Slack command after this, and the runtime (its state, its helper
    // slot) goes with its last task.
    let taken = host.inner.bot.lock_slack().expect("slack runtime").take();
    let Some(rt) = taken else {
        return;
    };
    // Under the tasks lock, so no task is added after this point; then the owned tasks
    // (restarts, handoffs, event loops) end before the bridges are stopped.
    {
        let mut tasks = rt.tasks.lock().expect("slack tasks");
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
    let transport = {
        let mut current = rt.slot.current.lock().await;
        rt.slot
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        current.take()
    };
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
            .expect("slack retired tasks")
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
    let owned: Vec<JoinHandle<()>> = rt.tasks.lock().expect("slack tasks").drain(..).collect();
    rt.retire(owned);
    let bridges: Vec<Bridge> = rt
        .bridges
        .lock()
        .expect("slack bridges")
        .drain()
        .map(|(_, bridge)| bridge)
        .collect();
    rt.retire(bridges.into_iter().flat_map(|bridge| bridge.tasks));
}

fn open(host: &Host, factory: Option<TransportFactory>) -> Result<Arc<SlackRuntime>, String> {
    let state_dir = host.options().data_dir.join("channels").join("slack");
    let (events_tx, events_rx) = mpsc::unbounded_channel();
    let slot = Arc::new(TransportSlot {
        factory,
        closed: std::sync::atomic::AtomicBool::new(false),
        current: tokio::sync::Mutex::new(None),
        events: events_tx,
    });
    let verifier = Arc::new(HelperVerifier {
        slot: slot.clone(),
        handle: tokio::runtime::Handle::current(),
    });
    let manager = SlackChannelManager::open_at(
        &state_dir,
        state_dir.join("secrets"),
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .map_err(|err| err.to_string())?
    .with_token_verifier(verifier);
    let conversations = SlackConversationStore::open(state_dir.join("state.sqlite"))
        .map_err(|err| err.to_string())?;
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
        restarting: Mutex::default(),
        restart_delay_ms: std::sync::atomic::AtomicU64::new(RESTART_AFTER_EXIT.as_millis() as u64),
        bridge_ops: tokio::sync::Mutex::new(()),
        retired: Mutex::default(),
        store_reads: Arc::default(),
        agent: Arc::default(),
    });
    let events = tokio::spawn(event_loop(host.clone(), rt.clone(), events_rx));
    let outbound = tokio::spawn(outbound_loop(host.clone(), rt.clone()));
    rt.tasks
        .lock()
        .expect("slack tasks")
        .extend([events, outbound]);
    Ok(rt)
}

/// Runs a manager call on a blocking thread: SQLite, the secret store and the token verifier
/// (which waits on the helper) must never block an async worker.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, SlackManagerError> + Send + 'static,
) -> Result<T, SlackManagerError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(SlackManagerError::SecretStore("slack task failed")))
}

fn now_ms() -> u64 {
    u64::try_from(crate::thread_actions::now_ms()).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// The slack_channel command

pub(crate) async fn handle_command(host: &Host, request: SlackChannelOp) -> CommandReply {
    let Some(rt) = runtime(host) else {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack is not available on this host",
        ));
    };
    if !rt.serves() {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack needs the engine helper, which this host does not have",
        ));
    }
    let result = match request {
        SlackChannelOp::GetSettings => settings(&rt, DEFAULT_CONNECTION_ID).await?,
        SlackChannelOp::Configure {
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_channel_ids,
            bot_bindings,
            credentials,
        } => {
            let connection_id = connection_id.unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());
            let request = SlackConfigureRequest {
                connection_id: connection_id.clone(),
                enabled,
                credentials: credentials.map(|c| SlackCredentialsUpdate {
                    app_token: c.app_token.map(|s| s.as_str().to_owned()),
                    bot_token: c.bot_token.map(|s| s.as_str().to_owned()),
                    signing_secret: c.signing_secret.map(|s| s.as_str().to_owned()),
                    clear_credentials: c.clear_credentials,
                }),
                team_id: None,
                bot_user_id: None,
                auth_mode: Some(auth_mode),
                unlinked_runtime_mode_ceiling: Some(unlinked_runtime_mode_ceiling),
                channel_scope: Some(channel_scope),
                allowed_channel_ids: Some(allowed_channel_ids),
                bot_bindings: Some(bot_bindings),
            };
            {
                // No bridge start (a scheduled restart) between stopping and saving.
                let _ops = rt.bridge_ops.lock().await;
                stop_bridge(&rt, &connection_id, "settings changed").await;
                let manager = rt.manager.clone();
                blocking(move || manager.configure_connection(request, now_ms()))
                    .await
                    .map_err(|err| manager_error(&rt, &connection_id, err))?;
            }
            if enabled {
                // A bridge that cannot start leaves its reason in the connection's lastError.
                let _ = start_bridge(host, &rt, &connection_id, false).await;
            } else {
                let manager = rt.manager.clone();
                let holder = rt.holder.clone();
                let id = connection_id.clone();
                let _ = blocking(move || manager.stop_connection(&id, &holder, now_ms())).await;
            }
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::TestPing { connection_id } => ping(&rt, &connection_id).await?,
        SlackChannelOp::Reconnect { connection_id } => {
            start_bridge(host, &rt, &connection_id, true)
                .await
                .map_err(|message| command_error(Reason::NotAvailable, message))?;
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::Disconnect { connection_id } => {
            let _ops = rt.bridge_ops.lock().await;
            stop_bridge(&rt, &connection_id, "disconnected in settings").await;
            let manager = rt.manager.clone();
            let holder = rt.holder.clone();
            let id = connection_id.clone();
            blocking(move || {
                manager.configure_connection(
                    SlackConfigureRequest {
                        connection_id: id.clone(),
                        enabled: false,
                        credentials: None,
                        team_id: None,
                        bot_user_id: None,
                        auth_mode: None,
                        unlinked_runtime_mode_ceiling: None,
                        channel_scope: None,
                        allowed_channel_ids: None,
                        bot_bindings: None,
                    },
                    now_ms(),
                )?;
                manager.stop_connection(&id, &holder, now_ms())
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::IssueLinkCode { connection_id } => {
            let manager = rt.manager.clone();
            let id = connection_id.clone();
            let issued = blocking(move || {
                manager.issue_link_code(&id, OWNER_ACCOUNT_ID, now_ms(), LINK_CODE_TTL_MS)
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            let mut result = settings(&rt, &connection_id).await?;
            result.link_code = Some(SlackLinkCodeView {
                code: issued.code,
                expires_at: rfc3339(issued.expires_at_ms),
            });
            result
        }
        SlackChannelOp::UnlinkUser {
            connection_id,
            slack_user_id,
        } => {
            let capability_fence = host
                .inner
                .secrets
                .memory()
                .send_fence_pause()
                .await
                .ok_or_else(|| {
                    command_error(
                        Reason::NotAvailable,
                        "a policy-protected send is still in progress",
                    )
                })?;
            host.inner
                .secrets
                .memory()
                .invalidate_capability_policy()
                .map_err(|err| command_error(Reason::Internal, err))?;
            let manager = rt.manager.clone();
            let id = connection_id.clone();
            blocking(move || {
                let team = manager
                    .get_connection(&id, now_ms())?
                    .and_then(|c| c.team_id)
                    .unwrap_or_default();
                manager.unlink_user(&id, &team, &slack_user_id)
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            host.withdraw_live_memory(None);
            drop(capability_fence);
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::ListChannels { connection_id } => {
            let connection_id = connection_id.unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());
            let channels = list_channels(&rt, &connection_id).await?;
            let mut result = settings(&rt, &connection_id).await?;
            result.channels = Some(channels);
            result
        }
    };
    Ok(CommandValue {
        slack_channel: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

/// The channels the bot can see, through the running bridge (its bot token stays in the helper).
async fn list_channels(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<Vec<goat2_contracts::SlackChannelSummary>, CommandError> {
    let Some(lease_seq) = rt.running_lease(connection_id) else {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack is not connected on this host; connect it to list its channels",
        ));
    };
    let answer = rt
        .slot
        .request(
            "slack/list_channels",
            json!({ "connectionId": connection_id, "leaseSeq": lease_seq }),
            POST_TIMEOUT,
        )
        .await
        .map_err(|err| {
            command_error(
                Reason::NotAvailable,
                rt.manager.redact_error(connection_id, &err.to_string()),
            )
        })?;
    let channels = answer
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(channels
        .iter()
        .filter_map(|channel| {
            let id = channel.get("id").and_then(Value::as_str)?.to_owned();
            Some(goat2_contracts::SlackChannelSummary {
                name: channel
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                is_private: channel.get("isPrivate").and_then(Value::as_bool) == Some(true),
                is_member: channel.get("isMember").and_then(Value::as_bool) == Some(true),
                id,
            })
        })
        .collect())
}

async fn ping(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<SlackChannelResult, CommandError> {
    let started = Instant::now();
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let report = blocking(move || manager.test_ping(&id, now_ms())).await;
    let mut result = settings(rt, connection_id).await?;
    let config = result.config.clone();
    result.ping = Some(match report {
        Ok(report) => SlackPingView {
            ok: report.ready,
            ready: report.ready,
            status: report.status,
            message: report.message,
            team_id: config.as_ref().and_then(|c| c.team_id.clone()),
            team_name: None,
            bot_user_id: config.as_ref().and_then(|c| c.bot_user_id.clone()),
            lease_seq: report.lease_seq,
            latency_ms: Some(started.elapsed().as_millis() as u64),
        },
        Err(err) => SlackPingView {
            ok: false,
            ready: false,
            status: config
                .as_ref()
                .map_or(SlackConnectionStatus::Error, |c| c.status),
            message: rt.manager.redact_error(connection_id, &err.to_string()),
            team_id: None,
            team_name: None,
            bot_user_id: None,
            lease_seq: None,
            latency_ms: None,
        },
    });
    Ok(result)
}

async fn settings(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<SlackChannelResult, CommandError> {
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let (config, linked) = blocking(move || {
        let config = manager.get_connection(&id, now_ms())?;
        let linked = match &config {
            Some(_) => manager.list_linked_users(&id)?,
            None => Vec::new(),
        };
        Ok((config, linked))
    })
    .await
    .map_err(|err| manager_error(rt, connection_id, err))?;
    Ok(SlackChannelResult {
        config,
        linked_users: linked
            .into_iter()
            .map(|u| SlackLinkedUserView {
                slack_user_id: u.slack_user_id,
                team_id: u.team_id,
                goat_account_id: u.goat_account_id,
                linked_at: rfc3339(u.linked_at_ms),
            })
            .collect(),
        ping: None,
        link_code: None,
        channels: None,
    })
}

fn manager_error(rt: &SlackRuntime, connection_id: &str, err: SlackManagerError) -> CommandError {
    let message = rt.manager.redact_error(connection_id, &err.to_string());
    let reason = match &err {
        SlackManagerError::InvalidConnectionId(_)
        | SlackManagerError::MissingCredentials { .. }
        | SlackManagerError::InvalidToken(_)
        | SlackManagerError::WorkspaceMismatch { .. }
        | SlackManagerError::BotBinding(_) => Reason::InvalidRequest,
        SlackManagerError::ConnectionNotFound(_) | SlackManagerError::ConnectionDisabled(_) => {
            Reason::NotAvailable
        }
        SlackManagerError::Lease(_) => Reason::NotAllowed,
        _ => Reason::Internal,
    };
    command_error(reason, message)
}

fn rfc3339(ms: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms as i64)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// The bridge: lease, helper sidecar, flush loop

/// Acquires the lease, starts the helper's Socket Mode sidecar and the lease and flush loops
/// (replacing a bridge that runs).
pub(crate) async fn start_bridge(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<SlackConnectionConfig, String> {
    let _one_start = rt.bridge_ops.lock().await;
    start_bridge_locked(host, rt, connection_id, reconnect).await
}

/// [start_bridge] unless a bridge already runs (host start, scheduled restarts): Ok(None) then.
pub(crate) async fn start_bridge_if_idle(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<Option<SlackConnectionConfig>, String> {
    let _one_start = rt.bridge_ops.lock().await;
    if rt.running_lease(connection_id).is_some() {
        return Ok(None);
    }
    // A connection turned off while this start waited stays off.
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let enabled = blocking(move || manager.get_connection(&id, now_ms()))
        .await
        .ok()
        .flatten()
        .is_some_and(|c| c.enabled);
    if !enabled {
        return Ok(None);
    }
    start_bridge_locked(host, rt, connection_id, reconnect)
        .await
        .map(Some)
}

async fn start_bridge_locked(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<SlackConnectionConfig, String> {
    if rt.closing() {
        return Err("Slack is shutting down on this host".into());
    }
    stop_bridge(rt, connection_id, "restarting").await;
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let (cfg, creds) = blocking(move || {
        let cfg = if reconnect {
            manager.reconnect_connection(&id, &holder, now_ms())?
        } else {
            manager.start_connection(&id, &holder, now_ms())?
        };
        Ok((cfg, manager.socket_credentials(&id)?))
    })
    .await
    .map_err(|err| rt.manager.redact_error(connection_id, &err.to_string()))?;
    let lease = cfg.lease.clone().filter(|l| l.active);
    let (Some(lease), Some(team_id), Some(bot_user_id)) =
        (lease, cfg.team_id.clone(), cfg.bot_user_id.clone())
    else {
        return Err(fail_bridge(rt, connection_id, "owner_missing").await);
    };
    let tracked: Vec<String> = {
        let store = rt.conversations.clone();
        let id = connection_id.to_owned();
        tokio::task::spawn_blocking(move || store.list(&id))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.conversation_key)
            .collect()
    };
    let params = json!({
        "connectionId": connection_id,
        "appToken": creds.app_token,
        "botToken": creds.bot_token,
        "botUserId": bot_user_id,
        "teamId": team_id,
        "leaseSeq": lease.lease_seq,
        "leaseExpiresAtMs": lease.expires_at_ms,
        "channelScope": cfg.channel_scope,
        "allowedChannelIds": cfg.allowed_channel_ids,
        "trackedThreadKeys": tracked,
        // Agent session Stop, surface opens and Block Kit clicks reach the host ([agent]).
        "agentEvents": true,
    });
    drop(creds);
    if let Err(err) = rt
        .slot
        .request("slack/start", params, REQUEST_TIMEOUT)
        .await
    {
        let message = rt.manager.redact_error(connection_id, &err.to_string());
        return Err(fail_bridge(rt, connection_id, &message).await);
    }
    let renew = tokio::spawn(lease_loop(
        host.clone(),
        rt.clone(),
        connection_id.to_owned(),
        lease.lease_seq,
    ));
    let flush = tokio::spawn(flush_loop(
        rt.clone(),
        connection_id.to_owned(),
        lease.lease_seq,
    ));
    if rt.closing() {
        // Retired before bridge_ops is released: host shutdown (waiting for it) joins them.
        rt.retire([renew, flush]);
        let _ = rt
            .slot
            .request(
                "slack/stop",
                json!({ "connectionId": connection_id, "reason": "host shutting down" }),
                REQUEST_TIMEOUT,
            )
            .await;
        return Err("Slack is shutting down on this host".into());
    }
    rt.bridges.lock().expect("slack bridges").insert(
        connection_id.to_owned(),
        Bridge {
            lease_seq: lease.lease_seq,
            tasks: vec![renew, flush],
        },
    );
    // Replies the bot wrote while the bridge was down go out now.
    scan_all(host, rt).await;
    Ok(cfg)
}

/// Releases the lease and records why the bridge could not run.
async fn fail_bridge(rt: &Arc<SlackRuntime>, connection_id: &str, reason: &str) -> String {
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let why = reason.to_owned();
    let _ = blocking(move || {
        manager.stop_connection(&id, &holder, now_ms())?;
        manager.record_error_status(&id, SlackConnectionStatus::Error, &why)
    })
    .await;
    reason.to_owned()
}

/// Stops the helper's sidecar and this host's loops for the connection (the lease stays).
pub(crate) async fn stop_bridge(rt: &SlackRuntime, connection_id: &str, reason: &str) {
    let removed = rt
        .bridges
        .lock()
        .expect("slack bridges")
        .remove(connection_id);
    let Some(bridge) = removed else {
        return;
    };
    // Retired before the await below: a shutdown that aborts this caller there still joins them.
    rt.retire(bridge.tasks);
    let _ = rt
        .slot
        .request(
            "slack/stop",
            json!({ "connectionId": connection_id, "reason": reason }),
            REQUEST_TIMEOUT,
        )
        .await;
}

async fn lease_loop(host: Host, rt: Arc<SlackRuntime>, connection_id: String, lease_seq: u64) {
    loop {
        tokio::time::sleep(LEASE_RENEW_EVERY).await;
        let manager = rt.manager.clone();
        let holder = rt.holder.clone();
        let id = connection_id.clone();
        let renewed =
            blocking(move || manager.renew_lease(&id, &holder, lease_seq, now_ms())).await;
        if let Ok(SlackLeaseRenewOutcome::Renewed(state)) = renewed {
            let _ = rt
                .slot
                .request(
                    "slack/lease",
                    json!({
                        "connectionId": connection_id,
                        "leaseSeq": state.lease_seq,
                        "expiresAtMs": state.expires_at_ms,
                    }),
                    REQUEST_TIMEOUT,
                )
                .await;
            continue;
        }
        // Lost (or unreadable): stop sending under the old fence and start again under a new
        // lease. Handled on its own task, because ending this bridge aborts this loop.
        let host = host.clone();
        let owner = rt.clone();
        let id = connection_id.clone();
        rt.spawn_owned(async move {
            lease_lost(&host, &owner, &id, Some(lease_seq), "lease lost").await;
        });
        return;
    }
}

/// The bridge running under `lost_seq` lost its lease: end it (its loops aborted, the helper's
/// sidecar stopped) and schedule one restart under a new lease. A notice about another lease (a
/// repeated or late one, or one for a bridge already ended) changes nothing. A row a stopped flush
/// had in flight is settled by the next lease.
pub(crate) async fn lease_lost(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    lost_seq: Option<u64>,
    reason: &str,
) {
    {
        // Compare and stop under bridge_ops, so a bridge a concurrent start registers is never
        // the one stopped for an older lease.
        let _ops = rt.bridge_ops.lock().await;
        if rt.closing() {
            return;
        }
        let current = rt.running_lease(connection_id);
        if current.is_none() || (lost_seq.is_some() && current != lost_seq) {
            return;
        }
        stop_bridge(rt, connection_id, reason).await;
    }
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let why = reason.to_owned();
    let _ = blocking(move || {
        manager.record_error_status(&id, SlackConnectionStatus::Reconnecting, &why)
    })
    .await;
    schedule_restart(host, rt, connection_id);
}

/// One delayed restart per connection, owned by the runtime (shutdown aborts it). It does
/// nothing when the host is closing or a bridge is already running again (a manual reconnect).
pub(crate) fn schedule_restart(host: &Host, rt: &Arc<SlackRuntime>, connection_id: &str) {
    if !rt
        .restarting
        .lock()
        .expect("slack restarts")
        .insert(connection_id.to_owned())
    {
        return;
    }
    let delay = Duration::from_millis(
        rt.restart_delay_ms
            .load(std::sync::atomic::Ordering::SeqCst),
    );
    let host = host.clone();
    let owner = rt.clone();
    let id = connection_id.to_owned();
    let scheduled = rt.spawn_owned(async move {
        tokio::time::sleep(delay).await;
        owner.restarting.lock().expect("slack restarts").remove(&id);
        if owner.closing() {
            return;
        }
        if let Err(err) = Box::pin(start_bridge_if_idle(&host, &owner, &id, true)).await {
            tracing::warn!(connection = %id, %err, "Slack bridge did not restart");
        }
    });
    if !scheduled {
        rt.restarting
            .lock()
            .expect("slack restarts")
            .remove(connection_id);
    }
}

async fn flush_loop(rt: Arc<SlackRuntime>, connection_id: String, lease_seq: u64) {
    loop {
        flush_once(&rt, &connection_id, lease_seq).await;
        tokio::select! {
            () = rt.flush.notified() => {}
            () = tokio::time::sleep(FLUSH_EVERY) => {}
        }
    }
}

/// Posts due outbox rows through the helper, one at a time, under the bridge's lease.
pub(crate) async fn flush_once(rt: &Arc<SlackRuntime>, connection_id: &str, lease_seq: u64) {
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let slot = rt.slot.clone();
    let agent = rt.agent.clone();
    let id = connection_id.to_owned();
    let handle = tokio::runtime::Handle::current();
    let flushed = blocking(move || {
        manager.flush_outbox_with_clock(&id, &holder, lease_seq, FLUSH_BATCH, now_ms, |entry| {
            handle.block_on(post(&slot, &agent, &id, lease_seq, entry))
        })
    })
    .await;
    if let Err(err) = flushed {
        let err = rt.manager.redact_error(connection_id, &err.to_string());
        tracing::debug!(connection = %connection_id, %err, "Slack outbox flush stopped");
    }
}

/// Posts one outbox row as a markdown block (the helper falls back to mrkdwn when Slack refuses
/// it). A bound bot's reply carries the bot's name (v1 SlackChannelAdapter.ts:295-300,410-411):
/// as `username` with the GOAT icon, or before the text once Slack answered `missing_scope`
/// (no `chat:write.customize`), which posted nothing, so the post is tried again at once.
async fn post(
    slot: &TransportSlot,
    agent: &agent::AgentState,
    connection_id: &str,
    lease_seq: u64,
    entry: &goat2_contracts::SlackOutboxEntry,
) -> SlackDeliveryResult {
    let address = &entry.reply_address;
    let bot_name = agent.bot_name_for_key(&entry.idempotency_key);
    let params = |text: String, username: Option<&str>| {
        let mut params = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "replyAddress": {
                "channelId": address.channel_id,
                "threadTs": address.thread_ts,
                "teamId": address.team_id,
                "replyBroadcast": address.reply_broadcast,
            },
            "text": text,
            "useMarkdownBlock": true,
        });
        if let Some(name) = username {
            params["username"] = json!(name);
            params["iconUrl"] = json!(agent::GOAT_ICON);
        }
        params
    };
    let named = |name: &str| format!("{name}: {}", entry.text);
    let Some(name) = bot_name else {
        return delivery_of(
            slot.request("slack/post", params(entry.text.clone(), None), POST_TIMEOUT)
                .await,
        );
    };
    if !agent.customize_ok(connection_id) {
        return delivery_of(
            slot.request("slack/post", params(named(&name), None), POST_TIMEOUT)
                .await,
        );
    }
    let first = delivery_of(
        slot.request(
            "slack/post",
            params(entry.text.clone(), Some(&name)),
            POST_TIMEOUT,
        )
        .await,
    );
    match first {
        SlackDeliveryResult::PermanentError { ref code, .. } if code == "missing_scope" => {
            agent.mark_no_customize(connection_id);
            delivery_of(
                slot.request("slack/post", params(named(&name), None), POST_TIMEOUT)
                    .await,
            )
        }
        other => other,
    }
}

/// What the outbox records for one post. Anything that may have reached Slack is ambiguous.
pub(crate) fn delivery_of(answer: Result<Value, SlackTransportError>) -> SlackDeliveryResult {
    let value = match answer {
        Ok(value) => value,
        // Never reached the helper, or the helper refused before posting (no running bridge).
        Err(SlackTransportError::NotSent(message) | SlackTransportError::Unavailable(message)) => {
            return SlackDeliveryResult::RetryableError {
                message,
                retry_after_ms: None,
            };
        }
        Err(SlackTransportError::Refused(message)) => {
            return SlackDeliveryResult::PermanentError {
                code: "refused".into(),
                message,
            };
        }
        Err(SlackTransportError::Failed { code, message }) if code == "bad_request" => {
            return SlackDeliveryResult::PermanentError { code, message };
        }
        // Timed out, or the helper stopped while the post was in its hands: unknown outcome.
        Err(err) => {
            return SlackDeliveryResult::Ambiguous {
                message: err.to_string(),
            };
        }
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match value.get("outcome").and_then(Value::as_str) {
        Some("delivered") => SlackDeliveryResult::Delivered {
            slack_message_ts: text("ts"),
        },
        Some("retryable") => SlackDeliveryResult::RetryableError {
            message: text("message"),
            retry_after_ms: value.get("retryAfterMs").and_then(Value::as_u64),
        },
        Some("permanent") => SlackDeliveryResult::PermanentError {
            code: text("code"),
            message: text("message"),
        },
        _ => SlackDeliveryResult::Ambiguous {
            message: format!("unknown post outcome: {}", text("message")),
        },
    }
}

mod agent;
mod flow;

#[cfg(test)]
use flow::scan_thread;
use flow::{event_loop, outbound_loop, scan_all};

#[cfg(test)]
mod tests;
