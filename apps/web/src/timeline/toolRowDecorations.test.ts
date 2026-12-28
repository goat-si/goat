import { describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine, TurnItem } from "../host/wire.ts";
import { qualifiedItemId } from "./itemKeys.ts";
import { cachedToolRowDecorations, toolRowDecorationsByItem } from "./toolRowDecorations.ts";

const at = (seconds: number) =>
  new Date(Date.parse("2026-12-01T10:00:00.000Z") + seconds * 1000).toISOString();

function dynamicToolItem(
  runId: string,
  id: string,
  extra: Record<string, unknown>,
  seconds = 1,
): TurnItem {
  return item("t-deco", runId, id, at(seconds), {
    type: "dynamic_tool",
    toolName: "mcp__goat__goat_run",
    input: { code: "return await goat.project.list();" },
    ...extra,
  } as never);
}

function completedLine(seq: number, runId: string, turnItem: TurnItem, seconds = seq): LogLine {
  return line(seq, at(seconds), {
    type: "item.completed",
    runId,
    engineLocator: null,
    item: turnItem,
  });
}

describe("toolRowDecorationsByItem", () => {
  it("extracts innerCalls and innerCallsTotal from outputMeta on completed lines", () => {
    const toolItem = dynamicToolItem("r1", "call-1", {
      outputMeta: {
        innerCalls: [
          {
            path: "project.list",
            status: "completed",
            durationMs: 14,
            summary: "2 projects",
          },
          {
            path: "worktree.status",
            argsSummary: '{"branch":"goat2"}',
            status: "completed",
            durationMs: 32,
            parallel: true,
          },
        ],
        innerCallsTotal: 5,
      },
    });
    const map = toolRowDecorationsByItem([completedLine(1, "r1", toolItem)]);
    const deco = map.get("call-1");
    expect(deco).toEqual({
      innerCalls: [
        {
          path: "project.list",
          status: "completed",
          durationMs: 14,
          summary: "2 projects",
        },
        {
          path: "worktree.status",
          argsSummary: '{"branch":"goat2"}',
          status: "completed",
          durationMs: 32,
          parallel: true,
        },
      ],
      innerCallsTotal: 5,
    });
  });

  it("extracts screenRun metadata from outputMeta and falls back to item.output when outputMeta is absent", () => {
    const fromMeta = dynamicToolItem("r1", "screen-1", {
      toolName: "mcp__goat__goat_screen_run",
      title: "Screen tool",
      outputMeta: {
        screenRun: {
          title: "Verify checkout form",
          action: "click",
          actionCount: 3,
          durationMs: 420,
          steps: ["bindApp", "observe", "click"],
          targets: [
            { kind: "app", label: "Safari", bundleId: "com.apple.Safari" },
            { kind: "tab", label: "checkout.example.com" },
          ],
        },
      },
    });
    const fromOutput = dynamicToolItem("r1", "code-2", {
      output: {
        innerCalls: [{ path: "thread.list", status: "completed", summary: "4 threads" }],
      },
    });

    const map = toolRowDecorationsByItem([
      completedLine(1, "r1", fromMeta),
      completedLine(2, "r1", fromOutput),
    ]);
    expect(map.get("screen-1")?.screenRun).toEqual({
      title: "Verify checkout form",
      action: "click",
      actionCount: 3,
      durationMs: 420,
      steps: ["bindApp", "observe", "click"],
      targets: [
        { kind: "app", label: "Safari", bundleId: "com.apple.Safari" },
        { kind: "tab", label: "checkout.example.com" },
      ],
    });
    expect(map.get("code-2")?.innerCalls).toEqual([
      { path: "thread.list", status: "completed", summary: "4 threads" },
    ]);
  });

  it("synthesizes screenRun.title from meaningful goat_screen_run item.title but ignores generic titles", () => {
    const meaningful = dynamicToolItem("r1", "scr-title", {
      toolName: "goat_screen_run",
      title: "Inspect login modal",
    });
    const generic = dynamicToolItem("r1", "scr-generic", {
      toolName: "goat_screen_run",
      title: "Screen tool",
    });
    const genericName = dynamicToolItem("r1", "scr-generic-name", {
      toolName: "mcp__goat__goat_screen_run",
      title: "goat_screen_run",
    });
    const partialMeta = dynamicToolItem("r1", "scr-partial", {
      toolName: "goat_screen_run",
      title: "Fill invoice fields",
      outputMeta: {
        screenRun: {
          actionCount: 2,
          steps: ["bindApp", "click"],
        },
      },
    });

    const map = toolRowDecorationsByItem([
      completedLine(1, "r1", meaningful),
      completedLine(2, "r1", generic),
      completedLine(3, "r1", genericName),
      completedLine(4, "r1", partialMeta),
    ]);
    expect(map.get("scr-title")).toEqual({ screenRun: { title: "Inspect login modal" } });
    expect(map.has("scr-generic")).toBe(false);
    expect(map.has("scr-generic-name")).toBe(false);
    expect(map.get("scr-partial")).toEqual({
      screenRun: { title: "Fill invoice fields", actionCount: 2, steps: ["bindApp", "click"] },
    });
  });

  it("handles live running items, completed precedence, and reused item IDs across runs via ItemIdOwners", () => {
    const run1Completed = dynamicToolItem("r1", "tool-1", {
      outputMeta: {
        innerCalls: [{ path: "project.list", status: "completed", summary: "run 1 done" }],
      },
    });
    const run1StaleRunning = dynamicToolItem("r1", "tool-1", {
      status: "running",
      outputMeta: {
        innerCalls: [{ path: "project.list", status: "running" }],
      },
    });
    const run2ReusedRunning = dynamicToolItem("r2", "tool-1", {
      status: "running",
      outputMeta: {
        innerCalls: [{ path: "worktree.list", status: "running", parallel: true }],
      },
    });
    const run2FreshRunning = dynamicToolItem("r2", "tool-fresh", {
      status: "running",
      outputMeta: {
        innerCalls: [{ path: "goat.describe", status: "running" }],
      },
    });

    const lines = [completedLine(1, "r1", run1Completed)];
    const map = toolRowDecorationsByItem(lines, {
      stale: run1StaleRunning,
      reused: run2ReusedRunning,
      fresh: run2FreshRunning,
    });

    // Completed run 1 wins over stale running item for the same (run1, tool-1) key.
    expect(map.get("tool-1")?.innerCalls).toEqual([
      { path: "project.list", status: "completed", summary: "run 1 done" },
    ]);
    // Run 2 reusing id "tool-1" gets the qualified key matching projectThread.ts.
    expect(map.get(qualifiedItemId("tool-1", "r2"))?.innerCalls).toEqual([
      { path: "worktree.list", status: "running", parallel: true },
    ]);
    // Brand-new running item keeps its plain id.
    expect(map.get("tool-fresh")?.innerCalls).toEqual([
      { path: "goat.describe", status: "running" },
    ]);
  });

  it("keeps receipts and targets when a later partial update omits them", () => {
    const full = dynamicToolItem("r1", "screen-partial", {
      toolName: "goat_screen_run",
      outputMeta: { screenRun: {
        status: "running",
        targets: [{ kind: "app", label: "Calculator" }],
        calls: [{ method: "click", verb: "click", outcome: "unverifiable", durationMs: 12 }],
      } },
    });
    const partial = dynamicToolItem("r1", "screen-partial", {
      toolName: "goat_screen_run",
      outputMeta: { screenRun: { status: "completed", durationMs: 40 } },
    }, 2);
    const map = toolRowDecorationsByItem([
      completedLine(1, "r1", full),
      completedLine(2, "r1", partial, 2),
    ]);
    expect(map.get("screen-partial")?.screenRun).toEqual({
      status: "completed",
      durationMs: 40,
      targets: [{ kind: "app", label: "Calculator" }],
      calls: [{ method: "click", verb: "click", outcome: "unverifiable", durationMs: 12 }],
    });
  });

  it("caches results by reference identity in cachedToolRowDecorations", () => {
    const lines = [
      completedLine(
        1,
        "r1",
        dynamicToolItem("r1", "c-1", {
          outputMeta: { innerCalls: [{ path: "project.list", status: "completed" }] },
        }),
      ),
    ];
    const first = cachedToolRowDecorations(lines);
    const second = cachedToolRowDecorations(lines, {});
    expect(second).toBe(first);

    const running = {
      live: dynamicToolItem("r2", "c-2", {
        status: "running",
        outputMeta: { innerCalls: [{ path: "thread.list", status: "running" }] },
      }),
    };
    const withRunning1 = cachedToolRowDecorations(lines, running);
    const withRunning2 = cachedToolRowDecorations(lines, running);
    expect(withRunning2).toBe(withRunning1);
    expect(withRunning1.has("c-2")).toBe(true);
  });
});

it("extracts valid autoReview decisions across all drivers and prefers the completed audit for a reused tool id", () => {
  const native = (autoReview: string, driver = "antigravity") => ({
    nativeItemRef: { driver, nativeId: "call", strength: "weak", autoReview },
  });
  const approved = dynamicToolItem("r1", "call", native("approved"));
  const denied = item("t-deco", "r2", "call", at(2), {
    type: "command_execution", input: "pwd", ...native("denied"),
  });
  const map = toolRowDecorationsByItem([
    completedLine(1, "r1", approved),
    completedLine(2, "r3", dynamicToolItem("r3", "codex-call", native("approved", "codex"))),
    completedLine(3, "r4", dynamicToolItem("r4", "claude-call", native("denied", "claudeAgent"))),
    completedLine(4, "r5", dynamicToolItem("r5", "aside-call", native("escalated", "aside"))),
    completedLine(5, "r6", dynamicToolItem("r6", "unknown", native("untrusted", "codex"))),
  ], [denied, dynamicToolItem("r1", "call", native("escalated")), dynamicToolItem("r7", "new", native("escalated", "acpRegistry"))]);
  expect(map.get("call")?.autoReview).toBe("approved");
  expect(map.get(qualifiedItemId("call", "r2"))?.autoReview).toBe("denied");
  expect(map.get("codex-call")?.autoReview).toBe("approved");
  expect(map.get("claude-call")?.autoReview).toBe("denied");
  expect(map.get("aside-call")?.autoReview).toBe("escalated");
  expect(map.get("new")?.autoReview).toBe("escalated");
  expect(map.has("unknown")).toBe(false);
  expect(map.size).toBe(6);
});
