// @vitest-environment jsdom
import {
  DeviceHostId,
  DeviceId,
  EnvironmentId,
  ThreadId,
  type DeviceServiceState,
} from "@goat2/contracts";
import { act, createElement, type ComponentProps, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";

import { DeviceControlsRail } from "./DeviceControlsRail";
import { DevicePanel } from "./DevicePanel";
import { DeviceSetup, PlatformStatus } from "./DeviceSetup";
import { DeviceStreamView, type DeviceViewControls } from "./DeviceStreamView";
import { DeviceWorkspace } from "./DeviceWorkspace";
import { Dialog } from "../ui/dialog";
import { WizardPopup } from "../ui/wizard";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { V1Boundary } from "../../surfaces";
import { resetDeviceStateStoreForTests } from "../../state/device";
import { setGoat2Navigator } from "../../npm-shims/tanstack-react-router";

type SessionState = {
  status: "connecting" | "streaming" | "error";
  detail: string | undefined;
  hasFrame: boolean;
  screen: {
    width: number;
    height: number;
    orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right";
    supportsHingeAngle?: boolean;
  } | null;
  mjpegUrl: string | null;
  mjpegGeneration: number;
  input: { connected: boolean; detail?: string };
  streamError?: { code: string; message: string } | null;
  snapshotFallback?: boolean;
  curtain?: "privacy" | "lock_unknown" | "locked" | "paused" | null;
  duoControl: { pending: boolean; requested: null; error: null };
  phoneUnavailable: boolean;
};

type MockSession = ReturnType<typeof makeSession> & { retryLiveVideo?: ReturnType<typeof vi.fn> };

const mockState = vi.hoisted(() => ({
  session: null as MockSession | null,
  access: {
    httpBase: "http://127.0.0.1:49201/api/device-hub",
    wsBase: "ws://127.0.0.1:49201/api/device-hub",
    query: { hostId: "local" },
    credentials: false,
  },
  phoneViewportMounts: 0,
}));

vi.mock("./DevicePhoneViewport", () => ({
  preloadPhoneViewer: vi.fn(),
  DevicePhoneViewport: (props: { model: { id: string } | null; accessory: { id: string } | null }) => {
    mockState.phoneViewportMounts++;
    return createElement("div", {
      "data-testid": "mock-phone-viewport",
      "data-model-id": props.model?.id ?? "procedural",
      "data-accessory-id": props.accessory?.id ?? "none",
    });
  },
}));

vi.mock("./DeviceDuoViewport", () => ({
  DeviceDuoViewport: () => createElement("div", { "data-testid": "mock-duo-viewport" }),
}));
vi.mock("./DeviceDuoControls", () => ({
  DeviceDuoControls: () => createElement("div", { "data-testid": "mock-duo-controls" }),
}));

vi.mock("./deviceStreamSession", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./deviceStreamSession")>();
  const { Atom } = await import("effect/reactivity");
  return { ...actual, deviceStreamSessionAtom: () => Atom.make(() => mockState.session) };
});

vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../state/device")>();
  return { ...actual, useDeviceHubAccess: () => mockState.access };
});

class FakeEventSource {
  readonly url: string;
  constructor(url: string) { this.url = url; }
  addEventListener() {}
  close() {}
}

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-GOAT-DEV");
const THREAD_ID = ThreadId.make("thread-l1-parity");
const CONFLICT_9022: Partial<SessionState> = {
  status: "error",
  streamError: { code: "sensor_conflict_9022", message: "busy" },
};

function makeSession(overrides: Partial<SessionState> = {}) {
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
    canvas: document.createElement("canvas"),
    setFrameListener: vi.fn(),
    setDirectFrameSink: vi.fn(),
    setControlRejectedListener: vi.fn(),
    markPhoneUnavailable: vi.fn(),
    reconnect: vi.fn(),
    state: {
      status: "streaming",
      detail: undefined,
      hasFrame: true,
      screen: { width: 390, height: 844, orientation: "portrait" },
      mjpegUrl: null,
      mjpegGeneration: 0,
      input: { connected: true },
      duoControl: { pending: false, requested: null, error: null },
      phoneUnavailable: false,
      ...overrides,
    } as SessionState,
  };
}

function makeDevice(overrides: Record<string, unknown> = {}) {
  return {
    hostId: HOST_ID,
    id: DEVICE_ID,
    platform: "ios" as const,
    name: "GOAT Dev iPhone",
    version: "iOS 27.0",
    booted: true,
    physical: false,
    ...overrides,
  } as unknown as ComponentProps<typeof DeviceWorkspace>["device"];
}

function makeDeviceState(active: boolean): DeviceServiceState {
  return {
    hosts: [{
      id: HOST_ID,
      kind: "local",
      label: "This machine",
      platforms: [{ platform: "ios", available: true }],
      hubInstalled: true,
      agentDeviceInstalled: false,
    }],
    hostStatus: "ready",
    hostStatuses: { [HOST_ID]: { status: "ready" } },
    devices: [makeDevice() as DeviceServiceState["devices"][number]],
    sessions: active
      ? [{ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios", openedAt: "2026-12-05T00:00:00.000Z" }]
      : [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
  };
}

const jsonResponse = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

const pointerEvent = (type: string, x: number, y: number, pointerId = 1) => {
  const e = new MouseEvent(type, { bubbles: true, button: 0, clientX: x, clientY: y });
  Object.defineProperty(e, "pointerId", { value: pointerId });
  return e;
};

const findButton = (root: ParentNode, text: string, exact = false) =>
  [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
    exact ? b.textContent?.trim() === text : b.textContent?.includes(text),
  );

const mountedRoots = new Set<Root>();

async function mount(element: ReactElement, flushMicrotasks = false) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  mountedRoots.add(root);
  const render = async (next: ReactElement) => {
    await act(async () => {
      root.render(next);
      if (flushMicrotasks) {
        await Promise.resolve();
        await Promise.resolve();
      }
    });
  };
  await render(element);
  return {
    host,
    rerender: render,
    unmount: async () => {
      if (!mountedRoots.delete(root)) return;
      await act(async () => root.unmount());
    },
  };
}

const wrapRegistry = (child: ReactElement) => createElement(AppAtomRegistryProvider, null, child);

function streamViewEl(props: Partial<ComponentProps<typeof DeviceStreamView>> = {}) {
  return wrapRegistry(createElement(DeviceStreamView, {
    environmentId: ENV_ID,
    platform: "ios",
    deviceId: DEVICE_ID,
    hostId: HOST_ID,
    visible: true,
    ...props,
  }));
}

function workspaceEl(deviceOverrides: Record<string, unknown> = {}) {
  return wrapRegistry(createElement(DeviceWorkspace, {
    environmentId: ENV_ID,
    device: makeDevice(deviceOverrides),
    hostLabel: "This machine",
    hostKind: "local",
    hostDiagnostics: undefined,
    visible: true,
    onClose: vi.fn(),
    onPowerOff: vi.fn(),
  }));
}

function panelEl(surface: ComponentProps<typeof DevicePanel>["surface"]) {
  return wrapRegistry(createElement(DevicePanel, {
    mode: "inline",
    threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
    surface,
    visible: true,
    onDismissSetup: () => {},
  }));
}

function mockVisibility(initial: DocumentVisibilityState = "visible") {
  let state = initial;
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => state);
  return async (next: DocumentVisibilityState) => {
    state = next;
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
  };
}

describe("DeviceStreamView & DevicePanel parity", () => {
  const originalFetch = globalThis.fetch;
  const originalEventSource = globalThis.EventSource;
  const originalResizeObserver = globalThis.ResizeObserver;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mockState.phoneViewportMounts = 0;
    mockState.session = makeSession();
    resetDeviceStateStoreForTests();
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "test-token" };
    globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  });

  afterEach(async () => {
    for (const root of [...mountedRoots]) {
      mountedRoots.delete(root);
      await act(async () => root.unmount());
    }
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
    globalThis.ResizeObserver = originalResizeObserver;
    vi.useRealTimers();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("shows a read-only hint without disabling the rail", async () => {
    mockState.session = makeSession({ input: { connected: true, detail: "control_disabled" } });
    let controls: DeviceViewControls | undefined;
    const { host } = await mount(streamViewEl({
      physical: true,
      renderControls: (value) => { controls = value; return null; },
    }));
    expect(host.textContent).toContain("Input is disabled because control is off.");
    expect(controls?.handle?.inputConnected).toBe(true);
  });

  it("recomputes the screen rectangle during a pointer gesture", async () => {
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    const { host } = await mount(streamViewEl());
    const screen = host.querySelector<HTMLElement>("[data-device-screen]")!;
    screen.setPointerCapture = vi.fn();
    await act(async () => screen.dispatchEvent(pointerEvent("pointerdown", 50, 50)));
    rect.mockReturnValue(new DOMRect(25, 0, 100, 100));
    await act(async () => screen.dispatchEvent(pointerEvent("pointermove", 50, 50)));
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("move", 0.25, 0.5);
  });

  it("shows a reset action for a physical sensor conflict and posts before reconnecting", async () => {
    mockState.session = makeSession(CONFLICT_9022);
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(jsonResponse({ ok: true }));
    const { host } = await mount(streamViewEl({ physical: true }));
    const button = findButton(host, "Reset stream");
    expect(button).toBeDefined();
    await act(async () => { button!.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(fetchSpy.mock.calls.some(([url]) => String(url).includes(`/api/device/physical-ios/${DEVICE_ID}/stop-all-streams`))).toBe(true);
    expect(mockState.session.reconnect).toHaveBeenCalled();
  });

  it("keeps the stream error visible when reset fails", async () => {
    mockState.session = makeSession(CONFLICT_9022);
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response("failure", { status: 500 }));
    const { host } = await mount(streamViewEl({ physical: true }));
    const button = findButton(host, "Reset stream")!;
    await act(async () => { button.click(); await Promise.resolve(); await Promise.resolve(); });
    await vi.waitFor(() => expect(host.textContent).toContain("Could not reset the stream. Try again."));
    expect(mockState.session.reconnect).not.toHaveBeenCalled();
  });

  it("does not reconnect a finalized session if unmounted while 9022 reset is in flight", async () => {
    const sess = makeSession(CONFLICT_9022);
    mockState.session = sess;
    let resolveReset!: (r: Response) => void;
    vi.spyOn(globalThis, "fetch").mockImplementation(() => new Promise<Response>((r) => { resolveReset = r; }));
    const { host, unmount } = await mount(streamViewEl({ physical: true }));
    await act(async () => { findButton(host, "Reset stream")!.click(); });
    await unmount();
    resolveReset(jsonResponse({ ok: true }));
    await Promise.resolve();
    await Promise.resolve();
    expect(sess.reconnect).not.toHaveBeenCalled();
  });

  it("attaches the iPad keyboard and requests landscape orientation", async () => {
    let controls: DeviceViewControls | null = null;
    const { host } = await mount(streamViewEl({
      deviceName: "GOAT Dev iPad",
      allowPhoneView: true,
      renderControls: (view) => { controls = view; return null; },
    }));
    expect(host.querySelector('[data-model-id="ipad-pro-13-m5"]')).not.toBeNull();
    expect((controls as DeviceViewControls | null)?.keyboard).not.toBeNull();
    await act(async () => { (controls as DeviceViewControls | null)?.keyboard?.toggle(); });
    expect(host.querySelector('[data-accessory-id="ipad-pro-13-m5-magic-keyboard"]')).not.toBeNull();
    expect(mockState.session?.stream.setOrientation).toHaveBeenCalledWith("landscape_right");
  });

  it("reclaims the Duo viewport when the document is hidden", async () => {
    const setVis = mockVisibility();
    mockState.session = makeSession({ screen: { width: 390, height: 844, orientation: "portrait", supportsHingeAngle: true } });
    const { host } = await mount(streamViewEl({
      deviceName: "iPhone Duo",
      allowPhoneView: true,
      renderControls: (view) => view.foldingControls,
    }));
    expect(host.querySelector('[data-testid="mock-duo-viewport"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="mock-duo-controls"]')).not.toBeNull();
    await setVis("hidden");
    expect(host.querySelector('[data-testid="mock-duo-viewport"]')).toBeNull();
  });

  it("defaults to 3D phone view with resolved GOAT Dev iPhone model, falls back to framed flat bezel, and reads pointer rect during drag", async () => {
    let latestControls: DeviceViewControls | null = null;
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.hasAttribute("data-device-screen") ? new DOMRect(50, 20, 300, 650) : new DOMRect(0, 0, 500, 800);
    });
    const { host } = await mount(streamViewEl({
      deviceName: "GOAT Dev iPhone",
      allowPhoneView: true,
      renderControls: (view) => { latestControls = view; return null; },
    }));

    expect((latestControls as DeviceViewControls | null)?.phone).toBe(true);
    const viewport = host.querySelector('[data-testid="mock-phone-viewport"]');
    expect(viewport?.getAttribute("data-model-id")).toBe("iphone-18-pro");

    await act(async () => { latestControls?.showFlat(); });
    expect((latestControls as DeviceViewControls | null)?.phone).toBe(false);
    expect(host.querySelector("[data-device-bezel]")?.getAttribute("data-device-bezel")).toBe("ios-phone");
    const screenEl = host.querySelector<HTMLElement>("[data-device-screen]")!;
    expect(Number.parseInt(screenEl.style.borderRadius, 10)).toBeGreaterThan(0);

    screenEl.setPointerCapture = vi.fn();
    rectSpy.mockClear();
    await act(async () => {
      screenEl.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 200, clientY: 345 }));
      screenEl.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 210, clientY: 360 }));
      screenEl.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 220, clientY: 375 }));
      screenEl.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, clientX: 220, clientY: 375 }));
    });
    expect(rectSpy).toHaveBeenCalledTimes(4);
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("begin", 0.5, 0.5);
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("end", expect.any(Number), expect.any(Number));
  });

  it("renders DevicePanel in embedded shell mode and hides the top Agent access strip while streaming an active device", async () => {
    const activeState = makeDeviceState(true);
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) =>
      String(input).endsWith("/api/device-hub/ticket")
        ? jsonResponse({ ticket: "tok", expiresAtMs: 9_999_999_999, expiresInSecs: 60 })
        : jsonResponse(activeState),
    ) as typeof fetch;

    const navigated: unknown[] = [];
    setGoat2Navigator((options) => navigated.push(options));
    try {
      const { host } = await mount(
        panelEl({
          id: "device-1" as `device:${string}`,
          kind: "device",
          target: { hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios", name: "GOAT Dev iPhone" },
        }),
        true,
      );
      expect(host.querySelector("[data-preview-panel-mode]")?.getAttribute("data-preview-panel-mode")).toBe("embedded");
      expect(host.textContent).not.toContain("Agent access");

      const { host: railHost } = await mount(createElement(DeviceControlsRail, {
        platform: "ios",
        hostKind: "local",
        handle: { pressButton: vi.fn(), rotate: vi.fn(), inputConnected: true },
        view: {
          phone: true,
          streaming: true,
          phoneUnavailableReason: null,
          showPhone: vi.fn(),
          showFlat: vi.fn(),
          resetView: vi.fn(),
          keyboard: null,
          handle: null,
        },
        controls: { detail: null, error: null, disabled: false, act: vi.fn() } as unknown as ComponentProps<typeof DeviceControlsRail>["controls"],
        screenshotPending: false,
        onScreenshot: vi.fn(),
        toolsOpen: false,
        onTools: vi.fn(),
        onClose: vi.fn(),
        onPowerOff: vi.fn(),
        onOpenSettings: vi.fn(),
      }));
      const more = railHost.querySelector<HTMLButtonElement>('button[aria-label="More device actions"]');
      expect(more).not.toBeNull();
      await act(async () => { more?.click(); });
      expect(document.body.textContent).not.toContain("Float device over chat");
    } finally {
      setGoat2Navigator(() => {});
    }
  });

  it("reclaims 3D viewport and stream subscription when document becomes hidden and resumes when visible again", async () => {
    const setVis = mockVisibility();
    const { host } = await mount(streamViewEl({ deviceName: "GOAT Dev iPhone", allowPhoneView: true }));
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).not.toBeNull();
    await setVis("hidden");
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).toBeNull();
    await setVis("visible");
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).not.toBeNull();
  });

  it("captures Korean IME composition via hidden textarea and translates wheel scroll to touch gestures (PD-203, PD-213)", async () => {
    vi.useFakeTimers();
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 600));
    const { host } = await mount(streamViewEl({ deviceName: "GOAT Dev iPhone", physical: true, allowPhoneView: false }));

    const ime = host.querySelector<HTMLTextAreaElement>("textarea[data-device-ime]")!;
    expect(ime).not.toBeNull();
    expect(host.querySelector('[role="application"]')?.getAttribute("aria-label")).toBe("iOS Device screen");

    await act(async () => {
      ime.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      ime.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Process", keyCode: 229 }));
    });
    expect(mockState.session?.stream.sendKey).not.toHaveBeenCalled();

    await act(async () => {
      ime.value = "안녕하세요";
      ime.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "안녕하세요" }));
    });
    expect(mockState.session?.stream.sendText).toHaveBeenCalledWith("안녕하세요");
    expect(ime.value).toBe("");

    const screenEl = host.querySelector<HTMLElement>("[data-device-screen]")!;
    await act(async () => {
      screenEl.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 150, clientY: 300, deltaY: 120 }));
    });
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("begin", 0.5, 0.5);
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("move", 0.5, expect.any(Number));
    await act(async () => { vi.advanceTimersByTime(150); });
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("end", 0.5, expect.any(Number));
  });

  it("renders a 1-line monochrome physical live control cap in DeviceWorkspace for Take over, Pause, and Resume (PD-218)", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes("/api/device/physical-ios/")) {
        calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
        return jsonResponse({ ok: true });
      }
      return jsonResponse(makeDeviceState(true));
    }) as typeof fetch;

    const physDevice = {
      id: DeviceId.make("00008130-PHYS"),
      name: "Jun iPhone",
      physical: true,
      transport: "usb",
      allowControl: true,
      paused: false,
    };
    const { host, rerender } = await mount(workspaceEl(physDevice));

    const bar = host.querySelector("[data-physical-control-bar]")!;
    expect(bar).not.toBeNull();
    expect(bar.textContent).toContain("Control allowed");
    const pauseBtn = findButton(bar, "Pause", true);
    const takeoverBtn = findButton(bar, "Take over manually", true);
    expect(pauseBtn).toBeDefined();
    expect(takeoverBtn).toBeDefined();

    await act(async () => { pauseBtn?.click(); await Promise.resolve(); });
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-PHYS/pause"))).toBe(true);

    await act(async () => { takeoverBtn?.click(); await Promise.resolve(); });
    expect(calls.some((c) =>
      c.url.endsWith("/api/device/physical-ios/00008130-PHYS/control-mode") &&
      JSON.stringify(c.body) === JSON.stringify({ allowControl: false }),
    )).toBe(true);

    await rerender(workspaceEl({ ...physDevice, paused: true }));
    const resumeBtn = findButton(host.querySelector("[data-physical-control-bar]")!, "Resume", true);
    expect(resumeBtn).toBeDefined();
    await act(async () => { resumeBtn?.click(); await Promise.resolve(); });
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-PHYS/resume"))).toBe(true);
  });

  it("surfaces real platform status messages and host diagnostics in DeviceSetup and DevicePanel (PD-205, PD-206)", async () => {
    const failedDetail = "xcrun simctl exited with code 72: Xcode license not accepted";
    const failedState: DeviceServiceState = {
      ...makeDeviceState(false),
      devices: [],
      hostStatus: "failed",
      hostStatusDetail: failedDetail,
      hostStatuses: { [HOST_ID]: { status: "failed", detail: failedDetail } },
    };

    const { host, rerender } = await mount(createElement(PlatformStatus, {
      platform: "iOS",
      status: { ready: false, message: "Xcode is installed, but no iOS Simulator is available." },
    }));
    expect(host.textContent).toContain("Not detected");
    expect(host.textContent).toContain("Xcode is installed, but no iOS Simulator is available.");

    globalThis.fetch = vi.fn(async () => jsonResponse(failedState)) as typeof fetch;
    await rerender(createElement(
      V1Boundary,
      null,
      wrapRegistry(createElement(
        Dialog,
        { open: true },
        createElement(WizardPopup, null, createElement(DeviceSetup, { environmentId: ENV_ID, state: failedState })),
      )),
    ));
    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="alert"]')?.textContent).toContain(failedDetail);
    });

    await rerender(panelEl({ id: "device-failed" as `device:${string}`, kind: "device" }));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(host.textContent).toContain(failedDetail);

    resetDeviceStateStoreForTests();
    const readyWarningState: DeviceServiceState = {
      ...makeDeviceState(false),
      hostStatus: "ready",
      hostStatuses: { [HOST_ID]: { status: "ready", detail: "adb server timed out listing Android emulators" } },
    };
    globalThis.fetch = vi.fn(async () => jsonResponse(readyWarningState)) as typeof fetch;
    await rerender(panelEl({ id: "device-diag" as `device:${string}`, kind: "device" }));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(host.textContent).toContain("adb server timed out listing Android emulators");
  });

  it("skips simulator detail and action RPCs and hides simulator-only controls for physical iOS in DeviceWorkspace", async () => {
    const requestedUrls: string[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      requestedUrls.push(url);
      return url.endsWith("/api/device/detail")
        ? jsonResponse({
            hostId: HOST_ID,
            deviceId: "SIM-IPHONE-1",
            settings: { appearance: "light", textSize: "default" },
            foregroundApp: null,
            readAt: "2026-12-05T00:00:00.000Z",
          })
        : jsonResponse(makeDeviceState(true));
    }) as typeof fetch;

    const { host, rerender } = await mount(workspaceEl({
      id: DeviceId.make("00008140-PHYS-GUARD"),
      name: "Physical iPhone",
      version: "iOS 27.2",
      physical: true,
      transport: "usb",
      allowControl: false,
      paused: false,
    }), true);

    expect(requestedUrls.some((url) => url.includes("/api/device/detail"))).toBe(false);
    expect(requestedUrls.some((url) => url.includes("/api/device/action"))).toBe(false);
    expect(host.querySelector("[data-physical-control-bar]")).not.toBeNull();
    expect(host.querySelector('button[aria-label="Device tools"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Text size"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Switch to dark mode"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Home"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Save screenshot"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="More device actions"]')).not.toBeNull();
    expect(host.querySelector('[role="alert"]')).toBeNull();

    requestedUrls.length = 0;
    await rerender(workspaceEl({
      id: DeviceId.make("SIM-IPHONE-1"),
      name: "iPhone 17 Simulator",
      physical: false,
    }));
    await vi.waitFor(() => expect(requestedUrls.some((url) => url.includes("/api/device/detail"))).toBe(true));
    expect(host.querySelector("[data-physical-control-bar]")).toBeNull();
    expect(host.querySelector('button[aria-label="Device tools"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Text size"]')).not.toBeNull();
  });

  it("emits cancel on pointercancel, lostpointercapture, and unmount cleanup instead of end", async () => {
    const sess = makeSession();
    mockState.session = sess;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    const { host, unmount } = await mount(streamViewEl());
    const screen = host.querySelector<HTMLElement>("[data-device-screen]")!;
    expect(screen).not.toBeNull();
    screen.setPointerCapture = vi.fn();

    await act(async () => {
      screen.dispatchEvent(pointerEvent("pointerdown", 20, 30, 1));
      screen.dispatchEvent(pointerEvent("pointercancel", 25, 35, 1));
    });
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.25, 0.35);

    await act(async () => {
      screen.dispatchEvent(pointerEvent("pointerdown", 40, 50, 2));
      screen.dispatchEvent(pointerEvent("lostpointercapture", 0, 0, 2));
    });
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.4, 0.5);

    await act(async () => { screen.dispatchEvent(pointerEvent("pointerdown", 60, 70, 3)); });
    await unmount();
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.6, 0.7);
    expect(sess.stream.sendTouch.mock.calls.some(([phase]) => phase === "end")).toBe(false);
  });

  it("yields and releases live device control capture on Escape without forwarding Escape to the device (PD-204)", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const onYieldControl = vi.fn();
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    const { host } = await mount(streamViewEl({ onYieldControl }));
    const appEl = host.querySelector<HTMLElement>('[role="application"]')!;
    const imeEl = host.querySelector<HTMLTextAreaElement>("[data-device-ime]")!;
    const screen = host.querySelector<HTMLElement>("[data-device-screen]")!;
    expect(appEl).not.toBeNull();
    expect(imeEl).not.toBeNull();
    expect(screen).not.toBeNull();
    screen.setPointerCapture = vi.fn();

    await act(async () => { screen.dispatchEvent(pointerEvent("pointerdown", 30, 40, 7)); });
    expect(document.activeElement).toBe(imeEl);

    const pressEsc = (target: EventTarget) => act(async () => {
      target.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      target.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await pressEsc(imeEl);
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.3, 0.4);
    expect(sess.stream.sendKey).not.toHaveBeenCalled();
    expect(document.activeElement).not.toBe(imeEl);
    expect(document.activeElement).not.toBe(appEl);
    expect(onYieldControl).toHaveBeenCalledTimes(1);

    appEl.focus();
    expect(document.activeElement).toBe(appEl);
    await pressEsc(appEl);
    expect(sess.stream.sendKey).not.toHaveBeenCalled();
    expect(document.activeElement).not.toBe(appEl);
    expect(onYieldControl).toHaveBeenCalledTimes(2);
  });

  it("keeps an Escape on the focused preview from reaching app shortcuts behind it; Escape elsewhere still does", async () => {
    const onYieldControl = vi.fn();
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    try {
      const { host } = await mount(streamViewEl({ onYieldControl }));
      const appEl = host.querySelector<HTMLElement>('[role="application"]')!;
      expect(appEl).not.toBeNull();
      appEl.focus();
      const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      await act(async () => { appEl.dispatchEvent(escape); });
      expect(onYieldControl).toHaveBeenCalledTimes(1);
      expect(escape.defaultPrevented).toBe(true);
      expect(behind).not.toHaveBeenCalled();

      await act(async () => {
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      });
      expect(onYieldControl).toHaveBeenCalledTimes(1);
      expect(behind).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("keydown", behind);
    }
  });

  it("stops the stream (0 fps) while the preview is off screen and resumes when it shows again", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const observers: Array<(entries: Array<Partial<IntersectionObserverEntry>>) => void> = [];
    const origIO = globalThis.IntersectionObserver;
    const origMatchMedia = window.matchMedia;
    globalThis.IntersectionObserver = class {
      constructor(cb: (entries: Array<Partial<IntersectionObserverEntry>>) => void) { observers.push(cb); }
      observe() {}
      disconnect() {}
      unobserve() {}
      takeRecords() { return []; }
    } as unknown as typeof IntersectionObserver;
    window.matchMedia = ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));

    try {
      const { host } = await mount(streamViewEl());
      const report = (onScreen: boolean) => act(async () => {
        const rect = new DOMRect(0, 0, onScreen ? 100 : 0, onScreen ? 100 : 0);
        for (const cb of observers) cb([{ isIntersecting: onScreen, intersectionRect: rect }]);
      });
      const tap = async () => {
        const screen = host.querySelector<HTMLElement>("[data-device-screen]");
        if (!screen) return;
        screen.setPointerCapture = vi.fn();
        await act(async () => { screen.dispatchEvent(pointerEvent("pointerdown", 10, 10, 9)); });
      };
      expect(observers.length).toBeGreaterThan(0);
      await report(false);
      await tap();
      expect(sess.stream.sendTouch).not.toHaveBeenCalled();
      await report(true);
      await tap();
      expect(sess.stream.sendTouch).toHaveBeenCalledWith("begin", 0.1, 0.1);
    } finally {
      globalThis.IntersectionObserver = origIO;
      window.matchMedia = origMatchMedia;
    }
  });

  describe("held back pictures and snapshots", () => {
    const show = () => mount(streamViewEl({ deviceName: "GOAT Dev iPad" }));

    it.each([
      ["privacy", "Screen is hidden for privacy"],
      ["lock_unknown", "Waiting for the device"],
      ["locked", "Device is locked"],
      ["paused", "Device is paused"],
    ] as const)("explains the %s curtain calmly, never as an error or as loading", async (curtain, title) => {
      mockState.session = makeSession({ status: "connecting", hasFrame: false, curtain });
      const { host } = await show();
      const view = host.querySelector(`[data-device-curtain="${curtain}"]`);
      expect(view?.textContent).toContain(title);
      expect(view?.closest('[role="status"]')).not.toBeNull();
      expect(host.querySelector('[role="alert"]')).toBeNull();
      expect(host.textContent).not.toContain("Connecting video");
      expect(host.textContent).not.toContain("Reconnect");
    });

    it("still shows a stream failure as an alert", async () => {
      mockState.session = makeSession({ status: "error", hasFrame: false, streamError: { code: "pairing_required", message: "m" } });
      const { host } = await show();
      expect(host.querySelector('[role="alert"]')?.textContent).toContain("pairing_required");
      expect(host.querySelector("[data-device-curtain]")).toBeNull();
    });

    it("offers live video again in snapshot mode only where the stream can retry it", async () => {
      const retryLiveVideo = vi.fn();
      mockState.session = { ...makeSession({ snapshotFallback: true }), retryLiveVideo };
      const first = await show();
      const button = first.host.querySelector<HTMLButtonElement>("[data-device-snapshot-fallback] button");
      expect(button?.textContent).toBe("Try live video");
      await act(async () => button?.click());
      expect(retryLiveVideo).toHaveBeenCalledTimes(1);
      await first.unmount();

      mockState.session = makeSession({ snapshotFallback: true });
      const second = await show();
      expect(second.host.querySelector("[data-device-snapshot-fallback]")).not.toBeNull();
      expect(second.host.querySelector("[data-device-snapshot-fallback] button")).toBeNull();
    });
  });

  it("surfaces stream status detail while connecting and falls back to Connecting video… when empty", async () => {
    mockState.session = makeSession({ status: "connecting", hasFrame: false, detail: "Stream stalled, reconnecting…" });
    const { host, rerender } = await mount(streamViewEl({ deviceName: "GOAT Dev iPhone" }));
    expect(host.textContent).toContain("Stream stalled, reconnecting…");
    expect(host.textContent).not.toContain("Connecting video…");

    mockState.session = makeSession({ status: "connecting", hasFrame: false, detail: undefined });
    await rerender(streamViewEl({ deviceId: DeviceId.make("SIM-GOAT-DEV-2"), deviceName: "GOAT Dev iPhone" }));
    expect(host.textContent).toContain("Connecting video…");
  });

  it("renders a Pause/Resume banner in DeviceWorkspace for paused simulators and emulators and posts /api/device/resume", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/resume")) {
        calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
      }
      return jsonResponse(makeDeviceState(true));
    }) as typeof fetch;

    const { host, rerender } = await mount(workspaceEl({ paused: true }));
    for (const target of [
      { id: DeviceId.make("SIM-PAUSED-IOS"), platform: "ios" as const, name: "iPhone 18 Sim", version: "iOS 27.0" },
      { id: DeviceId.make("emulator-5554"), platform: "android" as const, name: "Pixel 10 Emu", version: "Android 16" },
    ]) {
      calls.length = 0;
      await rerender(workspaceEl({ ...target, physical: false, paused: true }));
      const bar = host.querySelector("[data-device-pause-bar]")!;
      expect(bar).not.toBeNull();
      expect(bar.textContent).toContain("Paused");
      const resumeBtn = findButton(bar, "Resume", true);
      expect(resumeBtn).toBeDefined();
      await act(async () => { resumeBtn?.click(); await Promise.resolve(); });
      expect(calls).toEqual([{
        url: expect.stringContaining("/api/device/resume"),
        body: { deviceId: target.id, hostId: HOST_ID },
      }]);
    }
  });
});
