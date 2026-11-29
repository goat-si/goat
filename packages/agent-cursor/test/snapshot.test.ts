import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { expect, it } from "vitest";
import { cursorSpec, phaseLook, planSnapshotMove, pointToPixels } from "../src/index.ts";

const snap = (phase: AgentCursorSnapshot["phase"], point?: { fx: number; fy: number }): AgentCursorSnapshot => ({
  identity: { environmentId: "env", runId: "run", turnId: "turn", targetId: "tab-1", generation: 1, sequence: 7 },
  phase,
  ...(point ? { point } : {}),
});

it("maps the fraction onto each surface's own size, so a panel and a phone land on the same spot", () => {
  const s = snap("moving", { fx: 0.5, fy: 0.25 });
  const panel = planSnapshotMove(s, { width: 1200, height: 800 }, { from: { x: 0, y: 0 } })!;
  const phone = planSnapshotMove(s, { width: 390, height: 260 }, { from: { x: 0, y: 0 } })!;
  expect(panel.end()).toMatchObject({ x: 600, y: 200 });
  expect(phone.end()).toMatchObject({ x: 195, y: 65 });
  // Same report, same glide: replanning gives the same samples.
  expect(planSnapshotMove(s, { width: 1200, height: 800 }, { from: { x: 0, y: 0 } })!.samples).toEqual(panel.samples);
  expect(pointToPixels({ fx: 1, fy: 1 }, { width: 0, height: 10 })).toBeNull();
});

it("plans nothing for a cursor that draws nothing", () => {
  const size = { width: 100, height: 100 };
  expect(planSnapshotMove(snap("hidden", { fx: 0.5, fy: 0.5 }), size, { from: { x: 0, y: 0 } })).toBeNull();
  expect(planSnapshotMove(snap("yielded", { fx: 0.5, fy: 0.5 }), size, { from: { x: 0, y: 0 } })).toBeNull();
  expect(planSnapshotMove(snap("moving"), size, { from: { x: 0, y: 0 } })).toBeNull();
  expect(planSnapshotMove(snap("dancing", { fx: 0.5, fy: 0.5 }), size, { from: { x: 0, y: 0 } })).toBeNull();
});

it("looks per PRD 3-4: resting dims, human input dims the browser and hides native, unknown phases draw nothing", () => {
  expect(phaseLook("resting")).toEqual({ visible: true, opacity: 0.35 });
  expect(phaseLook("moving", { surface: "browser", humanInput: true })).toEqual({ visible: true, opacity: 0.18 });
  expect(phaseLook("moving", { surface: "native", humanInput: true }).visible).toBe(false);
  expect(phaseLook("hidden", { surface: "browser", humanInput: true }).visible).toBe(false);
  expect(phaseLook("dancing").visible).toBe(false);
});

it("the hotspot is the arrow's tip and every animation ends", () => {
  const [x, y] = cursorSpec.arrow.path.replace(/^M/, "").trim().split(/[\s,L]+/).map(Number);
  expect({ x, y }).toEqual(cursorSpec.arrow.hotspot);
  expect(Number.isFinite(cursorSpec.phases.thinking.breathe.iterations)).toBe(true);
  expect(cursorSpec.phases.thinking.breathe.iterations).toBeLessThanOrEqual(4);
});
