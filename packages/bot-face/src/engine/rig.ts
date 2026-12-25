// Parity-Pair: crates/goat2-bot-face/src/rig.rs
// The shape of rig/face-rig.json, the data both engines read. Lengths are units of the "2 2 20 20" box, angles are
// degrees, times are seconds, unless a name says otherwise. scripts/build-rig.ts writes the file.
import data from "../../rig/face-rig.json" with { type: "json" };
import type { RigMove, RigSize } from "./sizes.ts";
import type { BotShape, FaceMove, FaceState } from "./types.ts";

/** x, y, x, y, ... */
export type RigPoints = readonly number[];
/** time, value, time, value, ... eased between pairs with q * q * (3 - 2 * q) and held before and after them. */
export type RigTrack = readonly number[];
/** Smallest and largest value. No random number is drawn when the two are equal. */
export type RigRange = readonly [number, number];

export interface RigEye {
  /** Contour, relative to the eye centre of the face. */
  readonly points: RigPoints;
  /** The round eye each point moves to, or null for an eye that never changes size (wink, sad, happy, asleep, connecting). */
  readonly round: RigPoints | null;
  /** Blinks and growth scale around this point, relative to the eye centre. */
  readonly pivot: readonly [number, number];
}

export interface RigMouth {
  /** Contour, relative to the middle of the two eye centres. */
  readonly points: RigPoints;
  readonly pivot: readonly [number, number];
  /** True for the sleeping mouth: it scales with the breath in x and y and is not drawn when closed. */
  readonly breath: boolean;
}

export interface RigArt {
  readonly left: RigEye;
  readonly right: RigEye;
  readonly mouth: RigMouth | null;
  readonly opacity: number;
}

export interface RigPart {
  /** -1 for the left of the screen, 1 for the right. */
  readonly side: -1 | 1;
  readonly ear: boolean;
  /** Where an ear bends. */
  readonly pivot: readonly [number, number];
  /**
   * The row of balls that fills the part, each as x, y, z, radius and how freely it hangs, 0 to 1. An ear bends down by
   * that share, and its depth is that of what hangs free.
   * z is a share of the head radius, towards the viewer.
   */
  readonly balls: readonly (readonly [number, number, number, number, number])[];
}

/** Placement shared by GOAT and the member shapes. */
export interface RigFace {
  /** Left and right eye centre. */
  readonly eyes: readonly [readonly [number, number], readonly [number, number]];
  /** Size of the round eye against the rig's art. */
  readonly roundScale: number;
  /** The ellipsoid the eyes and mouth lie on. */
  readonly ball: {
    readonly centre: readonly [number, number];
    readonly radii: readonly [number, number];
  };
  /**
   * How far the mouth moves up the face as the bot looks down, in units at a right angle. Only for a shape whose edge is
   * so close below the mouth that it would cut it.
   */
  readonly mouthLift?: number;
  /** Roll turns around this point. */
  readonly rollCentre: readonly [number, number];
  /** Squash and zoom keep this height in place. */
  readonly groundY: number;
}

export interface RigGoat extends RigFace {
  readonly centre: readonly [number, number];
  readonly radii: readonly [number, number];
  /** Points of the head ellipse, at equal angles from angle 0, clockwise on screen. */
  readonly bodyPoints: number;
  /** How thick the balls of the parts are from front to back, as a share of their width. */
  readonly thickness: number;
  readonly parts: readonly RigPart[];
  /** An ear that swings up bends evenly over this length from its pivot, so it gets no crease. */
  readonly earReach: number;
  /** The balls of an ear that a piece from its root reaches at rest and when the ear hangs far down. */
  readonly fill: readonly [number, number];
  /** It starts to reach further at this bend and gets there after so much more, in radians. */
  readonly fillFrom: number;
  readonly fillOver: number;
  /** A part whose balls lie at a mean depth below this is drawn behind the head. */
  readonly backDepth: number;
  /** Above this depth it is also in the near layer. Opacity is (depth - nearDepth) * nearGain, at most nearMax. */
  readonly nearDepth: number;
  readonly nearGain: number;
  readonly nearMax: number;
}

export interface RigMember extends RigFace {
  readonly centre: readonly [number, number];
  /** Distance from the centre to the outline at equal angles from angle 0, clockwise on screen. */
  readonly outline: readonly number[];
  /**
   * How far eyes and mouth stand higher in a state, in units, so its looks to the side do not take the mouth over an edge.
   * One number for the whole state: a face that rose only where it has to would jump up and down with every look.
   */
  readonly rise?: Partial<Record<FaceState, number>>;
}

/** One thing that happens at a time. */
export interface RigCue {
  readonly at: number;
  /** New gaze. */
  readonly yaw?: RigRange;
  readonly pitch?: RigRange;
  /** New head tilt. */
  readonly tilt?: number;
  /** Turns round eyes on or off. */
  readonly round?: boolean;
  /** Gaze back to the state's pose, no tilt, no round eyes. */
  readonly home?: true;
  readonly play?: FaceMove;
  /** Plays instead when the last move was a big one. */
  readonly afterBig?: FaceMove;
}

/** A small gesture built from cues. Yaw and tilt are multiplied by a random side when mirror is true. */
export interface RigGesture {
  readonly len: RigRange;
  readonly mirror: boolean;
  /** Adds a home cue at the end. */
  readonly home: boolean;
  readonly cues: readonly RigCue[];
}

export interface RigMoveData {
  readonly len: number;
  /** Counts for the rule that keeps full turns apart. */
  readonly fullTurn: boolean;
  /** By itself a face never plays two of these with nothing small between them. */
  readonly big?: boolean;
  readonly yaw?: RigTrack;
  readonly pitch?: RigTrack;
  readonly roll?: RigTrack;
  readonly ty?: RigTrack;
  readonly sq?: RigTrack;
  readonly zoom?: RigTrack;
  readonly round?: RigTrack;
  /** How far the eyelids are open. */
  readonly lid?: RigTrack;
  readonly gaze?: readonly RigCue[];
  /** Blinks, in states that blink. */
  readonly blink?: readonly number[];
  /** Time, then the speed given to the left and the right ear in degrees per second. */
  readonly earKick?: readonly [number, number, number];
}

export interface RigState {
  readonly blink: boolean;
  /** False for sleeping: the face does not look at the pointer and its eyes do not go round. */
  readonly aware: boolean;
  /** Where the face settles. */
  readonly pose: {
    readonly gazePitch: number;
    readonly headPitch: number;
    readonly roll: number;
    readonly ty: number;
    readonly sq: number;
    readonly flap: number;
  };
  /** True when rest() uses the pose. Otherwise the still picture faces front, as today. */
  readonly restPose: boolean;
  /** A bob until the state is calmAfter old, added to the pose as amplitude * sin. */
  readonly bob: { readonly hz: number; readonly ty: number; readonly sq: number } | null;
  /** Breaths after the state starts. Each adds these at its fullest, with (1 - cos) / 2. */
  readonly breath: {
    readonly count: number;
    readonly period: number;
    readonly gazePitch: number;
    readonly ty: number;
    readonly sq: number;
  } | null;
  /** Cues when the state starts. Where there are several lists the face picks another one each time. */
  readonly enter: readonly (readonly RigCue[])[];
  /** Gestures and moves the state draws from. */
  readonly bag: readonly string[];
  readonly order: "shuffle" | "loop";
  /** Wait before the first one. */
  readonly first: RigRange;
  /** Wait after each one. */
  readonly pause: RigRange;
  /** The pause is this many times longer once the state is calmAfter old. */
  readonly calmPause: number;
}

/** Frequency w in radians per second and damping z: v += (-2 z w v - w w (x - target)) h, then x += v h. */
export type RigSpring = readonly [number, number];

export interface FaceRig {
  readonly version: 1;
  /** Steps per second of the engine's clock. */
  readonly stepsPerSecond: number;
  /** Longest motion one advance call may add, in ms. */
  readonly maxMotionMs: number;
  /** A face with nothing planned still wakes after this long, in ms. */
  readonly maxRestMs: number;
  readonly goat: RigGoat;
  readonly member: {
    /** Thickness of a shape against its width. */
    readonly depth: number;
    readonly shapes: Record<BotShape, RigMember>;
  };
  readonly art: Record<FaceState, RigArt>;
  /** Art that differs for member shapes. */
  readonly memberArt: Partial<Record<FaceState, RigArt>>;
  readonly moves: Record<RigMove, RigMoveData>;
  readonly memberMoves: Partial<Record<RigMove, RigMove>>;
  readonly gestures: Record<string, RigGesture>;
  readonly states: Record<FaceState, RigState>;
  /** Seconds in one state before its pauses grow and its bob stops. */
  readonly calmAfter: number;
  /** Seconds between two full turns the face starts by itself. */
  readonly fullTurnGap: number;
  readonly blink: {
    readonly lid: RigTrack;
    readonly first: RigRange;
    readonly every: RigRange;
    readonly doubleChance: number;
    readonly doubleAfter: number;
    /** A gaze jump of more than this many degrees blinks. */
    readonly gazeJump: number;
    /** On a state change the eyes swap this long after the blink starts. */
    readonly swapAt: number;
    /** A mouth closes by this share of what the lids close. */
    readonly mouth: number;
  };
  readonly follow: {
    /** Head turn as a share of the gaze, away from the state's pose. */
    readonly headYaw: number;
    readonly headPitch: number;
    /** Per degree of gaze yaw. */
    readonly roll: number;
    readonly tx: number;
    /** The leading eye grows by this share, fully from leadYaw degrees. */
    readonly lead: number;
    readonly leadYaw: number;
    /** Sideways scale per unit of squash. */
    readonly squashWiden: number;
  };
  readonly ears: {
    /** Flap per unit per second of lift, then its smallest and largest value. */
    readonly lift: readonly [number, number, number];
    /** Flap per degree per second of turn, then its largest value. */
    readonly turn: readonly [number, number];
    /** Added to the left ear and taken from the right, per degree per second of gaze. */
    readonly gaze: number;
    readonly limit: RigRange;
  };
  readonly springs: {
    readonly gazeYaw: RigSpring;
    readonly gazePitch: RigSpring;
    readonly head: RigSpring;
    readonly tx: RigSpring;
    readonly ty: RigSpring;
    readonly sq: RigSpring;
    readonly zoom: RigSpring;
    readonly round: RigSpring;
    readonly earLeft: RigSpring;
    readonly earRight: RigSpring;
    readonly dragYaw: RigSpring;
    readonly dragPitch: RigSpring;
  };
  readonly touch: {
    /** Gaze at the edge of the look range: sideways, up, down. */
    readonly look: readonly [number, number, number];
    /** Degrees a drag across the whole face turns the head. */
    readonly dragTurn: number;
    readonly dragPitch: number;
    /** Share of the last speed kept in each drag reading. */
    readonly dragSmooth: number;
    readonly dragMinMs: number;
    /** A pause this long before release drops the speed. */
    readonly dragStaleMs: number;
    readonly dragMaxSpeed: number;
    /** Seconds of speed that count when the head picks the nearest front. */
    readonly dragCoast: number;
    readonly taps: readonly FaceMove[];
    readonly tapGapMs: number;
    readonly dizzyTaps: number;
    readonly dizzy: readonly RigCue[];
    /** Wait after a requested move before the state goes on. */
    readonly pauseAfter: number;
  };
  /** Sorted by minPx. */
  readonly sizes: readonly RigSize[];
}

/** Both sides of an outline that the file holds as its right half, from the top to the bottom. A whole one is even. */
export function wholeOutline(stored: readonly number[]): readonly number[] {
  if (stored.length % 2 === 0) return stored;
  const count = 2 * (stored.length - 1);
  return Array.from({ length: count }, (_, i) => {
    const fromTop = (i + count / 4) % count;
    return stored[Math.min(fromTop, count - fromTop)] ?? NaN;
  });
}

const file = data as unknown as FaceRig;
const shapes = Object.entries(file.member.shapes).map(([name, shape]) => [name, { ...shape, outline: wholeOutline(shape.outline) }]);

export const FACE_RIG: FaceRig = { ...file, member: { ...file.member, shapes: Object.fromEntries(shapes) } };
