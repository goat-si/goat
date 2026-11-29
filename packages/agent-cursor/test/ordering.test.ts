// v1 apps/desktop/src/preview/CursorStateOrdering.test.ts:10-36 @ 916b5ccc1b2, on the GOAT 2 wire shape.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { expect, it } from "vitest";
import {
  acceptsCursorState,
  acceptsLegacyPointer,
  acceptsPointerCursor,
  agentCursorAfterState,
} from "../src/ordering.ts";

const state = (
  sequence: number,
  phase: AgentCursorSnapshot["phase"],
  extra: Partial<AgentCursorSnapshot> = {},
  generation = 1,
): AgentCursorSnapshot => ({
  identity: { environmentId: "env", runId: "run", turnId: "turn", targetId: "target", generation, sequence },
  phase,
  ...extra,
});

it("orders owner state, same-sequence code pointer, terminal hide and legacy pointer", () => {
  expect(acceptsCursorState(undefined, state(1, "thinking"))).toBe(true);
  expect(acceptsPointerCursor(state(1, "thinking"), state(1, "thinking"))).toBe(true);
  expect(acceptsCursorState(state(1, "thinking"), state(2, "hidden"))).toBe(true);
  expect(acceptsPointerCursor(state(2, "hidden"), state(1, "thinking"))).toBe(false);
  expect(acceptsLegacyPointer(state(1, "thinking"))).toBe(false);
  expect(acceptsLegacyPointer(state(2, "hidden"))).toBe(true);
});

it("ignores stale cursor updates and cannot revive a hidden cursor in the same generation", () => {
  expect(acceptsCursorState(state(2, "thinking"), state(1, "moving"))).toBe(false);
  expect(acceptsCursorState(state(2, "hidden"), state(3, "moving"))).toBe(false);
  expect(acceptsCursorState(state(2, "thinking"), state(3, "hidden"))).toBe(true);
  expect(acceptsCursorState(state(2, "hidden"), state(3, "hidden"))).toBe(true);
  expect(acceptsCursorState(state(2, "hidden"), state(1, "moving", {}, 2))).toBe(true);
});

it("keeps the drawn point when its owner reports a phase without one, drops it for another owner", () => {
  const drawn = state(1, "moving", { point: { fx: 0.25, fy: 0.5 } });
  expect(agentCursorAfterState(drawn, state(2, "acting"))).toEqual(state(2, "acting", { point: { fx: 0.25, fy: 0.5 } }));
  expect(agentCursorAfterState(drawn, state(2, "hidden"))).toBeNull();
  expect(agentCursorAfterState(drawn, state(2, "acting", {}, 2))).toBeNull();
});
