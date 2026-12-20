//! Deterministic full-duplex Live Voice v2 state machine (`LiveVoiceSession`).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::byok::ByokProvider;
use super::protocol::{
    LIVE_V2_WS_PATH_PREFIX, LiveV2ControlKind, LiveV2SessionBinding, MAX_LIVE_V2_TYPED_INPUT_CHARS,
    build_live_v2_control_frame, is_valid_id, is_valid_socket_id,
};
use super::{CONSUMER_OAUTH_PROXYING_ALLOWED, LIVE_VOICE_SCHEMA_VERSION, LiveVoiceDomainError};

pub use super::state_types::*;

/// Base reconnect backoff delay in milliseconds (doubles per attempt, capped at 10s).
const BASE_RECONNECT_DELAY_MS: i64 = 1_000;
const MAX_RECONNECT_DELAY_MS: i64 = 10_000;
pub(super) const MAX_TRACKED_IDS: usize = 256;

#[derive(Debug, Clone)]
pub struct LiveVoiceSession {
    environment_id: String,
    revision: i64,
    pub(super) state: LiveVoiceState,
    target_ref: Option<String>,
    selected_provider: Option<ByokProvider>,
    selected_voice: Option<String>,
    selected_model: Option<String>,
    pub(super) binding: Option<LiveV2SessionBinding>,
    can_type: bool,
    mic_active: bool,
    muted: bool,
    pub(super) audio_playback_active: bool,
    pub(super) cut_active: bool,
    active_turn_id: i64,
    pub(super) active_output_generation: Option<String>,
    pub(super) stopped_generation: Option<String>,
    pub(super) cut_generations: HashSet<String>,
    pub(super) last_seq: i64,
    pub(super) needs_resync: bool,
    pub(super) resync_requested_from: Option<i64>,
    reconnect_attempt: i32,
    max_reconnect_attempts: i32,
    barge_in_count: i64,
    client_event_seq: i64,
    pub(super) open_approval_ids: BTreeSet<String>,
    pub(super) decided_approval_ids: HashSet<String>,
    pub(super) running_work_jobs: HashSet<String>,
    pub(super) work_revisions: HashMap<String, i64>,
    pub(super) transcript_turns: Vec<LiveVoiceTranscriptTurn>,
    end_reason: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
}

impl LiveVoiceSession {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            revision: 0,
            state: LiveVoiceState::Idle,
            target_ref: None,
            selected_provider: None,
            selected_voice: None,
            selected_model: None,
            binding: None,
            can_type: false,
            mic_active: false,
            muted: false,
            audio_playback_active: false,
            cut_active: false,
            active_turn_id: 0,
            active_output_generation: None,
            stopped_generation: None,
            cut_generations: HashSet::new(),
            last_seq: 0,
            needs_resync: false,
            resync_requested_from: None,
            reconnect_attempt: 0,
            max_reconnect_attempts: DEFAULT_MAX_RECONNECT_ATTEMPTS,
            barge_in_count: 0,
            client_event_seq: 0,
            open_approval_ids: BTreeSet::new(),
            decided_approval_ids: HashSet::new(),
            running_work_jobs: HashSet::new(),
            work_revisions: HashMap::new(),
            transcript_turns: Vec::new(),
            end_reason: None,
            error_code: None,
            error_message: None,
        }
    }

    pub const fn state(&self) -> LiveVoiceState {
        self.state
    }

    pub const fn revision(&self) -> i64 {
        self.revision
    }

    pub const fn mic_active(&self) -> bool {
        self.mic_active
    }

    pub fn snapshot(&self) -> LiveVoiceSessionSnapshot {
        LiveVoiceSessionSnapshot {
            schema_version: LIVE_VOICE_SCHEMA_VERSION,
            environment_id: self.environment_id.clone(),
            revision: self.revision,
            state: self.state,
            target_ref: self.target_ref.clone(),
            selected_provider: self.selected_provider,
            selected_voice: self.selected_voice.clone(),
            selected_model: self.selected_model.clone(),
            binding: self.binding.clone(),
            can_type: self.can_type,
            mic_active: self.mic_active,
            muted: self.muted,
            audio_playback_active: self.audio_playback_active,
            cut_active: self.cut_active,
            active_turn_id: self.active_turn_id,
            active_output_generation: self.active_output_generation.clone(),
            stopped_generation: self.stopped_generation.clone(),
            last_seq: self.last_seq,
            needs_resync: self.needs_resync,
            reconnect_attempt: self.reconnect_attempt,
            max_reconnect_attempts: self.max_reconnect_attempts,
            barge_in_count: self.barge_in_count,
            open_approval_ids: self.open_approval_ids.iter().cloned().collect(),
            transcript_turns: self.transcript_turns.clone(),
            end_reason: self.end_reason.clone(),
            error_code: self.error_code.clone(),
            error_message: self.error_message.clone(),
            consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
        }
    }

    fn next_client_event_id(&mut self) -> String {
        self.client_event_seq = self.client_event_seq.saturating_add(1);
        format!("lv-evt-{}", self.client_event_seq)
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    pub(super) fn push_control(
        &mut self,
        actions: &mut Vec<LiveVoiceAction>,
        control: &LiveV2ControlKind,
    ) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        let event_id = self.next_client_event_id();
        if let Ok(raw_json) = build_live_v2_control_frame(&binding, &event_id, control) {
            actions.push(LiveVoiceAction::SendControlFrame { raw_json });
        }
    }

    pub(super) fn finish_transition(
        &mut self,
        previous_state: LiveVoiceState,
        accepted: bool,
        actions: Vec<LiveVoiceAction>,
    ) -> LiveVoiceTransitionResult {
        if accepted || !actions.is_empty() || previous_state != self.state {
            self.bump_revision();
        }
        LiveVoiceTransitionResult {
            schema_version: LIVE_VOICE_SCHEMA_VERSION,
            revision: self.revision,
            previous_state,
            state: self.state,
            accepted,
            mic_active: self.mic_active,
            muted: self.muted,
            audio_playback_active: self.audio_playback_active,
            active_turn_id: self.active_turn_id,
            actions,
        }
    }

    /// Processes a single event deterministically and returns the resulting transition + actions.
    pub fn apply(
        &mut self,
        event: LiveVoiceEvent,
    ) -> Result<LiveVoiceTransitionResult, LiveVoiceDomainError> {
        let previous = self.state;
        match event {
            LiveVoiceEvent::BeginConnect {
                target_ref,
                provider,
                voice,
                model,
            } => {
                if !matches!(
                    self.state,
                    LiveVoiceState::Idle | LiveVoiceState::Ended | LiveVoiceState::Failed
                ) {
                    return Err(LiveVoiceDomainError::invalid_transition(
                        self.state.as_str(),
                        "begin_connect",
                        "session must be idle, ended, or failed before connecting",
                    ));
                }
                if !is_valid_id(&target_ref) {
                    return Err(LiveVoiceDomainError::invalid_input(
                        "target_ref",
                        "targetRef must be non-empty and within 256 chars",
                    ));
                }
                self.reset_ephemeral_fields();
                self.target_ref = Some(target_ref);
                self.selected_provider = provider;
                self.selected_voice = voice.filter(|v| !v.trim().is_empty());
                self.selected_model = model.filter(|m| !m.trim().is_empty());
                self.state = LiveVoiceState::Connecting;
                Ok(self.finish_transition(previous, true, Vec::new()))
            }

            LiveVoiceEvent::SessionStarted { started } => {
                if self.state != LiveVoiceState::Connecting {
                    return Err(LiveVoiceDomainError::invalid_transition(
                        self.state.as_str(),
                        "session_started",
                        "session_started is only valid while connecting",
                    ));
                }
                if !is_valid_socket_id(&started.session_id) || !is_valid_id(&started.epoch) {
                    return Err(LiveVoiceDomainError::invalid_input(
                        "started",
                        "invalid sessionId or epoch in started envelope",
                    ));
                }
                let ws_path = format!("{LIVE_V2_WS_PATH_PREFIX}{}", started.session_id);
                self.binding = Some(LiveV2SessionBinding {
                    session_id: started.session_id,
                    epoch: started.epoch,
                    scope_revision: started.scope_revision,
                });
                self.can_type = started.accepted_features.can_type;
                self.last_seq = 0;
                self.needs_resync = false;
                self.resync_requested_from = None;
                Ok(self.finish_transition(
                    previous,
                    true,
                    vec![LiveVoiceAction::OpenTransport { ws_path }],
                ))
            }

            LiveVoiceEvent::MediaConnected => {
                if self.state != LiveVoiceState::Connecting || self.binding.is_none() {
                    return Err(LiveVoiceDomainError::invalid_transition(
                        self.state.as_str(),
                        "media_connected",
                        "media_connected requires a bound connecting session",
                    ));
                }
                self.state = LiveVoiceState::Listening;
                self.reconnect_attempt = 0;
                self.active_turn_id = self.active_turn_id.saturating_add(1);
                let mut actions = Vec::new();
                if !self.muted {
                    self.mic_active = true;
                    actions.push(LiveVoiceAction::StartMicrophone);
                } else {
                    self.mic_active = false;
                    actions.push(LiveVoiceAction::SetMicrophoneMuted { muted: true });
                }
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::IngestServerFrame { raw_json, now_ms } => {
                self.handle_server_frame(previous, &raw_json, now_ms)
            }

            LiveVoiceEvent::TriggerBargeIn {
                reason: _,
                expected_output_generation,
                expected_turn_id,
            } => Ok(self.handle_barge_in(previous, expected_output_generation, expected_turn_id)),

            LiveVoiceEvent::SettleInterrupted => {
                if self.state == LiveVoiceState::Interrupted {
                    self.state = if self.running_work_jobs.is_empty() {
                        LiveVoiceState::Listening
                    } else {
                        LiveVoiceState::Thinking
                    };
                    Ok(self.finish_transition(previous, true, Vec::new()))
                } else {
                    Ok(self.finish_transition(previous, false, Vec::new()))
                }
            }

            LiveVoiceEvent::SetMuted { muted } => {
                self.muted = muted;
                let mut actions = Vec::new();
                if self.state.is_live_audio() {
                    self.mic_active = !muted;
                    actions.push(LiveVoiceAction::SetMicrophoneMuted { muted });
                } else {
                    self.mic_active = false;
                }
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::TypedInput { text } => {
                if !self.state.is_live_audio() || !self.can_type || self.binding.is_none() {
                    return Ok(self.finish_transition(previous, false, Vec::new()));
                }
                let trimmed: String = text
                    .trim()
                    .chars()
                    .take(MAX_LIVE_V2_TYPED_INPUT_CHARS)
                    .collect();
                if trimmed.is_empty() {
                    return Ok(self.finish_transition(previous, false, Vec::new()));
                }
                let mut actions = Vec::new();
                self.push_control(
                    &mut actions,
                    &LiveV2ControlKind::TypedInput { text: trimmed },
                );
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::DecideApproval {
                request_id,
                approve,
            } => {
                if !self.open_approval_ids.remove(&request_id)
                    || !self.decided_approval_ids.insert(request_id.clone())
                {
                    return Ok(self.finish_transition(previous, false, Vec::new()));
                }
                let mut actions = Vec::new();
                self.push_control(
                    &mut actions,
                    &LiveV2ControlKind::Decide {
                        request_id,
                        approve,
                    },
                );
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::CancelJob { job_id } => {
                if !is_valid_id(&job_id) || self.binding.is_none() || !self.state.is_active() {
                    return Ok(self.finish_transition(previous, false, Vec::new()));
                }
                let mut actions = Vec::new();
                self.push_control(&mut actions, &LiveV2ControlKind::CancelJob { job_id });
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::AppBackgrounded => {
                Ok(self.teardown_for_lifecycle(previous, "app_backgrounded"))
            }

            LiveVoiceEvent::AppInactive => {
                Ok(self.teardown_for_lifecycle(previous, "app_inactive"))
            }

            LiveVoiceEvent::AudioSessionInterrupted => {
                Ok(self.teardown_for_lifecycle(previous, "audio_interrupted"))
            }

            LiveVoiceEvent::TransportDropped {
                recoverable,
                retry_after_ms,
                reason,
            } => Ok(self.handle_transport_dropped(previous, recoverable, retry_after_ms, reason)),

            LiveVoiceEvent::ReconnectSucceeded { started } => {
                if self.state != LiveVoiceState::Reconnecting {
                    return Err(LiveVoiceDomainError::invalid_transition(
                        self.state.as_str(),
                        "reconnect_succeeded",
                        "reconnect_succeeded is only valid while reconnecting",
                    ));
                }
                if !is_valid_socket_id(&started.session_id) || !is_valid_id(&started.epoch) {
                    return Err(LiveVoiceDomainError::invalid_input(
                        "started",
                        "invalid reconnect sessionId or epoch",
                    ));
                }
                let ws_path = format!("{LIVE_V2_WS_PATH_PREFIX}{}", started.session_id);
                self.binding = Some(LiveV2SessionBinding {
                    session_id: started.session_id,
                    epoch: started.epoch,
                    scope_revision: started.scope_revision,
                });
                self.can_type = started.accepted_features.can_type;
                self.last_seq = 0;
                self.needs_resync = false;
                self.resync_requested_from = None;
                self.cut_active = false;
                self.stopped_generation = None;
                self.active_output_generation = None;
                self.cut_generations.clear();
                self.open_approval_ids.clear();
                self.decided_approval_ids.clear();
                self.running_work_jobs.clear();
                self.work_revisions.clear();
                self.reconnect_attempt = 0;
                self.state = LiveVoiceState::Listening;
                let mut actions = vec![LiveVoiceAction::OpenTransport { ws_path }];
                if !self.muted {
                    self.mic_active = true;
                    actions.push(LiveVoiceAction::StartMicrophone);
                }
                Ok(self.finish_transition(previous, true, actions))
            }

            LiveVoiceEvent::AppendTranscript {
                turn_id,
                segment_id,
                role,
                text,
                is_final,
                now_ms,
            } => {
                if !is_valid_id(&turn_id) || !is_valid_id(&segment_id) {
                    return Err(LiveVoiceDomainError::invalid_input(
                        "turn_id",
                        "transcript turnId and segmentId must be non-empty",
                    ));
                }
                self.upsert_direct_transcript(turn_id, segment_id, role, text, is_final, now_ms);
                Ok(self.finish_transition(previous, true, Vec::new()))
            }

            LiveVoiceEvent::EndSession { reason } => {
                let reason_str = reason.unwrap_or_else(|| "user_end".to_owned());
                Ok(self.teardown_to_terminal(previous, LiveVoiceState::Ended, None, reason_str))
            }

            LiveVoiceEvent::FailSession { code, reason } => {
                Ok(self.teardown_to_terminal(previous, LiveVoiceState::Failed, Some(code), reason))
            }

            LiveVoiceEvent::Reset => {
                let mut actions = Vec::new();
                if self.state.is_active() || self.mic_active || self.audio_playback_active {
                    actions.extend(self.collect_teardown_actions("reset"));
                }
                self.reset_ephemeral_fields();
                self.state = LiveVoiceState::Idle;
                Ok(self.finish_transition(previous, true, actions))
            }
        }
    }

    fn reset_ephemeral_fields(&mut self) {
        self.binding = None;
        self.can_type = false;
        self.mic_active = false;
        self.muted = false;
        self.audio_playback_active = false;
        self.cut_active = false;
        self.active_output_generation = None;
        self.stopped_generation = None;
        self.cut_generations.clear();
        self.last_seq = 0;
        self.needs_resync = false;
        self.resync_requested_from = None;
        self.reconnect_attempt = 0;
        self.open_approval_ids.clear();
        self.decided_approval_ids.clear();
        self.running_work_jobs.clear();
        self.work_revisions.clear();
        self.transcript_turns.clear();
        self.end_reason = None;
        self.error_code = None;
        self.error_message = None;
    }

    fn collect_teardown_actions(&mut self, reason: &str) -> Vec<LiveVoiceAction> {
        let mut actions = Vec::new();
        if self.mic_active || self.state.is_active() {
            self.mic_active = false;
            actions.push(LiveVoiceAction::TeardownMicrophone {
                reason: reason.to_owned(),
            });
        }
        if self.audio_playback_active || self.state == LiveVoiceState::Speaking {
            self.audio_playback_active = false;
            actions.push(LiveVoiceAction::StopLocalAudio);
        }
        let open_ids: Vec<String> = self.open_approval_ids.iter().cloned().collect();
        self.open_approval_ids.clear();
        for request_id in open_ids {
            if self.decided_approval_ids.insert(request_id.clone()) {
                self.push_control(
                    &mut actions,
                    &LiveV2ControlKind::Decide {
                        request_id,
                        approve: false,
                    },
                );
            }
        }
        if self.binding.is_some() {
            self.push_control(&mut actions, &LiveV2ControlKind::Stop {});
            actions.push(LiveVoiceAction::CloseTransport);
        }
        actions
    }

    fn teardown_for_lifecycle(
        &mut self,
        previous: LiveVoiceState,
        reason: &str,
    ) -> LiveVoiceTransitionResult {
        // Fail-closed: always guarantee microphone is torn down and muted on background/inactive.
        self.muted = true;
        if self.state.is_active() {
            return self.teardown_to_terminal(
                previous,
                LiveVoiceState::Ended,
                None,
                reason.to_owned(),
            );
        }
        let mut actions = Vec::new();
        if self.mic_active {
            self.mic_active = false;
            actions.push(LiveVoiceAction::TeardownMicrophone {
                reason: reason.to_owned(),
            });
        }
        if self.audio_playback_active {
            self.audio_playback_active = false;
            actions.push(LiveVoiceAction::StopLocalAudio);
        }
        self.finish_transition(previous, !actions.is_empty(), actions)
    }

    pub(super) fn teardown_to_terminal(
        &mut self,
        previous: LiveVoiceState,
        terminal: LiveVoiceState,
        error_code: Option<String>,
        reason: String,
    ) -> LiveVoiceTransitionResult {
        let actions = self.collect_teardown_actions(&reason);
        self.state = terminal;
        self.mic_active = false;
        self.audio_playback_active = false;
        self.binding = None;
        self.can_type = false;
        self.active_output_generation = None;
        if terminal == LiveVoiceState::Failed {
            self.error_code = error_code.or_else(|| Some("failed".to_owned()));
            self.error_message = Some(reason);
        } else {
            self.end_reason = Some(reason);
        }
        self.finish_transition(previous, true, actions)
    }

    fn handle_barge_in(
        &mut self,
        previous: LiveVoiceState,
        expected_output_generation: Option<String>,
        expected_turn_id: Option<i64>,
    ) -> LiveVoiceTransitionResult {
        if !matches!(
            self.state,
            LiveVoiceState::Speaking | LiveVoiceState::Thinking | LiveVoiceState::Listening
        ) {
            return self.finish_transition(previous, false, Vec::new());
        }
        if let Some(expected_turn) = expected_turn_id
            && expected_turn < self.active_turn_id
        {
            return self.finish_transition(previous, false, Vec::new());
        }
        if let Some(expected_gen) = expected_output_generation.as_deref()
            && self.active_output_generation.as_deref() != Some(expected_gen)
        {
            return self.finish_transition(previous, false, Vec::new());
        }
        let current_gen = self
            .active_output_generation
            .clone()
            .filter(|g| !self.cut_generations.contains(g));
        if expected_output_generation.is_some() && current_gen.is_none() {
            return self.finish_transition(previous, false, Vec::new());
        }
        if self.state == LiveVoiceState::Listening && current_gen.is_none() {
            return self.finish_transition(previous, false, Vec::new());
        }
        self.cut_active = true;
        self.audio_playback_active = false;
        self.active_output_generation = None;
        self.barge_in_count = self.barge_in_count.saturating_add(1);
        self.active_turn_id = self.active_turn_id.saturating_add(1);
        self.state = LiveVoiceState::Interrupted;

        let mut actions = vec![LiveVoiceAction::CutLocalAudio {
            output_generation: current_gen.clone(),
        }];
        if let Some(gen_id) = current_gen {
            self.stopped_generation = Some(gen_id.clone());
            self.record_cut_generation(gen_id.clone());
            self.push_control(
                &mut actions,
                &LiveV2ControlKind::Interrupt {
                    output_generation: gen_id,
                },
            );
        }
        self.finish_transition(previous, true, actions)
    }

    pub(super) fn record_cut_generation(&mut self, gen_id: String) {
        if self.cut_generations.len() >= MAX_TRACKED_IDS && !self.cut_generations.contains(&gen_id)
        {
            self.cut_generations.clear();
            if let Some(stopped) = self.stopped_generation.clone() {
                self.cut_generations.insert(stopped);
            }
        }
        self.cut_generations.insert(gen_id);
    }

    fn handle_transport_dropped(
        &mut self,
        previous: LiveVoiceState,
        recoverable: bool,
        retry_after_ms: Option<i64>,
        reason: Option<String>,
    ) -> LiveVoiceTransitionResult {
        if !self.state.is_active() {
            return self.finish_transition(previous, false, Vec::new());
        }
        if recoverable
            && self.state != LiveVoiceState::Connecting
            && self.reconnect_attempt < self.max_reconnect_attempts
        {
            self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
            let exp_shift = (self.reconnect_attempt.saturating_sub(1)).clamp(0, 6) as u32;
            let default_delay = BASE_RECONNECT_DELAY_MS
                .saturating_mul(1_i64 << exp_shift)
                .min(MAX_RECONNECT_DELAY_MS);
            let delay_ms = retry_after_ms
                .filter(|ms| *ms > 0)
                .map(|ms| ms.min(MAX_RECONNECT_DELAY_MS))
                .unwrap_or(default_delay);
            let mut actions = Vec::new();
            if self.mic_active {
                self.mic_active = false;
                actions.push(LiveVoiceAction::TeardownMicrophone {
                    reason: "reconnecting".to_owned(),
                });
            }
            if self.audio_playback_active {
                self.audio_playback_active = false;
                actions.push(LiveVoiceAction::StopLocalAudio);
            }
            actions.push(LiveVoiceAction::CloseTransport);
            actions.push(LiveVoiceAction::ScheduleReconnect {
                attempt: self.reconnect_attempt,
                delay_ms,
            });
            self.state = LiveVoiceState::Reconnecting;
            return self.finish_transition(previous, true, actions);
        }
        let msg = reason.unwrap_or_else(|| "disconnected".to_owned());
        self.teardown_to_terminal(
            previous,
            LiveVoiceState::Failed,
            Some("disconnected".to_owned()),
            msg,
        )
    }
}
