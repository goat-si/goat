//! Supervised production runtime loops for multi-platform bot channels:
//! BYOB Discord Gateway WS + outbox, BYOB Telegram `getUpdates` polling + outbox,
//! Managed `BridgeWsRunner` (nonce-correlated `telegram_deeplink_bound` + inbound events),
//! and host inbound/outbound glue (`UnifiedChannelInboundSink`).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    AppEventProvider, BotId, ChannelConnectionMode, ChannelConnectionStatus, ChannelPlatform,
    ChatAttachment, InputSource, ReplyAddress, RuntimeMode, ThreadId,
};
use goat2_host_api::{StreamingItem, ThreadLive};
use goat2_host_kit::push::{credentials as push_creds, sign::PushSigner, sign::node_id};
use serde_json::Value;
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::app_event_sink::{AppEventEnvelope, AppEventSink, AppEventSinkSlot};
use crate::attachments::{
    AttachmentStageSink, ChannelAttachmentFailure, ChannelAttachmentRef, ChannelDownloadOptions,
    download_channel_attachments_batch, sanitize_attachment_filename,
};
use crate::bridge_client::{
    BridgeHttpClient, BridgeInboundFrame, BridgeInboundHandler, BridgeJwtProvider, BridgeWsExit,
    BridgeWsRunner, BridgeWsState, PendingChannelOAuthStore,
};
use crate::discord::config_store::{DiscordConversation, DiscordOutboxEnqueueRequest};
use crate::discord::gateway::{DISCORD_DEFAULT_INTENTS, GatewayLoopEvent, run_gateway_loop};
use crate::discord::rest::DiscordRestError;
use crate::discord::{
    DiscordAuthDenyReason, DiscordChannelManager, DiscordInboundEvent, DiscordIngestOutcome,
};
use crate::live_progress::LiveProgress;
use crate::slack::conversations::SlackConversationStore;
use crate::slack::{
    SLACK_OWNER_ACCOUNT_ID, SlackChannelManager, SlackInboundEvent, SlackIngestOutcome,
};
use crate::slack_agent::AgentState;
use crate::slack_agent::live::{SlackLiveState, SlackMessage};
use crate::slack_attachments_extract::{append_failure_notices, extract_slack_attachments};
use crate::slack_bridge::short_hash;
use crate::slack_native::routing::{contains_bot_mention, strip_bot_mention};
use crate::slack_native::streams::StreamRegistry;
use crate::slack_native::web_api::SlackHttp;
use crate::slack_oauth::{
    SlackOAuthTokenStore, build_slack_thread_spec, clear_inbound_auth_notice_cooldown,
    inbound_auth_notice, slack_agent_target, slack_conversation_key_and_address,
};
use crate::telegram::bot_api::{
    KeyboardButtonRequestManagedBot, SendMessageOutcome, TelegramApiError, TelegramUpdate,
};
use crate::telegram::config_store::{TelegramConversation, TelegramOutboxEnqueueRequest};
use crate::telegram::format::{normalize_message_thread_id, parse_chat_id};
use crate::telegram::{
    AcceptedTelegramInput, TelegramAuthDenyReason, TelegramChannelManager,
    TelegramCompleteDeeplinkRequest, TelegramDedupKeys, TelegramInboundAttachmentMeta,
    TelegramInboundEvent, TelegramIngestOutcome, redact_telegram_error,
};
use zeroize::Zeroizing;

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

pub use unified_conversations::{
    ChannelReplyItem, ReplyItems, extract_reply_items, extract_reply_texts,
    is_unified_channel_thread, read_replies, read_reply_items, unified_wake_ids,
};
use unified_conversations::{ManagedSlackConv, ManagedSlackConvs};

use unified_discord_interactions::{
    DISCORD_INTERACTION_TTL_MS, DiscordInteractionTracker, PendingDiscordInteraction,
};

const DEFAULT_OUTBOX_FLUSH_INTERVAL: Duration = Duration::from_millis(250);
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

/// Host seam wired by `goat2-host-core` so Layer 2 runtime loops stay decoupled from `Host`.
#[async_trait]
pub trait UnifiedChannelInboundSink: Send + Sync {
    async fn deliver_inbound(&self, msg: UnifiedInboundMessage) -> Result<ThreadId, String>;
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
        let m = |x| x == ChannelConnectionMode::OAuthManaged;
        self.deps
            .discord
            .list_connections()
            .unwrap_or_default()
            .iter()
            .any(|c| c.enabled && m(c.mode))
            || self
                .deps
                .telegram
                .list_connections()
                .unwrap_or_default()
                .iter()
                .any(|c| c.enabled && m(c.mode))
            || self
                .deps
                .slack
                .list_connections(now_ms())
                .unwrap_or_default()
                .iter()
                .any(|c| {
                    c.enabled
                        && !c.has_app_token
                        && self
                            .deps
                            .slack_oauth
                            .load(&c.connection_id)
                            .ok()
                            .flatten()
                            .is_some()
                })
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
}

/// Adaptive flush delay: stays at `base` while work or retryable rows exist, and doubles up to
/// `min(base * 8, 30s)` while completely idle (cutting idle wakeups ~85% without starving
/// retryable 429 rows or short test windows).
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
                .min(Duration::from_secs(30))
                .max(min_base);
            current.saturating_mul(2).clamp(min_base, max_idle)
        }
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
            _ = renew_tick.tick() => on_renew(),
            _ = tokio::time::sleep_until(next_flush_at) => {
                let cadence = on_flush().await;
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
                let cadence = on_flush().await;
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

// -----------------------------------------------------------------------------
// BYOB Discord Gateway + Outbox Worker
// -----------------------------------------------------------------------------

fn ensure_discord_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Ok(Some(cur)) = deps.discord.leases().current_state(cid, now)
        && cur.active
        && cur.holder_machine_id.as_deref() == Some(deps.holder_id.as_str())
    {
        deps.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .discord
            .insert(cid.to_owned(), cur.lease_seq);
        return Some(cur.lease_seq);
    }
    let lease = deps
        .discord
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .discord
        .store()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .discord
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}

fn spawn_discord_byob_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    cid: String,
) -> Option<SupervisedTask> {
    let (lease_seq, token) = (
        ensure_discord_lease(&deps, &cid)?,
        deps.discord.load_bot_token(&cid).ok()??,
    );
    let initial_bot = deps
        .discord
        .store()
        .get_connection(&cid)
        .ok()
        .flatten()
        .and_then(|c| c.bot_user_id);
    unified_discord_turns::sweep_discord(&deps, &sink, &cid);
    let ((shutdown_tx, shutdown_rx), (events_tx, mut events_rx)) =
        (watch::channel(false), mpsc::channel::<GatewayLoopEvent>(64));
    let (d_gw, c_gw, rx_gw) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let h_gw = tokio::spawn(async move {
        let mut backoff = Duration::from_millis(250);
        let url = loop {
            if *rx_gw.borrow() {
                return;
            }
            match d_gw.discord.api().get_gateway_bot(&token).await {
                Ok(info) => break info.url,
                Err(err) => {
                    let redacted = redact_err(&err.to_string(), &[token.expose()]);
                    tracing::warn!(connection_id = %c_gw, error = %redacted, "discord get_gateway_bot failed");
                    if matches!(
                        err,
                        DiscordRestError::Unauthorized { .. } | DiscordRestError::InvalidToken
                    ) {
                        let _ = d_gw.discord.record_runtime_status(
                            &c_gw,
                            ChannelConnectionStatus::Error,
                            Some("invalid_token".into()),
                        );
                        return;
                    }
                    if !wait_backoff(&mut backoff, &rx_gw).await {
                        return;
                    }
                }
            }
        };
        run_gateway_loop(
            url,
            token,
            DISCORD_DEFAULT_INTENTS,
            initial_bot,
            events_tx,
            rx_gw,
        )
        .await;
    });
    let (d_in, c_in, mut rx_in) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let out_sink = sink.clone();
    let h_in = tokio::spawn(async move {
        loop {
            let ev = tokio::select! { biased; _ = rx_in.changed() => if *rx_in.borrow() { break; } else { continue; }, m = events_rx.recv() => match m { Some(e) => e, None => break } };
            match ev {
                GatewayLoopEvent::InboundMessage(msg) => {
                    let atts: Vec<ChannelAttachmentRef> = msg
                        .attachments
                        .into_iter()
                        .filter(|a| !a.url.trim().is_empty())
                        .map(|a| ChannelAttachmentRef {
                            channel_kind: "discord".into(),
                            external_id: a.id,
                            download_url: a.url,
                            filename: Some(a.filename),
                            declared_mime_type: a.content_type,
                            declared_size_bytes: (a.size > 0).then_some(a.size),
                        })
                        .collect();
                    let conv_key = crate::discord::manager::build_conversation_key(
                        msg.guild_id.as_deref(),
                        &msg.channel_id,
                        msg.thread_id.as_deref(),
                        msg.guild_id.is_none(),
                    );
                    if let Ok(Some(conv)) = d_in
                        .discord
                        .store()
                        .get_conversation_by_key(&c_in, &conv_key)
                    {
                        d_in.discord_interactions
                            .evict_edited_for_thread(&conv.thread_id);
                    }
                    let has_attachments = !atts.is_empty();
                    let inbound = DiscordInboundEvent {
                        connection_id: c_in.clone(),
                        holder_machine_id: d_in.holder_id.clone(),
                        lease_seq,
                        message_id: Some(msg.message_id),
                        interaction_id: None,
                        is_direct_message: msg.guild_id.is_none(),
                        guild_id: msg.guild_id,
                        channel_id: msg.channel_id,
                        discord_thread_id: msg.thread_id,
                        user_id: msg.author_id,
                        username: Some(msg.author_username),
                        author_is_bot: msg.author_is_bot,
                        text: msg.content,
                        has_attachments,
                        requested_runtime_mode: None,
                    };
                    if process_discord_inbound(&d_in, &sink, lease_seq, inbound, atts, None, false)
                        .await
                        .is_err()
                    {
                        tracing::warn!("Discord gateway message delivery was not confirmed");
                    }
                }
                GatewayLoopEvent::InboundInteraction(i) => {
                    if i.kind == 4 {
                        continue;
                    }
                    let is_link = i
                        .command_name
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case("link"));
                    let is_stop = i.kind == 3
                        && i.custom_id
                            .as_deref()
                            .is_some_and(crate::telegram::is_stop_callback_data);
                    if is_stop {
                        let _acknowledged = d_in
                            .discord
                            .api()
                            .ack_component(&i.interaction_id, &i.interaction_token)
                            .await;
                    } else if matches!(i.kind, 2 | 3 | 5) && !i.interaction_token.trim().is_empty()
                    {
                        let _ = d_in
                            .discord
                            .api()
                            .ack_interaction_deferred(
                                &i.interaction_id,
                                &i.interaction_token,
                                is_link,
                            )
                            .await;
                    }
                    let text = i
                        .text
                        .or_else(|| i.command_name.map(|c| format!("/{c}")))
                        .or(i.custom_id)
                        .unwrap_or_default();
                    let atts: Vec<ChannelAttachmentRef> = i
                        .attachments
                        .into_iter()
                        .filter(|a| !a.url.trim().is_empty())
                        .map(|a| ChannelAttachmentRef {
                            channel_kind: "discord".into(),
                            external_id: a.id,
                            download_url: a.url,
                            filename: Some(a.filename),
                            declared_mime_type: a.content_type,
                            declared_size_bytes: (a.size > 0).then_some(a.size),
                        })
                        .collect();
                    let is_dm = i.guild_id.is_none();
                    let pending_inter = (!i.interaction_token.trim().is_empty()).then(|| {
                        PendingDiscordInteraction {
                            application_id: i.application_id.clone(),
                            interaction_token: Zeroizing::new(i.interaction_token.clone()),
                            external_scope_id: i
                                .guild_id
                                .clone()
                                .unwrap_or_else(|| format!("user:{}", i.user_id)),
                            is_direct_message: is_dm,
                            ephemeral: is_link,
                            original: Arc::default(),
                            expires_at_ms: now_ms().saturating_add(DISCORD_INTERACTION_TTL_MS),
                        }
                    });
                    let has_attachments = !atts.is_empty();
                    let inbound = DiscordInboundEvent {
                        connection_id: c_in.clone(),
                        holder_machine_id: d_in.holder_id.clone(),
                        lease_seq,
                        message_id: None,
                        interaction_id: Some(i.interaction_id),
                        is_direct_message: is_dm,
                        guild_id: i.guild_id,
                        channel_id: i.channel_id.unwrap_or_default(),
                        discord_thread_id: None,
                        user_id: i.user_id,
                        username: Some(i.username),
                        author_is_bot: i.user_is_bot,
                        text,
                        has_attachments,
                        requested_runtime_mode: None,
                    };
                    let _ = process_discord_inbound(
                        &d_in,
                        &sink,
                        lease_seq,
                        inbound,
                        atts,
                        pending_inter,
                        false,
                    )
                    .await;
                }
                GatewayLoopEvent::FatalError { code, reason } => {
                    let msg = match code {
                        Some(4014) => "Discord Gateway rejected intents (4014): enable Message Content Intent in Discord Developer Portal > Bot > Privileged Gateway Intents.".to_owned(),
                        Some(4004) => "invalid_token".to_owned(),
                        _ => reason,
                    };
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Error,
                        Some(msg),
                    );
                    break;
                }
                GatewayLoopEvent::Disconnected => break,
                GatewayLoopEvent::Ready { .. } => {
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Connected,
                        None,
                    );
                }
                GatewayLoopEvent::Reconnecting { .. } => {
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Reconnecting,
                        None,
                    );
                }
            }
        }
    });
    let ((d1, c1), (d2, c2)) = ((deps.clone(), cid.clone()), (deps.clone(), cid));
    let h_out = tokio::spawn(run_periodic_flusher(
        deps.outbox_flush_interval,
        deps.outbox_notify.clone(),
        shutdown_rx,
        move || {
            let _ = d1
                .discord
                .leases()
                .renew(&c1, &d1.holder_id, lease_seq, now_ms());
        },
        move || {
            let (d, s, c) = (d2.clone(), out_sink.clone(), c2.clone());
            async move {
                unified_discord_outbox::flush_byob_discord(&d, &s, &c, lease_seq).await;
                if d.discord.store().has_active_outbox(Some(&c)) {
                    FlushCadence::ActiveOrPending
                } else {
                    FlushCadence::Idle
                }
            }
        },
    ));
    Some(SupervisedTask {
        shutdown_tx,
        handles: vec![h_gw, h_in, h_out],
    })
}

async fn send_direct_discord_interaction_notice(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    pending: &PendingDiscordInteraction,
    managed: bool,
    message: &str,
) {
    if managed {
        let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) else {
            return;
        };
        let mut payload = serde_json::json!({
            "action": "edit_interaction_original",
            "externalScopeId": pending.external_scope_id,
            "interactionToken": pending.interaction_token.as_str(),
            "content": message,
        });
        if !pending.application_id.is_empty() {
            payload["applicationId"] = serde_json::json!(pending.application_id);
        }
        let _ = deps
            .bridge_http
            .send_managed_outbound(&jwt, &nid, ChannelPlatform::Discord, payload)
            .await;
    } else {
        let _ = deps
            .discord
            .api()
            .edit_interaction_original(
                &pending.application_id,
                pending.interaction_token.as_str(),
                message,
            )
            .await;
    }
}

async fn process_discord_inbound(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    lease_seq: u64,
    event: DiscordInboundEvent,
    attachments: Vec<ChannelAttachmentRef>,
    pending_interaction: Option<PendingDiscordInteraction>,
    managed: bool,
) -> Result<(), String> {
    if unified_discord_turns::is_stop_press(&event) {
        let press = pending_interaction.as_ref();
        return unified_discord_turns::handle_discord_stop(deps, sink, event, press).await;
    }
    let now = now_ms();
    let is_interaction = event.interaction_id.is_some();
    let is_direct_message = event.is_direct_message;
    let (cid, channel_id, guild_id, d_tid, sender_id) = (
        event.connection_id.clone(),
        event.channel_id.clone(),
        event.guild_id.clone(),
        event.discord_thread_id.clone(),
        event.user_id.clone(),
    );
    let msg_key = event
        .message_id
        .clone()
        .or_else(|| event.interaction_id.clone())
        .unwrap_or_else(short_id);
    let outcome = deps
        .discord
        .admit_event(event, None, now)
        .map_err(|e| e.to_string())?;
    match outcome {
        DiscordIngestOutcome::Accepted(acc) => {
            let target_tid = acc
                .existing_thread_id
                .clone()
                .unwrap_or_else(|| acc.suggested_thread_id.clone());
            let token_for_rekey = pending_interaction
                .as_ref()
                .map(|p| p.interaction_token.as_str().to_owned());
            if let Some(ref pi) = pending_interaction {
                deps.discord_interactions
                    .push_thread_interaction(&target_tid, pi.clone(), now);
            }
            let prev_conv = if acc.start_new_conversation {
                deps.discord
                    .store()
                    .get_conversation_by_key(&cid, &acc.conversation_key)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let pre_conv = DiscordConversation {
                connection_id: cid.clone(),
                conversation_key: acc.conversation_key.clone(),
                thread_id: target_tid.clone(),
                pinned_bot_id: acc.target_bot_id.clone(),
                guild_id: guild_id.clone(),
                channel_id: channel_id.clone(),
                discord_thread_id: d_tid.clone(),
                notified_seq: 0,
                created_at_ms: now,
            };
            let pre_inserted = if acc.start_new_conversation {
                deps.discord.store().upsert_conversation(&pre_conv).is_ok()
            } else if acc.existing_thread_id.is_none() {
                deps.discord
                    .store()
                    .insert_or_get_conversation(&pre_conv)
                    .is_ok()
            } else {
                false
            };

            let config = deps.discord.store().get_connection(&cid).ok().flatten();
            let identity = serde_json::json!({
                "platform":"discord","connectionId":cid,"guildId":guild_id,
                "channelId":channel_id,"threadId":d_tid,
                "guildName":config.as_ref().filter(|c|guild_id.is_some() && c.guild_id==guild_id).and_then(|c|c.guild_name.as_deref()).map(|s|goat2_contracts::text::clamp_chars(s,128)),
                "botHandle":config.as_ref().and_then(|c|c.bot_handle.as_deref()).map(|s|goat2_contracts::text::clamp_chars(s,128)),
            });
            let msg = UnifiedInboundMessage {
                platform: ChannelPlatform::Discord,
                connection_id: acc.connection_id.clone(),
                conversation_key: acc.conversation_key.clone(),
                existing_thread_id: acc.existing_thread_id.clone(),
                suggested_thread_id: acc.suggested_thread_id.clone(),
                input_source: acc.input_source.clone(),
                sender_id: sender_id.clone(),
                linked: acc.linked,
                text: crate::channel_tools::with_identity(&acc.text, identity),
                effective_runtime_mode: acc.effective_runtime_mode.clone(),
                target_bot_id: acc.target_bot_id.clone(),
                client_request_id: format!("discord:{cid}:{msg_key}"),
                attachments,
                auth_header_value: None,
            };
            // A run on another machine has no live events here.
            let delivered = match deps.route(&msg).await {
                Ok(Some(tid)) => Ok((tid, false)),
                Ok(None) => sink.deliver_inbound(msg).await.map(|tid| (tid, true)),
                Err(err) => Err(err),
            };
            let (tid, routed_locally) = match delivered {
                Ok(delivered) => delivered,
                Err(err) => {
                    if let Some(ref tok) = token_for_rekey {
                        deps.discord_interactions
                            .remove_thread_token(&target_tid, tok);
                    }
                    if pre_inserted {
                        let _ = deps
                            .discord
                            .store()
                            .delete_conversation_by_thread(&target_tid);
                        if let Some(prev) = prev_conv {
                            let _ = deps.discord.store().upsert_conversation(&prev);
                        }
                    }
                    if let Some(ref pi) = pending_interaction {
                        send_direct_discord_interaction_notice(
                            deps,
                            sink,
                            pi,
                            managed,
                            "GOAT couldn't process that request right now. Please try again.",
                        )
                        .await;
                    } else if !managed
                        && !is_interaction
                        && let Some(message_id) = acc.dedup_keys.message_id
                    {
                        // Gateway resume already passed this message. A lost Hub reply can
                        // also mean admission succeeded, so avoid promising it was dropped.
                        let notice = DiscordOutboxEnqueueRequest {
                            connection_id: cid,
                            idempotency_key: format!("delivery-unconfirmed:{message_id}"),
                            lease_seq,
                            channel_id,
                            discord_thread_id: d_tid,
                            reply_to_message_id: Some(message_id),
                            target_external_user_id: Some(sender_id),
                            text: "GOAT couldn't confirm delivery. If you don't get a reply, please try again.".into(),
                            max_attempts: None,
                        };
                        if deps
                            .discord
                            .enqueue_outbox_reply(notice, &deps.holder_id, now_ms())
                            .is_ok()
                        {
                            deps.outbox_notify.notify_waiters();
                        } else {
                            tracing::warn!("Could not queue Discord delivery failure notice");
                        }
                    }
                    return Err(err);
                }
            };
            let app_event = AppEventEnvelope {
                provider: AppEventProvider::Discord,
                connection_id: cid.clone(),
                account_id: acc.goat_account_id.clone(),
                event_type: if is_direct_message {
                    "message.direct"
                } else {
                    "message"
                }
                .into(),
                channel_id: Some(channel_id.clone()),
                conversation_key: Some(acc.conversation_key.clone()),
                sender_id: Some(sender_id.clone()),
                dedup_key: format!("discord:{cid}:{msg_key}"),
                text: acc.text.clone(),
                payload: serde_json::json!({
                    "guildId": guild_id.clone(),
                    "channelId": channel_id.clone(),
                    "threadId": d_tid.clone(),
                    "messageId": msg_key,
                    "senderId": sender_id.clone(),
                    "text": acc.text.clone(),
                    "isDirect": is_direct_message,
                }),
                ingress_signature_verified: true,
                received_at_ms: i64::try_from(now).unwrap_or(i64::MAX),
            };
            if deps.app_event_sink.offer(app_event).is_err() {
                tracing::warn!(kind = "retryable", "Discord app event admission failed");
            }
            if routed_locally {
                unified_discord_turns::follow_discord_turn(
                    deps,
                    sink,
                    unified_discord_turns::DiscordTurn {
                        connection: &cid,
                        channel: d_tid.as_deref().unwrap_or(&channel_id).trim(),
                        direct: is_direct_message,
                        sender: sender_id.trim(),
                        thread: &tid,
                        text: &acc.text,
                        linked: acc.linked,
                        since_ms: now,
                        command: pending_interaction.as_ref(),
                    },
                );
            }
            if tid.as_str() != target_tid {
                if let Some(ref tok) = token_for_rekey {
                    deps.discord_interactions.rekey_thread_interaction(
                        &target_tid,
                        tid.as_str(),
                        tok,
                        now,
                    );
                }
                if pre_inserted {
                    let _ = deps
                        .discord
                        .store()
                        .delete_conversation_by_thread(&target_tid);
                }
                let conv = DiscordConversation {
                    connection_id: cid,
                    conversation_key: acc.conversation_key,
                    thread_id: tid.as_str().to_owned(),
                    pinned_bot_id: acc.target_bot_id,
                    guild_id,
                    channel_id,
                    discord_thread_id: d_tid,
                    notified_seq: 0,
                    created_at_ms: now,
                };
                if acc.start_new_conversation {
                    let _ = deps.discord.store().upsert_conversation(&conv);
                } else {
                    let _ = deps.discord.store().insert_or_get_conversation(&conv);
                }
            }
            let _ = deps.discord.commit_admitted(&acc.dedup_keys, now_ms());
        }
        DiscordIngestOutcome::AccountLinked { .. }
        | DiscordIngestOutcome::BotNotice { .. }
        | DiscordIngestOutcome::LinkCodeRejected { .. }
        | DiscordIngestOutcome::LinkCodeLockedOut { .. }
        | DiscordIngestOutcome::Denied {
            reason:
                DiscordAuthDenyReason::AccountNotLinked
                | DiscordAuthDenyReason::ChannelNotAllowed { .. }
                | DiscordAuthDenyReason::GuildMismatch { .. }
                | DiscordAuthDenyReason::ConnectionDisabled
                | DiscordAuthDenyReason::EmptyChannelId,
        } => {
            let notice: Option<(&str, String, bool)> = match outcome {
                DiscordIngestOutcome::AccountLinked { .. } => Some((
                    "linked",
                    "Your Discord account is now linked to GOAT.".into(),
                    false,
                )),
                DiscordIngestOutcome::BotNotice { message, .. } => Some(("notice", message, false)),
                DiscordIngestOutcome::LinkCodeRejected { remaining_attempts } => Some((
                    "link-rejected",
                    format!(
                        "Invalid or expired link code. Remaining attempts: {remaining_attempts}."
                    ),
                    false,
                )),
                DiscordIngestOutcome::LinkCodeLockedOut { .. } => Some((
                    "link-locked",
                    "Too many failed link attempts. Wait 15 minutes and generate a new link code in GOAT Settings > Channels > Discord.".into(),
                    false,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::AccountNotLinked,
                } if is_direct_message || is_interaction => {
                    let text = if managed {
                        "Your Discord account is not linked to GOAT yet. Generate a one-time code in GOAT Settings > Channels > Discord and run /link <code>."
                    } else {
                        "Your Discord account is not linked to GOAT yet. Generate a one-time code in GOAT Settings > Channels > Discord and send /link <code> or DM link <code>."
                    };
                    Some(("unlinked", text.into(), false))
                }
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::ChannelNotAllowed { .. },
                } if is_direct_message || is_interaction => Some((
                    "channel-denied",
                    "This Discord channel is not enabled for GOAT. Update Channel Scope in GOAT Settings > Channels > Discord.".into(),
                    false,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::GuildMismatch { .. },
                } if is_interaction => Some((
                    "guild-denied",
                    "This Discord server does not match the connected GOAT Discord integration."
                        .into(),
                    true,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::ConnectionDisabled,
                } if is_interaction => Some((
                    "disabled",
                    "This Discord connection is currently disabled in GOAT Settings > Channels > Discord.".into(),
                    true,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::EmptyChannelId,
                } if is_interaction => Some((
                    "invalid-channel",
                    "Discord did not include a channel for this interaction. Try again from a server channel or DM.".into(),
                    true,
                )),
                _ => None,
            };
            let Some((prefix, text, direct_only)) = notice else {
                return Ok(());
            };
            if direct_only || channel_id.trim().is_empty() {
                if let Some(ref pi) = pending_interaction {
                    send_direct_discord_interaction_notice(deps, sink, pi, managed, &text).await;
                }
                return Ok(());
            }
            let idem_key = format!("{prefix}:{msg_key}");
            if let Some(pi) = pending_interaction {
                deps.discord_interactions
                    .insert_notice(&cid, &idem_key, pi, now);
            }
            let req = DiscordOutboxEnqueueRequest {
                connection_id: cid.clone(),
                idempotency_key: idem_key.clone(),
                lease_seq,
                channel_id,
                discord_thread_id: d_tid,
                reply_to_message_id: None,
                target_external_user_id: Some(sender_id),
                text,
                max_attempts: None,
            };
            if deps
                .discord
                .enqueue_outbox_reply(req, &deps.holder_id, now)
                .is_err()
            {
                deps.discord_interactions.remove_notice(&cid, &idem_key);
                return Ok(());
            }
            deps.outbox_notify.notify_waiters();
            deps.managed_outbox_notify.notify_one();
        }
        DiscordIngestOutcome::RejectedStaleLease { .. } => return Err("stale discord lease".into()),
        _ => {}
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// BYOB Telegram Polling + Outbox Worker
// -----------------------------------------------------------------------------

fn ensure_telegram_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Some(seq) = deps
        .leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .telegram
        .get(cid)
        .copied()
        && deps
            .telegram
            .leases()
            .verify_fence(cid, &deps.holder_id, seq, now)
            .is_ok()
    {
        return Some(seq);
    }
    let lease = deps
        .telegram
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .telegram
        .store()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .telegram
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}

fn spawn_telegram_byob_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    cid: String,
) -> Option<SupervisedTask> {
    let origin = deps.telegram.poll_origin(&cid)?;
    let (lease_seq, token) = (
        ensure_telegram_lease(&deps, &cid)?,
        deps.telegram.load_bot_token(&cid).ok()??,
    );
    let initial_offset = deps
        .telegram
        .store()
        .get_connection(&cid)
        .ok()
        .flatten()
        .map_or(0, |c| c.polling_offset);
    unified_telegram_turns::sweep_telegram(&deps, &sink, &cid);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (d_p, c_p, rx_p) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let h_poll = tokio::spawn(async move {
        let (mut offset, mut backoff) = (initial_offset, Duration::from_millis(250));
        loop {
            if *rx_p.borrow() || d_p.telegram.poll_origin(&c_p) != Some(origin) {
                return;
            }
            let api = d_p.telegram.api().clone();
            let res = api
                .run_polling_loop(
                    &token,
                    offset,
                    d_p.telegram_poll_timeout_secs,
                    rx_p.clone(),
                    |upd| {
                        let (d, s, c, tok) =
                            (d_p.clone(), sink.clone(), c_p.clone(), token.clone());
                        async move {
                            if d.telegram.poll_origin(&c) != Some(origin) {
                                return Ok(());
                            }
                            let managed_bot_info = upd
                                .managed_bot
                                .as_ref()
                                .map(|m| (m.bot.id, m.user.id.to_string(), m.user.id.to_string()))
                                .or_else(|| {
                                    let msg = upd.message.as_ref()?;
                                    let created = msg.managed_bot_created.as_ref()?;
                                    if msg.chat.chat_type != "private" {
                                        return None;
                                    }
                                    let from = msg.from.as_ref()?;
                                    if from.is_bot {
                                        return None;
                                    }
                                    Some((
                                        created.bot.id,
                                        from.id.to_string(),
                                        msg.chat.id.to_string(),
                                    ))
                                });
                            if let Some((bot_id, owner_uid, reply_chat)) = managed_bot_info {
                                let parent_enabled = d
                                    .telegram
                                    .get_connection(&c)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|(cfg, _)| cfg.enabled);
                                let verified_link = if parent_enabled {
                                    d.telegram
                                        .store()
                                        .lookup_linked_user(&c, &owner_uid)
                                        .ok()
                                        .flatten()
                                        .filter(|l| {
                                            l.runtime_mode_ceiling == RuntimeMode::FullAccess
                                        })
                                } else {
                                    None
                                };
                                let new_cid = format!("telegram-managed-bot-{bot_id}");
                                let already_provisioned = d
                                    .telegram
                                    .get_connection(&new_cid)
                                    .ok()
                                    .flatten()
                                    .is_some();
                                if let Some(link) = verified_link
                                    && !already_provisioned
                                    && let Ok(cfg) = d
                                        .telegram
                                        .provision_managed_bot_for_owner(
                                            &tok,
                                            bot_id,
                                            Some(new_cid),
                                            Some((
                                                &owner_uid,
                                                &link.account_id,
                                                link.runtime_mode_ceiling,
                                            )),
                                            now_ms(),
                                        )
                                        .await
                                {
                                    activate_telegram_byob_worker(&d, &s, &cfg.connection_id);
                                    let handle = cfg
                                        .bot_handle
                                        .as_deref()
                                        .map(|h| format!("@{}", h.trim_start_matches('@')))
                                        .unwrap_or_else(|| cfg.connection_id.clone());
                                    enqueue_telegram_notice(
                                        &d,
                                        c.clone(),
                                        format!("managed-bot-ready:{bot_id}"),
                                        lease_seq,
                                        reply_chat,
                                        None,
                                        Some(owner_uid),
                                        format!(
                                            "Your dedicated GOAT bot {handle} is ready! Open it in Telegram to start chatting."
                                        ),
                                        now_ms(),
                                    );
                                }
                                return Ok::<(), String>(());
                            }
                            if let Some(ev) =
                                telegram_update_to_event(&c, &d.holder_id, lease_seq, upd)
                            {
                                process_telegram_inbound(&d, &s, lease_seq, ev, origin).await?;
                            }
                            Ok::<(), String>(())
                        }
                    },
                    |next| {
                        if d_p.telegram.poll_origin(&c_p) != Some(origin) {
                            return Err("Telegram poller replaced".to_owned());
                        }
                        d_p.telegram
                            .store()
                            .commit_polling_offset(&c_p, next)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    },
                )
                .await;
            match res {
                Ok(n) => {
                    offset = n;
                    if *rx_p.borrow() {
                        return;
                    }
                }
                Err(TelegramApiError::PollingConflict { description }) => {
                    let _ = d_p.telegram.record_runtime_error(
                        &c_p,
                        &format!(
                            "Telegram polling conflict (409): another poller or webhook is active ({description})"
                        ),
                        &[&token],
                    );
                    return;
                }
                Err(_) if !wait_backoff(&mut backoff, &rx_p).await => return,
                Err(_) => {}
            }
        }
    });
    let ((d1, c1), (d2, c2)) = ((deps.clone(), cid.clone()), (deps.clone(), cid));
    let h_out = tokio::spawn(run_periodic_flusher(
        deps.outbox_flush_interval,
        deps.outbox_notify.clone(),
        shutdown_rx,
        move || {
            let _ = d1
                .telegram
                .leases()
                .renew(&c1, &d1.holder_id, lease_seq, now_ms());
        },
        move || {
            let (d, c) = (d2.clone(), c2.clone());
            async move {
                let _ = d
                    .telegram
                    .flush_outbox(&c, &d.holder_id, lease_seq, now_ms(), OUTBOX_BATCH_LIMIT)
                    .await;
                if d.telegram.store().has_active_outbox(Some(&c)) {
                    FlushCadence::ActiveOrPending
                } else {
                    FlushCadence::Idle
                }
            }
        },
    ));
    Some(SupervisedTask {
        shutdown_tx,
        handles: vec![h_poll, h_out],
    })
}

fn telegram_update_to_event(
    cid: &str,
    holder: &str,
    lease_seq: u64,
    upd: TelegramUpdate,
) -> Option<TelegramInboundEvent> {
    if let Some(m) = upd.message {
        let mut attachments = Vec::new();
        if let Some(doc) = m.document {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: doc.file_id,
                file_name: doc.file_name,
                mime_type: doc.mime_type,
                file_size: doc.file_size,
            });
        }
        if let Some(p) = m.photo.into_iter().last() {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: p.file_id,
                file_name: Some("photo.jpg".into()),
                mime_type: Some("image/jpeg".into()),
                file_size: p.file_size,
            });
        }
        if let Some(audio) = m.audio {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: audio.file_id,
                file_name: audio.file_name.or_else(|| Some("audio.mp3".into())),
                mime_type: audio.mime_type.or_else(|| Some("audio/mpeg".into())),
                file_size: audio.file_size,
            });
        }
        if let Some(video) = m.video {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: video.file_id,
                file_name: video.file_name.or_else(|| Some("video.mp4".into())),
                mime_type: video.mime_type.or_else(|| Some("video/mp4".into())),
                file_size: video.file_size,
            });
        }
        if let Some(voice) = m.voice {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: voice.file_id,
                file_name: Some("voice.ogg".into()),
                mime_type: voice.mime_type.or_else(|| Some("audio/ogg".into())),
                file_size: voice.file_size,
            });
        }
        let user_id = m
            .from
            .as_ref()
            .map(|u| u.id.to_string())
            .unwrap_or_default();
        let user_display_name = m.from.as_ref().and_then(|u| {
            u.username
                .clone()
                .or_else(|| (!u.first_name.is_empty()).then(|| u.first_name.clone()))
        });
        return Some(TelegramInboundEvent {
            connection_id: cid.to_owned(),
            holder_machine_id: holder.to_owned(),
            lease_seq,
            update_id: Some(upd.update_id),
            callback_query_id: None,
            chat_id: m.chat.id.to_string(),
            chat_title: m.chat.title,
            message_thread_id: m.message_thread_id,
            is_direct_message: m.chat.chat_type == "private",
            user_id,
            user_display_name,
            is_bot: m.from.as_ref().is_some_and(|u| u.is_bot),
            message_id: m.message_id.to_string(),
            text: m.text.or(m.caption).unwrap_or_default(),
            requested_runtime_mode: None,
            attachments,
            active_bot_ids: None,
        });
    }
    let cb = upd.callback_query?;
    let chat = cb.message.as_ref().map(|m| &m.chat);
    Some(TelegramInboundEvent {
        connection_id: cid.to_owned(),
        holder_machine_id: holder.to_owned(),
        lease_seq,
        update_id: Some(upd.update_id),
        callback_query_id: Some(cb.id.clone()),
        chat_id: chat.map(|c| c.id.to_string()).unwrap_or_default(),
        chat_title: chat.and_then(|c| c.title.clone()),
        message_thread_id: cb.message.as_ref().and_then(|m| m.message_thread_id),
        is_direct_message: chat.is_some_and(|c| c.chat_type == "private"),
        user_id: cb.from.id.to_string(),
        user_display_name: cb.from.username.or(Some(cb.from.first_name)),
        is_bot: cb.from.is_bot,
        message_id: cb
            .message
            .as_ref()
            .map(|m| m.message_id.to_string())
            .unwrap_or(cb.id),
        text: cb.data.unwrap_or_default(),
        requested_runtime_mode: None,
        attachments: Vec::new(),
        active_bot_ids: None,
    })
}

async fn resolve_telegram_attachments(
    deps: &RuntimeDeps,
    cid: &str,
    acc: &AcceptedTelegramInput,
) -> (Vec<ChannelAttachmentRef>, String) {
    let (mut refs, mut failures) = (Vec::new(), Vec::new());
    let fail = |id: &str, name: Option<&str>, reason: String| ChannelAttachmentFailure {
        external_id: id.to_owned(),
        filename: sanitize_attachment_filename(name, Some(id)),
        reason,
    };
    if !acc.byob_attachments.is_empty() {
        match deps.telegram.load_bot_token(cid).ok().flatten() {
            Some(tok) => {
                for m in &acc.byob_attachments {
                    match deps
                        .telegram
                        .api()
                        .get_file(ChannelConnectionMode::Byob, &tok, &m.file_id)
                        .await
                    {
                        Ok(f) => refs.push(ChannelAttachmentRef {
                            channel_kind: "telegram".into(),
                            external_id: m.file_id.clone(),
                            download_url: f.download_url,
                            filename: m.file_name.clone(),
                            declared_mime_type: m.mime_type.clone(),
                            declared_size_bytes: f.file_size.or(m.file_size),
                        }),
                        Err(e) => failures.push(fail(
                            &m.file_id,
                            m.file_name.as_deref(),
                            redact_telegram_error(&e.to_string(), &[&tok]),
                        )),
                    }
                }
            }
            None => {
                for m in &acc.byob_attachments {
                    failures.push(fail(
                        &m.file_id,
                        m.file_name.as_deref(),
                        "Telegram BYOB token unavailable".into(),
                    ));
                }
            }
        }
    }
    for n in &acc.managed_attachment_notices {
        failures.push(fail(&n.file_id, n.file_name.as_deref(), n.notice.clone()));
    }
    (
        refs,
        append_failure_notices(acc.text.clone(), &failures, BLOB_THRESHOLD_BYTES),
    )
}

fn activate_telegram_byob_worker(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
) {
    let Some(state_arc) = deps.supervisor_state.upgrade() else {
        return;
    };
    let mut st = state_arc.lock().unwrap_or_else(|p| p.into_inner());
    if !st.started {
        return;
    }
    if let Some(prev) = st.telegram_workers.remove(cid) {
        prev.signal_and_abort();
    }
    if deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::Byob)
        && let Some(task) = spawn_telegram_byob_worker(deps.clone(), sink.clone(), cid.to_owned())
    {
        st.telegram_workers.insert(cid.to_owned(), task);
    }
}

async fn answer_telegram_callback_best_effort(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    chat_id: &str,
    callback_query_id: &str,
) {
    let mode = deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .map(|(c, _)| c.mode);
    match mode {
        Some(ChannelConnectionMode::Byob) => {
            if let Some(tok) = deps.telegram.load_bot_token(cid).ok().flatten() {
                let _ = deps
                    .telegram
                    .api()
                    .answer_callback_query(&tok, callback_query_id, None, false)
                    .await;
            }
        }
        Some(ChannelConnectionMode::OAuthManaged) => {
            if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) {
                let _ = deps
                    .bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        serde_json::json!({
                            "chatId": chat_id,
                            "method": "answerCallbackQuery",
                            "payload": { "callback_query_id": callback_query_id },
                        }),
                    )
                    .await;
            }
        }
        None => {}
    }
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit request parameters for Bot API 9.6 managed bot prompt
async fn send_telegram_managed_bot_prompt(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    lease_seq: u64,
    chat_id: &str,
    sender_id: &str,
    msg_key: &str,
    suggested_name: Option<String>,
    suggested_username: Option<String>,
    now: u64,
) {
    let request_id = ((now % 2_000_000_000) as i32).max(1);
    let prompt_text = "Tap the button below to create your dedicated GOAT bot in Telegram:";
    let button_text = "Create GOAT Bot";
    let mode = deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .map(|(c, _)| c.mode);
    let err_msg = match mode {
        Some(ChannelConnectionMode::Byob) => {
            match (
                deps.telegram.load_bot_token(cid).ok().flatten(),
                parse_chat_id(chat_id).ok(),
            ) {
                (Some(tok), Some(chat_i64)) => {
                    let req = KeyboardButtonRequestManagedBot {
                        request_id,
                        suggested_name,
                        suggested_username,
                    };
                    match deps
                        .telegram
                        .api()
                        .send_managed_bot_request(&tok, chat_i64, prompt_text, button_text, &req)
                        .await
                    {
                        SendMessageOutcome::Delivered { .. } => None,
                        SendMessageOutcome::PermanentError { message, .. }
                        | SendMessageOutcome::RateLimited { message, .. }
                        | SendMessageOutcome::Ambiguous { message } => Some(message),
                    }
                }
                _ => Some("Telegram bot token or chat_id unavailable".into()),
            }
        }
        Some(ChannelConnectionMode::OAuthManaged) => {
            if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) {
                let mut mb_req = serde_json::json!({
                    "request_id": request_id,
                    "button_text": button_text,
                });
                if let Some(name) = suggested_name {
                    mb_req["suggested_name"] = serde_json::json!(name);
                }
                if let Some(username) = suggested_username {
                    mb_req["suggested_username"] = serde_json::json!(username);
                }
                deps.bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        serde_json::json!({
                            "chatId": chat_id,
                            "method": "sendMessage",
                            "payload": {
                                "text": prompt_text,
                                "managed_bot_request": mb_req,
                            },
                        }),
                    )
                    .await
                    .err()
                    .map(|e| redact_err(&e.to_string(), &[&jwt]))
            } else {
                Some("GOAT host entitlement unavailable".into())
            }
        }
        None => Some("Telegram connection unavailable".into()),
    };
    if err_msg.is_some() {
        enqueue_telegram_notice(
            deps,
            cid.to_owned(),
            format!("createbot-err:{msg_key}"),
            lease_seq,
            chat_id.to_owned(),
            None,
            Some(sender_id.to_owned()),
            "Could not open Telegram managed-bot creation. Make sure Bot Management Mode is enabled in @BotFather and try again.".into(),
            now,
        );
    }
}

fn allow_telegram_notice_cooldown(deps: &RuntimeDeps, cid: &str, sender_id: &str) -> bool {
    const COOLDOWN: Duration = Duration::from_secs(60);
    const MAX_ENTRIES: usize = 2_048;
    let now = Instant::now();
    let mut map = deps
        .tg_notice_cooldown
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let key = (cid.to_owned(), sender_id.to_owned());
    if let Some(last) = map.get(&key)
        && now.saturating_duration_since(*last) < COOLDOWN
    {
        return false;
    }
    if map.len() >= MAX_ENTRIES {
        map.retain(|_, ts| now.saturating_duration_since(*ts) < COOLDOWN);
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
    }
    map.insert(key, now);
    true
}

async fn process_telegram_inbound(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    lease_seq: u64,
    event: TelegramInboundEvent,
    origin: crate::telegram::InboundOrigin,
) -> Result<(), String> {
    let (
        now,
        cid,
        chat_id,
        sender_id,
        update_id,
        callback_query_id,
        normalized_thread_id,
        is_direct_message,
    ) = (
        now_ms(),
        event.connection_id.clone(),
        event.chat_id.clone(),
        event.user_id.clone(),
        event.update_id,
        event.callback_query_id.clone(),
        normalize_message_thread_id(event.message_thread_id),
        event.is_direct_message,
    );
    let msg_key = update_id
        .map(|u| u.to_string())
        .or_else(|| callback_query_id.clone())
        .unwrap_or_else(|| event.message_id.clone());
    let chat_title = event.chat_title.clone();
    if let Some(ref cb_id) = callback_query_id
        && crate::telegram::is_stop_callback_data(&event.text)
    {
        return unified_telegram_turns::handle_telegram_stop_callback(
            deps, sink, &event, origin, cb_id,
        )
        .await;
    }
    let outcome = deps
        .telegram
        .admit_from_transport(event, now, Some(origin))
        .map_err(|e| e.to_string())?;
    if let Some(ref cb_id) = callback_query_id
        && !matches!(
            outcome,
            TelegramIngestOutcome::RejectedStaleLease { .. }
                | TelegramIngestOutcome::OwnMessage
                | TelegramIngestOutcome::Duplicate
                | TelegramIngestOutcome::Denied {
                    reason: TelegramAuthDenyReason::ConnectionDisabled
                        | TelegramAuthDenyReason::EmptyChatId
                        | TelegramAuthDenyReason::EmptyUserId
                        | TelegramAuthDenyReason::ChatNotAllowed { .. }
                }
        )
    {
        answer_telegram_callback_best_effort(deps, sink, &cid, &chat_id, cb_id).await;
    }
    match outcome {
        TelegramIngestOutcome::Accepted(acc) => {
            // The Hub snapshots the conversation during delivery. Reserve the
            // route first, so even a lost seal reply retries on the same thread.
            let candidate = format!(
                "{}{}",
                acc.suggested_thread_id_prefix,
                uuid::Uuid::new_v4().simple()
            );
            let mapped = deps
                .telegram
                .store()
                .insert_or_get_conversation(&TelegramConversation {
                    connection_id: cid.clone(),
                    conversation_key: acc.conversation_key.clone(),
                    thread_id: candidate.clone(),
                    pinned_bot_id: acc.bound_bot_id.clone(),
                    chat_id: chat_id.clone(),
                    message_thread_id: acc.normalized_message_thread_id,
                    notified_seq: 0,
                    created_at_ms: now,
                })
                .map_err(|e| e.to_string())?;
            let existing_thread_id =
                (mapped.thread_id != candidate).then(|| mapped.thread_id.clone());
            let suggested_thread_id = mapped.thread_id.clone();
            let (attachments, text) = resolve_telegram_attachments(deps, &cid, &acc).await;
            let config = deps.telegram.store().get_connection(&cid).ok().flatten();
            let title = chat_title.as_deref().or_else(|| {
                config
                    .as_ref()
                    .filter(|c| c.chat_id.as_ref() == Some(&chat_id))
                    .and_then(|c| c.chat_title.as_deref())
            });
            let identity = serde_json::json!({
                "platform":"telegram","connectionId":cid,"chatId":chat_id,
                "chatTitle":title.map(|s|goat2_contracts::text::clamp_chars(s,128)),
                "messageThreadId":acc.normalized_message_thread_id,
                "botHandle":config.as_ref().and_then(|c|c.bot_username.as_deref()).map(|s|goat2_contracts::text::clamp_chars(s,128)),
            });
            // Telegram download URLs contain the bot token. Route the caption with a
            // stable notice so Hub retries never depend on the outcome of getFile.
            let hub_text = if acc.byob_attachments.is_empty() {
                &text
            } else {
                &format!(
                    "{}\n\n[Attachment unavailable: Telegram files cannot be forwarded to the Hub.]",
                    acc.text
                )
            };
            let mut msg = UnifiedInboundMessage {
                platform: ChannelPlatform::Telegram,
                connection_id: acc.connection_id.clone(),
                conversation_key: acc.conversation_key.clone(),
                existing_thread_id,
                suggested_thread_id,
                input_source: acc.input_source.clone(),
                sender_id: sender_id.clone(),
                linked: acc.linked,
                text: crate::channel_tools::with_identity(hub_text, identity.clone()),
                effective_runtime_mode: acc.effective_runtime_mode.clone(),
                target_bot_id: acc.bound_bot_id.clone(),
                client_request_id: format!("telegram:{cid}:{msg_key}"),
                attachments: Vec::new(),
                auth_header_value: None,
            };
            let (tid, routed_locally) = match deps.route(&msg).await? {
                Some(tid) => (tid, false),
                None => {
                    msg.attachments = attachments;
                    if !acc.byob_attachments.is_empty() {
                        msg.text = crate::channel_tools::with_identity(&text, identity);
                    }
                    (sink.deliver_inbound(msg).await?, true)
                }
            };
            if tid.as_str() != mapped.thread_id {
                return Err("Telegram conversation changed during delivery".into());
            }
            if routed_locally {
                unified_telegram_turns::follow_telegram_turn(
                    deps,
                    sink,
                    unified_telegram_turns::TelegramTurn {
                        connection: &cid,
                        chat: &chat_id,
                        topic: acc.normalized_message_thread_id,
                        sender: &sender_id,
                        thread: &tid,
                        text: &acc.text,
                        private_and_linked: is_direct_message && acc.linked,
                        since_ms: now,
                    },
                );
            }
            if callback_query_id.is_none() {
                let app_event = AppEventEnvelope {
                    provider: AppEventProvider::Telegram,
                    connection_id: cid.clone(),
                    account_id: acc.goat_account_id.clone(),
                    event_type: if is_direct_message {
                        "message.direct"
                    } else {
                        "message"
                    }
                    .into(),
                    channel_id: Some(chat_id.clone()),
                    conversation_key: Some(acc.conversation_key.clone()),
                    sender_id: Some(sender_id.clone()),
                    dedup_key: format!("telegram:{cid}:{msg_key}"),
                    text: acc.text.clone(),
                    payload: serde_json::json!({
                        "chatId": chat_id.clone(),
                        "chatTitle": chat_title,
                        "messageThreadId": acc.normalized_message_thread_id,
                        "senderId": sender_id,
                        "text": acc.text.clone(),
                        "isDirect": is_direct_message,
                    }),
                    ingress_signature_verified: true,
                    received_at_ms: i64::try_from(now).unwrap_or(i64::MAX),
                };
                deps.app_event_sink
                    .offer(app_event)
                    .map_err(|err| err.to_string())?;
            }
            deps.telegram
                .commit_admitted(&acc.dedup_keys, now_ms())
                .map_err(|e| e.to_string())?;
            deps.telegram.record_tool_input(&acc);
        }
        TelegramIngestOutcome::AccountLinked {
            reply_chat_id,
            reply_message_thread_id,
            ..
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("linked:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                "Your Telegram account is now linked to GOAT.".into(),
                now,
            );
        }
        TelegramIngestOutcome::ConversationReset {
            reply_chat_id,
            reply_message_thread_id,
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("new-conv:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                "Started a new GOAT conversation. Send a message to begin.".into(),
                now,
            );
        }
        TelegramIngestOutcome::ManagedBotRequested {
            reply_chat_id,
            suggested_name,
            suggested_username,
        } => {
            send_telegram_managed_bot_prompt(
                deps,
                sink,
                &cid,
                lease_seq,
                &reply_chat_id,
                &sender_id,
                &msg_key,
                suggested_name,
                suggested_username,
                now,
            )
            .await;
        }
        TelegramIngestOutcome::LinkCodeRejected {
            attempts_remaining,
            reply_chat_id,
            reply_message_thread_id,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    callback_query_id,
                },
                now,
            );
            enqueue_telegram_notice(
                deps,
                cid,
                format!("link-rejected:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                format!(
                    "Invalid or expired link code ({attempts_remaining} attempts remaining). Generate a fresh code in GOAT Settings > Channels > Telegram."
                ),
                now,
            );
        }
        TelegramIngestOutcome::LinkCodeLockedOut {
            retry_after_ms,
            reply_chat_id,
            reply_message_thread_id,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    callback_query_id,
                },
                now,
            );
            let mins = retry_after_ms.div_ceil(60_000).max(1);
            enqueue_telegram_notice(
                deps,
                cid,
                format!("link-locked:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                format!(
                    "Too many failed link attempts. Wait {mins} minute(s) and try again with a fresh code from GOAT."
                ),
                now,
            );
        }
        TelegramIngestOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    callback_query_id,
                },
                now,
            );
            if is_direct_message && allow_telegram_notice_cooldown(deps, &cid, &sender_id) {
                enqueue_telegram_notice(
                    deps,
                    cid,
                    format!("unlinked:{msg_key}"),
                    lease_seq,
                    chat_id,
                    normalized_thread_id,
                    Some(sender_id),
                    "Link your Telegram account to GOAT first: in GOAT open Settings > Channels > Telegram, generate a link code, and send me link <code> in a DM.".into(),
                    now,
                );
            }
        }
        TelegramIngestOutcome::PinnedBotDeleted {
            notice,
            reply_chat_id,
            reply_message_thread_id,
            ..
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("notice:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                notice,
                now,
            );
        }
        TelegramIngestOutcome::RejectedStaleLease { error } => return Err(error.to_string()),
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason mirrors TelegramOutboxEnqueueRequest fields
fn enqueue_telegram_notice(
    deps: &RuntimeDeps,
    connection_id: String,
    idempotency_key: String,
    lease_seq: u64,
    chat_id: String,
    message_thread_id: Option<i64>,
    target_external_user_id: Option<String>,
    text: String,
    now: u64,
) {
    let _ = deps.telegram.enqueue_reply(
        TelegramOutboxEnqueueRequest {
            connection_id,
            idempotency_key,
            lease_seq,
            chat_id,
            message_thread_id,
            reply_to_message_id: None,
            target_external_user_id,
            text,
            parse_mode: None,
            max_attempts: None,
        },
        now,
    );
    deps.outbox_notify.notify_waiters();
    deps.managed_outbox_notify.notify_one();
}

struct RuntimeJwtProvider {
    sink: Arc<dyn UnifiedChannelInboundSink>,
    data_dir: PathBuf,
}
#[async_trait]
impl BridgeJwtProvider for RuntimeJwtProvider {
    async fn current_jwt(&self) -> Option<String> {
        self.sink
            .entitlement_credentials()
            .map(|(j, _)| j)
            .or_else(|| {
                push_creds::load(&self.data_dir.join("pen"), None)
                    .ok()
                    .map(|c| c.token)
            })
    }
}
#[async_trait]
impl crate::channel_tools::ManagedTools for UnifiedChannelSupervisor {
    async fn call(
        &self,
        connection: &goat2_contracts::ChannelConnectionConfig,
        operation: &str,
        args: Value,
    ) -> Result<Value, crate::bridge_client::BridgeError> {
        let sink = self.state.lock().ok().and_then(|state| state.sink.clone());
        let (jwt, node) = sink
            .as_deref()
            .and_then(|s| resolve_runtime_creds(&self.deps, s))
            .ok_or_else(|| {
                crate::bridge_client::BridgeError::InvalidRequest(
                    "Channel bridge unavailable".into(),
                )
            })?;
        self.deps
            .bridge_http
            .managed_tool(&jwt, &node, connection, operation, args)
            .await
    }
}

fn resolve_runtime_creds(
    deps: &RuntimeDeps,
    sink: &dyn UnifiedChannelInboundSink,
) -> Option<(String, String)> {
    if let Some(pair) = sink.entitlement_credentials() {
        return Some(pair);
    }
    let creds = push_creds::load(&deps.data_dir.join("pen"), None).ok()?;
    Some((creds.token, node_id(&creds.signer.public_key())))
}
struct RuntimeBridgeHandler {
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
}
#[async_trait]
impl BridgeInboundHandler for RuntimeBridgeHandler {
    async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
        handle_bridge_frame(&self.deps, &self.sink, frame).await
    }
}
fn sync_managed_slack_status(deps: &RuntimeDeps, state: BridgeWsState) {
    let connected = matches!(state, BridgeWsState::Connected);
    let Ok(connections) = deps.slack.list_connections(now_ms()) else {
        return;
    };
    for cfg in connections {
        if !cfg.enabled || cfg.has_app_token {
            continue;
        }
        let has_oauth = deps
            .slack_oauth
            .load(&cfg.connection_id)
            .ok()
            .flatten()
            .is_some();
        if has_oauth {
            deps.slack
                .set_managed_transport_status(&cfg.connection_id, connected);
        }
    }
}

fn spawn_bridge_ws_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    node_id: String,
) -> SupervisedTask {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let jwt: Arc<dyn BridgeJwtProvider> = Arc::new(RuntimeJwtProvider {
        sink: sink.clone(),
        data_dir: deps.data_dir.clone(),
    });
    let handler: Arc<dyn BridgeInboundHandler> = Arc::new(RuntimeBridgeHandler {
        deps: deps.clone(),
        sink,
    });
    let (runner, mut state_rx) =
        BridgeWsRunner::new(deps.bridge_http.config().clone(), node_id, jwt, handler);
    let deps_state = deps.clone();
    let mut shutdown_state = shutdown_tx.subscribe();
    let h_state = tokio::spawn(async move {
        let initial = *state_rx.borrow_and_update();
        sync_managed_slack_status(&deps_state, initial);
        loop {
            tokio::select! {
                changed = state_rx.changed() => {
                    if changed.is_err() {
                        sync_managed_slack_status(&deps_state, BridgeWsState::Disconnected);
                        break;
                    }
                    let next = *state_rx.borrow_and_update();
                    sync_managed_slack_status(&deps_state, next);
                }
                _ = shutdown_state.changed() => {
                    if *shutdown_state.borrow() {
                        break;
                    }
                }
            }
        }
    });
    let h_ws = tokio::spawn(async move {
        if runner.run(shutdown_rx).await == BridgeWsExit::Revoked {
            tracing::warn!("channels bridge ws exited: revoked");
        }
    });
    SupervisedTask {
        shutdown_tx,
        handles: vec![h_ws, h_state],
    }
}

fn extract_discord_frame_attachments(v: &Value) -> Vec<ChannelAttachmentRef> {
    let mut out = Vec::new();
    let push_obj = |out: &mut Vec<ChannelAttachmentRef>, item: &Value| {
        let Some(url) = jstr(item, "directUrl")
            .or_else(|| jstr(item, "url"))
            .or_else(|| jstr(item, "downloadUrl"))
        else {
            return;
        };
        let external_id = jstr(item, "id").unwrap_or_else(|| format!("att-{}", out.len()));
        out.push(ChannelAttachmentRef {
            channel_kind: "discord".into(),
            external_id,
            download_url: url,
            filename: jstr(item, "fileName").or_else(|| jstr(item, "filename")),
            declared_mime_type: jstr(item, "mimeType").or_else(|| jstr(item, "content_type")),
            declared_size_bytes: item
                .get("sizeBytes")
                .or_else(|| item.get("size"))
                .and_then(Value::as_u64),
        });
    };
    if let Some(arr) = v.get("attachments").and_then(Value::as_array) {
        for item in arr {
            push_obj(&mut out, item);
        }
    }
    if out.is_empty()
        && let Some(map) = v
            .get("data")
            .and_then(|d| d.get("resolved"))
            .and_then(|r| r.get("attachments"))
            .and_then(Value::as_object)
    {
        for item in map.values() {
            push_obj(&mut out, item);
        }
    }
    out
}

async fn handle_bridge_frame(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    frame: BridgeInboundFrame,
) -> Result<(), String> {
    match frame {
        BridgeInboundFrame::TelegramDeeplinkBound {
            connection_id,
            chat_id,
            bot_id,
            raw,
        } => {
            let Some(key) = jstr(&raw, "hostState")
                .or_else(|| jstr(&raw, "state"))
                .or_else(|| jstr(&raw, "nonce"))
            else {
                return Ok(());
            };
            let Ok(pending) = deps
                .pending_oauth
                .peek_by_state_or_nonce(&key, ChannelPlatform::Telegram)
            else {
                return Ok(());
            };
            let cid = if !pending.connection_id.is_empty() {
                pending.connection_id.clone()
            } else if !connection_id.is_empty() && connection_id != "telegram-managed" {
                connection_id
            } else {
                format!("telegram-{chat_id}")
            };
            let tg_user = id_str(&raw, "telegramUserId")
                .or_else(|| id_str(&raw, "senderId"))
                .or_else(|| id_str(&raw, "userId"));
            let numeric_bot_id = bot_id
                .or_else(|| id_str(&raw, "botId"))
                .filter(|id| id.trim().parse::<i64>().is_ok_and(|n| n > 0));
            deps.telegram
                .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                    connection_id: Some(cid),
                    chat_id,
                    chat_title: jstr(&raw, "chatTitle"),
                    bot_id: numeric_bot_id,
                    bot_username: jstr(&raw, "botUsername"),
                    target_bot_id: pending.target_bot_id,
                    linked_external_user_id: tg_user.clone(),
                    linked_goat_account_id: tg_user.map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned()),
                    now_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;
            deps.pending_oauth
                .remove_by_state(&pending.state)
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        BridgeInboundFrame::DiscordInteraction(v) => {
            let raw_scope = jstr(&v, "externalScopeId");
            let explicit_dm = v.get("isDirectMessage").and_then(Value::as_bool);
            let is_dm = explicit_dm.unwrap_or_else(|| {
                raw_scope.as_deref().is_some_and(|s| s.starts_with("user:"))
                    || (jstr(&v, "guildId").is_none() && raw_scope.is_none())
            });
            let guild_id = if is_dm {
                None
            } else {
                jstr(&v, "guildId")
                    .or_else(|| raw_scope.clone().filter(|s| !s.starts_with("user:")))
            };
            let sender_id = id_str(&v, "senderId")
                .or_else(|| id_str(&v, "userId"))
                .unwrap_or_default();
            let text = jstr(&v, "text").unwrap_or_default();
            let is_link = crate::discord::extract_discord_link_code(&text).is_some()
                || text
                    .split_whitespace()
                    .next()
                    .is_some_and(|c| c.eq_ignore_ascii_case("/link"));
            let scope_for_reply = raw_scope
                .clone()
                .or_else(|| guild_id.clone())
                .unwrap_or_else(|| format!("user:{sender_id}"));
            let pending_inter = jstr(&v, "interactionToken").map(|tok| PendingDiscordInteraction {
                application_id: jstr(&v, "applicationId").unwrap_or_default(),
                interaction_token: Zeroizing::new(tok),
                external_scope_id: scope_for_reply,
                is_direct_message: is_dm,
                ephemeral: is_link,
                original: Arc::default(),
                expires_at_ms: now_ms().saturating_add(DISCORD_INTERACTION_TTL_MS),
            });
            // For a press, the reply to write in is the message with the button: a notice would replace it.
            let notice_reply = pending_inter
                .as_ref()
                .filter(|_| !crate::telegram::is_stop_callback_data(&text));
            let Some((cid, enabled)) = resolve_managed_discord_cid(
                deps,
                jstr(&v, "connectionId"),
                guild_id.as_deref(),
                is_dm,
                &sender_id,
                &text,
            ) else {
                if let Some(pi) = notice_reply {
                    send_direct_discord_interaction_notice(
                        deps,
                        sink,
                        pi,
                        true,
                        "GOAT could not find a connected Discord integration on this host. Reconnect Discord in GOAT Settings > Channels.",
                    )
                    .await;
                }
                return Ok(());
            };
            if !enabled {
                if let Some(pi) = notice_reply {
                    send_direct_discord_interaction_notice(
                        deps,
                        sink,
                        pi,
                        true,
                        "This Discord connection is currently disabled in GOAT Settings > Channels > Discord.",
                    )
                    .await;
                }
                return Ok(());
            }
            let Some(lease_seq) = ensure_discord_lease(deps, &cid) else {
                return Err("failed to acquire discord lease".into());
            };
            let attachments = extract_discord_frame_attachments(&v);
            let has_attachments = !attachments.is_empty();
            let channel_id = jstr(&v, "channelId")
                .or_else(|| guild_id.clone())
                .unwrap_or_default();
            let ev = DiscordInboundEvent {
                connection_id: cid,
                holder_machine_id: deps.holder_id.clone(),
                lease_seq,
                message_id: jstr(&v, "messageId"),
                interaction_id: jstr(&v, "interactionId").or_else(|| jstr(&v, "dedupKey")),
                is_direct_message: is_dm,
                channel_id,
                guild_id,
                discord_thread_id: jstr(&v, "threadId"),
                user_id: sender_id,
                username: jstr(&v, "senderName").or_else(|| jstr(&v, "username")),
                author_is_bot: false,
                text,
                has_attachments,
                requested_runtime_mode: None,
            };
            process_discord_inbound(deps, sink, lease_seq, ev, attachments, pending_inter, true)
                .await
        }
        BridgeInboundFrame::TelegramUpdate(v) => {
            let chat_id = id_str(&v, "externalScopeId")
                .or_else(|| id_str(&v, "chatId"))
                .or_else(|| id_str(&v, "channelId"))
                .unwrap_or_default();
            if parse_chat_id(&chat_id).is_err()
                || ["chatId", "channelId"].iter().any(|field| {
                    v.get(field).is_some() && id_str(&v, field).as_ref() != Some(&chat_id)
                })
            {
                return Ok(());
            }
            if v.get("kind").and_then(Value::as_str) == Some("managed_bot_created") {
                let Some(parent_cid) =
                    resolve_managed_telegram_cid(deps, jstr(&v, "connectionId"), &chat_id)
                else {
                    return Ok(());
                };
                let parent_enabled = deps
                    .telegram
                    .get_connection(&parent_cid)
                    .ok()
                    .flatten()
                    .is_some_and(|(cfg, _)| {
                        cfg.enabled
                            && cfg.mode == ChannelConnectionMode::OAuthManaged
                            && cfg.external_scope_id.as_deref() == Some(&chat_id)
                    });
                let Some(owner_uid) = id_str(&v, "senderId").or_else(|| id_str(&v, "userId"))
                else {
                    return Ok(());
                };
                let Some(link) = (if parent_enabled {
                    deps.telegram
                        .store()
                        .lookup_linked_user(&parent_cid, &owner_uid)
                        .ok()
                        .flatten()
                        .filter(|l| l.runtime_mode_ceiling == RuntimeMode::FullAccess)
                } else {
                    None
                }) else {
                    return Ok(());
                };
                if let Some(managed_bot_id) = id_str(&v, "managedBotId")
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|id| *id > 0)
                {
                    let new_cid = format!("telegram-managed-bot-{managed_bot_id}");
                    if deps
                        .telegram
                        .get_connection(&new_cid)
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        return Ok(());
                    }
                    if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref())
                        && let Ok(resp) = deps
                            .bridge_http
                            .send_managed_outbound(
                                &jwt,
                                &nid,
                                ChannelPlatform::Telegram,
                                serde_json::json!({
                                    "chatId": chat_id,
                                    "method": "getManagedBotToken",
                                    "payload": { "user_id": managed_bot_id },
                                }),
                            )
                            .await
                        && let Some(bot_token) = jstr(&resp, "botToken")
                        && let Ok(cfg) = deps
                            .telegram
                            .configure_byob(crate::telegram::TelegramConfigureByobRequest {
                                connection_id: Some(new_cid),
                                enabled: true,
                                auth_mode: None,
                                unlinked_runtime_mode_ceiling: None,
                                channel_scope: None,
                                allowed_scope_ids: None,
                                bot_bindings: None,
                                credentials: Some(goat2_contracts::ChannelCredentialsInput {
                                    app_token: None,
                                    bot_token: Some(goat2_contracts::SecretPlaintext::new(
                                        bot_token,
                                    )),
                                    signing_secret: None,
                                    user_token: None,
                                    public_key: None,
                                    clear_credentials: false,
                                }),
                            })
                            .await
                    {
                        let _ = deps.telegram.auto_link_verified_user(
                            &cfg.connection_id,
                            &owner_uid,
                            &link.account_id,
                            link.runtime_mode_ceiling,
                            now_ms(),
                        );
                        activate_telegram_byob_worker(deps, sink, &cfg.connection_id);
                        let handle = cfg
                            .bot_handle
                            .as_deref()
                            .map(|h| format!("@{}", h.trim_start_matches('@')))
                            .unwrap_or_else(|| cfg.connection_id.clone());
                        let _ = deps
                            .bridge_http
                            .send_managed_outbound(
                                &jwt,
                                &nid,
                                ChannelPlatform::Telegram,
                                serde_json::json!({
                                    "chatId": chat_id,
                                    "method": "sendMessage",
                                    "payload": {
                                        "text": format!("Your dedicated GOAT bot {handle} is ready! Open it in Telegram to start chatting."),
                                    },
                                }),
                            )
                            .await;
                    }
                }
                return Ok(());
            }
            let Some(cid) = resolve_managed_telegram_cid(deps, jstr(&v, "connectionId"), &chat_id)
            else {
                return Ok(());
            };
            let Some(lease_seq) = ensure_telegram_lease(deps, &cid) else {
                return Err("failed to acquire telegram lease".into());
            };
            let update_id = v.get("updateId").and_then(Value::as_i64).or_else(|| {
                jstr(&v, "dedupKey")?
                    .strip_prefix("telegram:update:")?
                    .parse::<i64>()
                    .ok()
            });
            let message_thread_id = v
                .get("threadId")
                .and_then(|x| x.as_i64().or_else(|| x.as_str()?.parse().ok()));
            let attachments = v
                .get("attachments")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|i| {
                            Some(TelegramInboundAttachmentMeta {
                                file_id: jstr(i, "fileId")?,
                                file_name: jstr(i, "fileName"),
                                mime_type: jstr(i, "mimeType"),
                                file_size: i.get("sizeBytes").and_then(Value::as_u64),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let ev = TelegramInboundEvent {
                connection_id: cid,
                holder_machine_id: deps.holder_id.clone(),
                lease_seq,
                update_id,
                callback_query_id: jstr(&v, "callbackQueryId"),
                is_direct_message: parse_chat_id(&chat_id).is_ok_and(|id| id > 0),
                chat_id,
                chat_title: jstr(&v, "chatTitle"),
                message_thread_id,
                user_id: id_str(&v, "senderId")
                    .or_else(|| id_str(&v, "userId"))
                    .unwrap_or_default(),
                user_display_name: jstr(&v, "senderName").or_else(|| jstr(&v, "username")),
                is_bot: false,
                message_id: id_str(&v, "messageId")
                    .or_else(|| jstr(&v, "callbackQueryId"))
                    .or_else(|| jstr(&v, "dedupKey"))
                    .unwrap_or_else(short_id),
                text: jstr(&v, "text").unwrap_or_default(),
                requested_runtime_mode: None,
                attachments,
                active_bot_ids: None,
            };
            process_telegram_inbound(
                deps,
                sink,
                lease_seq,
                ev,
                crate::telegram::InboundOrigin::Managed,
            )
            .await
        }
        BridgeInboundFrame::SlackEvent(v) => process_managed_slack_frame(deps, sink, &v).await,
    }
}

fn parse_new_conversation_command(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("/new") {
        return Some("");
    }
    if trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"/new"))
    {
        let rest = &trimmed[4..];
        if rest.starts_with(char::is_whitespace) {
            return Some(rest.trim());
        }
    }
    None
}

/// Two bridge spellings of the same identity may be present, but must agree.
fn slack_frame_id(v: &Value, first: &str, second: &str) -> Option<String> {
    match (v.get(first), v.get(second)) {
        (Some(_), Some(_)) => {
            let id = jstr(v, first)?;
            (id == jstr(v, second)?).then_some(id)
        }
        (Some(_), None) => jstr(v, first),
        (None, Some(_)) => jstr(v, second),
        (None, None) => None,
    }
}

async fn process_managed_slack_frame(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    v: &Value,
) -> Result<(), String> {
    let kind = v.get("kind").and_then(Value::as_str);
    // A malformed hint must never turn into an unscoped lookup, including on revocation.
    let Some(team_id) = slack_frame_id(v, "externalScopeId", "teamId") else {
        return Ok(());
    };
    let hint = jstr(v, "connectionId");
    if v.get("connectionId").is_some() && hint.is_none() {
        return Ok(());
    }
    let revoked = matches!(kind, Some("app_uninstalled" | "tokens_revoked"));
    let Some(cid) = resolve_managed_slack_cid(deps, hint, &team_id, revoked) else {
        tracing::warn!("managed slack frame ignored: no matching enabled slack connection");
        return Ok(());
    };
    if revoked {
        return deps
            .slack
            .revoke_oauth_grant(&deps.slack_oauth, &cid, &team_id)
            .map_err(|_| "Could not persist Slack revocation".to_owned());
    }
    if matches!(kind, Some("interaction" | "agent_session_stopped")) {
        if ensure_slack_lease(deps, &cid).is_none() {
            return Err("failed to acquire slack lease".into());
        }
        return unified_slack_live::stop_frame(deps, sink, &cid, &team_id, v).await;
    }
    if !matches!(
        kind,
        None | Some("message" | "app_mention" | "slash_command")
    ) {
        tracing::info!(connection_id = %cid, team_id = %team_id, kind = ?kind, "managed slack frame ignored: unsupported kind");
        return Ok(());
    }
    let is_slash_command = kind == Some("slash_command");
    let event_type = jstr(v, "eventType");
    if !is_slash_command
        && let Some(et) = event_type.as_deref()
        && !matches!(et, "message" | "app_mention")
    {
        tracing::info!(connection_id = %cid, team_id = %team_id, event_type = %et, "managed slack frame ignored: unsupported eventType");
        return Ok(());
    }
    let Some(channel_id) = jstr(v, "channelId") else {
        return Ok(());
    };
    let Some(user_id) = slack_frame_id(v, "senderId", "userId") else {
        return Ok(());
    };
    let is_direct_message = channel_id.starts_with('D');
    if v.get("isDirectMessage")
        .is_some_and(|dm| dm.as_bool() != Some(is_direct_message))
        || match jstr(v, "channelType").as_deref() {
            Some("im") => !is_direct_message,
            Some("channel" | "group" | "mpim") => is_direct_message,
            _ => false,
        }
    {
        return Ok(());
    }
    let Some(lease_seq) = ensure_slack_lease(deps, &cid) else {
        return Err("failed to acquire slack lease".into());
    };
    let message_ts = jstr(v, "messageId")
        .or_else(|| jstr(v, "messageTs"))
        .or_else(|| jstr(v, "ts"))
        .or_else(|| jstr(v, "interactionId"))
        .or_else(|| jstr(v, "dedupKey"))
        .unwrap_or_else(|| format!("{}.000001", now_ms() / 1000));
    let thread_ts = if is_slash_command {
        None
    } else {
        jstr(v, "threadId").or_else(|| jstr(v, "threadTs"))
    };
    let bot_user_id = deps
        .slack
        .get_connection(&cid, now_ms())
        .ok()
        .flatten()
        .and_then(|c| c.bot_user_id)
        .or_else(|| {
            deps.slack_oauth
                .load(&cid)
                .ok()
                .flatten()
                .and_then(|b| b.bot_user_id)
        })
        .or_else(|| jstr(v, "botUserId").or_else(|| jstr(v, "bot_user_id")));
    if bot_user_id
        .as_deref()
        .is_some_and(|b| !b.is_empty() && b == user_id.trim())
    {
        tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack inbound ignored: own bot message");
        return Ok(());
    }
    let raw_text = jstr(v, "text").unwrap_or_default();
    if !is_slash_command && !is_direct_message && event_type.as_deref() == Some("message") {
        if bot_user_id
            .as_deref()
            .is_some_and(|b| !b.is_empty() && contains_bot_mention(&raw_text, b))
        {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: handled by app_mention");
            return Ok(());
        }
        let tracked = thread_ts
            .as_deref()
            .is_some_and(|ts| deps.managed_slack_convs.tracks(&cid, &channel_id, ts));
        if !tracked {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: untracked channel message");
            return Ok(());
        }
    }
    let stripped_text = match bot_user_id.as_deref() {
        Some(bot_uid) if !bot_uid.is_empty() => strip_bot_mention(&raw_text, bot_uid),
        _ => raw_text,
    };
    let ev = SlackInboundEvent {
        connection_id: cid.clone(),
        holder_machine_id: deps.holder_id.clone(),
        lease_seq,
        event_id: jstr(v, "eventId").or_else(|| jstr(v, "dedupKey")),
        client_msg_id: jstr(v, "clientMsgId").or_else(|| jstr(v, "client_msg_id")),
        team_id: team_id.clone(),
        is_direct_message,
        channel_id: channel_id.clone(),
        user_id: user_id.clone(),
        bot_id: jstr(v, "botId").or_else(|| jstr(v, "bot_id")),
        app_id: jstr(v, "appId").or_else(|| jstr(v, "app_id")),
        thread_ts,
        message_ts: message_ts.clone(),
        reply_broadcast: false,
        text: stripped_text,
        requested_runtime_mode: None,
    };
    let outcome = deps
        .slack
        .admit_event(ev.clone(), now_ms())
        .map_err(|e| e.to_string())?;
    let SlackIngestOutcome::Accepted(acc) = outcome else {
        return handle_managed_slack_non_accepted(
            deps,
            &cid,
            &team_id,
            &channel_id,
            &user_id,
            lease_seq,
            is_slash_command,
            &ev,
            outcome,
        );
    };
    let mut inb = extract_slack_attachments(v);
    if inb.refs.is_empty()
        && let Some(arr) = v.get("attachments").and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().enumerate() {
            let Some(url) = jstr(item, "directUrl")
                .or_else(|| jstr(item, "url_private_download"))
                .or_else(|| jstr(item, "url_private"))
            else {
                continue;
            };
            inb.refs.push(ChannelAttachmentRef {
                channel_kind: "slack".into(),
                external_id: jstr(item, "id").unwrap_or_else(|| format!("att-{idx}")),
                download_url: url,
                filename: jstr(item, "fileName")
                    .or_else(|| jstr(item, "filename"))
                    .or_else(|| jstr(item, "title")),
                declared_mime_type: jstr(item, "mimeType").or_else(|| jstr(item, "mimetype")),
                declared_size_bytes: item
                    .get("sizeBytes")
                    .or_else(|| item.get("size"))
                    .and_then(Value::as_u64),
            });
        }
    }
    let (base_conv_key, mut addr) = slack_conversation_key_and_address(&ev, acc.linked);
    if is_slash_command {
        addr.thread_ts = None;
    }
    let dm_scope_key = (
        cid.clone(),
        channel_id.clone(),
        if acc.linked {
            "linked".to_owned()
        } else {
            format!("unlinked:{user_id}")
        },
    );
    let (conv_key, body_text, update_dm_epoch) = if let Some(prompt) =
        parse_new_conversation_command(&acc.text)
    {
        let token = short_hash(&[ev.event_id.as_deref().unwrap_or(&ev.message_ts)]);
        let fresh_key = format!("{base_conv_key}:new:{token}");
        if prompt.is_empty() && inb.refs.is_empty() && inb.pre_rejected.is_empty() {
            let ack_text = if ev.is_direct_message {
                "Started a new conversation. Send your next message to continue."
            } else {
                "Started a new conversation. Mention me or run `/new <prompt>` to start a thread."
            };
            let notice_key = format!("new:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
            deps.slack
                .enqueue_reply(
                    &cid,
                    &deps.holder_id,
                    lease_seq,
                    notice_key,
                    addr,
                    ack_text.to_owned(),
                    now_ms(),
                )
                .map_err(|e| e.to_string())?;
            if ev.is_direct_message {
                deps.managed_slack_dm_epochs
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(dm_scope_key, fresh_key);
            }
            deps.managed_outbox_notify.notify_one();
            let _ = deps.slack.commit_admitted(&acc.dedup_keys, now_ms());
            return Ok(());
        }
        (fresh_key, prompt.to_owned(), ev.is_direct_message)
    } else {
        if acc.text.trim().is_empty() && inb.refs.is_empty() && inb.pre_rejected.is_empty() {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: empty message");
            return Ok(());
        }
        let active_key = if ev.is_direct_message {
            deps.managed_slack_dm_epochs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&dm_scope_key)
                .cloned()
                .unwrap_or(base_conv_key)
        } else {
            base_conv_key
        };
        (active_key, acc.text.clone(), false)
    };
    let text = append_failure_notices(body_text, &inb.pre_rejected, BLOB_THRESHOLD_BYTES);
    let auth_header_value = if inb.refs.is_empty() {
        None
    } else {
        let Some((_, bundle)) =
            managed_slack::workspace(deps, &cid).filter(|(_, bundle)| bundle.team_id == team_id)
        else {
            return Err("managed Slack workspace changed during intake".into());
        };
        Some(bundle.bot_token)
    };
    let mut input_source = acc.input_source.clone();
    if is_slash_command
        && let InputSource::Slack {
            reply_address,
            message_ts,
            ..
        } = &mut input_source
    {
        // A command has a trigger ID, not a message to read, react to or thread under.
        reply_address.thread_ts = None;
        *message_ts = format!("command:{message_ts}");
    }
    let (suggested_tid, _, _) = build_slack_thread_spec(&cid, &conv_key, acc.linked, &text);
    let suggested_tid_str = suggested_tid.as_str().to_owned();
    let msg = UnifiedInboundMessage {
        platform: ChannelPlatform::Slack,
        connection_id: cid.clone(),
        conversation_key: conv_key.clone(),
        existing_thread_id: None,
        suggested_thread_id: suggested_tid_str.clone(),
        input_source,
        sender_id: user_id,
        linked: acc.linked,
        text,
        effective_runtime_mode: acc.effective_runtime_mode.clone(),
        target_bot_id: acc.bound_bot_id.clone(),
        client_request_id: format!("slack:{cid}:{team_id}:{channel_id}:{message_ts}"),
        attachments: inb.refs,
        auth_header_value,
    };
    let mut target = slack_agent_target(&cid, &ev, &addr);
    if is_slash_command {
        // A command has no message to react to.
        target.message_ts.clear();
    }
    // Pre-register before deliver_inbound so an immediate CardUpdate::Changed cannot miss the map.
    let new_conv = |connection_id: String, reply_address: ReplyAddress| ManagedSlackConv {
        connection_id,
        reply_address,
        notified_seq: 0,
    };
    let convs = &deps.managed_slack_convs;
    let pre_inserted = convs.insert_new(&suggested_tid_str, new_conv(cid.clone(), addr.clone()));
    let (asked, since_ms) = (acc.text.clone(), now_ms());
    let delivered = match deps.route(&msg).await {
        Ok(Some(tid)) => Ok((tid, false)),
        Ok(None) => sink.deliver_inbound(msg).await.map(|tid| (tid, true)),
        Err(err) => Err(err),
    };
    let (tid, routed_locally) = match delivered {
        Ok(done) => done,
        Err(err) => {
            if pre_inserted {
                convs.remove(&suggested_tid_str);
            }
            return Err(err);
        }
    };
    if update_dm_epoch {
        deps.managed_slack_dm_epochs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(dm_scope_key, conv_key);
    }
    if tid.as_str() != suggested_tid_str {
        if pre_inserted {
            convs.remove(&suggested_tid_str);
        }
        convs.insert_new(tid.as_str(), new_conv(cid, addr));
    }
    if routed_locally {
        unified_slack_live::slack_live(deps, sink).follow(SlackMessage {
            thread: &tid,
            target,
            text: &asked,
            linked: acc.linked,
            since_ms,
            created: pre_inserted && !is_slash_command,
        });
    }
    let _ = deps.slack.commit_admitted(&acc.dedup_keys, now_ms());
    Ok(())
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit structured context for managed Slack non-accepted outcomes
fn handle_managed_slack_non_accepted(
    deps: &RuntimeDeps,
    cid: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
    lease_seq: u64,
    is_slash_command: bool,
    ev: &SlackInboundEvent,
    outcome: SlackIngestOutcome,
) -> Result<(), String> {
    match &outcome {
        SlackIngestOutcome::RejectedStaleLease { error } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, %error, "managed slack inbound rejected: stale lease");
            return Err("stale slack lease".into());
        }
        SlackIngestOutcome::AccountLinked {
            goat_account_id,
            slack_user_id,
            ..
        } => {
            tracing::info!(connection_id = %cid, team_id = %team_id, slack_user_id = %slack_user_id, goat_account_id = %goat_account_id, "managed slack account linked via DM code");
        }
        SlackIngestOutcome::LinkCodeRejected { .. } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack link code rejected");
        }
        SlackIngestOutcome::Denied { reason } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, ?reason, "managed slack inbound denied");
        }
        SlackIngestOutcome::Duplicate { matched_by } => {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, ?matched_by, "managed slack inbound ignored: duplicate");
            return Ok(());
        }
        SlackIngestOutcome::OwnMessage => {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack inbound ignored: own or bot message");
            return Ok(());
        }
        SlackIngestOutcome::Accepted(_) => return Ok(()),
    }
    if let Some((mut addr, txt)) = inbound_auth_notice(&outcome, ev, &deps.slack_agent, cid) {
        if is_slash_command {
            addr.thread_ts = None;
        }
        let notice_key = format!("notice:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
        if let Err(err) = deps.slack.enqueue_reply(
            cid,
            &deps.holder_id,
            lease_seq,
            notice_key,
            addr,
            txt.to_owned(),
            now_ms(),
        ) {
            clear_inbound_auth_notice_cooldown(&outcome, ev, &deps.slack_agent, cid);
            tracing::warn!(connection_id = %cid, team_id = %team_id, error = %err, "failed to enqueue managed slack auth notice");
            return Err(err.to_string());
        }
        deps.managed_outbox_notify.notify_one();
    }
    Ok(())
}

fn ensure_slack_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Ok(Some(cur)) = deps.slack.leases().state(cid, now)
        && cur.active
        && cur.holder_machine_id.as_deref() == Some(deps.holder_id.as_str())
    {
        deps.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slack
            .insert(cid.to_owned(), cur.lease_seq);
        return Some(cur.lease_seq);
    }
    let lease = deps
        .slack
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .slack
        .outbox()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .slack
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}
fn resolve_managed_discord_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    gid: Option<&str>,
    is_dm: bool,
    sender_id: &str,
    text: &str,
) -> Option<(String, bool)> {
    let managed_conns: Vec<_> = deps
        .discord
        .list_connections()
        .ok()?
        .into_iter()
        .filter(|c| c.mode == ChannelConnectionMode::OAuthManaged)
        .collect();

    // 1. Multi-server DM `/link <code>`: route directly to the enabled connection owning that code.
    if is_dm
        && let Some(code) = crate::discord::extract_discord_link_code(text)
        && let Ok(Some(cid)) = deps
            .discord
            .store()
            .find_managed_connection_for_link_code(code, now_ms())
    {
        return Some((cid, true));
    }

    // 2. Enabled exact hint match (OAuthManaged only; never matches BYOB).
    if let Some(ref cid) = hint
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.enabled && c.connection_id == *cid)
    {
        return Some((c.connection_id.clone(), true));
    }

    // 3. Enabled guild match.
    if let Some(g) = gid
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.enabled && c.external_scope_id.as_deref() == Some(g))
    {
        return Some((c.connection_id.clone(), true));
    }

    // 4. Bot DM routing: prefer enabled OAuthManaged connection where sender_id is linked,
    //    then fall back to first enabled OAuthManaged connection (admit_event strictly enforces
    //    AccountNotLinked on unlinked DMs even under Workspace auth_mode).
    if is_dm {
        if !sender_id.trim().is_empty()
            && let Some(c) = managed_conns.iter().find(|c| {
                c.enabled
                    && deps
                        .discord
                        .store()
                        .lookup_user_link(&c.connection_id, sender_id)
                        .ok()
                        .flatten()
                        .is_some()
            })
        {
            return Some((c.connection_id.clone(), true));
        }
        if let Some(c) = managed_conns.iter().find(|c| c.enabled) {
            return Some((c.connection_id.clone(), true));
        }
    }

    // 5. Disabled OAuthManaged fallback so interactions receive an immediate disabled notice
    //    instead of hanging on "GOAT is thinking...".
    if let Some(ref cid) = hint
        && let Some(c) = managed_conns.iter().find(|c| c.connection_id == *cid)
    {
        return Some((c.connection_id.clone(), c.enabled));
    }
    if let Some(g) = gid
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.external_scope_id.as_deref() == Some(g))
    {
        return Some((c.connection_id.clone(), c.enabled));
    }
    None
}
fn resolve_managed_telegram_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    chat_id: &str,
) -> Option<String> {
    // The Worker stores the one-click placeholder. Resolve it before *any*
    // local lookup, even if a BYOB connection happens to use that name.
    let hint = hint?;
    let cid = if hint == "telegram-managed" {
        format!("telegram-{chat_id}")
    } else {
        hint
    };
    let (c, _) = deps.telegram.get_connection(&cid).ok()??;
    (c.enabled
        && c.mode == ChannelConnectionMode::OAuthManaged
        && c.external_scope_id.as_deref() == Some(chat_id))
    .then_some(cid)
}
fn resolve_managed_slack_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    team_id: &str,
    revoked: bool,
) -> Option<String> {
    let matches_team = |id: &str| {
        if revoked {
            // Only select here. The credential read in revoke_oauth_grant is
            // fallible and locked. Its error must reach the bridge before ACK.
            deps.slack.tool_team(id).as_deref() == Some(team_id)
        } else {
            managed_slack::workspace(deps, id).is_some_and(|(_, bundle)| bundle.team_id == team_id)
        }
    };
    if let Some(cid) = hint {
        // Older bridges stored the initial authorization hint. Resolve that
        // reserved value only to the canonical, independently verified team.
        let cid = if cid == "slack-oauth" {
            format!("slack-{team_id}")
        } else {
            cid
        };
        return matches_team(&cid).then_some(cid);
    }
    let mut matches = deps
        .slack
        .list_connection_ids()
        .into_iter()
        .filter(|cid| matches_team(cid));
    let cid = matches.next()?;
    matches.next().is_none().then_some(cid)
}

fn redact_err(raw: &str, secrets: &[&str]) -> String {
    let r = goat2_secret_redaction::replacement();
    goat2_secret_redaction::redact_text(&goat2_secret_redaction::redact_exact_needles(
        raw, secrets, r,
    ))
}

fn jstr(v: &Value, k: &str) -> Option<String> {
    Some(v.get(k)?.as_str()?.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn id_str(v: &Value, k: &str) -> Option<String> {
    jstr(v, k).or_else(|| v.get(k).and_then(Value::as_i64).map(|n| n.to_string()))
}
fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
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
