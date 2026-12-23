// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! The moves a face plays, and what they add to its pose.

use crate::rig::{Move, MoveName, SizeRule};

/// A move a client can ask for. A member shape, and a small face, plays another one in place of some.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceMove {
    Inspect,
    Spin,
    Flip,
    Headbutt,
    Hop,
    Nod,
    Shake,
    Flick,
    /// Plays by itself when a face stops sleeping.
    Wake,
}

impl From<FaceMove> for MoveName {
    fn from(wanted: FaceMove) -> Self {
        match wanted {
            FaceMove::Inspect => Self::Inspect,
            FaceMove::Spin => Self::Spin,
            FaceMove::Flip => Self::Flip,
            FaceMove::Headbutt => Self::Headbutt,
            FaceMove::Hop => Self::Hop,
            FaceMove::Nod => Self::Nod,
            FaceMove::Shake => Self::Shake,
            FaceMove::Flick => Self::Flick,
            FaceMove::Wake => Self::Wake,
        }
    }
}

/// A move that plays now, from one step up to another.
pub(crate) struct Running {
    pub(crate) data: &'static Move,
    pub(crate) start: i64,
    pub(crate) end: i64,
}

/// What the moves add to the springs at the current step.
#[derive(Clone, Copy)]
pub(crate) struct Offsets {
    pub(crate) yaw: f64,
    pub(crate) pitch: f64,
    pub(crate) roll: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
    pub(crate) zoom: f64,
}

pub(crate) const NO_OFFSETS: Offsets = Offsets {
    yaw: 0.0,
    pitch: 0.0,
    roll: 0.0,
    ty: 0.0,
    sq: 1.0,
    zoom: 1.0,
};

/// The sum of all running moves. `time_since` gives the seconds since a step.
pub(crate) fn offsets(
    running: &[Running],
    size: &SizeRule,
    time_since: impl Fn(i64) -> f64,
) -> Offsets {
    let mut sum = NO_OFFSETS;
    for Running { data, start, .. } in running {
        let time = time_since(*start);
        let turn = if data.full_turn { 1.0 } else { size.turn };
        if let Some(yaw) = &data.yaw {
            sum.yaw += yaw.at(time) * turn;
        }
        if let Some(pitch) = &data.pitch {
            sum.pitch += pitch.at(time) * turn;
        }
        if let Some(roll) = &data.roll {
            sum.roll += roll.at(time) * turn;
        }
        if let Some(ty) = &data.ty {
            let height = ty.at(time);
            sum.ty += if height < 0.0 {
                height * size.jump
            } else {
                height
            };
        }
        if let Some(sq) = &data.sq {
            sum.sq *= sq.at(time);
        }
        if let Some(zoom) = &data.zoom {
            sum.zoom *= zoom.at(time);
        }
    }
    sum
}
