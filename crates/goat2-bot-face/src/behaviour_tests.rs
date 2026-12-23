//! What the face must do besides matching the TypeScript engine: every rig entry resolves, long runs stay finite, and
//! nothing from outside can break it.

use crate::math::Random;
use crate::moves::FaceMove;
use crate::picture::FaceFrame;
use crate::rig::{BagEntry, MoveName, rig};
use crate::state::FaceState;
use crate::{FaceEngine, face_size_rule, rest_frame};

const FRAME_MS: f64 = 1000.0 / 60.0;
const STATES: [FaceState; 8] = [
    FaceState::Idle,
    FaceState::Reading,
    FaceState::Working,
    FaceState::Connecting,
    FaceState::Waiting,
    FaceState::Failed,
    FaceState::Finished,
    FaceState::Sleeping,
];
const MOVES: [FaceMove; 9] = [
    FaceMove::Inspect,
    FaceMove::Spin,
    FaceMove::Flip,
    FaceMove::Headbutt,
    FaceMove::Hop,
    FaceMove::Nod,
    FaceMove::Shake,
    FaceMove::Flick,
    FaceMove::Wake,
];

fn shapes() -> impl Iterator<Item = &'static str> {
    std::iter::once("goat").chain(rig().member.shapes.keys().map(String::as_str))
}

fn numbers(face: &FaceEngine) -> [f64; 14] {
    let pose = face.pose();
    [
        pose.gaze_yaw,
        pose.gaze_pitch,
        pose.head_yaw,
        pose.head_pitch,
        pose.roll,
        pose.tx,
        pose.ty,
        pose.sq,
        pose.zoom,
        pose.open,
        pose.round,
        pose.mouth,
        pose.flap_left,
        pose.flap_right,
    ]
}

fn assert_drawable(frame: &FaceFrame, name: &str) {
    assert!(
        frame.transform.iter().all(|n| n.is_finite()) && frame.lift.is_finite(),
        "{name}"
    );
    for layer in frame.layers() {
        assert!(
            (0.0..=1.0).contains(&layer.opacity),
            "{name} {:?}",
            layer.role
        );
        assert!(
            layer.points.iter().all(|n| n.is_finite()),
            "{name} {:?}",
            layer.role
        );
        assert_eq!(
            layer.ends.last().copied().unwrap_or(0) as usize * 2,
            layer.points.len()
        );
        assert!(layer.ends.is_sorted());
    }
}

/// The engine looks these up by name while it runs, so a gap in the file must fail here.
#[test]
fn the_rig_is_complete() {
    let rig = rig();
    assert_eq!(rig.member.shapes.len(), 16);
    for state in STATES {
        assert!(rig.art.contains_key(&state), "{state:?} has no art");
        for entry in &rig.states[&state].bag {
            if let BagEntry::Gesture(name) = entry {
                assert!(
                    rig.gestures.contains_key(name),
                    "{state:?} draws unknown {name}"
                );
            }
        }
    }
    let replaced = rig.sizes.iter().flat_map(|size| size.replace.values());
    let names = MOVES.map(MoveName::from);
    for name in names
        .iter()
        .chain(rig.member_moves.values())
        .chain(replaced)
    {
        assert!(rig.moves.contains_key(name), "{name:?} is missing");
    }
    for art in rig.art.values().chain(rig.member_art.values()) {
        for eye in [&art.left, &art.right] {
            assert!(!eye.points.is_empty());
            assert!(
                eye.round
                    .as_ref()
                    .is_none_or(|round| round.len() == eye.points.len())
            );
        }
    }
    assert!(rig.sizes.is_sorted_by(|a, b| a.min_px < b.min_px));
    assert!(!rig.touch.taps.is_empty());
}

#[test]
fn two_minutes_in_every_state_stay_finite_and_full_turns_stay_apart() {
    let mut turns = 0;
    for shape in shapes() {
        for state in STATES {
            let name = format!("{shape} {state:?}");
            let mut face = FaceEngine::new(shape, &name, 96.0, state);
            let mut last = f64::NEG_INFINITY;
            let mut turned = false;
            for frame in 1..=120 * 60 {
                let time = f64::from(frame) / 60.0;
                face.advance(FRAME_MS);
                let pose = numbers(&face);
                assert!(
                    pose.iter().all(|n| n.is_finite()),
                    "{name} at {time} s: {pose:?}"
                );
                if frame % 30 == 0 {
                    assert_drawable(face.frame(), &name);
                }
                let turning = pose[0].abs() > 180.0 || pose[1].abs() > 180.0;
                if turning && !turned {
                    // A spin and a flip pass half a turn at slightly different times after they start.
                    assert!(time - last > 14.8, "{name} turned at {last} s and {time} s");
                    last = time;
                    turns += 1;
                }
                turned = turning;
            }
        }
    }
    assert!(turns > 17 * 3, "only {turns} full turns");
}

#[test]
fn skipping_a_rest_gives_the_same_pose() {
    for state in STATES {
        for size_px in [24.0, 40.0, 96.0] {
            let mut stepped = FaceEngine::new("goat", "bot", size_px, state);
            let mut skipped = FaceEngine::new("goat", "bot", size_px, state);
            let mut shown = 0;
            for frame in 1..=90 * 60 {
                stepped.advance(FRAME_MS);
                let waited = f64::from(frame - shown) * FRAME_MS;
                if skipped.next_wake_ms() > waited + 0.001 {
                    continue;
                }
                skipped.advance(waited);
                shown = frame;
                for (a, b) in numbers(&stepped).iter().zip(numbers(&skipped)) {
                    assert!(
                        (a - b).abs() < 1e-6,
                        "{state:?} at {size_px} px, frame {frame}"
                    );
                }
            }
        }
    }
}

#[test]
fn only_input_ends_a_rest() {
    let resting = || {
        let mut face = FaceEngine::new("goat", "bot", 96.0, FaceState::Connecting);
        face.advance(100.0);
        assert!(face.next_wake_ms() > 60_000.0);
        face
    };
    let calls: [fn(&mut FaceEngine); 9] = [
        |face| face.set_state(FaceState::Idle),
        |face| face.set_size(80.0),
        |face| face.play(FaceMove::Nod),
        |face| face.look_at(0.0, 0.0, 10.0),
        |face| face.set_hover(true),
        |face| face.tap(),
        |face| face.drag_start(),
        |face| face.drag_by(1.0, 1.0, 16.0),
        |face| face.drag_end(),
    ];
    for (i, call) in calls.iter().enumerate() {
        let mut face = resting();
        call(&mut face);
        assert_eq!(face.next_wake_ms(), 0.0, "call {i}");
    }
    let mut face = resting();
    let wait = face.next_wake_ms();
    face.frame();
    face.rest();
    assert_eq!(face.next_wake_ms(), wait);
    face.advance(10.0);
    assert!((face.next_wake_ms() - (wait - 10.0)).abs() < 1e-6);
}

/// The limits of the PRD, section 4.5: while a face rests, the client schedules no frames.
#[test]
fn faces_rest_long_enough() {
    for bot in 0..30 {
        let shape = if bot % 2 == 0 { "goat" } else { "ghost" };
        for (state, from, least) in [
            (FaceState::Idle, 0.0, 0.4),
            (FaceState::Working, 60.0, 0.4),
            (FaceState::Waiting, 60.0, 0.4),
            (FaceState::Sleeping, 15.0, 0.95),
        ] {
            let mut face = FaceEngine::new(shape, &format!("bot-{bot}"), 96.0, state);
            let (mut resting, mut frames) = (0, 0);
            for frame in 1..=240 * 60 {
                face.advance(FRAME_MS);
                if f64::from(frame) / 60.0 > from {
                    frames += 1;
                    resting += i32::from(face.next_wake_ms() > 0.0);
                }
            }
            let share = f64::from(resting) / f64::from(frames);
            assert!(share > least, "bot {bot} {state:?} rests {share}");
        }
    }
}

/// Whatever cuts a move short, the picture goes on from where it was.
#[test]
fn a_cut_move_does_not_jump() {
    let calls: [fn(&mut FaceEngine); 5] = [
        |face| face.play(FaceMove::Hop),
        |face| face.play(FaceMove::Spin),
        |face| face.set_state(FaceState::Working),
        |face| face.set_state(FaceState::Sleeping),
        |face| face.set_size(40.0),
    ];
    for start in [FaceState::Idle, FaceState::Sleeping] {
        for wanted in MOVES {
            for steps in 1..24 {
                for (i, call) in calls.iter().enumerate() {
                    let mut face = FaceEngine::new("goat", "bot", 96.0, start);
                    face.play(wanted);
                    for _ in 0..steps {
                        face.advance(50.0);
                    }
                    let before = numbers(&face);
                    call(&mut face);
                    for (field, (a, b)) in before.iter().zip(numbers(&face)).enumerate() {
                        // A whole turn more or less looks the same. Only the first four numbers are turns.
                        let off = if field < 4 {
                            (b - a + 180.0).rem_euclid(360.0) - 180.0
                        } else {
                            b - a
                        };
                        // The lids go on from the nearest step of a blink.
                        let limit = if field == 9 { 0.25 } else { 1e-9 };
                        assert!(
                            off.abs() <= limit,
                            "{wanted:?} from {start:?} after {steps} calls, cut by {i}: number {field} went {a} to {b}"
                        );
                    }
                }
            }
        }
    }
}

/// A client that draws only what `step` gives it always shows what `frame` would.
#[test]
fn step_gives_every_new_picture_once() {
    for size_px in [16.0, 24.0, 96.0] {
        for state in STATES {
            let mut stepped = FaceEngine::new("goat", "bot", size_px, state);
            let mut framed = FaceEngine::new("goat", "bot", size_px, state);
            let mut screen = None;
            let mut drawn = 0;
            for frame in 0..60 * 60 {
                // The first call draws even when no time passed.
                let dt = if frame == 0 { 0.0 } else { FRAME_MS };
                let rested = stepped.next_wake_ms() > FRAME_MS;
                if let Some(picture) = stepped.step(dt) {
                    assert!(frame == 0 || !rested, "{state:?} drew while it rested");
                    screen = Some(picture.clone());
                    drawn += 1;
                }
                framed.advance(dt);
                assert_eq!(
                    screen.as_ref(),
                    Some(framed.frame()),
                    "{state:?} frame {frame}"
                );
                assert_eq!(stepped.next_wake_ms(), framed.next_wake_ms());
            }
            if size_px < 21.0 {
                assert_eq!(drawn, 1, "{state:?}");
            }
        }
    }
    // Whatever another call put on screen, the next step replaces it when it differs.
    let mut face = FaceEngine::new("goat", "bot", 96.0, FaceState::Idle);
    face.frame();
    assert!(face.step(0.0).is_none());
    face.rest();
    assert!(face.step(0.0).is_some());
}

#[test]
fn a_still_picture_needs_no_engine() {
    for shape in shapes().chain(["unknown"]) {
        for state in STATES {
            let still = rest_frame(shape, state);
            assert_drawable(&still, shape);
            for size_px in [16.0, 24.0, 40.0, 96.0] {
                let mut face = FaceEngine::new(shape, "bot", size_px, FaceState::Working);
                face.advance(40.0);
                face.set_state(state);
                assert_eq!(*face.rest(), still, "{shape} {state:?} at {size_px} px");
            }
        }
    }
}

#[test]
fn packing_keeps_every_contour() {
    let mut face = FaceEngine::new("goat", "bot", 96.0, FaceState::Idle);
    face.play(FaceMove::Headbutt);
    for _ in 0..12 {
        face.advance(50.0);
    }
    let frame = face.frame();
    let packed = frame.pack();
    let points: Vec<f32> = packed
        .points
        .as_chunks()
        .0
        .iter()
        .map(|n| f32::from_le_bytes(*n))
        .collect();
    let ends: Vec<usize> = packed
        .ends
        .as_chunks()
        .0
        .iter()
        .map(|n| u16::from_le_bytes(*n).into())
        .collect();
    assert!(
        frame
            .layers()
            .iter()
            .filter(|layer| !layer.ends.is_empty())
            .count()
            >= 4
    );
    for (packed, layer) in packed.layers.iter().zip(frame.layers()) {
        assert_eq!((packed.role, packed.opacity), (layer.role, layer.opacity));
        assert_eq!(packed.contours as usize, layer.ends.len());
        let mut start = 0;
        for (i, &end) in layer.ends.iter().enumerate() {
            let contour = packed.first_contour as usize + i;
            let from = if contour == 0 { 0 } else { ends[contour - 1] };
            let own = &layer.points[start * 2..usize::from(end) * 2];
            assert_eq!(
                &points[from * 2..ends[contour] * 2],
                own,
                "{:?} contour {i}",
                layer.role
            );
            start = end.into();
        }
    }
    assert_eq!(ends.last().copied(), Some(points.len() / 2));
}

/// A face that does nothing by itself, so a test sees only what it asks for.
fn quiet(size_px: f64) -> FaceEngine {
    FaceEngine::new("goat", "bot", size_px, FaceState::Connecting)
}

fn seconds(face: &mut FaceEngine, seconds: f64) {
    for _ in 0..(seconds * 60.0) as u32 {
        face.advance(FRAME_MS);
    }
}

#[test]
fn only_quick_taps_make_it_dizzy() {
    // The fourth tap is the dizzy one. Slower ones are a nod, a hop and nothing while the face is busy.
    for (gap, dizzy) in [(0.4, true), (0.5, false)] {
        let mut face = quiet(96.0);
        for _ in 0..3 {
            face.tap();
            seconds(&mut face, gap);
        }
        face.tap();
        let mut turned = false;
        for _ in 0..60 {
            face.advance(FRAME_MS);
            turned |= numbers(&face)[0].abs() > 180.0;
        }
        assert_eq!(turned, dizzy, "taps every {gap} s");
    }
}

#[test]
fn small_faces_take_no_touch_and_forget_it() {
    let touch = |face: &mut FaceEngine| {
        face.set_hover(true);
        face.look_at(1.0, 1.0, 60_000.0);
        face.drag_start();
        face.drag_by(40.0, 0.0, 16.0);
        face.tap();
    };
    let still = numbers(&quiet(96.0));
    let assert_still = |face: &FaceEngine| {
        for (number, still) in numbers(face).iter().zip(still) {
            assert!((number - still).abs() < 1e-6, "{:?}", face.pose());
        }
    };
    let mut small = quiet(40.0);
    touch(&mut small);
    // Growing later must not bring the touch back either.
    small.set_size(96.0);
    seconds(&mut small, 1.0);
    assert_still(&small);

    let mut hero = quiet(96.0);
    hero.set_hover(true);
    hero.look_at(1.0, 1.0, 60_000.0);
    seconds(&mut hero, 1.0);
    let pose = hero.pose();
    assert!(pose.round > 0.9 && pose.gaze_yaw > 20.0, "{pose:?}");
    hero.set_size(40.0);
    hero.set_size(96.0);
    seconds(&mut hero, 3.0);
    assert_still(&hero);
}

#[test]
fn a_new_drag_stops_the_head() {
    let mut face = quiet(96.0);
    face.drag_start();
    face.drag_by(10.0, 0.0, 16.0);
    face.drag_end();
    face.advance(FRAME_MS);
    let flung = face.pose().head_yaw;
    face.drag_start();
    face.drag_end();
    face.advance(FRAME_MS);
    assert!(
        flung > 10.0 && face.pose().head_yaw < flung,
        "{flung} to {}",
        face.pose().head_yaw
    );
}

/// The highlight on the horns and ears grows from nothing as they come near, and it has points exactly while it shows.
#[test]
fn the_highlight_comes_in_smoothly() {
    let mut face = quiet(96.0);
    face.drag_start();
    let (mut before, mut most) = (0.0, 0.0_f64);
    for step in 0..400 {
        face.drag_by(0.0, 0.1, 16.0);
        let near = &face.frame().near;
        assert_eq!(near.opacity > 0.0, !near.points.is_empty(), "step {step}");
        assert!(
            (near.opacity - before).abs() < 0.02,
            "step {step}: {before} to {}",
            near.opacity
        );
        before = near.opacity;
        most = most.max(before);
    }
    assert!(most > 0.3, "{most}");
}

#[test]
fn an_unknown_shape_draws_the_fallback() {
    let picture = |shape: &str| {
        FaceEngine::new(shape, "bot", 96.0, FaceState::Idle)
            .rest()
            .clone()
    };
    let squircle = picture("squircle");
    for unknown in ["", "GOAT", "blob", "round ", "🐐"] {
        assert_eq!(picture(unknown), squircle, "{unknown:?}");
    }
    for shape in shapes().filter(|shape| *shape != "squircle") {
        assert_ne!(picture(shape), squircle, "{shape}");
    }
}

#[test]
fn any_number_from_outside_is_safe() {
    const BAD: [f64; 12] = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        -5.0,
        -0.0,
        0.0,
        1e-9,
        55.999,
        1e18,
    ];
    for shape in ["goat", "star", "nothing"] {
        for bad in BAD {
            for state in STATES {
                let mut face = FaceEngine::new(shape, "", bad, state);
                face.advance(bad);
                assert_drawable(face.frame(), shape);
                face.set_size(96.0);
                for other in BAD {
                    face.look_at(bad, other, bad);
                    face.drag_start();
                    face.drag_by(bad, other, bad);
                    face.drag_by(other, bad, other);
                    face.advance(other);
                    assert_drawable(face.frame(), shape);
                    face.drag_end();
                    face.advance(bad);
                    face.tap();
                }
                face.set_size(bad);
                face.advance(16.0);
                assert_drawable(face.frame(), shape);
                assert_drawable(face.rest(), shape);
                assert!(face.next_wake_ms().is_finite());
            }
        }
    }
}

/// Every call in random order, with a fixed seed so a failure repeats.
#[test]
fn calls_in_any_order_are_safe() {
    let mut random = Random::new(7);
    let mut pick = |count: usize| (random.between(0.0, count as f64) as usize).min(count - 1);
    let shapes: Vec<&str> = shapes().collect();
    for _ in 0..200 {
        let shape = shapes[pick(shapes.len())];
        let mut face = FaceEngine::new(
            shape,
            "calls",
            [16.0, 24.0, 40.0, 96.0][pick(4)],
            STATES[pick(8)],
        );
        for _ in 0..200 {
            match pick(12) {
                0 => face.set_state(STATES[pick(8)]),
                1 => face.set_size([0.0, 20.0, 21.0, 28.0, 56.0, 400.0][pick(6)]),
                2 => face.play(MOVES[pick(9)]),
                3 => face.look_at(
                    pick(3) as f64 - 1.0,
                    pick(3) as f64 - 1.0,
                    100.0 * pick(20) as f64,
                ),
                4 => face.set_hover(pick(2) == 0),
                5 => face.tap(),
                6 => face.drag_start(),
                7 => face.drag_by(10.0 * pick(9) as f64 - 40.0, pick(9) as f64 - 4.0, 16.0),
                8 => face.drag_end(),
                9 => face.advance(1000.0 * pick(90) as f64),
                _ => face.advance(FRAME_MS * pick(4) as f64),
            }
        }
        assert_drawable(face.frame(), shape);
    }
}

#[test]
fn sizes_pick_their_rule() {
    let fps = [
        f64::NAN,
        -1.0,
        0.0,
        20.9,
        21.0,
        27.9,
        28.0,
        55.9,
        56.0,
        300.0,
    ]
    .map(|px| face_size_rule(px).fps);
    assert_eq!(fps, [0, 0, 0, 0, 30, 30, 30, 30, 60, 60]);
    assert!(!face_size_rule(55.0).touch && face_size_rule(56.0).touch);
}
