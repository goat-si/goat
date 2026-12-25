// Parity-Pair: packages/bot-face/src/engine/member.ts
//! A member bot's head: its flat outline puffed up to a depth. Turning narrows it to that depth and swaps the sides
//! once it shows its back.

use std::f64::consts::PI;

use crate::eyes::{Place, RIM, draw_eyes};
use crate::goat::directions;
use crate::math::RAD;
use crate::picture::FaceFrame;
use crate::pose::FacePose;
use crate::rig::{Art, ByState, Member, Rig};

/// Outline points to each side of a direction that can be nearer to it than the rim is wide.
const RIM_POINTS: usize = 6;

pub(crate) struct MemberHead {
    member: &'static Member,
    /// Distance from the centre in each direction, seen from the front.
    flat: Vec<f64>,
    around: Vec<[f64; 2]>,
    outline: Outline,
}

/// The outline of the picture being made.
pub(crate) struct Outline {
    centre: [f64; 2],
    /// One point in each direction, seen from the centre.
    points: Vec<[f64; 2]>,
    wide: f64,
    high: f64,
    /// The angle between two directions.
    sector: f64,
}

impl MemberHead {
    pub(crate) fn new(member: &'static Member) -> Self {
        let flat = whole_outline(member.outline.groups().map(|[far]| far).collect());
        let count = flat.len();
        Self {
            member,
            flat,
            around: directions(count),
            outline: Outline {
                centre: member.face.centre,
                points: Vec::with_capacity(count),
                wide: 1.0,
                high: 1.0,
                sector: 2.0 * PI / count as f64,
            },
        }
    }

    /// How far eyes and mouth stand higher in each state.
    pub(crate) fn rises(&self) -> ByState<f64> {
        self.member.rise
    }

    pub(crate) fn draw(&mut self, rig: &Rig, out: &mut FaceFrame, art: &Art, pose: &FacePose) {
        let depth = rig.member_depth;
        let face = &self.member.face;
        let flat = &self.flat;
        let shown = &mut self.outline;
        let (sin_yaw, cos_yaw) = (pose.head_yaw * RAD).sin_cos();
        let (sin_pitch, cos_pitch) = (pose.head_pitch * RAD).sin_cos();
        shown.wide = (cos_yaw * cos_yaw + depth * depth * sin_yaw * sin_yaw).sqrt();
        shown.high = (cos_pitch * cos_pitch + depth * depth * sin_pitch * sin_pitch).sqrt();
        // 0 from the front, 1 from behind: how much of the mirrored outline shows.
        let swap_sides = (1.0 - cos_yaw) / 2.0;
        let swap_ends = (1.0 - cos_pitch) / 2.0;
        let count = flat.len();
        shown.points.clear();
        for (i, around) in self.around.iter().enumerate() {
            let own = flat[i];
            let sideways = flat[(count + count / 2 - i) % count];
            let upside_down = flat[(count - i) % count];
            let both = flat[(i + count / 2) % count];
            let upright = own + (sideways - own) * swap_sides;
            let turned = upside_down + (both - upside_down) * swap_sides;
            let far = upright + (turned - upright) * swap_ends;
            let [x, y] = [far * around[0] * shown.wide, far * around[1] * shown.high];
            shown.points.push([x, y]);
            out.body.add(face.centre[0] + x, face.centre[1] + y);
        }
        out.body.close();
        out.near.opacity = 0.0;
        let place = Place {
            x: face.centre[0] + (face.ball.centre[0] - face.centre[0]) * cos_yaw,
            y: face.centre[1] + (face.ball.centre[1] - face.centre[1]) * cos_pitch - pose.rise,
            radius_y: face.ball.radii[1],
            limit: Some(&self.outline),
        };
        draw_eyes(rig, face, &mut out.eyes, art, pose, place);
    }
}

/// Both sides of an outline that the file holds as its right half, from the top to the bottom. A whole one is even.
fn whole_outline(stored: Vec<f64>) -> Vec<f64> {
    if stored.len().is_multiple_of(2) {
        return stored;
    }
    let count = 2 * (stored.len() - 1);
    let side = |i: usize| {
        let from_top = (i + count / 4) % count;
        stored[from_top.min(count - from_top)]
    };
    (0..count).map(side).collect()
}

impl Outline {
    /// Moves a point to the inner edge of the rim when it is outside it, and says whether it was inside. Seen from the
    /// centre the outline is one distance per direction, so pulling a point straight in clips a contour to it: the part
    /// outside folds onto the rim's inner edge and covers nothing. A disc as wide as the rim around the point may touch
    /// the outline, never cross it, so the rim is as wide at a slope or a notch as anywhere.
    pub(crate) fn hold(&self, x: f64, y: f64) -> (f64, f64, bool) {
        let across = x - self.centre[0];
        let down = y - self.centre[1];
        let length = (across * across + down * down).sqrt();
        if length == 0.0 {
            return (x, y, true);
        }
        let count = self.points.len();
        let angle = (down / self.high).atan2(across / self.wide);
        let from = ((angle / self.sector).floor() + count as f64) as usize;
        let mut edge = length;
        for i in from - RIM_POINTS..=from + RIM_POINTS + 1 {
            let [px, py] = self.points[i % count];
            let along = (px * across + py * down) / length;
            // Most of the outline is too far out to matter.
            if along - RIM >= edge {
                continue;
            }
            let beside = (px * down - py * across) / length;
            let room = RIM * RIM - beside * beside;
            if room > 0.0 {
                edge = edge.min(along - room.sqrt());
            }
        }
        if edge >= length {
            return (x, y, true);
        }
        (
            self.centre[0] + across * (edge / length),
            self.centre[1] + down * (edge / length),
            false,
        )
    }
}
