import { describe, expect, it } from "vitest";

import { item, line } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { browserEnginesByToolItem, latestBrowserEngineForTab, parseEngineChoice } from "./browserEngineChoice.ts";

const AT = "2026-12-09T00:00:00.000Z";
const LATER = "2026-12-09T00:00:05.000Z";
const ASIDE_CHOICE = {
  device: "mac-studio",
  engine: "aside",
  reason: "Signed in to the site in Aside",
  attempts: [{ engine: "builtin", ok: false, reason: "not signed in" }, { engine: "aside", ok: true }],
};

function call(id: string, targets: ReadonlyArray<Record<string, unknown>>, output?: unknown, at = AT): LogLine {
  return line(1, at, {
    type: "item.completed",
    runId: "r1",
    engineLocator: null,
    item: item("t", "r1", id, at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      startedAt: at,
      completedAt: at,
      outputMeta: { screenRun: { targets } },
      ...(output === undefined ? {} : { output }),
    }),
  } as never) as LogLine;
}

function cell(id: string, engine: string | undefined, at = AT, engineChoice?: unknown): LogLine {
  return line(1, at, {
    type: "item.completed",
    runId: "r1",
    engineLocator: null,
    item: item("t", "r1", id, at, {
      type: "screen_cell",
      cellStatus: "completed",
      action: "navigate",
      ...(engine ? { engine } : {}),
      ...(engineChoice ? { engineChoice } : {}),
      durationMs: 10,
      images: [],
      startedAt: at,
      completedAt: at,
    }),
  } as never) as LogLine;
}

describe("browser engine data from screen_run cells", () => {
  it("reads the host EngineChoice from the result envelope and never from the cell's own value", () => {
    const lines = [
      call("c1", [{ kind: "tab", label: "example.com", tabId: "tab-1" }], {
        structuredContent: { status: "ok", value: { cellId: "cell-1", engine: ASIDE_CHOICE, value: { engine: { device: "x", engine: "ego", reason: "", attempts: [] } } } },
      }),
    ];
    expect(browserEnginesByToolItem(lines).get("c1")).toEqual({ engine: "aside", choice: ASIDE_CHOICE });
  });

  it("falls back to the screen_cell engine when the output was omitted, and drops a malformed choice", () => {
    const lines = [
      call("c1", [{ kind: "tab", label: "example.com", tabId: "tab-1" }], { structuredContent: { status: "ok", value: { cellId: "cell-1", engine: { engine: "aside" } } } }),
      cell("cell-1", "ego"),
    ];
    expect(browserEnginesByToolItem(lines).get("c1")).toEqual({ engine: "ego", choice: null });
    expect(parseEngineChoice({ ...ASIDE_CHOICE, attempts: [{ engine: "aside" }] })).toBeNull();
  });

  it("reads the choice the host recorded on the screen_cell row (Browser 4.1 P3-11) when the envelope has none", () => {
    const lines = [
      call("c1", [{ kind: "tab", label: "example.com", tabId: "tab-1" }], { structuredContent: { status: "ok", value: { cellId: "cell-1" } } }),
      cell("cell-1", "aside", AT, ASIDE_CHOICE),
    ];
    expect(browserEnginesByToolItem(lines).get("c1")).toEqual({ engine: "aside", choice: ASIDE_CHOICE });
    expect(latestBrowserEngineForTab(lines, "tab-1")?.choice).toEqual(ASIDE_CHOICE);
  });

  it("names the latest engine per tab, runtime ids compared bare", () => {
    const lines = [
      call("c1", [{ kind: "tab", label: "a.com", tabId: "tab-1" }], { structuredContent: { status: "ok", value: { cellId: "x1", engine: { ...ASIDE_CHOICE, engine: "builtin" } } } }),
      call("c2", [{ kind: "tab", label: "b.com", tabId: "tab-2" }], { structuredContent: { status: "ok", value: { cellId: "x2", engine: ASIDE_CHOICE } } }, LATER),
      call("c3", [{ kind: "app", label: "Notes" }], { structuredContent: { status: "ok", value: { cellId: "x3", engine: { ...ASIDE_CHOICE, engine: "ego" } } } }, LATER),
    ];
    expect(latestBrowserEngineForTab(lines, "tab-1")?.engine).toBe("builtin");
    expect(latestBrowserEngineForTab(lines, "tab-2")?.choice).toEqual(ASIDE_CHOICE);
    expect(latestBrowserEngineForTab(lines, null)?.engine).toBe("aside");
    expect(latestBrowserEngineForTab(lines, "tab-9")).toBeNull();
    expect(latestBrowserEngineForTab([], null)).toBeNull();
  });
});

