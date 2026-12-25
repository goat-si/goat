// Parity-Pair: packages/bot-face/src/engine/eyes.ts
//! Eyes and mouth: flat art laid on an ellipsoid that turns with the gaze.

use crate::math::{RAD, clamp};
use crate::member::Outline;
use crate::picture::FaceLayer;
use crate::pose::FacePose;
use crate::rig::{Art, Eye, Face, Mouth, Numbers, Rig};

/// Eyes and mouth end this far inside the head, in face units, so a turning head keeps its colour all around them. At
/// rest every one of them is further in than this.
pub(crate) const RIM: f64 = 0.36;

/// A mark that the rim cuts down to less than this area, in square face units, is too thin to be a clean line.
const TRACE: f64 = 0.15;

/// A sleeping mouth narrower than this share is shut.
const MOUTH_SHUT: f64 = 0.02;

/// How often the mouth is measured at most, to find how far the face has to move up.
const RISES: usize = 3;

/// Where the ellipsoid is drawn, and the head the eyes must stay inside.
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
    let mut ball = TurnedBall {
        face,
        place,
        sin_yaw,
        cos_yaw,
        sin_pitch,
        cos_pitch,
        rise: 0.0,
    };
    let [left, right] = face.eyes;
    // The mouth belongs to the middle of the two eye centres.
    let middle = [(left[0] + right[0]) / 2.0, left[1]];
    let mouth = art.mouth.as_ref();
    let mouth = mouth.and_then(|mouth| ball.mouth(mouth, middle, pose, rig.blink.mouth));
    if let (Some(mouth), Some(_)) = (&mouth, ball.place.limit) {
        // A face whose mouth the edge below would cut moves up as a whole, so its marks keep their distances. In a full
        // turn the mouth slides behind the edge like the eyes.
        let facing = clamp(3.0 * cos_yaw * cos_pitch - 1.5, 0.0, 1.0);
        let mut short = facing;
        for _ in 0..RISES {
            if short <= 0.0 {
                break;
            }
            short = ball.short(mouth);
            ball.rise += short * facing;
        }
    }
    // -1 to 1: how far the eyes lead to the left or right while they are round.
    let lead = clamp(sin_yaw / (rig.follow.lead_yaw * RAD).sin(), -1.0, 1.0)
        * pose.round
        * rig.follow.lead;
    layer.opacity = art.opacity;
    ball.eye(layer, &art.left, left, pose, 1.0 + (-lead).max(0.0));
    ball.eye(layer, &art.right, right, pose, 1.0 + lead.max(0.0));
    if let Some(mouth) = &mouth {
        trace(layer, mouth.points.groups::<2>().len(), |i| {
            let (x, y, seen, _) = ball.lay(mouth.at(i));
            (x, y, seen)
        });
    }
}

struct TurnedBall<'a> {
    face: &'a Face,
    place: Place<'a>,
    sin_yaw: f64,
    cos_yaw: f64,
    sin_pitch: f64,
    cos_pitch: f64,
    /// How far the face is moved up.
    rise: f64,
}

/// A mouth as wide and high as it is open.
struct OpenMouth {
    points: Numbers,
    pivot: [f64; 2],
    middle: [f64; 2],
    wide: f64,
    high: f64,
}

impl OpenMouth {
    fn at(&self, i: usize) -> [f64; 2] {
        let [x, y] = self.points.point(i);
        let [px, py] = self.pivot;
        [
            self.middle[0] + px + (x - px) * self.wide,
            self.middle[1] + py + (y - py) * self.high,
        ]
    }
}

impl TurnedBall<'_> {
    fn eye(&self, layer: &mut FaceLayer, eye: &Eye, centre: [f64; 2], pose: &FacePose, grow: f64) {
        let [px, py] = eye.pivot;
        let scale = if eye.round.is_some() { grow } else { 1.0 };
        trace(layer, eye.points.groups::<2>().len(), |i| {
            let [x, y] = eye.points.point(i);
            let mut x = x - px;
            let mut y = y - py;
            if let Some(round) = eye.round
                && pose.round > 0.0
            {
                let [round_x, round_y] = round.point(i);
                x += ((round_x - px) * self.face.round_scale - x) * pose.round;
                y += ((round_y - py) * self.face.round_scale - y) * pose.round;
            }
            let (x, y, seen, _) = self.lay([
                centre[0] + px + x * scale,
                centre[1] + py + y * scale * pose.open,
            ]);
            (x, y, seen)
        });
    }

    /// None for a mouth that is shut.
    fn mouth(
        &self,
        mouth: &Mouth,
        middle: [f64; 2],
        pose: &FacePose,
        closing: f64,
    ) -> Option<OpenMouth> {
        if mouth.breath && pose.mouth < MOUTH_SHUT {
            return None;
        }
        let (wide, high) = if mouth.breath {
            (pose.mouth, pose.mouth)
        } else {
            (1.0, 1.0 - closing * (1.0 - pose.open))
        };
        let lift = self.sin_pitch.min(0.0) * self.face.mouth_lift;
        Some(OpenMouth {
            points: mouth.points,
            pivot: mouth.pivot,
            middle: [middle[0], middle[1] + lift],
            wide,
            high,
        })
    }

    /// How much further up the mouth would have to be for the rim to leave it whole.
    fn short(&self, mouth: &OpenMouth) -> f64 {
        (0..mouth.points.groups::<2>().len())
            .map(|i| self.lay(mouth.at(i)).3)
            .fold(0.0, f64::max)
    }

    /// Puts a point of the flat art on the ball, turns it, and keeps it at the rim once it is behind. Says whether the
    /// point can be seen, and how much further up a point in front would have to be for the rim to leave it.
    fn lay(&self, [art_x, art_y]: [f64; 2]) -> (f64, f64, bool, f64) {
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
        let mut inside = depth * self.cos_yaw - x * self.sin_yaw > 0.0;
        // GOAT's ball is its head. A member's outline sets its own limit.
        let edge = match self.place.limit {
            Some(_) => 1.0,
            None => 1.0 - RIM / ball.radii[0],
        };
        let far = (side * side + height * height).sqrt();
        if far > 0.0 && (!inside || far > edge) {
            side *= edge / far;
            height *= edge / far;
            inside = false;
        }
        let x = self.place.x + ball.radii[0] * side;
        let y = self.place.y - self.place.radius_y * height - self.rise;
        let (held_x, held_y, free) = match self.place.limit {
            Some(outline) => outline.hold(x, y),
            None => (x, y, true),
        };
        let short = if inside { y - held_y } else { 0.0 };
        (held_x, held_y, inside && free, short)
    }
}

/// Draws a mark from the place of each of its points and whether it can be seen. It starts at one that can, so the hidden
/// points before that come last.
///
/// A hidden point lies on the rim. Where hidden points turn back, the way there and back covers nothing but would leave
/// a dotted line, so both are taken out.
fn trace(layer: &mut FaceLayer, count: usize, at: impl Fn(usize) -> (f64, f64, bool)) {
    let Some(first) = (0..count).find(|&i| at(i).2) else {
        return;
    };
    // Hidden points at the end of the outline so far.
    let mut folds = 0;
    let mut cut = false;
    for i in first..first + count {
        let (x, y, seen) = at(i % count);
        while !seen && folds > 1 && layer.turns_back(x, y) {
            layer.points.truncate(layer.points.len() - 2);
            folds -= 1;
        }
        folds = if seen { 0 } else { folds + 1 };
        cut |= !seen;
        layer.add(x, y);
    }
    layer.close_above(if cut { TRACE } else { 0.0 });
}
