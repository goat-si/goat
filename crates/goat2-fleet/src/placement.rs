//! Placer side of placed launches (v1 apps/server/src/fleet/admission/PlacementPlacer.ts:30-41,
//! 330-412 and PlacementAttempts.ts:9-48, 117-125 @ 916b5ccc1b2, design §11 "Unknown outcomes and
//! new attempts"), as pure steps the host runs against the control record (goat2-control
//! Command::PlacementResolve / PlacementStarted / PlacementNotStarted / PlacementRunAgain).
//!
//! An attempt has one key and one target, both fixed when the record creates it: the key is the
//! owner, the attempt number and the record's stamp; the target is the machine the record pinned.
//! Every send of the attempt carries that key and the payload exactly as first recorded, to that
//! target only. An unknown attempt stays pinned to its target until the target answers from its
//! own row (started, or not started from its fenced row) or a person chooses "Run again, it may
//! duplicate"; it is never re-run anywhere silently.
//!
//! GOAT 2 difference (owner 2026-11-30, docs/parity/placement-refusal.md): a full or cordoned
//! machine fences the refused key (admission::FencedRefusal), so that answer is a not started and
//! frees a new attempt on another machine at once. Only an answer never received (timeout, lost
//! connection, pending, conflicting, unreadable store) or an unfenced refusal keeps the attempt
//! unknown on its target. v1 kept a full or cordoned attempt unknown and pinned.

use crate::admission::{FencedRefusal, PlacementKey, TargetAnswer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptState {
    Unknown,
    Started,
    NotStarted,
}

/// One attempt as the control record holds it: goat2-control state::Attempt plus its owner key
/// (the host maps it; goat2-fleet knows only goat2-contracts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAttempt {
    pub owner_key: String,
    pub attempt: u64,
    pub issued_at_ms: u64,
    /// Log index of the record entry that created it (goat2-control Attempt.fence).
    pub fence: u64,
    pub target: String,
    /// The launch exactly as first recorded.
    pub payload_json: String,
    pub state: AttemptState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub rerun_by: Option<String>,
}

impl RecordedAttempt {
    /// The attempt's key: from the record alone, so every machine that sends it sends the same one.
    pub fn key(&self) -> PlacementKey {
        PlacementKey {
            owner_key: self.owner_key.clone(),
            attempt: self.attempt,
            issued_at_ms: self.issued_at_ms,
            fence: self.fence,
        }
    }

    /// This attempt's own key, payload and target (v1 sendRemote/sendLocal, PlacementPlacer.ts:205-206, 283).
    fn send(self) -> Send {
        Send {
            key: self.key(),
            target: self.target,
            payload_json: self.payload_json,
        }
    }

    fn started(&self) -> PlacedOutcome {
        PlacedOutcome::Started {
            attempt: self.attempt,
            thread_id: self.thread_id.clone().unwrap_or_default(),
            run_id: self.run_id.clone(),
        }
    }
}

/// The record's answer to PlacementResolve (goat2-control state::Resolved; v1 Resolved,
/// PlacementAttempts.ts:39-49, without Pruned: the record never drops the latest attempt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Created(RecordedAttempt),
    Resend(RecordedAttempt),
    Started(RecordedAttempt),
    PinnedElsewhere(RecordedAttempt),
}

/// One send: an attempt's own key and recorded payload, to its own target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Send {
    pub target: String,
    pub key: PlacementKey,
    pub payload_json: String,
}

/// What a placer may conclude about one attempt (v1 PlacedOutcome, PlacementPlacer.ts:30-41).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacedOutcome {
    Started {
        attempt: u64,
        thread_id: String,
        run_id: Option<String>,
    },
    /// The target answered from its fenced row; the next attempt may go anywhere.
    NotStarted {
        attempt: u64,
        message: String,
        /// The target was full or cordoned: send the next attempt to another machine.
        refused: Option<FencedRefusal>,
    },
    /// Still unknown: retry this key on target later; nothing goes elsewhere meanwhile.
    Unknown {
        attempt: u64,
        target: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceStep {
    Send(Send),
    Done(PlacedOutcome),
}

/// v1 placeRemote / placeLocal after resolve (PlacementPlacer.ts:369-387).
pub fn place(resolution: Resolution) -> PlaceStep {
    match resolution {
        Resolution::Created(a) | Resolution::Resend(a) => PlaceStep::Send(a.send()),
        Resolution::Started(a) => PlaceStep::Done(a.started()),
        Resolution::PinnedElsewhere(a) => PlaceStep::Done(pinned_elsewhere(&a)),
    }
}

/// v1 pinnedElsewhere (PlacementPlacer.ts:351-358).
fn pinned_elsewhere(a: &RecordedAttempt) -> PlacedOutcome {
    PlacedOutcome::Unknown {
        attempt: a.attempt,
        target: a.target.clone(),
        message: format!(
            "An earlier attempt on {} has an unknown outcome; nothing is sent elsewhere.",
            a.target
        ),
    }
}

/// What a lookup of an earlier launch learns (v1 RecoveredOutcome, PlacementPlacer.ts:62-67).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverStep {
    /// No attempt was ever recorded, so nothing was sent.
    NotSent,
    /// A person chose "Run again, it may duplicate"; the next attempt may start.
    RerunChosen {
        attempt: u64,
    },
    Done(PlacedOutcome),
    /// Unknown: only its own key, to its own target, may answer it.
    Send(Send),
}

/// v1 recover (PlacementPlacer.ts:391-412) on the owner's latest attempt from the record.
pub fn recover(latest: Option<RecordedAttempt>) -> RecoverStep {
    let Some(a) = latest else {
        return RecoverStep::NotSent;
    };
    match a.state {
        AttemptState::Started => RecoverStep::Done(a.started()),
        // The record keeps no last answer (v1 lastAnswer ?? "not started").
        AttemptState::NotStarted => RecoverStep::Done(PlacedOutcome::NotStarted {
            attempt: a.attempt,
            message: "not started".to_owned(),
            refused: None,
        }),
        AttemptState::Unknown if a.rerun_by.is_some() => {
            RecoverStep::RerunChosen { attempt: a.attempt }
        }
        AttemptState::Unknown => RecoverStep::Send(a.send()),
    }
}

/// The record write an answer calls for: goat2-control PlacementStarted / PlacementNotStarted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordWrite {
    Started {
        owner_key: String,
        attempt: u64,
        thread_id: String,
        run_id: Option<String>,
    },
    /// thread_id is the idle thread the fenced launch left, kept for cleanup.
    NotStarted {
        owner_key: String,
        attempt: u64,
        thread_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub write: Option<RecordWrite>,
    pub outcome: PlacedOutcome,
}

/// The target's answer to one send of attempt (v1 sendRemote :232-264, sendLocal :294-327).
/// Only started and the fenced not started (a full or cordoned refusal included, GOAT 2
/// difference) change the record; anything else leaves the attempt unknown and pinned to its
/// target (§11 rule 7, :254).
pub fn settle(attempt: &RecordedAttempt, answer: TargetAnswer) -> Settled {
    let owner_key = attempt.owner_key.clone();
    match answer {
        TargetAnswer::Started { thread_id, run_id } => Settled {
            write: Some(RecordWrite::Started {
                owner_key,
                attempt: attempt.attempt,
                thread_id: thread_id.clone(),
                run_id: run_id.clone(),
            }),
            outcome: PlacedOutcome::Started {
                attempt: attempt.attempt,
                thread_id,
                run_id,
            },
        },
        TargetAnswer::NotStarted {
            ref thread_id,
            refused,
            ..
        } => Settled {
            write: Some(RecordWrite::NotStarted {
                owner_key,
                attempt: attempt.attempt,
                thread_id: thread_id.clone(),
            }),
            outcome: PlacedOutcome::NotStarted {
                attempt: attempt.attempt,
                message: answer.message(),
                refused,
            },
        },
        other => Settled {
            write: None,
            outcome: PlacedOutcome::Unknown {
                attempt: attempt.attempt,
                target: attempt.target.clone(),
                message: other.message(),
            },
        },
    }
}

#[cfg(test)]
mod tests;
