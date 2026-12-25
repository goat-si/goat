// Parity-Pair: crates/goat2-bot-face/src/motion.rs
// Parity-Pair: crates/goat2-bot-face/src/lids.rs
// Parity-Pair: crates/goat2-bot-face/src/moves.rs
// Parity-Pair: crates/goat2-bot-face/src/plans.rs
// Parity-Pair: crates/goat2-bot-face/src/pose.rs
// Parity-Pair: crates/goat2-bot-face/src/springs.rs
// What a face does over time: which move comes next, the springs that carry it, and when it rests. The clock counts
// whole steps, so the same calls give the same pose at any frame rate.
import { clamp, finite, hashSeed, item, nearest, Random, Spring, trackAt, wrapDegrees } from "./math.ts";
import type { FaceRig, RigCue, RigMember, RigMoveData, RigRange, RigState } from "./rig.ts";
import { type RigMove, type RigSize, sizeRule } from "./sizes.ts";
import type { FaceMove, FaceState } from "./types.ts";

/** Everything the drawing needs, in degrees and units of the "2 2 20 20" box. */
export interface FacePose {
  /** Whose eyes are drawn. On a state change they swap while the lids are closed. */
  art: FaceState;
  gazeYaw: number;
  gazePitch: number;
  headYaw: number;
  headPitch: number;
  roll: number;
  tx: number;
  /** Down is positive. */
  ty: number;
  sq: number;
  zoom: number;
  /** How far the lids are open. */
  open: number;
  /** 0 for the state's own eyes, 1 for round ones. */
  round: number;
  /** How far the sleeping mouth is open. */
  mouth: number;
  flapLeft: number;
  flapRight: number;
  /** How much higher than usual the eyes and the mouth of a member shape stand. */
  rise: number;
}

type Planned =
  | { readonly at: number; readonly kind: "cue"; readonly cue: RigCue; readonly yaw: number; readonly pitch: number; readonly side: number; readonly asked: boolean }
  | { readonly at: number; readonly kind: "blink"; readonly asked: boolean }
  | { readonly at: number; readonly kind: "kick"; readonly left: number; readonly right: number; readonly asked: boolean };

interface Running {
  readonly data: RigMoveData;
  readonly start: number;
  readonly end: number;
}

const NEVER = Number.MAX_SAFE_INTEGER;
/** Settling limits: degrees, and units or shares. */
const DEGREES = 0.02;
const UNITS = 0.0005;

export function restPose(rig: FaceRig, state: FaceState, out: FacePose, rises: RigMember["rise"]): FacePose {
  const pose = rig.states[state].restPose ? rig.states[state].pose : null;
  out.art = state;
  out.gazeYaw = out.headYaw = out.tx = out.round = out.mouth = 0;
  out.gazePitch = pose?.gazePitch ?? 0;
  out.headPitch = pose?.headPitch ?? 0;
  out.roll = pose?.roll ?? 0;
  out.ty = pose?.ty ?? 0;
  out.sq = pose?.sq ?? 1;
  out.zoom = out.open = 1;
  out.flapLeft = out.flapRight = pose?.flap ?? 0;
  out.rise = rises?.[state] ?? 0;
  return out;
}

export const newPose = (): FacePose => ({
  art: "idle",
  gazeYaw: 0,
  gazePitch: 0,
  headYaw: 0,
  headPitch: 0,
  roll: 0,
  tx: 0,
  ty: 0,
  sq: 1,
  zoom: 1,
  open: 1,
  round: 0,
  mouth: 0,
  flapLeft: 0,
  flapRight: 0,
  rise: 0,
});

export class FaceMotion {
  private readonly rig: FaceRig;
  private readonly hasEars: boolean;
  private readonly rises: RigMember["rise"];
  private readonly random: Random;
  private readonly stepMs: number;
  private readonly stepSeconds: number;
  private readonly maxSteps: number;

  private size: RigSize;
  private sizePx: number;
  private state: FaceState;
  private rule: RigState;
  /** The state whose eyes are drawn. */
  private shown: FaceState;

  /** Steps since the start. */
  private tick = 0;
  /** Time not yet turned into a step. */
  private carryMs = 0;
  /** The pose does not change up to and including this step. */
  private stillUntil = 0;
  private since = 0;

  private plan: Planned[] = [];
  private running: Running[] = [];
  private bag: string[] = [];
  private last = "";
  /** The last move was a big one. */
  private big = false;
  /** The cues the last state with a choice of them started with. */
  private opening: readonly RigCue[] | null = null;
  private turnInOrder = 0;
  private nextMove = NEVER;
  private nextBlink = NEVER;
  private lastFullTurn: number;
  private blinkStart = -1;
  private swapStart = -1;
  private breathStart = 0;
  /** How far the sleeping mouth is open. It keeps its size until the eyes of the next state replace it. */
  private mouth = 0;
  /** Everything the person asked for is over at this step. */
  private askedUntil = 0;

  private lookYaw = 0;
  private lookPitch = 0;
  private tilt = 0;
  private roundEyes = false;

  private aimYaw = 0;
  private aimPitch = 0;
  private aimUntil = 0;
  private hover = false;
  private held = false;
  private lastDrag = 0;
  private lastTap = -NEVER;
  private quickTaps = 0;
  private lastTapped: FaceMove | null = null;

  private readonly gazeYaw: Spring;
  private readonly gazePitch: Spring;
  private readonly headYaw: Spring;
  private readonly headPitch: Spring;
  private readonly roll: Spring;
  private readonly tx: Spring;
  private readonly ty: Spring;
  private readonly sq: Spring;
  private readonly zoom: Spring;
  private readonly round: Spring;
  private readonly earLeft: Spring;
  private readonly earRight: Spring;
  private readonly dragYaw: Spring;
  private readonly dragPitch: Spring;
  /** What is left of a turn that was cut short, on its way back to the front. */
  private readonly restYaw: Spring;
  private readonly restPitch: Spring;
  private readonly rise: Spring;
  private readonly springs: readonly Spring[];

  // The moves' own offsets at the current step.
  private moveYaw = 0;
  private movePitch = 0;
  private moveRoll = 0;
  private moveTy = 0;
  private moveSq = 1;
  private moveZoom = 1;
  /** Degrees per second of the moves. A finished full turn drops 360 degrees at once, which is no speed. */
  private turnSpeed = 0;
  private nodSpeed = 0;

  constructor(rig: FaceRig, hasEars: boolean, seed: string, sizePx: number, state: FaceState, rises: RigMember["rise"]) {
    this.rises = rises;
    this.rig = rig;
    this.hasEars = hasEars;
    this.random = new Random(hashSeed(seed));
    this.stepMs = 1000 / rig.stepsPerSecond;
    this.stepSeconds = 1 / rig.stepsPerSecond;
    this.maxSteps = nearest(rig.maxMotionMs / this.stepMs);
    this.size = sizeRule(rig.sizes, sizePx);
    this.sizePx = sizePx;
    this.state = this.shown = state;
    this.rule = rig.states[state];
    this.lastFullTurn = -this.steps(rig.fullTurnGap);
    const { springs } = rig;
    this.gazeYaw = new Spring(springs.gazeYaw, 0, DEGREES, this.stepSeconds);
    this.gazePitch = new Spring(springs.gazePitch, 0, DEGREES, this.stepSeconds);
    this.headYaw = new Spring(springs.head, 0, DEGREES, this.stepSeconds);
    this.headPitch = new Spring(springs.head, 0, DEGREES, this.stepSeconds);
    this.roll = new Spring(springs.head, 0, DEGREES, this.stepSeconds);
    this.tx = new Spring(springs.tx, 0, UNITS, this.stepSeconds);
    this.ty = new Spring(springs.ty, 0, UNITS, this.stepSeconds);
    this.sq = new Spring(springs.sq, 1, UNITS, this.stepSeconds);
    this.zoom = new Spring(springs.zoom, 1, UNITS, this.stepSeconds);
    this.round = new Spring(springs.round, 0, UNITS, this.stepSeconds);
    this.earLeft = new Spring(springs.earLeft, 0, DEGREES, this.stepSeconds);
    this.earRight = new Spring(springs.earRight, 0, DEGREES, this.stepSeconds);
    this.dragYaw = new Spring(springs.dragYaw, 0, DEGREES, this.stepSeconds);
    this.dragPitch = new Spring(springs.dragPitch, 0, DEGREES, this.stepSeconds);
    this.restYaw = new Spring(springs.dragYaw, 0, DEGREES, this.stepSeconds);
    this.restPitch = new Spring(springs.dragPitch, 0, DEGREES, this.stepSeconds);
    this.rise = new Spring(springs.gazePitch, 0, UNITS, this.stepSeconds);
    this.springs = [
      this.gazeYaw,
      this.gazePitch,
      this.headYaw,
      this.headPitch,
      this.roll,
      this.tx,
      this.ty,
      this.sq,
      this.zoom,
      this.round,
      this.earLeft,
      this.earRight,
      this.dragYaw,
      this.dragPitch,
      this.restYaw,
      this.restPitch,
      this.rise,
    ];
    this.settleAtRest();
    if (!this.isStill) this.enter(0);
  }

  // Input ------------------------------------------------------------------------------------------------------------

  setState(state: FaceState): void {
    this.stillUntil = 0;
    if (state === this.state) return;
    const wakes = this.state === "sleeping";
    this.state = state;
    this.rule = this.rig.states[state];
    if (this.isStill) {
      this.settleAtRest();
      return;
    }
    const lids = this.lids();
    if (wakes) {
      this.stopMoves();
      this.plan.length = 0;
      this.askedUntil = this.tick + this.steps(this.moveData("wake").len);
    } else if (this.tick >= this.askedUntil) {
      this.stopMoves();
    }
    this.swapStart = this.tick - this.closingSteps(lids);
    // A move the person asked for goes on: a message that is sent nods, and the bot starts to read at once.
    this.enter(Math.max(0, this.askedUntil - this.tick));
    if (wakes) this.start("wake", true);
  }

  setSize(sizePx: number): void {
    this.stillUntil = 0;
    const wasStill = this.isStill;
    this.sizePx = sizePx;
    const size = sizeRule(this.rig.sizes, sizePx);
    if (size === this.size) return;
    this.size = size;
    if (this.isStill) {
      if (!wasStill) this.settleAtRest();
      return;
    }
    if (wasStill) this.enter(0);
    this.rescaleMoves();
    if (!this.size.touch) {
      this.hover = false;
      this.aimUntil = 0;
      this.release();
    }
  }

  play(move: FaceMove): void {
    this.stillUntil = 0;
    if (this.isStill) return;
    this.makeWay(this.steps(this.moveData(move).len));
    this.start(move, true);
  }

  lookAt(x: number, y: number, holdMs: number): void {
    this.stillUntil = 0;
    if (!this.size.touch) return;
    const [side, up, down] = this.rig.touch.look;
    const height = clamp(finite(y), -1, 1);
    this.aimYaw = clamp(finite(x), -1, 1) * side;
    this.aimPitch = height * (height > 0 ? up : down);
    this.aimUntil = this.tick + this.steps(clamp(finite(holdMs), 0, this.rig.maxRestMs) / 1000);
  }

  setHover(on: boolean): void {
    this.stillUntil = 0;
    this.hover = on && this.size.touch;
  }

  tap(): void {
    this.stillUntil = 0;
    if (!this.size.touch) return;
    const { taps, tapGapMs, dizzyTaps, dizzy } = this.rig.touch;
    this.quickTaps = (this.tick - this.lastTap) * this.stepMs < tapGapMs ? this.quickTaps + 1 : 1;
    this.lastTap = this.tick;
    if (this.quickTaps >= dizzyTaps) {
      this.quickTaps = 0;
      let end = 0;
      for (const { at, play } of dizzy) {
        if (play !== undefined) end = Math.max(end, this.steps(at) + this.steps(this.moveData(play).len));
      }
      this.makeWay(end);
      for (const cue of dizzy) this.planCue(this.tick, cue, 1, true);
      // The first move starts now, so one more tap finds a face that is busy.
      this.runDue();
    } else if (this.running.length === 0) {
      this.lastTapped = this.pickOne(taps.filter((move) => move !== this.lastTapped));
      this.play(this.lastTapped);
    }
  }

  dragStart(): void {
    this.stillUntil = 0;
    if (!this.size.touch) return;
    this.held = true;
    this.dragYaw.speed = this.dragPitch.speed = 0;
    this.lastDrag = this.tick;
  }

  dragBy(dxPx: number, dyPx: number, dtMs: number): void {
    this.stillUntil = 0;
    if (!this.held) return;
    const { dragTurn, dragPitch, dragSmooth, dragMinMs } = this.rig.touch;
    const degreesPerPx = dragTurn / this.sizePx;
    const turn = finite(dxPx) * degreesPerPx;
    const seconds = Math.max(dragMinMs, finite(dtMs)) / 1000;
    this.dragYaw.at += turn;
    this.dragYaw.speed = dragSmooth * this.dragYaw.speed + ((1 - dragSmooth) * turn) / seconds;
    this.dragPitch.at = clamp(this.dragPitch.at - finite(dyPx) * degreesPerPx, -dragPitch, dragPitch);
    this.lastDrag = this.tick;
  }

  dragEnd(): void {
    this.stillUntil = 0;
    this.release();
  }

  // Time -------------------------------------------------------------------------------------------------------------

  advance(dtMs: number): void {
    this.carryMs += Math.max(0, finite(dtMs));
    // The small share keeps a sum of frames and one long wait on the same step.
    let steps = Math.floor(this.carryMs / this.stepMs + 1e-6);
    this.carryMs = Math.max(0, this.carryMs - steps * this.stepMs);
    if (this.isStill) {
      this.tick += steps;
      this.stillUntil = this.tick + this.steps(this.rig.maxRestMs / 1000);
      return;
    }
    let moved = 0;
    while (steps > 0) {
      if (this.tick < this.stillUntil) {
        const rest = Math.min(steps, this.stillUntil - this.tick);
        this.tick += rest;
        steps -= rest;
      } else {
        // A stalled frame must not make the head jump, so motion past the limit is dropped.
        if (moved++ === this.maxSteps) return;
        this.step();
        steps--;
      }
    }
  }

  nextWakeMs(): number {
    return Math.max(0, (this.stillUntil - this.tick) * this.stepMs - this.carryMs);
  }

  read(out: FacePose): FacePose {
    if (this.isStill) return this.readRest(out);
    const yaw = this.moveYaw + this.dragYaw.at + this.restYaw.at;
    const pitch = this.movePitch + this.dragPitch.at + this.restPitch.at;
    const low = this.rig.ears.limit[0];
    const high = this.rig.ears.limit[1];
    out.art = this.shown;
    out.gazeYaw = this.gazeYaw.at + yaw;
    out.gazePitch = this.gazePitch.at + pitch;
    out.headYaw = this.headYaw.at + yaw;
    out.headPitch = this.headPitch.at + pitch;
    out.roll = this.roll.at + this.moveRoll;
    out.tx = this.tx.at;
    out.ty = this.ty.at + this.moveTy;
    out.sq = this.sq.at * this.moveSq;
    out.zoom = this.zoom.at * this.moveZoom;
    out.open = this.lids();
    out.round = clamp(this.round.at, 0, 1);
    out.mouth = this.mouth;
    out.flapLeft = clamp(this.earLeft.at, low, high);
    out.flapRight = clamp(this.earRight.at, low, high);
    out.rise = this.rise.at;
    return out;
  }

  /** The pose of the still picture. */
  readRest(out: FacePose): FacePose {
    return restPose(this.rig, this.state, out, this.rises);
  }

  private get isStill(): boolean {
    return this.size.fps === 0;
  }

  /** The state has lasted long enough to slow down. */
  private get isCalm(): boolean {
    return this.tick - this.since >= this.steps(this.rig.calmAfter);
  }

  private steps(seconds: number): number {
    return nearest(seconds * this.rig.stepsPerSecond);
  }

  private step(): void {
    this.tick++;
    this.runDue();
    if (this.tick >= this.nextMove && this.running.length === 0 && !this.held) this.chooseMove();
    if (this.tick >= this.nextBlink) {
      this.blink();
      const { doubleChance, doubleAfter, every } = this.rig.blink;
      this.nextBlink =
        this.tick + this.steps(this.random.between(0, 1) < doubleChance ? doubleAfter : this.pick(every));
    }
    this.endMoves();
    this.closeLidTimers();
    // A finger that stops moving has no speed left.
    if (this.held && (this.tick - this.lastDrag) * this.stepMs > this.rig.touch.dragStaleMs) this.dragYaw.speed = 0;
    this.follow();
    this.settle();
  }

  // Plans ------------------------------------------------------------------------------------------------------------

  /** Starts the current state's plan, delay steps from now. */
  private enter(delay: number): void {
    const start = this.tick + delay;
    this.since = this.breathStart = start;
    this.keepPlans((planned) => planned.asked && this.tick < this.askedUntil);
    this.bag.length = 0;
    this.turnInOrder = 0;
    // An inspect that goes on keeps its look and goes home by itself.
    if (!this.plan.some((planned) => planned.kind === "cue" && planned.cue.home === true)) this.goHome();
    for (const cue of this.open()) this.planCue(start, cue, 1, false);
    this.nextMove = this.rule.bag.length > 0 ? start + this.steps(this.pick(this.rule.first)) : NEVER;
    this.nextBlink = this.rule.blink ? start + this.steps(this.pick(this.rig.blink.first)) : NEVER;
  }

  /** The cues the state starts with: not the same choice again, and none with a full turn too soon after another. */
  private open(): readonly RigCue[] {
    const { enter } = this.rule;
    if (enter.length < 2) return enter[0] ?? [];
    const turns = ({ play }: RigCue) => play !== undefined && this.moveData(play).fullTurn;
    return (this.opening = this.pickOne(enter.filter((cues) => cues !== this.opening && (this.mayTurn() || !cues.some(turns)))));
  }

  private pickOne<T>(list: readonly T[]): T {
    return item(list, Math.floor(this.random.between(0, list.length)));
  }

  /** Clears the stage for something the person asked for. What the state must still play comes after it. */
  private makeWay(steps: number): void {
    this.stopMoves();
    // Those plans already wait for an earlier request, so only the time this one adds counts.
    const delay = this.tick + steps - Math.max(this.tick, this.askedUntil);
    this.keepPlans((planned) => !planned.asked && planned.kind === "cue" && planned.cue.play !== undefined, delay);
    this.goHome();
    this.askedUntil = this.tick + steps;
    this.waitAtLeast(steps + this.steps(this.rig.touch.pauseAfter));
  }

  /** Drops every plan but these, and moves these back by delay steps. */
  private keepPlans(keep: (planned: Planned) => boolean, delay = 0): void {
    let kept = 0;
    for (const planned of this.plan) if (keep(planned)) this.plan[kept++] = delay === 0 ? planned : { ...planned, at: planned.at + delay };
    this.plan.length = kept;
  }

  private goHome(): void {
    this.lookYaw = this.tilt = 0;
    this.lookPitch = this.rule.pose.gazePitch;
    this.roundEyes = false;
  }

  private waitAtLeast(steps: number): void {
    if (this.nextMove !== NEVER) this.nextMove = Math.max(this.nextMove, this.tick + steps);
  }

  private pick(range: RigRange): number {
    return range[0] === range[1] ? range[0] : this.random.between(range[0], range[1]);
  }

  private add(planned: Planned): void {
    let i = this.plan.length;
    while (i > 0 && item(this.plan, i - 1).at > planned.at) i--;
    this.plan.splice(i, 0, planned);
  }

  /** Random numbers are drawn here, yaw before pitch, so the order of cues in the data fixes the sequence. */
  private planCue(start: number, cue: RigCue, side: number, asked: boolean): void {
    this.add({
      at: start + this.steps(cue.at),
      kind: "cue",
      cue,
      yaw: cue.yaw === undefined ? 0 : this.pick(cue.yaw),
      pitch: cue.pitch === undefined ? 0 : this.pick(cue.pitch),
      side,
      asked,
    });
  }

  private runDue(): void {
    while (this.plan.length > 0 && item(this.plan, 0).at <= this.tick) {
      const next = item(this.plan, 0);
      this.plan.shift();
      this.run(next);
    }
  }

  private run(planned: Planned): void {
    if (planned.kind === "blink") {
      this.blink();
    } else if (planned.kind === "kick") {
      this.earLeft.speed += planned.left;
      this.earRight.speed += planned.right;
    } else {
      const { cue, side } = planned;
      const before = this.lookYaw;
      if (cue.home) this.goHome();
      if (cue.yaw !== undefined) this.lookYaw = planned.yaw * side;
      if (cue.pitch !== undefined) this.lookPitch = planned.pitch;
      if (cue.tilt !== undefined) this.tilt = cue.tilt * side;
      if (cue.round !== undefined) this.roundEyes = cue.round;
      if (Math.abs(this.lookYaw - before) > this.rig.blink.gazeJump) this.blink();
      if (cue.play !== undefined) this.start((this.big ? cue.afterBig : undefined) ?? cue.play, planned.asked);
    }
  }

  private chooseMove(): void {
    const { bag, order, pause, calmPause } = this.rule;
    const name = order === "loop" ? item(bag, this.turnInOrder++ % bag.length) : this.draw();
    let steps = 0;
    const gesture = name === null ? undefined : this.rig.gestures[name];
    if (gesture !== undefined) {
      this.big = false;
      const side = gesture.mirror && this.random.between(0, 1) < 0.5 ? -1 : 1;
      steps = this.steps(this.pick(gesture.len));
      for (const cue of gesture.cues) this.planCue(this.tick, cue, side, false);
      if (gesture.home) this.planCue(this.tick, { at: steps / this.rig.stepsPerSecond, home: true }, 1, false);
      // Cues due now take effect in this step.
      this.runDue();
    } else if (name !== null) {
      steps = this.start(name as FaceMove, false);
    }
    this.nextMove = this.tick + steps + this.steps(this.pick(pause) * (this.isCalm ? calmPause : 1));
  }

  /** Next entry of the shuffled bag: never what was played last, no big move after another, and no full turn too soon. */
  private draw(): string | null {
    const source = this.rule.bag;
    for (let round = 0; round < 2; round++) {
      if (this.bag.length === 0) {
        this.bag.push(...source);
        for (let i = this.bag.length - 1; i > 0; i--) {
          const j = Math.floor(this.random.between(0, i + 0.999));
          const other = item(this.bag, i);
          this.bag[i] = item(this.bag, j);
          this.bag[j] = other;
        }
      }
      for (let i = this.bag.length - 1; i >= 0; i--) {
        const name = item(this.bag, i);
        const played = this.rig.gestures[name] === undefined ? this.variant(name as FaceMove) : name;
        const data: RigMoveData | undefined = this.rig.moves[played as RigMove];
        const tooSoon = data?.fullTurn === true && !this.mayTurn();
        if (!tooSoon && source.length > 1 && (played === this.last || (this.big && data?.big === true))) continue;
        this.bag.splice(i, 1);
        if (tooSoon) continue;
        this.last = played;
        return name;
      }
      this.bag.length = 0;
    }
    return null;
  }

  // Moves ------------------------------------------------------------------------------------------------------------

  /** The move this size and this face make when they are asked for another. */
  private variant(move: FaceMove): RigMove {
    const sized = this.size.replace[move] ?? move;
    return this.hasEars ? sized : (this.rig.memberMoves[sized] ?? sized);
  }

  private moveData(move: FaceMove): RigMoveData {
    return this.rig.moves[this.variant(move)];
  }

  private mayTurn(): boolean {
    return this.tick - this.lastFullTurn >= this.steps(this.rig.fullTurnGap);
  }

  /** Starts a move now and returns its length in steps. A full turn nobody asked for is skipped when it is too soon. */
  private start(move: FaceMove, asked: boolean): number {
    const data = this.moveData(move);
    if (data.fullTurn) {
      if (!asked && !this.mayTurn()) return 0;
      this.lastFullTurn = this.tick;
    }
    this.big = data.big === true;
    // Also for a move from a cue or a person, so the first draw after it does not repeat it.
    this.last = this.variant(move);
    const steps = this.steps(data.len);
    this.running.push({ data, start: this.tick, end: this.tick + steps });
    for (const cue of data.gaze ?? []) this.planCue(this.tick, cue, 1, asked);
    if (this.rule.blink) for (const at of data.blink ?? []) this.add({ at: this.tick + this.steps(at), kind: "blink", asked });
    if (data.earKick !== undefined && this.hasEars) {
      const [at, left, right] = data.earKick;
      this.add({ at: this.tick + this.steps(at), kind: "kick", left, right, asked });
    }
    if (data.lid !== undefined && this.nextBlink !== NEVER) {
      this.nextBlink = Math.max(this.nextBlink, this.tick + steps + this.steps(this.rig.blink.first[0]));
    }
    return steps;
  }

  /** Hands the pose of the running moves to the springs, so a face that is interrupted does not jump. */
  private stopMoves(): void {
    if (this.running.length === 0) return;
    const lids = this.lids();
    const { moveSq, moveZoom, turnSpeed, nodSpeed } = this;
    this.running.length = 0;
    this.handOver();
    this.sq.at *= moveSq;
    this.zoom.at *= moveZoom;
    this.restYaw.speed += turnSpeed;
    this.restPitch.speed += nodSpeed;
    this.turnSpeed = this.nodSpeed = 0;
    if (lids < 1 && this.lids() > lids) this.blinkStart = this.tick - this.closingSteps(lids);
  }

  /** Another size draws less of a turn or a jump. The springs take the difference. */
  private rescaleMoves(): void {
    if (this.running.length > 0) this.handOver();
  }

  /** Reads the moves again and gives what they no longer do to the springs. */
  private handOver(): void {
    const { moveYaw, movePitch, moveRoll, moveTy } = this;
    this.readMoves();
    this.restYaw.at = wrapDegrees(this.restYaw.at + moveYaw - this.moveYaw);
    this.restPitch.at = wrapDegrees(this.restPitch.at + movePitch - this.movePitch);
    this.roll.at += moveRoll - this.moveRoll;
    this.ty.at += moveTy - this.moveTy;
  }

  private endMoves(): void {
    let kept = 0;
    for (const move of this.running) if (this.tick < move.end) this.running[kept++] = move;
    this.running.length = kept;
  }

  // Lids -------------------------------------------------------------------------------------------------------------

  private blink(): void {
    if (this.blinkStart < 0 && this.rule.blink) this.blinkStart = this.tick;
  }

  private closeLidTimers(): void {
    const { lid, swapAt } = this.rig.blink;
    const length = this.steps(item(lid, lid.length - 2));
    if (this.blinkStart >= 0 && this.tick - this.blinkStart >= length) this.blinkStart = -1;
    if (this.swapStart >= 0) {
      if (this.tick - this.swapStart >= this.steps(swapAt)) this.shown = this.state;
      if (this.tick - this.swapStart >= length) this.swapStart = -1;
    }
  }

  /** How many steps into a blink the closing lids are this far open, so a new blink goes on from there. */
  private closingSteps(open: number): number {
    const { lid } = this.rig.blink;
    let step = 0;
    while (step < this.steps(item(lid, 2)) && trackAt(lid, step * this.stepSeconds) > open) step++;
    return step;
  }

  /** The most closed of a blink, a state change and a move's own lids. */
  private lids(): number {
    const { lid } = this.rig.blink;
    let open = Infinity;
    if (this.blinkStart >= 0) open = trackAt(lid, (this.tick - this.blinkStart) * this.stepSeconds);
    if (this.swapStart >= 0) open = Math.min(open, trackAt(lid, (this.tick - this.swapStart) * this.stepSeconds));
    for (const move of this.running) {
      if (move.data.lid !== undefined) open = Math.min(open, trackAt(move.data.lid, (this.tick - move.start) * this.stepSeconds));
    }
    return open === Infinity ? 1 : open;
  }

  /** 0 between breaths, 1 when the lungs are full. */
  private breath(): number {
    const { breath } = this.rule;
    if (breath === null) return 0;
    const time = (this.tick - this.breathStart) * this.stepSeconds;
    if (time <= 0 || time >= breath.count * breath.period) return 0;
    return (1 - Math.cos((2 * Math.PI * time) / breath.period)) / 2;
  }

  // Pose -------------------------------------------------------------------------------------------------------------

  private readMoves(): void {
    let yaw = 0;
    let pitch = 0;
    let roll = 0;
    let ty = 0;
    let sq = 1;
    let zoom = 1;
    for (const { data, start } of this.running) {
      const time = (this.tick - start) * this.stepSeconds;
      const turn = data.fullTurn ? 1 : this.size.turn;
      if (data.yaw !== undefined) yaw += trackAt(data.yaw, time) * turn;
      if (data.pitch !== undefined) pitch += trackAt(data.pitch, time) * turn;
      if (data.roll !== undefined) roll += trackAt(data.roll, time) * turn;
      if (data.ty !== undefined) {
        const height = trackAt(data.ty, time);
        ty += height < 0 ? height * this.size.jump : height;
      }
      if (data.sq !== undefined) sq *= trackAt(data.sq, time);
      if (data.zoom !== undefined) zoom *= trackAt(data.zoom, time);
    }
    this.moveYaw = yaw;
    this.movePitch = pitch;
    this.moveRoll = roll;
    this.moveTy = ty;
    this.moveSq = sq;
    this.moveZoom = zoom;
  }

  /** Sets every target and moves the springs one step. */
  private follow(): void {
    const { follow, ears } = this.rig;
    const { pose, bob, breath, aware } = this.rule;
    const { turn } = this.size;
    const yawBefore = this.moveYaw;
    const tyBefore = this.moveTy;
    const pitchBefore = this.movePitch;
    this.readMoves();
    const turned = this.moveYaw - yawBefore;
    const nodded = this.movePitch - pitchBefore;
    this.turnSpeed = Math.abs(turned) > 180 ? 0 : turned / this.stepSeconds;
    this.nodSpeed = Math.abs(nodded) > 180 ? 0 : nodded / this.stepSeconds;

    const aimed = aware && this.tick < this.aimUntil;
    const lungs = this.breath();
    if (breath !== null) this.mouth = this.size.breathMouth ? lungs : 0;
    else if (this.shown === this.state) this.mouth = 0;
    const yaw = aimed ? this.aimYaw : this.lookYaw;
    const pitch = (aimed ? this.aimPitch : this.lookPitch) + (breath === null ? 0 : breath.gazePitch * lungs);
    this.gazeYaw.target = yaw;
    this.gazePitch.target = pitch;
    this.headYaw.target = yaw * follow.headYaw * turn;
    this.headPitch.target = pose.headPitch + (pitch - pose.gazePitch) * follow.headPitch * turn;
    this.roll.target = pose.roll + (yaw * follow.roll + this.tilt) * turn;
    this.tx.target = yaw * follow.tx;

    // Agents work for hours, so the bob ends with the lively first minute and the face can rest after it.
    const wave = bob === null || this.isCalm ? 0 : Math.sin(2 * Math.PI * bob.hz * (this.tick - this.since) * this.stepSeconds);
    this.ty.target = pose.ty + (bob === null ? 0 : bob.ty * wave) + (breath === null ? 0 : breath.ty * lungs);
    this.sq.target = pose.sq + (bob === null ? 0 : bob.sq * wave) + (breath === null ? 0 : breath.sq * lungs);

    // The eyes of the last state keep their height until the lids have closed over them.
    this.rise.target = Math.max(this.rises?.[this.state] ?? 0, this.rises?.[this.shown] ?? 0);

    let round = aware && (this.roundEyes || this.hover) ? 1 : 0;
    for (const { data, start } of this.running) {
      if (data.round !== undefined) round = Math.max(round, trackAt(data.round, (this.tick - start) * this.stepSeconds));
    }
    this.round.target = round;

    if (this.hasEars) {
      const liftSpeed = (this.moveTy - tyBefore) / this.stepSeconds;
      const flap =
        pose.flap +
        clamp(liftSpeed * ears.lift[0], ears.lift[1], ears.lift[2]) +
        clamp(Math.abs(this.turnSpeed + this.dragYaw.speed + this.restYaw.speed) * ears.turn[0], 0, ears.turn[1]);
      this.earLeft.target = flap + this.gazeYaw.speed * ears.gaze;
      this.earRight.target = flap - this.gazeYaw.speed * ears.gaze;
    }

    for (const spring of this.springs) {
      if (this.held && (spring === this.dragYaw || spring === this.dragPitch)) continue;
      spring.step();
    }
  }

  /** Finds out how long the pose stays as it is. */
  private settle(): void {
    if (this.held || this.running.length > 0 || this.blinkStart >= 0 || this.swapStart >= 0) return;
    if (this.rule.bob !== null && !this.isCalm) return;
    const { breath } = this.rule;
    if (breath !== null && (this.tick - this.breathStart) * this.stepSeconds < breath.count * breath.period) return;
    for (const spring of this.springs) if (!spring.settled) return;
    let next = Math.min(this.nextMove, this.nextBlink, this.tick + this.steps(this.rig.maxRestMs / 1000));
    if (this.plan.length > 0) next = Math.min(next, item(this.plan, 0).at);
    if (this.rule.aware && this.tick < this.aimUntil) next = Math.min(next, this.aimUntil);
    if (next - 1 <= this.tick) return;
    for (const spring of this.springs) spring.place(spring.target);
    this.stillUntil = next - 1;
  }

  private release(): void {
    if (!this.held) return;
    this.held = false;
    const { dragMaxSpeed, dragCoast } = this.rig.touch;
    const drag = this.dragYaw;
    drag.speed = clamp(drag.speed, -dragMaxSpeed, dragMaxSpeed);
    drag.at -= 360 * nearest((drag.at + drag.speed * dragCoast) / 360);
    if (Math.abs(drag.at) > 180) this.lastFullTurn = this.tick;
    this.waitAtLeast(this.steps(this.rig.touch.pauseAfter));
  }

  /** Puts every part where the still picture of the state has it and forgets all plans. */
  private settleAtRest(): void {
    const pose = this.rule.restPose ? this.rule.pose : null;
    for (const spring of this.springs) spring.place(0);
    this.gazePitch.place(pose?.gazePitch ?? 0);
    this.headPitch.place(pose?.headPitch ?? 0);
    this.roll.place(pose?.roll ?? 0);
    this.ty.place(pose?.ty ?? 0);
    this.sq.place(pose?.sq ?? 1);
    this.zoom.place(1);
    this.rise.place(this.rises?.[this.state] ?? 0);
    if (this.hasEars) {
      this.earLeft.place(pose?.flap ?? 0);
      this.earRight.place(pose?.flap ?? 0);
    }
    this.running.length = 0;
    this.moveYaw = this.movePitch = this.moveRoll = this.moveTy = 0;
    this.moveSq = this.moveZoom = 1;
    this.turnSpeed = this.nodSpeed = 0;
    this.shown = this.state;
    this.blinkStart = this.swapStart = -1;
    this.hover = this.held = false;
    this.aimUntil = 0;
    this.plan.length = this.bag.length = 0;
    this.nextMove = this.nextBlink = NEVER;
    this.mouth = this.askedUntil = 0;
  }
}
