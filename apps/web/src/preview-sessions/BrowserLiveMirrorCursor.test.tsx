// @vitest-environment jsdom
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { deriveThreadComputerUseStatus } from "../cua/ThreadComputerUseStrip.tsx";
import {
  applyAgentCursorFrame,
  isDesktopAppCursorTargetId,
  resetAgentCursorStoreForTests,
  selectBrowserCardAgentCursor,
  selectDeviceAgentCursor,
  useAgentCursorStore,
} from "../browser/agentCursorStore.ts";
import {
  formatCursorModelLabel,
  resolveActiveCursorModel,
} from "../browser/agentCursorActionLabel.ts";
import { resetAgentCursorSettingsForTests } from "../browser/agentCursorSettings.ts";
import { hasActiveDesktopControl } from "./useComputerUseSessions.ts";
import {
  BrowserLiveMirrorCursor,
  PhoneLiveMirrorCursor,
  resolveContainedImageBox,
} from "./BrowserLiveMirrorCursor.tsx";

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

const cleanups: Array<() => void> = [];

beforeEach(() => {
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
});

afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
  vi.restoreAllMocks();
});

describe("resolveContainedImageBox", () => {
  it("computes exact letterboxed rect for wide and tall frames inside object-contain stage", () => {
    const pillarboxed = resolveContainedImageBox({ width: 1000, height: 500 }, 500, 500);
    expect(pillarboxed).toEqual({ x: 250, y: 0, width: 500, height: 500 });

    const letterboxed = resolveContainedImageBox({ width: 500, height: 500 }, 1000, 500);
    expect(letterboxed).toEqual({ x: 0, y: 125, width: 500, height: 250 });
  });
});

describe("phone target-id isolation across web desktop CUA consumers", () => {
  it("excludes phone:* and device:* targets from desktop app cursor, active desktop control, and CUA strip", () => {
    expect(isDesktopAppCursorTargetId("phone:sim-1")).toBe(false);
    expect(isDesktopAppCursorTargetId("device:ios-1")).toBe(false);
    expect(isDesktopAppCursorTargetId("window:42")).toBe(true);

    const status = deriveThreadComputerUseStatus({
      emergencyStopped: false,
      cursorPhase: "acting",
      cursorTargetId: "phone:sim-1",
    });
    expect(status.status).toBeNull();

    const active = hasActiveDesktopControl(
      {
        cards: {
          "t-1": {
            id: "t-1",
            activeRunId: "run-1",
            archivedAt: null,
            fenced: false,
            machine: null,
          } as never,
        },
        threads: {},
      } as never,
      [
        {
          threadId: "t-1",
          runId: "run-1",
          targetId: "phone:sim-1",
          phase: "acting",
          needsYou: false,
        },
      ],
    );
    expect(active).toBe(false);
  });
});

describe("formatCursorModelLabel and resolveActiveCursorModel", () => {
  it("strips provider prefixes, truncates long names, and prefers run.accepted -> run.started/input.accepted -> card", () => {
    expect(formatCursorModelLabel("anthropic/claude-opus-5-5")).toBe("claude-opus-5-5");
    expect(formatCursorModelLabel("  ")).toBeNull();

    const makeMockClient = (lines: unknown[], cardModel: string) =>
      ({
        subscribe: () => () => undefined,
        getSnapshot: () => ({
          state: {
            cards: {
              "t-1": {
                id: "t-1",
                engine: { modelSelection: { instanceId: "codex", model: cardModel } },
              },
            },
            threads: {
              "t-1": { lines },
            },
          },
        }),
      }) as unknown as HostClient;

    // 1. Confirmed run.accepted wins over thread default card model.
    const confirmedClient = makeMockClient(
      [
        {
          type: "run.accepted",
          runId: "run-1",
          actualExecution: {
            requested: { instanceId: "antigravity", model: "gemini-4-neon" },
            model: { status: "confirmed", value: "anthropic/claude-opus-5-5" },
          },
        },
      ],
      "gpt-6.1-terra",
    );
    expect(resolveActiveCursorModel(confirmedClient, "t-1", "run-1")).toBe("claude-opus-5-5");

    // 2. Pre-run.accepted falls back to run.started -> input.accepted.modelOverride.selection.model.
    const overrideClient = makeMockClient(
      [
        {
          type: "input.accepted",
          inputId: "in-1",
          modelOverride: { selection: { instanceId: "antigravity", model: "gemini-4-neon" } },
        },
        {
          type: "run.started",
          runId: "run-2",
          inputIds: ["in-1"],
        },
      ],
      "gpt-6.1-terra",
    );
    expect(resolveActiveCursorModel(overrideClient, "t-1", "run-2")).toBe("gemini-4-neon");

    // 3. Fallback to thread card modelSelection.
    const fallbackClient = makeMockClient([], "openai/gpt-6.1-terra");
    expect(resolveActiveCursorModel(fallbackClient, "t-1", "run-3")).toBe("gpt-6.1-terra");
  });
});

describe("BrowserLiveMirrorCursor", () => {
  it("selects matching browser tab cursors and renders bbox, swipe trail, and model+action badge", () => {
    const runtimeTabId = JSON.stringify(["goat2-local", "t-1", null, "tab-9"]);
    const snap: AgentCursorSnapshot = {
      identity: {
        environmentId: "goat2-local",
        runId: "run-1",
        turnId: "turn-1",
        targetId: runtimeTabId,
        generation: 1,
        sequence: 3,
      },
      phase: "acting",
      point: { fx: 0.5, fy: 0.4 },
      action: "clicking",
      targetBounds: { fx: 0.4, fy: 0.3, fw: 0.2, fh: 0.2 },
    };
    applyAgentCursorFrame("t-1", snap);

    const selected = selectBrowserCardAgentCursor(
      useAgentCursorStore.getState().byThreadId,
      "t-1",
      "tab-9",
      null,
    );
    expect(selected.snapshot?.identity.targetId).toBe(runtimeTabId);

    const host = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: 800,
      bottom: 500,
      width: 800,
      height: 500,
      toJSON: () => ({}),
    });

    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client, demo: "test" } as never}>
          <BrowserLiveMirrorCursor threadId="t-1" tabId="tab-9" fit="contain" frameWidth={1600} frameHeight={1000} />
        </HostProvider>,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      client.close();
    });

    expect(container.querySelector("[data-browser-live-mirror-cursor]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-target-bounds]")).not.toBeNull();
    const badge = container.querySelector("[data-agent-cursor-action-badge]");
    expect(badge?.textContent).toContain("Clicking");
  });

  it("strictly prioritizes exact runtimeTabId, never leaks unrelated tabs when runtimeTabId is set, and matches external-engine IDs", () => {
    const exactRuntime = JSON.stringify(["env-1", "t-1", null, "tab-9"]);
    const otherEnvSameTab = JSON.stringify(["env-2", "t-1", null, "tab-9"]);
    const unrelatedTab = JSON.stringify(["env-1", "t-1", null, "tab-other"]);
    const chromeExternal = "chrome:ext-tab-42";

    const byThreadId: Record<string, Record<string, AgentCursorSnapshot>> = {
      "t-1": {
        [exactRuntime]: {
          identity: { environmentId: "env-1", runId: "r1", turnId: "turn-1", targetId: exactRuntime, generation: 1, sequence: 1 },
          phase: "acting",
          point: { fx: 0.3, fy: 0.4 },
          action: "clicking",
        },
        [otherEnvSameTab]: {
          identity: { environmentId: "env-2", runId: "r2", turnId: "turn-1", targetId: otherEnvSameTab, generation: 5, sequence: 99 },
          phase: "acting",
          point: { fx: 0.8, fy: 0.8 },
          action: "typing",
        },
        [unrelatedTab]: {
          identity: { environmentId: "env-1", runId: "r3", turnId: "turn-1", targetId: unrelatedTab, generation: 9, sequence: 99 },
          phase: "acting",
          point: { fx: 0.1, fy: 0.1 },
          action: "scrolling",
        },
        [chromeExternal]: {
          identity: { environmentId: "env-1", runId: "r4", turnId: "turn-1", targetId: chromeExternal, generation: 2, sequence: 3 },
          phase: "acting",
          point: { fx: 0.5, fy: 0.5 },
          action: "clicking",
        },
      },
    };

    // Exact runtimeTabId wins over higher-generation loose tabId match from another env.
    expect(selectBrowserCardAgentCursor(byThreadId, "t-1", "tab-9", exactRuntime).snapshot?.identity.targetId).toBe(
      exactRuntime,
    );
    // When runtimeTabId is set without tabId and misses, do NOT fall back to an unrelated tab.
    expect(selectBrowserCardAgentCursor(byThreadId, "t-1", null, "missing-runtime-id").snapshot).toBeNull();
    // External-engine tab IDs match by exact targetId even without a browser:/tab: prefix.
    expect(selectBrowserCardAgentCursor(byThreadId, "t-1", chromeExternal, null).snapshot?.identity.targetId).toBe(
      chromeExternal,
    );
  });

  it("selects phone cursors case-insensitively by deviceId, isolates from browser/desktop targets, and renders PhoneLiveMirrorCursor with swipe trail", () => {
    const phoneSnapshot: AgentCursorSnapshot = {
      identity: {
        environmentId: "t-phone",
        runId: "r-phone",
        turnId: "turn-1",
        targetId: "phone:00008130-ABCD",
        generation: 2,
        sequence: 4,
      },
      phase: "acting",
      point: { fx: 0.5, fy: 0.25 },
      action: "swiping",
      swipeTrail: { from: { fx: 0.5, fy: 0.75 }, to: { fx: 0.5, fy: 0.25 } },
    };
    const byThreadId: Record<string, Record<string, AgentCursorSnapshot>> = {
      "t-phone": {
        "phone:00008130-ABCD": phoneSnapshot,
        "tab:browser-1": {
          identity: {
            environmentId: "t-phone",
            runId: "r-phone",
            turnId: "turn-1",
            targetId: "tab:browser-1",
            generation: 9,
            sequence: 9,
          },
          phase: "acting",
          point: { fx: 0.2, fy: 0.2 },
          action: "clicking",
        },
        "app-win-1": {
          identity: {
            environmentId: "t-phone",
            runId: "r-phone",
            turnId: "turn-1",
            targetId: "app-win-1",
            generation: 9,
            sequence: 9,
          },
          phase: "acting",
          point: { fx: 0.8, fy: 0.8 },
          action: "clicking",
        },
      },
    };

    // Case-insensitive UDID match.
    expect(selectDeviceAgentCursor(byThreadId, "t-phone", "00008130-abcd").snapshot?.identity.targetId).toBe(
      "phone:00008130-ABCD",
    );
    // Never matches another device or browser/desktop targets.
    expect(selectDeviceAgentCursor(byThreadId, "t-phone", "browser-1").snapshot).toBeNull();
    expect(selectDeviceAgentCursor(byThreadId, "t-phone", "app-win-1").snapshot).toBeNull();

    // Render PhoneLiveMirrorCursor with real swipe trail & Swiping badge.
    const host = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
    applyAgentCursorFrame("t-phone", phoneSnapshot);

    const container = document.createElement("div");
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: 390,
      bottom: 844,
      width: 390,
      height: 844,
      toJSON: () => ({}),
    });
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client, demo: "test" } as never}>
          <PhoneLiveMirrorCursor threadId="t-phone" deviceId="00008130-abcd" />
        </HostProvider>,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      client.close();
    });

    expect(container.querySelector("[data-phone-live-mirror-cursor]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-swipe-trail]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-action-badge]")?.textContent).toContain("Swiping");
  });
});
