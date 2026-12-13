//! H-35(b): Discord Voice rejoin resilience state machine.
//!
//! Tracks desired guild voice memberships across Gateway v10 reconnects (`READY`, `RESUMED`),
//! server-side voice channel moves/kicks (`VOICE_STATE_UPDATE`), voice server reallocations
//! (`VOICE_SERVER_UPDATE` with `endpoint: null` or new endpoint/token), and voice WebSocket
//! close codes (`4004`, `4006`, `4014`, `4015`).
//!
//! Guarantees:
//! - Voice session tokens are wrapped in [`SecretToken`] (`Zeroizing`) and redacted in `Debug`.
//! - Jittered exponential backoff (`1s -> 2s -> ... -> 30s`) prevents reconnect storms.
//! - Consecutive unexpected disconnects/kicks are bounded (`MAX_CONSECUTIVE_REJOIN_ATTEMPTS = 5`)
//!   so permission revocations or moderator kicks never spin in an infinite rejoin loop.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use super::SecretToken;
use super::gateway::{GatewayError, GatewayLoopEvent};

/// Discord Gateway intent: `GUILD_VOICE_STATES` (`1 << 7`).
pub const INTENT_GUILD_VOICE_STATES: u64 = 1 << 7;

/// Discord Gateway opcode: `Voice State Update` (`op: 4`).
pub const OP_VOICE_STATE_UPDATE: u8 = 4;

/// Initial backoff before attempting a voice channel rejoin after an unexpected disconnect.
pub const INITIAL_VOICE_REJOIN_BACKOFF_MS: u64 = 1_000;

/// Maximum backoff between consecutive voice rejoin attempts.
pub const MAX_VOICE_REJOIN_BACKOFF_MS: u64 = 30_000;

/// Maximum consecutive rejoin attempts before marking the target exhausted (guards against
/// infinite kick/permission-revocation loops).
pub const MAX_CONSECUTIVE_REJOIN_ATTEMPTS: u32 = 5;

/// Desired Discord voice channel membership for one guild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceChannelTarget {
    pub guild_id: String,
    pub channel_id: String,
    pub self_mute: bool,
    pub self_deaf: bool,
}

/// Outbound command for joining/leaving a voice channel or reporting a voice WS close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceCommand {
    Join(VoiceChannelTarget),
    Leave { guild_id: String },
    VoiceWsClosed { guild_id: String, close_code: u16 },
}

/// Parsed Discord `VOICE_STATE_UPDATE` gateway dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordVoiceStateUpdate {
    pub guild_id: String,
    pub channel_id: Option<String>,
    pub user_id: String,
    pub session_id: String,
    pub self_mute: bool,
    pub self_deaf: bool,
}

/// Parsed Discord `VOICE_SERVER_UPDATE` gateway dispatch.
/// `Debug` always redacts `token`.
#[derive(Clone)]
pub struct DiscordVoiceServerUpdate {
    pub guild_id: String,
    pub endpoint: Option<String>,
    pub token: SecretToken,
}

impl PartialEq for DiscordVoiceServerUpdate {
    fn eq(&self, other: &Self) -> bool {
        self.guild_id == other.guild_id
            && self.endpoint == other.endpoint
            && self.token.expose() == other.token.expose()
    }
}

impl Eq for DiscordVoiceServerUpdate {}

impl fmt::Debug for DiscordVoiceServerUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordVoiceServerUpdate")
            .field("guild_id", &self.guild_id)
            .field("endpoint", &self.endpoint)
            .field("token", &"[redacted]")
            .finish()
    }
}

/// Paired voice session credentials ready for a voice media transport connection.
#[derive(Clone)]
pub struct VoiceSessionCredentials {
    pub guild_id: String,
    pub channel_id: String,
    pub session_id: String,
    pub endpoint: String,
    pub token: SecretToken,
}

impl PartialEq for VoiceSessionCredentials {
    fn eq(&self, other: &Self) -> bool {
        self.guild_id == other.guild_id
            && self.channel_id == other.channel_id
            && self.session_id == other.session_id
            && self.endpoint == other.endpoint
            && self.token.expose() == other.token.expose()
    }
}

impl Eq for VoiceSessionCredentials {}

impl fmt::Debug for VoiceSessionCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceSessionCredentials")
            .field("guild_id", &self.guild_id)
            .field("channel_id", &self.channel_id)
            .field("session_id", &self.session_id)
            .field("endpoint", &self.endpoint)
            .field("token", &"[redacted]")
            .finish()
    }
}

/// Classification of a Discord Voice WebSocket close code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceCloseRecovery {
    /// Voice server crashed or transient drop (`4015`, unknown transient): attempt resume/rejoin with backoff.
    ResumeOrRejoin,
    /// Invalid voice token/session (`4004`, `4006`, `4009`, `4014`): clear stale session and rejoin fresh via `op: 4`.
    FreshRejoin,
    /// Permanent protocol/permission error (`4001`, `4002`, `4003`, `4005`, `4011`, `4012`, `4016`): do not spin.
    PermanentStop,
}

/// Classifies a Discord Voice WebSocket close code into its safe recovery action.
pub fn classify_voice_close_code(code: u16) -> VoiceCloseRecovery {
    match code {
        4015 | 1000 | 1001 | 1006 => VoiceCloseRecovery::ResumeOrRejoin,
        4004 | 4006 | 4009 | 4014 => VoiceCloseRecovery::FreshRejoin,
        4001 | 4002 | 4003 | 4005 | 4011 | 4012 | 4016 => VoiceCloseRecovery::PermanentStop,
        _ => VoiceCloseRecovery::ResumeOrRejoin,
    }
}

/// Lifecycle state of one guild's desired voice membership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceMembershipState {
    Connecting,
    AwaitingEndpoint,
    Connected,
    RejoinScheduled { attempt: u32, next_retry_at_ms: u64 },
    Exhausted { attempts: u32, reason: String },
}

/// Outcome produced by [`VoiceRejoinManager`] when handling a command, gateway event, or tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceRejoinEvent {
    SendVoiceStateUpdate(Value),
    SessionReady(VoiceSessionCredentials),
    AwaitingServerReallocation {
        guild_id: String,
    },
    RejoinScheduled {
        guild_id: String,
        channel_id: String,
        attempt: u32,
        retry_at_ms: u64,
    },
    RejoinExhausted {
        guild_id: String,
        channel_id: String,
        attempts: u32,
        reason: String,
    },
}

#[derive(Debug, Clone)]
struct GuildVoiceEntry {
    target: VoiceChannelTarget,
    state: VoiceMembershipState,
    current_channel_id: Option<String>,
    session_id: Option<String>,
    endpoint: Option<String>,
    token: Option<SecretToken>,
    consecutive_failures: u32,
}

/// Deterministic, clock-injected Discord voice rejoin state machine.
#[derive(Debug, Default)]
pub struct VoiceRejoinManager {
    guilds: BTreeMap<String, GuildVoiceEntry>,
}

impl VoiceRejoinManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn build_voice_state_update_payload(
        guild_id: &str,
        channel_id: Option<&str>,
        self_mute: bool,
        self_deaf: bool,
    ) -> Value {
        json!({
            "op": OP_VOICE_STATE_UPDATE,
            "d": {
                "guild_id": guild_id,
                "channel_id": channel_id,
                "self_mute": self_mute,
                "self_deaf": self_deaf,
            }
        })
    }

    /// Computes jittered exponential backoff (`1s..=30s`) with deterministic `jitter_unit` in `[0, 1)`.
    pub fn backoff_delay_ms(attempt: u32, jitter_unit: f64) -> u64 {
        let shift = attempt.saturating_sub(1).min(10);
        let base = INITIAL_VOICE_REJOIN_BACKOFF_MS
            .saturating_mul(1u64 << shift)
            .min(MAX_VOICE_REJOIN_BACKOFF_MS);
        let unit = if jitter_unit.is_finite() {
            jitter_unit.clamp(0.0, 0.999)
        } else {
            0.5
        };
        // Full-range bounded jitter in [0.75 * base, 1.0 * base] capped at MAX_VOICE_REJOIN_BACKOFF_MS.
        let factor = 0.75 + 0.25 * unit;
        ((base as f64 * factor).round() as u64).clamp(250, MAX_VOICE_REJOIN_BACKOFF_MS)
    }

    /// Registers a desired voice channel membership and returns the initial `OP_VOICE_STATE_UPDATE`.
    pub fn join(&mut self, target: VoiceChannelTarget) -> VoiceRejoinEvent {
        let payload = Self::build_voice_state_update_payload(
            &target.guild_id,
            Some(&target.channel_id),
            target.self_mute,
            target.self_deaf,
        );
        self.guilds.insert(
            target.guild_id.clone(),
            GuildVoiceEntry {
                target,
                state: VoiceMembershipState::Connecting,
                current_channel_id: None,
                session_id: None,
                endpoint: None,
                token: None,
                consecutive_failures: 0,
            },
        );
        VoiceRejoinEvent::SendVoiceStateUpdate(payload)
    }

    /// Intentionally leaves a guild's voice channel and cancels any scheduled rejoins.
    pub fn leave(&mut self, guild_id: &str) -> Option<VoiceRejoinEvent> {
        self.guilds.remove(guild_id)?;
        Some(VoiceRejoinEvent::SendVoiceStateUpdate(
            Self::build_voice_state_update_payload(guild_id, None, false, false),
        ))
    }

    /// Called on Gateway `READY` (fresh session): clears stale voice sessions and schedules
    /// immediate `OP_VOICE_STATE_UPDATE` rejoins for every active non-exhausted desired target.
    pub fn on_gateway_ready(&mut self) -> Vec<VoiceRejoinEvent> {
        let mut events = Vec::new();
        for entry in self.guilds.values_mut() {
            if matches!(entry.state, VoiceMembershipState::Exhausted { .. }) {
                continue;
            }
            entry.session_id = None;
            entry.endpoint = None;
            entry.token = None;
            entry.current_channel_id = None;
            entry.state = VoiceMembershipState::Connecting;
            events.push(VoiceRejoinEvent::SendVoiceStateUpdate(
                Self::build_voice_state_update_payload(
                    &entry.target.guild_id,
                    Some(&entry.target.channel_id),
                    entry.target.self_mute,
                    entry.target.self_deaf,
                ),
            ));
        }
        events
    }

    /// Called on Gateway `RESUMED`: reconciles any targets not currently connected.
    pub fn on_gateway_resumed(&mut self) -> Vec<VoiceRejoinEvent> {
        let mut events = Vec::new();
        for entry in self.guilds.values_mut() {
            if matches!(
                entry.state,
                VoiceMembershipState::Connected | VoiceMembershipState::Exhausted { .. }
            ) {
                continue;
            }
            entry.state = VoiceMembershipState::Connecting;
            events.push(VoiceRejoinEvent::SendVoiceStateUpdate(
                Self::build_voice_state_update_payload(
                    &entry.target.guild_id,
                    Some(&entry.target.channel_id),
                    entry.target.self_mute,
                    entry.target.self_deaf,
                ),
            ));
        }
        events
    }

    /// Handles a `VOICE_STATE_UPDATE` dispatch. Ignores updates for other users.
    pub fn on_voice_state_update(
        &mut self,
        bot_user_id: Option<&str>,
        update: &DiscordVoiceStateUpdate,
        now_ms: u64,
        jitter_unit: f64,
    ) -> Vec<VoiceRejoinEvent> {
        if bot_user_id.is_some_and(|id| id != update.user_id) {
            return Vec::new();
        }
        let Some(entry) = self.guilds.get_mut(&update.guild_id) else {
            return Vec::new();
        };

        match &update.channel_id {
            Some(ch) => {
                entry.current_channel_id = Some(ch.clone());
                entry.session_id = Some(update.session_id.clone());
                entry.target.channel_id = ch.clone();
                try_emit_ready(entry)
            }
            None => {
                // Unexpected server disconnect / kick while membership is still desired.
                entry.current_channel_id = None;
                entry.session_id = None;
                entry.endpoint = None;
                entry.token = None;
                schedule_rejoin(entry, "unexpected voice disconnect", now_ms, jitter_unit)
            }
        }
    }

    /// Handles a `VOICE_SERVER_UPDATE` dispatch (including server reallocation `endpoint: null`).
    pub fn on_voice_server_update(
        &mut self,
        update: &DiscordVoiceServerUpdate,
    ) -> Vec<VoiceRejoinEvent> {
        let Some(entry) = self.guilds.get_mut(&update.guild_id) else {
            return Vec::new();
        };
        entry.token = Some(update.token.clone());
        match &update.endpoint {
            Some(endpoint) if !endpoint.trim().is_empty() => {
                entry.endpoint = Some(endpoint.clone());
                try_emit_ready(entry)
            }
            _ => {
                // Discord sets endpoint=null while reallocating a voice server; stay attached
                // and await the follow-up VOICE_SERVER_UPDATE.
                entry.endpoint = None;
                entry.state = VoiceMembershipState::AwaitingEndpoint;
                vec![VoiceRejoinEvent::AwaitingServerReallocation {
                    guild_id: update.guild_id.clone(),
                }]
            }
        }
    }

    /// Handles a voice WebSocket close code for `guild_id`.
    pub fn on_voice_ws_closed(
        &mut self,
        guild_id: &str,
        close_code: u16,
        now_ms: u64,
        jitter_unit: f64,
    ) -> Vec<VoiceRejoinEvent> {
        let Some(entry) = self.guilds.get_mut(guild_id) else {
            return Vec::new();
        };
        match classify_voice_close_code(close_code) {
            VoiceCloseRecovery::PermanentStop => {
                let reason = format!("permanent voice close code {close_code}");
                entry.state = VoiceMembershipState::Exhausted {
                    attempts: entry.consecutive_failures,
                    reason: reason.clone(),
                };
                vec![VoiceRejoinEvent::RejoinExhausted {
                    guild_id: entry.target.guild_id.clone(),
                    channel_id: entry.target.channel_id.clone(),
                    attempts: entry.consecutive_failures,
                    reason,
                }]
            }
            VoiceCloseRecovery::FreshRejoin => {
                entry.session_id = None;
                entry.endpoint = None;
                entry.token = None;
                schedule_rejoin(
                    entry,
                    &format!("voice ws closed ({close_code})"),
                    now_ms,
                    jitter_unit,
                )
            }
            VoiceCloseRecovery::ResumeOrRejoin => schedule_rejoin(
                entry,
                &format!("voice server transient close ({close_code})"),
                now_ms,
                jitter_unit,
            ),
        }
    }

    /// Drains any scheduled rejoins whose backoff timer has elapsed at `now_ms`.
    pub fn take_due_rejoins(&mut self, now_ms: u64) -> Vec<VoiceRejoinEvent> {
        let mut events = Vec::new();
        for entry in self.guilds.values_mut() {
            if let VoiceMembershipState::RejoinScheduled {
                next_retry_at_ms, ..
            } = entry.state
                && now_ms >= next_retry_at_ms
            {
                entry.state = VoiceMembershipState::Connecting;
                events.push(VoiceRejoinEvent::SendVoiceStateUpdate(
                    Self::build_voice_state_update_payload(
                        &entry.target.guild_id,
                        Some(&entry.target.channel_id),
                        entry.target.self_mute,
                        entry.target.self_deaf,
                    ),
                ));
            }
        }
        events
    }

    /// Earliest scheduled rejoin timestamp across all guilds (for timer arming).
    pub fn next_rejoin_at_ms(&self) -> Option<u64> {
        self.guilds
            .values()
            .filter_map(|e| match e.state {
                VoiceMembershipState::RejoinScheduled {
                    next_retry_at_ms, ..
                } => Some(next_retry_at_ms),
                _ => None,
            })
            .min()
    }

    pub fn state_of(&self, guild_id: &str) -> Option<&VoiceMembershipState> {
        self.guilds.get(guild_id).map(|e| &e.state)
    }
}

fn try_emit_ready(entry: &mut GuildVoiceEntry) -> Vec<VoiceRejoinEvent> {
    let (Some(channel_id), Some(session_id), Some(endpoint), Some(token)) = (
        entry.current_channel_id.clone(),
        entry.session_id.clone(),
        entry.endpoint.clone(),
        entry.token.clone(),
    ) else {
        return Vec::new();
    };
    entry.state = VoiceMembershipState::Connected;
    entry.consecutive_failures = 0;
    vec![VoiceRejoinEvent::SessionReady(VoiceSessionCredentials {
        guild_id: entry.target.guild_id.clone(),
        channel_id,
        session_id,
        endpoint,
        token,
    })]
}

fn schedule_rejoin(
    entry: &mut GuildVoiceEntry,
    reason: &str,
    now_ms: u64,
    jitter_unit: f64,
) -> Vec<VoiceRejoinEvent> {
    let next_attempt = entry.consecutive_failures.saturating_add(1);
    entry.consecutive_failures = next_attempt;
    if next_attempt > MAX_CONSECUTIVE_REJOIN_ATTEMPTS {
        let msg = format!("{reason} (exceeded {MAX_CONSECUTIVE_REJOIN_ATTEMPTS} rejoin attempts)");
        entry.state = VoiceMembershipState::Exhausted {
            attempts: next_attempt,
            reason: msg.clone(),
        };
        return vec![VoiceRejoinEvent::RejoinExhausted {
            guild_id: entry.target.guild_id.clone(),
            channel_id: entry.target.channel_id.clone(),
            attempts: next_attempt,
            reason: msg,
        }];
    }
    let delay = VoiceRejoinManager::backoff_delay_ms(next_attempt, jitter_unit);
    let retry_at_ms = now_ms.saturating_add(delay);
    entry.state = VoiceMembershipState::RejoinScheduled {
        attempt: next_attempt,
        next_retry_at_ms: retry_at_ms,
    };
    vec![VoiceRejoinEvent::RejoinScheduled {
        guild_id: entry.target.guild_id.clone(),
        channel_id: entry.target.channel_id.clone(),
        attempt: next_attempt,
        retry_at_ms,
    }]
}

pub(crate) fn parse_voice_state_update(d: &Value) -> Result<DiscordVoiceStateUpdate, GatewayError> {
    let guild_id = d
        .get("guild_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.guild_id"))?
        .to_owned();
    let user_id = d
        .get("user_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.user_id"))?
        .to_owned();
    let session_id = d
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.session_id"))?
        .to_owned();
    let channel_id = d
        .get("channel_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(DiscordVoiceStateUpdate {
        guild_id,
        channel_id,
        user_id,
        session_id,
        self_mute: d.get("self_mute").and_then(Value::as_bool).unwrap_or(false),
        self_deaf: d.get("self_deaf").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub(crate) fn parse_voice_server_update(
    d: &Value,
) -> Result<DiscordVoiceServerUpdate, GatewayError> {
    let guild_id = d
        .get("guild_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.guild_id"))?
        .to_owned();
    let token = d
        .get("token")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.token"))?
        .to_owned();
    let endpoint = d.get("endpoint").and_then(Value::as_str).map(str::to_owned);
    Ok(DiscordVoiceServerUpdate {
        guild_id,
        endpoint,
        token: SecretToken::new(token),
    })
}

pub(crate) async fn dispatch_voice_events<S, E>(
    events: Vec<VoiceRejoinEvent>,
    sink: &mut S,
    events_tx: &mpsc::Sender<GatewayLoopEvent>,
) -> bool
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    use futures_util::SinkExt as _;
    for ev in events {
        match ev {
            VoiceRejoinEvent::SendVoiceStateUpdate(payload) => {
                if sink
                    .send(Message::Text(payload.to_string().into()))
                    .await
                    .is_err()
                {
                    return false;
                }
            }
            VoiceRejoinEvent::SessionReady(creds) => {
                let _ = events_tx
                    .send(GatewayLoopEvent::VoiceSessionReady(creds))
                    .await;
            }
            VoiceRejoinEvent::RejoinScheduled {
                guild_id,
                channel_id,
                attempt,
                ..
            } => {
                let _ = events_tx
                    .send(GatewayLoopEvent::VoiceRejoinScheduled {
                        guild_id,
                        channel_id,
                        attempt,
                    })
                    .await;
            }
            VoiceRejoinEvent::RejoinExhausted {
                guild_id,
                channel_id,
                attempts,
                reason,
            } => {
                let _ = events_tx
                    .send(GatewayLoopEvent::VoiceRejoinExhausted {
                        guild_id,
                        channel_id,
                        attempts,
                        reason,
                    })
                    .await;
            }
            VoiceRejoinEvent::AwaitingServerReallocation { .. } => {}
        }
    }
    true
}

pub(crate) fn gateway_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> VoiceChannelTarget {
        VoiceChannelTarget {
            guild_id: "g-1".into(),
            channel_id: "vc-1".into(),
            self_mute: false,
            self_deaf: true,
        }
    }

    #[test]
    fn voice_handshake_gateway_ready_rejoin_and_server_reallocation() {
        let mut mgr = VoiceRejoinManager::new();
        let join_ev = mgr.join(target());
        match join_ev {
            VoiceRejoinEvent::SendVoiceStateUpdate(val) => {
                assert_eq!(val["op"], OP_VOICE_STATE_UPDATE);
                assert_eq!(val["d"]["guild_id"], "g-1");
                assert_eq!(val["d"]["channel_id"], "vc-1");
            }
            other => panic!("expected op 4 join payload, got {other:?}"),
        }

        // Receive VOICE_STATE_UPDATE then VOICE_SERVER_UPDATE -> SessionReady.
        let ev1 = mgr.on_voice_state_update(
            Some("bot-1"),
            &DiscordVoiceStateUpdate {
                guild_id: "g-1".into(),
                channel_id: Some("vc-1".into()),
                user_id: "bot-1".into(),
                session_id: "vsess-1".into(),
                self_mute: false,
                self_deaf: true,
            },
            1000,
            0.5,
        );
        assert!(ev1.is_empty());
        let ev2 = mgr.on_voice_server_update(&DiscordVoiceServerUpdate {
            guild_id: "g-1".into(),
            endpoint: Some("us-west.discord.media".into()),
            token: SecretToken::new("super-secret-voice-token".into()),
        });
        assert!(matches!(
            ev2.as_slice(),
            [VoiceRejoinEvent::SessionReady(_)]
        ));
        assert!(!format!("{ev2:?}").contains("super-secret-voice-token"));

        // Voice server reallocation (endpoint = null) stays attached awaiting new endpoint.
        let ev3 = mgr.on_voice_server_update(&DiscordVoiceServerUpdate {
            guild_id: "g-1".into(),
            endpoint: None,
            token: SecretToken::new("tok-2".into()),
        });
        assert!(matches!(
            ev3.as_slice(),
            [VoiceRejoinEvent::AwaitingServerReallocation { .. }]
        ));
        assert_eq!(
            mgr.state_of("g-1"),
            Some(&VoiceMembershipState::AwaitingEndpoint)
        );

        // Fresh Gateway READY clears stale session and immediately re-emits OP 4 rejoin.
        let ready_events = mgr.on_gateway_ready();
        assert_eq!(ready_events.len(), 1);
        assert!(matches!(
            ready_events[0],
            VoiceRejoinEvent::SendVoiceStateUpdate(_)
        ));
    }

    #[test]
    fn unexpected_kicks_backoff_exponentially_and_cap_to_prevent_infinite_loops() {
        let mut mgr = VoiceRejoinManager::new();
        mgr.join(target());

        let mut now = 10_000u64;
        for expected_attempt in 1..=MAX_CONSECUTIVE_REJOIN_ATTEMPTS {
            let events = mgr.on_voice_state_update(
                Some("bot-1"),
                &DiscordVoiceStateUpdate {
                    guild_id: "g-1".into(),
                    channel_id: None,
                    user_id: "bot-1".into(),
                    session_id: "vsess-x".into(),
                    self_mute: false,
                    self_deaf: true,
                },
                now,
                0.0,
            );
            match events.as_slice() {
                [
                    VoiceRejoinEvent::RejoinScheduled {
                        attempt,
                        retry_at_ms,
                        ..
                    },
                ] => {
                    assert_eq!(*attempt, expected_attempt);
                    assert!(*retry_at_ms > now);
                    // Not due before retry_at_ms.
                    assert!(mgr.take_due_rejoins(*retry_at_ms - 1).is_empty());
                    // Due at retry_at_ms -> emits OP 4.
                    let due = mgr.take_due_rejoins(*retry_at_ms);
                    assert_eq!(due.len(), 1);
                    now = *retry_at_ms + 10;
                }
                other => {
                    panic!("expected RejoinScheduled attempt {expected_attempt}, got {other:?}")
                }
            }
        }

        // Next kick exceeds MAX_CONSECUTIVE_REJOIN_ATTEMPTS -> Exhausted.
        let exhausted = mgr.on_voice_state_update(
            Some("bot-1"),
            &DiscordVoiceStateUpdate {
                guild_id: "g-1".into(),
                channel_id: None,
                user_id: "bot-1".into(),
                session_id: "vsess-x".into(),
                self_mute: false,
                self_deaf: true,
            },
            now,
            0.0,
        );
        assert!(matches!(
            exhausted.as_slice(),
            [VoiceRejoinEvent::RejoinExhausted { .. }]
        ));
        assert!(matches!(
            mgr.state_of("g-1"),
            Some(VoiceMembershipState::Exhausted { .. })
        ));
    }

    #[test]
    fn voice_close_codes_classify_correctly_and_leave_cancels_rejoin() {
        assert_eq!(
            classify_voice_close_code(4015),
            VoiceCloseRecovery::ResumeOrRejoin
        );
        assert_eq!(
            classify_voice_close_code(4006),
            VoiceCloseRecovery::FreshRejoin
        );
        assert_eq!(
            classify_voice_close_code(4014),
            VoiceCloseRecovery::FreshRejoin
        );
        assert_eq!(
            classify_voice_close_code(4003),
            VoiceCloseRecovery::PermanentStop
        );

        let mut mgr = VoiceRejoinManager::new();
        mgr.join(target());
        let ev = mgr.on_voice_ws_closed("g-1", 4015, 5_000, 0.5);
        assert!(matches!(
            ev.as_slice(),
            [VoiceRejoinEvent::RejoinScheduled { .. }]
        ));

        // Intentional leave clears target and emits channel_id: null.
        let left = mgr.leave("g-1").expect("leave payload");
        match left {
            VoiceRejoinEvent::SendVoiceStateUpdate(val) => {
                assert!(val["d"]["channel_id"].is_null());
            }
            other => panic!("expected op 4 leave, got {other:?}"),
        }
        assert!(mgr.take_due_rejoins(u64::MAX).is_empty());
    }
}
