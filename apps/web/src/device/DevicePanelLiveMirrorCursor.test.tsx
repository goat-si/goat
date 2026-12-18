// @vitest-environment jsdom
import {
  DeviceHostId,
  DeviceId,
  EnvironmentId,
  ThreadId,
  type DeviceServiceState,
} from "@goat2/contracts";
import type { AgentCursorSnapshot, MachineRef } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  resetAgentCursorSettingsForTests,
  updateAgentCursorSettings,
} from "../browser/agentCursorSettings.ts";
import {
  applyAgentCursorFrame,
  resetAgentCursorStoreForTests,
} from "../browser/agentCursorStore.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { resetDeviceStateStoreForTests } from "../state/device";
import { V1Boundary } from "../surfaces";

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

const mockEnv = vi.hoisted(() => ({
  hostClient: null as unknown,
  deviceState: null as DeviceServiceState | null,
  streamSession: null as {
    stream: {
      start: ReturnType<typeof vi.fn>;
      stop: ReturnType<typeof vi.fn>;
      setMjpegImage: ReturnType<typeof vi.fn>;
      sendTouch: ReturnType<typeof vi.fn>;
      sendKey: ReturnType<typeof vi.fn>;
      sendText: ReturnType<typeof vi.fn>;
      pressButton: ReturnType<typeof vi.fn>;
      rotate: ReturnType<typeof vi.fn>;
      setOrientation: ReturnType<typeof vi.fn>;
      controlDuo: ReturnType<typeof vi.fn>;
      setDuoPanels: ReturnType<typeof vi.fn>;
      sendRawTouch: ReturnType<typeof vi.fn>;
    };
    canvas: HTMLCanvasElement;
    setFrameListener: ReturnType<typeof vi.fn>;
    setDirectFrameSink: ReturnType<typeof vi.fn>;
    setControlRejectedListener: ReturnType<typeof vi.fn>;
    markPhoneUnavailable: ReturnType<typeof vi.fn>;
    reconnect: ReturnType<typeof vi.fn>;
    state: {
      status: "connecting" | "streaming" | "error";
      detail: string | undefined;
      hasFrame: boolean;
      screen: {
        width: number;
        height: number;
        orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right";
      } | null;
      mjpegUrl: string | null;
      mjpegGeneration: number;
      input: { connected: boolean; detail?: string };
      duoControl: { pending: boolean; requested: null; error: null };
      phoneUnavailable: boolean;
      secureScreen: boolean;
    };
  } | null,
  access: {
    httpBase: "http://127.0.0.1:49201/api/device-hub",
    wsBase: "ws://127.0.0.1:49201/api/device-hub",
    query: { hostId: "local" },
    credentials: false,
  },
}));

vi.mock("../host/HostProvider", () => ({
  useOptionalHostClient: () => mockEnv.hostClient,
}));
vi.mock("../host/hostCapabilityHook", () => ({
  useHostCapability: () => true,
}));
vi.mock("~/state/session", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/session")>();
  return { ...actual, useEnvironmentScope: () => true };
});
vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device")>();
  return {
    ...actual,
    useDeviceHubAccess: () => mockEnv.access,
    useDeviceState: () => ({
      state: mockEnv.deviceState,
      loaded: true,
      error: null,
      refresh: vi.fn(),
    }),
    useThreadDeviceProjectId: () => undefined,
  };
});
vi.mock("../components/device/DevicePhoneViewport", async () => {
  const { useLayoutEffect, useRef } = await import("react");
  return {
    preloadPhoneViewer: vi.fn(),
    DevicePhoneViewport: (props: {
      onScreenRect?: (rect: { x: number; y: number; width: number; height: number } | null) => void;
    }) => {
      const cbRef = useRef(props.onScreenRect);
      cbRef.current = props.onScreenRect;
      useLayoutEffect(() => {
        cbRef.current?.({ x: 40, y: 20, width: 220, height: 476 });
        return () => cbRef.current?.(null);
      }, []);
      return createElement("div", { "data-testid": "mock-3d-phone-viewport" });
    },
  };
});
vi.mock("../components/device/deviceStreamSession", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../components/device/deviceStreamSession")>();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    deviceStreamSessionAtom: () => Atom.make(() => mockEnv.streamSession),
  };
});
vi.mock("../components/device/useElementVisible", () => ({
  useElementVisible: () => [true, () => () => undefined] as const,
}));

const { DevicePanel } = await import("../components/device/DevicePanel.tsx");
const { DeviceStreamView } = await import("../components/device/DeviceStreamView.tsx");
const { RemoteDeviceView } = await import("./RemoteDeviceView.tsx");

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const studio: MachineRef = { nodeId: "mac-studio", name: "Mac Studio" };

function makeStreamSession(overrides: Partial<NonNullable<typeof mockEnv.streamSession>["state"]> = {}) {
  const canvas = document.createElement("canvas");
  canvas.width = 390;
  canvas.height = 844;
  return {
    stream: {
      start: vi.fn(),
      stop: vi.fn(),
      setMjpegImage: vi.fn(),
      sendTouch: vi.fn(),
      sendKey: vi.fn(),
      sendText: vi.fn(),
      pressButton: vi.fn(),
      rotate: vi.fn(),
      setOrientation: vi.fn(),
      controlDuo: vi.fn(),
      setDuoPanels: vi.fn(),
      sendRawTouch: vi.fn(),
    },
    canvas,
    setFrameListener: vi.fn(),
    setDirectFrameSink: vi.fn(),
    setControlRejectedListener: vi.fn(),
    markPhoneUnavailable: vi.fn(),
    reconnect: vi.fn(),
    state: {
      status: "streaming" as const,
      detail: undefined,
      hasFrame: true,
      screen: { width: 1170, height: 2532, orientation: "portrait" as const },
      mjpegUrl: null,
      mjpegGeneration: 0,
      input: { connected: true },
      duoControl: { pending: false, requested: null, error: null },
      phoneUnavailable: true,
      secureScreen: false,
      ...overrides,
    },
  };
}

function phoneSnap(
  deviceId: string,
  seq: number,
  extra: Partial<AgentCursorSnapshot> = {},
  includeTrail = true,
): AgentCursorSnapshot {
  return {
    identity: {
      environmentId: "goat2-local",
      runId: "run-phone-1",
      turnId: "turn-1",
      targetId: `phone:${deviceId}`,
      generation: 1,
      sequence: seq,
    },
    phase: "acting",
    point: { fx: 0.5, fy: 0.35 },
    action: "swiping",
    ...(includeTrail
      ? { swipeTrail: { from: { fx: 0.5, fy: 0.75 }, to: { fx: 0.5, fy: 0.35 } } }
      : {}),
    ...extra,
  };
}

const cleanups: Array<() => void> = [];

beforeEach(() => {
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
  resetDeviceStateStoreForTests();
  mockEnv.hostClient = null;
  mockEnv.deviceState = null;
  mockEnv.streamSession = null;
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
});

afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
  resetDeviceStateStoreForTests();
  vi.restoreAllMocks();
});

async function flushMicrotasks() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

describe("Device panel live mirror cursor (DevicePanel -> DeviceStreamView & RemoteDeviceView)", () => {
  it("threads threadId + deviceId through DevicePanel -> DeviceWorkspace -> DeviceStreamView and renders simulator & physical phone cursor + swipe trail", async () => {
    const threadId = ThreadId.make("thr-device-panel");
    const udid = "00008130-ABCD";
    mockEnv.streamSession = makeStreamSession({ phoneUnavailable: true });
    mockEnv.deviceState = {
      hosts: [
        {
          id: HOST_ID,
          kind: "local",
          label: "Local",
          platforms: [{ platform: "ios", available: true }],
          hubInstalled: true,
          agentDeviceInstalled: false,
        },
      ],
      hostStatus: "ready",
      hostStatuses: { [HOST_ID]: { status: "ready" } },
      devices: [
        {
          hostId: HOST_ID,
          id: DeviceId.make(udid.toLowerCase()),
          platform: "ios",
          name: "Jun iPhone",
          version: "18.4",
          booted: true,
          physical: true,
        },
      ],
      sessions: [
        {
          threadId,
          hostId: HOST_ID,
          deviceId: DeviceId.make(udid.toLowerCase()),
          platform: "ios",
          openedAt: "2026-01-01T00:00:00Z",
        },
      ],
      onboardingCompleted: true,
      agentAccessEnabled: true,
      hubBasePath: "/api/device-hub",
      revision: 1,
    };

    // Host emits uppercase UDID while device list stores lowercase UDID.
    applyAgentCursorFrame(threadId, phoneSnap(udid, 2));

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    await act(async () => {
      root.render(
        createElement(
          V1Boundary,
          null,
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(DevicePanel, {
              mode: "embedded",
              threadRef: scopeThreadRef(ENV_ID, threadId),
              surface: {
                id: "device:1",
                kind: "device",
                target: {
                  hostId: HOST_ID,
                  deviceId: DeviceId.make(udid.toLowerCase()),
                  platform: "ios",
                  name: "Jun iPhone",
                },
              },
              visible: true,
              onDismissSetup: () => {},
            }),
          ),
        ),
      );
    });

    const overlay = container.querySelector<HTMLElement>("[data-phone-live-mirror-cursor]");
    expect(overlay).not.toBeNull();
    expect(overlay?.className).toContain("pointer-events-none");
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-swipe-trail]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-action-badge]")?.textContent).toContain("Swiping");

    // Interactive touch on [data-device-screen] still forwards while cursor overlay is mounted.
    const screen = container.querySelector<HTMLElement>("[data-device-screen]");
    expect(screen).not.toBeNull();
    if (screen && typeof screen.setPointerCapture !== "function") {
      screen.setPointerCapture = () => undefined;
    }
    act(() => {
      screen!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerId: 1, clientX: 195, clientY: 422 }));
      screen!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerId: 1, clientX: 195, clientY: 422 }));
    });
    expect(mockEnv.streamSession.stream.sendTouch).toHaveBeenCalledWith("begin", 0.5, 0.5);
    expect(mockEnv.streamSession.stream.sendTouch).toHaveBeenCalledWith("end", 0.5, 0.5);
  });

  it("enforces strict (threadId, deviceId) isolation, honors showAgentCursor: false, and fails closed on secureScreen", async () => {
    mockEnv.streamSession = makeStreamSession({ phoneUnavailable: true });
    // Seed cursors on another thread and another device, plus browser/desktop targets on the same thread.
    applyAgentCursorFrame("thr-other", phoneSnap("sim-1", 10));
    applyAgentCursorFrame("thr-active", phoneSnap("sim-other", 11));
    applyAgentCursorFrame("thr-active", {
      identity: {
        environmentId: "goat2-local",
        runId: "r-browser",
        turnId: "turn-1",
        targetId: "tab:sim-1",
        generation: 9,
        sequence: 9,
      },
      phase: "acting",
      point: { fx: 0.4, fy: 0.4 },
      action: "clicking",
    });

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const renderView = (secure = false) => {
      mockEnv.streamSession = makeStreamSession({ phoneUnavailable: true, secureScreen: secure });
      return act(async () => {
        root.render(
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(DeviceStreamView, {
              environmentId: ENV_ID,
              platform: "ios",
              deviceId: "sim-1",
              deviceName: "iPhone 17",
              hostId: HOST_ID,
              threadId: "thr-active",
              visible: true,
              allowPhoneView: false,
            }),
          ),
        );
      });
    };

    await renderView(false);
    // No bleed from other thread, other device, or browser tab.
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();

    // Matching (threadId, deviceId) renders cursor immediately.
    act(() => {
      applyAgentCursorFrame("thr-active", phoneSnap("sim-1", 12, { action: "clicking" }, false));
    });
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-action-badge]")?.textContent).toContain("Clicking");

    // showAgentCursor: false hides the entire overlay cleanly.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: false });
    });
    expect(container.querySelector("[data-phone-live-mirror-cursor]")).toBeNull();
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();

    // Re-enabling restores cursor; secureScreen: true hides fail-closed.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: true });
    });
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();

    await renderView(true);
    expect(container.querySelector("[data-phone-live-mirror-cursor]")).toBeNull();
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();
  });

  it("renders PhoneLiveMirrorCursor in RemoteDeviceView scoped to threadKey(threadId, machine) and keeps clicks/taps passing through", async () => {
    const command = vi.fn(async (body: { request: { kind: string } }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [
                {
                  id: "remote-ios-1",
                  hostId: "local",
                  name: "Remote iPhone",
                  platform: "ios",
                  physical: true,
                  booted: true,
                  version: "18.4",
                },
              ],
              sessions: [{ threadId: "thr_remote", hostId: "local", deviceId: "remote-ios-1", platform: "ios" }],
            },
          },
        };
      }
      if (body.request.kind === "phoneFrame") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              secureScreen: false,
              frame: { mimeType: "image/jpeg", width: 390, height: 844, dataBase64: "/9j/4AAQ" },
            },
          },
        };
      }
      return { ok: true, value: { deviceSettings: { accepted: true } } };
    });
    mockEnv.hostClient = { command };

    const scopedKey = threadKey("thr_remote", studio);
    // Another thread's cursor must not appear.
    applyAgentCursorFrame(threadKey("thr_other", studio), phoneSnap("remote-ios-1", 1));
    applyAgentCursorFrame(scopedKey, phoneSnap("remote-ios-2", 1));

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_remote", visible: true }));
    });
    await flushMicrotasks();

    expect(container.querySelector("[data-remote-device-screen]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();

    // Emit matching remote thread + device cursor frame.
    act(() => {
      applyAgentCursorFrame(scopedKey, phoneSnap("remote-ios-1", 5));
    });
    const overlay = container.querySelector<HTMLElement>("[data-remote-device-screen] [data-phone-live-mirror-cursor]");
    expect(overlay).not.toBeNull();
    expect(overlay?.className).toContain("pointer-events-none");
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();
    expect(container.querySelector("[data-agent-cursor-swipe-trail]")).not.toBeNull();

    // showAgentCursor: false hides remote cursor cleanly.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: false });
    });
    expect(container.querySelector("[data-agent-cursor]")).toBeNull();
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: true });
    });
    expect(container.querySelector("[data-agent-cursor]")).not.toBeNull();

    // Taps still relay over Pen 2 with cursor active.
    const screen = container.querySelector<HTMLElement>("[data-remote-device-screen]")!;
    act(() => {
      screen.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: 195, clientY: 422 }));
      screen.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: 195, clientY: 422 }));
    });
    await flushMicrotasks();
    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        request: expect.objectContaining({ kind: "phoneInput", deviceId: "remote-ios-1", input: { type: "tap", x: 5000, y: 5000 } }),
      }),
    );

    // Hiding the remote Device tab unmounts the cursor immediately with zero transient.
    act(() => {
      root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_remote", visible: false }));
    });
    expect(container.querySelector("[data-phone-live-mirror-cursor]")).toBeNull();
  });

  it("mounts a single projected cursor overlay in 3D phone mode and hands off cleanly to flat mode", async () => {
    mockEnv.streamSession = makeStreamSession({ phoneUnavailable: false });
    applyAgentCursorFrame("thr-3d", phoneSnap("sim-3d", 1, { action: "clicking" }, false));
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => { act(() => root.unmount()); container.remove(); });
    let controls: { showFlat: () => void } | null = null;
    await act(async () => {
      root.render(
        createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, {
          environmentId: ENV_ID, platform: "ios", deviceId: "sim-3d", deviceName: "iPhone 17e",
          hostId: HOST_ID, threadId: "thr-3d", visible: true, allowPhoneView: true,
          renderControls: (view) => { controls = view; return null; },
        })),
      );
    });
    const stage3d = container.querySelector<HTMLElement>("[data-device-3d-cursor-stage]");
    expect(stage3d).not.toBeNull();
    expect(stage3d?.className).toContain("pointer-events-none");
    expect(stage3d?.style.left).toBe("40px");
    expect(stage3d?.style.top).toBe("20px");
    expect(container.querySelectorAll("[data-phone-live-mirror-cursor]")).toHaveLength(1);
    act(() => { controls?.showFlat(); });
    expect(container.querySelector("[data-device-3d-cursor-stage]")).toBeNull();
    expect(container.querySelectorAll("[data-phone-live-mirror-cursor]")).toHaveLength(1);
    expect(container.querySelector("[data-device-screen] [data-agent-cursor]")).not.toBeNull();
  });
});
