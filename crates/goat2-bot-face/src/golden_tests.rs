//! Replays the files the TypeScript engine writes (`packages/bot-face/fixtures`). A difference here means the two
//! engines moved apart: port the change, and never loosen the tolerance.

use serde::Deserialize;
use serde_json::Value;

use crate::FaceEngine;
use crate::moves::FaceMove;
use crate::picture::FaceFrame;
use crate::pose::FacePose;
use crate::rig::SHAPES;
use crate::state::{FaceInput, FaceState, FaceTrack, advance_face, wanted_face};

const FRAMES: &str = include_str!("../../../packages/bot-face/fixtures/face-frames.json");
const STATES: &str = include_str!("../../../packages/bot-face/fixtures/face-state.json");
/// The limits of the PRD, section 6.
const UNITS: f64 = 0.01;
const DEGREES: f64 = 0.1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frames {
    tolerance: Tolerance,
    parts_every: usize,
    pose_fields: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tolerance {
    units: f64,
    degrees: f64,
    wake_ms: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    rig: String,
    seed: String,
    size_px: f64,
    state: FaceState,
    calls: Vec<Vec<Value>>,
    poses: Vec<Vec<Value>>,
    pictures: Vec<Picture>,
}

#[derive(Deserialize)]
struct Picture {
    transform: [f64; 6],
    lift: f64,
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    role: String,
    opacity: f64,
    ends: Vec<u16>,
    points: Vec<f64>,
}

fn state(value: &Value) -> FaceState {
    serde_json::from_value(value.clone()).expect("a face state")
}

fn face_move(value: &Value) -> FaceMove {
    match value.as_str().expect("a move name") {
        "inspect" => FaceMove::Inspect,
        "spin" => FaceMove::Spin,
        "flip" => FaceMove::Flip,
        "headbutt" => FaceMove::Headbutt,
        "hop" => FaceMove::Hop,
        "nod" => FaceMove::Nod,
        "shake" => FaceMove::Shake,
        "flick" => FaceMove::Flick,
        "wake" => FaceMove::Wake,
        other => panic!("{other} is not a move"),
    }
}

fn field(pose: &FacePose, name: &str) -> (f64, f64) {
    match name {
        "gazeYaw" => (pose.gaze_yaw, DEGREES),
        "gazePitch" => (pose.gaze_pitch, DEGREES),
        "headYaw" => (pose.head_yaw, DEGREES),
        "headPitch" => (pose.head_pitch, DEGREES),
        "roll" => (pose.roll, DEGREES),
        "flapLeft" => (pose.flap_left, DEGREES),
        "flapRight" => (pose.flap_right, DEGREES),
        "tx" => (pose.tx, UNITS),
        "ty" => (pose.ty, UNITS),
        "sq" => (pose.sq, UNITS),
        "zoom" => (pose.zoom, UNITS),
        "open" => (pose.open, UNITS),
        "round" => (pose.round, UNITS),
        "mouth" => (pose.mouth, UNITS),
        other => panic!("{other} is not a pose field"),
    }
}

/// How far the engine ever was from the file, in degrees and in units.
#[derive(Default)]
struct Worst {
    degrees: f64,
    units: f64,
}

impl Worst {
    fn check(&mut self, actual: f64, expected: f64, limit: f64, place: &dyn Fn() -> String) {
        let off = (actual - expected).abs();
        assert!(off <= limit, "{}: {actual} should be {expected}", place());
        let worst = if limit == DEGREES {
            &mut self.degrees
        } else {
            &mut self.units
        };
        *worst = worst.max(off);
    }
}

#[test]
fn frames_match_the_typescript_engine() {
    let file: Frames = serde_json::from_str(FRAMES).expect("face-frames.json");
    assert_eq!(
        (file.tolerance.units, file.tolerance.degrees),
        (UNITS, DEGREES)
    );
    let mut worst = Worst::default();
    let (mut poses, mut pictures) = (0, 0);
    for case in &file.cases {
        let mut face = FaceEngine::new(&case.rig, &case.seed, case.size_px, case.state);
        let mut rows = case.poses.iter().enumerate();
        let mut drawn = case.pictures.iter().enumerate();
        let mut check_pose = |face: &FaceEngine| {
            let (row, expected) = rows.next().expect("a pose row");
            let pose = face.pose();
            for (name, expected) in file.pose_fields.iter().zip(expected) {
                let (actual, limit) = field(&pose, name);
                let expected = expected.as_f64().expect("a number");
                worst.check(actual, expected, limit, &|| {
                    format!("{} pose {row} {name}", case.name)
                });
            }
            let [wake, art] = &expected[file.pose_fields.len()..] else {
                panic!("{} pose {row} has no wake and art", case.name);
            };
            let wake = wake.as_f64().expect("a number");
            assert!(
                (face.next_wake_ms() - wake).abs() <= file.tolerance.wake_ms,
                "{} pose {row}: wakes in {} ms, not {wake}",
                case.name,
                face.next_wake_ms()
            );
            assert_eq!(pose.art, state(art), "{} pose {row}", case.name);
            poses += 1;
        };
        for call in &case.calls {
            let number = |i: usize| call[i].as_f64().expect("a number");
            match call[0].as_str().expect("a call name") {
                "setState" => face.set_state(state(&call[1])),
                "setSize" => face.set_size(number(1)),
                "play" => face.play(face_move(&call[1])),
                "lookAt" => face.look_at(number(1), number(2), number(3)),
                "setHover" => face.set_hover(call[1].as_bool().expect("a flag")),
                "tap" => face.tap(),
                "dragStart" => face.drag_start(),
                "dragBy" => face.drag_by(number(1), number(2), number(3)),
                "dragEnd" => face.drag_end(),
                "advance" => face.advance(number(1)),
                "run" => {
                    for i in 1..=number(2) as u64 {
                        face.advance(number(1));
                        if i % number(3) as u64 == 0 {
                            check_pose(&face);
                        }
                    }
                }
                name @ ("frame" | "rest") => {
                    let frame = if name == "frame" {
                        face.frame()
                    } else {
                        face.rest()
                    };
                    let (i, expected) = drawn.next().expect("a picture");
                    let name = format!("{} picture {i}", case.name);
                    check_picture(frame, expected, file.parts_every, &name);
                    pictures += 1;
                }
                other => panic!("{other} is not a call"),
            }
        }
        assert!(
            rows.next().is_none() && drawn.next().is_none(),
            "{} has more answers than calls",
            case.name
        );
    }
    for shape in SHAPES.into_iter().chain(["goat"]) {
        assert!(
            file.cases.iter().any(|case| case.rig == shape),
            "no case draws {shape}"
        );
    }
    println!(
        "{} cases, {poses} poses, {pictures} pictures: at most {:.4} degrees and {:.4} units apart",
        file.cases.len(),
        worst.degrees,
        worst.units
    );
}

fn check_picture(actual: &FaceFrame, expected: &Picture, parts_every: usize, name: &str) {
    let near = |a: f64, b: f64| (a - b).abs() <= UNITS;
    assert!(near(actual.lift, expected.lift), "{name} lift");
    for (a, b) in actual.transform.iter().zip(expected.transform) {
        assert!(
            near(*a, b),
            "{name} transform: {:?} should be {:?}",
            actual.transform,
            expected.transform
        );
    }
    assert_eq!(expected.layers.len(), 5, "{name}");
    for (actual, expected) in actual.layers().iter().zip(&expected.layers) {
        assert_eq!(
            format!("{:?}", actual.role).to_lowercase(),
            expected.role,
            "{name}"
        );
        let name = format!("{name} {}", expected.role);
        assert!(
            near(actual.opacity, expected.opacity),
            "{name} opacity {}",
            actual.opacity
        );
        assert_eq!(actual.ends, expected.ends, "{name} ends");
        // Horns and ears have so many points that the file holds only some of them.
        let every = match expected.role.as_str() {
            "body" | "eyes" => 1,
            _ => parts_every,
        };
        let points: Vec<f32> = actual
            .points
            .chunks(2)
            .step_by(every)
            .flatten()
            .copied()
            .collect();
        assert_eq!(points.len(), expected.points.len(), "{name} points");
        for (i, (a, b)) in points.iter().zip(&expected.points).enumerate() {
            assert!(
                near(f64::from(*a), *b),
                "{name} number {i}: {a} should be {b}"
            );
        }
    }
}

#[derive(Deserialize)]
struct StateCases {
    cases: Vec<StateCase>,
}

#[derive(Deserialize)]
struct StateCase {
    name: String,
    steps: Vec<StateStep>,
}

#[derive(Deserialize)]
struct StateStep {
    now: i64,
    input: FaceInput,
    expect: Answer,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    wanted: FaceState,
    changes_at: Option<i64>,
    shown: FaceState,
    locked_until: i64,
    wake_at: Option<i64>,
}

#[test]
fn states_match_the_typescript_function() {
    let file: StateCases = serde_json::from_str(STATES).expect("face-state.json");
    assert!(file.cases.len() > 10);
    for case in &file.cases {
        let mut track: Option<FaceTrack> = None;
        for (i, step) in case.steps.iter().enumerate() {
            let wanted = wanted_face(&step.input, step.now);
            let next = advance_face(track, &step.input, step.now);
            let answer = Answer {
                wanted: wanted.state,
                changes_at: wanted.changes_at,
                shown: next.shown,
                locked_until: next.locked_until,
                wake_at: next.wake_at,
            };
            assert_eq!(answer, step.expect, "{} step {i}", case.name);
            track = Some(next);
        }
    }
}
