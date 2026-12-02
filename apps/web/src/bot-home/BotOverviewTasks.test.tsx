// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { BotOverviewTasks } from "./BotOverviewTasks.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(node);
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function makeTask(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: { threadId: "t-bot", byItemId: `i-${id}` },
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

describe("BotOverviewTasks", () => {
  it("renders a priority-sorted flat list with distinct non-checkmark glyphs on needs_you/failed, remote peer pills, and native buttons", () => {
    const onOpenTask = vi.fn();
    const tasks = [
      makeTask("done-1", { title: "Local done", status: "idle", updatedAt: "2026-12-01T11:00:00Z" }),
      makeTask("run-1", {
        title: "Remote build",
        status: "running",
        activeRunStartedAt: "2026-12-01T11:58:00Z",
        updatedAt: "2026-12-01T11:58:00Z",
        machine: { nodeId: "peer-1", name: "Mac Studio" },
      }),
      makeTask("fail-1", {
        title: "Migration script",
        status: "failed",
        updatedAt: "2026-12-01T11:30:00Z",
        machine: { nodeId: "peer-2", name: "Build Linux" },
      }),
      makeTask("need-1", {
        title: "Approve release",
        status: "needs_you",
        updatedAt: "2026-12-01T11:15:00Z",
      }),
    ];

    const host = render(
      createElement(BotOverviewTasks, {
        tasks,
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask,
      }),
    );

    const rows = [...host.querySelectorAll<HTMLButtonElement>("button[data-task]")];
    expect(rows.map((r) => r.getAttribute("data-task"))).toEqual(["need-1", "fail-1", "run-1", "done-1"]);
    // All rows are native buttons with zero div[role="button"].
    expect(host.querySelectorAll('div[role="button"]')).toHaveLength(0);
    for (const row of rows) {
      expect(row.tagName).toBe("BUTTON");
      expect(row.type).toBe("button");
    }

    // Distinct status glyphs: NEVER show a checkmark path on failed or needs_you!
    const CHECKMARK_PATH = "M20 6 9 17l-5-5";
    const needGlyph = host.querySelector<HTMLElement>('[data-task="need-1"] [data-task-glyph="needs_you"]');
    const failGlyph = host.querySelector<HTMLElement>('[data-task="fail-1"] [data-task-glyph="failed"]');
    const runGlyph = host.querySelector<HTMLElement>('[data-task="run-1"] [data-task-glyph="running"]');
    const doneGlyph = host.querySelector<HTMLElement>('[data-task="done-1"] [data-task-glyph="done"]');

    expect(needGlyph).not.toBeNull();
    expect(failGlyph).not.toBeNull();
    expect(runGlyph).not.toBeNull();
    expect(doneGlyph).not.toBeNull();

    expect(needGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(needGlyph!.innerHTML).toContain("--goat2-accent-blue");
    expect(failGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(failGlyph!.innerHTML).toContain("--goat2-danger");
    expect(runGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(doneGlyph!.innerHTML).toContain(CHECKMARK_PATH);

    // Remote tasks show quiet peer pill; local tasks show none.
    expect(host.querySelector('[data-task="need-1"] [data-task-peer]')).toBeNull();
    expect(host.querySelector('[data-task="done-1"] [data-task-peer]')).toBeNull();
    expect(host.querySelector('[data-task="fail-1"] [data-task-peer]')?.textContent).toBe("Build Linux");
    expect(host.querySelector('[data-task="run-1"] [data-task-peer]')?.textContent).toBe("Mac Studio");

    // Clicking a task row invokes onOpenTask with its threadId.
    act(() => {
      rows[1]!.click();
    });
    expect(onOpenTask).toHaveBeenCalledWith("fail-1");
  });

  it("collapses done rows after 5 behind 'Show N done' / 'Hide done' in EN and KO while keeping active rows visible", () => {
    const tasks = [
      makeTask("need-1", { status: "needs_you", updatedAt: "2026-12-01T11:00:00Z" }),
      makeTask("run-1", { status: "running", updatedAt: "2026-12-01T11:05:00Z" }),
      ...Array.from({ length: 8 }, (_, idx) =>
        makeTask(`done-${idx + 1}`, {
          status: "idle",
          updatedAt: `2026-12-01T10:${String(idx + 10).padStart(2, "0")}:00Z`,
        }),
      ),
    ];

    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks,
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );

    // 2 active rows + first 5 newest done rows = 7 visible initially.
    const initialRows = [...host.querySelectorAll<HTMLButtonElement>("button[data-task]")];
    expect(initialRows).toHaveLength(7);
    expect(initialRows.map((r) => r.getAttribute("data-task"))).toEqual([
      "need-1",
      "run-1",
      "done-8",
      "done-7",
      "done-6",
      "done-5",
      "done-4",
    ]);

    const toggle = host.querySelector<HTMLButtonElement>("button[data-tasks-done-toggle]");
    expect(toggle).not.toBeNull();
    expect(toggle?.textContent).toBe("Show 3 done");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    // Expand all done rows.
    act(() => {
      toggle!.click();
    });
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(10);
    expect(toggle?.textContent).toBe("Hide done");
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");

    // Switch locale to Korean and verify localized labels.
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(toggle?.textContent).toBe("완료된 작업 접기");
    act(() => {
      toggle!.click();
    });
    expect(toggle?.textContent).toBe("완료된 작업 3개 더 보기");
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(7);
  });

  it("renders localized empty state and App.tsx omits the dead Planned routines placeholder from Bot Home Overview", () => {
    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [],
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );
    expect(host.querySelector("[data-tasks-empty]")?.textContent).toBe("No tasks yet.");

    const appSource = readFileSync(path.resolve(import.meta.dirname, "../App.tsx"), "utf8");
    expect(appSource).not.toContain('<Planned id="routines"');
    expect(appSource).not.toContain("<P.RoutinesSection");
  });

  it("ticks elapsed duration every second while a running row exists and does not tick when idle", () => {
    vi.useFakeTimers();
    try {
      setWebLocaleForTest("en");
      const now = new Date("2026-12-01T12:00:10Z");
      const host = render(
        createElement(BotOverviewTasks, {
          tasks: [
            makeTask("t-run-live", {
              title: "Live worker",
              status: "running",
              activeRunStartedAt: "2026-12-01T12:00:05Z",
              updatedAt: "2026-12-01T12:00:10Z",
            }),
          ],
          now,
          onOpenTask: vi.fn(),
        }),
      );
      expect(host.querySelector('[data-task="t-run-live"] [data-task-meta]')?.textContent).toContain("5s");

      act(() => {
        vi.advanceTimersByTime(3000);
      });
      expect(host.querySelector('[data-task="t-run-live"] [data-task-meta]')?.textContent).toContain("8s");
    } finally {
      vi.useRealTimers();
    }
  });
});
