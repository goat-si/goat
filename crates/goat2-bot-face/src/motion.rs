// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! What a face does over time: which move comes next, the springs that carry it, and when it rests. The clock counts
//! whole steps, so the same calls give the same pose at any frame rate.
//!
//! The order of random draws and the order inside one step are part of the pair with
//! `packages/bot-face/src/engine/motion.ts`. Changing either changes every move that follows.

use std::f64::consts::PI;

use crate::lids::Lids;
use crate::math::{Random, clamp, finite, hash_seed, nearest, wrap_degrees};
use crate::moves::{NO_OFFSETS, Offsets, Running, offsets};
use crate::plans::{Plan, Planned, Plans};
use crate::pose::{FacePose, rest_pose};
use crate::rig::{
    BagEntry, ByState, Cue, Cues, GESTURES, Gesture, Move, MoveName, Order, Range, Rig, SizeRule,
    StateMotion, TAPS,
};
use crate::size::size_rule;
use crate::springs::Springs;
use crate::state::FaceState;

/// Later than any step. The largest whole number the TypeScript engine counts to.
const NEVER: i64 = (1 << 53) - 1;
/// Longest time one call can add, about 30 years, so no clock can run over.
const MAX_ADVANCE_MS: f64 = 1e12;
/// Longest drag one call can add.
const MAX_DRAG_PX: f64 = 1e6;

pub(crate) struct FaceMotion {
    rig: &'static Rig,
    has_ears: bool,
    rises: ByState<f64>,
    random: Random,
    step_ms: f64,
    step_seconds: f64,
    max_steps: u32,

    size: &'static SizeRule,
    size_px: f64,
    state: FaceState,
    rule: &'static StateMotion,
    /// The state whose eyes are drawn.
    shown: FaceState,

    /// Steps since the start.
    tick: i64,
    /// Time not yet turned into a step.
    carry_ms: f64,
    /// The pose does not change up to and including this step.
    still_until: i64,
    since: i64,

    plan: Plans,
    running: Vec<Running>,
    bag: Vec<BagEntry>,
    /// What the state drew from its bag last, after the size and the shape had their say.
    last: Option<BagEntry>,
    /// The last move was a big one.
    big: bool,
    /// Which of its lists of cues the last state with a choice of them started with.
    opening: Option<usize>,
    turn_in_order: usize,
    next_move: i64,
    next_blink: i64,
    last_full_turn: i64,
    lids: Lids,
    breath_start: i64,
    /// How far the sleeping mouth is open. It keeps its size until the eyes of the next state replace it.
    mouth: f64,
    /// Everything the person asked for is over at this step.
    asked_until: i64,

    look_yaw: f64,
    look_pitch: f64,
    tilt: f64,
    round_eyes: bool,

    aim_yaw: f64,
    aim_pitch: f64,
    aim_until: i64,
    hover: bool,
    held: bool,
    last_drag: i64,
    last_tap: i64,
    quick_taps: u32,
    last_tapped: Option<MoveName>,

    springs: Springs,
    moves: Offsets,
    /// Degrees per second of the moves. A finished full turn drops 360 degrees at once, which is no speed.
    turn_speed: f64,
    nod_speed: f64,
}

impl FaceMotion {
    pub(crate) fn new(
        rig: &'static Rig,
        has_ears: bool,
        seed: &str,
        size_px: f64,
        state: FaceState,
        rises: ByState<f64>,
    ) -> Self {
        let step_ms = 1000.0 / rig.steps_per_second;
        let mut motion = Self {
            rig,
            has_ears,
            rises,
            random: Random::new(hash_seed(seed)),
            step_ms,
            step_seconds: 1.0 / rig.steps_per_second,
            max_steps: nearest(rig.max_motion_ms / step_ms) as u32,
            size: size_rule(size_px),
            size_px,
            state,
            rule: &rig.states[state as usize],
            shown: state,
            tick: 0,
            carry_ms: 0.0,
            still_until: 0,
            since: 0,
            plan: Plans::default(),
            running: Vec::new(),
            bag: Vec::new(),
            last: None,
            big: false,
            opening: None,
            turn_in_order: 0,
            next_move: NEVER,
            next_blink: NEVER,
            last_full_turn: 0,
            lids: Lids::new(rig),
            breath_start: 0,
            mouth: 0.0,
            asked_until: 0,
            look_yaw: 0.0,
            look_pitch: 0.0,
            tilt: 0.0,
            round_eyes: false,
            aim_yaw: 0.0,
            aim_pitch: 0.0,
            aim_until: 0,
            hover: false,
            held: false,
            last_drag: 0,
            last_tap: -NEVER,
            quick_taps: 0,
            last_tapped: None,
            springs: Springs::new(rig),
            moves: NO_OFFSETS,
            turn_speed: 0.0,
            nod_speed: 0.0,
        };
        motion.last_full_turn = -motion.steps(rig.full_turn_gap);
        motion.settle_at_rest();
        if !motion.is_still() {
            motion.enter(0);
        }
        motion
    }

    // Input ----------------------------------------------------------------------------------------------------------

    pub(crate) fn set_state(&mut self, state: FaceState) {
        self.still_until = 0;
        if state == self.state {
            return;
        }
        let wakes = self.state == FaceState::Sleeping;
        self.state = state;
        self.rule = &self.rig.states[state as usize];
        if self.is_still() {
            self.settle_at_rest();
            return;
        }
        let lids = self.open();
        if wakes {
            self.stop_moves();
            self.plan.clear();
            self.asked_until = self.tick + self.steps(self.move_data(MoveName::Wake).len);
        } else if self.tick >= self.asked_until {
            self.stop_moves();
        }
        self.lids.swap_from(lids, self.tick);
        // A move the person asked for goes on: a message that is sent nods, and the bot starts to read at once.
        self.enter((self.asked_until - self.tick).max(0));
        if wakes {
            self.start(MoveName::Wake, true);
        }
    }

    pub(crate) fn set_size(&mut self, size_px: f64) {
        self.still_until = 0;
        let was_still = self.is_still();
        self.size_px = size_px;
        let size = size_rule(size_px);
        if std::ptr::eq(size, self.size) {
            return;
        }
        self.size = size;
        if self.is_still() {
            if !was_still {
                self.settle_at_rest();
            }
            return;
        }
        if was_still {
            self.enter(0);
        }
        self.rescale_moves();
        if !self.size.touch {
            self.hover = false;
            self.aim_until = 0;
            self.release();
        }
    }

    pub(crate) fn play(&mut self, wanted: MoveName) {
        self.still_until = 0;
        if self.is_still() {
            return;
        }
        self.make_way(self.steps(self.move_data(wanted).len));
        self.start(wanted, true);
    }

    pub(crate) fn look_at(&mut self, x: f64, y: f64, hold_ms: f64) {
        self.still_until = 0;
        if !self.size.touch {
            return;
        }
        let [side, up, down] = self.rig.touch.look;
        let height = clamp(finite(y), -1.0, 1.0);
        self.aim_yaw = clamp(finite(x), -1.0, 1.0) * side;
        self.aim_pitch = height * if height > 0.0 { up } else { down };
        self.aim_until =
            self.tick + self.steps(clamp(finite(hold_ms), 0.0, self.rig.max_rest_ms) / 1000.0);
    }

    pub(crate) fn set_hover(&mut self, on: bool) {
        self.still_until = 0;
        self.hover = on && self.size.touch;
    }

    pub(crate) fn tap(&mut self) {
        self.still_until = 0;
        if !self.size.touch {
            return;
        }
        let touch = &self.rig.touch;
        let quick = (self.tick - self.last_tap) as f64 * self.step_ms < touch.tap_gap_ms;
        self.quick_taps = if quick { self.quick_taps + 1 } else { 1 };
        self.last_tap = self.tick;
        if self.quick_taps >= touch.dizzy_taps {
            self.quick_taps = 0;
            let ends = touch.dizzy.list().iter().filter_map(|cue| {
                let len = self.move_data(cue.play?).len;
                Some(self.steps(cue.at) + self.steps(len))
            });
            self.make_way(ends.max().unwrap_or(0));
            for cue in touch.dizzy.list() {
                self.plan_cue(self.tick, *cue, 1.0, true);
            }
            // The first move starts now, so one more tap finds a face that is busy.
            self.run_due();
        } else if self.running.is_empty() {
            let last = self.last_tapped;
            let wanted = self.pick_one(TAPS.iter().filter(|wanted| Some(**wanted) != last));
            self.last_tapped = wanted.copied();
            if let Some(wanted) = wanted {
                self.play(*wanted);
            }
        }
    }

    pub(crate) fn drag_start(&mut self) {
        self.still_until = 0;
        if !self.size.touch {
            return;
        }
        self.held = true;
        self.springs.drag_yaw.speed = 0.0;
        self.springs.drag_pitch.speed = 0.0;
        self.last_drag = self.tick;
    }

    pub(crate) fn drag_by(&mut self, dx_px: f64, dy_px: f64, dt_ms: f64) {
        self.still_until = 0;
        if !self.held {
            return;
        }
        let touch = &self.rig.touch;
        let degrees_per_px = touch.drag_turn / self.size_px;
        let turn = clamp(finite(dx_px), -MAX_DRAG_PX, MAX_DRAG_PX) * degrees_per_px;
        let nod = clamp(finite(dy_px), -MAX_DRAG_PX, MAX_DRAG_PX) * degrees_per_px;
        let seconds = finite(dt_ms).max(touch.drag_min_ms) / 1000.0;
        let yaw = &mut self.springs.drag_yaw;
        yaw.at += turn;
        yaw.speed = touch.drag_smooth * yaw.speed + (1.0 - touch.drag_smooth) * turn / seconds;
        let pitch = &mut self.springs.drag_pitch;
        pitch.at = clamp(pitch.at - nod, -touch.drag_pitch, touch.drag_pitch);
        self.last_drag = self.tick;
    }

    pub(crate) fn drag_end(&mut self) {
        self.still_until = 0;
        self.release();
    }

    // Time -----------------------------------------------------------------------------------------------------------

    pub(crate) fn advance(&mut self, dt_ms: f64) {
        self.carry_ms += clamp(finite(dt_ms), 0.0, MAX_ADVANCE_MS);
        // The small share keeps a sum of frames and one long wait on the same step.
        let mut steps = (self.carry_ms / self.step_ms + 1e-6).floor() as i64;
        self.carry_ms = (self.carry_ms - steps as f64 * self.step_ms).max(0.0);
        if self.is_still() {
            self.tick += steps;
            self.still_until = self.tick + self.max_rest();
            return;
        }
        let mut moved = 0;
        while steps > 0 {
            if self.tick < self.still_until {
                let rest = steps.min(self.still_until - self.tick);
                self.tick += rest;
                steps -= rest;
            } else {
                // A stalled frame must not make the head jump, so motion past the limit is dropped.
                if moved == self.max_steps {
                    return;
                }
                moved += 1;
                self.step();
                steps -= 1;
            }
        }
    }

    pub(crate) fn next_wake_ms(&self) -> f64 {
        ((self.still_until - self.tick) as f64 * self.step_ms - self.carry_ms).max(0.0)
    }

    pub(crate) fn rest_pose(&self) -> FacePose {
        rest_pose(self.rig, self.state, &self.rises)
    }

    pub(crate) fn read(&self) -> FacePose {
        if self.is_still() {
            return self.rest_pose();
        }
        let springs = &self.springs;
        let moves = &self.moves;
        let yaw = moves.yaw + springs.drag_yaw.at + springs.rest_yaw.at;
        let pitch = moves.pitch + springs.drag_pitch.at + springs.rest_pitch.at;
        let [low, high] = self.rig.ears.limit;
        FacePose {
            art: self.shown,
            gaze_yaw: springs.gaze_yaw.at + yaw,
            gaze_pitch: springs.gaze_pitch.at + pitch,
            head_yaw: springs.head_yaw.at + yaw,
            head_pitch: springs.head_pitch.at + pitch,
            roll: springs.roll.at + moves.roll,
            tx: springs.tx.at,
            ty: springs.ty.at + moves.ty,
            sq: springs.sq.at * moves.sq,
            zoom: springs.zoom.at * moves.zoom,
            open: self.open(),
            round: clamp(springs.round.at, 0.0, 1.0),
            mouth: self.mouth,
            flap_left: clamp(springs.ear_left.at, low, high),
            flap_right: clamp(springs.ear_right.at, low, high),
            rise: springs.rise.at,
        }
    }

    fn is_still(&self) -> bool {
        self.size.fps == 0
    }

    /// The state has lasted long enough to slow down.
    fn is_calm(&self) -> bool {
        self.tick - self.since >= self.steps(self.rig.calm_after)
    }

    fn steps(&self, seconds: f64) -> i64 {
        nearest(seconds * self.rig.steps_per_second) as i64
    }

    fn max_rest(&self) -> i64 {
        self.steps(self.rig.max_rest_ms / 1000.0)
    }

    /// Seconds since a step.
    fn time_since(&self, start: i64) -> f64 {
        (self.tick - start) as f64 * self.step_seconds
    }

    fn step(&mut self) {
        self.tick += 1;
        self.run_due();
        if self.tick >= self.next_move && self.running.is_empty() && !self.held {
            self.choose_move();
        }
        if self.tick >= self.next_blink {
            self.blink();
            let blink = &self.rig.blink;
            let wait = if self.random.between(0.0, 1.0) < blink.double_chance {
                blink.double_after
            } else {
                self.pick(blink.every)
            };
            self.next_blink = self.tick + self.steps(wait);
        }
        let tick = self.tick;
        self.running.retain(|running| tick < running.end);
        if self.lids.end_timers(tick) {
            self.shown = self.state;
        }
        // A finger that stops moving has no speed left.
        if self.held && (tick - self.last_drag) as f64 * self.step_ms > self.rig.touch.drag_stale_ms
        {
            self.springs.drag_yaw.speed = 0.0;
        }
        self.follow();
        self.settle();
    }

    // Plans ----------------------------------------------------------------------------------------------------------

    /// Starts the current state's plan, `delay` steps from now.
    fn enter(&mut self, delay: i64) {
        let start = self.tick + delay;
        self.since = start;
        self.breath_start = start;
        let still_asked = self.tick < self.asked_until;
        self.plan.keep(|planned| planned.asked && still_asked, 0);
        self.bag.clear();
        self.turn_in_order = 0;
        // An inspect that goes on keeps its look and goes home by itself.
        if !self.plan.go_home() {
            self.go_home();
        }
        let rule = self.rule;
        for cue in self.open_state().list() {
            self.plan_cue(start, *cue, 1.0, false);
        }
        self.next_move = if rule.bag.entries().is_empty() {
            NEVER
        } else {
            let wait = self.pick(rule.first);
            start + self.steps(wait)
        };
        self.next_blink = if rule.blink {
            let wait = self.pick(self.rig.blink.first);
            start + self.steps(wait)
        } else {
            NEVER
        };
    }

    /// The cues the state starts with: not the same choice again, and none with a full turn too soon after another.
    fn open_state(&mut self) -> Cues {
        let enter = self.rule.enter;
        if enter.len() < 2 {
            return enter.first().copied().unwrap_or(Cues::NONE);
        }
        let may_turn = self.may_turn();
        let turns = |cue: &Cue| cue.play.is_some_and(|play| self.move_data(play).full_turn);
        let fits = |i: &usize| {
            Some(*i) != self.opening && (may_turn || !enter[*i].list().iter().any(turns))
        };
        let choices: Vec<usize> = (0..enter.len()).filter(fits).collect();
        self.opening = self.pick_one(choices.into_iter());
        self.opening.map_or(Cues::NONE, |i| enter[i])
    }

    fn pick_one<T>(&mut self, mut choices: impl Iterator<Item = T> + Clone) -> Option<T> {
        let count = choices.clone().count() as f64;
        choices.nth(self.random.between(0.0, count).floor() as usize)
    }

    /// Clears the stage for something the person asked for. What the state must still play comes after it.
    fn make_way(&mut self, steps: i64) {
        self.stop_moves();
        // Those plans already wait for an earlier request, so only the time this one adds counts.
        let delay = self.tick + steps - self.tick.max(self.asked_until);
        let plays = |planned: &Planned| matches!(&planned.what, Plan::Cue { cue, .. } if cue.play.is_some());
        self.plan
            .keep(|planned| !planned.asked && plays(planned), delay);
        self.go_home();
        self.asked_until = self.tick + steps;
        self.wait_at_least(steps + self.steps(self.rig.touch.pause_after));
    }

    fn go_home(&mut self) {
        self.look_yaw = 0.0;
        self.tilt = 0.0;
        self.look_pitch = self.rule.pose.gaze_pitch;
        self.round_eyes = false;
    }

    fn wait_at_least(&mut self, steps: i64) {
        if self.next_move != NEVER {
            self.next_move = self.next_move.max(self.tick + steps);
        }
    }

    /// A range of one value draws no random number.
    fn pick(&mut self, [low, high]: Range) -> f64 {
        if low == high {
            low
        } else {
            self.random.between(low, high)
        }
    }

    /// Random numbers are drawn here, yaw before pitch, so the order of cues in the data fixes the sequence.
    fn plan_cue(&mut self, start: i64, cue: Cue, side: f64, asked: bool) {
        let yaw = cue.yaw.map_or(0.0, |range| self.pick(range));
        let pitch = cue.pitch.map_or(0.0, |range| self.pick(range));
        let what = Plan::Cue {
            cue,
            yaw,
            pitch,
            side,
        };
        let at = start + self.steps(cue.at);
        self.plan.add(Planned { at, asked, what });
    }

    fn run_due(&mut self) {
        while let Some(planned) = self.plan.take_due(self.tick) {
            self.run(planned);
        }
    }

    fn run(&mut self, planned: Planned) {
        match planned.what {
            Plan::Blink => self.blink(),
            Plan::Kick { left, right } => {
                self.springs.ear_left.speed += left;
                self.springs.ear_right.speed += right;
            }
            Plan::Cue {
                cue,
                yaw,
                pitch,
                side,
            } => {
                let before = self.look_yaw;
                if cue.home {
                    self.go_home();
                }
                if cue.yaw.is_some() {
                    self.look_yaw = yaw * side;
                }
                if cue.pitch.is_some() {
                    self.look_pitch = pitch;
                }
                if let Some(tilt) = cue.tilt {
                    self.tilt = tilt * side;
                }
                if let Some(round) = cue.round {
                    self.round_eyes = round;
                }
                if (self.look_yaw - before).abs() > self.rig.blink.gaze_jump {
                    self.blink();
                }
                if let Some(wanted) = cue.play {
                    let small = cue.after_big.filter(|_| self.big);
                    self.start(small.unwrap_or(wanted), planned.asked);
                }
            }
        }
    }

    fn choose_move(&mut self) {
        let rule = self.rule;
        let entry = match rule.order {
            Order::Loop => {
                let bag = rule.bag.entries();
                let entry = bag[self.turn_in_order % bag.len()];
                self.turn_in_order = (self.turn_in_order + 1) % bag.len();
                Some(entry)
            }
            Order::Shuffle => self.draw(),
        };
        let steps = match entry {
            None => 0,
            Some(BagEntry::Move(wanted)) => self.start(wanted, false),
            Some(BagEntry::Gesture(i)) => self.gesture(&GESTURES[usize::from(i)]),
        };
        let times = if self.is_calm() { rule.calm_pause } else { 1.0 };
        let pause = self.pick(rule.pause) * times;
        self.next_move = self.tick + steps + self.steps(pause);
    }

    /// Plans a gesture from now and returns its length in steps.
    fn gesture(&mut self, gesture: &'static Gesture) -> i64 {
        self.big = false;
        let side = if gesture.mirror && self.random.between(0.0, 1.0) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let len = self.pick(gesture.len);
        let steps = self.steps(len);
        for cue in gesture.cues.list() {
            self.plan_cue(self.tick, *cue, side, false);
        }
        if gesture.home {
            let home = Cue::home_at(steps as f64 / self.rig.steps_per_second);
            self.plan_cue(self.tick, home, 1.0, false);
        }
        // Cues due now take effect in this step.
        self.run_due();
        steps
    }

    /// Next entry of the shuffled bag: never what was played last, no big move after another, and no full turn too soon.
    fn draw(&mut self) -> Option<BagEntry> {
        let source = self.rule.bag.entries();
        for _ in 0..2 {
            if self.bag.is_empty() {
                self.bag.extend(source);
                for i in (1..self.bag.len()).rev() {
                    let j = self.random.between(0.0, i as f64 + 0.999).floor() as usize;
                    self.bag.swap(i, j.min(i));
                }
            }
            for i in (0..self.bag.len()).rev() {
                let entry = self.bag[i];
                let (played, too_soon, big) = match entry {
                    BagEntry::Gesture(_) => (entry, false, false),
                    BagEntry::Move(wanted) => {
                        let name = self.variant(wanted);
                        let data = &self.rig.moves[name as usize];
                        let too_soon = data.full_turn && !self.may_turn();
                        (BagEntry::Move(name), too_soon, data.big)
                    }
                };
                let again = self.last == Some(played) || (self.big && big);
                if !too_soon && again && source.len() > 1 {
                    continue;
                }
                self.bag.remove(i);
                if too_soon {
                    continue;
                }
                self.last = Some(played);
                return Some(entry);
            }
            self.bag.clear();
        }
        None
    }

    // Moves ----------------------------------------------------------------------------------------------------------

    /// The move this size and this face make when they are asked for another.
    fn variant(&self, wanted: MoveName) -> MoveName {
        let sized = self.size.replace[wanted as usize];
        if self.has_ears {
            sized
        } else {
            self.rig.member_moves[sized as usize]
        }
    }

    fn move_data(&self, wanted: MoveName) -> &'static Move {
        &self.rig.moves[self.variant(wanted) as usize]
    }

    fn may_turn(&self) -> bool {
        self.tick - self.last_full_turn >= self.steps(self.rig.full_turn_gap)
    }

    /// Starts a move now and returns its length in steps. A full turn nobody asked for is skipped when it is too soon.
    fn start(&mut self, wanted: MoveName, asked: bool) -> i64 {
        let data = self.move_data(wanted);
        if data.full_turn {
            if !asked && !self.may_turn() {
                return 0;
            }
            self.last_full_turn = self.tick;
        }
        self.big = data.big;
        // Also for a move from a cue or a person, so the first draw after it does not repeat it.
        self.last = Some(BagEntry::Move(self.variant(wanted)));
        let steps = self.steps(data.len);
        self.running.push(Running {
            data,
            start: self.tick,
            end: self.tick + steps,
        });
        for cue in data.gaze.list() {
            self.plan_cue(self.tick, *cue, 1.0, asked);
        }
        if self.rule.blink {
            for [at] in data.blink.groups() {
                let at = self.tick + self.steps(at);
                let what = Plan::Blink;
                self.plan.add(Planned { at, asked, what });
            }
        }
        if let Some([at, left, right]) = data.ear_kick
            && self.has_ears
        {
            let at = self.tick + self.steps(at);
            let what = Plan::Kick { left, right };
            self.plan.add(Planned { at, asked, what });
        }
        if data.lid.is_some() && self.next_blink != NEVER {
            let after = self.tick + steps + self.steps(self.rig.blink.first[0]);
            self.next_blink = self.next_blink.max(after);
        }
        steps
    }

    /// Hands the pose of the running moves to the springs, so a face that is interrupted does not jump.
    fn stop_moves(&mut self) {
        if self.running.is_empty() {
            return;
        }
        let lids = self.open();
        let Offsets { sq, zoom, .. } = self.moves;
        self.running.clear();
        self.hand_over();
        let springs = &mut self.springs;
        springs.sq.at *= sq;
        springs.zoom.at *= zoom;
        springs.rest_yaw.speed += self.turn_speed;
        springs.rest_pitch.speed += self.nod_speed;
        self.turn_speed = 0.0;
        self.nod_speed = 0.0;
        if lids < 1.0 && self.open() > lids {
            self.lids.blink_from(lids, self.tick);
        }
    }

    /// Another size draws less of a turn or a jump. The springs take the difference.
    fn rescale_moves(&mut self) {
        if !self.running.is_empty() {
            self.hand_over();
        }
    }

    /// Reads the moves again and gives what they no longer do to the springs.
    fn hand_over(&mut self) {
        let before = self.moves;
        self.moves = self.read_moves();
        let now = self.moves;
        let springs = &mut self.springs;
        springs.rest_yaw.at = wrap_degrees(springs.rest_yaw.at + before.yaw - now.yaw);
        springs.rest_pitch.at = wrap_degrees(springs.rest_pitch.at + before.pitch - now.pitch);
        springs.roll.at += before.roll - now.roll;
        springs.ty.at += before.ty - now.ty;
    }

    fn read_moves(&self) -> Offsets {
        offsets(&self.running, self.size, |start| self.time_since(start))
    }

    // Lids -----------------------------------------------------------------------------------------------------------

    fn blink(&mut self) {
        if self.rule.blink {
            self.lids.blink(self.tick);
        }
    }

    /// The most closed of a blink, a state change and a move's own lids.
    fn open(&self) -> f64 {
        let moves = self.running.iter().filter_map(|running| {
            let lid = running.data.lid?;
            Some(lid.at(self.time_since(running.start)))
        });
        let timers = self.lids.open(self.tick).into_iter();
        timers.chain(moves).reduce(f64::min).unwrap_or(1.0)
    }

    /// 0 between breaths, 1 when the lungs are full.
    fn breath(&self) -> f64 {
        let Some(breath) = &self.rule.breath else {
            return 0.0;
        };
        let time = self.time_since(self.breath_start);
        if time <= 0.0 || time >= breath.count * breath.period {
            return 0.0;
        }
        (1.0 - (2.0 * PI * time / breath.period).cos()) / 2.0
    }

    // Pose -----------------------------------------------------------------------------------------------------------

    /// Sets every target and moves the springs one step.
    fn follow(&mut self) {
        let Rig { follow, ears, .. } = self.rig;
        let StateMotion { pose, aware, .. } = self.rule;
        let turn = self.size.turn;
        let before = self.moves;
        self.moves = self.read_moves();
        // A jump of more than half a turn is the end of a full one.
        let speed = |change: f64| {
            if change.abs() > 180.0 {
                0.0
            } else {
                change / self.step_seconds
            }
        };
        self.turn_speed = speed(self.moves.yaw - before.yaw);
        self.nod_speed = speed(self.moves.pitch - before.pitch);

        let aimed = *aware && self.tick < self.aim_until;
        let (yaw, mut pitch) = if aimed {
            (self.aim_yaw, self.aim_pitch)
        } else {
            (self.look_yaw, self.look_pitch)
        };
        let lungs = self.breath();
        if self.rule.breath.is_some() {
            self.mouth = if self.size.breath_mouth { lungs } else { 0.0 };
        } else if self.shown == self.state {
            self.mouth = 0.0;
        }
        let mut ty = pose.ty;
        let mut sq = pose.sq;
        // Agents work for hours, so the bob ends with the lively first minute and the face can rest after it.
        if let Some(bob) = &self.rule.bob
            && !self.is_calm()
        {
            let wave =
                (2.0 * PI * bob.hz * (self.tick - self.since) as f64 * self.step_seconds).sin();
            ty += bob.ty * wave;
            sq += bob.sq * wave;
        }
        if let Some(breath) = &self.rule.breath {
            pitch += breath.gaze_pitch * lungs;
            ty += breath.ty * lungs;
            sq += breath.sq * lungs;
        }
        let [new, old] = [self.state, self.shown].map(|state| self.rises[state as usize]);
        let rise = new.max(old);
        let mut round = if *aware && (self.round_eyes || self.hover) {
            1.0
        } else {
            0.0_f64
        };
        for running in &self.running {
            if let Some(track) = running.data.round {
                round = round.max(track.at(self.time_since(running.start)));
            }
        }

        let springs = &mut self.springs;
        springs.gaze_yaw.target = yaw;
        springs.gaze_pitch.target = pitch;
        springs.head_yaw.target = yaw * follow.head_yaw * turn;
        springs.head_pitch.target =
            pose.head_pitch + (pitch - pose.gaze_pitch) * follow.head_pitch * turn;
        springs.roll.target = pose.roll + (yaw * follow.roll + self.tilt) * turn;
        springs.tx.target = yaw * follow.tx;
        springs.ty.target = ty;
        springs.sq.target = sq;
        springs.round.target = round;
        // The eyes of the last state keep their height until the lids have closed over them.
        springs.rise.target = rise;
        if self.has_ears {
            let lift_speed = (self.moves.ty - before.ty) / self.step_seconds;
            let flap = pose.flap
                + clamp(lift_speed * ears.lift[0], ears.lift[1], ears.lift[2])
                + clamp(
                    (self.turn_speed + springs.drag_yaw.speed + springs.rest_yaw.speed).abs()
                        * ears.turn[0],
                    0.0,
                    ears.turn[1],
                );
            springs.ear_left.target = flap + springs.gaze_yaw.speed * ears.gaze;
            springs.ear_right.target = flap - springs.gaze_yaw.speed * ears.gaze;
        }

        for spring in springs.body() {
            spring.step(self.step_seconds);
        }
        if !self.held {
            for spring in springs.drag() {
                spring.step(self.step_seconds);
            }
        }
    }

    /// Finds out how long the pose stays as it is.
    fn settle(&mut self) {
        if self.held || !self.running.is_empty() || self.lids.busy() {
            return;
        }
        if self.rule.bob.is_some() && !self.is_calm() {
            return;
        }
        if let Some(breath) = &self.rule.breath
            && self.time_since(self.breath_start) < breath.count * breath.period
        {
            return;
        }
        let springs = &mut self.springs;
        if !(springs.body().iter().all(|spring| spring.settled())
            && springs.drag().iter().all(|spring| spring.settled()))
        {
            return;
        }
        let mut next = self
            .next_move
            .min(self.next_blink)
            .min(self.tick + self.max_rest());
        if let Some(at) = self.plan.next_at() {
            next = next.min(at);
        }
        if self.rule.aware && self.tick < self.aim_until {
            next = next.min(self.aim_until);
        }
        if next - 1 <= self.tick {
            return;
        }
        let springs = &mut self.springs;
        for spring in springs.body() {
            spring.place(spring.target);
        }
        for spring in springs.drag() {
            spring.place(spring.target);
        }
        self.still_until = next - 1;
    }

    fn release(&mut self) {
        if !self.held {
            return;
        }
        self.held = false;
        let touch = &self.rig.touch;
        let drag = &mut self.springs.drag_yaw;
        drag.speed = clamp(drag.speed, -touch.drag_max_speed, touch.drag_max_speed);
        drag.at -= 360.0 * nearest((drag.at + drag.speed * touch.drag_coast) / 360.0);
        if drag.at.abs() > 180.0 {
            self.last_full_turn = self.tick;
        }
        self.wait_at_least(self.steps(touch.pause_after));
    }

    /// Puts every part where the still picture of the state has it and forgets all plans.
    fn settle_at_rest(&mut self) {
        let pose = self.rest_pose();
        let springs = &mut self.springs;
        for spring in springs.body() {
            spring.place(0.0);
        }
        for spring in springs.drag() {
            spring.place(0.0);
        }
        springs.gaze_pitch.place(pose.gaze_pitch);
        springs.head_pitch.place(pose.head_pitch);
        springs.roll.place(pose.roll);
        springs.ty.place(pose.ty);
        springs.sq.place(pose.sq);
        springs.zoom.place(pose.zoom);
        springs.rise.place(pose.rise);
        if self.has_ears {
            springs.ear_left.place(pose.flap_left);
            springs.ear_right.place(pose.flap_right);
        }
        self.running.clear();
        self.moves = NO_OFFSETS;
        self.turn_speed = 0.0;
        self.nod_speed = 0.0;
        self.shown = self.state;
        self.lids.clear();
        self.hover = false;
        self.held = false;
        self.aim_until = 0;
        self.plan.clear();
        self.bag.clear();
        self.next_move = NEVER;
        self.next_blink = NEVER;
        self.mouth = 0.0;
        self.asked_until = 0;
    }
}
