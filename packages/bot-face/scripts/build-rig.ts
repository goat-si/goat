// Writes rig/face-rig.json: every number the face engines need, taken from the art the apps draw today.
//   node packages/bot-face/scripts/build-rig.ts           write the file
//   node packages/bot-face/scripts/build-rig.ts --check   exit 1 when the file is not up to date
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  type FaceRig,
  type RigArt,
  type RigEye,
  type RigGesture,
  type RigGoat,
  type RigMember,
  type RigMouth,
  type RigMoveData,
  type RigState,
  wholeOutline,
} from "../src/engine/rig.ts";
import { item } from "../src/engine/math.ts";
import { FACE_SIZES, type RigMove } from "../src/engine/sizes.ts";
import { FACE_STATES } from "../src/engine/still.ts";
import type { BotShape, FaceState } from "../src/engine/types.ts";
import { SHAPES } from "../src/shapes.ts";
import { GOAT_ART, GOAT_HEAD, GOAT_STROKE } from "./goat-art.ts";
import { flatten, type Point, resample, strokeOutline } from "./svg-path.ts";

export const RIG_PATH = fileURLToPath(new URL("../rig/face-rig.json", import.meta.url));

const EYE_POINTS = 44;
const OUTLINE_POINTS = 180;
/** The mouth's stroke in GoatBotFace.tsx and BotFaceV1.tsx. */
const MOUTH_STROKE = 1.05;
const GOAT_EYES = [[8.9, 12.4], [15.1, 12.4]] as const;

const round = (value: number, digits = 3) => {
  const rounded = Number(value.toFixed(digits));
  return rounded === 0 ? 0 : rounded;
};
const flat = (points: readonly Point[], from: Point = [0, 0], scale = 1) =>
  points.flatMap(([x, y]) => [round((x - from[0]) * scale), round((y - from[1]) * scale)]);
const middle = (points: readonly Point[]): Point => [
  points.reduce((sum, p) => sum + p[0], 0) / points.length,
  points.reduce((sum, p) => sum + p[1], 0) / points.length,
];
const only = <T>(items: readonly T[]): T => {
  if (items.length !== 1) throw new Error("expected one, got " + items.length);
  return item(items, 0);
};
const pair = (point: Point): [number, number] => [round(point[0]), round(point[1])];

// Eyes and mouths --------------------------------------------------------------------------------------------------

/** A filled eye becomes round when the bot inspects something. Lines (wink, sad, happy, asleep) never do. */
function eye(art: { readonly fill: string; readonly stroke: string }, centre: Point, roundRadius: number | null): RigEye {
  if (art.fill === "") {
    const points = strokeOutline(only(flatten(art.stroke)).points, GOAT_STROKE / 2);
    return { points: flat(points, centre), round: null, pivot: pair([middle(points)[0] - centre[0], middle(points)[1] - centre[1]]) };
  }
  const points = resample(only(flatten(art.fill)).points, EYE_POINTS, true);
  const at = middle(points);
  const pivot = pair([at[0] - centre[0], at[1] - centre[1]]);
  if (roundRadius === null) return { points: flat(points, centre), round: null, pivot };
  const start = Math.atan2(item(points, 0)[1] - at[1], item(points, 0)[0] - at[0]);
  const circle = points.map((_, i): Point => {
    const t = start + (2 * Math.PI * i) / EYE_POINTS;
    return [at[0] + roundRadius * 0.9 * Math.cos(t), at[1] + roundRadius * Math.sin(t)];
  });
  return { points: flat(points, centre), round: flat(circle, centre), pivot };
}

function mouth(path: string): RigMouth {
  const points = strokeOutline(only(flatten(path)).points, MOUTH_STROKE / 2);
  return { points: flat(points, [12, 12.4]), pivot: [0, 3.7], breath: false };
}

const ROUND_RADIUS: Partial<Record<FaceState, number>> = { idle: 1.42, waiting: 1.42, reading: 1.24, working: 1.24 };

function stateArt(state: Exclude<FaceState, "sleeping">): RigArt {
  const art = GOAT_ART[state];
  const radius = ROUND_RADIUS[state] ?? null;
  return {
    left: eye(art.left, GOAT_EYES[0], radius),
    right: eye(art.right, GOAT_EYES[1], radius),
    mouth: art.mouth === null ? null : mouth(art.mouth),
    opacity: art.opacity,
  };
}

/** Owner decision 2026-12-23: closed lids that curve down, no z mark. The mouth breathes at hero size. */
function sleepingArt(scale: number, mouthScale: number, mouthDrop: number): RigArt {
  const lid = strokeOutline(only(flatten("M-1.4 0 Q0 1.7 1.4 0")).points, 0.6);
  const pivot: [number, number] = [0, round(0.4 * scale)];
  const points = flat(lid, [0, 0], scale);
  const ring = Array.from({ length: 24 }, (_, i): Point => {
    const t = (i * Math.PI) / 12;
    return [0.62 * mouthScale * Math.cos(t), mouthDrop + 0.682 * mouthScale * Math.sin(t)];
  });
  return {
    left: { points, round: null, pivot },
    right: { points, round: null, pivot },
    mouth: { points: flat(ring), pivot: [0, round(mouthDrop)], breath: true },
    opacity: 1,
  };
}

// GOAT -------------------------------------------------------------------------------------------------------------

const HEAD_PARTS = flatten(GOAT_HEAD).map((sub) => sub.points);
if (HEAD_PARTS.length !== 5) throw new Error("GOAT_HEAD must be the face, two ears and two horns");

type Ball = readonly [number, number, number];
/** From the head to the tip. They lie just inside the outline and keep a part round where it turns its edge to the viewer. */
const EAR_BALLS: readonly Ball[] = [[8.39, 7.89, 0.81], [7.43, 8.26, 1.04], [6.22, 9.19, 1.41], [4.93, 9.94, 1.37], [4.24, 10.5, 1.24], [3.94, 10.83, 1.12], [4, 11.18, 1.08], [3.64, 11.49, 0.97]];
const HORN_BALLS: readonly Ball[] = [[9.35, 7.95, 1.12], [9.5, 7.1, 1.05], [9.3, 5.6, 0.6], [9.05, 4.1, 0.16]];

const heading = (from: Point, to: Point) => Math.atan2(to[1] - from[1], to[0] - from[0]);

/**
 * The points of a part that the line around it can touch, a new one after every 8 degrees of turn or 0.4 units of way.
 * Equal steps along the outline leave the tight curves with corners of 20 to 30 degrees.
 */
function roundPoints(outline: readonly Point[], innerEnd: number): Point[] {
  const line: Point[] = [];
  const sorted = [...resample(outline, 400, true)].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  for (const points of [sorted, sorted.toReversed()]) {
    const half: Point[] = [];
    for (const point of points) {
      const turnsIn = () => Math.sin(heading(item(half, half.length - 1), point) - heading(item(half, half.length - 2), item(half, half.length - 1))) <= 0;
      while (half.length > 1 && turnsIn()) half.pop();
      half.push(point);
    }
    line.push(...half.slice(0, -1));
  }
  let turn = Infinity;
  let way = 0;
  const kept = line.filter((point, i) => {
    const before = item(line, (i + line.length - 1) % line.length);
    const change = heading(point, item(line, (i + 1) % line.length)) - heading(before, point);
    turn += Math.abs(Math.atan2(Math.sin(change), Math.cos(change)));
    way += Math.hypot(point[0] - before[0], point[1] - before[1]);
    if (turn < (8 * Math.PI) / 180 && way < 0.4) return false;
    turn = 0;
    way = 0;
    return true;
  });
  // The engines average each point of the line with two neighbours on both sides, 3.75 degrees apart. That draws a curve in
  // by 0.0043 of its radius, so its points go out by as much. A tip has no radius and stays.
  const drawn = kept.map((point, i): Point => {
    const before = item(kept, (i + kept.length - 1) % kept.length);
    const after = item(kept, (i + 1) % kept.length);
    const [back, on] = [Math.hypot(point[0] - before[0], point[1] - before[1]), Math.hypot(after[0] - point[0], after[1] - point[1])];
    if (Math.max(back, on) > 1) return point;
    const change = heading(point, after) - heading(before, point);
    const out = Math.min(0.0043 * ((back + on) / 2 / Math.abs(Math.atan2(Math.sin(change), Math.cos(change)))), 0.04);
    const along = heading(before, after);
    return [point[0] + out * Math.sin(along), point[1] - out * Math.cos(along)];
  });
  // What lies well inside the head, and the pointed inner end of an ear, is hidden at rest and sharp in a turn.
  return drawn.filter(([x, y]) => Math.hypot((x - 12) / 6.5, (y - 13) / 7.1) > 0.9 && x < innerEnd);
}

/** Both sides use the left outline, so the head is the same in a mirror. */
function part(side: -1 | 1, ear: boolean, z: number) {
  const mirror = (x: number) => round(side < 0 ? x : 24 - x);
  const balls = ear ? EAR_BALLS : HORN_BALLS;
  // Beside a ball the drawn points of an ear add nothing in front, and seen from its edge they stick out as a spike.
  const beside = ([x, y]: Point) => balls.some((ball) => Math.hypot(x - ball[0], y - ball[1]) < ball[2] + 0.035);
  const points = ear ? roundPoints(item(HEAD_PARTS, 1), 7.8).filter((point) => !beside(point)) : roundPoints(item(HEAD_PARTS, 3), 12);
  return {
    side,
    ear,
    pivot: ear ? ([mirror(6.9), 8.9] as const) : ([12, 13] as const),
    points: points.flatMap(([x, y]) => [mirror(x), round(y)]),
    z,
    balls: balls.map(([x, y, r]) => [mirror(x), y, z, r] as const),
  };
}

const goat: RigGoat = {
  eyes: GOAT_EYES,
  roundScale: 1,
  ball: { centre: [12, 13], radii: [6.5, 7.1] },
  rollCentre: [12, 14],
  groundY: 20,
  centre: [12, 13],
  radii: [6.5, 7.1],
  bodyPoints: 96,
  parts: [
    part(-1, true, -0.1),
    part(1, true, -0.1),
    part(-1, false, 0.04),
    part(1, false, 0.04),
  ],
  earReach: 1.6,
  backDepth: -0.02,
  nearDepth: 0.22,
  nearGain: 2.2,
  nearMax: 0.9,
};

// Member shapes ----------------------------------------------------------------------------------------------------

/** An outline whose sides are the same is its right one, from the top to the bottom. The engines read both forms. */
function halfWhereMirrored(whole: readonly number[]): readonly number[] {
  const half = whole.length / 2;
  const right = Array.from({ length: half + 1 }, (_, i) => item(whole, (i + 1.5 * half) % whole.length));
  return wholeOutline(right).every((far, i) => far === whole[i]) ? right : whole;
}

/** Distance from the centre to the outline in one direction. */
function reach(outline: readonly Point[], centre: Point, angle: number): number {
  const dx = Math.cos(angle);
  const dy = Math.sin(angle);
  let best = 0;
  outline.forEach((a, i) => {
    const b = item(outline, (i + 1) % outline.length);
    const ax = a[0] - centre[0];
    const ay = a[1] - centre[1];
    const bx = b[0] - centre[0];
    const by = b[1] - centre[1];
    const cross = (bx - ax) * dy - (by - ay) * dx;
    if (Math.abs(cross) < 1e-9) return;
    const share = (ay * dx - ax * dy) / cross;
    if (share < 0 || share > 1) return;
    best = Math.max(best, (ax + (bx - ax) * share) * dx + (ay + (by - ay) * share) * dy);
  });
  return best;
}

/**
 * The star's eyes lie on a small ball, which squeezes its mouth flat when it looks down, and the notches beside the
 * clover's stem cut the corners off. Both need the mouth higher up then.
 */
const MOUTH_LIFT: Partial<Record<BotShape, number>> = { star: 2.6, clover: 5 };

function member(shape: BotShape): RigMember {
  const { body, eyes: rects } = SHAPES[shape];
  // The apps draw the 40 unit shape with translate(2 0) scale(0.5); an eye rect is 3.2 by 6.6.
  const outline = only(flatten(body, 16)).points.map(([x, y]): Point => [2 + x / 2, y / 2]);
  const at = (i: 0 | 1): [number, number] => pair([2 + (Number(rects[i].x) + 1.6) / 2, (Number(rects[i].y) + 3.3) / 2]);
  const eyes = [at(0), at(1)] as const;
  const xs = outline.map((p) => p[0]);
  const ys = outline.map((p) => p[1]);
  const top = Math.min(...ys);
  const bottom = Math.max(...ys);
  const centre = pair([(Math.min(...xs) + Math.max(...xs)) / 2, (top + bottom) / 2]);
  // The eyes lie on an ellipsoid as wide as the narrowest part of the shape near the eye row.
  let half = Infinity;
  for (let i = -7; i <= 7; i++) {
    const y = eyes[0][1] + i * 0.2;
    const row = resample(outline, 960, true).filter((p) => Math.abs(p[1] - y) < 0.08).map((p) => p[0]);
    if (row.length > 1) half = Math.min(half, (Math.max(...row) - Math.min(...row)) / 2);
  }
  const mouthLift = MOUTH_LIFT[shape];
  return {
    eyes,
    ...(mouthLift === undefined ? {} : { mouthLift }),
    roundScale: 0.89,
    ball: {
      centre: pair([(eyes[0][0] + eyes[1][0]) / 2, eyes[0][1] + 0.35]),
      radii: pair([half * 0.97, Math.min(half * 1.08, ((bottom - top) / 2) * 0.92)]),
    },
    rollCentre: centre,
    groundY: round(bottom),
    centre,
    outline: halfWhereMirrored(
      Array.from({ length: OUTLINE_POINTS }, (_, i) => round(reach(outline, centre, (2 * Math.PI * i) / OUTLINE_POINTS))),
    ),
  };
}

// Motion -----------------------------------------------------------------------------------------------------------

const WAKE_LID = [0, 1, 0.06, 0.07, 0.12, 0.07, 0.36, 0.5, 0.5, 0.5, 0.64, 0.06, 0.74, 0.06, 0.92, 1.12, 1.16, 1];
const WAKE = {
  len: 1.4,
  fullTurn: false,
  lid: WAKE_LID,
  round: [0, 0, 0.74, 0, 0.92, 1, 1.12, 1, 1.36, 0],
  pitch: [0, 0, 0.3, -8, 0.62, -11, 0.9, 4, 1.2, 0],
  ty: [0, 0, 0.3, 0.25, 0.62, 0.4, 0.88, -0.5, 1.1, 0.05, 1.3, 0],
  sq: [0, 1, 0.3, 0.985, 0.62, 0.96, 0.88, 1.04, 1.1, 0.99, 1.3, 1],
} as const;

const moves: Record<RigMove, RigMoveData> = {
  inspect: {
    len: 2.7,
    fullTurn: false,
    round: [0, 0, 0.28, 1, 2.25, 1, 2.6, 0],
    gaze: [
      { at: 0.32, yaw: [-19, -19], pitch: [2, 2] },
      { at: 1.2, yaw: [19, 19], pitch: [3, 3] },
      { at: 2.15, home: true },
    ],
  },
  spin: {
    len: 1.2,
    fullTurn: true,
    big: true,
    yaw: [0, 0, 0.2, -20, 0.82, 374, 1.2, 360],
    ty: [0, 0, 0.2, 0.35, 0.5, -1.1, 0.85, 0.2, 1.1, 0],
    sq: [0, 1, 0.2, 0.95, 0.5, 1.03, 0.86, 0.96, 1.15, 1],
    blink: [0.12],
  },
  flip: {
    len: 1.3,
    fullTurn: true,
    big: true,
    pitch: [0, 0, 0.24, 12, 0.88, -368, 1.3, -360],
    ty: [0, 0, 0.24, 0.5, 0.56, -4.2, 0.88, 0.35, 1.1, 0],
    sq: [0, 1, 0.24, 0.9, 0.42, 1.06, 0.7, 1, 0.9, 0.9, 1.05, 1.03, 1.25, 1],
  },
  headbutt: {
    len: 1.25,
    fullTurn: false,
    big: true,
    pitch: [0, 0, 0.34, 14, 0.5, 15, 0.62, -33, 0.76, -29, 1.2, 0],
    zoom: [0, 1, 0.34, 0.9, 0.5, 0.88, 0.62, 1.2, 0.78, 1.13, 1.2, 1],
    ty: [0, 0, 0.34, -0.3, 0.62, 1, 1.15, 0],
    roll: [0, 0, 0.62, 0, 0.69, 3, 0.76, -2.5, 0.84, 1.5, 0.95, 0],
    round: [0, 0, 0.3, 1, 1, 1, 1.2, 0],
  },
  bump: {
    len: 1.15,
    fullTurn: false,
    big: true,
    pitch: [0, 0, 0.32, 10, 0.46, 11, 0.58, -13, 0.74, -9, 1.1, 0],
    zoom: [0, 1, 0.32, 0.88, 0.46, 0.86, 0.58, 1.2, 0.74, 1.12, 1.1, 1],
    ty: [0, 0, 0.32, -0.5, 0.58, 0.7, 1.05, 0],
    sq: [0, 1, 0.32, 1.04, 0.46, 1.05, 0.58, 0.92, 0.7, 1.04, 0.84, 0.98, 1, 1],
    roll: [0, 0, 0.58, 0, 0.66, -4, 0.76, 3, 0.86, -1.5, 1, 0],
  },
  hop: {
    len: 0.85,
    fullTurn: false,
    big: true,
    ty: [0, 0, 0.13, 0.35, 0.36, -3.1, 0.58, 0.3, 0.85, 0],
    sq: [0, 1, 0.13, 0.89, 0.28, 1.07, 0.58, 0.89, 0.7, 1.03, 0.85, 1],
    pitch: [0, 0, 0.3, 9, 0.58, -7, 0.85, 0],
  },
  nod: {
    len: 0.8,
    fullTurn: false,
    pitch: [0, 0, 0.16, -22, 0.32, 3, 0.48, -14, 0.8, 0],
    ty: [0, 0, 0.16, 0.4, 0.32, 0, 0.48, 0.25, 0.8, 0],
  },
  shake: {
    len: 1,
    fullTurn: false,
    yaw: [0, 0, 0.14, -26, 0.32, 25, 0.5, -17, 0.68, 10, 0.84, -3, 1, 0],
    blink: [0.05],
  },
  flick: {
    len: 0.7,
    fullTurn: false,
    roll: [0, 0, 0.1, -7, 0.2, 7, 0.3, -6, 0.4, 5, 0.5, -2, 0.7, 0],
    earKick: [0, 520, -430],
    blink: [0.02],
  },
  wake: {
    ...WAKE,
    roll: [0, 0, 0.66, 0, 0.74, -5, 0.84, 5, 0.94, -4, 1.04, 2.5, 1.16, 0],
    earKick: [0.7, 520, -430],
  },
  shiver: {
    len: 0.5,
    fullTurn: false,
    yaw: [0, 0, 0.06, -5, 0.13, 5, 0.2, -4, 0.27, 4, 0.35, -2, 0.5, 0],
    roll: [0, 0, 0.06, -3, 0.13, 3, 0.2, -2.5, 0.27, 2.5, 0.35, -1.2, 0.5, 0],
    blink: [0.02],
  },
  wakeShiver: {
    ...WAKE,
    yaw: [0, 0, 0.7, 0, 0.77, -6, 0.85, 6, 0.93, -5, 1.01, 4, 1.09, -2, 1.2, 0],
    roll: [0, 0, 0.7, 0, 0.77, -3, 0.85, 3, 0.93, -2.5, 1.01, 2, 1.09, -1, 1.2, 0],
  },
  wakeLids: { len: 1.4, fullTurn: false, lid: WAKE_LID },
};

/** Four looks along a line, then the next line down. */
const readLine = (line: number): RigGesture => ({
  len: [1.04, 1.04],
  mirror: false,
  home: false,
  cues: [0, 1, 2, 3].map((i) => ({
    at: round(i * 0.26),
    yaw: [round(-19 + 12.6 * i), round(-19 + 12.6 * i)],
    pitch: [-9 - 2.5 * line, -9 - 2.5 * line],
  })),
});

const gestures: Record<string, RigGesture> = {
  glance: { len: [0.7, 1.1], mirror: true, home: true, cues: [{ at: 0, yaw: [10, 17], pitch: [-4, 5] }] },
  up: { len: [1.2, 1.2], mirror: true, home: true, cues: [{ at: 0, yaw: [13, 13], pitch: [15, 15], tilt: 7 }] },
  dart: {
    len: [1.2, 1.2],
    mirror: true,
    home: false,
    cues: [
      { at: 0, yaw: [6, 16], pitch: [-13, -5] },
      { at: 0.45, yaw: [-14, -4], pitch: [-13, -5] },
      { at: 1, yaw: [0, 0], pitch: [-6, -6] },
    ],
  },
  tilt: {
    len: [1.7, 1.7],
    mirror: true,
    home: false,
    cues: [
      { at: 0, yaw: [20, 20], pitch: [13, 13], tilt: 11, round: true },
      { at: 1.3, yaw: [-8, -8], pitch: [-6, -6], tilt: 0, round: false },
    ],
  },
  leanLeft: { len: [1.6, 2.2], mirror: false, home: false, cues: [{ at: 0, tilt: -9 }] },
  leanRight: { len: [1.6, 2.2], mirror: false, home: false, cues: [{ at: 0, tilt: 9 }] },
  line1: readLine(0),
  line2: readLine(1),
  line3: readLine(2),
};

const FRONT = { gazePitch: 0, headPitch: 0, roll: 0, ty: 0, sq: 1, flap: 0 };
const STILL = {
  blink: false,
  aware: true,
  pose: FRONT,
  restPose: false,
  bob: null,
  breath: null,
  enter: [],
  bag: [],
  order: "shuffle",
  first: [0, 0],
  pause: [0, 0],
  calmPause: 1,
} as const satisfies RigState;

const states: Record<FaceState, RigState> = {
  idle: {
    ...STILL,
    blink: true,
    bag: ["glance", "glance", "glance", "up", "up", "inspect", "inspect", "flick", "flick", "nod", "shake", "hop", "headbutt"],
    first: [0.9, 0.9],
    pause: [1.4, 2.6],
    calmPause: 3,
  },
  reading: {
    ...STILL,
    blink: true,
    bag: ["line1", "line2", "line3"],
    order: "loop",
    first: [0.25, 0.25],
    pause: [0.12, 0.12],
    calmPause: 3,
  },
  working: {
    ...STILL,
    blink: true,
    pose: { ...FRONT, ty: 0.1 },
    bob: { hz: 1.1, ty: 0.14, sq: -0.01 },
    bag: [
      ...["dart", "dart", "dart", "dart", "dart", "inspect", "inspect", "tilt", "tilt", "nod", "nod"],
      ...["flip", "spin", "headbutt", "hop"],
    ],
    first: [0.25, 0.25],
    pause: [0.25, 0.7],
    calmPause: 8,
  },
  connecting: STILL,
  waiting: {
    ...STILL,
    blink: true,
    enter: [[{ at: 0.1, play: "hop", afterBig: "nod" }]],
    bag: ["leanLeft", "leanLeft", "leanLeft", "leanRight", "leanRight", "leanRight", "nod", "nod", "headbutt"],
    first: [1.1, 1.1],
    pause: [1.1, 1.1],
    calmPause: 3,
  },
  failed: {
    ...STILL,
    pose: { gazePitch: -19, headPitch: -16.15, roll: 3, ty: 0.5, sq: 0.985, flap: -16 },
    enter: [
      [
        { at: 0, yaw: [0, 0], pitch: [-17, -17] },
        { at: 0.5, yaw: [-13, -13], pitch: [-18, -18] },
        { at: 0.8, yaw: [11, 11], pitch: [-18, -18] },
        { at: 1.1, home: true },
      ],
    ],
  },
  finished: {
    ...STILL,
    // Three of them do without a full turn, for a face that has just made one.
    enter: [
      [{ at: 0.12, play: "hop" }, { at: 1.15, play: "spin" }],
      [{ at: 0.12, play: "flip" }, { at: 1.6, play: "nod" }],
      [{ at: 0.12, play: "hop" }, { at: 1.15, play: "headbutt" }],
      [{ at: 0.12, play: "hop" }, { at: 1.05, play: "hop" }],
      [{ at: 0.12, play: "nod" }, { at: 1.05, play: "hop" }],
    ],
  },
  sleeping: {
    ...STILL,
    aware: false,
    pose: { gazePitch: -9, headPitch: -9, roll: 6, ty: 0.35, sq: 0.97, flap: -14 },
    restPose: true,
    breath: { count: 2, period: 4.8, gazePitch: 2.5, ty: -0.12, sq: 0.04 },
    bag: ["flick"],
    first: [54, 62],
    pause: [54, 62],
  },
};

export function buildRig(): FaceRig {
  return {
    version: 1,
    stepsPerSecond: 120,
    maxMotionMs: 50,
    maxRestMs: 3_600_000,
    goat,
    member: {
      depth: 0.8,
      shapes: Object.fromEntries((Object.keys(SHAPES) as BotShape[]).map((shape) => [shape, member(shape)])) as Record<BotShape, RigMember>,
    },
    art: Object.fromEntries(
      FACE_STATES.map((state) => [state, state === "sleeping" ? sleepingArt(1, 1, 3.6) : stateArt(state)]),
    ) as Record<FaceState, RigArt>,
    memberArt: { sleeping: sleepingArt(0.89, 0.8, 3.102) },
    moves,
    memberMoves: { headbutt: "bump", flick: "shiver", wake: "wakeShiver" },
    gestures,
    states,
    calmAfter: 60,
    fullTurnGap: 15,
    blink: {
      lid: [0, 1, 0.06, 0.07, 0.1, 0.07, 0.19, 1.07, 0.32, 1],
      first: [1.2, 2.4],
      every: [2.6, 5.4],
      doubleChance: 0.14,
      doubleAfter: 0.36,
      gazeJump: 34,
      swapAt: 0.08,
      mouth: 0.65,
    },
    follow: { headYaw: 0.82, headPitch: 0.85, roll: 0.16, tx: 0.018, lead: 0.4, leadYaw: 17, squashWiden: 0.75 },
    ears: { lift: [1.6, -26, 34], turn: [0.035, 34], gaze: 0.05, limit: [-30, 46] },
    springs: {
      gazeYaw: [21, 0.775],
      gazePitch: [20, 0.82],
      head: [10, 0.811],
      tx: [10, 1],
      ty: [16, 0.811],
      sq: [26, 0.73],
      zoom: [16, 1],
      round: [20, 1],
      earLeft: [19, 0.34],
      earRight: [17.5, 0.34],
      dragYaw: [9, 0.62],
      dragPitch: [10, 0.62],
    },
    touch: {
      look: [24, 18, 20],
      dragTurn: 170,
      dragPitch: 55,
      dragSmooth: 0.6,
      dragMinMs: 8,
      dragStaleMs: 90,
      dragMaxSpeed: 1500,
      dragCoast: 0.22,
      taps: ["nod", "hop", "spin", "flip", "headbutt", "shake"],
      tapGapMs: 450,
      dizzyTaps: 4,
      dizzy: [
        { at: 0, play: "spin" },
        { at: 1.1, play: "shake" },
      ],
      pauseAfter: 0.6,
    },
    sizes: FACE_SIZES,
  };
}

/** One line per leaf list, so a diff shows which outline or move changed. */
export function rigText(rig: FaceRig): string {
  const write = (value: unknown, indent: string): string => {
    if (Array.isArray(value) && !value.some((item) => typeof item === "object" && item !== null)) return JSON.stringify(value);
    if (typeof value !== "object" || value === null) return JSON.stringify(value);
    const inner = indent + " ";
    const rows = Array.isArray(value)
      ? value.map((item) => inner + write(item, inner))
      : Object.entries(value).map(([key, item]) => inner + JSON.stringify(key) + ": " + write(item, inner));
    const [open, close] = Array.isArray(value) ? ["[", "]"] : ["{", "}"];
    return rows.length === 0 ? open + close : open + "\n" + rows.join(",\n") + "\n" + indent + close;
  };
  return write(rig, "") + "\n";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const text = rigText(buildRig());
  if (process.argv.includes("--check")) {
    if (readFileSync(RIG_PATH, "utf8") !== text) {
      console.error("rig/face-rig.json is stale. Run: node packages/bot-face/scripts/build-rig.ts");
      process.exit(1);
    }
  } else {
    writeFileSync(RIG_PATH, text);
    console.log("wrote rig/face-rig.json, " + text.length + " bytes");
  }
}
