// Parity-Pair: packages/bot-face/src/engine/rig.ts
//! The shared face data, `packages/bot-face/rig/face-rig.json`. The TypeScript engine reads the same file, and
//! `packages/bot-face/src/engine/rig.ts` explains every field, its unit and its formula.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::de::IntoDeserializer;
use serde::de::value::{Error as ValueError, StrDeserializer};
use serde::{Deserialize, Deserializer};

use crate::state::FaceState;

const RIG_JSON: &str = include_str!("../../../packages/bot-face/rig/face-rig.json");

/// The rig, parsed on first use and kept for the life of the process.
pub(crate) fn rig() -> &'static Rig {
    static RIG: OnceLock<Rig> = OnceLock::new();
    // The file is part of the binary, and the tests below parse it: this cannot fail in a build that passed them.
    RIG.get_or_init(|| serde_json::from_str(RIG_JSON).expect("face-rig.json parses"))
}

/// Smallest and largest value.
pub(crate) type Range = [f64; 2];
/// Frequency and damping.
pub(crate) type SpringShape = [f64; 2];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Rig {
    pub(crate) steps_per_second: f64,
    pub(crate) max_motion_ms: f64,
    pub(crate) max_rest_ms: f64,
    pub(crate) goat: Goat,
    pub(crate) member: Members,
    pub(crate) art: BTreeMap<FaceState, Art>,
    pub(crate) member_art: BTreeMap<FaceState, Art>,
    pub(crate) moves: BTreeMap<MoveName, Move>,
    pub(crate) member_moves: BTreeMap<MoveName, MoveName>,
    pub(crate) gestures: BTreeMap<String, Gesture>,
    pub(crate) states: BTreeMap<FaceState, StateMotion>,
    pub(crate) calm_after: f64,
    pub(crate) full_turn_gap: f64,
    pub(crate) blink: Blink,
    pub(crate) follow: Follow,
    pub(crate) ears: Ears,
    pub(crate) springs: Springs,
    pub(crate) touch: Touch,
    pub(crate) sizes: Vec<SizeRule>,
}

/// The moves a client can ask for, plus the ones the engine puts in their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    Shiver,
    WakeShiver,
    WakeLids,
}

/// `[time, value]` keys, eased between and held before and after.
#[derive(Debug)]
pub(crate) struct Track(pub(crate) Vec<[f64; 2]>);

impl Track {
    /// The value at a time in seconds.
    pub(crate) fn at(&self, time: f64) -> f64 {
        for pair in self.0.windows(2) {
            let ([from_time, from], [to_time, to]) = (pair[0], pair[1]);
            if time <= from_time {
                return from;
            }
            if time <= to_time {
                let share = (time - from_time) / (to_time - from_time);
                return from + (to - from) * share * share * (3.0 - 2.0 * share);
            }
        }
        self.0.last().map_or(0.0, |key| key[1])
    }

    /// The time of the last key.
    pub(crate) fn end(&self) -> f64 {
        self.0.last().map_or(0.0, |key| key[0])
    }
}

impl<'de> Deserialize<'de> for Track {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        pairs(deserializer).map(Track)
    }
}

fn pairs<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<[f64; 2]>, D::Error> {
    let flat = Vec::<f64>::deserialize(deserializer)?;
    let (pairs, rest) = flat.as_chunks::<2>();
    if rest.is_empty() {
        Ok(pairs.to_vec())
    } else {
        Err(serde::de::Error::custom("an odd number of values"))
    }
}

fn maybe_pairs<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<[f64; 2]>>, D::Error> {
    Ok(Option::<Track>::deserialize(deserializer)?.map(|track| track.0))
}

/// The ellipsoid the eyes and the mouth lie on.
#[derive(Debug, Deserialize)]
pub(crate) struct Ball {
    pub(crate) centre: [f64; 2],
    pub(crate) radii: [f64; 2],
}

/// Placement shared by GOAT and the member shapes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Face {
    pub(crate) eyes: [[f64; 2]; 2],
    pub(crate) round_scale: f64,
    pub(crate) ball: Ball,
    pub(crate) roll_centre: [f64; 2],
    pub(crate) ground_y: f64,
    pub(crate) centre: [f64; 2],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Goat {
    #[serde(flatten)]
    pub(crate) face: Face,
    pub(crate) radii: [f64; 2],
    pub(crate) body_points: usize,
    pub(crate) ball_points: usize,
    pub(crate) parts: Vec<Part>,
    pub(crate) ear_reach: f64,
    pub(crate) back_depth: f64,
    pub(crate) near_depth: f64,
    pub(crate) near_gain: f64,
    pub(crate) near_max: f64,
}

/// A horn or an ear.
#[derive(Debug, Deserialize)]
pub(crate) struct Part {
    pub(crate) side: f64,
    pub(crate) ear: bool,
    pub(crate) pivot: [f64; 2],
    #[serde(deserialize_with = "pairs")]
    pub(crate) points: Vec<[f64; 2]>,
    pub(crate) z: f64,
    pub(crate) balls: Vec<[f64; 4]>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Members {
    pub(crate) depth: f64,
    pub(crate) shapes: BTreeMap<String, Member>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Member {
    #[serde(flatten)]
    pub(crate) face: Face,
    pub(crate) outline: Vec<f64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Art {
    pub(crate) left: Eye,
    pub(crate) right: Eye,
    pub(crate) mouth: Option<Mouth>,
    pub(crate) opacity: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Eye {
    #[serde(deserialize_with = "pairs")]
    pub(crate) points: Vec<[f64; 2]>,
    /// Absent for an eye that never changes size.
    #[serde(deserialize_with = "maybe_pairs")]
    pub(crate) round: Option<Vec<[f64; 2]>>,
    pub(crate) pivot: [f64; 2],
}

#[derive(Debug, Deserialize)]
pub(crate) struct Mouth {
    #[serde(deserialize_with = "pairs")]
    pub(crate) points: Vec<[f64; 2]>,
    pub(crate) pivot: [f64; 2],
    pub(crate) breath: bool,
}

/// One thing that happens at a time.
#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Cue {
    pub(crate) at: f64,
    pub(crate) yaw: Option<Range>,
    pub(crate) pitch: Option<Range>,
    pub(crate) tilt: Option<f64>,
    pub(crate) round: Option<bool>,
    #[serde(default)]
    pub(crate) home: bool,
    pub(crate) play: Option<MoveName>,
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
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Gesture {
    pub(crate) len: Range,
    pub(crate) mirror: bool,
    pub(crate) home: bool,
    pub(crate) cues: Vec<Cue>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Move {
    pub(crate) len: f64,
    pub(crate) full_turn: bool,
    pub(crate) yaw: Option<Track>,
    pub(crate) pitch: Option<Track>,
    pub(crate) roll: Option<Track>,
    pub(crate) ty: Option<Track>,
    pub(crate) sq: Option<Track>,
    pub(crate) zoom: Option<Track>,
    pub(crate) round: Option<Track>,
    pub(crate) lid: Option<Track>,
    #[serde(default)]
    pub(crate) gaze: Vec<Cue>,
    #[serde(default)]
    pub(crate) blink: Vec<f64>,
    pub(crate) ear_kick: Option<[f64; 3]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StateMotion {
    pub(crate) blink: bool,
    pub(crate) aware: bool,
    pub(crate) pose: Pose,
    pub(crate) rest_pose: bool,
    pub(crate) bob: Option<Bob>,
    pub(crate) breath: Option<Breath>,
    pub(crate) enter: Vec<Cue>,
    #[serde(deserialize_with = "bag")]
    pub(crate) bag: Vec<BagEntry>,
    pub(crate) order: Order,
    pub(crate) first: Range,
    pub(crate) pause: Range,
    pub(crate) calm_pause: f64,
}

/// One thing a state draws: a move, or a gesture of that name.
#[derive(Debug)]
pub(crate) enum BagEntry {
    Move(MoveName),
    Gesture(String),
}

fn bag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<BagEntry>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    let entry = |name: String| {
        let known: StrDeserializer<'_, ValueError> = name.as_str().into_deserializer();
        match MoveName::deserialize(known) {
            Ok(name) => BagEntry::Move(name),
            Err(_) => BagEntry::Gesture(name),
        }
    };
    Ok(names.into_iter().map(entry).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Order {
    Shuffle,
    Loop,
}

/// Where the face settles.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pose {
    pub(crate) gaze_pitch: f64,
    pub(crate) head_pitch: f64,
    pub(crate) roll: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
    pub(crate) flap: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Bob {
    pub(crate) hz: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Breath {
    pub(crate) count: f64,
    pub(crate) period: f64,
    pub(crate) gaze_pitch: f64,
    pub(crate) ty: f64,
    pub(crate) sq: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Follow {
    pub(crate) head_yaw: f64,
    pub(crate) head_pitch: f64,
    pub(crate) roll: f64,
    pub(crate) tx: f64,
    pub(crate) lead: f64,
    pub(crate) lead_yaw: f64,
    pub(crate) squash_widen: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Ears {
    pub(crate) lift: [f64; 3],
    pub(crate) turn: [f64; 2],
    pub(crate) gaze: f64,
    pub(crate) limit: Range,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Touch {
    pub(crate) look: [f64; 3],
    pub(crate) drag_turn: f64,
    pub(crate) drag_pitch: f64,
    pub(crate) drag_smooth: f64,
    pub(crate) drag_min_ms: f64,
    pub(crate) drag_stale_ms: f64,
    pub(crate) drag_max_speed: f64,
    pub(crate) drag_coast: f64,
    pub(crate) taps: Vec<MoveName>,
    pub(crate) tap_gap_ms: f64,
    pub(crate) dizzy_taps: u32,
    pub(crate) dizzy: Vec<Cue>,
    pub(crate) pause_after: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SizeRule {
    pub(crate) min_px: f64,
    pub(crate) fps: u32,
    pub(crate) touch: bool,
    pub(crate) turn: f64,
    pub(crate) jump: f64,
    pub(crate) breath_mouth: bool,
    pub(crate) replace: BTreeMap<MoveName, MoveName>,
    pub(crate) bounds: [f64; 4],
}
