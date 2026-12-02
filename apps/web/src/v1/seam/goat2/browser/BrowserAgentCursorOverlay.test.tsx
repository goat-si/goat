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

  it("dims to 0.18 while desktop reports human control and recovers immediately when human control ends", () => {
    const { container, rerenderController, runtimeTabId } = mountOverlay({ controller: "agent" });

    act(() => {
      applyAgentCursorFrame("t-cursor", makeSnap("moving", 1, { targetId: runtimeTabId }));
    });
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("1");

    // Human takes control (desktop holds controller="human" for 750ms after last input) -> dims to 0.18.
    rerenderController("human");
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("0.18");

    // Desktop releases controller back to none/agent after 750ms idle -> recovers without doubling hold.
    rerenderController("none");
    expect(container.querySelector<HTMLElement>("[data-agent-cursor]")?.style.opacity).toBe("1");
  });

  it("shares a single HostClient agent_cursor subscription across multiple overlays and evicts hidden cache entries", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const subscribeSpy = vi.spyOn(client, "subscribeAgentCursor");

    const first = mountOverlay({ client, tabId: "tab-1", runtimeTabId: "goat2-local:t-cursor:tab-1" });
    const second = mountOverlay({ client, tabId: "tab-2", runtimeTabId: "goat2-local:t-cursor:tab-2" });
    expect(subscribeSpy).toHaveBeenCalledTimes(1);

    await act(async () => {
      (fake as unknown as { emit: (frame: unknown) => void }).emit({
        type: "agent_cursor",
        subId: "s-1",
        threadId: "t-cursor",
        snapshot: makeSnap("moving", 1, { targetId: first.runtimeTabId }),
      });
      (fake as unknown as { emit: (frame: unknown) => void }).emit({
        type: "agent_cursor",
        subId: "s-1",
        threadId: "t-cursor",
        snapshot: makeSnap("hidden", 2, { targetId: first.runtimeTabId }),
      });
    });

    // A later subscriber must not be replayed an already-hidden cursor snapshot.
    const lateEvents: unknown[] = [];
    const unsubLate = client.subscribeAgentCursor((ev) => lateEvents.push(ev));
    unsubLate();
    expect(lateEvents).toHaveLength(0);
    expect(second.container.querySelector("[data-agent-cursor]")).toBeNull();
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

    // Window border honors windowBorder setting.
    expect(container.querySelector("[data-agent-window-border]")).not.toBeNull();
    act(() => {
      updateAgentCursorSettings({ windowBorder: false });
    });
    expect(container.querySelector("[data-agent-window-border]")).toBeNull();
  });

  it("aligns cursor canvas to BrowserSurfaceStore content offsets under responsive viewport emulation and scroll", () => {
    const { container, runtimeTabId } = mountOverlay({ controller: "agent" });

    act(() => {
      useBrowserSurfaceStore.getState().presentContent(runtimeTabId, {
        x: 120,
        y: 48,
        width: 390,
        height: 600,
        scale: 1,
        scrollLeft: 10,
        scrollTop: 20,
      });
      applyAgentCursorFrame(
        "t-cursor",
        makeSnap("moving", 1, { targetId: runtimeTabId, point: { fx: 0.5, fy: 0.5 } }),
      );
    });

    const viewport = container.querySelector<HTMLElement>("[data-browser-agent-cursor-viewport]");
    expect(viewport?.style.left).toBe("110px");
    expect(viewport?.style.top).toBe("28px");
    expect(viewport?.style.width).toBe("390px");
    expect(viewport?.style.height).toBe("600px");

    const cursor = container.querySelector<HTMLElement>("[data-agent-cursor]");
    expect(cursor?.style.transform).toBe("translate3d(195px, 300px, 0px)");
  });

  it("clears useAgentCursorStore.byThreadId and summariesByThreadId immediately on WebSocket disconnect", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());

    const { container, runtimeTabId } = mountOverlay({ client });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    await act(async () => {
      (fake as unknown as { emit: (frame: unknown) => void }).emit({
        type: "agent_cursor",
        subId: "s-1",
        threadId: "t-cursor",
        snapshot: makeSnap("moving", 1, { targetId: runtimeTabId }),
      });
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(Object.keys(useAgentCursorStore.getState().byThreadId)).toEqual(["t-cursor"]);
    expect(Object.keys(useAgentCursorStore.getState().summariesByThreadId)).toEqual(["t-cursor"]);
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();

    // Simulate WebSocket disconnect -> stale cursors must be cleared immediately.
    await act(async () => {
      fake.close();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(useAgentCursorStore.getState().byThreadId).toEqual({});
    expect(useAgentCursorStore.getState().summariesByThreadId).toEqual({});
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();
  });
});
