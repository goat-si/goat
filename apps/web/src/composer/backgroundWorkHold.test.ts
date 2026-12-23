// backgroundWorkHold.ts: GOAT 1's cases (packages/shared/src/orchestrationV2PendingBackgroundWork.test.ts), every
// kind with and without awaited, mixed lists, and a parity sweep comparing the local copy with the GOAT 1 module.
import type { OrchestrationV2PendingBackgroundTask } from "@goat2/contracts";
import * as v1 from "@goat2/client/runtime/shared/orchestrationV2PendingBackgroundWork";
import { describe, expect, expectTypeOf, it } from "vitest";
import { backgroundWorkHoldsCompletion, type BackgroundWorkHoldInput } from "./backgroundWorkHold";

const KINDS = ["subagent", "command", "monitor", "background_task"] as const;

describe("backgroundWorkHoldsCompletion", () => {
  it.each([
    ["a dev server", false, [{ taskId: "dev", kind: "command" }]],
    ["a dev server's watchdog monitor", false, [{ taskId: "watch", kind: "monitor" }]],
    ["a command the agent waits on", true, [{ taskId: "tests", kind: "command", awaited: true }]],
    ["a subagent", true, [{ taskId: "review", kind: "subagent" }]],
  ] as const)("with %s pending, holds completion: %s (GOAT 1 case)", (_case, holds, tasks) => {
    expect(backgroundWorkHoldsCompletion(tasks)).toBe(holds);
  });

  it("holds for subagents and background tasks, and for commands and monitors only when awaited", () => {
    expect(backgroundWorkHoldsCompletion([{ kind: "background_task" }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([{ kind: "monitor", awaited: true }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([{ kind: "monitor", awaited: undefined }])).toBe(false);
    expect(backgroundWorkHoldsCompletion([{ kind: "subagent", awaited: undefined }])).toBe(true);
  });

  it("holds when any task holds, and never for an empty list", () => {
    expect(backgroundWorkHoldsCompletion([])).toBe(false);
    expect(backgroundWorkHoldsCompletion([{ kind: "command" }, { kind: "monitor" }])).toBe(false);
    expect(backgroundWorkHoldsCompletion([{ kind: "command" }, { kind: "monitor" }, { kind: "subagent" }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([{ kind: "command" }, { kind: "monitor", awaited: true }])).toBe(true);
  });
});

describe("parity with the GOAT 1 module", () => {
  it("decides every list of up to three tasks the same as GOAT 1", () => {
    const single: BackgroundWorkHoldInput[] = KINDS.flatMap((kind) => [{ kind }, { kind, awaited: true as const }]);
    // Kinds outside the union reach neither switch branch in either module; both must still agree.
    const odd = [{ kind: "future_kind" }, { kind: "", awaited: true }] as unknown as BackgroundWorkHoldInput[];
    const pool = [...single, ...odd];
    const lists: BackgroundWorkHoldInput[][] = [[]];
    for (const a of pool) {
      lists.push([a]);
      for (const b of pool) {
        lists.push([a, b]);
        for (const c of pool) lists.push([a, b, c]);
      }
    }
    for (const tasks of lists) {
      expect(backgroundWorkHoldsCompletion(tasks), JSON.stringify(tasks)).toBe(v1.backgroundWorkHoldsCompletion(tasks));
    }
    expect(lists.length).toBe(1 + pool.length + pool.length ** 2 + pool.length ** 3);
  });

  it("reads the same task fields as GOAT 1's pending background task", () => {
    expectTypeOf<BackgroundWorkHoldInput["kind"]>().toEqualTypeOf<OrchestrationV2PendingBackgroundTask["kind"]>();
    expectTypeOf<NonNullable<BackgroundWorkHoldInput["awaited"]>>().toEqualTypeOf<
      NonNullable<OrchestrationV2PendingBackgroundTask["awaited"]>
    >();
    expectTypeOf<OrchestrationV2PendingBackgroundTask>().toExtend<BackgroundWorkHoldInput>();
  });
});
