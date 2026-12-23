// Parity-Pair: packages/bot-face/src/engine/eyes.ts
//! Eyes and mouth: flat art laid on an ellipsoid that turns with the gaze.

use crate::math::{RAD, clamp};
use crate::member::Outline;
use crate::picture::FaceLayer;
use crate::pose::FacePose;
use crate::rig::{Art, Eye, Face, Mouth, Rig};

/// A sleeping mouth narrower than this share is shut.
const MOUTH_SHUT: f64 = 0.02;

/// Where the ellipsoid is drawn, and the outline the eyes must stay inside.
pub(crate) struct Place<'a> {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) radius_y: f64,
    pub(crate) limit: Option<&'a Outline>,
}

pub(crate) fn draw_eyes(
    rig: &Rig,
    face: &Face,
    layer: &mut FaceLayer,
    art: &Art,
    pose: &FacePose,
    place: Place<'_>,
) {
    let (sin_yaw, cos_yaw) = (pose.gaze_yaw * RAD).sin_cos();
    let (sin_pitch, cos_pitch) = (pose.gaze_pitch * RAD).sin_cos();
    let ball = TurnedBall {
        face,
        place,
        sin_yaw,
        cos_yaw,
        sin_pitch,
        cos_pitch,
    };
    let [left, right] = face.eyes;
    // -1 to 1: how far the eyes lead to the left or right while they are round.
    let lead = clamp(sin_yaw / (rig.follow.lead_yaw * RAD).sin(), -1.0, 1.0)
        * pose.round
        * rig.follow.lead;
    layer.opacity = art.opacity;
    ball.eye(layer, &art.left, left, pose, 1.0 + (-lead).max(0.0));
    ball.eye(layer, &art.right, right, pose, 1.0 + lead.max(0.0));
    if let Some(mouth) = &art.mouth {
        // The mouth belongs to the middle of the two eye centres.
        let middle = [(left[0] + right[0]) / 2.0, left[1]];
        ball.mouth(layer, mouth, middle, pose, rig.blink.mouth);
    }
}

struct TurnedBall<'a> {
    face: &'a Face,
    place: Place<'a>,
    sin_yaw: f64,
    cos_yaw: f64,
    sin_pitch: f64,
    cos_pitch: f64,
}

impl TurnedBall<'_> {
    fn eye(&self, layer: &mut FaceLayer, eye: &Eye, centre: [f64; 2], pose: &FacePose, grow: f64) {
        let [px, py] = eye.pivot;
        let scale = if eye.round.is_some() { grow } else { 1.0 };
        let mut round = eye.round.map(|round| round.groups());
        let mut seen = false;
        for [x, y] in eye.points.groups() {
            let mut x = x - px;
            let mut y = y - py;
            if let Some([round_x, round_y]) = round.as_mut().and_then(Iterator::next)
                && pose.round > 0.0
            {
                x += ((round_x - px) * self.face.round_scale - x) * pose.round;
                y += ((round_y - py) * self.face.round_scale - y) * pose.round;
            }
            seen |= self.lay(
                layer,
                centre[0] + px + x * scale,
                centre[1] + py + y * scale * pose.open,
            );
        }
        end(layer, seen);
    }

    fn mouth(
        &self,
        layer: &mut FaceLayer,
        mouth: &Mouth,
        middle: [f64; 2],
        pose: &FacePose,
        closing: f64,
    ) {
        if mouth.breath && pose.mouth < MOUTH_SHUT {
            return;
        }
        let [px, py] = mouth.pivot;
        let (wide, high) = if mouth.breath {
            (pose.mouth, pose.mouth)
        } else {
            (1.0, 1.0 - closing * (1.0 - pose.open))
        };
        let mut seen = false;
        for [x, y] in mouth.points.groups() {
            let x = middle[0] + px + (x - px) * wide;
            let y = middle[1] + py + (y - py) * high;
            seen |= self.lay(layer, x, y);
        }
        end(layer, seen);
    }

    /// Puts a point of the flat art on the ball, turns it, and keeps it at the edge once it is behind. Says whether the
    /// point can be seen.
    fn lay(&self, layer: &mut FaceLayer, art_x: f64, art_y: f64) -> bool {
        let ball = &self.face.ball;
        let mut x = (art_x - ball.centre[0]) / ball.radii[0];
        let mut y = (ball.centre[1] - art_y) / ball.radii[1];
        let length = (x * x + y * y).sqrt();
        if length > 1.0 {
            x /= length;
            y /= length;
        }
        let z = (1.0 - x * x - y * y).max(0.0).sqrt();
        let mut height = y * self.cos_pitch + z * self.sin_pitch;
        let depth = z * self.cos_pitch - y * self.sin_pitch;
        let mut side = x * self.cos_yaw + depth * self.sin_yaw;
        let front = depth * self.cos_yaw - x * self.sin_yaw > 0.0;
        if !front {
            let edge = (side * side + height * height).sqrt();
            if edge > 0.0 {
                side /= edge;
                height /= edge;
            }
        }
        let x = self.place.x + ball.radii[0] * side;
        let y = self.place.y - self.place.radius_y * height;
        let (x, y, inside) = match self.place.limit {
            Some(outline) => outline.hold(x, y),
            None => (x, y, true),
        };
        layer.add(x, y);
        front && inside
    }
}

fn end(layer: &mut FaceLayer, seen: bool) {
    if seen {
        layer.close();
    } else {
        layer.drop_contour();
    }
}
