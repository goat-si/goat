import { expect, it } from "vitest";
import { cursorSpec, phaseLook, pointToPixels } from "../src/index.ts";

it("maps the fraction onto a surface's own size", () => {
  expect(pointToPixels({ fx: 0.5, fy: 0.25 }, { width: 1200, height: 800 })).toEqual({ x: 600, y: 200 });
  expect(pointToPixels({ fx: 0.5, fy: 0.25 }, { width: 390, height: 260 })).toEqual({ x: 195, y: 65 });
  expect(pointToPixels({ fx: 1, fy: 1 }, { width: 0, height: 10 })).toBeNull();
});

it("looks per PRD 3-4: resting dims, human input dims the browser and hides native, unknown phases draw nothing", () => {
  expect(phaseLook("resting")).toEqual({ visible: true, opacity: 0.35 });
  expect(phaseLook("moving", { surface: "browser", humanInput: true })).toEqual({ visible: true, opacity: 0.18 });
  expect(phaseLook("moving", { surface: "native", humanInput: true }).visible).toBe(false);
  expect(phaseLook("hidden", { surface: "browser", humanInput: true }).visible).toBe(false);
  expect(phaseLook("dancing").visible).toBe(false);
});

it("the hotspot is the arrow's tip and every animation ends", () => {
  expect(cursorSpec.arrow.points[0]).toEqual([0, 0]);
  expect(Number.isFinite(cursorSpec.think.iterations)).toBe(true);
  expect(cursorSpec.think.iterations).toBeLessThanOrEqual(4);
});
