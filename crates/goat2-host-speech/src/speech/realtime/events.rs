//! Single writer for an epoch. Subscription and snapshotting borrow the same
//! recorder, so no publication can slip between those two operations.
use std::collections::HashSet;

use goat2_contracts::{
    LiveV2Caption, LiveV2Code, LiveV2Id, LiveV2InputPhase, LiveV2Notice, LiveV2Op, LiveV2Payload,
    LiveV2Phase, LiveV2Playback, LiveV2Role, LiveV2Segment, LiveV2ServerFrame, LiveV2Snapshot,
    LiveV2Status, LiveV2Text, LiveV2Work,
};
use tokio::sync::broadcast;

use super::playout::{Playout, Source};

const QUEUE: usize = 64;
const TEXT_BYTES: usize = 8192;
const MAX_KEYS: usize = 4096;
const MAX_ACTIVE: usize = 16;
const MAX_FINALS: usize = 64;
// Account for encoded strings (including escaping). Two segment windows
// and two card windows leave 24 KiB for envelope, delimiters and 64 short
// host-generated generation/turn pairs under LIVE_V2_SERVER_MAX_BYTES.
const SEGMENT_WINDOW: usize = 64 * 1024;
const CARD_WINDOW: usize = 52 * 1024;
const MAX_CARDS: usize = 64;

fn host_id(prefix: &str, seq: u32) -> LiveV2Id {
    let Some(id) = LiveV2Id::new(format!("{prefix}{seq}")) else {
        unreachable!("single ASCII tag and a decimal u32 fit a Live identifier")
    };
    id
}

fn provider_id(value: &str) -> Result<LiveV2Id, LiveV2Code> {
    if value.len() > 4 * 256 {
        return Err(LiveV2Code::Limit);
    }
    LiveV2Id::new(value).ok_or(LiveV2Code::InvalidFrame)
}

fn encoded_len(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(SEGMENT_WINDOW + 1, |bytes| bytes.len())
}

fn retain_card<T: serde::Serialize>(cards: &mut Vec<T>, card: T) {
    cards.push(card);
    while cards.len() > MAX_CARDS || encoded_len(cards) > CARD_WINDOW {
        cards.remove(0);
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    role: LiveV2Role,
    item: Option<LiveV2Id>,
    response: Option<LiveV2Id>,
}

impl Key {
    fn flat(&self) -> bool {
        self.item.is_none() && self.response.is_none()
    }
}

struct Part {
    key: Key,
    segment: LiveV2Segment,
    bytes: usize,
}

impl Part {
    fn open(&self) -> bool {
        matches!(
            self.segment.caption.op,
            LiveV2Op::Append | LiveV2Op::Replace
        )
    }
}

pub(super) struct Recorder {
    session: LiveV2Id,
    epoch: LiveV2Id,
    revision: u32,
    seq: u32,
    tx: broadcast::Sender<LiveV2ServerFrame>,
    closed: Option<LiveV2Status>,
    input: LiveV2InputPhase,
    turn: LiveV2Id,
    reserved_turn: bool,
    output: Playout,
    parts: Vec<Part>,
    seen: HashSet<Key>,
    jobs: Vec<LiveV2Work>,
    notices: Vec<LiveV2Notice>,
}

impl Recorder {
    pub(super) fn new(session: LiveV2Id, epoch: LiveV2Id) -> Self {
        Self {
            session,
            epoch,
            revision: 1,
            seq: 0,
            tx: broadcast::channel(QUEUE).0,
            closed: None,
            input: LiveV2InputPhase::Listening,
            turn: host_id("t", 0),
            reserved_turn: false,
            output: Playout::default(),
            parts: Vec::new(),
            seen: HashSet::new(),
            jobs: Vec::new(),
            notices: Vec::new(),
        }
    }

    pub(super) fn subscribe(&self) -> (broadcast::Receiver<LiveV2ServerFrame>, LiveV2ServerFrame) {
        (self.tx.subscribe(), self.snapshot())
    }

    pub(super) fn stale_frame(&self, revision: u32) -> bool {
        self.closed.is_some() || revision != self.revision
    }

    fn frame(&self, payload: LiveV2Payload) -> LiveV2ServerFrame {
        LiveV2ServerFrame {
            v: 2,
            session_id: self.session.clone(),
            epoch: self.epoch.clone(),
            seq: self.seq,
            scope_revision: self.revision,
            payload,
        }
    }

    pub(super) fn snapshot(&self) -> LiveV2ServerFrame {
        if let Some(status) = &self.closed {
            return self.frame(LiveV2Payload::Closed(status.clone()));
        }
        let mut snapshot = LiveV2Snapshot {
            through_seq: self.seq,
            active_segments: Vec::new(),
            recent_finals: Vec::new(),
            generations: self.output.generations(),
            jobs: self.jobs.clone(),
            notices: self.notices.clone(),
        };
        for part in &self.parts {
            if part.open() {
                snapshot.active_segments.push(part.segment.clone());
            } else {
                snapshot.recent_finals.push(part.segment.clone());
            }
        }
        self.frame(LiveV2Payload::Snapshot(snapshot))
    }

    // None publishes the whole new state. A passive snapshot never consumes seq.
    fn publish(&mut self, payload: Option<LiveV2Payload>) {
        if self.closed.is_some() {
            return;
        }
        self.seq += 1;
        if let Some(LiveV2Payload::Closed(status)) = &payload {
            self.closed = Some(status.clone());
        } else if self.seq == u32::MAX {
            self.closed = Some(status(LiveV2Code::Limit, false));
        }
        let frame = match payload {
            Some(payload) if self.closed.is_none() => self.frame(payload),
            _ => self.snapshot(),
        };
        // Recording starts before the first receiver attaches.
        let _ = self.tx.send(frame);
    }

    pub(super) fn change_scope(&mut self, revision: u32) {
        if self.closed.is_some() || revision <= self.revision {
            return;
        }
        self.revision = revision;
        self.jobs.clear();
        self.notices.clear();
        self.turn = host_id("t", self.seq + 1);
        self.reserved_turn = false;
        self.publish(None);
    }

    pub(super) fn work(&mut self, work: LiveV2Work) {
        if self.closed.is_some()
            || self
                .jobs
                .iter()
                .any(|job| job.job_id == work.job_id && job.revision >= work.revision)
        {
            return;
        }
        // These two collections are the only unbounded fields in a work card.
        if work.links.len() > MAX_CARDS
            || work.actions.len() > MAX_CARDS
            || encoded_len(&work) + 2 > CARD_WINDOW
        {
            self.error(LiveV2Code::Limit);
            return;
        }
        self.jobs.retain(|job| job.job_id != work.job_id);
        retain_card(&mut self.jobs, work.clone());
        self.publish(Some(LiveV2Payload::Work(work)));
    }

    pub(super) fn notice(&mut self, notice: LiveV2Notice) {
        if self.closed.is_some() || self.notices.iter().any(|n| n.notice_id == notice.notice_id) {
            return;
        }
        retain_card(&mut self.notices, notice);
        self.publish(None);
    }

    pub(super) fn error(&mut self, code: LiveV2Code) {
        self.publish(Some(LiveV2Payload::Error(status(code, true))));
    }

    pub(super) fn close(&mut self, code: LiveV2Code) {
        self.publish(Some(LiveV2Payload::Closed(status(code, false))));
    }

    pub(super) fn current_generation(&self) -> Option<LiveV2Id> {
        if self.closed.is_some() {
            return None;
        }
        self.output.current().map(|g| g.output_generation.clone())
    }

    fn phase(&mut self) {
        let (output_generation, output) = self.output.phase();
        self.publish(Some(LiveV2Payload::Phase(LiveV2Phase {
            turn_id: self.turn.clone(),
            output_generation,
            input: self.input,
            output,
            reason: None,
        })));
    }

    pub(super) fn speech(&mut self, active: bool) {
        let input = if active {
            LiveV2InputPhase::Speech
        } else {
            LiveV2InputPhase::Listening
        };
        if self.closed.is_some() || input == self.input {
            return;
        }
        if active {
            self.turn = host_id("t", self.seq + 1);
            self.reserved_turn = true;
        }
        self.input = input;
        self.phase();
    }

    pub(super) fn end_output(&mut self) {
        self.output.end();
        self.phase();
    }

    pub(super) fn playback(&mut self, feedback: LiveV2Playback) {
        self.output.playback(feedback);
    }

    fn accept(&mut self, source: Source, op: Option<LiveV2Op>) -> Option<LiveV2Id> {
        if self.closed.is_some() {
            return None;
        }
        match self
            .output
            .accept(source, op, &self.turn, host_id("g", self.seq + 1))
        {
            Ok(Some(started)) => {
                if started {
                    self.phase();
                }
                self.current_generation()
            }
            Ok(None) => None,
            Err(code) => {
                self.error(code);
                None
            }
        }
    }

    pub(super) fn audio(&mut self, response: &str) -> Option<LiveV2Id> {
        match provider_id(response) {
            Ok(id) => self.accept(Source::Response(id), None),
            Err(code) => {
                self.error(code);
                None
            }
        }
    }

    // WebRTC VAD alone is not evidence that a completed reply was cut.
    // An explicit device cut can still address the queued generation.
    pub(super) fn interrupt_streaming(&mut self) {
        if self.output.phase().1 == goat2_contracts::LiveV2OutputPhase::Playing {
            self.interrupt(None);
        }
    }

    pub(super) fn interrupt(&mut self, expected: Option<&LiveV2Id>) -> bool {
        if self.closed.is_some() {
            return false;
        }
        let Some((generation, heard_ms)) = self.output.cut(expected) else {
            return false;
        };
        self.phase();
        let mut cuts = Vec::new();
        for part in &mut self.parts {
            let c = &mut part.segment.caption;
            if c.output_generation.as_ref() != Some(&generation) {
                continue;
            }
            // The client may still be holding an unfinished word. Without
            // display acknowledgements only the stable prefix is certain.
            if c.op != LiveV2Op::Final
                && let Some(text) = &c.text
            {
                c.text = LiveV2Text::new(stable_prefix(text.as_str()));
            }
            c.rev += 1;
            c.op = LiveV2Op::Interrupt;
            c.heard_ms = heard_ms;
            // Playback reports carry no word offsets. Never infer heardChars.
            cuts.push(c.clone());
            part.bytes = encoded_len(&part.segment);
        }
        self.trim();
        for cut in cuts {
            self.publish(Some(LiveV2Payload::Caption(cut)));
        }
        true
    }

    pub(super) fn caption(
        &mut self,
        role: LiveV2Role,
        item: Option<&str>,
        response: Option<&str>,
        op: LiveV2Op,
        text: &str,
        echo: Option<LiveV2Id>,
    ) {
        if self.closed.is_some() || (op == LiveV2Op::Append && text.is_empty()) {
            return;
        }
        let item = item.map(provider_id).transpose();
        let response = response.map(provider_id).transpose();
        let key = match (item, response) {
            (Ok(item), Ok(response)) => Key {
                role,
                item,
                response,
            },
            (Err(code), _) | (_, Err(code)) => return self.error(code),
        };
        let index = self
            .parts
            .iter()
            .position(|p| p.key == key && (!key.flat() || p.open()));
        let prior = index.map(|i| &self.parts[i].segment.caption);
        if op == LiveV2Op::Interrupt {
            if role == LiveV2Role::Assistant
                && let Some(generation) = prior.and_then(|c| c.output_generation.clone())
            {
                self.interrupt(Some(&generation));
            }
            return;
        }
        if let Some(c) = prior {
            if c.op == LiveV2Op::Interrupt || (c.op == LiveV2Op::Final && op != LiveV2Op::Final) {
                return;
            }
        } else if !key.flat() {
            if self.seen.contains(&key) {
                return;
            }
            if self.seen.len() == MAX_KEYS {
                return self.error(LiveV2Code::Limit);
            }
        }
        // SpeechStart reserves an ordered, keyed slot. An empty replacement
        // would tombstone it in the client before its transcription arrives.
        let op = if prior.is_none()
            && role == LiveV2Role::User
            && key.item.is_some()
            && self.input == LiveV2InputPhase::Speech
            && op == LiveV2Op::Replace
            && text.is_empty()
            && echo.is_some()
        {
            LiveV2Op::Append
        } else {
            op
        };
        let segment = if let Some(i) = index {
            let segment = self.parts[i].segment.clone();
            // A late final may finish an earlier part, but cannot switch
            // playout back to that response.
            if role == LiveV2Role::Assistant
                && (op != LiveV2Op::Final || key.flat())
                && segment.caption.output_generation != self.current_generation()
            {
                return;
            }
            segment
        } else {
            let Some(segment) = self.begin(&key, op, text) else {
                return;
            };
            segment
        };
        self.update(key, index, segment, op, text, echo);
    }

    fn update(
        &mut self,
        key: Key,
        index: Option<usize>,
        mut segment: LiveV2Segment,
        op: LiveV2Op,
        text: &str,
        echo: Option<LiveV2Id>,
    ) {
        let c = &mut segment.caption;
        let before = c.text.as_ref().map_or("", LiveV2Text::as_str);
        let text = if key.flat() && op == LiveV2Op::Final {
            self.flat_suffix(c, before, text)
        } else {
            text
        };
        let (op, full, delta) = fold(before, op, text);
        if c.op == LiveV2Op::Final && before == full && echo.is_none() {
            return;
        }
        // WebRTC has no separate turn-complete control. Only finish after
        // the last open part. Gemini supplies an explicit turn boundary.
        let finish_output = key.role == LiveV2Role::Assistant
            && (key.response.is_none() || echo.is_some())
            && matches!(op, LiveV2Op::Final | LiveV2Op::Discard)
            && !self.parts.iter().any(|part| {
                part.open()
                    && part.key != key
                    && part.segment.caption.output_generation == c.output_generation
            })
            && c.op != LiveV2Op::Final
            && c.output_generation == self.current_generation();
        c.op = op;
        c.rev += 1;
        c.text = LiveV2Text::new(full);
        if echo.is_some() {
            c.client_event_id = echo;
        }
        let mut event = c.clone();
        if let Some(delta) = delta {
            event.text = LiveV2Text::new(delta);
        }
        if let Some(i) = index {
            self.parts.remove(i);
        }
        if !key.flat() {
            self.seen.insert(key.clone());
        }
        if op != LiveV2Op::Discard {
            let bytes = encoded_len(&segment);
            let at = index.unwrap_or(self.parts.len());
            self.parts.insert(
                at,
                Part {
                    key,
                    segment,
                    bytes,
                },
            );
        }
        self.publish(Some(LiveV2Payload::Caption(event)));
        if finish_output {
            self.end_output();
        }
        self.trim();
    }

    fn begin(&mut self, key: &Key, op: LiveV2Op, text: &str) -> Option<LiveV2Segment> {
        let empty = op == LiveV2Op::Discard || (op != LiveV2Op::Append && text.trim().is_empty());
        if empty {
            if key.role == LiveV2Role::Assistant
                && key.flat()
                && matches!(op, LiveV2Op::Final | LiveV2Op::Discard)
            {
                self.output.finish_flat();
            }
            return None;
        }
        // A VAD reservation belongs to exactly one segment. Providers without
        // VAD start the turn here. Updates and late finals bypass begin().
        if key.role == LiveV2Role::User && !std::mem::take(&mut self.reserved_turn) {
            self.turn = host_id("t", self.seq + 1);
        }
        let mut turn_id = self.turn.clone();
        let output_generation = if key.role == LiveV2Role::Assistant {
            let source = Source::new(key.item.as_ref(), key.response.as_ref());
            let generation = self.accept(source, Some(op))?;
            turn_id = self.output.current()?.turn_id.clone();
            Some(generation)
        } else {
            None
        };
        let first_seq = self.seq + 1;
        let segment_id = host_id("s", first_seq);
        let utterance_id = output_generation
            .clone()
            .unwrap_or_else(|| segment_id.clone());
        Some(LiveV2Segment {
            first_seq,
            caption: LiveV2Caption {
                turn_id,
                output_generation,
                role: key.role,
                segment_id,
                utterance_id,
                rev: 0,
                op: LiveV2Op::Append,
                text: None,
                reason: None,
                heard_ms: None,
                heard_chars: None,
                client_event_id: None,
            },
        })
    }

    // Codex can return the entire sealed prefix followed by the current
    // partial. Require evidence of the suffix to preserve repeated phrases.
    fn flat_suffix<'a>(&self, c: &LiveV2Caption, before: &str, text: &'a str) -> &'a str {
        if before.is_empty() || text.starts_with(before) {
            return text;
        }
        // Each user segment owns its turn even when Codex coalesces
        // consecutive user finals. Never cross an intervening reply.
        let start = if c.role == LiveV2Role::User {
            self.parts
                .iter()
                .rposition(|p| p.key.role != c.role || !p.key.flat())
                .map_or(0, |i| i + 1)
        } else {
            0
        };
        let mut suffix = text;
        for part in &self.parts[start..] {
            let other = &part.segment.caption;
            if part.key.flat()
                && other.role == c.role
                && (other.turn_id == c.turn_id || c.role == LiveV2Role::User)
                && other.op == LiveV2Op::Final
            {
                let Some(rest) =
                    suffix.strip_prefix(other.text.as_ref().map_or("", LiveV2Text::as_str))
                else {
                    return text;
                };
                suffix = rest;
            }
        }
        if suffix.starts_with(before) {
            suffix
        } else {
            text
        }
    }

    fn trim(&mut self) {
        for (open, limit) in [(false, MAX_FINALS), (true, MAX_ACTIVE)] {
            let parts = self.parts.iter().filter(|p| p.open() == open);
            let mut count = parts.clone().count();
            let mut bytes: usize = parts.map(|p| p.bytes + 1).sum();
            while count > limit || bytes > SEGMENT_WINDOW {
                let Some(index) = self.parts.iter().position(|p| p.open() == open) else {
                    break;
                };
                let removed = self.parts.remove(index);
                count -= 1;
                bytes -= removed.bytes + 1;
                if open {
                    let mut c = removed.segment.caption;
                    c.op = LiveV2Op::Discard;
                    c.rev += 1;
                    c.text = None;
                    c.reason = LiveV2Id::new("limit");
                    self.publish(Some(LiveV2Payload::Caption(c)));
                }
            }
        }
    }
}

// Keep this boundary in step with liveTranscript/normalize.ts unitEnd.
fn stable_prefix(text: &str) -> &str {
    for (i, ch) in text.char_indices().rev() {
        let end = i + ch.len_utf8();
        let next = text[end..].chars().next();
        if ch.is_whitespace()
            || ",!?…;:%)}]”’»".contains(ch)
            || (ch == '.' && !next.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
        {
            return &text[..end];
        }
    }
    ""
}

fn status(code: LiveV2Code, recoverable: bool) -> LiveV2Status {
    LiveV2Status {
        code,
        recoverable,
        retry_after_ms: None,
    }
}

fn fold<'a>(before: &str, op: LiveV2Op, text: &'a str) -> (LiveV2Op, String, Option<&'a str>) {
    use LiveV2Op::*;
    let mut full = String::new();
    let mut source = text;
    if op == Append {
        full.push_str(before);
    } else if op == Final && text.trim().is_empty() {
        source = before;
    }
    let mut mode = op;
    if source.len() > TEXT_BYTES - full.len() {
        // Emit a replacement at overflow so live and restored text agree.
        const OMITTED: &str = "…";
        let cap = TEXT_BYTES - OMITTED.len();
        full.truncate(full.floor_char_boundary(cap));
        full.push_str(&source[..source.floor_char_boundary(cap - full.len())]);
        full.push_str(OMITTED);
        if op == Append {
            mode = Replace;
        }
    } else {
        full.push_str(source);
    }
    if mode != Append && full.trim().is_empty() {
        mode = Discard;
    }
    (mode, full, (mode == Append).then_some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        LIVE_V2_SERVER_MAX_BYTES, LiveV2Input, LiveV2Op::*, LiveV2Role::*, LiveV2WorkState,
    };

    fn id(s: &str) -> LiveV2Id {
        LiveV2Id::new(s).unwrap()
    }

    fn recorder() -> Recorder {
        Recorder::new(id("session"), id("epoch"))
    }

    fn state(frame: LiveV2ServerFrame) -> LiveV2Snapshot {
        let bytes = serde_json::to_vec(&frame).unwrap();
        assert!(bytes.len() <= LIVE_V2_SERVER_MAX_BYTES);
        assert_eq!(LiveV2ServerFrame::decode(&bytes).unwrap(), frame);
        let LiveV2Payload::Snapshot(snapshot) = frame.payload else {
            panic!("missing snapshot")
        };
        assert_eq!(snapshot.through_seq, frame.seq);
        snapshot
    }

    fn text(segment: &LiveV2Segment) -> &str {
        segment.caption.text.as_ref().unwrap().as_str()
    }

    #[test]
    fn turns_without_vad_advance_once_per_user_segment_and_survive_late_finals() {
        let mut r = recorder();
        r.caption(User, Some("a"), None, Replace, "A", None);
        r.caption(User, Some("b"), None, Append, "B", None);
        let open = state(r.snapshot()).active_segments;
        assert_ne!(open[0].caption.turn_id, open[1].caption.turn_id);
        r.caption(User, Some("b"), None, Final, "B!", None);
        r.caption(User, Some("a"), None, Final, "A!", None);
        r.caption(
            Assistant,
            Some("out"),
            Some("response"),
            Final,
            "reply",
            None,
        );
        let keyed = state(r.snapshot()).recent_finals;
        assert_eq!(keyed[0].caption.turn_id, open[0].caption.turn_id);
        assert_eq!(keyed[1].caption.turn_id, open[1].caption.turn_id);
        assert_eq!(keyed[2].caption.turn_id, open[1].caption.turn_id);
        r.caption(User, None, None, Final, "next", None);
        r.caption(User, None, None, Append, " user", None);
        r.caption(User, None, None, Final, "next user", None);
        let flat = state(r.snapshot()).recent_finals;
        assert_ne!(flat[3].caption.turn_id, flat[4].caption.turn_id);
        assert_eq!(text(&flat[4]), " user");
    }

    #[test]
    fn codex_final_emits_idle_after_the_caption_for_each_family() {
        for item in [None, Some("item")] {
            let mut r = recorder();
            r.caption(Assistant, item, None, Append, "answer", None);
            let (mut rx, _) = r.subscribe();
            r.caption(Assistant, item, None, Final, "", None);
            let LiveV2Payload::Caption(c) = rx.try_recv().unwrap().payload else {
                panic!("expected completion")
            };
            assert_eq!(c.op, Final);
            let LiveV2Payload::Phase(p) = rx.try_recv().unwrap().payload else {
                panic!("expected idle")
            };
            assert_eq!(p.output, goat2_contracts::LiveV2OutputPhase::Idle);
            assert_eq!(p.output_generation, c.output_generation);
        }
    }

    #[test]
    fn cut_stops_every_part_and_audio_but_accepts_late_input_and_new_output() {
        let mut r = recorder();
        r.speech(true);
        r.caption(User, Some("input"), None, Replace, "", Some(id("start")));
        r.speech(false);
        let g = r.audio("r").unwrap();
        r.caption(Assistant, Some("a"), Some("r"), Final, "one ", None);
        r.caption(Assistant, Some("b"), Some("r"), Append, "two held", None);
        r.playback(LiveV2Playback {
            output_generation: g.clone(),
            heard_ms: 20,
        });
        assert!(r.interrupt(Some(&g)));
        assert_eq!(r.current_generation(), None);
        let cut_seq = r.snapshot().seq;
        r.caption(Assistant, Some("b"), Some("r"), Final, "late", None);
        r.caption(Assistant, Some("other"), Some("r"), Append, "late", None);
        assert_eq!(r.audio("r"), None);
        assert_eq!(r.snapshot().seq, cut_seq);
        r.caption(User, Some("input"), None, Final, "user", Some(id("end")));
        let next = r.audio("next").unwrap();
        assert_ne!(next, g);
        assert!(!r.interrupt(Some(&g)));
        assert_eq!(r.audio("r"), None);
        assert_eq!(r.current_generation(), Some(next));
        let s = state(r.snapshot());
        assert!(s.generations[0].cut);
        assert!(s.active_segments.is_empty());
        assert_eq!(
            s.recent_finals.iter().map(text).collect::<Vec<_>>(),
            ["user", "one ", "two "]
        );
        assert_eq!(s.recent_finals[0].caption.client_event_id, Some(id("end")));
        for part in &s.recent_finals[1..] {
            assert_eq!(part.caption.op, Interrupt);
            assert_eq!(part.caption.output_generation.as_ref(), Some(&g));
            assert_eq!(part.caption.heard_ms, Some(20));
            assert_eq!(part.caption.heard_chars, None);
        }
    }

    #[test]
    fn flat_quarantine_requires_a_boundary_and_does_not_consume_user_finals() {
        let mut r = recorder();
        r.caption(User, None, None, Append, "ask", None);
        r.caption(Assistant, None, None, Append, "old ", None);
        assert!(r.interrupt(None));
        r.speech(true);
        r.caption(User, None, None, Final, "", None);
        let seq = r.snapshot().seq;
        r.caption(Assistant, None, None, Append, "tail", None);
        r.caption(Assistant, None, None, Final, "old tail", None);
        assert_eq!(r.snapshot().seq, seq);
        r.caption(Assistant, None, None, Append, "new", None);
        assert!(r.current_generation().is_some());
        let s = state(r.snapshot());
        assert_eq!(text(&s.recent_finals[0]), "ask");
        assert_eq!(text(&s.active_segments[0]), "new");
    }

    #[test]
    fn flat_cumulative_finals_preserve_suffix_and_identical_utterances() {
        let mut r = recorder();
        for (delta, done) in [
            ("A.", "A."),
            (" B", "A. B"),
            (" C", "A. B C"),
            ("네", "네"),
            ("네", "네"),
        ] {
            r.caption(Assistant, None, None, Append, delta, None);
            r.caption(Assistant, None, None, Final, done, None);
        }
        let s = state(r.snapshot());
        assert_eq!(
            s.recent_finals.iter().map(text).collect::<Vec<_>>(),
            ["A.", " B", " C", "네", "네"]
        );
    }

    #[test]
    fn item_fallback_and_response_ids_do_not_collide_or_reopen() {
        let mut r = recorder();
        r.caption(Assistant, Some("a"), None, Append, "old ", None);
        let first = r.current_generation().unwrap();
        r.caption(Assistant, Some("a"), Some("a"), Append, "new ", None);
        let second = r.current_generation().unwrap();
        assert_ne!(first, second);
        r.caption(Assistant, Some("a"), None, Final, "corrected", None);
        assert_eq!(r.current_generation(), Some(second));
        assert!(r.interrupt(None));
        r.caption(Assistant, Some("a"), Some("a"), Final, "late", None);
        r.caption(Assistant, Some("b"), None, Final, "fresh", None);
        let s = state(r.snapshot());
        assert_eq!(
            s.recent_finals.iter().map(text).collect::<Vec<_>>(),
            ["corrected", "new ", "fresh"]
        );
        assert_eq!(s.recent_finals[0].caption.rev, 2);
    }

    #[test]
    fn subscription_and_lag_recover_complete_segments_then_resume_at_next_sequence() {
        let mut r = recorder();
        r.caption(User, Some("i"), None, Replace, "draft", None);
        r.caption(User, Some("i"), None, Replace, "확인", None);
        r.caption(User, Some("i"), None, Append, " ", None);
        let (mut rx, frame) = r.subscribe();
        assert_eq!(frame.scope_revision, 1);
        let s = state(frame);
        assert_eq!(text(&s.active_segments[0]), "확인 ");
        assert_eq!(s.active_segments[0].first_seq, 1);
        r.caption(User, Some("i"), None, Append, "해", None);
        let event = rx.try_recv().unwrap();
        assert_eq!(event.seq, s.through_seq + 1);
        let LiveV2Payload::Caption(c) = event.payload else {
            panic!("missing delta")
        };
        assert_eq!(c.text.unwrap().as_str(), "해");
        for _ in 0..=QUEUE {
            r.caption(User, Some("i"), None, Append, "!", None);
        }
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
        let restored = state(r.snapshot());
        assert_eq!(
            text(&restored.active_segments[0]),
            format!("확인 해{}", "!".repeat(QUEUE + 1))
        );
        r.caption(User, Some("i"), None, Final, "", None);
        let s = state(r.snapshot());
        assert_eq!(s.through_seq, restored.through_seq + 1);
        assert_eq!(
            text(&s.recent_finals[0]),
            text(&restored.active_segments[0])
        );
        r.close(LiveV2Code::UserEnd);
        let closed = r.snapshot();
        r.caption(User, None, None, Final, "ignored", None);
        assert_eq!(r.snapshot(), closed);
        assert!(matches!(closed.payload, LiveV2Payload::Closed(_)));
    }

    fn job(name: &str, title: &str) -> LiveV2Work {
        LiveV2Work {
            job_id: id(name),
            revision: 2,
            state: LiveV2WorkState::Running,
            target_ref: id("target"),
            title: LiveV2Input::new(title).unwrap(),
            activity: None,
            summary: None,
            links: vec![],
            request_id: None,
            approval: None,
            actions: vec![],
            notice_id: None,
            result_code: None,
        }
    }

    #[test]
    fn scope_and_notice_snapshots_advance_sequence_and_clear_old_cards() {
        let mut r = recorder();
        assert!(!r.stale_frame(1));
        assert!(r.stale_frame(2));
        let (mut rx, _) = r.subscribe();
        let mut work = job("j", "title");
        r.work(work.clone());
        work.revision = 1;
        r.work(work);
        assert_eq!(rx.try_recv().unwrap().seq, 1);
        let notice = LiveV2Notice {
            notice_id: id("n"),
            job_id: id("j"),
            text: LiveV2Input::new("result").unwrap(),
        };
        r.notice(notice.clone());
        r.notice(notice);
        let before = state(rx.try_recv().unwrap());
        assert_eq!(before.through_seq, 2);
        assert_eq!(before.jobs[0].revision, 2);
        assert_eq!(before.notices.len(), 1);
        r.change_scope(2);
        assert!(r.stale_frame(1));
        assert!(!r.stale_frame(2));
        let frame = rx.try_recv().unwrap();
        assert_eq!(frame.scope_revision, 2);
        let after = state(frame);
        assert_eq!(after.through_seq, 3);
        assert!(after.jobs.is_empty() && after.notices.is_empty());
        r.close(LiveV2Code::Revoked);
        assert!(r.stale_frame(2));
    }

    #[test]
    fn escaped_snapshot_is_bounded_and_overflow_replaces_on_a_utf8_boundary() {
        let mut r = recorder();
        let escaped = "\u{0001}".repeat(8192);
        for i in 0..80 {
            let key = i.to_string();
            r.caption(User, Some(&key), None, Final, &key, None);
        }
        assert_eq!(state(r.snapshot()).recent_finals.len(), 64);
        for i in 0..5 {
            let key = format!("k{i}");
            r.work(job(&key, &escaped));
            r.notice(LiveV2Notice {
                notice_id: id(&key),
                job_id: id(&key),
                text: LiveV2Input::new(&escaped).unwrap(),
            });
            r.caption(User, Some(&key), None, Final, &escaped, None);
            r.caption(Assistant, Some(&key), None, Append, &escaped, None);
        }
        let s = state(r.snapshot());
        assert_eq!(s.jobs.len(), 1);
        assert_eq!(s.notices.len(), 1);
        assert_eq!(text(s.active_segments.last().unwrap()), escaped);
        r.caption(User, Some("long"), None, Append, "a", None);
        r.caption(User, Some("long"), None, Append, &"한".repeat(4000), None);
        let s = state(r.snapshot());
        let part = s.active_segments.last().unwrap();
        assert_eq!(part.caption.op, Replace);
        assert!(text(part).len() <= 8192);
        assert!(text(part).ends_with("한…"));
    }
}
