import { expect, it } from "vitest";
import { paintAgentCursor, parseCubicBezier, rippleProgress } from "../src/canvas/index.ts";
import { cubicBezier } from "../src/motion/index.ts";

/** A 2D context that records the calls and state the painter makes. */
function recorder() {
  const calls: string[] = [];
  const state: Record<string, unknown> = {};
  const ctx = new Proxy(state, {
    get(target, prop: string) {
      if (prop in target) return target[prop];
      if (prop === "measureText") return (text: string) => ({ width: text.length * 6 });
      return (...args: unknown[]) => {
        calls.push(`${prop}(${args.map((a) => (typeof a === "number" ? +a.toFixed(3) : String(a))).join(",")})`);
      };
    },
    set(target, prop: string, value) {
      target[prop] = value;
      calls.push(`${prop}=${typeof value === "number" ? +value.toFixed(3) : value}`);
      return true;
    },
  });
  return { ctx: ctx as unknown as CanvasRenderingContext2D, calls };
}

it("paints the spec arrow with its tip on the point and asks for no frame at rest", () => {
  const { ctx, calls } = recorder();
  const next = paintAgentCursor(ctx, { x: 100, y: 50, scale: 2, opacity: 0.35 });
  expect(next).toBeNull();
  expect(calls).toContain("globalAlpha=0.35");
  expect(calls).toContain("translate(100,50)");
  // 20 px from a 24-unit box at scale 2, then the (4, 2) tip moved onto the origin.
  expect(calls).toContain(`scale(${+((20 / 24) * 2).toFixed(3)},${+((20 / 24) * 2).toFixed(3)})`);
  expect(calls).toContain("translate(-4,-2)");
  expect(calls.filter((c) => c.startsWith("moveTo") || c.startsWith("lineTo"))).toEqual([
    "moveTo(4,2)",
    "lineTo(4,21)",
    "lineTo(9,16)",
    "lineTo(17,16.8)",
  ]);
  expect(calls).toContain("fillStyle=#0D0D0D");
  expect(calls).toContain("strokeStyle=#FFFFFF");
  expect(calls).toContain("lineJoin=round");
  expect(calls.some((c) => c.startsWith("arc("))).toBe(false);
});

it("plays the ripple for its 600 ms and then stops asking for frames", () => {
  const { ctx, calls } = recorder();
  const during = paintAgentCursor(ctx, { x: 0, y: 0, scale: 1, opacity: 1, rippleAgeMs: 300 });
  expect(during).toBeGreaterThan(0);
  expect(during).toBeLessThanOrEqual(1000 / 60);
  expect(calls.some((c) => c.startsWith("arc(0,0,"))).toBe(true);
  expect(calls).toContain("fillStyle=rgba(13,13,13,0.25)");
  const after = recorder();
  expect(paintAgentCursor(after.ctx, { x: 0, y: 0, scale: 1, opacity: 1, rippleAgeMs: 600 })).toBeNull();
  expect(after.calls.some((c) => c.startsWith("arc("))).toBe(false);
});

it("draws the name tag with the blue dot only when the agent needs you, and nothing when invisible", () => {
  const plain = recorder();
  paintAgentCursor(plain.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Reviewer" });
  expect(plain.calls).toContain("fillText(Reviewer,22,28)");
  expect(plain.calls).not.toContain("fillStyle=#0169CC");
  const waiting = recorder();
  paintAgentCursor(waiting.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Reviewer", needsYou: true });
  expect(waiting.calls).toContain("fillStyle=#0169CC");
  const hidden = recorder();
  expect(paintAgentCursor(hidden.ctx, { x: 0, y: 0, scale: 1, opacity: 0 })).toBeNull();
  expect(hidden.calls).toEqual([]);
});

it("eases the ripple on the DOM layer's curve (CSS ease-out) at every point of its 600 ms", () => {
  for (const ms of [60, 150, 300, 450, 540]) {
    expect(rippleProgress(ms)).toBeCloseTo(cubicBezier(0, 0, 0.58, 1, ms / 600), 12);
  }
  // CSS ease-out is not the cubic ease-out this painter used before.
  expect(rippleProgress(150)).not.toBeCloseTo(1 - (1 - 0.25) ** 3, 3);
  expect(rippleProgress(600)).toBeNull();
});

it("stacks a further name tag one step lower, as the DOM layer does", () => {
  const stacked = recorder();
  paintAgentCursor(stacked.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Writer", labelStackIndex: 2 });
  expect(stacked.calls.some((c) => c.startsWith(`roundRect(14,${18 + 2 * 22},`))).toBe(true);
});

it("parses cubic-bezier() as CSS does and refuses what a browser would refuse", () => {
  expect(parseCubicBezier("cubic-bezier(0, 0, 0.58, 1)")).toEqual([0, 0, 0.58, 1]);
  expect(parseCubicBezier("cubic-bezier(0,0,.58,1)")).toEqual([0, 0, 0.58, 1]);
  expect(parseCubicBezier(" CUBIC-BEZIER( 0.1 , -2 , 5e-1 , 3 ) ")).toEqual([0.1, -2, 0.5, 3]);
  expect(parseCubicBezier("cubic-bezier(+.5,0,1,1)")).toEqual([0.5, 0, 1, 1]);
  for (const bad of [
    "ease-out",
    "cubic-bezier(1., 0, 0.58, 1)",
    "cubic-bezier(0,\u00a00, 0.58, 1)",
    "cubic-bezier(1e3, 0, 0.58, 1)",
    "cubic-bezier(/* c */ 0, 0, 0.58, 1)",
    "cubic-bezier(0, 0, 0.58)",
    "cubic-bezier(0, 0, 0.58, 1, 2)",
    "cubic-bezier(1.2, 0, 0.58, 1)",
    "cubic-bezier(0, 0, -0.1, 1)",
    "cubic-bezier(0 0 0.58 1)",
    "xcubic-bezier(0, 0, 0.58, 1)",
    "cubic-bezier(0, 0, 0.58, 1) junk",
  ]) {
    expect(() => parseCubicBezier(bad), bad).toThrow(/not a valid CSS cubic-bezier/);
  }
});
