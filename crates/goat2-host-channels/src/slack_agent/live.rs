//! Live Slack progress for both runtimes: the Socket Mode one (goat2-host-slack) and the one-click one
//! (unified_runtime.rs) follow, stop and clean up their conversations through the same [SlackLive].

use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_contracts::{RuntimeMode, ThreadId};
use serde_json::Value;

use super::ops::{authorize_actor, build_rename_session_params};
use super::{AgentState, Shown, Target};
use crate::live_progress::slack::stop::SlackTurns;
use crate::live_progress::slack::{PLATFORM, SlackTarget, stream};
use crate::live_progress::{Detail, Follow, Lang, LiveProgress, LiveSource, LiveTransport};
use crate::slack::SlackChannelManager;
use crate::slack::conversations::SlackConversationStore;
use crate::slack_transport::SlackTransportError;
use crate::unified_manager::now_ms;
use crate::unified_runtime::{AcceptedInbound, UnifiedChannelInboundSink};

pub use crate::live_progress::slack::hop::SlackHop;
pub use crate::live_progress::slack::stop::{ACTION_STOP, SlackClick, slack_ts_ms};

/// Reads what a finished stream left to the outbox.
type Scan = Arc<dyn Fn(ThreadId) + Send + Sync>;

/// How the person who wrote last reads the progress of a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reader {
    lang: Lang,
    detail: Detail,
}

/// The followed Slack conversations of one runtime. It outlives every [SlackLive].
#[derive(Clone)]
pub struct SlackLiveState {
    live: Arc<LiveProgress>,
    turns: Arc<SlackTurns>,
}

impl SlackLiveState {
    /// For a runtime of its own: the host shuts it down with that runtime.
    pub fn open(data_dir: &Path) -> Self {
        Self::on(Arc::new(LiveProgress::open(data_dir)))
    }

    pub(crate) fn on(live: Arc<LiveProgress>) -> Self {
        Self {
            live,
            turns: Arc::default(),
        }
    }

    /// Ends every task without another write. What stays in Slack is deleted at the next start.
    pub async fn shutdown(&self) {
        self.live.shutdown().await;
    }

    /// [Self::shutdown] for a caller that cannot wait.
    pub fn cancel(&self) {
        drop(self.live.cancel_all());
    }

    /// The connection is about to stop: its messages leave while Slack can still be reached.
    pub async fn leave_connection(&self, connection_id: &str) {
        self.live.leave_connection(connection_id).await;
    }

    /// The Stop button of the thread's run is in Slack.
    #[cfg(test)]
    pub(crate) fn has_button(&self, thread: &ThreadId) -> bool {
        self.turns.has_button(thread)
    }

    /// The outbox has read the thread's log up to `seq` and queued every answer it found.
    pub fn outbox_read(&self, thread: &ThreadId, seq: u64) {
        self.live.outbox_read(thread, seq);
    }
}

/// What live progress needs of a runtime. Cheap to build for one call.
#[derive(Clone)]
pub struct SlackLive {
    pub state: SlackLiveState,
    pub hop: SlackHop,
    pub agent: Arc<AgentState>,
    pub manager: Arc<SlackChannelManager>,
    /// Where streams record what Slack confirmed. Without it nothing is streamed.
    pub conversations: Option<Arc<SlackConversationStore>>,
    pub sink: Arc<dyn UnifiedChannelInboundSink>,
    pub scan: Scan,
}

/// One accepted message of a person.
pub struct SlackMessage<'a> {
    pub thread: &'a ThreadId,
    pub target: Target,
    pub text: &'a str,
    pub linked: bool,
    /// Wall clock just before the message was delivered.
    pub since_ms: u64,
    /// The message opened the conversation: its first line names the Slack session.
    pub created: bool,
}

struct Source {
    sink: Arc<dyn UnifiedChannelInboundSink>,
    manager: Arc<SlackChannelManager>,
    connection: String,
}

#[async_trait::async_trait]
impl LiveSource for Source {
    async fn watch(
        &self,
        thread: &ThreadId,
    ) -> Option<tokio::sync::broadcast::Receiver<goat2_host_api::ThreadLive>> {
        self.sink.watch_thread_live(thread).await
    }
    async fn busy(&self, thread: &ThreadId) -> bool {
        self.sink.is_thread_running(thread).await
    }
    fn output_ok(&self, thread: &ThreadId) -> bool {
        self.sink.live_output_allowed(thread)
    }
    fn reply_state(&self, thread: &ThreadId, since_ms: u64) -> crate::live_progress::ReplyState {
        self.manager
            .outbox()
            .reply_state(&self.connection, thread.as_str(), since_ms)
            .unwrap_or_default()
    }
}

impl SlackLive {
    /// [Self::follow], unless a redelivered message already has its progress or its answer.
    pub fn follow_accepted(&self, accepted: AcceptedInbound<'_>, message: SlackMessage<'_>) {
        if self.state.live.wanted(accepted) {
            self.follow(message);
        }
    }

    /// Shows the work on an accepted message: status, progress message with Stop, and the streamed answer.
    pub fn follow(&self, message: SlackMessage<'_>) {
        let reader = Reader {
            lang: Lang::of(message.text),
            // Only a linked person in a direct message reads the plan's step text.
            detail: if message.target.is_dm && message.linked {
                Detail::Steps
            } else {
                Detail::Counts
            },
        };
        if message.created {
            self.rename_session(&message.target, message.text);
        }
        // Followed first: a watcher about to end keeps the state of a followed thread.
        self.start(
            message.thread,
            message.target.clone(),
            reader,
            message.since_ms,
        );
        {
            let mut inner = self.agent.lock();
            let state = inner.threads.entry(message.thread.to_string()).or_default();
            state.target = Some(message.target);
            state.reader = Some(reader);
        }
        stream::ensure_watcher(self, message.thread);
    }

    /// A run started that no message from Slack asked for, while the conversation is still watched.
    pub(crate) fn follow_run(&self, thread: &ThreadId) {
        if self.current(thread).is_some() {
            return;
        }
        let found = {
            let inner = self.agent.lock();
            let state = inner.threads.get(thread.as_str());
            state.and_then(|s| s.target.clone().zip(s.reader))
        };
        if let Some((target, reader)) = found {
            self.start(thread, target, reader, now_ms());
        }
    }

    fn start(&self, thread: &ThreadId, target: Target, reader: Reader, since_ms: u64) {
        let live = &self.state.live;
        let id = live.next_id();
        let connection = target.connection_id.clone();
        let channel = target.channel_id.clone();
        let transport = Arc::new(self.target(id, thread, target, since_ms));
        let _followed = live.follow(
            id,
            Follow {
                thread: thread.clone(),
                platform: PLATFORM,
                connection: connection.clone(),
                channel,
                since_ms,
                lang: reader.lang,
                detail: reader.detail,
                source: Arc::new(Source {
                    sink: self.sink.clone(),
                    manager: self.manager.clone(),
                    connection,
                }),
                transport,
            },
        );
    }

    fn target(&self, id: u64, thread: &ThreadId, target: Target, since_ms: u64) -> SlackTarget {
        let turns = self.state.turns.clone();
        SlackTarget {
            hop: self.hop.clone(),
            agent: self.agent.clone(),
            token: turns.register(id, thread, &target, since_ms),
            turns,
            id,
            thread: thread.clone(),
            target,
            shown: Mutex::new(Shown::Idle),
        }
    }

    /// The connection runs again, perhaps with another token or more scopes: what an earlier process left goes, and runs
    /// that go on show again.
    pub async fn connected(&self, connection_id: &str) {
        self.state.live.forget_failures(connection_id);
        self.agent.forget_refusals(connection_id);
        self.sweep(connection_id);
        let known: Vec<ThreadId> = {
            let inner = self.agent.lock();
            let threads = inner.threads.iter().filter(|(_, state)| {
                let target = state.target.as_ref();
                target.is_some_and(|t| t.connection_id == connection_id)
            });
            threads.map(|(id, _)| ThreadId::new(id.clone())).collect()
        };
        for thread in known {
            if self.sink.is_thread_running(&thread).await {
                self.follow_run(&thread);
            }
        }
    }

    /// Deletes progress messages an earlier process left in this connection's channels.
    pub(crate) fn sweep(&self, connection_id: &str) {
        let (hop, agent) = (self.hop.clone(), self.agent.clone());
        let owner = connection_id.to_owned();
        let live = &self.state.live;
        live.sweep(PLATFORM, connection_id, now_ms(), move |channel| {
            let left = SlackTarget {
                hop: hop.clone(),
                agent: agent.clone(),
                turns: Arc::default(),
                id: 0,
                token: String::new(),
                thread: ThreadId::new(String::new()),
                target: Target::channel(&owner, channel),
                shown: Mutex::new(Shown::Idle),
            };
            Arc::new(left) as Arc<dyn LiveTransport>
        });
    }

    /// A press of the Stop button. True when a run was asked to stop.
    pub async fn clicked(&self, click: SlackClick) -> bool {
        if !click.fresh(now_ms())
            // An old message without its turn may be the one that was pressed.
            || (click.blind()
                && self
                    .state
                    .live
                    .has_strays(PLATFORM, &click.connection_id, &click.channel_id))
        {
            tracing::debug!(connection = %click.connection_id, "Slack Stop ignored: old or unclear");
            return false;
        }
        let Some(ceiling) = self
            .ceiling(
                &click.connection_id,
                &click.team_id,
                &click.channel_id,
                &click.user_id,
            )
            .await
        else {
            return false;
        };
        let Some((id, thread)) = self.state.turns.press(&click) else {
            return false;
        };
        self.stop(Some(id), &thread, ceiling).await;
        true
    }

    /// Slack's own Stop on an agent session, for every turn that shows there.
    pub async fn session_stopped(&self, click: SlackClick, thread_ts: Option<&str>) {
        if !click.fresh(now_ms()) {
            return;
        }
        let threads = self.state.turns.in_session(
            &click.connection_id,
            &click.channel_id,
            thread_ts,
            click.at_ms,
        );
        if threads.is_empty() {
            return;
        }
        let Some(ceiling) = self
            .ceiling(
                &click.connection_id,
                &click.team_id,
                &click.channel_id,
                &click.user_id,
            )
            .await
        else {
            return;
        };
        for thread in threads {
            self.stop_thread(&thread, ceiling.clone()).await;
        }
    }

    /// What a person may stop in a channel. None: nothing.
    pub async fn ceiling(
        &self,
        connection_id: &str,
        team_id: &str,
        channel_id: &str,
        user_id: &str,
    ) -> Option<RuntimeMode> {
        let actor = authorize_actor(
            &self.manager,
            connection_id,
            team_id,
            channel_id,
            user_id,
            now_ms(),
        )
        .await?;
        // An unlinked workspace user never interrupts an elevated full-access session.
        Some(match actor.ceiling {
            RuntimeMode::FullAccess if !actor.linked => RuntimeMode::Auto,
            ceiling => ceiling,
        })
    }

    /// Interrupts the thread's run under `ceiling`. Its progress message says so.
    pub async fn stop_thread(&self, thread: &ThreadId, ceiling: RuntimeMode) {
        let id = self.state.turns.press_thread(thread);
        self.stop(id, thread, ceiling).await;
    }

    async fn stop(&self, id: Option<u64>, thread: &ThreadId, ceiling: RuntimeMode) {
        let live = &self.state.live;
        if let Some(id) = id {
            live.stopping(id);
        }
        let reason = "Stopped in Slack".to_owned();
        let stopped = self.sink.interrupt_thread(thread, ceiling, reason).await;
        if let Err(message) = &stopped {
            tracing::debug!(%thread, %message, "Slack Stop interrupted nothing");
        }
        match (id, stopped) {
            (Some(id), Ok(interrupted)) => live.stopped(id, interrupted),
            (Some(id), Err(_)) => {
                self.state.turns.release(id);
                live.stop_refused(id);
            }
            (None, _) => {}
        }
    }

    fn rename_session(&self, target: &Target, text: &str) {
        let Some(params) = build_rename_session_params(target, text) else {
            return;
        };
        let (live, target) = (self.clone(), target.clone());
        self.spawn(async move {
            let answer = live
                .hop
                .call(&target.connection_id, "slack/rename_session", params)
                .await;
            if let Err(err) = answer {
                live.debug_failure("session title", &target, &err);
            }
        });
    }

    pub(crate) fn current(&self, thread: &ThreadId) -> Option<u64> {
        self.state.live.current(thread)
    }

    pub(crate) fn rescan(&self, thread: &ThreadId) {
        (self.scan)(thread.clone());
    }

    pub(crate) fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> bool {
        self.state.live.spawn(work)
    }

    pub(crate) fn debug_failure(&self, what: &str, target: &Target, err: &SlackTransportError) {
        let connection = &target.connection_id;
        let err = self.manager.redact_error(connection, &err.to_string());
        tracing::debug!(%connection, %err, "Slack {what} failed (best effort)");
    }
}

/// Reads an interaction or a session Stop that came through the one-click bridge. None when it cannot be dated.
pub(crate) fn bridge_click(
    connection_id: &str,
    team_id: &str,
    frame: &Value,
) -> Option<SlackClick> {
    let text = |key| super::text_of(frame, key).map(str::to_owned);
    let sent = ["actionTs", "eventTs"].into_iter().find_map(text);
    let at_ms = match sent {
        Some(ts) => slack_ts_ms(&ts)?,
        None => frame.get("receivedAt")?.as_u64()?.checked_mul(1000)?,
    };
    Some(SlackClick {
        connection_id: connection_id.to_owned(),
        team_id: team_id.to_owned(),
        channel_id: text("channelId")?,
        user_id: text("senderId")?,
        message_ts: text("messageId"),
        value: text("value"),
        at_ms,
    })
}
