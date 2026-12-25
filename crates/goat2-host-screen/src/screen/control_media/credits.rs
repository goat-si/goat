//! Frame and byte credits of one viewer's media queue, with a share only keyframes may use.
//!
//! A delta frame needs every frame since its keyframe, so the two kinds are treated differently:
//! - A keyframe replaces everything unread (latest wins) and may use every credit.
//! - A delta waits behind what is unread. It stops [KEYFRAME_RESERVED_FRAMES] frames and
//!   [KEYFRAME_RESERVED_BYTES] bytes short of the limits, and once one is refused or skipped the
//!   following deltas are refused until the next keyframe.
//!
//! Every producer sends whole pictures flagged as keyframes today, so a viewer holds one unread frame.
//! A codec with delta frames must also ask its encoder for a keyframe after a refusal.

use std::collections::VecDeque;

use super::envelope::{CONTROL_MEDIA_HEADER_BYTES, FLAG_KEYFRAME, MAX_BINARY_MEDIA_PAYLOAD_BYTES};

/// Most frames one viewer holds, the frame being written included.
pub(super) const MEDIA_CREDIT_FRAMES: usize = 8;
/// Frame credits deltas never use.
pub(super) const KEYFRAME_RESERVED_FRAMES: usize = 2;
/// Most encoded bytes one viewer holds, the frame being written included.
pub(super) const MEDIA_CREDIT_BYTES: usize = 12 * 1024 * 1024;
/// Byte credits deltas never use: room for the reserved frames at the envelope's largest size.
pub(super) const KEYFRAME_RESERVED_BYTES: usize =
    KEYFRAME_RESERVED_FRAMES * (CONTROL_MEDIA_HEADER_BYTES + MAX_BINARY_MEDIA_PAYLOAD_BYTES);

/// Byte of the envelope header that holds the flags.
const FLAGS_BYTE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameKind {
    Keyframe,
    Delta,
}

impl FrameKind {
    /// The kind an encoded envelope declares. Bytes too short for a header stand alone.
    pub(super) fn of(encoded: &[u8]) -> Self {
        if encoded.len() >= CONTROL_MEDIA_HEADER_BYTES && encoded[FLAGS_BYTE] & FLAG_KEYFRAME == 0 {
            Self::Delta
        } else {
            Self::Keyframe
        }
    }
}

pub(super) struct PendingMediaFrame {
    pub(super) bytes: Vec<u8>,
    pub(super) gate_generation: u64,
    pub(super) queue_generation: u64,
}

/// What became of an offered frame.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) admitted: bool,
    /// Unread frames the offered one replaced.
    pub(super) superseded: usize,
}

/// Unread frames in order. A keyframe replaces what is unread, so only the front can be one.
pub(super) struct MediaLane {
    pending: VecDeque<(FrameKind, PendingMediaFrame)>,
    pending_bytes: usize,
    /// Size of the frame the writer took and has not finished with.
    writing: Option<usize>,
    awaiting_keyframe: bool,
}

impl MediaLane {
    pub(super) fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            pending_bytes: 0,
            writing: None,
            awaiting_keyframe: true,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn offer(&mut self, kind: FrameKind, frame: PendingMediaFrame) -> Offer {
        let size = frame.bytes.len();
        let writing = self.writing.unwrap_or(0);
        let admitted = match kind {
            FrameKind::Keyframe => writing.saturating_add(size) <= MEDIA_CREDIT_BYTES,
            FrameKind::Delta => {
                let frames = self.pending.len() + usize::from(self.writing.is_some());
                let bytes = writing
                    .saturating_add(self.pending_bytes)
                    .saturating_add(size);
                !self.awaiting_keyframe
                    && frames < MEDIA_CREDIT_FRAMES - KEYFRAME_RESERVED_FRAMES
                    && bytes <= MEDIA_CREDIT_BYTES - KEYFRAME_RESERVED_BYTES
            }
        };
        if !admitted {
            // Whatever follows a lost frame cannot be decoded without the next keyframe.
            self.awaiting_keyframe = true;
            return Offer {
                admitted,
                superseded: 0,
            };
        }
        let superseded = if kind == FrameKind::Keyframe {
            let unread = self.clear();
            self.awaiting_keyframe = false;
            unread
        } else {
            0
        };
        self.pending_bytes += size;
        self.pending.push_back((kind, frame));
        Offer {
            admitted,
            superseded,
        }
    }

    /// Takes the next frame for the writer. It keeps its credits until [Self::written].
    pub(super) fn take(&mut self) -> Option<PendingMediaFrame> {
        let (_, frame) = self.pending.pop_front()?;
        self.pending_bytes -= frame.bytes.len();
        self.writing = Some(frame.bytes.len());
        Some(frame)
    }

    /// The writer is done with the frame it took.
    pub(super) fn written(&mut self) {
        self.writing = None;
    }

    /// The frame the writer took never reached the viewer. A keyframe that arrived since stands on
    /// its own and stays, deltas do not. Returns how many were dropped.
    pub(super) fn skipped(&mut self) -> usize {
        if matches!(self.pending.front(), Some((FrameKind::Keyframe, _))) {
            return 0;
        }
        self.clear()
    }

    /// Drops everything unread and returns how many frames that was. The next frame must be a keyframe.
    pub(super) fn clear(&mut self) -> usize {
        let dropped = self.pending.len();
        self.pending.clear();
        self.pending_bytes = 0;
        self.awaiting_keyframe = true;
        dropped
    }
}
