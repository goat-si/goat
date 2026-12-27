//! Supervised production runtime loops for multi-platform bot channels:
//! BYOB Discord Gateway WS + outbox, BYOB Telegram `getUpdates` polling + outbox,
//! Managed `BridgeWsRunner` (nonce-correlated `telegram_deeplink_bound` + inbound events),
//! and host inbound/outbound glue (`UnifiedChannelInboundSink`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    BotId, ChannelConnectionMode, ChannelPlatform, ChatAttachment, InputSource, ReplyAddress,
    RuntimeMode, ThreadId,
};
use goat2_host_api::{StreamingItem, ThreadLive};
use serde_json::Value;
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::app_event_sink::{AppEventSink, AppEventSinkSlot};
use crate::attachments::{
    AttachmentStageSink, ChannelAttachmentRef, ChannelDownloadOptions,
    download_channel_attachments_batch,
};
#[cfg(test)]
use crate::bridge_client::BridgeInboundFrame;
use crate::bridge_client::{BridgeHttpClient, PendingChannelOAuthStore};
use crate::discord::DiscordChannelManager;
use crate::live_progress::LiveProgress;
use crate::slack::SlackChannelManager;
use crate::slack::conversations::SlackConversationStore;
use crate::slack_agent::AgentState;
use crate::slack_agent::live::SlackLiveState;
use crate::slack_attachments_extract::append_failure_notices;
use crate::slack_native::streams::StreamRegistry;
use crate::slack_native::web_api::SlackHttp;
use crate::slack_oauth::SlackOAuthTokenStore;
use crate::telegram::TelegramChannelManager;
use crate::util::{jstr, now_ms, short_id};

#[path = "hub_connector.rs"]
mod hub_connector;
pub use hub_connector::{ChannelRoute, HubConnector};
#[path = "managed_slack.rs"]
mod managed_slack;
#[path = "unified_conversations.rs"]
mod unified_conversations;
#[path = "unified_discord_interactions.rs"]
mod unified_discord_interactions;
#[path = "unified_discord_outbox.rs"]
mod unified_discord_outbox;
#[path = "unified_discord_turns.rs"]
mod unified_discord_turns;
#[path = "unified_outbox.rs"]
mod unified_outbox;
#[path = "unified_slack_live.rs"]
mod unified_slack_live;
#[path = "unified_telegram_turns.rs"]
mod unified_telegram_turns;

use unified_conversations::ManagedSlackConvs;
pub use unified_conversations::{
    ChannelReplyItem, ReplyItems, extract_reply_items, extract_reply_texts,
    is_unified_channel_thread, read_replies, read_reply_items, unified_wake_ids,
};

use unified_discord_interactions::DiscordInteractionTracker;

#[path = "unified_runtime_discord.rs"]
mod runtime_discord;
use runtime_discord::{
    ensure_discord_lease, process_discord_inbound, send_direct_discord_interaction_notice,
    spawn_discord_byob_worker,
};
#[path = "unified_runtime_telegram.rs"]
mod runtime_telegram;
use runtime_telegram::{
    activate_telegram_byob_worker, allow_telegram_notice_cooldown,
    answer_telegram_callback_best_effort, ensure_telegram_lease, resolve_telegram_attachments,
    send_telegram_managed_bot_prompt, spawn_telegram_byob_worker,
};
#[path = "unified_runtime_telegram_inbound.rs"]
mod runtime_telegram_inbound;
use runtime_telegram_inbound::{enqueue_telegram_notice, process_telegram_inbound};
#[path = "unified_runtime_bridge.rs"]
mod runtime_bridge;
#[cfg(test)]
use runtime_bridge::handle_bridge_frame;
use runtime_bridge::{resolve_managed_slack_cid, resolve_runtime_creds, spawn_bridge_ws_worker};
#[path = "unified_runtime_managed_slack.rs"]
mod runtime_managed_slack;
use runtime_managed_slack::{ensure_slack_lease, process_managed_slack_frame};

const DEFAULT_OUTBOX_FLUSH_INTERVAL: Duration = Duration::from_millis(250);
/// Longest time between two looks at an outbox nobody woke the worker for.
const FLUSH_DELAY_MAX: Duration = Duration::from_secs(30);
const LEASE_RENEW_INTERVAL: Duration = Duration::from_secs(5);
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_millis(250);
const OUTBOX_BATCH_LIMIT: usize = 16;

/// Admitted cross-platform inbound message handed to the host to create/reuse a bot thread.
#[derive(Clone)]
pub struct UnifiedInboundMessage {
    pub platform: ChannelPlatform,
    pub connection_id: String,
    pub conversation_key: String,
    pub existing_thread_id: Option<String>,
    pub suggested_thread_id: String,
    pub input_source: InputSource,
    pub sender_id: String,
    pub linked: bool,
    pub text: String,
    pub effective_runtime_mode: RuntimeMode,
    pub target_bot_id: Option<BotId>,
    pub client_request_id: String,
    pub attachments: Vec<ChannelAttachmentRef>,
    /// Bearer token ONLY for Managed Slack `files.slack.com`; always `None` for Discord/Telegram.
    pub auth_header_value: Option<String>,
}

impl std::fmt::Debug for UnifiedInboundMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnifiedInboundMessage")
            .field("platform", &self.platform)
            .field("connection_id", &self.connection_id)
            .field("conversation_key", &self.conversation_key)
            .field("sender_id", &self.sender_id)
            .field("linked", &self.linked)
            .field("attachments", &self.attachments.len())
            .field(
                "auth_header_value",
                &self.auth_header_value.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl UnifiedInboundMessage {
    pub fn platform_key(&self) -> &'static str {
        match self.platform {
            ChannelPlatform::Sidecar => "sidecar",
            ChannelPlatform::Slack => "slack",
            ChannelPlatform::Discord => "discord",
            ChannelPlatform::Telegram => "telegram",
        }
    }
    pub fn thread_title(&self) -> String {
        let label = match self.platform {
            ChannelPlatform::Sidecar => "Sidecar",
            ChannelPlatform::Slack => "Slack",
            ChannelPlatform::Discord => "Discord",
            ChannelPlatform::Telegram => "Telegram",
        };
        let first = self
            .text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("message")
            .trim();
        goat2_contracts::text::clamp_chars(&format!("{label}: {first}"), 80)
    }
}

/// Downloads and stages inbound channel attachments directly from platform CDNs (0 B bridge egress),
/// appending redacted failure notices to `framed_text` so message text is never dropped.
pub async fn download_inbound_attachments_with_text(
    attachments: &[ChannelAttachmentRef],
    auth_header_value: Option<&str>,
    staging_dir: &Path,
    sink: &dyn AttachmentStageSink,
    framed_text: String,
    max_bytes: usize,
) -> (String, Vec<ChatAttachment>) {
    if attachments.is_empty() {
        return (framed_text, Vec::new());
    }
    let bearer = auth_header_value
        .map(str::trim)
        .map(|v| v.strip_prefix("Bearer ").unwrap_or(v).trim())
        .filter(|v| !v.is_empty());
    let opts = ChannelDownloadOptions {
        bearer_token: bearer,
        max_bytes: None,
        staging_dir: Some(staging_dir),
        hop_timeout: None,
    };
    let batch = download_channel_attachments_batch(attachments, &opts, sink).await;
    let text = append_failure_notices(framed_text, &batch.failures, max_bytes);
    (text, batch.attachments)
}

/// An input that is in its thread's log while the Hub may still have to confirm it.
#[derive(Clone, Copy, Debug)]
pub struct AcceptedInbound<'a> {
    pub thread: &'a ThreadId,
    /// A redelivery of an input the thread already had.
    pub repeated: bool,
    /// The thread works now or has input waiting.
    pub running: bool,
}

/// Accepted inputs the Hub has not confirmed, by client request id: their redelivery belongs to the
/// same thread, whatever the conversation points to by then. A restart forgets them.
#[derive(Default)]
struct Unconfirmed(Mutex<VecDeque<(String, ThreadId)>>);

impl Unconfirmed {
    const MAX: usize = 1024;

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(String, ThreadId)>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn thread(&self, request: &str) -> Option<ThreadId> {
        let inputs = self.lock();
        let known = inputs.iter().find(|(id, _)| id == request);
        known.map(|(_, thread)| thread.clone())
    }
    fn accepted(&self, request: &str, thread: &ThreadId) {
        let mut inputs = self.lock();
        inputs.retain(|(id, _)| id != request);
        if inputs.len() >= Self::MAX {
            inputs.pop_front();
        }
        inputs.push_back((request.to_owned(), thread.clone()));
    }
    fn confirmed(&self, request: &str) {
        self.lock().retain(|(id, _)| id != request);
    }
}

/// Told once per delivery, as soon as the input is accepted.
pub type OnAccepted<'a> = &'a (dyn Fn(AcceptedInbound<'_>) + Send + Sync);

/// Host seam wired by `goat2-host-core` so Layer 2 runtime loops stay decoupled from `Host`.
#[async_trait]
pub trait UnifiedChannelInboundSink: Send + Sync {
    /// Returns once the Hub confirmed the input, which can take the whole turn. `accepted` runs
    /// before that wait: an error after it means unconfirmed, never lost, so the connector keeps
    /// the conversation and lets the message be redelivered. An error without it: not accepted.
    async fn deliver_inbound(
        &self,
        msg: UnifiedInboundMessage,
        accepted: OnAccepted<'_>,
    ) -> Result<ThreadId, String>;
    fn subscribe_thread_updates(&self) -> Option<mpsc::UnboundedReceiver<ThreadId>> {
        None
    }
    /// A thread's replies after `after_seq` and the last seq read. Derived from
    /// [Self::read_thread_reply_items], which an implementor overrides.
    async fn read_thread_replies(
        &self,
        thread_id: &ThreadId,
        after_seq: u64,
    ) -> Result<(Vec<(u64, String)>, u64), String> {
        let (items, last) = self.read_thread_reply_items(thread_id, after_seq).await?;
        Ok((items.into_iter().map(|i| (i.seq, i.text)).collect(), last))
    }
    /// Like [Self::read_thread_replies], keeping the run that wrote each reply (sidecar
    /// outbound request ids bind it). The default reads nothing.
    async fn read_thread_reply_items(
        &self,
        _thread_id: &ThreadId,
        after_seq: u64,
    ) -> Result<ReplyItems, String> {
        Ok((Vec::new(), after_seq))
    }
    fn entitlement_credentials(&self) -> Option<(String, String)> {
        None
    }
    /// Whether `thread_id` has an active agent run or input waiting for one (live progress, Stop).
    async fn is_thread_running(&self, _thread_id: &ThreadId) -> bool {
        false
    }
    /// The live events of `thread_id` for its progress message; None when this host may not show
    /// them now.
    async fn watch_thread_live(
        &self,
        _thread_id: &ThreadId,
    ) -> Option<broadcast::Receiver<ThreadLive>> {
        None
    }
    /// [Self::watch_thread_live] with the items streaming now and their text so far.
    async fn watch_thread_text(
        &self,
        _thread_id: &ThreadId,
    ) -> Option<(broadcast::Receiver<ThreadLive>, Vec<StreamingItem>)> {
        None
    }
    /// Whether this stream of `thread_id` goes on now: its item's log lines are still to come.
    fn thread_streams(&self, _thread_id: &ThreadId, _stream: u64) -> bool {
        false
    }
    /// The run of `thread_id` active now.
    fn active_run(&self, _thread_id: &ThreadId) -> Option<String> {
        None
    }
    /// Asked before anything derived from those events is written to a channel.
    fn live_output_allowed(&self, _thread_id: &ThreadId) -> bool {
        false
    }
    /// Interrupts the active run of `thread_id` under `ceiling`. Returns `Ok(true)` if an active
    /// run was interrupted, `Ok(false)` if nothing was running, or `Err` on authorization failure.
    async fn interrupt_thread(
        &self,
        _thread_id: &ThreadId,
        _ceiling: RuntimeMode,
        _reason: String,
    ) -> Result<bool, String> {
        Ok(false)
    }
}

struct SupervisedTask {
    shutdown_tx: watch::Sender<bool>,
    handles: Vec<JoinHandle<()>>,
}
impl SupervisedTask {
    fn is_alive(&self) -> bool {
        self.handles.iter().any(|h| !h.is_finished())
    }
    fn signal_and_abort(self) {
        let _ = self.shutdown_tx.send(true);
        for h in self.handles {
            h.abort();
        }
    }
    async fn stop_gracefully(self) {
        let _ = self.shutdown_tx.send(true);
        for mut h in self.handles {
            if tokio::time::timeout(GRACEFUL_STOP_TIMEOUT, &mut h)
                .await
                .is_err()
            {
                h.abort();
                let _ = h.await;
            }
        }
    }
}

#[derive(Default)]
struct ActiveLeases {
    discord: BTreeMap<String, u64>,
    telegram: BTreeMap<String, u64>,
    slack: BTreeMap<String, u64>,
    slack_limiters: BTreeMap<String, Arc<crate::slack_native::rate_limit::RateLimiter>>,
}
#[derive(Default)]
struct SupervisorState {
    connector: Option<Arc<dyn HubConnector>>,
    started: bool,
    sink: Option<Arc<dyn UnifiedChannelInboundSink>>,
    discord_workers: BTreeMap<String, SupervisedTask>,
    telegram_workers: BTreeMap<String, SupervisedTask>,
    bridge_worker: Option<SupervisedTask>,
    outbound_worker: Option<SupervisedTask>,
}
type SlackDmEpochKey = (String, String, String);
type SlackDmEpochMap = BTreeMap<SlackDmEpochKey, String>;

#[derive(Clone)]
struct RuntimeDeps {
    slack: Arc<SlackChannelManager>,
    slack_oauth: Arc<SlackOAuthTokenStore>,
    discord: Arc<DiscordChannelManager>,
    telegram: Arc<TelegramChannelManager>,
    pending_oauth: Arc<PendingChannelOAuthStore>,
    bridge_http: BridgeHttpClient,
    slack_api_base: String,
    data_dir: PathBuf,
    holder_id: String,
    outbox_flush_interval: Duration,
    telegram_poll_timeout_secs: Option<u32>,
    outbox_notify: Arc<Notify>,
    managed_outbox_notify: Arc<Notify>,
    managed_flush_ticks: watch::Sender<u64>,
    leases: Arc<Mutex<ActiveLeases>>,
    slack_agent: Arc<AgentState>,
    managed_slack_convs: Arc<ManagedSlackConvs>,
    discord_interactions: Arc<DiscordInteractionTracker>,
    managed_slack_dm_epochs: Arc<Mutex<SlackDmEpochMap>>,
    tg_notice_cooldown: Arc<Mutex<HashMap<(String, String), Instant>>>,
    telegram_turns: Arc<crate::telegram::TelegramTurnTracker>,
    discord_turns: Arc<crate::telegram::TelegramTurnTracker>,
    live: Arc<LiveProgress>,
    slack_live: SlackLiveState,
    /// What Slack confirmed of streamed one-click answers. None: they are not streamed.
    slack_streams: Option<Arc<SlackConversationStore>>,
    slack_open_streams: Arc<Mutex<StreamRegistry>>,
    /// One read of one-click replies at a time: from the cursor to the outbox and back.
    slack_scan: Arc<tokio::sync::Mutex<()>>,
    slack_http: Arc<OnceLock<Arc<SlackHttp>>>,
    supervisor_state: Weak<Mutex<SupervisorState>>,
    app_event_sink: AppEventSinkSlot,
    unconfirmed: Arc<Unconfirmed>,
}

/// Supervises BYOB Discord Gateway loops, BYOB Telegram polling loops, outbox flushers,
/// Managed `BridgeWsRunner`, and the host outbound-reply subscriber.
pub struct UnifiedChannelSupervisor {
    deps: RuntimeDeps,
    state: Arc<Mutex<SupervisorState>>,
}

impl UnifiedChannelSupervisor {
    #[cfg(test)]
    pub(crate) async fn test_telegram_frame(
        &self,
        sink: &Arc<dyn UnifiedChannelInboundSink>,
        frame: Value,
    ) -> Result<(), String> {
        handle_bridge_frame(&self.deps, sink, BridgeInboundFrame::TelegramUpdate(frame)).await
    }

    #[cfg(test)]
    pub(crate) async fn test_discord_frame(
        &self,
        sink: &Arc<dyn UnifiedChannelInboundSink>,
        frame: Value,
    ) -> Result<(), String> {
        handle_bridge_frame(
            &self.deps,
            sink,
            BridgeInboundFrame::DiscordInteraction(frame),
        )
        .await
    }

    pub(crate) fn set_app_event_sink(&self, sink: Arc<dyn AppEventSink>) {
        self.deps.app_event_sink.install(sink);
    }

    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit dependency injection from UnifiedBotChannelsManager
    pub fn new(
        slack: Arc<SlackChannelManager>,
        slack_oauth: Arc<SlackOAuthTokenStore>,
        discord: Arc<DiscordChannelManager>,
        telegram: Arc<TelegramChannelManager>,
        pending_oauth: Arc<PendingChannelOAuthStore>,
        bridge_http: BridgeHttpClient,
        slack_api_base: String,
        data_dir: PathBuf,
        holder_id: String,
        app_event_sink: AppEventSinkSlot,
    ) -> Self {
        let (managed_flush_ticks, _) = watch::channel(0u64);
        let state = Arc::new(Mutex::new(SupervisorState::default()));
        let managed_slack_convs = Arc::new(ManagedSlackConvs::open(&data_dir));
        let live = Arc::new(LiveProgress::open(&data_dir));
        let slack_streams = managed_slack_convs
            .durable()
            .then(|| SlackConversationStore::open(data_dir.join("channels/slack/state.sqlite")))
            .and_then(Result::ok)
            .map(Arc::new);
        Self {
            deps: RuntimeDeps {
                slack,
                slack_oauth,
                discord,
                telegram,
                pending_oauth,
                bridge_http,
                slack_api_base,
                data_dir,
                holder_id,
                outbox_flush_interval: DEFAULT_OUTBOX_FLUSH_INTERVAL,
                telegram_poll_timeout_secs: None,
                outbox_notify: Arc::new(Notify::new()),
                managed_outbox_notify: Arc::new(Notify::new()),
                managed_flush_ticks,
                leases: Arc::new(Mutex::new(ActiveLeases::default())),
                slack_agent: Arc::new(AgentState::default()),
                managed_slack_convs,
                discord_interactions: Arc::new(DiscordInteractionTracker::default()),
                managed_slack_dm_epochs: Arc::new(Mutex::new(BTreeMap::new())),
                tg_notice_cooldown: Arc::new(Mutex::new(HashMap::new())),
                telegram_turns: Arc::new(crate::telegram::TelegramTurnTracker::default()),
                discord_turns: Arc::new(crate::telegram::TelegramTurnTracker::default()),
                slack_live: SlackLiveState::on(live.clone()),
                live,
                slack_streams,
                slack_open_streams: Arc::default(),
                slack_scan: Arc::default(),
                slack_http: Arc::default(),
                supervisor_state: Arc::downgrade(&state),
                app_event_sink,
                unconfirmed: Arc::default(),
            },
            state,
        }
    }
    pub fn set_slack_api_base(&mut self, base: String) {
        self.deps.slack_api_base = base;
        self.deps.slack_http = Arc::default();
    }
    pub fn set_outbox_flush_interval(&mut self, d: Duration) {
        self.deps.outbox_flush_interval = d.max(Duration::from_millis(10));
    }
    pub fn set_telegram_poll_timeout_secs(&mut self, secs: Option<u32>) {
        self.deps.telegram_poll_timeout_secs = secs;
    }
    pub fn subscribe_managed_flush_ticks(&self) -> watch::Receiver<u64> {
        self.deps.managed_flush_ticks.subscribe()
    }
    pub fn start(&self, sink: Arc<dyn UnifiedChannelInboundSink>) {
        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.started {
                st.sink = Some(sink);
                return;
            }
            (st.started, st.sink) = (true, Some(sink.clone()));
            self.deps.live.reopen();
            let (tx, srx) = watch::channel(false);
            let mut handles = Vec::new();
            if let Some(rx) = sink.subscribe_thread_updates() {
                handles.push(tokio::spawn(unified_outbox::run_outbound_loop(
                    self.deps.clone(),
                    sink.clone(),
                    rx,
                    srx.clone(),
                )));
            }
            handles.push(tokio::spawn(unified_outbox::run_managed_outbox_loop(
                self.deps.clone(),
                sink,
                srx,
            )));
            st.outbound_worker = Some(SupervisedTask {
                shutdown_tx: tx,
                handles,
            });
        }
        for c in self.deps.discord.list_connections().unwrap_or_default() {
            if c.enabled && c.mode == ChannelConnectionMode::Byob {
                self.sync_connection(ChannelPlatform::Discord, &c.connection_id);
            }
        }
        for c in self.deps.telegram.list_connections().unwrap_or_default() {
            if c.enabled && c.mode == ChannelConnectionMode::Byob {
                self.sync_connection(ChannelPlatform::Telegram, &c.connection_id);
            }
        }
        self.sync_bridge_runner();
    }
    pub fn has_managed_connections(&self) -> bool {
        self.deps.has_managed_connections()
    }
    pub fn sync_connection(&self, platform: ChannelPlatform, cid: &str) {
        let Some(sink) = ({
            let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            st.started.then(|| st.sink.clone()).flatten()
        }) else {
            return;
        };
        match platform {
            ChannelPlatform::Sidecar => {}
            ChannelPlatform::Discord => {
                self.deps.live.forget_failures(cid);
                if let Some(prev) = self
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .discord_workers
                    .remove(cid)
                {
                    prev.signal_and_abort();
                }
                if self
                    .deps
                    .discord
                    .get_connection(cid)
                    .ok()
                    .flatten()
                    .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::Byob)
                    && let Some(t) =
                        spawn_discord_byob_worker(self.deps.clone(), sink, cid.to_owned())
                {
                    self.state
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .discord_workers
                        .insert(cid.to_owned(), t);
                }
            }
            ChannelPlatform::Telegram => {
                self.deps.live.forget_failures(cid);
                if let Some(prev) = self
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .telegram_workers
                    .remove(cid)
                {
                    prev.signal_and_abort();
                }
                if self
                    .deps
                    .telegram
                    .get_connection(cid)
                    .ok()
                    .flatten()
                    .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::Byob)
                    && let Some(t) =
                        spawn_telegram_byob_worker(self.deps.clone(), sink, cid.to_owned())
                {
                    self.state
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .telegram_workers
                        .insert(cid.to_owned(), t);
                }
            }
            ChannelPlatform::Slack => {
                self.deps.live.forget_failures(cid);
                self.deps.slack_agent.forget_refusals(cid);
            }
        }
        // The managed worker may rest. While a sign-in still waits for its acknowledgement the manager wakes
        // it after that: the worker would send the same acknowledgement beside it.
        if self.deps.pending_oauth.pending_acks().is_empty() {
            self.deps.managed_outbox_notify.notify_one();
        }
        self.sync_bridge_runner();
    }
    /// Takes the connection's progress messages away while the platform can still be reached.
    pub(crate) async fn leave_live(&self, platform: ChannelPlatform, cid: &str) {
        if platform != ChannelPlatform::Sidecar {
            self.deps.live.leave_connection(cid).await;
        }
    }
    pub async fn stop_connection(&self, platform: ChannelPlatform, cid: &str) {
        self.leave_live(platform, cid).await;
        let task = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match platform {
                ChannelPlatform::Sidecar => None,
                ChannelPlatform::Discord => st.discord_workers.remove(cid),
                ChannelPlatform::Telegram => st.telegram_workers.remove(cid),
                ChannelPlatform::Slack => None,
            }
        };
        if let Some(t) = task {
            t.stop_gracefully().await;
        }
        {
            let mut l = self.deps.leases.lock().unwrap_or_else(|p| p.into_inner());
            match platform {
                ChannelPlatform::Sidecar => {}
                ChannelPlatform::Discord => {
                    l.discord.remove(cid);
                }
                ChannelPlatform::Telegram => {
                    l.telegram.remove(cid);
                }
                ChannelPlatform::Slack => {
                    l.slack.remove(cid);
                    l.slack_limiters.remove(cid);
                }
            }
        }
        self.sync_bridge_runner();
    }
    pub fn sync_bridge_runner(&self) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !st.started {
            return;
        }
        let Some(sink) = st.sink.clone() else {
            return;
        };
        let need = self.has_managed_connections() || self.deps.pending_oauth.len() > 0;
        if st
            .bridge_worker
            .as_ref()
            .is_some_and(|w| w.handles.iter().all(JoinHandle::is_finished))
        {
            st.bridge_worker = None;
        }
        if need && let Some((_, nid)) = resolve_runtime_creds(&self.deps, sink.as_ref()) {
            if st.bridge_worker.as_ref().is_none_or(|t| !t.is_alive()) {
                if let Some(dead) = st.bridge_worker.take() {
                    dead.signal_and_abort();
                }
                st.bridge_worker = Some(spawn_bridge_ws_worker(self.deps.clone(), sink, nid));
            }
        } else if let Some(prev) = st.bridge_worker.take() {
            prev.signal_and_abort();
        }
    }
    pub fn notify_outbox(&self) {
        self.deps.outbox_notify.notify_waiters();
        self.deps.managed_outbox_notify.notify_one();
    }
    pub fn active_lease(&self, p: ChannelPlatform, cid: &str) -> Option<u64> {
        let l = self.deps.leases.lock().unwrap_or_else(|p| p.into_inner());
        match p {
            ChannelPlatform::Sidecar => None,
            ChannelPlatform::Discord => l.discord.get(cid).copied(),
            ChannelPlatform::Telegram => l.telegram.get(cid).copied(),
            ChannelPlatform::Slack => l.slack.get(cid).copied(),
        }
    }
    pub fn worker_count(&self) -> (usize, usize, bool) {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        (
            st.discord_workers.len(),
            st.telegram_workers.len(),
            st.bridge_worker.is_some(),
        )
    }
    pub async fn shutdown(&self) {
        self.deps.live.shutdown().await;
        let tasks: Vec<_> = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (st.started, st.sink) = (false, None);
            std::mem::take(&mut st.discord_workers)
                .into_values()
                .chain(std::mem::take(&mut st.telegram_workers).into_values())
                .chain(st.bridge_worker.take())
                .chain(st.outbound_worker.take())
                .collect()
        };
        for t in tasks {
            t.stop_gracefully().await;
        }
        let now = now_ms();
        let (d, t, s) = {
            let mut l = self.deps.leases.lock().unwrap_or_else(|p| p.into_inner());
            l.slack_limiters.clear();
            (
                std::mem::take(&mut l.discord),
                std::mem::take(&mut l.telegram),
                std::mem::take(&mut l.slack),
            )
        };
        for (cid, seq) in d {
            let _ = self
                .deps
                .discord
                .leases()
                .release(&cid, &self.deps.holder_id, seq, now);
        }
        for (cid, seq) in t {
            let _ = self
                .deps
                .telegram
                .leases()
                .release(&cid, &self.deps.holder_id, seq, now);
        }
        for (cid, seq) in s {
            let _ = self
                .deps
                .slack
                .leases()
                .release(&cid, &self.deps.holder_id, seq, now);
        }
    }
}

impl Drop for UnifiedChannelSupervisor {
    fn drop(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        (st.started, st.sink) = (false, None);
        // The tasks end on their own; each still holds the runtime until then.
        drop(self.deps.live.cancel_all());
        for t in std::mem::take(&mut st.discord_workers)
            .into_values()
            .chain(std::mem::take(&mut st.telegram_workers).into_values())
            .chain(st.bridge_worker.take())
            .chain(st.outbound_worker.take())
        {
            t.signal_and_abort();
        }
    }
}

impl RuntimeDeps {
    fn has_managed_connections(&self) -> bool {
        let m = |x| x == ChannelConnectionMode::OAuthManaged;
        self.discord
            .list_connections()
            .unwrap_or_default()
            .iter()
            .any(|c| c.enabled && m(c.mode))
            || self
                .telegram
                .list_connections()
                .unwrap_or_default()
                .iter()
                .any(|c| c.enabled && m(c.mode))
            || self
                .slack
                .list_connections(now_ms())
                .unwrap_or_default()
                .iter()
                .any(|c| {
                    c.enabled
                        && !c.has_app_token
                        && self
                            .slack_oauth
                            .load(&c.connection_id)
                            .ok()
                            .flatten()
                            .is_some()
                })
    }
}

async fn wait_backoff(backoff: &mut Duration, rx: &watch::Receiver<bool>) -> bool {
    let mut wait_rx = rx.clone();
    tokio::select! {
        () = tokio::time::sleep(*backoff) => { *backoff = (*backoff * 2).min(Duration::from_secs(30)); true }
        _ = wait_rx.changed() => !*wait_rx.borrow(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlushCadence {
    /// Outbox had rows or pending acks/retries; keep responsive base cadence.
    ActiveOrPending,
    /// Outbox and pending acks are completely empty; back off adaptively.
    Idle,
    /// Empty, and no connection to serve either: rest until a wake-up. Leases are not renewed meanwhile.
    Unused,
}

/// Adaptive flush delay: stays at `base` while work or retryable rows exist, and doubles up to
/// `min(base * 8, 30s)` while completely idle (cutting idle wakeups ~85% without starving
/// retryable 429 rows or short test windows), and up to 30 s while there is nothing to serve.
pub(super) fn next_flush_delay(
    base: Duration,
    current: Duration,
    cadence: FlushCadence,
) -> Duration {
    let min_base = base.max(Duration::from_millis(10));
    match cadence {
        FlushCadence::ActiveOrPending => min_base,
        FlushCadence::Idle => {
            let max_idle = min_base
                .saturating_mul(8)
                .min(FLUSH_DELAY_MAX)
                .max(min_base);
            current.saturating_mul(2).clamp(min_base, max_idle)
        }
        FlushCadence::Unused => current
            .saturating_mul(2)
            .clamp(min_base, FLUSH_DELAY_MAX.max(min_base)),
    }
}

async fn run_periodic_flusher<R, F, Fut>(
    flush_every: Duration,
    notify: Arc<Notify>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut on_renew: R,
    mut on_flush: F,
) where
    R: FnMut(),
    F: FnMut() -> Fut,
    Fut: Future<Output = FlushCadence>,
{
    let base = flush_every.max(Duration::from_millis(10));
    let mut current_delay = base;
    let mut cadence = FlushCadence::Idle;
    let mut next_flush_at = tokio::time::Instant::now();
    let mut renew_tick = tokio::time::interval(LEASE_RENEW_INTERVAL);
    renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Keep one pinned `notified` armed across `renew_tick` AND across `on_flush().await` so
    // `notify_waiters()` can never be dropped in any select/poll gap.
    let mut notified = Box::pin(notify.notified());
    notified.as_mut().enable();
    loop {
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => if *shutdown_rx.borrow() { break; },
            _ = renew_tick.tick(), if cadence != FlushCadence::Unused => on_renew(),
            _ = tokio::time::sleep_until(next_flush_at) => {
                cadence = on_flush().await;
                let woken_during_flush = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(notified.as_mut().poll(cx).is_ready())
                })
                .await;
                if woken_during_flush {
                    notified = Box::pin(notify.notified());
                    notified.as_mut().enable();
                    current_delay = base;
                    next_flush_at = tokio::time::Instant::now();
                } else {
                    current_delay = next_flush_delay(base, current_delay, cadence);
                    next_flush_at = tokio::time::Instant::now() + current_delay;
                }
            }
            () = &mut notified => {
                notified = Box::pin(notify.notified());
                notified.as_mut().enable();
                current_delay = base;
                cadence = on_flush().await;
                let woken_during_flush = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(notified.as_mut().poll(cx).is_ready())
                })
                .await;
                if woken_during_flush {
                    notified = Box::pin(notify.notified());
                    notified.as_mut().enable();
                    next_flush_at = tokio::time::Instant::now();
                } else {
                    current_delay = next_flush_delay(base, current_delay, cadence);
                    next_flush_at = tokio::time::Instant::now() + current_delay;
                }
            }
        }
    }
}

fn redact_err(raw: &str, secrets: &[&str]) -> String {
    let r = goat2_secret_redaction::replacement();
    goat2_secret_redaction::redact_text(&goat2_secret_redaction::redact_exact_needles(
        raw, secrets, r,
    ))
}

fn id_str(v: &Value, k: &str) -> Option<String> {
    jstr(v, k).or_else(|| v.get(k).and_then(Value::as_i64).map(|n| n.to_string()))
}

#[cfg(test)]
mod flusher_adaptive_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn adaptive_flush_delay_backs_off_when_idle_and_resets_when_pending() {
        let base = Duration::from_secs(1);
        let d1 = next_flush_delay(base, base, FlushCadence::Idle);
        assert_eq!(d1, Duration::from_secs(2));
        let d2 = next_flush_delay(base, d1, FlushCadence::Idle);
        assert_eq!(d2, Duration::from_secs(4));
        let d3 = next_flush_delay(base, d2, FlushCadence::Idle);
        assert_eq!(d3, Duration::from_secs(8));
        let d4 = next_flush_delay(base, d3, FlushCadence::Idle);
        assert_eq!(d4, Duration::from_secs(8));
        assert_eq!(
            next_flush_delay(base, d4, FlushCadence::ActiveOrPending),
            base
        );
        // base > 30s must never panic in clamp().
        let large = Duration::from_secs(45);
        assert_eq!(next_flush_delay(large, large, FlushCadence::Idle), large);
    }

    #[tokio::test(start_paused = true)]
    async fn adaptive_flusher_cuts_idle_wakeups_and_never_loses_notify_waiters() {
        let notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let flushes = Arc::new(AtomicUsize::new(0));
        let flushes_bg = Arc::clone(&flushes);
        let notify_bg = Arc::clone(&notify);
        let task = tokio::spawn(run_periodic_flusher(
            Duration::from_secs(1),
            notify_bg,
            shutdown_rx,
            || {},
            move || {
                let count = flushes_bg.fetch_add(1, Ordering::SeqCst);
                let notify_inner = Arc::clone(&notify);
                async move {
                    if count == 0 {
                        // Fire notify_waiters() MID-FLUSH; pinned enable() must capture it!
                        tokio::task::yield_now().await;
                        notify_inner.notify_waiters();
                    }
                    FlushCadence::Idle
                }
            },
        ));

        // First flush + captured mid-flush notify_waiters() run immediately at t=0.
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(
            flushes.load(Ordering::SeqCst) >= 2,
            "mid-flush notify_waiters() must not be lost"
        );

        // Over 64s of idle time: fixed 1s loop would wake 64 times; adaptive (8s cap) <= 12 times!
        let before = flushes.load(Ordering::SeqCst);
        for _ in 0..64 {
            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
        }
        let delta = flushes.load(Ordering::SeqCst) - before;
        assert!(
            delta <= 14,
            "expected adaptive idle backoff (<= 14 flushes in 64s vs 64 fixed), got {delta}"
        );
        let _ = shutdown_tx.send(true);
        let _ = task.await;
    }
}

#[cfg(test)]
#[path = "managed_slack_tests.rs"]
mod managed_slack_tests;
