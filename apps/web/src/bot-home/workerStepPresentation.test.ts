import { describe, expect, it } from "vitest";
import { item as makeItem } from "../host/fakeHost.ts";
import {
  humanizeToolName,
  isRawWireIdentifier,
  presentTurnItemStep,
  presentWorkStep,
  stripAgentOutputBoilerplate,
} from "./workerStepPresentation.ts";

describe("workerStepPresentation", () => {
  it("resolves goat-direct.goat_call with path/args into a human-readable step and never leaks raw wire IDs", () => {
    const readCall = makeItem("t-1", "r-1", "tool-1", "2026-12-09T11:00:00Z", {
      type: "dynamic_tool",
      toolName: "goat-direct.goat_call",
      input: { path: "thread.read", args: { threadId: "t-2" } },
    });
    const active = presentTurnItemStep(readCall, { active: true });
    expect(active?.label).toBe("Reading a GOAT thread");
    expect(active?.label).not.toContain("goat-direct");
    expect(active?.label).not.toContain("goat_call");
    expect(active?.kind).toBe("read");

    const done = presentTurnItemStep(readCall, { active: false });
    expect(done?.label).toBe("Read a GOAT thread");
  });

  it("falls back cleanly when goat-direct.goat_call has no input path", () => {
    const bareCall = makeItem("t-1", "r-1", "tool-2", "2026-12-09T11:00:00Z", {
      type: "dynamic_tool",
      toolName: "goat-direct.goat_call",
      input: {},
    });
    expect(presentTurnItemStep(bareCall, { active: true })?.label).toBe("Calling a GOAT capability");
    expect(presentTurnItemStep(bareCall, { active: false })?.label).toBe("Called a GOAT capability");
  });

  it("recognizes goat_run and goat_screen_run cleanly", () => {
    expect(humanizeToolName("goat-direct.goat_run", { active: true }).label).toBe("Running code mode");
    expect(humanizeToolName("goat-direct.goat_screen_run", { active: false }).label).toBe("Ran screen code");
  });

  it("unwraps /bin/zsh -lc shell boilerplate and classifies read commands vs run commands", () => {
    const readCmd = makeItem("t-1", "r-1", "cmd-1", "2026-12-09T11:00:00Z", {
      type: "command_execution",
      input: '/bin/zsh -lc "cat /workspace/apps/web/src/bot-home/WorkerPanel.tsx"',
      exitCode: 0,
      output: "ok",
    });
    const presentedRead = presentTurnItemStep(readCmd, { active: false });
    expect(presentedRead?.label).toBe("Read bot-home/WorkerPanel.tsx");
    expect(presentedRead?.label).not.toContain("/bin/zsh");
    expect(presentedRead?.kind).toBe("read");

    const runCmd = makeItem("t-1", "r-1", "cmd-2", "2026-12-09T11:00:00Z", {
      type: "command_execution",
      input: '/bin/zsh -lc "cd ~/.cache/opencodex && pnpm --filter @goat2/web test"',
      exitCode: 0,
      output: "ok",
    });
    const presentedRun = presentTurnItemStep(runCmd, { active: false });
    expect(presentedRun?.label).toContain("pnpm --filter @goat2/web test");
    expect(presentedRun?.label).not.toContain("/bin/zsh");
    expect(presentedRun?.label).not.toContain("cd ~/.cache");
  });

  it("humanizes generic MCP names and snake_case built-ins", () => {
    expect(humanizeToolName("mcp__github__list_issues", { active: false }).label).toBe("List issues");
    expect(humanizeToolName("read_file", { active: true }).label).toBe("Reading file");
    expect(humanizeToolName("read_file", { active: false }).label).toBe("Read file");
    expect(humanizeToolName("run_command", { active: false }).label).toBe("Ran command");
    expect(isRawWireIdentifier("goat-direct.goat_call")).toBe(true);
    expect(isRawWireIdentifier("codex/pr-7712")).toBe(false);
    expect(isRawWireIdentifier("src/app.tsx")).toBe(false);
    expect(isRawWireIdentifier("Read file")).toBe(false);
  });

  it("strips Antigravity Created At / Completed At boilerplate headers", () => {
    const raw =
      "Created At: 2026-12-09T20:48:36+09:00\nCompleted At: 2026-12-09T20:48:38+09:00\nShowing lines 1-63 of 63\n1: # Title";
    expect(stripAgentOutputBoilerplate(raw)).toBe("Showing lines 1-63 of 63\n1: # Title");
  });

  it("humanizes WorkStep fallback even when raw TurnItem is unavailable", () => {
    const step = presentWorkStep({
      key: "r-1/t-1",
      verb: "goat-direct.goat_call",
      detail: "",
      status: "completed",
    });
    expect(step.label).toBe("Called a GOAT capability");
    expect(step.label).not.toContain("goat-direct");
  });
});
