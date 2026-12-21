// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryPendingL1Approval, MemoryStatusSnapshot } from "@goat2/contracts-rs";
import type { MemoryStatusFeed } from "../../host/memory.ts";

const host = vi.hoisted(() => {
  const state = {
    watchers: [] as Array<(feed: MemoryStatusFeed) => void>,
    pending: vi.fn(),
    // One client for the page's lifetime, as HostProvider gives.
    context: null as unknown,
  };
  state.context = {
    client: {
      watchMemoryStatus: (cb: (feed: MemoryStatusFeed) => void) => {
        state.watchers.push(cb);
        return () => {
          state.watchers = state.watchers.filter((w) => w !== cb);
        };
      },
    },
    rawTransport: null,
    transport: null,
  };
  return state;
});

vi.mock("../../host/HostProvider.tsx", () => ({
  useHostContext: () => host.context,
}));
vi.mock("../../host/memoryReview.ts", () => ({
  memoryDreamPending: host.pending,
  memoryDreamResolve: vi.fn(),
}));
vi.mock("../../i18n/index.ts", async (importActual) => ({
  ...(await importActual<typeof import("../../i18n/index.ts")>()),
  useWebT: () => (key: string) => key,
}));

import { pendingApprovalsKey, useMemoryDreamReview } from "./useMemoryDreamReview.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function approval(runId: string, path = "MEMORY.md"): MemoryPendingL1Approval {
  return { runId, at: "2026-12-21T10:00:00Z", baseSha256: "b", proposedContent: "p", unifiedDiff: "d", path };
}

function frame(approvals: MemoryPendingL1Approval[], stage: string | null = "consolidate"): MemoryStatusFeed {
  return {
    state: "ready",
    status: { dreamStage: stage, pendingL1Approvals: approvals } as unknown as MemoryStatusSnapshot,
    message: null,
  };
}

async function emit(feed: MemoryStatusFeed) {
  await act(async () => {
    for (const watcher of host.watchers) watcher(feed);
    await Promise.resolve();
  });
}

describe("useMemoryDreamReview status-driven reloads", () => {
  afterEach(() => {
    act(() => root?.unmount());
    container?.remove();
    root = null;
    container = null;
    host.watchers = [];
    host.pending.mockReset();
  });

  it("reloads the proposal only when the announced proposals change, not on every Dreaming tick", async () => {
    host.pending.mockResolvedValue({ ok: true, value: null });
    function Probe() {
      useMemoryDreamReview();
      return null;
    }
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => root!.render(createElement(Probe)));

    await emit(frame([], "collect"));
    expect(host.pending).toHaveBeenCalledTimes(1);
    for (const stage of ["collect", "consolidate", "consolidate", "gate", "commit", null]) {
      await emit(frame([], stage));
    }
    expect(host.pending).toHaveBeenCalledTimes(1);

    // A proposal appears: load it at once.
    await emit(frame([approval("dream-a")]));
    expect(host.pending).toHaveBeenCalledTimes(2);
    await emit(frame([approval("dream-a")], null));
    expect(host.pending).toHaveBeenCalledTimes(2);

    // It settles (approved elsewhere): reload again.
    await emit(frame([]));
    expect(host.pending).toHaveBeenCalledTimes(3);

    // A reconnect reloads even with the same proposals.
    await emit({ state: "disconnected", status: null, message: null });
    await emit(frame([]));
    expect(host.pending).toHaveBeenCalledTimes(4);

    // A finished run reloads too (hosts that do not announce proposals in their status).
    const finished = frame([], null);
    await emit({ ...finished, status: { ...finished.status, dreamLastRunAt: "2026-12-21T10:05:00Z" } as MemoryStatusSnapshot });
    expect(host.pending).toHaveBeenCalledTimes(5);
  });

  it("retries on the next frame after a failed load", async () => {
    host.pending.mockResolvedValueOnce({ ok: false, message: "offline" }).mockResolvedValue({ ok: true, value: null });
    function Probe() {
      useMemoryDreamReview();
      return null;
    }
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => root!.render(createElement(Probe)));
    await emit(frame([]));
    await emit(frame([]));
    expect(host.pending).toHaveBeenCalledTimes(2);
    await emit(frame([]));
    expect(host.pending).toHaveBeenCalledTimes(2);
  });

  it("keys proposals by file and run id", () => {
    expect(pendingApprovalsKey(null)).toBe("");
    expect(pendingApprovalsKey(frame([approval("r1"), approval("r2", "USER.md")]).status)).toBe("MEMORY.md@r1|USER.md@r2");
    expect(pendingApprovalsKey({ dreamLastRunAt: "t1" } as unknown as MemoryStatusSnapshot)).toBe("#t1");
  });
});
