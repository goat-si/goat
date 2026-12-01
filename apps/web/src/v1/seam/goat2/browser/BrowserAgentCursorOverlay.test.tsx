// @vitest-environment jsdom
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client";
import { FakeHost } from "../../../../host/fakeHost";
import { demoWorld } from "../../../../host/demoWorld";
import { HostProvider } from "../../../../host/HostProvider";
import { memoryStorage } from "../../../../host/outbox";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import {
  resetAgentCursorSettingsForTests,
  updateAgentCursorSettings,
} from "./agentCursorSettings";
import {
  applyAgentCursorFrame,
  reduceCursor,
  resetAgentCursorStoreForTests,
  selectAgentCursorForTab,
  useAgentCursorStore,
} from "./agentCursorStore";
import { BrowserAgentCursorOverlay } from "./BrowserAgentCursorOverlay";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof Element.prototype.animate !== "function") {
  Element.prototype.animate = (() => ({ cancel: () => undefined })) as unknown as Element["animate"];
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const makeSnap = (
  phase: AgentCursorSnapshot["phase"],
  sequence: number,
  extra: Partial<AgentCursorSnapshot> & {
    readonly targetId?: string;
    readonly generation?: number;
    readonly runId?: string;
  } = {},
): AgentCursorSnapshot => {
  const { targetId = "tab-1", generation = 1, runId = "run-1", ...rest } = extra;
  return {
    identity: {
      environmentId: "goat2-local",
      runId,
      turnId: "turn-1",
      targetId,
      generation,
      sequence,
    },
    phase,
    point: { fx: 0.5, fy: 0.25 },
    label: "Browser Bot",
    ...rest,
  };
};

const cleanups: Array<() => void> = [];

beforeEach(() => {
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("agentCursorStore ordering and single-cursor invariant", () => {
  it("drops stale snapshots with lower sequence or lower generation and preserves coordinates on phase-only updates", () => {
    const s1 = makeSnap("moving", 2, { point: { fx: 0.4, fy: 0.6 } });
    const accepted1 = reduceCursor(undefined, s1);
    expect(accepted1).toEqual(s1);

    // Lower sequence is discarded.
    const staleSeq = makeSnap("moving", 1, { point: { fx: 0.1, fy: 0.1 } });
    expect(reduceCursor(accepted1, staleSeq)).toBe(accepted1);

    // Phase-only update without point keeps last known coordinates for the same owner.
    const { point: _omitted, ...phaseOnly } = makeSnap("acting", 3);
    const accepted2 = reduceCursor(accepted1, phaseOnly);
    expect(accepted2?.phase).toBe("acting");
    expect(accepted2?.point).toEqual({ fx: 0.4, fy: 0.6 });

    // Hidden cursor stays down until a higher generation arrives.
    const hidden = makeSnap("hidden", 4);
    const accepted3 = reduceCursor(accepted2, hidden);
    expect(accepted3?.phase).toBe("hidden");
    expect(reduceCursor(accepted3, makeSnap("moving", 5))).toBe(accepted3);

    // Higher generation takes over cleanly.
    const nextGen = makeSnap("moving", 1, { generation: 2, runId: "run-2", point: { fx: 0.8, fy: 0.2 } });
    expect(reduceCursor(accepted3, nextGen)).toEqual(nextGen);
  });

  it("selects at most one cursor for a tab surface and counts distinct active agents on the thread", () => {
    applyAgentCursorFrame("t-1", makeSnap("moving", 1, { targetId: "runtime-tab-1", runId: "run-a" }));
    applyAgentCursorFrame("t-1", makeSnap("thinking", 1, { targetId: "runtime-tab-2", runId: "run-b" }));
    const selection = selectAgentCursorForTab(
      useAgentCursorStore.getState().byThreadId,
      "t-1",
      "tab-1",
      "runtime-tab-1",
    );
    expect(selection.snapshot?.identity.targetId).toBe("runtime-tab-1");
    expect(selection.activeAgentCount).toBe(2);
  });
});

describe("BrowserAgentCursorOverlay", () => {
  function mountOverlay(props: {
    readonly threadId?: string;
    readonly tabId?: string | null;
    readonly runtimeTabId?: string;
    readonly controller?: "human" | "agent" | "none";
    readonly client?: HostClient;
  }) {
    const threadId = props.threadId ?? "t-cursor";
    const tabId = props.tabId ?? "tab-1";
    const runtimeTabId = props.runtimeTabId ?? "goat2-local:t-cursor:tab-1";
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    // Seed surface rect in browserSurfaceStore so normalized coordinates resolve even without layout engine.
    useBrowserSurfaceStore.setState((state) => ({
      byTabId: {
        ...state.byTabId,
        [runtimeTabId]: {
          rect: { x: 0, y: 0, width: 800, height: 600 },
          visible: true,
          zIndex: 30,
          content: null,
          fittedSourceContent: null,
          fitSourceContent: false,
          cornerRadius: 0,
          updatedAt: Date.now(),
          owner: null,
        },
      },
    }));

    const renderWith = (controller: "human" | "agent" | "none") => {
      const overlay = (
        <BrowserAgentCursorOverlay
          threadId={threadId}
          tabId={tabId}
          runtimeTabId={runtimeTabId}
          controller={controller}
        />
      );
      act(() => {
        root.render(
          props.client ? (
            <HostProvider value={{ client: props.client, now: () => new Date(), desktop: false, build: null }}>
              {overlay}
            </HostProvider>
          ) : (
            overlay
          ),
        );
      });
    };

    renderWith(props.controller ?? "agent");
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    return { container, rerenderController: renderWith, runtimeTabId };
  }

  it("wires live HostClient agent_cursor frames without mutating HostSnapshot state", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());

    const { container, runtimeTabId } = mountOverlay({ client });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    const stateBefore = client.getSnapshot().state;

    await act(async () => {
      (fake as unknown as { emit: (frame: unknown) => void }).emit({
        type: "agent_cursor",
        subId: "s-1",
        threadId: "t-cursor",
        snapshot: makeSnap("moving", 1, { targetId: runtimeTabId, point: { fx: 0.25, fy: 0.5 } }),
      });
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(client.getSnapshot().state).toBe(stateBefore);
    const cursors = container.querySelectorAll<HTMLElement>("[data-agent-cursor]");
    expect(cursors).toHaveLength(1);
    expect(cursors[0]?.style.transform).toBe("translate3d(200px, 300px, 0px)");
  });

  it("dims to 0.18 during human control and recovers after 750ms of idle", () => {
    vi.useFakeTimers();
    const { container, rerenderController, runtimeTabId } = mountOverlay({ controller: "agent" });

    act(() => {
      applyAgentCursorFrame("t-cursor", makeSnap("moving", 1, { targetId: runtimeTabId }));
    });
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("1");

    // Human takes control -> dims immediately to 0.18.
    rerenderController("human");
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("0.18");

    // Human releases -> stays dimmed during 750ms hold window, then recovers smoothly.
    rerenderController("agent");
    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("0.18");

    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("1");
  });

  it("honors minimal vs always name badge, needsYou #0169CC dot, and showAgentCursor setting", () => {
    const { container, runtimeTabId } = mountOverlay({ controller: "agent" });

    // Single bot, minimal mode -> badge hidden.
    act(() => {
      applyAgentCursorFrame("t-cursor", makeSnap("moving", 1, { targetId: runtimeTabId, label: "Scout" }));
    });
    expect(container.querySelector("[data-agent-cursor-label]")).toBeNull();

    // Waiting for user -> badge shown with #0169CC waiting dot.
    act(() => {
      applyAgentCursorFrame(
        "t-cursor",
        makeSnap("resting", 2, { targetId: runtimeTabId, label: "Scout", needsYou: true }),
      );
    });
    const label = container.querySelector("[data-agent-cursor-label]");
    expect(label?.textContent).toBe("Scout");
    expect(container.querySelector("[data-needs-you]")).not.toBeNull();

    // Turning off showAgentCursor hides the overlay completely.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: false });
    });
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();

    // Turning back on with nameLabel: "always" shows label even without needsYou.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: true, nameLabel: "always" });
      applyAgentCursorFrame(
        "t-cursor",
        makeSnap("moving", 3, { targetId: runtimeTabId, label: "Scout", needsYou: false }),
      );
    });
    expect(container.querySelector("[data-agent-cursor-label]")?.textContent).toBe("Scout");
    expect(container.querySelector("[data-needs-you]")).toBeNull();
  });
});
