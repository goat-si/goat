// Parity-Pair: packages/bot-face/src/engine/goat.ts
//! GOAT's head: a ball with solid horns and ears that pass in front of it and behind it.

use std::f64::consts::PI;

use crate::eyes::{Place, draw_eyes};
use crate::math::{RAD, clamp};
use crate::picture::FaceFrame;
use crate::pose::FacePose;
use crate::rig::{Art, Goat, PARTS, Part, Rig};

/// Cosine and sine of `count` equal angles from 0.
pub(crate) fn directions(count: usize) -> Vec<[f64; 2]> {
    (0..count)
        .map(|i| {
            let angle = 2.0 * PI * i as f64 / count as f64;
            [angle.cos(), angle.sin()]
        })
        .collect()
}

/// A ball that gives a horn or an ear thickness.
struct Ball {
    at: [f64; 2],
    z: f64,
    radius: f64,
}

/// A horn or an ear in shares of the head radii, y up.
struct Solid {
    part: &'static Part,
    flat: Vec<[f64; 2]>,
    balls: Vec<Ball>,
    pivot: [f64; 2],
}

pub(crate) struct GoatHead {
    goat: &'static Goat,
    solids: Vec<Solid>,
    around: Vec<[f64; 2]>,
    body_around: Vec<[f64; 2]>,
    /// Drawn x, y and radius of a part's balls.
    drawn: Vec<[f64; 3]>,
}

/// How the head is turned for the picture being made.
struct Turned {
    goat: &'static Goat,
    sin_yaw: f64,
    cos_yaw: f64,
    sin_pitch: f64,
    cos_pitch: f64,
    radius_y: f64,
}

impl GoatHead {
    pub(crate) fn new(goat: &'static Goat) -> Self {
        let share = |x: f64, y: f64| {
            [
                (x - goat.face.centre[0]) / goat.radii[0],
                (goat.face.centre[1] - y) / goat.radii[1],
            ]
        };
        let solids = PARTS.iter().map(|part| Solid {
            part,
            flat: part.points.groups().map(|[x, y]| share(x, y)).collect(),
            balls: {
                let ball = |[x, y, z, radius]: [f64; 4]| Ball {
                    at: share(x, y),
                    z,
                    radius,
                };
                part.balls.groups().map(ball).collect()
            },
            pivot: share(part.pivot[0], part.pivot[1]),
        });
        Self {
            goat,
            solids: solids.collect(),
            around: directions(goat.ball_points),
            body_around: directions(goat.body_points),
            drawn: Vec::new(),
        }
    }

    pub(crate) fn draw(&mut self, rig: &Rig, out: &mut FaceFrame, art: &Art, pose: &FacePose) {
        let goat = self.goat;
        let [cx, cy] = goat.face.centre;
        let [rx, ry] = goat.radii;
        let (sin_yaw, cos_yaw) = (pose.head_yaw * RAD).sin_cos();
        let (sin_pitch, cos_pitch) = (pose.head_pitch * RAD).sin_cos();
        // The head is deeper than it is high by the difference of its radii, so a nod changes its height.
        let high = ry * cos_pitch;
        let deep = rx * sin_pitch;
        let turned = Turned {
            goat,
            sin_yaw,
            cos_yaw,
            sin_pitch,
            cos_pitch,
            radius_y: (high * high + deep * deep).sqrt(),
        };

        let mut nearest = 0.0_f64;
        for solid in &self.solids {
            nearest =
                nearest.max(turned.draw_part(out, solid, &self.around, &mut self.drawn, pose));
        }
        out.near.opacity = clamp(
            (nearest - goat.near_depth) * goat.near_gain,
            0.0,
            goat.near_max,
        );

        for [across, down] in &self.body_around {
            out.body.add(cx + rx * across, cy + turned.radius_y * down);
        }
        out.body.close();
        // The eyes lie on the head itself, so its edge is their limit.
        let place = Place {
            x: cx,
            y: cy,
            radius_y: turned.radius_y,
            limit: None,
        };
        draw_eyes(rig, &goat.face, &mut out.eyes, art, pose, place);
    }
}

impl Turned {
    /// Draws the outline of a part's balls and its flat outline, and returns its depth, or 0 when it is not near.
    fn draw_part(
        &self,
        out: &mut FaceFrame,
        solid: &Solid,
        around: &[[f64; 2]],
        drawn: &mut Vec<[f64; 3]>,
        pose: &FacePose,
    ) -> f64 {
        let part = solid.part;
        let flap = match (part.ear, part.side < 0.0) {
            (false, _) => 0.0,
            (true, true) => pose.flap_left,
            (true, false) => pose.flap_right,
        };
        let bend = flap * RAD * part.side;
        let mut depth = 0.0;
        drawn.clear();
        for ball in &solid.balls {
            let [x, y, z] = self.turn(solid, ball.at, ball.z, bend);
            drawn.push([x, y, ball.radius]);
            depth += z / solid.balls.len() as f64;
        }
        let layer = if depth < self.goat.back_depth {
            &mut out.back
        } else {
            &mut out.front
        };
        // The outer edge in each direction is the ball that reaches furthest that way.
        for &[dx, dy] in around {
            let mut reach = f64::NEG_INFINITY;
            let mut best = [0.0; 3];
            for ball in drawn.iter() {
                let far = ball[0] * dx + ball[1] * dy + ball[2];
                if far > reach {
                    reach = far;
                    best = *ball;
                }
            }
            layer.add(best[0] + best[2] * dx, best[1] + best[2] * dy);
        }
        layer.close();
        for &at in &solid.flat {
            let [x, y, _] = self.turn(solid, at, part.z, bend);
            layer.add(x, y);
        }
        layer.close();
        if depth <= self.goat.near_depth {
            return 0.0;
        }
        out.near.copy_last(layer, 2);
        depth
    }

    /// Bends a point of an ear, turns it with the head and gives its place on screen and its depth.
    fn turn(&self, solid: &Solid, [mut x, mut y]: [f64; 2], z: f64, bend: f64) -> [f64; 3] {
        let goat = self.goat;
        let [rx, ry] = goat.radii;
        if bend != 0.0 {
            let outward = (x - solid.pivot[0]) * rx;
            let upward = (y - solid.pivot[1]) * ry;
            let share = clamp(solid.part.side * outward / goat.ear_reach, 0.0, 1.0);
            let (sin, cos) = (bend * share).sin_cos();
            x = solid.pivot[0] + (outward * cos - upward * sin) / rx;
            y = solid.pivot[1] + (outward * sin + upward * cos) / ry;
        }
        let height = y * self.cos_pitch + z * self.sin_pitch;
        let depth = z * self.cos_pitch - y * self.sin_pitch;
        [
            goat.face.centre[0] + rx * (x * self.cos_yaw + depth * self.sin_yaw),
            goat.face.centre[1] - self.radius_y * height,
            depth * self.cos_yaw - x * self.sin_yaw,
        ]
    }
}
