// Parity-Pair: packages/bot-face/src/engine/member.ts
//! A member bot's head: its flat outline puffed up to a depth. Turning narrows it to that depth and swaps the sides
//! once it shows its back.

use std::f64::consts::PI;

use crate::eyes::{Place, draw_eyes};
use crate::goat::directions;
use crate::math::RAD;
use crate::picture::FaceFrame;
use crate::pose::FacePose;
use crate::rig::{Art, Member, Rig};

pub(crate) struct MemberHead {
    member: &'static Member,
    /// Distance from the centre in each direction, seen from the front.
    flat: Vec<f64>,
    around: Vec<[f64; 2]>,
    outline: Outline,
}

/// The outline of the picture being made: its distance from the centre in each direction.
pub(crate) struct Outline {
    centre: [f64; 2],
    reach: Vec<f64>,
    wide: f64,
    high: f64,
    /// The angle between two directions, and its sine.
    sector: f64,
    sector_sine: f64,
}

impl MemberHead {
    pub(crate) fn new(member: &'static Member) -> Self {
        let flat: Vec<f64> = member.outline.groups().map(|[far]| far).collect();
        let count = flat.len();
        let sector = 2.0 * PI / count as f64;
        Self {
            member,
            flat,
            around: directions(count),
            outline: Outline {
                centre: member.face.centre,
                reach: Vec::with_capacity(count),
                wide: 1.0,
                high: 1.0,
                sector,
                sector_sine: sector.sin(),
            },
        }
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
        shown.reach.clear();
        for (i, around) in self.around.iter().enumerate() {
            let own = flat[i];
            let sideways = flat[(count + count / 2 - i) % count];
            let upside_down = flat[(count - i) % count];
            let both = flat[(i + count / 2) % count];
            let upright = own + (sideways - own) * swap_sides;
            let turned = upside_down + (both - upside_down) * swap_sides;
            let far = upright + (turned - upright) * swap_ends;
            shown.reach.push(far);
            out.body.add(
                face.centre[0] + far * around[0] * shown.wide,
                face.centre[1] + far * around[1] * shown.high,
            );
        }
        out.body.close();
        out.near.opacity = 0.0;
        let place = Place {
            x: face.centre[0] + (face.ball.centre[0] - face.centre[0]) * cos_yaw,
            y: face.centre[1] + (face.ball.centre[1] - face.centre[1]) * cos_pitch,
            radius_y: face.ball.radii[1],
            limit: Some(&self.outline),
        };
        draw_eyes(rig, face, &mut out.eyes, art, pose, place);
    }
}

impl Outline {
    /// Moves a point onto the outline when it is outside, and says whether it was inside. Seen from the centre the
    /// outline is one distance per direction, so pulling a point straight in clips a contour to it: the part outside
    /// folds onto the outline and covers nothing.
    pub(crate) fn hold(&self, x: f64, y: f64) -> (f64, f64, bool) {
        let count = self.reach.len();
        let sector = self.sector;
        let across = (x - self.centre[0]) / self.wide;
        let down = (y - self.centre[1]) / self.high;
        let length = (across * across + down * down).sqrt();
        if length == 0.0 {
            return (x, y, true);
        }
        let mut angle = down.atan2(across);
        if angle < 0.0 {
            angle += 2.0 * PI;
        }
        let from = ((angle / sector) as usize).min(count - 1);
        let into = angle - from as f64 * sector;
        let a = self.reach[from];
        let b = self.reach[(from + 1) % count];
        // Where the ray meets the straight line between the two outline points.
        let edge = a * b * self.sector_sine / (a * into.sin() + b * (sector - into).sin());
        if length <= edge {
            return (x, y, true);
        }
        (
            self.centre[0] + (x - self.centre[0]) * (edge / length),
            self.centre[1] + (y - self.centre[1]) * (edge / length),
            false,
        )
    }
}
