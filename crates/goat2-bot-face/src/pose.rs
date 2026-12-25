// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! The numbers one picture is drawn from.

use crate::rig::{ByState, Rig};
use crate::state::FaceState;

/// Everything the drawing needs, in degrees and units of the "2 2 20 20" box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FacePose {
    /// Whose eyes are drawn. On a state change they swap while the lids are closed.
    pub(crate) art: FaceState,
    pub(crate) gaze_yaw: f64,
    pub(crate) gaze_pitch: f64,
    pub(crate) head_yaw: f64,
    pub(crate) head_pitch: f64,
    pub(crate) roll: f64,
    pub(crate) tx: f64,
    /// Down is positive.
    pub(crate) ty: f64,
    pub(crate) sq: f64,
    pub(crate) zoom: f64,
    /// How far the lids are open.
    pub(crate) open: f64,
    /// 0 for the state's own eyes, 1 for round ones.
    pub(crate) round: f64,
    /// How far the sleeping mouth is open.
    pub(crate) mouth: f64,
    pub(crate) flap_left: f64,
    pub(crate) flap_right: f64,
    /// How much higher than usual the eyes and the mouth of a member shape stand.
    pub(crate) rise: f64,
}

pub(crate) fn rest_pose(rig: &Rig, state: FaceState, rises: &ByState<f64>) -> FacePose {
    let motion = &rig.states[state as usize];
    let front = FacePose {
        art: state,
        gaze_yaw: 0.0,
        gaze_pitch: 0.0,
        head_yaw: 0.0,
        head_pitch: 0.0,
        roll: 0.0,
        tx: 0.0,
        ty: 0.0,
        sq: 1.0,
        zoom: 1.0,
        open: 1.0,
        round: 0.0,
        mouth: 0.0,
        flap_left: 0.0,
        flap_right: 0.0,
        rise: rises[state as usize],
    };
    if !motion.rest_pose {
        return front;
    }
    let pose = &motion.pose;
    FacePose {
        gaze_pitch: pose.gaze_pitch,
        head_pitch: pose.head_pitch,
        roll: pose.roll,
        ty: pose.ty,
        sq: pose.sq,
        flap_left: pose.flap,
        flap_right: pose.flap,
        ..front
    }
}
