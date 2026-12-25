//! The 3D bot face for Swift and Kotlin (`goat2-bot-face`, `docs/design/2026-12-23-bot-face-3d-prd.md` section 4).
//!
//! The one face that moves on a screen has a [BotFaceEngine]. For each display frame its view calls `step` with the time
//! since its last frame and draws `frame` when there is one. When `next_wake_ms` is above 0 it stops its display link
//! that long. All other faces draw [bot_face_rest], which needs no engine. [bot_face_advance_state] says which state to
//! show.
//!
//! `step` leaves out a picture it gave before, so it only knows what the engine gave last. A view that is new, or that
//! showed anything else in between, such as [bot_face_rest], calls `frame` once and then `step` again. A picture has no
//! size of its own: after a new size the view scales the one it has.
//!
//! Every size and distance is in points (iOS) or dp (Android), never in device pixels.
//!
//! Everything is synchronous and short enough for the UI thread. The outlines cross as packed bytes: UniFFI copies a
//! byte array in one piece, while a list of numbers would become one object per number in Kotlin.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_bot_face::{
    self as core, FaceActivity, FaceEngine, FaceFrame, FaceInput, FaceLayerRole, FaceMove,
    FaceRequest, FaceShell, FaceState, FaceTaskEnd, FaceTaskOutcome, FaceTasks, FaceTrack,
};

/// An enum of this module with the same cases as one of `goat2-bot-face`, and the way from one to the other.
macro_rules! same_cases {
    ($(#[$doc:meta])* $name:ident = $core:ident { $($case:ident),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
        pub enum $name { $($case),+ }

        impl From<$name> for $core {
            fn from(value: $name) -> Self {
                match value { $($name::$case => Self::$case),+ }
            }
        }

        impl From<$core> for $name {
            fn from(value: $core) -> Self {
                match value { $($core::$case => Self::$case),+ }
            }
        }
    };
}

same_cases! {
    /// What a face says about its bot.
    FfiBotFaceState = FaceState {
        Idle, Reading, Working, Connecting, Waiting, Failed, Finished, Sleeping,
    }
}

same_cases! {
    /// A move to play. A member shape, and a small face, plays another one in place of some.
    FfiBotFaceMove = FaceMove {
        Inspect, Spin, Flip, Headbutt, Hop, Nod, Shake, Flick, Wake,
    }
}

same_cases! {
    /// What a layer shows.
    FfiBotFaceLayerRole = FaceLayerRole { Back, Body, Eyes, Front, Near }
}

same_cases! {
    /// What the bot does in the open conversation.
    FfiBotFaceActivity = FaceActivity { Reading, Working }
}

same_cases! {
    /// How a task ended.
    FfiBotFaceTaskOutcome = FaceTaskOutcome { Completed, Failed, Cancelled }
}

/// One layer of a picture: contours to fill together with the nonzero rule.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiBotFaceLayer {
    pub role: FfiBotFaceLayerRole,
    /// 0 to 1.
    pub opacity: f64,
    /// The layer has `contours` contours, from this one on. An unused layer has none.
    pub first_contour: u32,
    pub contours: u32,
}

/// One picture, in units of the "2 2 20 20" box. It may leave the box: [bot_face_size_rule] has the largest bounds.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBotFaceFrame {
    /// x' = a x + c y + tx, y' = b x + d y + ty, the order of CGAffineTransform and the SVG matrix.
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
    /// Height above the ground, for the shadow. 0 on the ground.
    pub lift: f64,
    /// Always back, body, eyes, front, near: the order to draw them in.
    pub layers: Vec<FfiBotFaceLayer>,
    /// x, y, x, y, ... of every contour of every layer, as 32-bit floats, least significant byte first, before the
    /// transform.
    pub points: Vec<u8>,
    /// For each contour, the index of the point after its last one, as 16-bit whole numbers, least significant byte
    /// first. Contour i holds the points from ends[i - 1] (0 for the first) up to ends[i].
    pub ends: Vec<u8>,
}

impl From<&FaceFrame> for FfiBotFaceFrame {
    fn from(frame: &FaceFrame) -> Self {
        let [a, b, c, d, tx, ty] = frame.transform;
        let packed = frame.pack();
        let layer = |layer: core::PackedLayer| FfiBotFaceLayer {
            role: layer.role.into(),
            opacity: layer.opacity,
            first_contour: layer.first_contour,
            contours: layer.contours,
        };
        Self {
            a,
            b,
            c,
            d,
            tx,
            ty,
            lift: frame.lift,
            layers: packed.layers.map(layer).into(),
            points: packed.points,
            ends: packed.ends,
        }
    }
}

/// What one display frame needs.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBotFaceStep {
    /// The picture to draw. Absent when it is the one this engine gave last: keep it on screen, or call `frame` when the
    /// view no longer has it.
    pub frame: Option<FfiBotFaceFrame>,
    /// How long the picture stays the same, in ms: 0 while the face moves.
    pub next_wake_ms: f64,
}

/// The still picture of a state, for faces that do not move and for reduced motion. It is the same at every size and for
/// every bot, so an app can keep it by `rig` and `state`. `rig` is as in [BotFaceEngine::new].
#[uniffi::export]
pub fn bot_face_rest(rig: String, state: FfiBotFaceState) -> FfiBotFaceFrame {
    (&core::rest_frame(&rig, state.into())).into()
}

/// What a face of one size does.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiBotFaceSizeRule {
    /// Frames per second to draw at. 0 means the face never moves.
    pub fps: u32,
    /// Whether the face answers touch.
    pub touch: bool,
    /// The largest bounds of any picture, without the shadow.
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// The rule for a face drawn this many points or dp wide.
#[uniffi::export]
pub fn bot_face_size_rule(size_px: f64) -> FfiBotFaceSizeRule {
    let rule = core::face_size_rule(size_px);
    let [left, top, right, bottom] = rule.bounds;
    FfiBotFaceSizeRule {
        fps: rule.fps,
        touch: rule.touch,
        left,
        top,
        right,
        bottom,
    }
}

/// One moving face.
#[derive(uniffi::Object)]
pub struct BotFaceEngine {
    face: Mutex<FaceEngine>,
}

impl BotFaceEngine {
    fn face(&self) -> MutexGuard<'_, FaceEngine> {
        self.face.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl BotFaceEngine {
    /// `rig` is `goat` or the shape name of a member bot. An unknown name draws the squircle, the shape
    /// `derive_bot_face` falls back to. `seed` is the bot id. `size_px` is the drawn width in points or
    /// dp: device pixels would pick the rule of a larger face.
    #[uniffi::constructor]
    pub fn new(rig: String, seed: String, size_px: f64, state: FfiBotFaceState) -> Arc<Self> {
        Arc::new(Self {
            face: Mutex::new(FaceEngine::new(&rig, &seed, size_px, state.into())),
        })
    }

    pub fn set_state(&self, state: FfiBotFaceState) {
        self.face().set_state(state.into());
    }

    /// The drawn width in points or dp.
    pub fn set_size(&self, size_px: f64) {
        self.face().set_size(size_px);
    }

    pub fn play(&self, r#move: FfiBotFaceMove) {
        self.face().play(r#move.into());
    }

    /// Looks at a point for a while: -1 to 1 from the face centre, y up. Hero size only.
    pub fn look_at(&self, x: f64, y: f64, hold_ms: f64) {
        self.face().look_at(x, y, hold_ms);
    }

    pub fn tap(&self) {
        self.face().tap();
    }

    pub fn drag_start(&self) {
        self.face().drag_start();
    }

    /// The finger moved this far since the last call, `dt_ms` ago, in points or dp. y grows downward, as on screen.
    pub fn drag_by(&self, dx_px: f64, dy_px: f64, dt_ms: f64) {
        self.face().drag_by(dx_px, dy_px, dt_ms);
    }

    pub fn drag_end(&self) {
        self.face().drag_end();
    }

    /// `advance`, `frame` and `next_wake_ms` in one call. Time in a rest counts in full, time in motion counts at most
    /// 50 ms per call.
    pub fn step(&self, dt_ms: f64) -> FfiBotFaceStep {
        let mut face = self.face();
        FfiBotFaceStep {
            frame: face.step(dt_ms).map(Into::into),
            next_wake_ms: face.next_wake_ms(),
        }
    }

    /// Moves the clock.
    pub fn advance(&self, dt_ms: f64) {
        self.face().advance(dt_ms);
    }

    /// The picture for now, also when it did not change. A view that is new or showed something else starts with it.
    pub fn frame(&self) -> FfiBotFaceFrame {
        self.face().frame().into()
    }

    /// How long the picture stays the same, in ms: 0 while the face moves. Only `set_state`, `set_size`, `play`,
    /// `look_at`, `set_hover`, `tap` and the drag calls reset it to 0.
    pub fn next_wake_ms(&self) -> f64 {
        self.face().next_wake_ms()
    }

    /// The still picture of the current state.
    pub fn rest(&self) -> FfiBotFaceFrame {
        self.face().rest().into()
    }
}

/// Not called by an app today, so not exported.
impl BotFaceEngine {
    pub fn set_hover(&self, on: bool) {
        self.face().set_hover(on);
    }
}

// Which state to show ------------------------------------------------------------------------------------------------

/// The fields of the bot's conversation thread that its face reads. Times are epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceShell {
    /// The thread's status as the host names it. Only `failed` and `completed` change the face.
    pub status: String,
    /// The status of the run going on now, absent when none is.
    pub activity_run_status: Option<String>,
    pub latest_run_start_held: bool,
    pub pending_request: Option<FfiBotFaceRequest>,
    pub latest_run_completed_at: Option<i64>,
    pub latest_visible_message_at: Option<i64>,
    pub latest_user_message_at: Option<i64>,
    pub created_at: Option<i64>,
}

/// A request the bot made to the person.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceRequest {
    pub kind: String,
    /// Absent when the host does not say, which counts as blocking.
    pub blocking: Option<bool>,
}

/// The bot's tasks, counted as `apps/web/src/face/faceShell.ts` counts its worker cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceTasks {
    /// Tasks waiting on the person.
    pub waiting: u32,
    /// Tasks still going.
    pub active: u32,
    /// The newest task that ended, when none waits or goes on.
    pub ended: Option<FfiBotFaceTaskEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceTaskEnd {
    pub status: FfiBotFaceTaskOutcome,
    pub at: i64,
}

/// Everything the state of a face depends on besides the clock.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceInput {
    pub activity: Option<FfiBotFaceActivity>,
    /// Things waiting on the person for this bot, 0 when unknown.
    pub waiting_count: u32,
    pub shell: Option<FfiBotFaceShell>,
    /// Absent when the app does not hold the bot's tasks.
    pub tasks: Option<FfiBotFaceTasks>,
    /// True while the host or the provider is not reached yet.
    pub connecting: bool,
}

/// The state a face shows, how long it must stay, and when to ask again with no new data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotFaceTrack {
    pub shown: FfiBotFaceState,
    pub locked_until: i64,
    /// Always later than the `now_ms` it was computed for.
    pub wake_at: Option<i64>,
}

impl From<FfiBotFaceShell> for FaceShell {
    fn from(shell: FfiBotFaceShell) -> Self {
        Self {
            status: shell.status,
            activity_run_status: shell.activity_run_status,
            latest_run_start_held: shell.latest_run_start_held,
            pending_request: shell.pending_request.map(|request| FaceRequest {
                kind: request.kind,
                blocking: request.blocking,
            }),
            latest_run_completed_at: shell.latest_run_completed_at,
            latest_visible_message_at: shell.latest_visible_message_at,
            latest_user_message_at: shell.latest_user_message_at,
            created_at: shell.created_at,
        }
    }
}

impl From<FfiBotFaceInput> for FaceInput {
    fn from(input: FfiBotFaceInput) -> Self {
        Self {
            activity: input.activity.map(Into::into),
            waiting_count: input.waiting_count,
            shell: input.shell.map(Into::into),
            tasks: input.tasks.map(|tasks| FaceTasks {
                waiting: tasks.waiting,
                active: tasks.active,
                ended: tasks.ended.map(|end| FaceTaskEnd {
                    status: end.status.into(),
                    at: end.at,
                }),
            }),
            connecting: input.connecting,
        }
    }
}

/// The next state of a face. Pass the last answer as `previous`, or nothing for a new face. Call it when the input
/// changes and at `wake_at`.
#[uniffi::export]
pub fn bot_face_advance_state(
    previous: Option<FfiBotFaceTrack>,
    input: FfiBotFaceInput,
    now_ms: i64,
) -> FfiBotFaceTrack {
    let previous = previous.map(|track| FaceTrack {
        shown: track.shown.into(),
        locked_until: track.locked_until,
        wake_at: track.wake_at,
    });
    let track = core::advance_face(previous, &input.into(), now_ms);
    FfiBotFaceTrack {
        shown: track.shown.into(),
        locked_until: track.locked_until,
        wake_at: track.wake_at,
    }
}

/// When a list row stops showing that the bot reads the person's newest message. Pass the time of that message when
/// the person wrote last, and nothing when the bot did. The row shows `reading` as its activity until then.
#[uniffi::export]
pub fn bot_face_reading_until(latest_person_message_at: Option<i64>) -> Option<i64> {
    core::row_reading_until(latest_person_message_at)
}

#[cfg(test)]
mod tests {
    use goat2_client_core::mobile_ui_contracts::BOT_FACE_SHAPES;

    use super::*;

    fn face(rig: &str) -> Arc<BotFaceEngine> {
        BotFaceEngine::new(rig.into(), "bot".into(), 96.0, FfiBotFaceState::Idle)
    }

    #[test]
    fn a_step_carries_the_picture_of_the_crate() {
        let through = face("goat");
        let mut direct = FaceEngine::new("goat", "bot", 96.0, FaceState::Idle);
        through.play(FfiBotFaceMove::Headbutt);
        direct.play(FaceMove::Headbutt);
        for _ in 0..12 {
            let step = through.step(50.0);
            direct.advance(50.0);
            assert_eq!(step.next_wake_ms, direct.next_wake_ms());
            let frame = step.frame.expect("a moving face draws");
            let expected = direct.frame();
            assert_eq!(
                [frame.a, frame.b, frame.c, frame.d, frame.tx, frame.ty],
                expected.transform
            );
            assert_eq!(frame.lift, expected.lift);
            let packed = expected.pack();
            assert_eq!((&frame.points, &frame.ends), (&packed.points, &packed.ends));
            for (layer, expected) in frame.layers.iter().zip(packed.layers) {
                assert_eq!(FaceLayerRole::from(layer.role), expected.role);
                assert_eq!(layer.opacity, expected.opacity);
                assert_eq!(
                    (layer.first_contour, layer.contours),
                    (expected.first_contour, expected.contours)
                );
            }
            assert_eq!(frame, through.frame());
        }
    }

    #[test]
    fn a_step_without_change_has_no_picture() {
        let face = face("goat");
        assert!(face.step(50.0).frame.is_some());
        let resting = face.step(100.0);
        assert!(resting.frame.is_none() && resting.next_wake_ms > 0.0);
        assert_eq!(face.next_wake_ms(), resting.next_wake_ms);
    }

    #[test]
    fn every_call_reaches_the_engine() {
        let rested = || {
            let face = face("goat");
            face.advance(50.0);
            assert!(face.next_wake_ms() > 0.0);
            face
        };
        let calls: [fn(&BotFaceEngine); 9] = [
            |face| face.set_state(FfiBotFaceState::Working),
            |face| face.set_size(80.0),
            |face| face.play(FfiBotFaceMove::Hop),
            |face| face.look_at(1.0, 0.0, 500.0),
            |face| face.set_hover(true),
            |face| face.tap(),
            |face| face.drag_start(),
            |face| {
                face.drag_start();
                face.drag_by(20.0, 0.0, 16.0);
            },
            |face| face.drag_end(),
        ];
        let still = rested().frame();
        for (i, call) in calls.iter().enumerate() {
            let face = rested();
            call(&face);
            assert_eq!(face.next_wake_ms(), 0.0, "call {i}");
            // A new size, a touch without movement and a release without a touch leave the picture as it was.
            let moves = !matches!(i, 1 | 6 | 8);
            face.advance(50.0);
            face.advance(50.0);
            assert_eq!(face.frame() != still, moves, "call {i}");
            assert_eq!(face.rest() == still, i != 0, "call {i}");
        }
    }

    /// The apps pass the shape names `derive_bot_face` gives them.
    #[test]
    fn every_derived_shape_has_its_own_face() {
        let rest = |shape: &str| bot_face_rest(shape.into(), FfiBotFaceState::Idle);
        let fallback = rest("no such shape");
        assert_eq!(fallback, rest("squircle"));
        assert_eq!(fallback, face("squircle").rest());
        for shape in BOT_FACE_SHAPES.iter().filter(|shape| **shape != "squircle") {
            assert_ne!(rest(shape), fallback, "{shape}");
        }
    }

    #[test]
    fn the_size_rule_crosses() {
        let hero = bot_face_size_rule(140.0);
        assert_eq!((hero.fps, hero.touch), (60, true));
        assert!(hero.left < 2.0 && hero.top < 0.0 && hero.right > 22.0 && hero.bottom > 20.0);
        assert_eq!(bot_face_size_rule(f64::NAN).fps, 0);
    }

    #[test]
    fn the_state_crosses_with_its_hold() {
        const NOW: i64 = 1_800_000_000_000;
        let input = |status: &str, tasks| FfiBotFaceInput {
            activity: None,
            waiting_count: 0,
            shell: Some(FfiBotFaceShell {
                status: status.into(),
                activity_run_status: None,
                latest_run_start_held: false,
                pending_request: None,
                latest_run_completed_at: Some(NOW - 1_000),
                latest_visible_message_at: None,
                latest_user_message_at: None,
                created_at: Some(NOW - 60_000),
            }),
            tasks,
            connecting: false,
        };
        let working = input(
            "running",
            Some(FfiBotFaceTasks {
                waiting: 0,
                active: 1,
                ended: None,
            }),
        );
        let first = bot_face_advance_state(None, working, NOW);
        assert_eq!(
            (first.shown, first.wake_at),
            (FfiBotFaceState::Working, None)
        );

        let finished = bot_face_advance_state(Some(first), input("completed", None), NOW + 100);
        assert_eq!(finished.shown, FfiBotFaceState::Finished);
        assert_eq!(finished.locked_until, NOW + 1_300);
        assert_eq!(finished.wake_at, Some(NOW + 3_000));

        let held = bot_face_advance_state(Some(finished), input("idle", None), NOW + 200);
        assert_eq!(
            (held.shown, held.wake_at),
            (FfiBotFaceState::Finished, Some(NOW + 1_300))
        );

        let mut waits = input("idle", None);
        if let Some(shell) = &mut waits.shell {
            shell.pending_request = Some(FfiBotFaceRequest {
                kind: "user_input".into(),
                blocking: None,
            });
        }
        assert_eq!(
            bot_face_advance_state(Some(held), waits, NOW + 201).shown,
            FfiBotFaceState::Waiting
        );
        assert_eq!(bot_face_reading_until(Some(NOW)), Some(NOW + 90_000));
        assert_eq!(bot_face_reading_until(None), None);
    }
}
