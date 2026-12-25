// Parity-Pair: packages/bot-face/src/engine/rig.ts
//! The shared face data, `packages/bot-face/rig/face-rig.json`. The TypeScript engine reads the same file, and
//! `packages/bot-face/src/engine/rig.ts` explains every field, its unit and its formula.
//!
//! `build.rs` writes the file as constants of the types here. Lists live in a few flat tables and are named by where they
//! start, because every slice in a constant would cost the phone library a relocation.

use crate::state::FaceState;

// discipline-allow: suppression-reason a designer may well pick 0.318, and that is not 1/pi
#[allow(clippy::approx_constant)]
mod tables {
    use super::*;
    include!(concat!(env!("OUT_DIR"), "/rig_tables.rs"));
}
use tables::{BAG, CUES, KEYS, NUMBERS};
pub(crate) use tables::{GESTURES, MEMBERS, PARTS, SHAPES, SIZES, TAPS};

pub(crate) fn rig() -> &'static Rig {
    &tables::RIG
}

/// A part of one of the flat tables.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: u16,
    count: u16,
}

impl Span {
    fn of<T>(self, table: &'static [T]) -> &'static [T] {
        let start = usize::from(self.start);
        &table[start..start + usize::from(self.count)]
    }
}

/// The tables hold thousandths. Dividing gives exactly the number in the file.
fn number(thousandths: impl Into<f64>) -> f64 {
    thousandths.into() / 1000.0
}

/// A list of numbers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Numbers(Span);

impl Numbers {
    /// The numbers one by one, or for points two by two.
    pub(crate) fn groups<const N: usize>(self) -> impl ExactSizeIterator<Item = [f64; N]> {
        let (groups, _) = self.0.of(&NUMBERS).as_chunks::<N>();
        groups.iter().map(|group| group.map(number))
    }

    /// Point i of a list of points.
    pub(crate) fn point(self, i: usize) -> [f64; 2] {
        let (points, _) = self.0.of(&NUMBERS).as_chunks::<2>();
        points[i].map(number)
    }
}

/// `[time, value]` keys, eased between and held before and after.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Track(Span);

impl Track {
    /// The value at a time in seconds.
    pub(crate) fn at(self, time: f64) -> f64 {
        for pair in self.0.of(&KEYS).windows(2) {
            let ([from_time, from], [to_time, to]) = (pair[0].map(number), pair[1].map(number));
            if time <= from_time {
                return from;
            }
            if time <= to_time {
                let share = (time - from_time) / (to_time - from_time);
                return from + (to - from) * share * share * (3.0 - 2.0 * share);
            }
        }
        self.keys().last().map_or(0.0, |key| key[1])
    }

    pub(crate) fn keys(self) -> impl DoubleEndedIterator<Item = [f64; 2]> {
        self.0.of(&KEYS).iter().map(|key| key.map(number))
    }

    /// The time of the last key.
    pub(crate) fn end(self) -> f64 {
        self.keys().next_back().map_or(0.0, |key| key[0])
    }
}

/// Things that happen at their times.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cues(Span);

impl Cues {
    pub(crate) const NONE: Self = Self(Span { start: 0, count: 0 });

    pub(crate) fn list(self) -> &'static [Cue] {
        self.0.of(&CUES)
    }
}

/// What a state draws from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bag(Span);

impl Bag {
    pub(crate) fn entries(self) -> &'static [BagEntry] {
        self.0.of(&BAG)
    }
}

/// Smallest and largest value.
pub(crate) type Range = [f64; 2];
/// Frequency and damping.
pub(crate) type SpringShape = [f64; 2];

/// One entry for each [FaceState], at `state as usize`.
pub(crate) type ByState<T> = [T; 8];
/// One entry for each [MoveName], at `name as usize`.
pub(crate) type ByMove<T> = [T; 13];

#[derive(Debug)]
pub(crate) struct Rig {
    pub(crate) steps_per_second: f64,
    pub(crate) max_motion_ms: f64,
    pub(crate) max_rest_ms: f64,
    pub(crate) goat: Goat,
    /// Thickness of a member shape against its width.
    pub(crate) member_depth: f64,
    pub(crate) art: ByState<Art>,
    /// The same for member shapes, which draw some states differently.
    pub(crate) member_art: ByState<Art>,
    pub(crate) moves: ByMove<Move>,
    /// The move a member shape plays for each.
    pub(crate) member_moves: ByMove<MoveName>,
    pub(crate) states: ByState<StateMotion>,
    pub(crate) calm_after: f64,
    pub(crate) full_turn_gap: f64,
    pub(crate) blink: Blink,
    pub(crate) follow: Follow,
    pub(crate) ears: Ears,
    pub(crate) springs: Springs,
    pub(crate) touch: Touch,
}

/// The moves a client can ask for, plus the ones the engine puts in their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveName {
    Inspect,
    Spin,
    Flip,
    Headbutt,
    Hop,
    Nod,
    Shake,
    Flick,
    Wake,
    Bump,
    Shiver,
    WakeShiver,
    WakeLids,
}

/// The ellipsoid the eyes and the mouth lie on.
#[derive(Debug)]
pub(crate) struct Ball {
    pub(crate) centre: [f64; 2],
    pub(crate) radii: [f64; 2],
}

/// Placement shared by GOAT and the member shapes.
#[derive(Debug)]
pub(crate) struct Face {
    pub(crate) eyes: [[f64; 2]; 2],
    pub(crate) round_scale: f64,
    pub(crate) ball: Ball,
    /// How far the mouth moves up the face as the bot looks down, in units at a right angle. 0 for most shapes.
    pub(crate) mouth_lift: f64,
    pub(crate) roll_centre: [f64; 2],
    pub(crate) ground_y: f64,
    pub(crate) centre: [f64; 2],
}

#[derive(Debug)]
pub(crate) struct Goat {
    pub(crate) face: Face,
    pub(crate) radii: [f64; 2],
    pub(crate) body_points: usize,
    pub(crate) thickness: f64,
    pub(crate) ear_reach: f64,
    pub(crate) fill: [usize; 2],
    pub(crate) fill_from: f64,
    pub(crate) fill_over: f64,
    pub(crate) back_depth: f64,
    pub(crate) near_depth: f64,
    pub(crate) near_gain: f64,
    pub(crate) near_max: f64,
}

/// A horn or an ear.
#[derive(Debug)]
pub(crate) struct Part {
    pub(crate) side: f64,
    pub(crate) ear: bool,
    pub(crate) pivot: [f64; 2],
    /// x, y, depth and radius of each ball in the row that fills the part, and how freely it hangs.
    pub(crate) balls: Numbers,
}

#[derive(Debug)]
pub(crate) struct Member {
    pub(crate) face: Face,
    /// Distances from the centre. An odd number of them is the right half of a mirrored outline, from the top to the
    /// bottom.
    pub(crate) outline: Numbers,
    /// How far eyes and mouth stand higher in a state.
    pub(crate) rise: ByState<f64>,
}

#[derive(Debug)]
pub(crate) struct Art {
    pub(crate) left: Eye,
    pub(crate) right: Eye,
    pub(crate) mouth: Option<Mouth>,
    pub(crate) opacity: f64,
}

#[derive(Debug)]
pub(crate) struct Eye {
    pub(crate) points: Numbers,
    /// Absent for an eye that never changes size.
    pub(crate) round: Option<Numbers>,
    pub(crate) pivot: [f64; 2],
}

#[derive(Debug)]
pub(crate) struct Mouth {
    pub(crate) points: Numbers,
    pub(crate) pivot: [f64; 2],
    pub(crate) breath: bool,
}

/// One thing that happens at a time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cue {
    pub(crate) at: f64,
    pub(crate) yaw: Option<Range>,
    pub(crate) pitch: Option<Range>,
    pub(crate) tilt: Option<f64>,
    pub(crate) round: Option<bool>,
    pub(crate) home: bool,
    pub(crate) play: Option<MoveName>,
    /// Plays instead when the last move was a big one.
    pub(crate) after_big: Option<MoveName>,
}

impl Cue {
    /// Back to the state's pose.
    pub(crate) fn home_at(at: f64) -> Self {
        Self {
            at,
            yaw: None,
            pitch: None,
            tilt: None,
            round: None,
            home: true,
            play: None,
            after_big: None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Gesture {
    pub(crate) len: Range,
    pub(crate) mirror: bool,
    pub(crate) home: bool,
    pub(crate) cues: Cues,
}

#[derive(Debug)]
pub(crate) struct Move {
    pub(crate) len: f64,
    pub(crate) full_turn: bool,
    /// By itself a face never plays two of these with nothing small between them.
    pub(crate) big: bool,
    pub(crate) yaw: Option<Track>,
    pub(crate) pitch: Option<Track>,
    pub(crate) roll: Option<Track>,
    pub(crate) ty: Option<Track>,
    pub(crate) sq: Option<Track>,
    pub(crate) zoom: Option<Track>,
    pub(crate) round: Option<Track>,
    pub(crate) lid: Option<Track>,
    pub(crate) gaze: Cues,
    pub(crate) blink: Numbers,
    pub(crate) ear_kick: Option<[f64; 3]>,
}

#[derive(Debug)]
pub(crate) struct StateMotion {
    pub(crate) blink: bool,
    pub(crate) aware: bool,
    pub(crate) pose: Pose,
    pub(crate) rest_pose: bool,
    pub(crate) bob: Option<Bob>,
    pub(crate) breath: Option<Breath>,
    /// Where there are several lists the face picks another one each time.
    pub(crate) enter: &'static [Cues],
    pub(crate) bag: Bag,
    pub(crate) order: Order,
    pub(crate) first: Range,
    pub(crate) pause: Range,
    pub(crate) calm_pause: f64,
}

/// One thing a state draws: a move, or an entry of [GESTURES].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BagEntry {
    Move(MoveName),
    Gesture(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    Shuffle,
    Loop,
}

/// Where the face settles.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pose {
    pub(crate) gaze_pitch: f64,
    pub(crate) head_pitch: f64,
    pub(crate) roll: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
    pub(crate) flap: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Bob {
    pub(crate) hz: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Breath {
    pub(crate) count: f64,
    pub(crate) period: f64,
    pub(crate) gaze_pitch: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
}

#[derive(Debug)]
pub(crate) struct Blink {
    pub(crate) lid: Track,
    pub(crate) first: Range,
    pub(crate) every: Range,
    pub(crate) double_chance: f64,
    pub(crate) double_after: f64,
    pub(crate) gaze_jump: f64,
    pub(crate) swap_at: f64,
    pub(crate) mouth: f64,
}

#[derive(Debug)]
pub(crate) struct Follow {
    pub(crate) head_yaw: f64,
    pub(crate) head_pitch: f64,
    pub(crate) roll: f64,
    pub(crate) tx: f64,
    pub(crate) lead: f64,
    pub(crate) lead_yaw: f64,
    pub(crate) squash_widen: f64,
}

#[derive(Debug)]
pub(crate) struct Ears {
    pub(crate) lift: [f64; 3],
    pub(crate) turn: [f64; 2],
    pub(crate) gaze: f64,
    pub(crate) limit: Range,
}

#[derive(Debug)]
pub(crate) struct Springs {
    pub(crate) gaze_yaw: SpringShape,
    pub(crate) gaze_pitch: SpringShape,
    pub(crate) head: SpringShape,
    pub(crate) tx: SpringShape,
    pub(crate) ty: SpringShape,
    pub(crate) sq: SpringShape,
    pub(crate) zoom: SpringShape,
    pub(crate) round: SpringShape,
    pub(crate) ear_left: SpringShape,
    pub(crate) ear_right: SpringShape,
    pub(crate) drag_yaw: SpringShape,
    pub(crate) drag_pitch: SpringShape,
}

#[derive(Debug)]
pub(crate) struct Touch {
    pub(crate) look: [f64; 3],
    pub(crate) drag_turn: f64,
    pub(crate) drag_pitch: f64,
    pub(crate) drag_smooth: f64,
    pub(crate) drag_min_ms: f64,
    pub(crate) drag_stale_ms: f64,
    pub(crate) drag_max_speed: f64,
    pub(crate) drag_coast: f64,
    pub(crate) tap_gap_ms: f64,
    pub(crate) dizzy_taps: u32,
    pub(crate) dizzy: Cues,
    pub(crate) pause_after: f64,
}

#[derive(Debug)]
pub(crate) struct SizeRule {
    pub(crate) min_px: f64,
    pub(crate) fps: u32,
    pub(crate) touch: bool,
    pub(crate) turn: f64,
    pub(crate) jump: f64,
    pub(crate) breath_mouth: bool,
    pub(crate) replace: ByMove<MoveName>,
    pub(crate) bounds: [f64; 4],
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn numbers(value: &Value) -> Vec<f64> {
        match value {
            Value::Array(items) => items.iter().flat_map(numbers).collect(),
            value => vec![value.as_f64().expect("a number")],
        }
    }

    fn singles(list: Numbers) -> Vec<f64> {
        list.groups::<1>().flatten().collect()
    }

    /// The outlines, the eyes and the tracks of the moves are, to the last bit, what a JSON parser reads from the file of
    /// this checkout, so the tables are not stale. The golden files cover the rest.
    #[test]
    fn the_tables_hold_the_file() {
        let path = "../../packages/bot-face/rig/face-rig.json";
        let text = std::fs::read_to_string(path).expect("face-rig.json");
        let file: Value = serde_json::from_str(&text).expect("JSON");

        let shapes = file["member"]["shapes"].as_object().expect("shapes");
        assert_eq!(SHAPES.len(), shapes.len());
        for (name, member) in SHAPES.iter().zip(&MEMBERS) {
            assert_eq!(
                singles(member.outline),
                numbers(&shapes[*name]["outline"]),
                "{name}"
            );
            assert_eq!(
                member.face.centre.to_vec(),
                numbers(&shapes[*name]["centre"]),
                "{name}"
            );
        }
        let parts = file["goat"]["parts"].as_array().expect("parts");
        assert_eq!(PARTS.len(), parts.len());
        for (part, file) in PARTS.iter().zip(parts) {
            assert_eq!(singles(part.balls), numbers(&file["balls"]));
        }

        let states = [
            "idle",
            "reading",
            "working",
            "connecting",
            "waiting",
            "failed",
            "finished",
            "sleeping",
        ];
        for (i, state) in states.iter().enumerate() {
            let art = &file["art"][state];
            let member_art = file["memberArt"].get(state).unwrap_or(art);
            for (table, file) in [(&rig().art[i], art), (&rig().member_art[i], member_art)] {
                for (eye, file) in [(&table.left, &file["left"]), (&table.right, &file["right"])] {
                    assert_eq!(singles(eye.points), numbers(&file["points"]), "{state}");
                    let round = file["round"].as_array().map(|_| numbers(&file["round"]));
                    assert_eq!(eye.round.map(singles), round, "{state}");
                }
                let mouth = file["mouth"]
                    .as_object()
                    .map(|mouth| numbers(&mouth["points"]));
                assert_eq!(
                    table.mouth.as_ref().map(|mouth| singles(mouth.points)),
                    mouth,
                    "{state}"
                );
            }
        }

        let names = [
            "inspect",
            "spin",
            "flip",
            "headbutt",
            "hop",
            "nod",
            "shake",
            "flick",
            "wake",
            "bump",
            "shiver",
            "wakeShiver",
            "wakeLids",
        ];
        for (data, name) in rig().moves.iter().zip(names) {
            let tracks = [
                ("yaw", data.yaw),
                ("pitch", data.pitch),
                ("roll", data.roll),
                ("ty", data.ty),
                ("sq", data.sq),
                ("zoom", data.zoom),
                ("round", data.round),
                ("lid", data.lid),
            ];
            for (track, table) in tracks {
                let table = table.map(|track| track.keys().flatten().collect::<Vec<f64>>());
                assert_eq!(
                    table,
                    file["moves"][name].get(track).map(numbers),
                    "{name} {track}"
                );
            }
        }
    }
}
