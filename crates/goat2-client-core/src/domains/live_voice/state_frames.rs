//! Live v2 server frame, snapshot, phase, work, and transcript handlers for `LiveVoiceSession`.

use super::LiveVoiceDomainError;
use super::protocol::{
    LiveV2Caption, LiveV2CaptionOp, LiveV2Code, LiveV2ControlKind, LiveV2InputPhase,
    LiveV2OutputPhase, LiveV2Payload, LiveV2Phase, LiveV2Role, LiveV2ServerFrame, LiveV2Snapshot,
    LiveV2Work, LiveV2WorkState, live_v2_error_cause, parse_live_v2_server_frame,
};
use super::state::{LiveVoiceSession, MAX_TRACKED_IDS};
use super::state_types::{
    LiveVoiceAction, LiveVoiceState, LiveVoiceTranscriptTurn, LiveVoiceTransitionResult,
    MAX_TRANSCRIPT_TURNS,
};

impl LiveVoiceSession {
    fn advance_scope_revision(&mut self, scope_revision: i64) {
        if let Some(ref mut current_binding) = self.binding {
            current_binding.scope_revision = current_binding.scope_revision.max(scope_revision);
        }
    }

    pub(super) fn handle_server_frame(
        &mut self,
        previous: LiveVoiceState,
        raw_json: &str,
        now_ms: i64,
    ) -> Result<LiveVoiceTransitionResult, LiveVoiceDomainError> {
        let Some(binding) = self.binding.clone() else {
            return Err(LiveVoiceDomainError::invalid_transition(
                self.state.as_str(),
                "ingest_server_frame",
                "no active Live v2 session binding",
            ));
        };
        let frame: LiveV2ServerFrame = parse_live_v2_server_frame(raw_json, &binding)?;
        if frame.scope_revision < binding.scope_revision {
            return Ok(self.finish_transition(previous, false, Vec::new()));
        }

        // Host Closed and non-recoverable Error always terminate immediately even across a gap.
        match &frame.payload {
            LiveV2Payload::Closed(status) => {
                self.advance_scope_revision(frame.scope_revision);
                if status.code == LiveV2Code::UserEnd {
                    return Ok(self.teardown_to_terminal(
                        previous,
                        LiveVoiceState::Ended,
                        None,
                        "user_end".to_owned(),
                    ));
                }
                let cause = live_v2_error_cause(status.code).unwrap_or("disconnected");
                return Ok(self.teardown_to_terminal(
                    previous,
                    LiveVoiceState::Failed,
                    Some(cause.to_owned()),
                    format!("host closed live session ({cause})"),
                ));
            }
            LiveV2Payload::Error(status) if !status.recoverable => {
                self.advance_scope_revision(frame.scope_revision);
                let cause = live_v2_error_cause(status.code).unwrap_or("start_failed");
                return Ok(self.teardown_to_terminal(
                    previous,
                    LiveVoiceState::Failed,
                    Some(cause.to_owned()),
                    format!("unrecoverable live session error ({cause})"),
                ));
            }
            _ => {}
        }

        let mut actions = Vec::new();
        if let LiveV2Payload::Snapshot(snapshot) = frame.payload {
            let recovering = self.needs_resync || self.last_seq == 0;
            // Never rewind last_seq backwards; equality is accepted only while recovering.
            if snapshot.through_seq < self.last_seq
                || (snapshot.through_seq == self.last_seq && !recovering)
            {
                return Ok(self.finish_transition(previous, false, Vec::new()));
            }
            self.advance_scope_revision(frame.scope_revision);
            self.apply_snapshot(snapshot, now_ms, &mut actions);
            return Ok(self.finish_transition(previous, true, actions));
        }

        if frame.seq <= self.last_seq {
            return Ok(self.finish_transition(previous, false, Vec::new()));
        }
        // Detect any sequence gap, including an initial gap when last_seq == 0 and frame.seq > 1.
        if frame.seq > self.last_seq.saturating_add(1) {
            self.needs_resync = true;
            if self.resync_requested_from != Some(self.last_seq) {
                self.resync_requested_from = Some(self.last_seq);
                let after_seq = self.last_seq;
                self.push_control(&mut actions, &LiveV2ControlKind::Resync { after_seq });
            }
            return Ok(self.finish_transition(previous, false, actions));
        }
        if self.needs_resync {
            return Ok(self.finish_transition(previous, false, Vec::new()));
        }
        self.last_seq = frame.seq;
        self.advance_scope_revision(frame.scope_revision);

        match frame.payload {
            LiveV2Payload::Caption(caption) => {
                self.apply_caption(caption, now_ms);
            }
            LiveV2Payload::Phase(phase) => {
                self.apply_phase(phase, &mut actions);
            }
            LiveV2Payload::Work(work) => {
                self.apply_work(work);
            }
            LiveV2Payload::Error(_) | LiveV2Payload::Closed(_) | LiveV2Payload::Snapshot(_) => {}
        }
        Ok(self.finish_transition(previous, true, actions))
    }

    fn apply_snapshot(
        &mut self,
        snapshot: LiveV2Snapshot,
        now_ms: i64,
        actions: &mut Vec<LiveVoiceAction>,
    ) {
        self.last_seq = snapshot.through_seq;
        self.needs_resync = false;
        self.resync_requested_from = None;
        self.open_approval_ids.clear();
        self.running_work_jobs.clear();
        self.work_revisions.clear();
        for generation in &snapshot.generations {
            if generation.cut {
                self.record_cut_generation(generation.output_generation.clone());
            }
        }

        // Snapshot segments carry complete accumulated text; sort by first_seq and replace
        // turns cleanly so active segments never duplicate prefixes or retain discarded turns.
        let mut segments: Vec<_> = snapshot
            .recent_finals
            .into_iter()
            .chain(snapshot.active_segments)
            .collect();
        segments.sort_by_key(|seg| seg.first_seq);
        self.transcript_turns.clear();
        for seg in segments {
            self.insert_snapshot_caption(seg.caption, now_ms);
        }

        for job in snapshot.jobs {
            self.apply_work(job);
        }
        match snapshot.generations.last() {
            Some(last_gen) if !last_gen.cut => {
                self.handle_playing_generation(Some(&last_gen.output_generation), actions);
            }
            _ => {
                self.active_output_generation = None;
                self.audio_playback_active = false;
            }
        }
    }

    fn insert_snapshot_caption(&mut self, caption: LiveV2Caption, now_ms: i64) {
        if caption.op == LiveV2CaptionOp::Discard {
            return;
        }
        let gen_already_cut = caption
            .output_generation
            .as_deref()
            .is_some_and(|g| self.cut_generations.contains(g));
        let mut text = caption.text.unwrap_or_default();
        if caption.op == LiveV2CaptionOp::Interrupt
            && let Some(heard_chars) = caption.heard_chars
            && heard_chars >= 0
        {
            text = text.chars().take(heard_chars as usize).collect();
        }
        let interrupted = caption.op == LiveV2CaptionOp::Interrupt || gen_already_cut;
        let finalized = match caption.op {
            LiveV2CaptionOp::Final => !gen_already_cut,
            LiveV2CaptionOp::Interrupt => true,
            _ => false,
        };
        let turn = LiveVoiceTranscriptTurn {
            turn_id: caption.turn_id,
            segment_id: caption.segment_id,
            utterance_id: caption.utterance_id,
            role: caption.role,
            text,
            rev: caption.rev,
            output_generation: caption.output_generation,
            finalized,
            interrupted,
            updated_at_ms: now_ms,
        };
        if let Some(existing) = self
            .transcript_turns
            .iter_mut()
            .find(|t| t.turn_id == turn.turn_id && t.segment_id == turn.segment_id)
        {
            *existing = turn;
        } else {
            self.push_transcript_turn(turn);
        }
    }

    fn handle_playing_generation(
        &mut self,
        next_gen: Option<&str>,
        actions: &mut Vec<LiveVoiceAction>,
    ) {
        if let Some(gen_id) = next_gen {
            if self.cut_generations.contains(gen_id)
                || self.stopped_generation.as_deref() == Some(gen_id)
            {
                return;
            }
            if self.cut_active {
                self.cut_active = false;
                actions.push(LiveVoiceAction::LiftAudioCut {
                    output_generation: gen_id.to_owned(),
                });
            }
            self.active_output_generation = Some(gen_id.to_owned());
        }
    }

    fn apply_phase(&mut self, phase: LiveV2Phase, actions: &mut Vec<LiveVoiceAction>) {
        if !self.state.is_live_audio() {
            return;
        }
        match phase.output {
            LiveV2OutputPhase::Playing => {
                match phase.output_generation.as_deref() {
                    Some(gen_id) => {
                        if self.cut_generations.contains(gen_id)
                            || self.stopped_generation.as_deref() == Some(gen_id)
                        {
                            return;
                        }
                        self.handle_playing_generation(Some(gen_id), actions);
                    }
                    None if self.cut_active => {
                        // A user cut stays active until a strictly new outputGeneration plays.
                        return;
                    }
                    None => {}
                }
                self.audio_playback_active = true;
                self.state = LiveVoiceState::Speaking;
            }
            LiveV2OutputPhase::Cut => {
                self.audio_playback_active = false;
                let cut_gen = phase
                    .output_generation
                    .or_else(|| self.active_output_generation.clone());
                self.active_output_generation = None;
                if let Some(ref gen_id) = cut_gen {
                    self.stopped_generation = Some(gen_id.clone());
                    self.record_cut_generation(gen_id.clone());
                }
                // Mark matching open assistant segments interrupted immediately.
                for turn in &mut self.transcript_turns {
                    if turn.role == LiveV2Role::Assistant
                        && !turn.finalized
                        && (turn.turn_id == phase.turn_id
                            || (cut_gen.is_some() && turn.output_generation == cut_gen))
                    {
                        turn.interrupted = true;
                        turn.finalized = true;
                    }
                }
                actions.push(LiveVoiceAction::CutLocalAudio {
                    output_generation: cut_gen,
                });
                self.state = LiveVoiceState::Interrupted;
            }
            LiveV2OutputPhase::Thinking => {
                self.audio_playback_active = false;
                self.active_output_generation = None;
                self.state = LiveVoiceState::Thinking;
            }
            LiveV2OutputPhase::Idle => {
                self.audio_playback_active = false;
                self.active_output_generation = None;
                self.state = match phase.input {
                    LiveV2InputPhase::Speech
                    | LiveV2InputPhase::Listening
                    | LiveV2InputPhase::Muted => {
                        if self.running_work_jobs.is_empty() {
                            LiveVoiceState::Listening
                        } else {
                            LiveVoiceState::Thinking
                        }
                    }
                };
            }
        }
    }

    fn apply_work(&mut self, work: LiveV2Work) {
        if let Some(&prev_rev) = self.work_revisions.get(&work.job_id)
            && work.revision < prev_rev
        {
            return;
        }
        if self.work_revisions.len() >= MAX_TRACKED_IDS
            && !self.work_revisions.contains_key(&work.job_id)
        {
            self.work_revisions.clear();
        }
        self.work_revisions
            .insert(work.job_id.clone(), work.revision);

        if work.state == LiveV2WorkState::Running {
            if self.running_work_jobs.len() < MAX_TRACKED_IDS {
                self.running_work_jobs.insert(work.job_id.clone());
            }
        } else {
            self.running_work_jobs.remove(&work.job_id);
        }
        if let Some(req_id) = work.request_id {
            if work.state == LiveV2WorkState::NeedsConfirmation
                && !self.decided_approval_ids.contains(&req_id)
            {
                if self.open_approval_ids.len() < MAX_TRACKED_IDS {
                    self.open_approval_ids.insert(req_id);
                }
            } else {
                self.open_approval_ids.remove(&req_id);
            }
        }
    }

    fn apply_caption(&mut self, caption: LiveV2Caption, now_ms: i64) {
        if caption.op == LiveV2CaptionOp::Discard {
            self.transcript_turns
                .retain(|t| !(t.turn_id == caption.turn_id && t.segment_id == caption.segment_id));
            return;
        }
        let gen_already_cut = caption
            .output_generation
            .as_deref()
            .is_some_and(|g| self.cut_generations.contains(g));

        if let Some(existing) = self
            .transcript_turns
            .iter_mut()
            .find(|t| t.turn_id == caption.turn_id && t.segment_id == caption.segment_id)
        {
            if caption.rev <= existing.rev {
                return;
            }
            if (gen_already_cut || existing.interrupted) && caption.op != LiveV2CaptionOp::Interrupt
            {
                return;
            }
            existing.rev = caption.rev;
            existing.updated_at_ms = now_ms;
            if let Some(gen_id) = caption.output_generation {
                existing.output_generation = Some(gen_id);
            }
            match caption.op {
                LiveV2CaptionOp::Append => {
                    if let Some(delta) = caption.text {
                        existing.text.push_str(&delta);
                    }
                }
                LiveV2CaptionOp::Replace => {
                    if let Some(full) = caption.text {
                        existing.text = full;
                    }
                }
                LiveV2CaptionOp::Final => {
                    if let Some(full) = caption.text {
                        existing.text = full;
                    }
                    existing.finalized = true;
                }
                LiveV2CaptionOp::Interrupt => {
                    if let Some(full) = caption.text {
                        existing.text = full;
                    }
                    if let Some(heard_chars) = caption.heard_chars
                        && heard_chars >= 0
                    {
                        existing.text = existing.text.chars().take(heard_chars as usize).collect();
                    }
                    existing.interrupted = true;
                    existing.finalized = true;
                }
                LiveV2CaptionOp::Discard => {}
            }
            return;
        }

        // Delayed non-interrupt captions for an already-cut generation must not resurrect turns.
        if gen_already_cut && caption.op != LiveV2CaptionOp::Interrupt {
            return;
        }
        let mut text = caption.text.unwrap_or_default();
        if caption.op == LiveV2CaptionOp::Interrupt
            && let Some(heard_chars) = caption.heard_chars
            && heard_chars >= 0
        {
            text = text.chars().take(heard_chars as usize).collect();
        }
        let interrupted = caption.op == LiveV2CaptionOp::Interrupt;
        let finalized = matches!(
            caption.op,
            LiveV2CaptionOp::Final | LiveV2CaptionOp::Interrupt
        );
        self.push_transcript_turn(LiveVoiceTranscriptTurn {
            turn_id: caption.turn_id,
            segment_id: caption.segment_id,
            utterance_id: caption.utterance_id,
            role: caption.role,
            text,
            rev: caption.rev,
            output_generation: caption.output_generation,
            finalized,
            interrupted,
            updated_at_ms: now_ms,
        });
    }

    pub(super) fn upsert_direct_transcript(
        &mut self,
        turn_id: String,
        segment_id: String,
        role: LiveV2Role,
        text: String,
        is_final: bool,
        now_ms: i64,
    ) {
        if let Some(existing) = self
            .transcript_turns
            .iter_mut()
            .find(|t| t.turn_id == turn_id && t.segment_id == segment_id)
        {
            if is_final {
                existing.text = text;
                existing.finalized = true;
            } else {
                existing.text.push_str(&text);
            }
            existing.rev = existing.rev.saturating_add(1);
            existing.updated_at_ms = now_ms;
            return;
        }
        self.push_transcript_turn(LiveVoiceTranscriptTurn {
            turn_id: turn_id.clone(),
            segment_id: segment_id.clone(),
            utterance_id: format!("{turn_id}:{segment_id}"),
            role,
            text,
            rev: 1,
            output_generation: None,
            finalized: is_final,
            interrupted: false,
            updated_at_ms: now_ms,
        });
    }

    fn push_transcript_turn(&mut self, turn: LiveVoiceTranscriptTurn) {
        if self.transcript_turns.len() >= MAX_TRANSCRIPT_TURNS {
            self.transcript_turns.remove(0);
        }
        self.transcript_turns.push(turn);
    }
}
