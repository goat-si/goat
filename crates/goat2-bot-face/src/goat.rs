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

/// A ball in the row that fills a part.
struct Ball {
    at: [f64; 2],
    z: f64,
    radius: f64,
    /// How freely it hangs, 0 to 1.
    free: f64,
}

/// A horn or an ear in shares of the head radii, y up.
struct Solid {
    part: &'static Part,
    balls: Vec<Ball>,
    pivot: [f64; 2],
}

/// The ball of an ear that was bent last, where it went and by how much it was turned.
struct Bent<'a> {
    ball: &'a Ball,
    at: [f64; 2],
    angle: f64,
}

/// The edge of a ball of radius 1 as the head is turned.
struct Edge {
    direction: [f64; 2],
    /// Its furthest point in this direction, and how far that is.
    at: [f64; 2],
    far: f64,
}

/// The directions in which a ball reaches further than another, and how many they are.
#[derive(Default)]
struct Reach {
    further: Vec<bool>,
    count: usize,
}

impl Reach {
    fn set(&mut self, edge: &[Edge], ball: [f64; 3], next: [f64; 3]) {
        let [x, y, radius]: [f64; 3] = std::array::from_fn(|k| next[k] - ball[k]);
        self.further.clear();
        self.further.extend(
            edge.iter().map(|edge| {
                x * edge.direction[0] + y * edge.direction[1] + radius * edge.far > TIE
            }),
        );
        self.count = self.further.iter().filter(|further| **further).count();
    }
}

/// What drawing a part needs for a moment, kept so a steady face allocates nothing.
#[derive(Default)]
struct Scratch {
    /// Drawn x, y and radius of the balls.
    drawn: Vec<[f64; 3]>,
    /// For the piece being drawn, and for the one after it.
    ahead: Reach,
    after: Reach,
}

pub(crate) struct GoatHead {
    goat: &'static Goat,
    solids: Vec<Solid>,
    around: Vec<[f64; 2]>,
    edge: Vec<Edge>,
    scratch: Scratch,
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
            balls: part
                .balls
                .groups()
                .map(|[x, y, z, radius, free]| Ball {
                    at: share(x, y),
                    z,
                    radius,
                    free,
                })
                .collect(),
            pivot: share(part.pivot[0], part.pivot[1]),
        });
        Self {
            goat,
            solids: solids.collect(),
            around: directions(goat.body_points),
            edge: Vec::new(),
            scratch: Scratch::default(),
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

        turned.turn_balls(&self.around, &mut self.edge);
        let mut nearest = 0.0_f64;
        for solid in &self.solids {
            nearest =
                nearest.max(turned.draw_part(out, solid, &self.edge, &mut self.scratch, pose));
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
    /// The balls are flat from front to back, so they get narrower as the head turns, but never as thin as a sheet.
    fn turn_balls(&self, around: &[[f64; 2]], edge: &mut Vec<Edge>) {
        let flat = 1.0 - self.goat.thickness * self.goat.thickness;
        // The way from back to front, on screen.
        let zx = self.cos_pitch * self.sin_yaw;
        let zy = -self.sin_pitch;
        edge.clear();
        edge.extend(around.iter().map(|&[dx, dy]| {
            let along = dx * zx + dy * zy;
            let far = (1.0 - flat * along * along).sqrt();
            let at = [
                (dx - flat * along * zx) / far,
                (dy - flat * along * zy) / far,
            ];
            Edge {
                direction: [dx, dy],
                at,
                far,
            }
        }));
    }

    /// Draws a part as one piece for every two neighbours in its row of balls, the shape a band around the two would have,
    /// and returns its depth, or 0 when it is not near.
    ///
    /// One fill joins the pieces. A part keeps the hollow sides of its outline this way, however it is bent or turned.
    fn draw_part(
        &self,
        out: &mut FaceFrame,
        solid: &Solid,
        edge: &[Edge],
        scratch: &mut Scratch,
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
        let mut weight = 0.0;
        let Scratch {
            drawn,
            ahead,
            after,
        } = scratch;
        drawn.clear();
        let mut before = None;
        for ball in &solid.balls {
            let [x, y, z] = self.turn(solid, ball, bend, &mut before);
            drawn.push([x, y, ball.radius]);
            let share = ball.radius * ball.radius * ball.free;
            depth += z * share;
            weight += share;
        }
        depth /= weight;
        let layer = if depth < self.goat.back_depth {
            &mut out.back
        } else {
            &mut out.front
        };
        let near = depth > self.goat.near_depth;
        if part.ear {
            // One more piece from the root of an ear fills the hollow below it. It reaches further out as the ear hangs
            // down, or the inner side of the bend would be a crease.
            let [short, long] = self.goat.fill.map(|i| drawn[i]);
            let share = (-bend * part.side - self.goat.fill_from) / self.goat.fill_over;
            let share = clamp(share, 0.0, 1.0);
            drawn.push(std::array::from_fn(|k| {
                short[k] + (long[k] - short[k]) * share
            }));
        }
        let (balls, count) = (solid.balls.len(), edge.len());
        ahead.set(edge, drawn[0], drawn[1]);
        for b in 1..drawn.len() {
            let from = if b < balls { b - 1 } else { 0 };
            if from == 0 && b > 1 {
                ahead.set(edge, drawn[0], drawn[b]);
            }
            let goes_on = b + 1 < balls;
            if goes_on {
                after.set(edge, drawn[b], drawn[b + 1]);
            }
            // The piece before covers the round back of this one and the piece after it the round front, so only the sides
            // are drawn. A piece that lies inside one of the two adds nothing, and three points stand for it. The first
            // piece and the ends of a row are drawn whole.
            let inside = b > 1
                && (ahead.count == 0 || (ahead.count == count && goes_on && after.count == count));
            let front = goes_on && after.count > 0 && after.count < count;
            for (i, Edge { at, .. }) in edge.iter().enumerate() {
                let next = ahead.further[i];
                let (left, right) = ((i + count - 1) % count, (i + 1) % count);
                let side = ahead.further[left] != next || ahead.further[right] != next;
                let covered = if next {
                    front && after.further[left] && after.further[i] && after.further[right]
                } else {
                    b > 1
                };
                let hidden = if inside {
                    i * 3 % count > 0
                } else {
                    covered && !side
                };
                if !hidden {
                    let [x, y, size] = drawn[if next { b } else { from }];
                    layer.add(x + size * at[0], y + size * at[1]);
                }
            }
            layer.close();
            if near {
                out.near.copy_last(layer);
            }
            std::mem::swap(ahead, after);
        }
        if near { depth } else { 0.0 }
    }

    /// Bends a ball of an ear, down by its own share and up evenly, turns it with the head and gives its place on screen and
    /// its depth. The row bends like a spine, each step from the ball before it, so the outer side stays a round curve.
    fn turn<'a>(
        &self,
        solid: &Solid,
        ball: &'a Ball,
        bend: f64,
        before: &mut Option<Bent<'a>>,
    ) -> [f64; 3] {
        let ([mut x, mut y], z) = (ball.at, ball.z);
        let goat = self.goat;
        let [rx, ry] = goat.radii;
        if bend != 0.0 {
            let side = solid.part.side;
            let share = if bend * side < 0.0 {
                ball.free
            } else {
                clamp(side * (x - solid.pivot[0]) * rx / goat.ear_reach, 0.0, 1.0)
            };
            let angle = bend * share;
            if let Some(last) = before {
                let across = (x - last.ball.at[0]) * rx;
                let up = (y - last.ball.at[1]) * ry;
                let (sin, cos) = ((angle + last.angle) / 2.0).sin_cos();
                x = last.at[0] + (across * cos - up * sin) / rx;
                y = last.at[1] + (across * sin + up * cos) / ry;
            }
            *before = Some(Bent {
                ball,
                at: [x, y],
                angle,
            });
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
