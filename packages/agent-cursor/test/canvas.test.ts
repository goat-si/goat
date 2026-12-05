// The recording's painted cursor is the panel's cursor (GOAT 1 helper arrow and click ring, cursorSpec.json).
import { expect, it } from "vitest";
import { paintAgentCursor, paintClickRing, rippleProgress } from "../src/canvas/index.ts";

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

it("paints GOAT 1's helper arrow with its tip on the point and asks for no frame at rest", () => {
  const { ctx, calls } = recorder();
  const next = paintAgentCursor(ctx, { x: 100, y: 50, scale: 2, opacity: 0.35 });
  expect(next).toBeNull();
  expect(calls).toContain("globalAlpha=0.35");
  expect(calls).toContain("translate(100,50)");
  expect(calls).toContain("scale(2,2)");
  expect(calls.filter((c) => c.startsWith("moveTo") || c.startsWith("lineTo"))).toEqual([
    "moveTo(0,0)",
    "lineTo(0,22)",
    "lineTo(6,16)",
    "lineTo(15,17)",
  ]);
  expect(calls).toContain("fillStyle=#4585FF");
  expect(calls).toContain("strokeStyle=#FFFFFF");
  expect(calls).toContain("lineWidth=2");
  expect(calls).toContain("lineJoin=miter");
  expect(calls).toContain("shadowColor=rgba(0,0,0,0.3)");
  expect(calls).toContain("shadowOffsetY=6");
  expect(calls).toContain("shadowBlur=8");
  expect(calls.some((c) => c.startsWith("arc(") || c.startsWith("ellipse("))).toBe(false);
});

it("fills the waiting blue while the agent needs you", () => {
  const { ctx, calls } = recorder();
  paintAgentCursor(ctx, { x: 0, y: 0, scale: 1, opacity: 1, needsYou: true });
  expect(calls).toContain("fillStyle=#0169CC");
});

it("rings a click for 600 ms: radius 20 growing to 30, opacity 0.9 to 0, linear, then stops asking for frames", () => {
  expect(rippleProgress(300)).toBe(0.5);
  expect(rippleProgress(600)).toBeNull();
  const { ctx, calls } = recorder();
  const during = paintAgentCursor(ctx, { x: 0, y: 0, scale: 1, opacity: 1, rippleAgeMs: 300 });
  expect(during).toBeGreaterThan(0);
  expect(during).toBeLessThanOrEqual(1000 / 60);
  expect(calls).toContain("arc(0,0,25,0,6.283)");
  expect(calls).toContain("globalAlpha=0.068");
  expect(calls).toContain("globalAlpha=0.45");
  const after = recorder();
  expect(paintAgentCursor(after.ctx, { x: 0, y: 0, scale: 1, opacity: 1, rippleAgeMs: 600 })).toBeNull();
  expect(after.calls.some((c) => c.startsWith("arc("))).toBe(false);
});

it("paints the same click ring under a person's press, at the given point and scale", () => {
  const { ctx, calls } = recorder();
  paintClickRing(ctx, { x: 10, y: 20, scale: 2, ageMs: 0 });
  expect(calls).toContain("arc(10,20,40,0,6.283)");
  expect(calls).toContain("lineWidth=4");
  expect(calls).toContain("strokeStyle=#4585FF");
});

it("draws the helper's name pill, waiting blue when the agent needs you, and nothing when invisible", () => {
  const plain = recorder();
  paintAgentCursor(plain.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Reviewer" });
  // 8 letters at 6 px + 14 px padding = 62 px wide, 18 tall, 14 px right of and 20 px below the tip.
  expect(plain.calls).toContain("roundRect(14,20,62,18,7)");
  expect(plain.calls).toContain("fillStyle=rgba(0, 0, 0, 0.82)");
  expect(plain.calls).toContain("fillText(Reviewer,45,29)");
  const short = recorder();
  paintAgentCursor(short.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "A" });
  expect(short.calls).toContain("roundRect(14,20,36,18,7)");
  const waiting = recorder();
  paintAgentCursor(waiting.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Reviewer", needsYou: true });
  expect(waiting.calls).toContain("fillStyle=rgba(1, 105, 204, 0.94)");
  const hidden = recorder();
  expect(paintAgentCursor(hidden.ctx, { x: 0, y: 0, scale: 1, opacity: 0 })).toBeNull();
  expect(hidden.calls).toEqual([]);
});

it("stacks a further name pill one step lower, as the DOM layer does", () => {
  const stacked = recorder();
  paintAgentCursor(stacked.ctx, { x: 0, y: 0, scale: 1, opacity: 1, label: "Writer", labelStackIndex: 2 });
  expect(stacked.calls.some((c) => c.startsWith("roundRect(14,64,"))).toBe(true);
});
