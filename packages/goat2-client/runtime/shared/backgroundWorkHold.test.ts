import { describe, expect, it } from "vitest";
import { backgroundWorkHoldsCompletion } from "./orchestrationV2PendingBackgroundWork.ts";

describe("backgroundWorkHoldsCompletion", () => {
  const monitor = { kind: "monitor" } as const;
  it.each([
    ["a dev server", false, [{ taskId: "dev", kind: "command" }]],
    ["a dev server's watchdog monitor", false, [{ taskId: "watch", kind: "monitor" }]],
    ["a command the agent waits on", true, [{ taskId: "tests", kind: "command", awaited: true }]],
    ["a subagent", true, [{ taskId: "review", kind: "subagent" }]],
  ] as const)("with %s pending, holds completion: %s", (_case, holds, tasks) => {
    expect(backgroundWorkHoldsCompletion(tasks)).toBe(holds);
  });
  it("holds for subagents and background tasks, and for commands and monitors only when awaited", () => {
    expect(backgroundWorkHoldsCompletion([{ kind: "background_task" }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([{ ...monitor, awaited: true }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([{ ...monitor, awaited: undefined }])).toBe(false);
    expect(backgroundWorkHoldsCompletion([{ kind: "subagent", awaited: undefined }])).toBe(true);
  });
  it("holds when any task holds, and never for an empty list", () => {
    const command = { kind: "command" } as const;
    expect(backgroundWorkHoldsCompletion([])).toBe(false);
    expect(backgroundWorkHoldsCompletion([command, monitor])).toBe(false);
    expect(backgroundWorkHoldsCompletion([command, monitor, { kind: "subagent" }])).toBe(true);
    expect(backgroundWorkHoldsCompletion([command, { ...monitor, awaited: true }])).toBe(true);
  });
});
