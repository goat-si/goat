// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryHistoryRun, MemoryRevertResult } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { MemoryHistoryTab, type MemoryHistoryFilter, type MemoryHistoryTabProps } from "./MemoryHistoryTab.tsx";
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

function renderHistory(initial: Partial<MemoryHistoryTabProps>) {
  setWebLocaleForTest("en");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const show = (next: Partial<MemoryHistoryTabProps>) => {
    const { runs = makeSampleRuns(), onFilterChange = vi.fn(), onRevertRun = vi.fn(), ...overrides } = next;
    const props: MemoryHistoryTabProps = {
      runs,
      loading: false,
      unavailable: false,
      error: null,
      filter: "all",
      revertingRunId: null,
      lastRevertResult: null,
      nowMs: NOW_MS,
      onFilterChange,
      onRevertRun,
      ...overrides,
    };
    act(() => root.render(<MemoryHistoryTab {...props} />));
  };
  show(initial);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, show };
}

function makeSampleRuns(): readonly MemoryHistoryRun[] {
  type Run = Pick<MemoryHistoryRun, "runId" | "kind" | "at" | "summary"> & Partial<MemoryHistoryRun>;
  const runWithoutDiff = (run: Run): MemoryHistoryRun => ({
    actor: "user",
    deviceId: "laptop-mac",
    revertible: true,
    files: [],
    ...run,
  });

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
    runWithoutDiff({
      runId: "run-extract-1", kind: "extraction", at: localIso(2, 9, 15),
      actor: "extractor", deviceId: "home-mac",
      summary: "Appended 4 notes from 2 conversations",
    }),
    runWithoutDiff({
      runId: "run-edit-1", kind: "edit", at: localIso(1, 18, 30),
      summary: "Updated USER.md preferences",
    }),
    runWithoutDiff({
      runId: "run-remove-1", kind: "remove", at: localIso(1, 16, 10),
      summary: "Removed sites/old-portal.md",
      revertedBy: "run-revert-1",
    }),
    runWithoutDiff({
      runId: "run-revert-1", kind: "revert", at: localIso(0, 10),
      deviceId: "home-mac", summary: "Reverted remove run", revertible: false,
    }),
  ];
}

describe("MemoryHistoryTab", () => {
  it.each([
    ["Asia/Seoul", "Today · Dec 2, 2026", "2026-12-02", "12:30 AM"],
    ["America/New_York", "Yesterday · Dec 1, 2026", "2026-12-01", "10:30 AM"],
  ])("shows the local day and the local clock time together in %s", (zone, label, dayKey, clock) => {
    vi.stubEnv("TZ", zone);
    const run = { ...makeSampleRuns()[1]!, at: "2026-12-01T15:30:00.000Z" };
    const { container } = renderHistory({ runs: [run], nowMs: Date.parse("2026-12-02T14:00:00.000Z") });
    const day = container.querySelector(`[data-memory-history-day="${dayKey}"]`);
    expect(day?.querySelector("h3")?.textContent).toBe(label);
    expect(day?.querySelector("[data-memory-run-time]")?.textContent?.replace(/\s/gu, " ")).toBe(clock);
    expect(container.textContent).not.toContain("UTC");
  });

  it("groups runs by day, leads with human summary, and filters all kinds including edits+removes", () => {
    const props = { runs: makeSampleRuns(), onFilterChange: vi.fn(), onRevertRun: vi.fn() };
    const { container, show } = renderHistory(props);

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

    act(() => editChip?.click());
    expect(props.onFilterChange).toHaveBeenCalledWith("edit");

    // Keep the same runs and callbacks across filters. Edits include removals.
    const visibleRuns = (filter: MemoryHistoryFilter) => {
      show({ ...props, filter });
      return Array.from(container.querySelectorAll("[data-memory-history-run]"), (el) =>
        el.getAttribute("data-memory-history-run"),
      );
    };
    expect(visibleRuns("edit")).toEqual(["run-edit-1", "run-remove-1"]);
    expect(visibleRuns("dreaming")).toEqual(["run-dream-1"]);
    expect(visibleRuns("extraction")).toEqual(["run-extract-1"]);
    expect(visibleRuns("revert")).toEqual(["run-revert-1"]);
  });

  it("expands word-level diff, hides noisy updated: frontmatter by default with toggle, and renders accessible +/- gutters", () => {
    const { container } = renderHistory({ filter: "dreaming" });

    const toggleBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-diff-toggle="run-dream-1"]',
    );
    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-memory-run-diff-panel="run-dream-1"]')).toBeNull();

    act(() => toggleBtn?.click());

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
    act(() => metaToggle?.click());
    expect(metaToggle?.textContent).toBe("Hide metadata");
    expect(panel?.textContent).toContain("updated: 2026-12-02T04:00:00Z");
  });

  it("requires 2-step inline confirmation before calling onRevertRun and renders undoable revert notice", () => {
    const onRevertRun = vi.fn();
    const onDismiss = vi.fn();
    const revertResult: MemoryRevertResult = {
      revertRunId: "run-revert-2",
      targetRunId: "run-dream-1",
      restoredFiles: ["projects/goat2.md", "USER.md"],
      skippedTombstoned: 1,
      mergedWithLaterEdits: ["USER.md"],
    };

    const { container } = renderHistory({
      lastRevertResult: revertResult,
      onRevertRun,
      onDismissRevertNotice: onDismiss,
    });

    // Already reverted run has no Revert button
    expect(container.querySelector('[data-memory-run-revert="run-remove-1"]')).toBeNull();

    // 2-step inline confirmation on revertible run
    const revertBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-revert="run-dream-1"]',
    );
    expect(revertBtn).not.toBeNull();
    act(() => revertBtn?.click());
    expect(onRevertRun).not.toHaveBeenCalled();

    const confirmBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-run-revert-confirm="run-dream-1"]',
    );
    expect(confirmBtn?.textContent).toContain("Confirm revert");
    act(() => confirmBtn?.click());
    expect(onRevertRun).toHaveBeenCalledWith("run-dream-1");

    // Undoable revert feedback notice
    const notice = container.querySelector<HTMLElement>("[data-memory-revert-notice]");
    expect(notice?.textContent).toContain("Reverted 2 file(s).");
    expect(notice?.textContent).toContain("1 permanently forgotten item(s) stayed removed.");
    expect(notice?.textContent).toContain("Preserved later edits in: USER.md");
    expect(containsForbiddenJargon(notice?.textContent ?? "")).toBe(false);
    expect((notice?.textContent ?? "").includes("\u2014")).toBe(false);

    act(() => container.querySelector<HTMLButtonElement>("[data-memory-revert-notice-dismiss]")?.click());
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("renders calm unavailable, loading skeleton, and empty states without jargon or em-dashes", () => {
    const { container, show } = renderHistory({ runs: [], unavailable: true });

    expect(container.querySelector("[data-memory-history-unavailable]")?.textContent).toContain(
      "Run history couldn't be loaded from this host. If it runs an older GOAT, update it to see run history.",
    );
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect((container.textContent ?? "").includes("\u2014")).toBe(false);

    show({ runs: [], loading: true });
    expect(container.querySelector("[data-memory-history-loading]")).not.toBeNull();

    show({ runs: [] });
    expect(container.querySelector("[data-memory-history-empty]")?.textContent).toContain(
      "No history runs recorded yet.",
    );
  });
});
