// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! The springs that carry a face from one pose to the next.

use crate::math::Spring;
use crate::rig::Rig;

/// Settling limits: degrees, and units or shares.
const DEGREES: f64 = 0.02;
const UNITS: f64 = 0.0005;
/// Every part of the face that follows a target.
pub(crate) struct Springs {
    pub(crate) gaze_yaw: Spring,
    pub(crate) gaze_pitch: Spring,
    pub(crate) head_yaw: Spring,
    pub(crate) head_pitch: Spring,
    pub(crate) roll: Spring,
    pub(crate) tx: Spring,
    pub(crate) ty: Spring,
    pub(crate) sq: Spring,
    pub(crate) zoom: Spring,
    pub(crate) round: Spring,
    pub(crate) ear_left: Spring,
    pub(crate) ear_right: Spring,
    pub(crate) drag_yaw: Spring,
    pub(crate) drag_pitch: Spring,
    /// What is left of a turn that was cut short, on its way back to the front.
    pub(crate) rest_yaw: Spring,
    pub(crate) rest_pitch: Spring,
    pub(crate) rise: Spring,
}

impl Springs {
    pub(crate) fn new(rig: &Rig) -> Self {
        let springs = &rig.springs;
        Self {
            gaze_yaw: Spring::new(springs.gaze_yaw, DEGREES),
            gaze_pitch: Spring::new(springs.gaze_pitch, DEGREES),
            head_yaw: Spring::new(springs.head, DEGREES),
            head_pitch: Spring::new(springs.head, DEGREES),
            roll: Spring::new(springs.head, DEGREES),
            tx: Spring::new(springs.tx, UNITS),
            ty: Spring::new(springs.ty, UNITS),
            sq: Spring::new(springs.sq, UNITS),
            zoom: Spring::new(springs.zoom, UNITS),
            round: Spring::new(springs.round, UNITS),
            ear_left: Spring::new(springs.ear_left, DEGREES),
            ear_right: Spring::new(springs.ear_right, DEGREES),
            drag_yaw: Spring::new(springs.drag_yaw, DEGREES),
            drag_pitch: Spring::new(springs.drag_pitch, DEGREES),
            rest_yaw: Spring::new(springs.drag_yaw, DEGREES),
            rest_pitch: Spring::new(springs.drag_pitch, DEGREES),
            rise: Spring::new(springs.gaze_pitch, UNITS),
        }
    }

    /// Everything but the turn a drag holds.
    pub(crate) fn body(&mut self) -> [&mut Spring; 15] {
        [
            &mut self.gaze_yaw,
            &mut self.gaze_pitch,
            &mut self.head_yaw,
            &mut self.head_pitch,
            &mut self.roll,
            &mut self.tx,
            &mut self.ty,
            &mut self.sq,
            &mut self.zoom,
            &mut self.round,
            &mut self.ear_left,
            &mut self.ear_right,
            &mut self.rest_yaw,
            &mut self.rest_pitch,
            &mut self.rise,
        ]
    }

    pub(crate) fn drag(&mut self) -> [&mut Spring; 2] {
        [&mut self.drag_yaw, &mut self.drag_pitch]
    }
}
