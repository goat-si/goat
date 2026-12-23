// @vitest-environment node
import {
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_UNIFIED_CONTOUR,
  goatBotSplitEyeArt,
} from "@goat2/client/bot-face-head";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { GOAT_ART, GOAT_HEAD, GOAT_STROKE } from "../scripts/goat-art.ts";
import { flatten, type Point, strokeOutline } from "../scripts/svg-path.ts";
import { Face } from "../src/engine/engine.ts";
import type { BotShape, FaceState } from "../src/engine/types.ts";
import { SHAPES } from "../src/shapes.ts";
import { contours, type Contour, difference, face, fill } from "./raster.ts";

/** GOAT, flower and cat of the approved picture, case A of reference/sleep-page.js on branch ref/bot-face-3d. */
const APPROVED_SLEEP: Record<string, { readonly head: readonly Contour[]; readonly eyes: readonly Contour[] }> = JSON.parse(
  readFileSync(new URL("./approved-sleep.json", import.meta.url), "utf8"),
);
const MOUTH_STROKE = 1.05;
const STATES = ["idle", "reading", "working", "connecting", "waiting", "failed", "finished"] as const;

const lines = (path: string, dx: number, dy: number): Point[][] =>
  flatten(path, 200).map((sub) => sub.points.map(([x, y]): Point => [x + dx, y + dy]));
const stroke = (path: string, width: number, dx: number, dy: number): Contour[] =>
  lines(path, dx, dy).map((line) => strokeOutline(line, width / 2, 200, 40));

/** Today's web art at these eye centres. A member's art is GOAT's, moved to its own eyes (apps/web faceArt.ts). */
function eyesToday(state: FaceState, left: Point, right: Point): Contour[] {
  const art = goatBotSplitEyeArt(state);
  const eye = (part: { fill: string; stroke: string }, dx: number, dy: number) => [
    ...lines(part.fill, dx, dy),
    ...(part.stroke === "" ? [] : stroke(part.stroke, GOAT_BOT_HEAD_STROKE_WIDTH, dx, dy)),
  ];
  const dy = left[1] - 12.4;
  return [
    ...eye(art.left, left[0] - 8.9, dy),
    ...eye(art.right, right[0] - 15.1, dy),
    ...(art.accent === undefined ? [] : stroke(art.accent, MOUTH_STROKE, (left[0] + right[0]) / 2 - 12, dy)),
  ];
}

function restDifference(rig: "goat" | BotShape, state: FaceState, head: Uint8Array, eyes: readonly Contour[]): number {
  const frame = new Face({ rig, seed: "rest", sizePx: 40, state }).rest();
  const drawn = face(fill(contours(frame, ["back", "body", "front", "near"])), fill(contours(frame, ["eyes"])));
  return difference(face(head, fill(eyes)), drawn);
}

it("the rig is made from the art the apps draw", () => {
  expect(difference(fill(lines(GOAT_HEAD, 0, 0)), fill(lines(GOAT_BOT_UNIFIED_CONTOUR, 0, 0)))).toBeLessThan(0.5);
  expect(GOAT_STROKE).toBe(GOAT_BOT_HEAD_STROKE_WIDTH);
  for (const state of STATES) {
    const { left, right, accent, eyesOpacity } = goatBotSplitEyeArt(state);
    expect(GOAT_ART[state], state).toEqual({ left, right, mouth: accent ?? null, opacity: eyesOpacity ?? 1 });
  }
});

describe("the still picture matches today's web art within 0.5 percent", () => {
  it("GOAT in every state", () => {
    const head = fill(lines(GOAT_BOT_UNIFIED_CONTOUR, 0, 0));
    for (const state of STATES) {
      expect(restDifference("goat", state, head, eyesToday(state, [8.9, 12.4], [15.1, 12.4])), state).toBeLessThan(0.5);
    }
  });

  it.each(Object.keys(SHAPES) as BotShape[])("%s in every state", (shape) => {
    const { body, eyes } = SHAPES[shape];
    const head = fill(flatten(body, 64).map((sub) => sub.points.map(([x, y]): Point => [2 + x / 2, y / 2])));
    const at = (eye: { x: string; y: string }): Point => [2 + (Number(eye.x) + 1.6) / 2, (Number(eye.y) + 3.3) / 2];
    for (const state of STATES) {
      expect(restDifference(shape, state, head, eyesToday(state, at(eyes[0]), at(eyes[1]))), state).toBeLessThan(0.5);
    }
  });

  it.each(["goat", "flower", "cat"] as const)("%s asleep matches the approved picture", (rig) => {
    const { head, eyes } = APPROVED_SLEEP[rig]!;
    expect(restDifference(rig, "sleeping", fill(head), eyes)).toBeLessThan(0.5);
    // The eyes alone, because closed lids are a small part of the head.
    const drawn = fill(contours(new Face({ rig, seed: "rest", sizePx: 40, state: "sleeping" }).rest(), ["eyes"]));
    expect(difference(fill(eyes), drawn)).toBeLessThan(5);
  });
});
