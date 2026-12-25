// The still SVG and the engine's rest picture are drawn apart, so a face that starts or stops moving must not jump. Both
// are painted on one grid here and compared, for GOAT and every shape, awake and asleep.
import { createFaceEngine, type FaceFrame, type FaceRigId } from "@goat2/bot-face/engine";
import { SHAPES } from "@goat2/bot-face/shapes";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { expect, it } from "vitest";
import { BotFaceDrawing } from "./BotFaceV1.tsx";

/** Fine enough that rounding an edge to whole pixels no longer counts: a finer grid changes the result by 0.04 at most. */
const PX = 1920;

/** 1 where the head shows. The eyes are holes in it. */
function mask(paint: (context: CanvasRenderingContext2D, part: "head" | "eyes") => void): Uint8Array {
  const out = new Uint8Array(PX * PX);
  (["head", "eyes"] as const).forEach((part, i) => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = PX;
    const context = canvas.getContext("2d", { willReadFrequently: true })!;
    paint(context, part);
    const { data } = context.getImageData(0, 0, PX, PX);
    for (let at = 0; at < out.length; at++) if ((data[at * 4 + 3] ?? 0) > 127) out[at] = 1 - i;
  });
  return out;
}

const engineMask = (frame: FaceFrame) =>
  mask((context, part) => {
    const unit = PX / 20;
    const [a, b, c, d, e, f] = frame.transform;
    context.setTransform(a * unit, b * unit, c * unit, d * unit, (e - 2) * unit, (f - 2) * unit);
    context.beginPath();
    for (const { role, points, ends } of frame.layers) {
      if ((role === "eyes") !== (part === "eyes") || role === "near") continue;
      let start = 0;
      for (const end of ends) {
        for (let i = start; i < end; i++) context[i === start ? "moveTo" : "lineTo"](points[i * 2]!, points[i * 2 + 1]!);
        context.closePath();
        start = end;
      }
    }
    context.fill();
  });

function stillMask(svg: SVGSVGElement): Uint8Array {
  return mask((context, part) => {
    for (const path of svg.querySelectorAll("path")) {
      if ((path.closest("[data-face-eyes]") !== null) !== (part === "eyes")) continue;
      const { a, b, c, d, e, f } = path.getCTM()!;
      const size = PX / svg.getBoundingClientRect().width;
      context.setTransform(a * size, b * size, c * size, d * size, e * size, f * size);
      const line = new Path2D(path.getAttribute("d")!);
      const style = getComputedStyle(path);
      if (style.stroke === "none") context.fill(line);
      else {
        context.lineWidth = parseFloat(style.strokeWidth);
        context.lineCap = "round";
        context.stroke(line);
      }
    }
  });
}

it.each(["goat", ...Object.keys(SHAPES)] as FaceRigId[])("%s looks the same still and at rest on the canvas", (rig) => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    // The clover's face stands at its own height in the other three.
    for (const state of [...(["idle", "waiting", "sleeping"] as const), ...(rig === "clover" ? (["reading", "working", "failed"] as const) : [])]) {
      flushSync(() => root.render(<BotFaceDrawing shape={rig} color="zinc" main={rig === "goat"} size={200} place="rail" state={state} />));
      const still = stillMask(host.querySelector<SVGSVGElement>("[data-face] > svg")!);
      const rest = engineMask(createFaceEngine({ rig, seed: "rest", sizePx: 200, state }).rest());
      let different = 0;
      let filled = 0;
      still.forEach((value, i) => {
        filled += value;
        if (value !== rest[i]) different++;
      });
      expect(filled, state).toBeGreaterThan(500_000);
      // Different pixels against the filled ones, the percentage of packages/bot-face/test/raster.ts.
      expect((100 * different) / filled, state).toBeLessThan(0.5);
    }
  } finally {
    root.unmount();
    host.remove();
  }
});
