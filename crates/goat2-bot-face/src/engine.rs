// Parity-Pair: packages/bot-face/src/engine/engine.ts
//! The engine a client holds for the face that moves, and the still pictures of all others.

use crate::goat::GoatHead;
use crate::math::RAD;
use crate::member::MemberHead;
use crate::motion::FaceMotion;
use crate::moves::FaceMove;
use crate::picture::FaceFrame;
use crate::pose::{FacePose, rest_pose};
use crate::rig::{ByState, Face, MEMBERS, Rig, SHAPES, rig};
use crate::state::FaceState;

/// The middle of the face, which squash and zoom keep in place.
const MIDDLE_X: f64 = 12.0;
/// The shape `goat2_client_core::mobile_ui_contracts::derive_bot_face` falls back to.
const FALLBACK_SHAPE: &str = "squircle";

/// The still picture of a state, without an engine. It is the same at every size and for every bot, so a client can
/// keep it by shape and state. `shape` is as in [FaceEngine::new].
pub fn rest_frame(shape: &str, state: FaceState) -> FaceFrame {
    let mut painter = Painter::new(shape);
    painter.draw(&rest_pose(painter.rig, state, &painter.head.rises()));
    painter.picture
}

/// One moving face. Numbers that make no sense (NaN, infinite, negative sizes) count as 0.
pub struct FaceEngine {
    painter: Painter,
    motion: FaceMotion,
    /// What the client drew last, absent when it has to draw.
    drawn: Option<FacePose>,
}

impl FaceEngine {
    /// `shape` is `goat` or the name of a member shape. An unknown name draws the squircle. `seed` is the bot id: it
    /// decides the order and timing of moves, so two bots do not move together. `size_px` is the drawn width in
    /// CSS pixels, points or dp, never in device pixels.
    pub fn new(shape: &str, seed: &str, size_px: f64, state: FaceState) -> Self {
        let painter = Painter::new(shape);
        let has_ears = matches!(painter.head, Head::Goat(_));
        let rises = painter.head.rises();
        Self {
            motion: FaceMotion::new(painter.rig, has_ears, seed, size_px, state, rises),
            painter,
            drawn: None,
        }
    }

    pub fn set_state(&mut self, state: FaceState) {
        self.motion.set_state(state);
    }

    pub fn set_size(&mut self, size_px: f64) {
        self.motion.set_size(size_px);
    }

    pub fn play(&mut self, wanted: FaceMove) {
        self.motion.play(wanted.into());
    }

    /// Looks at a point: -1 to 1 from the face centre, y up. Hero size only.
    pub fn look_at(&mut self, x: f64, y: f64, hold_ms: f64) {
        self.motion.look_at(x, y, hold_ms);
    }

    pub fn set_hover(&mut self, on: bool) {
        self.motion.set_hover(on);
    }

    pub fn tap(&mut self) {
        self.motion.tap();
    }

    pub fn drag_start(&mut self) {
        self.motion.drag_start();
    }

    pub fn drag_by(&mut self, dx_px: f64, dy_px: f64, dt_ms: f64) {
        self.motion.drag_by(dx_px, dy_px, dt_ms);
    }

    pub fn drag_end(&mut self) {
        self.motion.drag_end();
    }

    /// Moves the clock. Time that falls inside a rest counts in full, time inside motion counts at most 50 ms per call.
    pub fn advance(&mut self, dt_ms: f64) {
        self.motion.advance(dt_ms);
    }

    /// How long the picture stays the same, in ms: 0 while the face moves. Every other call than `advance`, `step`,
    /// `frame` and `rest` resets it to 0.
    pub fn next_wake_ms(&self) -> f64 {
        self.motion.next_wake_ms()
    }

    /// Moves the clock and gives the new picture, or nothing when it is the one the client got last. A client that no
    /// longer shows that one calls `frame` first.
    pub fn step(&mut self, dt_ms: f64) -> Option<&FaceFrame> {
        self.advance(dt_ms);
        let pose = self.motion.read();
        if self.drawn.replace(pose) == Some(pose) {
            None
        } else {
            Some(self.painter.draw(&pose))
        }
    }

    /// The picture for now.
    pub fn frame(&mut self) -> &FaceFrame {
        let pose = self.motion.read();
        self.drawn = Some(pose);
        self.painter.draw(&pose)
    }

    /// The still picture of the current state.
    pub fn rest(&mut self) -> &FaceFrame {
        self.drawn = None;
        self.painter.draw(&self.motion.rest_pose())
    }

    /// The numbers `frame` draws.
    #[cfg(test)]
    pub(crate) fn pose(&self) -> FacePose {
        self.motion.read()
    }
}

enum Head {
    Goat(GoatHead),
    Member(MemberHead),
}

impl Head {
    /// How far eyes and mouth stand higher in each state.
    fn rises(&self) -> ByState<f64> {
        match self {
            Self::Goat(_) => [0.0; 8],
            Self::Member(head) => head.rises(),
        }
    }
}

/// Turns a pose into outlines. It keeps its buffers from one picture to the next.
struct Painter {
    rig: &'static Rig,
    face: &'static Face,
    head: Head,
    picture: FaceFrame,
}

impl Painter {
    fn new(shape: &str) -> Self {
        let rig = rig();
        let (face, head) = if shape == "goat" {
            (&rig.goat.face, Head::Goat(GoatHead::new(&rig.goat)))
        } else {
            let named = |wanted: &str| SHAPES.iter().position(|name| *name == wanted);
            let at = named(shape).or_else(|| named(FALLBACK_SHAPE)).unwrap_or(0);
            let member = &MEMBERS[at];
            (&member.face, Head::Member(MemberHead::new(member)))
        };
        Self {
            rig,
            face,
            head,
            picture: FaceFrame::new(),
        }
    }

    fn draw(&mut self, pose: &FacePose) -> &FaceFrame {
        let rig = self.rig;
        let out = &mut self.picture;
        out.clear();
        let state = pose.art as usize;
        match &mut self.head {
            Head::Goat(head) => head.draw(rig, out, &rig.art[state], pose),
            Head::Member(head) => head.draw(rig, out, &rig.member_art[state], pose),
        }
        out.lift = (-pose.ty).max(0.0);

        // Roll around the head, then squash and zoom from the ground, then move.
        let [cx, cy] = self.face.roll_centre;
        let ground = self.face.ground_y;
        let (sin, cos) = (pose.roll * RAD).sin_cos();
        let wide = (1.0 - (pose.sq - 1.0) * rig.follow.squash_widen) * pose.zoom;
        let high = pose.sq * pose.zoom;
        out.transform = [
            wide * cos,
            high * sin,
            -wide * sin,
            high * cos,
            MIDDLE_X + pose.tx + wide * (cx - cos * cx + sin * cy - MIDDLE_X),
            ground + pose.ty + high * (cy - sin * cx - cos * cy - ground),
        ];
        out
    }
}
