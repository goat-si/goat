// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryHistoryRun, MemoryRevertResult } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { MemoryHistoryTab, type MemoryHistoryFilter } from "./MemoryHistoryTab.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

/** A December 2026 wall-clock time on this machine, so day labels hold in every time zone (day 0 is Nov 30). */
const localIso = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute).toISOString();
const NOW_MS = Date.parse(localIso(2, 12));
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

function render(element: ReactElement): {
  readonly container: HTMLDivElement;
  readonly root: Root;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(element);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function makeSampleRuns(): readonly MemoryHistoryRun[] {
  return [
    {
      runId: "run-dream-1",
      kind: "dreaming",
      at: localIso(2, 4),
      actor: "dreamer",
      deviceId: "home-mac",
      summary: "Nightly consolidation",
      revertible: true,
      files: [
        {
          pageId: "01JE9X",
          path: "projects/goat2.md",
          beforeRevision: "rev-1",
          afterRevision: "rev-2",
          unifiedDiff: [
            "--- a/projects/goat2.md",
            "+++ b/projects/goat2.md",
            "@@ -1,6 +1,6 @@",
            "-updated: 2026-12-01T08:00:00Z",
            "+updated: 2026-12-02T04:00:00Z",
            " ## Current",
            "-Uses SQLite storage for memory.",
            "+Uses folder-first Markdown storage for memory.",
          ].join("\n"),
          factsAdded: 3,
          factsMovedToHistory: 1,
          factsRemoved: 0,
        },
      ],
    },
    {
      runId: "run-extract-1",
      kind: "extraction",
      at: localIso(2, 9, 15),
      actor: "extractor",
      deviceId: "home-mac",
      summary: "Appended 4 notes from 2 conversations",
      revertible: true,
      files: [],
    },
    {
      runId: "run-edit-1",
      kind: "edit",
      at: localIso(1, 18, 30),
      actor: "user",
      deviceId: "laptop-mac",
      summary: "Updated USER.md preferences",
      revertible: true,
      files: [],
    },
    {
      runId: "run-remove-1",
      kind: "remove",
      at: localIso(1, 16, 10),
      actor: "user",
      deviceId: "laptop-mac",
      summary: "Removed sites/old-portal.md",
      revertible: true,
      revertedBy: "run-revert-1",
      files: [],
    },
    {
      runId: "run-revert-1",
      kind: "revert",
      at: localIso(0, 10),
      actor: "user",
      deviceId: "home-mac",
      summary: "Reverted remove run",
      revertible: false,
      files: [],
    },
  ];
}

describe("MemoryHistoryTab", () => {
  it.each([
    ["Asia/Seoul", "Today · Dec 2, 2026", "2026-12-02", "12:30 AM"],
    ["America/New_York", "Yesterday · Dec 1, 2026", "2026-12-01", "10:30 AM"],
  ])("shows the local day and the local clock time together in %s", (zone, label, dayKey, clock) => {
    vi.stubEnv("TZ", zone);
    setWebLocaleForTest("en");
    const run = { ...makeSampleRuns()[1]!, at: "2026-12-01T15:30:00.000Z" };
    const { container } = render(
      <MemoryHistoryTab
        runs={[run]}
        loading={false}
        unavailable={false}
        error={null}
        filter="all"
        revertingRunId={null}
        lastRevertResult={null}
        nowMs={Date.parse("2026-12-02T14:00:00.000Z")}
        onFilterChange={vi.fn()}
        onRevertRun={vi.fn()}
      />,
    );
    const day = container.querySelector(`[data-memory-history-day="${dayKey}"]`);
    expect(day?.querySelector("h3")?.textContent).toBe(label);
    expect(day?.querySelector("[data-memory-run-time]")?.textContent?.replace(/\s/gu, " ")).toBe(clock);
    expect(container.textContent).not.toContain("UTC");
  });

  it("groups runs by day, leads with human summary, and filters all kinds including edits+removes", () => {
    setWebLocaleForTest("en");
    const runs = makeSampleRuns();
    const onFilterChange = vi.fn();
    const onRevertRun = vi.fn();

    const { container, root } = render(
      <MemoryHistoryTab
        runs={runs}
        loading={false}
        unavailable={false}
        error={null}
        filter="all"
        revertingRunId={null}
        lastRevertResult={null}
        nowMs={NOW_MS}
        onFilterChange={onFilterChange}
        onRevertRun={onRevertRun}
      />,
    );

    const text = container.textContent ?? "";
    expect(text).toContain("Today · Dec 2, 2026");
    expect(text).toContain("Yesterday · Dec 1, 2026");
    expect(text).toContain("Nov 30, 2026");
    expect(text).toContain("+3 facts added, 1 moved to History, 0 removed");
    expect(text).toContain("1 file");
    expect(text).toContain("Reverted");
    expect(containsForbiddenJargon(text)).toBe(false);
    expect(text.includes("\u2014")).toBe(false);

    // Filter chip press states and callback
    const allChip = container.querySelector<HTMLButtonElement>('[data-memory-history-filter="all"]');
    const editChip = container.querySelector<HTMLButtonElement>('[data-memory-history-filter="edit"]');
    expect(allChip?.getAttribute("aria-pressed")).toBe("true");
    expect(editChip?.getAttribute("aria-pressed")).toBe("false");

    act(() => {
      editChip?.click();
    });
    expect(onFilterChange).toHaveBeenCalledWith("edit");

    // Re-render with "edit" filter: includes both kind="edit" and kind="remove"
    const reRenderFilter = (nextFilter: MemoryHistoryFilter) => {
      act(() => {
        root.render(
          <MemoryHistoryTab
            runs={runs}
            loading={false}
            unavailable={false}
            error={null}
            filter={nextFilter}
            revertingRunId={null}
            lastRevertResult={null}
            nowMs={NOW_MS}
            onFilterChange={onFilterChange}
            onRevertRun={onRevertRun}
          />,
        );
      });
    };

    reRenderFilter("edit");
    const visibleEditRuns = Array.from(
      container.querySelectorAll<HTMLElement>("[data-memory-history-run]"),
    ).map((el) => el.getAttribute("data-memory-history-run"));
    expect(visibleEditRuns).toEqual(["run-edit-1", "run-remove-1"]);

    reRenderFilter("dreaming");
    expect(
      Array.from(container.querySelectorAll<HTMLElement>("[data-memory-history-run]")).map((el) =>
        el.getAttribute("data-memory-history-run"),
      ),
    ).toEqual(["run-dream-1"]);

    reRenderFilter("extraction");
    expect(
      Array.from(container.querySelectorAll<HTMLElement>("[data-memory-history-run]")).map((el) =>
        el.getAttribute("data-memory-history-run"),
      ),
    ).toEqual(["run-extract-1"]);

    reRenderFilter("revert");
    expect(
      Array.from(container.querySelectorAll<HTMLElement>("[data-memory-history-run]")).map((el) =>
        el.getAttribute("data-memory-history-run"),
      ),
    ).toEqual(["run-revert-1"]);
  });

  it("expands word-level diff, hides noisy updated: frontmatter by default with toggle, and renders accessible +/- gutters", () => {
    setWebLocaleForTest("en");
    const runs = makeSampleRuns();
    const { container } = render(
      <MemoryHistoryTab
        runs={runs}
        loading={false}
        unavailable={false}
        error={null}
        filter="dreaming"
        revertingRunId={null}
        lastRevertResult={null}
        nowMs={NOW_MS}
        onFilterChange={vi.fn()}
        onRevertRun={vi.fn()}
      />,
    );

    const toggleBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-diff-toggle="run-dream-1"]',
    );
    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-memory-run-diff-panel="run-dream-1"]')).toBeNull();

    act(() => {
      toggleBtn?.click();
    });

    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("true");
    const panel = container.querySelector<HTMLElement>('[data-memory-run-diff-panel="run-dream-1"]');
    expect(panel).not.toBeNull();
    expect(panel?.textContent).toContain("projects/goat2.md");

    // Noisy updated: frontmatter lines hidden by default
    expect(panel?.textContent).not.toContain("updated: 2026-12-01");
    expect(panel?.textContent).toContain("Hiding 2 timestamp metadata lines");

    // Word-level changed spans & accessible +/- gutters (via screen-reader text + aria-hidden symbol)
    expect(panel?.querySelector('[data-memory-diff-gutter="+"] .memory-sr-only')?.textContent).toBe(
      "Added line",
    );
    expect(panel?.querySelector('[data-memory-diff-gutter="-"] .memory-sr-only')?.textContent).toBe(
      "Removed line",
    );
    expect(panel?.querySelectorAll('[data-memory-diff-word-changed="add"]').length).toBeGreaterThan(0);
    expect(panel?.querySelectorAll('[data-memory-diff-word-changed="remove"]').length).toBeGreaterThan(0);

    // Show metadata toggle reveals updated: lines
    const metaToggle = panel?.querySelector<HTMLButtonElement>(
      '[data-memory-diff-meta-toggle="run-dream-1:projects/goat2.md"]',
    );
    expect(metaToggle?.textContent).toBe("Show metadata");
    act(() => {
      metaToggle?.click();
    });
    expect(metaToggle?.textContent).toBe("Hide metadata");
    expect(panel?.textContent).toContain("updated: 2026-12-02T04:00:00Z");
  });

  it("requires 2-step inline confirmation before calling onRevertRun and renders undoable revert notice", () => {
    setWebLocaleForTest("en");
    const runs = makeSampleRuns();
    const onRevertRun = vi.fn();
    const onDismiss = vi.fn();
    const revertResult: MemoryRevertResult = {
      revertRunId: "run-revert-2",
      targetRunId: "run-dream-1",
      restoredFiles: ["projects/goat2.md", "USER.md"],
      skippedTombstoned: 1,
      mergedWithLaterEdits: ["USER.md"],
    };

    const { container } = render(
      <MemoryHistoryTab
        runs={runs}
        loading={false}
        unavailable={false}
        error={null}
        filter="all"
        revertingRunId={null}
        lastRevertResult={revertResult}
        nowMs={NOW_MS}
        onFilterChange={vi.fn()}
        onRevertRun={onRevertRun}
        onDismissRevertNotice={onDismiss}
      />,
    );

    // Already reverted run has no Revert button
    expect(container.querySelector('[data-memory-run-revert="run-remove-1"]')).toBeNull();

    // 2-step inline confirmation on revertible run
    const revertBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-revert="run-dream-1"]',
    );
    expect(revertBtn).not.toBeNull();
    act(() => {
      revertBtn?.click();
    });
    expect(onRevertRun).not.toHaveBeenCalled();

    const confirmBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-revert-confirm="run-dream-1"]',
    );
    expect(confirmBtn?.textContent).toContain("Confirm revert");
    act(() => {
      confirmBtn?.click();
    });
    expect(onRevertRun).toHaveBeenCalledWith("run-dream-1");

    // Undoable revert feedback notice
    const notice = container.querySelector<HTMLElement>("[data-memory-revert-notice]");
    expect(notice?.textContent).toContain("Reverted 2 file(s).");
    expect(notice?.textContent).toContain("1 permanently forgotten item(s) stayed removed.");
    expect(notice?.textContent).toContain("Preserved later edits in: USER.md");
    expect(containsForbiddenJargon(notice?.textContent ?? "")).toBe(false);
    expect((notice?.textContent ?? "").includes("\u2014")).toBe(false);

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-revert-notice-dismiss]")?.click();
    });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("renders calm unavailable, loading skeleton, and empty states without jargon or em-dashes", () => {
    setWebLocaleForTest("en");
    const { container, root } = render(
      <MemoryHistoryTab
        runs={[]}
        loading={false}
        unavailable={true}
        error={null}
        filter="all"
        revertingRunId={null}
        lastRevertResult={null}
        nowMs={NOW_MS}
        onFilterChange={vi.fn()}
        onRevertRun={vi.fn()}
      />,
    );

    expect(container.querySelector("[data-memory-history-unavailable]")?.textContent).toContain(
      "Run history couldn't be loaded from this host. If it runs an older GOAT, update it to see run history.",
    );
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect((container.textContent ?? "").includes("\u2014")).toBe(false);

    act(() => {
      root.render(
        <MemoryHistoryTab
          runs={[]}
          loading={true}
          unavailable={false}
          error={null}
          filter="all"
          revertingRunId={null}
          lastRevertResult={null}
          nowMs={NOW_MS}
          onFilterChange={vi.fn()}
          onRevertRun={vi.fn()}
        />,
      );
    });
    expect(container.querySelector("[data-memory-history-loading]")).not.toBeNull();

    act(() => {
      root.render(
        <MemoryHistoryTab
          runs={[]}
          loading={false}
          unavailable={false}
          error={null}
          filter="all"
          revertingRunId={null}
          lastRevertResult={null}
          nowMs={NOW_MS}
          onFilterChange={vi.fn()}
          onRevertRun={vi.fn()}
        />,
      );
    });
    expect(container.querySelector("[data-memory-history-empty]")?.textContent).toContain(
      "No history runs recorded yet.",
    );
  });
});
