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

/**
 * Single closed union contour merging the dome, left/right ears, and left/right horns into one
 * continuous clockwise outer silhouette on viewBox="2 2 20 20" (zero internal seams, 0px stroke).
 */
export const GOAT_BOT_UNIFIED_CONTOUR =
  "M5.756 11.028 C5.28 11.625 4.667 12.178 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.701 7.293 7.402 7.102 8.238 7.093 C8.171 5.762 8.404 4.536 9 3.6 C9.623 4.301 10.186 5.124 10.593 6.068 A6.5 7.1 0 0 1 13.407 6.068 C13.814 5.124 14.377 4.301 15 3.6 C15.596 4.536 15.829 5.762 15.762 7.093 C16.598 7.102 17.299 7.293 18 7.6 C19.1 8.1 20.3 9 20.9 10 C21.25 10.6 21.45 11.4 21.25 11.9 C21.05 12.4 20.5 12.55 20 12.4 C19.333 12.178 18.72 11.625 18.244 11.028 A6.5 7.1 0 1 1 5.756 11.028 Z";

export const GOAT_BOT_HEAD_STROKE_WIDTH = 1.35;

/**
 * How a state draws its eyes in the eye colour, one part per eye: a filled shape or a stroked line, either may be "".
 * GOAT's still face on the web draws it, and the tests compare the 3D engine's rest picture with it. A sleeping face on
 * the web closes its lids instead (apps/web/src/face/sleepArt.ts).
 */
export interface GoatBotSplitEyeArt {
  readonly left: { readonly fill: string; readonly stroke: string };
  readonly right: { readonly fill: string; readonly stroke: string };
  readonly accent?: string | undefined;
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

const SPLIT_EYE_ART: Record<GoatBotFaceState, GoatBotSplitEyeArt> = {
  idle: {
    left: { fill: capsule(LEFT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
  },
  reading: {
    left: { fill: capsule(LEFT, EYE_Y + 0.7, 0.81, 1.48, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y + 0.7, 0.81, 1.48, -LEAN), stroke: "" },
    accent: "M10.9 16.45 H13.1",
  },
  working: {
    left: { fill: capsule(LEFT, EYE_Y + 0.3, HALF_WIDTH, 1.02, LEAN), stroke: "" },
    right: { fill: capsule(RIGHT, EYE_Y + 0.3, HALF_WIDTH, 1.02, -LEAN), stroke: "" },
    accent: arc(12, 16.05, 1.05, 0.55),
  },
  connecting: {
    left: { fill: halfLid(LEFT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
    right: { fill: halfLid(RIGHT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
    eyesOpacity: 0.72,
  },
  waiting: {
    left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.6, 1.4, -1.8) },
    right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
    accent: arc(12, 15.85, 1.25, 0.9),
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
    accent: arc(12, 16.6, 1.25, -0.9),
  },
  finished: {
    left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.9, 1.4, -2.4) },
    right: { fill: "", stroke: arc(RIGHT, EYE_Y + 0.9, 1.4, -2.4) },
    accent: arc(12, 15.65, 1.6, 1.45),
  },
  sleeping: {
    left: { fill: "", stroke: "M" + n(LEFT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(LEFT + 1.3) },
    right: { fill: "", stroke: "M" + n(RIGHT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(RIGHT + 1.3) },
  },
};

export function goatBotSplitEyeArt(state: GoatBotFaceState): GoatBotSplitEyeArt {
  return SPLIT_EYE_ART[state];
}
