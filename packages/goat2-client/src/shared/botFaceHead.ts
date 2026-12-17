// Moved from packages/v1 client-runtime goatBot/face.ts and faceHead.ts (Cut 2B): the states a bot's face shows, what
// each says to assistive technology, and the head art that draws them, shared by the web and the phone.

/** What a bot's face shows. Each is a still drawing; a change fades once at most. */
export type GoatBotFaceState =
  | "idle"
  | "reading"
  | "working"
  | "connecting"
  | "waiting"
  | "failed"
  | "finished"
  | "sleeping";

const FACE_LABEL: Record<GoatBotFaceState, string | null> = {
  idle: null,
  reading: "Reading",
  working: "Working",
  connecting: "Connecting",
  waiting: "Waiting for you",
  failed: "Last run failed",
  finished: "Finished",
  sleeping: "Sleeping",
};

/** What the face says to assistive technology; null when it only decorates. */
export function goatBotFaceLabel(state: GoatBotFaceState): string | null {
  return FACE_LABEL[state];
}

/**
 * The face's label where a row also counts what waits on the person, so waiting is said once and
 * with its count. A count means the face waits, since waiting beats every other face.
 */
export function goatBotFaceSpoken(state: GoatBotFaceState, waitingCount: number): string | null {
  return waitingCount > 0 ? `${waitingCount} waiting for you` : goatBotFaceLabel(state);
}

/**
 * GOAT Bot's head (direction C): a solid goat head with eyes on their own layer. It shares the
 * goat mark's 20-unit box, so faceMotion's sideways units hold.
 */
export const GOAT_BOT_HEAD_VIEWBOX = "2 2 20 20";

/** Face, ears and horns as one filled shape; every subpath runs clockwise so they merge. */
export const GOAT_BOT_HEAD_PATH = [
  "M5.5 13 a6.5 7.1 0 1 1 13 0 a6.5 7.1 0 1 1 -13 0 Z",
  "M6.2 10.4 C5.7 11.2 4.9 12.1 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.8 7.25 7.6 7.05 8.6 7.1 Z",
  "M15.4 7.1 C16.4 7.05 17.2 7.25 18 7.6 C19.1 8.1 20.3 9 20.9 10 C21.25 10.6 21.45 11.4 21.25 11.9 C21.05 12.4 20.5 12.55 20 12.4 C19.1 12.1 18.3 11.2 17.8 10.4 Z",
  "M8.3 7.8 C8.1 6.2 8.3 4.7 9 3.6 C9.8 4.5 10.5 5.6 10.9 6.9 Z",
  "M13.1 6.9 C13.5 5.6 14.2 4.5 15 3.6 C15.7 4.7 15.9 6.2 15.7 7.8 Z",
].join(" ");

/**
 * Single closed union contour merging the dome, left/right ears, and left/right horns into one
 * continuous clockwise outer silhouette on viewBox="2 2 20 20" (zero internal seams, 0px stroke).
 */
export const GOAT_BOT_UNIFIED_CONTOUR =
  "M5.756 11.028 C5.28 11.625 4.667 12.178 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.701 7.293 7.402 7.102 8.238 7.093 C8.171 5.762 8.404 4.536 9 3.6 C9.623 4.301 10.186 5.124 10.593 6.068 A6.5 7.1 0 0 1 13.407 6.068 C13.814 5.124 14.377 4.301 15 3.6 C15.596 4.536 15.829 5.762 15.762 7.093 C16.598 7.102 17.299 7.293 18 7.6 C19.1 8.1 20.3 9 20.9 10 C21.25 10.6 21.45 11.4 21.25 11.9 C21.05 12.4 20.5 12.55 20 12.4 C19.333 12.178 18.72 11.625 18.244 11.028 A6.5 7.1 0 1 1 5.756 11.028 Z";

export const GOAT_BOT_HEAD_STROKE_WIDTH = 1.35;
/**
 * A small "z" beside the right horn, inside the avatar circle at every size (the 20 px circle's
 * 18 px head is the tightest case). Its own stroke is thinner than the eyes' so its bars stay
 * apart and it reads as a z at 20 px.
 */
export const GOAT_BOT_HEAD_SLEEP_MARK_PATH = "M16.8 4.2 H18.7 L16.8 6.1 H18.7";
export const GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH = 1;
/** The eye line (y 12.4 in the 2..22 box); a blink scales around it. */
export const GOAT_BOT_HEAD_EYES_ORIGIN = "50% 52%";
/** Independent left/right eye compositor origins in the 2..22 viewBox: (8.9, 12.4) and (15.1, 12.4). */
export const GOAT_BOT_LEFT_EYE_ORIGIN = "34.5% 52%";
export const GOAT_BOT_RIGHT_EYE_ORIGIN = "65.5% 52%";

/** How a state draws its eyes in the eye colour: filled shapes and stroked lines, either may be "". */
export interface GoatBotHeadArt {
  readonly eyes: string;
  readonly strokes: string;
  readonly sleepMark: boolean;
  /** Optional subtle mouth/expression cue stroked in the eye colour on larger faces. */
  readonly accent?: string | undefined;
  /** Optional opacity for the eye layer (e.g. 0.72 in half-lidded connecting state). */
  readonly eyesOpacity?: number | undefined;
}

/** Per-eye split art so web faces can animate left and right eyes on independent compositor layers. */
export interface GoatBotSplitEyeArt {
  readonly left: { readonly fill: string; readonly stroke: string };
  readonly right: { readonly fill: string; readonly stroke: string };
  readonly accent?: string | undefined;
  readonly sleepMark: boolean;
  readonly eyesOpacity?: number | undefined;
}

const LEFT = 8.9;
const RIGHT = 15.1;
const EYE_Y = 12.4;
const HALF_WIDTH = 0.9;
const HALF_HEIGHT = 1.85;
/** Degrees the eyes' tops lean toward each other. */
const LEAN = 6;

const n = (value: number) => Number(value.toFixed(3));

/** A tall capsule centred on (x, y), its top turned by tilt degrees (positive leans right). */
function capsule(x: number, y: number, halfWidth: number, halfHeight: number, tilt: number) {
  const angle = (tilt * Math.PI) / 180;
  const up = { x: Math.sin(angle), y: -Math.cos(angle) };
  const side = { x: Math.cos(angle), y: Math.sin(angle) };
  const reach = Math.max(0, halfHeight - halfWidth);
  const top = { x: x + up.x * reach, y: y + up.y * reach };
  const bottom = { x: x - up.x * reach, y: y - up.y * reach };
  const r = halfWidth;
  return (
    "M" +
    n(top.x - side.x * r) +
    " " +
    n(top.y - side.y * r) +
    " A" +
    r +
    " " +
    r +
    " 0 0 1 " +
    n(top.x + side.x * r) +
    " " +
    n(top.y + side.y * r) +
    " L" +
    n(bottom.x + side.x * r) +
    " " +
    n(bottom.y + side.y * r) +
    " A" +
    r +
    " " +
    r +
    " 0 0 1 " +
    n(bottom.x - side.x * r) +
    " " +
    n(bottom.y - side.y * r) +
    " Z"
  );
}

function eyePair(halfWidth: number, halfHeight: number, drop: number): string {
  return (
    capsule(LEFT, EYE_Y + drop, halfWidth, halfHeight, LEAN) +
    " " +
    capsule(RIGHT, EYE_Y + drop, halfWidth, halfHeight, -LEAN)
  );
}

/** Half-lidded eye (flat upper lid, rounded lower bowl, 0.42× idle height = 1.554u) for connecting handshake. */
function halfLid(x: number, y: number, halfWidth: number, lidHeight: number): string {
  const top = y - lidHeight * 0.32;
  const rx = halfWidth;
  const ry = Math.max(0.25, lidHeight);
  return (
    "M" +
    n(x - rx) +
    " " +
    n(top) +
    " L" +
    n(x + rx) +
    " " +
    n(top) +
    " A" +
    n(rx) +
    " " +
    n(ry) +
    " 0 0 1 " +
    n(x - rx) +
    " " +
    n(top) +
    " Z"
  );
}

/** An arc across an eye; a negative bend bows it upward. */
function arc(x: number, y: number, halfSpan: number, bend: number): string {
  return (
    "M" +
    n(x - halfSpan) +
    " " +
    n(y) +
    " Q" +
    n(x) +
    " " +
    n(y + bend) +
    " " +
    n(x + halfSpan) +
    " " +
    n(y)
  );
}

const HEAD_ART: Record<GoatBotFaceState, GoatBotHeadArt> = {
  idle: { eyes: eyePair(HALF_WIDTH, HALF_HEIGHT, 0), strokes: "", sleepMark: false },
  // Looking down at what it reads; the sweep is faceMotion's.
  reading: {
    eyes: eyePair(0.81, 1.48, 0.7),
    strokes: "",
    sleepMark: false,
    accent: "M10.9 16.45 H13.1",
  },
  working: {
    eyes: eyePair(HALF_WIDTH, 1.02, 0.3),
    strokes: "",
    sleepMark: false,
    accent: arc(12, 16.05, 1.05, 0.55),
  },
  connecting: {
    eyes:
      halfLid(LEFT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42) +
      " " +
      halfLid(RIGHT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42),
    strokes: "",
    sleepMark: false,
    eyesOpacity: 0.72,
  },
  waiting: {
    eyes: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN),
    strokes: arc(LEFT, EYE_Y + 0.6, 1.4, -1.8),
    sleepMark: false,
    accent: arc(12, 15.85, 1.25, 0.9),
  },
  failed: {
    eyes: "",
    strokes:
      "M" +
      n(LEFT + 1.2) +
      " " +
      n(EYE_Y - 0.3) +
      " L" +
      n(LEFT - 1.2) +
      " " +
      n(EYE_Y + 0.8) +
      " M" +
      n(RIGHT - 1.2) +
      " " +
      n(EYE_Y - 0.3) +
      " L" +
      n(RIGHT + 1.2) +
      " " +
      n(EYE_Y + 0.8),
    sleepMark: false,
    accent: arc(12, 16.6, 1.25, -0.9),
  },
  finished: {
    eyes: "",
    strokes: arc(LEFT, EYE_Y + 0.9, 1.4, -2.4) + " " + arc(RIGHT, EYE_Y + 0.9, 1.4, -2.4),
    sleepMark: false,
    accent: arc(12, 15.65, 1.6, 1.45),
  },
  sleeping: {
    eyes: "",
    strokes:
      "M" +
      n(LEFT - 1.3) +
      " " +
      n(EYE_Y + 0.4) +
      " H" +
      n(LEFT + 1.3) +
      " M" +
      n(RIGHT - 1.3) +
      " " +
      n(EYE_Y + 0.4) +
      " H" +
      n(RIGHT + 1.3),
    sleepMark: true,
  },
};

const SPLIT_EYE_ART: Record<GoatBotFaceState, GoatBotSplitEyeArt> = {
  idle: {
    left: { fill: capsule(LEFT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
    sleepMark: false,
  },
  reading: {
    left: { fill: capsule(LEFT, EYE_Y + 0.7, 0.81, 1.48, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y + 0.7, 0.81, 1.48, -LEAN), stroke: "" },
    accent: HEAD_ART.reading.accent,
    sleepMark: false,
  },
  working: {
    left: { fill: capsule(LEFT, EYE_Y + 0.3, HALF_WIDTH, 1.02, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y + 0.3, HALF_WIDTH, 1.02, -LEAN), stroke: "" },
    accent: HEAD_ART.working.accent,
    sleepMark: false,
  },
  connecting: {
    left: { fill: halfLid(LEFT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
    right: { fill: halfLid(RIGHT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
    sleepMark: false,
    eyesOpacity: 0.72,
  },
  waiting: {
    left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.6, 1.4, -1.8) },
    right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
    accent: HEAD_ART.waiting.accent,
    sleepMark: false,
  },
  failed: {
    left: {
      fill: "",
      stroke: "M" + n(LEFT + 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(LEFT - 1.2) + " " + n(EYE_Y + 0.8),
    },
    right: {
      fill: "",
      stroke: "M" + n(RIGHT - 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(RIGHT + 1.2) + " " + n(EYE_Y + 0.8),
    },
    accent: HEAD_ART.failed.accent,
    sleepMark: false,
  },
  finished: {
    left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.9, 1.4, -2.4) },
    right: { fill: "", stroke: arc(RIGHT, EYE_Y + 0.9, 1.4, -2.4) },
    accent: HEAD_ART.finished.accent,
    sleepMark: false,
  },
  sleeping: {
    left: { fill: "", stroke: "M" + n(LEFT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(LEFT + 1.3) },
    right: { fill: "", stroke: "M" + n(RIGHT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(RIGHT + 1.3) },
    sleepMark: true,
  },
};

export function goatBotHeadArt(state: GoatBotFaceState): GoatBotHeadArt {
  return HEAD_ART[state];
}

export function goatBotSplitEyeArt(state: GoatBotFaceState): GoatBotSplitEyeArt {
  return SPLIT_EYE_ART[state];
}
