// Draws contact sheets of the engine's output as SVG, to look at moves without an app.
//   node packages/bot-face/scripts/face-sheet.ts goat|shapes|states <out.svg>
import { writeFileSync } from "node:fs";
import { Face } from "../src/engine/engine.ts";
import type { FaceFrame, FaceMove, FaceRigId, FaceState } from "../src/engine/types.ts";
import { COLORS, SHAPES } from "../src/shapes.ts";
import { item } from "../src/engine/math.ts";

const CELL = 118;
const LEFT = 96;
const TOP = 26;

function layerPath(points: Float32Array, ends: Uint16Array): string {
  let path = "";
  let start = 0;
  for (const end of ends) {
    for (let i = start; i < end; i++) path += (i === start ? "M" : "L") + item(points, i * 2).toFixed(3) + " " + item(points, i * 2 + 1).toFixed(3);
    path += "Z";
    start = end;
  }
  return path;
}

function drawing(frame: FaceFrame, colour: string | null): string {
  const paint = { back: colour ?? "url(#goat)", body: colour ?? "url(#goat)", front: colour ?? "url(#goat)", eyes: "#fff", near: "#30333A" };
  const layers = frame.layers
    .filter((layer) => layer.ends.length > 0)
    .map((layer) => '<path fill="' + paint[layer.role] + '" opacity="' + layer.opacity.toFixed(3) + '" d="' + layerPath(layer.points, layer.ends) + '"/>');
  return '<g transform="matrix(' + frame.transform.map((n) => n.toFixed(5)).join(" ") + ')">' + layers.join("") + "</g>";
}

interface Row {
  readonly name: string;
  readonly cells: readonly { readonly label: string; readonly svg: string }[];
}

/** Idle starts with 0.9 s of nothing, and a move that is asked for delays the next one, so only that move shows. */
function strip(rig: FaceRigId, colour: string | null, move: FaceMove, times: readonly number[]) {
  const face = new Face({ rig, seed: "sheet", sizePx: 96, state: "idle" });
  face.play(move);
  let step = 0;
  return times.map((time) => {
    for (; step < Math.round(time * 120); step++) face.advance(1000 / 120);
    return { label: time.toFixed(2) + " s", svg: drawing(face.frame(), colour) };
  });
}

function after(rig: FaceRigId, colour: string | null, state: FaceState, times: readonly number[]) {
  const face = new Face({ rig, seed: "sheet-" + state, sizePx: 96, state });
  let step = 0;
  return times.map((time) => {
    for (; step < Math.round(time * 120); step++) face.advance(1000 / 120);
    return { label: time.toFixed(1) + " s", svg: drawing(face.frame(), colour) };
  });
}

const rest = (rig: FaceRigId, colour: string | null, state: FaceState) => ({
  label: state,
  svg: drawing(new Face({ rig, seed: "sheet", sizePx: 96, state }).rest(), colour),
});

const STRIPS: readonly [FaceMove, readonly number[]][] = [
  ["inspect", [0, 0.2, 0.36, 0.5, 0.9, 1.27, 1.44, 1.8]],
  ["spin", [0, 0.2, 0.36, 0.46, 0.54, 0.64, 0.8, 1.1]],
  ["flip", [0, 0.24, 0.42, 0.52, 0.6, 0.7, 0.86, 1.1]],
  ["headbutt", [0, 0.2, 0.44, 0.54, 0.6, 0.66, 0.8, 1.1]],
  ["hop", [0, 0.13, 0.22, 0.3, 0.4, 0.5, 0.6, 0.8]],
  ["nod", [0, 0.08, 0.16, 0.24, 0.32, 0.48, 0.6, 0.8]],
  ["shake", [0, 0.07, 0.14, 0.24, 0.32, 0.5, 0.68, 0.9]],
  ["flick", [0, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.6]],
];

function wakeStrip(rig: FaceRigId, colour: string | null) {
  const face = new Face({ rig, seed: "sheet", sizePx: 96, state: "sleeping" });
  face.setState("idle");
  let step = 0;
  return [0, 0.2, 0.4, 0.64, 0.8, 0.95, 1.1, 1.4].map((time) => {
    for (; step < Math.round(time * 120); step++) face.advance(1000 / 120);
    return { label: time.toFixed(2) + " s", svg: drawing(face.frame(), colour) };
  });
}

function rows(kind: string): Row[] {
  if (kind === "goat") {
    return [
      ...STRIPS.map(([move, times]) => ({ name: move, cells: strip("goat", null, move, times) })),
      { name: "wake", cells: wakeStrip("goat", null) },
    ];
  }
  if (kind === "states") {
    const states: readonly FaceState[] = ["idle", "reading", "working", "connecting", "waiting", "failed", "finished", "sleeping"];
    return states.map((state) => ({
      name: state,
      cells: [rest("goat", null, state), ...after("goat", null, state, [0.4, 0.9, 1.4, 1.9, 2.4, 3.4, 5]), rest("cat", COLORS.moss.hex, state)],
    }));
  }
  if (kind === "shapes") {
    const colours = Object.values(COLORS).map((colour) => colour.hex);
    return (Object.keys(SHAPES) as (keyof typeof SHAPES)[]).map((shape, i) => {
      const colour = item(colours, (i * 3 + 3) % colours.length);
      return {
        name: shape,
        cells: [
          rest(shape, colour, "idle"),
          ...strip(shape, colour, "inspect", [0.9, 1.8]),
          ...strip(shape, colour, "spin", [0.36, 0.46, 0.64]),
          ...strip(shape, colour, "flip", [0.42, 0.56, 0.7]),
          rest(shape, colour, "working"),
          rest(shape, colour, "waiting"),
          rest(shape, colour, "finished"),
          rest(shape, colour, "sleeping"),
        ],
      };
    });
  }
  throw new Error("unknown sheet " + kind);
}

function sheet(all: readonly Row[]): string {
  const width = LEFT + CELL * Math.max(...all.map((row) => row.cells.length)) + 10;
  const height = TOP + all.length * (CELL + 18);
  const body = all.map((row, r) => {
    const y = TOP + r * (CELL + 18);
    const cells = row.cells.map((cell, c) => {
      const x = LEFT + c * CELL;
      return '<g transform="translate(' + (x + 9) + " " + (y + 9) + ') scale(5) translate(-2 -2)">' + cell.svg + '</g><text x="' + (x + 59) + '" y="' + (y + CELL + 6) + '" text-anchor="middle" fill="#5b616b">' + cell.label + "</text>";
    });
    return '<text x="12" y="' + (y + 62) + '" font-weight="600">' + row.name + "</text>" + cells.join("");
  });
  return (
    '<svg xmlns="http://www.w3.org/2000/svg" width="' + width + '" height="' + height + '" font-family="sans-serif" font-size="11">' +
    '<defs><radialGradient id="goat" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" fx="-.03" fy="-.06" gradientTransform="translate(9.75 8.55) scale(12.7 11.2)"><stop offset="0" stop-color="#2B2D32"/><stop offset=".48" stop-color="#121316"/><stop offset="1" stop-color="#08090B"/></radialGradient></defs>' +
    '<rect width="100%" height="100%" fill="#F1F2F4"/>' + body.join("") + "</svg>\n"
  );
}

const [, , kind, out] = process.argv;
if (kind === undefined || out === undefined) throw new Error("usage: face-sheet.ts goat|shapes|states <out.svg>");
writeFileSync(out, sheet(rows(kind)));
