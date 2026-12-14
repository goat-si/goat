import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  classifyTerminalStatus,
  countTerminalsByStatus,
  filterTerminalsByStatus,
  terminalRowStatusBadge,
  type EnrichedTerminalSummary,
  type MachineTerminalEntry,
} from "./threadsTerminalsModel";

function makeSummary(overrides: Partial<EnrichedTerminalSummary> = {}): EnrichedTerminalSummary {
  return {
    threadId: ThreadId.make("thread-1"),
    terminalId: "term-1",
    cwd: "/Users/dev/goat",
    worktreePath: null,
    status: "running",
    pid: 123,
    exitCode: null,
    exitSignal: null,
    hasRunningSubprocess: false,
    label: "Terminal 1",
    updatedAt: "2026-12-14T00:00:00.000Z",
    ...overrides,
  };
}

function makeEntry(
  terminalId: string,
  overrides: Partial<EnrichedTerminalSummary> = {},
): MachineTerminalEntry {
  return {
    environmentId: EnvironmentId.make("env-1"),
    summary: makeSummary({ terminalId, ...overrides }),
  };
}

describe("threadsTerminalsModel", () => {
  it("classifies legacy terminals and T3 OSC 7501 programState cleanly", () => {
    expect(classifyTerminalStatus(makeSummary())).toBe("running");
    expect(classifyTerminalStatus(makeSummary({ status: "exited", exitCode: 0 }))).toBe("exited");
    expect(classifyTerminalStatus(makeSummary({ status: "error" }))).toBe("exited");
    expect(classifyTerminalStatus(makeSummary({ needsYou: true }))).toBe("needs_you");
    expect(
      classifyTerminalStatus(
        makeSummary({
          programState: {
            state: "blocked",
            blockedKind: "permission",
            title: "Approve tool",
          },
        }),
      ),
    ).toBe("needs_you");
    expect(
      classifyTerminalStatus(
        makeSummary({
          programState: { state: "working", title: "cargo test" },
        }),
      ),
    ).toBe("running");
    expect(
      classifyTerminalStatus(
        makeSummary({
          programState: { state: "error", message: "Command failed" },
        }),
      ),
    ).toBe("exited");
  });

  it("counts and filters terminals across All, Needs you, Running, and Exited", () => {
    const entries = [
      makeEntry("t1", { programState: { state: "blocked", blockedKind: "question" } }),
      makeEntry("t2", { hasRunningSubprocess: true }),
      makeEntry("t3", { status: "running" }),
      makeEntry("t4", { status: "exited" }),
    ];
    expect(countTerminalsByStatus(entries)).toEqual({
      all: 4,
      needs_you: 1,
      running: 2,
      exited: 1,
    });
    expect(filterTerminalsByStatus(entries, "all").map((e) => e.summary.terminalId)).toEqual([
      "t1",
      "t2",
      "t3",
      "t4",
    ]);
    expect(filterTerminalsByStatus(entries, "needs_you").map((e) => e.summary.terminalId)).toEqual([
      "t1",
    ]);
    expect(filterTerminalsByStatus(entries, "running").map((e) => e.summary.terminalId)).toEqual([
      "t2",
      "t3",
    ]);
    expect(filterTerminalsByStatus(entries, "exited").map((e) => e.summary.terminalId)).toEqual([
      "t4",
    ]);
  });

  it("derives concise status badges for terminal rows", () => {
    expect(
      terminalRowStatusBadge(makeSummary({ programState: { state: "blocked" } })),
    ).toEqual({ kind: "needs_you", label: "Needs you" });
    expect(terminalRowStatusBadge(makeSummary({ hasRunningSubprocess: true }))).toEqual({
      kind: "running",
      label: "Running",
    });
    expect(terminalRowStatusBadge(makeSummary({ hasRunningSubprocess: false }))).toEqual({
      kind: "running",
      label: "Ready",
    });
    expect(terminalRowStatusBadge(makeSummary({ status: "exited" }))).toEqual({
      kind: "exited",
      label: "Exited",
    });
  });
});
