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

/// Two points this close to equally far in a direction count as equal and the first one wins, so rounding decides nothing.
const TIE: f64 = 1e-9;

/// How many neighbours on each side a point of the line around a part is averaged with.
const SOFT: usize = 2;

/// A point of a part's flat outline, or a ball that gives the part thickness.
struct Ball {
    at: [f64; 2],
    z: f64,
    /// 0 for a point of the flat outline.
    radius: f64,
}

/// A horn or an ear in shares of the head radii, y up.
struct Solid {
    part: &'static Part,
    /// The points of the flat outline, then the balls.
    balls: Vec<Ball>,
    pivot: [f64; 2],
}

pub(crate) struct GoatHead {
    goat: &'static Goat,
    solids: Vec<Solid>,
    around: Vec<[f64; 2]>,
    /// Drawn x, y and radius of a part's points and balls.
    drawn: Vec<[f64; 3]>,
    /// The furthest point of a part in each direction.
    edge: Vec<[f64; 2]>,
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
            balls: {
                let ball = |[x, y, z, radius]: [f64; 4]| Ball {
                    at: share(x, y),
                    z,
                    radius,
                };
                let flat = part.points.groups().map(|[x, y]| [x, y, part.z, 0.0]);
                flat.chain(part.balls.groups()).map(ball).collect()
            },
            pivot: share(part.pivot[0], part.pivot[1]),
        });
        Self {
            goat,
            solids: solids.collect(),
            around: directions(goat.body_points),
            drawn: Vec::new(),
            edge: Vec::new(),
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
            let lines = (&mut self.drawn, &mut self.edge);
            nearest = nearest.max(turned.draw_part(out, solid, &self.around, lines, pose));
        }
        out.near.opacity = clamp(
            (nearest - goat.near_depth) * goat.near_gain,
            0.0,
            goat.near_max,
        );

        for [across, down] in &self.around {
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
    /// Draws one line around a part's flat outline and its balls, and returns its depth, or 0 when it is not near.
    ///
    /// The line is the furthest edge in each direction, so it never has a dent: an ear that bends folds its flat outline,
    /// and an ear that turns shows balls on both sides of it. Averaging neighbours spreads a small corner over the edges
    /// beside it and keeps a sharp tip.
    fn draw_part(
        &self,
        out: &mut FaceFrame,
        solid: &Solid,
        around: &[[f64; 2]],
        (drawn, edge): (&mut Vec<[f64; 3]>, &mut Vec<[f64; 2]>),
        pose: &FacePose,
    ) -> f64 {
        let part = solid.part;
        let flap = match (part.ear, part.side < 0.0) {
            (false, _) => 0.0,
            (true, true) => pose.flap_left,
            (true, false) => pose.flap_right,
        };
        let bend = flap * RAD * part.side;
        let thick = part.balls.groups::<4>().len() as f64;
        let mut depth = 0.0;
        drawn.clear();
        for ball in &solid.balls {
            let [x, y, z] = self.turn(solid, ball.at, ball.z, bend);
            drawn.push([x, y, ball.radius]);
            if ball.radius > 0.0 {
                depth += z / thick;
            }
        }
        let layer = if depth < self.goat.back_depth {
            &mut out.back
        } else {
            &mut out.front
        };
        edge.clear();
        for &[dx, dy] in around {
            let mut reach = f64::NEG_INFINITY;
            let mut best = [0.0; 3];
            for ball in drawn.iter() {
                let far = ball[0] * dx + ball[1] * dy + ball[2];
                if far > reach + TIE {
                    reach = far;
                    best = *ball;
                }
            }
            edge.push([best[0] + best[2] * dx, best[1] + best[2] * dy]);
        }
        let width = 2 * SOFT + 1;
        for i in 0..edge.len() {
            let mut sum = [0.0; 2];
            for near in 0..width {
                let [x, y] = edge[(i + near + edge.len() - SOFT) % edge.len()];
                sum = [sum[0] + x, sum[1] + y];
            }
            layer.add(sum[0] / width as f64, sum[1] / width as f64);
        }
        layer.close();
        if depth <= self.goat.near_depth {
            return 0.0;
        }
        out.near.copy_last(layer);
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
