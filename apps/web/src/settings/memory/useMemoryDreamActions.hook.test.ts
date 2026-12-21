// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MemoryDreamReport, MemoryDreamRunOutcome, MemoryStatusSnapshot } from "@goat2/contracts-rs";
import type { MemoryStatusFeed } from "../../host/memory.ts";

const host = vi.hoisted(() => ({
  dreamNow: vi.fn(),
  cancelDream: vi.fn(),
}));

vi.mock("../../host/memory.ts", async (importActual) => ({
  ...(await importActual<typeof import("../../host/memory.ts")>()),
  memoryDreamNow: host.dreamNow,
  memoryCancelDream: host.cancelDream,
}));
vi.mock("../../i18n/index.ts", async (importActual) => ({
  ...(await importActual<typeof import("../../i18n/index.ts")>()),
  useWebT: () => (key: string, vars?: Record<string, unknown>) => (vars ? `${key} ${JSON.stringify(vars)}` : key),
}));

import { useMemoryDreamActions } from "./useMemoryDreamActions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function report(runId: string, status: MemoryDreamReport["status"], extra: Partial<MemoryDreamReport> = {}): MemoryDreamReport {
  return {
    runId, status, startedAt: "2026-12-21T10:00:00Z", finishedAt: "", threadsScanned: 0, turnsScanned: 0,
    factsExtracted: 0, factsVerified: 0, factsRejectedUnverified: 0, factsWritten: 0, duplicatesPruned: 0,
    staleEntriesDecayed: 0, deferredContradictions: 0, conflicts: [], watermarks: [], bounded: false, ...extra,
  };
}

function ready(outcomes: MemoryDreamRunOutcome[]): MemoryStatusFeed {
  return {
    state: "ready",
    status: { updatedAt: "2026-12-21T10:00:00Z", dreamRecentOutcomes: outcomes } as unknown as MemoryStatusSnapshot,
    message: null,
  };
}

function outcome(runId: string, status: MemoryDreamRunOutcome["status"], extra: Partial<MemoryDreamRunOutcome> = {}): MemoryDreamRunOutcome {
  return { runId, status, finishedAt: "2026-12-21T10:02:00Z", factsWritten: 0, ...extra };
}

function renderActions() {
  type Result = ReturnType<typeof useMemoryDreamActions>;
  let latest: Result | null = null;
  const onDreamSettled = vi.fn();
  function Probe() {
    latest = useMemoryDreamActions({
      homeClient: { command: vi.fn() },
      client: { command: vi.fn() } as never,
      transport: null,
      scopeCtx: null,
      onDreamSettled,
      onSyncStatusUpdated: vi.fn(),
      onSyncNotice: vi.fn(),
      onSyncActionError: vi.fn(),
    });
    return null;
  }
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root!.render(createElement(Probe)));
  return {
    read: () => latest!,
    onDreamSettled,
    dreamNow: async () => {
      await act(async () => {
        latest!.handleDreamNow();
        await Promise.resolve();
      });
    },
    status: (feed: MemoryStatusFeed) => act(() => latest!.observeStatus(feed)),
  };
}

describe("useMemoryDreamActions with a host that dreams in the background", () => {
  beforeEach(() => {
    host.dreamNow.mockReset();
    host.cancelDream.mockReset();
  });
  afterEach(() => {
    act(() => root?.unmount());
    container?.remove();
    root = null;
    container = null;
  });

  it("keeps Dreaming on after a running answer and settles on that run's outcome", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-a", "running") });
    const view = renderActions();
    await view.dreamNow();
    expect(view.read().dreaming).toBe(true);
    expect(view.read().dreamNotice).toBeNull();
    expect(view.read().dreamError).toBeNull();

    // Another run's outcome is not this one.
    view.status(ready([outcome("dream-old", "completed", { factsWritten: 9 })]));
    expect(view.read().dreaming).toBe(true);
    expect(view.onDreamSettled).not.toHaveBeenCalled();

    view.status(ready([outcome("dream-a", "completed", { factsWritten: 3 }), outcome("dream-old", "completed")]));
    expect(view.read().dreaming).toBe(false);
    expect(view.read().dreamNotice).toBe('settings.memory.config.dreamFinished {"count":3}');
    expect(view.onDreamSettled).toHaveBeenCalledTimes(1);

    // Later frames listing the same outcome do not settle it twice.
    view.status(ready([outcome("dream-a", "completed", { factsWritten: 3 })]));
    expect(view.onDreamSettled).toHaveBeenCalledTimes(1);
  });

  it("settles at once when the status already listed the run before the answer arrived", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-fast", "running") });
    const view = renderActions();
    view.status(ready([outcome("dream-fast", "failed", { error: "I/O error: disk full" })]));
    await view.dreamNow();
    expect(view.read().dreaming).toBe(false);
    expect(view.read().dreamError).toBe('settings.memory.dreamBar.failedNotice {"reason":"I/O error: disk full"}');
    expect(view.onDreamSettled).toHaveBeenCalledTimes(1);
  });

  it("shows a fallback completion and stays silent for a cancelled run", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-b", "running") });
    const view = renderActions();
    await view.dreamNow();
    view.status(ready([outcome("dream-b", "completed", { fallbackReason: "agentic_timeout", factsWritten: 1 })]));
    expect(view.read().dreamNotice).toContain("settings.memory.dreamBar.finishedFallback");

    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-c", "running") });
    await view.dreamNow();
    view.status(ready([outcome("dream-c", "skipped", { note: "cancelled" })]));
    expect(view.read().dreaming).toBe(false);
    expect(view.read().dreamNotice).toBeNull();
    expect(view.read().dreamError).toBeNull();
  });

  it("stops following the run when the host goes away", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-d", "running") });
    const view = renderActions();
    await view.dreamNow();
    view.status({ state: "disconnected", status: null, message: null });
    expect(view.read().dreaming).toBe(false);
    expect(view.onDreamSettled).not.toHaveBeenCalled();
  });

  it("Cancel stops following, so a later outcome does not show a notice", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-e", "running") });
    host.cancelDream.mockResolvedValue({ ok: true, value: undefined });
    const view = renderActions();
    await view.dreamNow();
    await act(async () => {
      view.read().handleCancelDream();
      await Promise.resolve();
    });
    expect(view.read().dreaming).toBe(false);
    view.status(ready([outcome("dream-e", "completed", { factsWritten: 2 })]));
    expect(view.read().dreamNotice).toBeNull();
    expect(view.onDreamSettled).not.toHaveBeenCalled();
  });

  it("still handles an older host that answers when the run is over", async () => {
    host.dreamNow.mockResolvedValue({ ok: true, value: report("dream-sync", "completed", { factsWritten: 4 }) });
    const view = renderActions();
    await view.dreamNow();
    expect(view.read().dreaming).toBe(false);
    expect(view.read().dreamNotice).toBe('settings.memory.config.dreamFinished {"count":4}');
    expect(view.onDreamSettled).toHaveBeenCalledTimes(1);
  });
});
