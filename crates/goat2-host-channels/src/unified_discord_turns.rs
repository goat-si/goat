//! Runtime glue between Discord conversations and [crate::live_progress]: what the engine asks the host, how a connection
//! is reached, and the press of a Stop button.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use async_trait::async_trait;
use goat2_contracts::{RuntimeMode, ThreadId};
use goat2_host_api::ThreadLive;
use tokio::sync::broadcast;

use crate::discord::{DiscordAuthDenyReason, DiscordInboundEvent, DiscordIngestOutcome};
use crate::live_progress::discord::{
    CommandReply, DiscordTarget, FindReply, PLATFORM, Place, clear_reply, whisper,
};
use crate::live_progress::hop_discord::DiscordHop;
use crate::live_progress::telegram::StopButton;
use crate::live_progress::{Detail, Follow, Lang, LiveProgress, LiveSource, ReplyState};
use crate::telegram::{
    StartTelegramTurnRequest, StopCallbackOutcome, StopCallbackRequest, TelegramStopControl,
    is_stop_callback_data,
};

use super::unified_discord_interactions::PendingDiscordInteraction;
use super::{RuntimeDeps, UnifiedChannelInboundSink, now_ms, resolve_runtime_creds};

/// The host as [LiveProgress] sees it for Discord conversations.
struct DiscordLiveSource {
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    connection: String,
}

#[async_trait]
impl LiveSource for DiscordLiveSource {
    async fn watch(&self, thread: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>> {
        self.sink.watch_thread_live(thread).await
    }
    async fn busy(&self, thread: &ThreadId) -> bool {
        self.sink.is_thread_running(thread).await
    }
    fn output_ok(&self, thread: &ThreadId) -> bool {
        self.sink.live_output_allowed(thread)
    }
    fn reply_state(&self, thread: &ThreadId, since_ms: u64) -> ReplyState {
        self.deps
            .discord
            .store()
            .reply_state(&self.connection, thread.as_str(), since_ms)
            .unwrap_or_default()
    }
}

/// How Discord calls of this host travel.
fn hop(deps: &RuntimeDeps, sink: &Arc<dyn UnifiedChannelInboundSink>) -> DiscordHop {
    let (creds_deps, creds_sink) = (deps.clone(), sink.clone());
    let lease_deps = deps.clone();
    DiscordHop {
        discord: deps.discord.clone(),
        bridge: deps.bridge_http.clone(),
        credentials: Arc::new(move || resolve_runtime_creds(&creds_deps, creds_sink.as_ref())),
        lease: Arc::new(move |connection| {
            let seq = lease_deps
                .leases
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .discord
                .get(connection)
                .copied();
            seq.is_some_and(|seq| {
                lease_deps
                    .discord
                    .leases()
                    .verify_fence(connection, &lease_deps.holder_id, seq, now_ms())
                    .is_ok()
            })
        }),
    }
}

fn command_reply(pending: &PendingDiscordInteraction) -> CommandReply {
    CommandReply {
        application: pending.application_id.clone(),
        token: pending.interaction_token.clone(),
        scope: pending.external_scope_id.clone(),
        expires_at_ms: pending.expires_at_ms,
        original: pending.original.clone(),
    }
}

/// The person's message or slash command, as far as its progress message needs it.
pub(super) struct DiscordTurn<'a> {
    pub(super) connection: &'a str,
    /// The channel, or the thread in it, that the answer goes to.
    pub(super) channel: &'a str,
    pub(super) direct: bool,
    pub(super) sender: &'a str,
    pub(super) thread: &'a ThreadId,
    pub(super) text: &'a str,
    pub(super) linked: bool,
    pub(super) since_ms: u64,
    pub(super) command: Option<&'a PendingDiscordInteraction>,
}

/// Starts typing and the progress message with its Stop button for the turn of one accepted message.
pub(super) fn follow_discord_turn(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    turn: DiscordTurn<'_>,
) {
    let id = deps.live.next_id();
    let token = deps.discord_turns.register(
        id,
        StartTelegramTurnRequest {
            connection_id: turn.connection.to_owned(),
            chat_id: turn.channel.to_owned(),
            message_thread_id: None,
            initiator_user_id: turn.sender.to_owned(),
            thread_id: turn.thread.clone(),
        },
    );
    let place = Place {
        direct: turn.direct,
        channel: turn.channel.to_owned(),
    };
    let lang = Lang::of(turn.text);
    let channel = place.address();
    let target = DiscordTarget {
        hop: hop(deps, sink),
        connection: turn.connection.to_owned(),
        place,
        reply: turn.command.map(command_reply),
        stop: Some(StopButton {
            turns: deps.discord_turns.clone(),
            turn: id,
            token,
        }),
        lang,
        active: AtomicBool::new(true),
        find_reply: None,
    };
    let _followed = deps.live.follow(
        id,
        Follow {
            thread: turn.thread.clone(),
            platform: PLATFORM,
            connection: turn.connection.to_owned(),
            channel,
            since_ms: turn.since_ms,
            lang,
            detail: if turn.direct && turn.linked {
                Detail::Steps
            } else {
                Detail::Counts
            },
            source: Arc::new(DiscordLiveSource {
                deps: deps.clone(),
                sink: sink.clone(),
                connection: turn.connection.to_owned(),
            }),
            transport: Arc::new(target),
        },
    );
}

/// Makes a slash command's reply ready for a follow-up answer, see [crate::live_progress::discord::AnswerClaim::needs_clearing].
pub(super) async fn clear_discord_reply(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    connection: &str,
    pending: &PendingDiscordInteraction,
) {
    clear_reply(&hop(deps, sink), connection, &command_reply(pending)).await;
}

/// Deletes progress messages an earlier process or connection left in this connection's chats.
pub(super) fn sweep_discord(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    connection: &str,
) {
    let (hop, owner) = (hop(deps, sink), connection.to_owned());
    // A slash command may still wait for its answer in the message: clean up under its lock, or not at all.
    let known = deps.discord_interactions.clone();
    let find: FindReply = Arc::new(move |message| {
        let pending = known.showing(message, now_ms())?;
        Some(command_reply(&pending))
    });
    deps.live
        .sweep(PLATFORM, connection, now_ms(), move |address| {
            Arc::new(DiscordTarget {
                hop: hop.clone(),
                connection: owner.clone(),
                place: Place::parse(address),
                reply: None,
                stop: None,
                lang: Lang::default(),
                active: AtomicBool::new(false),
                find_reply: Some(find.clone()),
            })
        });
}

struct StopControl {
    live: Arc<LiveProgress>,
}

#[async_trait]
impl TelegramStopControl for StopControl {
    fn reason(&self) -> &'static str {
        "Stopped in Discord"
    }
    fn stopping(&self, turn_id: u64) {
        self.live.stopping(turn_id);
    }
    fn refused(&self, turn_id: u64) {
        self.live.stop_refused(turn_id);
    }
    fn stopped(&self, turn_id: u64, interrupted: bool) {
        self.live.stopped(turn_id, interrupted);
    }
    /// The press was acknowledged on arrival; [handle_discord_stop] whispers what the message does not say.
    async fn answer_callback_query(&self, _: &str, _: &str, _: &str, _: Option<&str>, _: bool) {}
}

/// Whether the event is a press of a Stop button. Typed text never is: only a component sends its bare id.
pub(super) fn is_stop_press(event: &DiscordInboundEvent) -> bool {
    event.interaction_id.is_some() && is_stop_callback_data(&event.text)
}

/// Handles the press of a Stop button. It passes the same admission as a message of that person, and never becomes one.
pub(super) async fn handle_discord_stop(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    event: DiscordInboundEvent,
    press: Option<&PendingDiscordInteraction>,
) -> Result<(), String> {
    let connection = event.connection_id.clone();
    let channel = event
        .discord_thread_id
        .as_ref()
        .unwrap_or(&event.channel_id);
    let mut request = StopCallbackRequest {
        connection_id: connection.clone(),
        chat_id: channel.trim().to_owned(),
        normalized_message_thread_id: None,
        user_id: event.user_id.trim().to_owned(),
        callback_query_id: String::new(),
        callback_data: event.text.clone(),
        callback_message_id: None,
        stop_ceiling: RuntimeMode::ApprovalRequired,
    };
    let admitted = deps
        .discord
        .admit_event(event, None, now_ms())
        .map_err(|e| e.to_string())?;
    let note = match admitted {
        DiscordIngestOutcome::Accepted(acc) => {
            // As in Telegram and Slack: an unlinked member never interrupts a full-access run.
            request.stop_ceiling = match acc.effective_runtime_mode {
                RuntimeMode::FullAccess if !acc.linked => RuntimeMode::Auto,
                mode => mode,
            };
            let control = StopControl {
                live: deps.live.clone(),
            };
            let interrupt = sink.clone();
            let outcome = deps
                .discord_turns
                .handle_stop_callback(
                    request,
                    &control,
                    move |thread, ceiling, reason| async move {
                        interrupt.interrupt_thread(&thread, ceiling, reason).await
                    },
                )
                .await;
            deps.discord
                .commit_admitted(&acc.dedup_keys, now_ms())
                .map_err(|e| e.to_string())?;
            match outcome {
                StopCallbackOutcome::Stopped {
                    interrupted: true, ..
                } => return Ok(()),
                StopCallbackOutcome::Stopped { .. } | StopCallbackOutcome::UnknownOrExpired => {
                    "Nothing to stop."
                }
                StopCallbackOutcome::Unauthorized => "Not authorized to stop this run.",
            }
        }
        DiscordIngestOutcome::Denied {
            reason: DiscordAuthDenyReason::AccountNotLinked,
        } => "Link your Discord account to GOAT first.",
        DiscordIngestOutcome::Denied { .. } => "Not authorized to stop this run.",
        DiscordIngestOutcome::RejectedStaleLease { error } => return Err(error.to_string()),
        _ => return Ok(()),
    };
    if let Some(press) = press {
        whisper(&hop(deps, sink), &connection, &command_reply(press), note).await;
    }
    Ok(())
}
