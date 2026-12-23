// @vitest-environment jsdom
import {
  DeviceHostId,
  DeviceId,
  EnvironmentId,
  ThreadId,
  type DeviceServiceState,
} from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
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

const mockState = vi.hoisted(() => ({
  session: null as {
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
    retryLiveVideo?: ReturnType<typeof vi.fn>;
    state: {
      status: "connecting" | "streaming" | "error";
      detail: string | undefined;
      hasFrame: boolean;
      screen: { width: number; height: number; orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right"; supportsHingeAngle?: boolean } | null;
      mjpegUrl: string | null;
      mjpegGeneration: number;
      input: { connected: boolean; detail?: string };
      streamError?: {code:string;message:string} | null;
      snapshotFallback?: boolean;
      curtain?: "privacy" | "lock_unknown" | "locked" | "paused" | null;
      duoControl: { pending: boolean; requested: null; error: null };
      phoneUnavailable: boolean;
    };
  } | null,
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
  return {
    ...actual,
    deviceStreamSessionAtom: () => Atom.make(() => mockState.session),
  };
});

vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../state/device")>();
  return {
    ...actual,
    useDeviceHubAccess: () => mockState.access,
  };
});

class FakeEventSource {
  readonly url: string;
  constructor(url: string) {
    this.url = url;
  }
  addEventListener() {}
  close() {}
}

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-GOAT-DEV");
const THREAD_ID = ThreadId.make("thread-l1-parity");

function makeSession(overrides: Partial<NonNullable<typeof mockState.session>["state"]> = {}) {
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
      status: "streaming" as const,
      detail: undefined,
      hasFrame: true,
      screen: { width: 390, height: 844, orientation: "portrait" as const },
      mjpegUrl: null,
      mjpegGeneration: 0,
      input: { connected: true },
      duoControl: { pending: false, requested: null, error: null },
      phoneUnavailable: false,
      ...overrides,
    },
  };
}

function makeDeviceState(active: boolean): DeviceServiceState {
  return {
    hosts: [
      {
        id: HOST_ID,
        kind: "local",
        label: "This machine",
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
        id: DEVICE_ID,
        platform: "ios",
        name: "GOAT Dev iPhone",
        version: "iOS 27.0",
        booted: true,
        physical: false,
      },
    ],
    sessions: active
      ? [
          {
            threadId: THREAD_ID,
            hostId: HOST_ID,
            deviceId: DEVICE_ID,
            platform: "ios",
            openedAt: "2026-12-05T00:00:00.000Z",
          },
        ]
      : [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
  };
}

describe("DeviceStreamView & DevicePanel parity", () => {
  it("shows a read-only hint without disabling the rail", async () => {
    mockState.session = makeSession({input:{connected:true,detail:"control_disabled"}});
    let controls: DeviceViewControls | undefined;
    const host=document.createElement("div"); document.body.append(host); const root=createRoot(host);
    await act(async()=>root.render(createElement(AppAtomRegistryProvider,null,createElement(DeviceStreamView,{environmentId:ENV_ID,platform:"ios",deviceId:DEVICE_ID,physical:true,hostId:HOST_ID,visible:true,renderControls:(value)=>{controls=value;return null;}}))));
    expect(host.textContent).toContain("Input is disabled because control is off.");
    expect(controls?.handle?.inputConnected).toBe(true);
    await act(async()=>root.unmount());
  });
  it("recomputes the screen rectangle during a pointer gesture", async () => {
    mockState.session = makeSession();
    const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0,0,100,100));
    await act(async()=>root.render(createElement(AppAtomRegistryProvider,null,createElement(DeviceStreamView,{environmentId:ENV_ID,platform:"ios",deviceId:DEVICE_ID,hostId:HOST_ID,visible:true}))));
    const screen = host.querySelector<HTMLElement>("[data-device-screen]")!;
    screen.setPointerCapture = vi.fn();
    const pointer = (type:string,x:number) => { const e = new MouseEvent(type,{bubbles:true,button:0,clientX:x,clientY:50}); Object.defineProperty(e,"pointerId",{value:1}); return e; };
    await act(async()=>screen.dispatchEvent(pointer("pointerdown",50)));
    rect.mockReturnValue(new DOMRect(25,0,100,100));
    await act(async()=>screen.dispatchEvent(pointer("pointermove",50)));
    expect(mockState.session.stream.sendTouch).toHaveBeenCalledWith("move",0.25,0.5);
    rect.mockRestore(); await act(async()=>root.unmount());
  });
  it("shows a reset action for a physical sensor conflict and posts before reconnecting", async () => {
    mockState.session = makeSession({status:"error", streamError:{code:"sensor_conflict_9022",message:"busy"}});
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(JSON.stringify({ok:true}), {status:200,headers:{"Content-Type":"application/json"}}));
    const host=document.createElement("div"); document.body.append(host); const root=createRoot(host);
    await act(async()=>{root.render(createElement(AppAtomRegistryProvider,null,createElement(DeviceStreamView,{environmentId:ENV_ID,platform:"ios",deviceId:DEVICE_ID,physical:true,hostId:HOST_ID,visible:true})));});
    const button=[...host.querySelectorAll("button")].find(b=>b.textContent?.includes("Reset stream"));
    expect(button).toBeDefined();
    await act(async()=>{button!.click(); await Promise.resolve(); await Promise.resolve();});
    expect(fetchSpy.mock.calls.some(([url])=>String(url).includes(`/api/device/physical-ios/${DEVICE_ID}/stop-all-streams`))).toBe(true);
    expect(mockState.session.reconnect).toHaveBeenCalled();
    await act(async()=>root.unmount()); fetchSpy.mockRestore();
  });
  it("keeps the stream error visible when reset fails", async () => {
    mockState.session = makeSession({status:"error",streamError:{code:"sensor_conflict_9022",message:"busy"}});
    const fetchSpy=vi.spyOn(globalThis,"fetch").mockResolvedValue(new Response("failure",{status:500}));
    const host=document.createElement("div");document.body.append(host);const root=createRoot(host);
    await act(async()=>root.render(createElement(AppAtomRegistryProvider,null,createElement(DeviceStreamView,{environmentId:ENV_ID,platform:"ios",deviceId:DEVICE_ID,physical:true,hostId:HOST_ID,visible:true}))));
    const button=[...host.querySelectorAll("button")].find(b=>b.textContent?.includes("Reset stream"))!;
    await act(async()=>{button.click(); await Promise.resolve(); await Promise.resolve();});
    await vi.waitFor(()=>expect(host.textContent).toContain("Could not reset the stream. Try again."));
    expect(mockState.session.reconnect).not.toHaveBeenCalled();
    await act(async()=>root.unmount());fetchSpy.mockRestore();
  });
  it("does not reconnect a finalized session if unmounted while 9022 reset is in flight", async () => {
    const sess = makeSession({status:"error",streamError:{code:"sensor_conflict_9022",message:"busy"}});
    mockState.session = sess;
    let resolveReset!: (r: Response) => void;
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(() => new Promise<Response>((r) => { resolveReset = r; }));
    const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
    await act(async () => root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, { environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, physical: true, hostId: HOST_ID, visible: true }))));
    const button = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Reset stream"))!;
    await act(async () => { button.click(); });
    await act(async () => root.unmount());
    resolveReset(new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "Content-Type": "application/json" } }));
    await Promise.resolve(); await Promise.resolve();
    expect(sess.reconnect).not.toHaveBeenCalled();
    fetchSpy.mockRestore();
  });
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

  afterEach(() => {
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
    globalThis.ResizeObserver = originalResizeObserver;
    document.body.innerHTML = "";
  });

  it("attaches the iPad keyboard and requests landscape orientation", async () => {
    let controls: DeviceViewControls | null = null;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, {
        environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, deviceName: "GOAT Dev iPad",
        hostId: HOST_ID, visible: true, allowPhoneView: true,
        renderControls: (view) => { controls = view; return null; },
      })));
    });
    expect(host.querySelector('[data-model-id="ipad-pro-13-m5"]')).not.toBeNull();
    expect((controls as DeviceViewControls | null)?.keyboard).not.toBeNull();
    await act(async () => { (controls as DeviceViewControls | null)?.keyboard?.toggle(); });
    expect(host.querySelector('[data-accessory-id="ipad-pro-13-m5-magic-keyboard"]')).not.toBeNull();
    expect(mockState.session?.stream.setOrientation).toHaveBeenCalledWith("landscape_right");
    await act(async () => { root.unmount(); });
  });

  it("reclaims the Duo viewport when the document is hidden", async () => {
    let visibility: DocumentVisibilityState = "visible";
    const spy = vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    mockState.session = makeSession({ screen: { width: 390, height: 844, orientation: "portrait", supportsHingeAngle: true } });
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, {
        environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, deviceName: "iPhone Duo",
        hostId: HOST_ID, visible: true, allowPhoneView: true, renderControls: (view) => view.foldingControls,
      })));
    });
    expect(host.querySelector('[data-testid="mock-duo-viewport"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="mock-duo-controls"]')).not.toBeNull();
    visibility = "hidden";
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(host.querySelector('[data-testid="mock-duo-viewport"]')).toBeNull();
    spy.mockRestore();
    await act(async () => { root.unmount(); });
  });

  it("defaults to 3D phone view with resolved GOAT Dev iPhone model, falls back to framed flat bezel, and reads pointer rect during drag", async () => {
    let latestControls: DeviceViewControls | null = null;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.getAttribute("role") === "application") {
        return new DOMRect(0, 0, 500, 800);
      }
      if (this.hasAttribute("data-device-screen")) {
        return new DOMRect(50, 20, 300, 650);
      }
      return new DOMRect(0, 0, 500, 800);
    });

    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceStreamView, {
            environmentId: ENV_ID,
            platform: "ios",
            deviceId: DEVICE_ID,
            deviceName: "GOAT Dev iPhone",
            hostId: HOST_ID,
            visible: true,
            allowPhoneView: true,
            renderControls: (view) => {
              latestControls = view;
              return null;
            },
          }),
        ),
      );
    });

    // Opens directly into 3D phone view with iphone-18-pro.glb resolved for "GOAT Dev iPhone".
    expect((latestControls as DeviceViewControls | null)?.phone).toBe(true);
    const viewport = host.querySelector('[data-testid="mock-phone-viewport"]');
    expect(viewport).not.toBeNull();
    expect(viewport?.getAttribute("data-model-id")).toBe("iphone-18-pro");
    expect(viewport?.parentElement?.className).toContain("right-14");

    // Switch to Flat view: shows framed bezel with proportional rounded corners.
    await act(async () => {
      latestControls?.showFlat();
    });
    expect((latestControls as DeviceViewControls | null)?.phone).toBe(false);
    const bezel = host.querySelector("[data-device-bezel]");
    expect(bezel?.getAttribute("data-device-bezel")).toBe("ios-phone");
    const screenEl = host.querySelector<HTMLElement>("[data-device-screen]")!;
    expect(Number.parseInt(screenEl.style.borderRadius, 10)).toBeGreaterThan(0);

    // Drag across flat screen: each pointer event reads its current rectangle.
    screenEl.setPointerCapture = vi.fn();
    rectSpy.mockClear();
    await act(async () => {
      screenEl.dispatchEvent(
        new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 200, clientY: 345 }),
      );
      screenEl.dispatchEvent(
        new MouseEvent("pointermove", { bubbles: true, clientX: 210, clientY: 360 }),
      );
      screenEl.dispatchEvent(
        new MouseEvent("pointermove", { bubbles: true, clientX: 220, clientY: 375 }),
      );
      screenEl.dispatchEvent(
        new MouseEvent("pointerup", { bubbles: true, clientX: 220, clientY: 375 }),
      );
    });
    expect(rectSpy).toHaveBeenCalledTimes(4);
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("begin", 0.5, 0.5);
    expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("end", expect.any(Number), expect.any(Number));

    rectSpy.mockRestore();
    await act(async () => {
      root.unmount();
    });
  });

  it("renders DevicePanel in embedded shell mode and hides the top Agent access strip while streaming an active device", async () => {
    const activeState = makeDeviceState(true);
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return new Response(
          JSON.stringify({ ticket: "tok", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(JSON.stringify(activeState), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }) as typeof fetch;

    const navigated: unknown[] = [];
    setGoat2Navigator((options) => navigated.push(options));

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DevicePanel, {
            mode: "inline",
            threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
            surface: {
              id: "device-1" as `device:${string}`,
              kind: "device",
              target: { hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios", name: "GOAT Dev iPhone" },
            },
            visible: true,
            onDismissSetup: () => {},
          }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    const shell = host.querySelector("[data-preview-panel-mode]");
    expect(shell?.getAttribute("data-preview-panel-mode")).toBe("embedded");
    expect(host.textContent).not.toContain("Agent access");

    // Verify DeviceControlsRail accepts onOpenSettings cleanly without crashing.
    const railHost = document.createElement("div");
    document.body.append(railHost);
    const railRoot = createRoot(railHost);
    const onOpenSettings = vi.fn();
    await act(async () => {
      railRoot.render(
        createElement(DeviceControlsRail, {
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
          controls: { detail: null, error: null, disabled: false, act: vi.fn() } as unknown as React.ComponentProps<typeof DeviceControlsRail>["controls"],
          screenshotPending: false,
          onScreenshot: vi.fn(),
          toolsOpen: false,
          onTools: vi.fn(),
          onClose: vi.fn(),
          onPowerOff: vi.fn(),
          onOpenSettings,
        }),
      );
    });
    const more = railHost.querySelector<HTMLButtonElement>('button[aria-label="More device actions"]');
    expect(more).not.toBeNull();
    await act(async () => { more?.click(); });
    expect(document.body.textContent).not.toContain("Float device over chat");

    setGoat2Navigator(() => {});
    await act(async () => {
      railRoot.unmount();
      root.unmount();
    });
  });

  it("reclaims 3D viewport and stream subscription when document becomes hidden and resumes when visible again", async () => {
    let visibility: DocumentVisibilityState = "visible";
    const visSpy = vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceStreamView, {
            environmentId: ENV_ID,
            platform: "ios",
            deviceId: DEVICE_ID,
            deviceName: "GOAT Dev iPhone",
            hostId: HOST_ID,
            visible: true,
            allowPhoneView: true,
          }),
        ),
      );
    });
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).not.toBeNull();

    // Hide document: 3D viewport unmounts immediately and stream disconnects.
    visibility = "hidden";
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).toBeNull();

    // Return to foreground: 3D viewport remounts seamlessly.
    visibility = "visible";
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(host.querySelector('[data-testid="mock-phone-viewport"]')).not.toBeNull();

    visSpy.mockRestore();
    await act(async () => {
      root.unmount();
    });
  });

  it("captures Korean IME composition via hidden textarea and translates wheel scroll to touch gestures (PD-203, PD-213)", async () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 0, 300, 600),
    );

    try {
      await act(async () => {
        root.render(
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(DeviceStreamView, {
              environmentId: ENV_ID,
              platform: "ios",
              deviceId: DEVICE_ID,
              deviceName: "GOAT Dev iPhone",
              physical: true,
              hostId: HOST_ID,
              visible: true,
              allowPhoneView: false,
            }),
          ),
        );
      });

      const ime = host.querySelector<HTMLTextAreaElement>("textarea[data-device-ime]")!;
      expect(ime).not.toBeNull();
      expect(host.querySelector('[role="application"]')?.getAttribute("aria-label")).toBe("iOS Device screen");

      // IME composition suppresses sendKey while composing and commits Unicode text via sendText.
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

      // Wheel scroll over flat screen translates to touch begin -> move -> end.
      const screenEl = host.querySelector<HTMLElement>("[data-device-screen]")!;
      await act(async () => {
        screenEl.dispatchEvent(
          new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 150, clientY: 300, deltaY: 120 }),
        );
      });
      expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("begin", 0.5, 0.5);
      expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("move", 0.5, expect.any(Number));
      await act(async () => {
        vi.advanceTimersByTime(150);
      });
      expect(mockState.session?.stream.sendTouch).toHaveBeenCalledWith("end", 0.5, expect.any(Number));
    } finally {
      rectSpy.mockRestore();
      vi.useRealTimers();
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("renders a 1-line monochrome physical live control cap in DeviceWorkspace for Take over, Pause, and Resume (PD-218)", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes("/api/device/physical-ios/")) {
        calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
        return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "Content-Type": "application/json" } });
      }
      return new Response(JSON.stringify(makeDeviceState(true)), { status: 200, headers: { "Content-Type": "application/json" } });
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const baseDevice = {
      hostId: HOST_ID,
      id: DeviceId.make("00008130-PHYS"),
      platform: "ios" as const,
      name: "Jun iPhone",
      version: "iOS 27.0",
      booted: true,
      physical: true,
      transport: "usb",
      allowControl: true,
      paused: false,
    };

    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceWorkspace, {
            environmentId: ENV_ID,
            device: baseDevice,
            hostLabel: "This machine",
            hostKind: "local",
            hostDiagnostics: undefined,
            visible: true,
            onClose: vi.fn(),
            onPowerOff: vi.fn(),
          }),
        ),
      );
    });

    const bar = host.querySelector("[data-physical-control-bar]");
    expect(bar).not.toBeNull();
    expect(bar?.textContent).toContain("Control allowed");
    const buttons = [...bar!.querySelectorAll<HTMLButtonElement>("button")];
    const pauseBtn = buttons.find((b) => b.textContent?.trim() === "Pause");
    const takeoverBtn = buttons.find((b) => b.textContent?.trim() === "Take over manually");
    expect(pauseBtn).toBeDefined();
    expect(takeoverBtn).toBeDefined();

    await act(async () => {
      pauseBtn?.click();
      await Promise.resolve();
    });
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-PHYS/pause"))).toBe(true);

    await act(async () => {
      takeoverBtn?.click();
      await Promise.resolve();
    });
    expect(
      calls.some(
        (c) =>
          c.url.endsWith("/api/device/physical-ios/00008130-PHYS/control-mode") &&
          JSON.stringify(c.body) === JSON.stringify({ allowControl: false }),
      ),
    ).toBe(true);

    // Paused device shows Resume button.
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceWorkspace, {
            environmentId: ENV_ID,
            device: { ...baseDevice, paused: true } as unknown as React.ComponentProps<typeof DeviceWorkspace>["device"],
            hostLabel: "This machine",
            hostKind: "local",
            hostDiagnostics: undefined,
            visible: true,
            onClose: vi.fn(),
            onPowerOff: vi.fn(),
          }),
        ),
      );
    });
    const resumeBtn = [...host.querySelectorAll<HTMLButtonElement>("[data-physical-control-bar] button")].find(
      (b) => b.textContent?.trim() === "Resume",
    );
    expect(resumeBtn).toBeDefined();
    await act(async () => {
      resumeBtn?.click();
      await Promise.resolve();
    });
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-PHYS/resume"))).toBe(true);

    await act(async () => {
      root.unmount();
    });
  });

  it("surfaces real platform status messages and host diagnostics in DeviceSetup and DevicePanel (PD-205, PD-206)", async () => {
    const failedState: DeviceServiceState = {
      ...makeDeviceState(false),
      devices: [],
      hostStatus: "failed",
      hostStatusDetail: "xcrun simctl exited with code 72: Xcode license not accepted",
      hostStatuses: {
        [HOST_ID]: {
          status: "failed",
          detail: "xcrun simctl exited with code 72: Xcode license not accepted",
        },
      },
    };
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    // PlatformStatus displays the real status.message alongside Ready / Not detected.
    await act(async () => {
      root.render(
        createElement(PlatformStatus, {
          platform: "iOS",
          status: {
            ready: false,
            message: "Xcode is installed, but no iOS Simulator is available.",
          },
        }),
      );
    });
    expect(host.textContent).toContain("Not detected");
    expect(host.textContent).toContain("Xcode is installed, but no iOS Simulator is available.");

    // DeviceSetup shows real hostStatusDetail when hostStatus === "failed".
    globalThis.fetch = vi.fn(async () =>
      new Response(JSON.stringify(failedState), { status: 200, headers: { "Content-Type": "application/json" } }),
    ) as typeof fetch;
    await act(async () => {
      root.render(
        createElement(
          V1Boundary,
          null,
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(
              Dialog,
              { open: true },
              createElement(
                WizardPopup,
                null,
                createElement(DeviceSetup, { environmentId: ENV_ID, state: failedState }),
              ),
            ),
          ),
        ),
      );
    });
    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="alert"]')?.textContent).toContain(
        "xcrun simctl exited with code 72: Xcode license not accepted",
      );
    });

    // DevicePanel surfaces real hostStatusDetail when host failed & empty.
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DevicePanel, {
            mode: "inline",
            threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
            surface: { id: "device-failed" as `device:${string}`, kind: "device" },
            visible: true,
            onDismissSetup: () => {},
          }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(host.textContent).toContain("xcrun simctl exited with code 72: Xcode license not accepted");

    // DevicePanel preserves real discovery detail when host is ready with diagnostics.
    resetDeviceStateStoreForTests();
    const readyWarningState: DeviceServiceState = {
      ...makeDeviceState(false),
      hostStatus: "ready",
      hostStatuses: {
        [HOST_ID]: {
          status: "ready",
          detail: "adb server timed out listing Android emulators",
        },
      },
    };
    globalThis.fetch = vi.fn(async () =>
      new Response(JSON.stringify(readyWarningState), { status: 200, headers: { "Content-Type": "application/json" } }),
    ) as typeof fetch;
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DevicePanel, {
            mode: "inline",
            threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
            surface: { id: "device-diag" as `device:${string}`, kind: "device" },
            visible: true,
            onDismissSetup: () => {},
          }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(host.textContent).toContain("adb server timed out listing Android emulators");

    await act(async () => {
      root.unmount();
    });
  });

  it("skips simulator detail and action RPCs and hides simulator-only controls for physical iOS in DeviceWorkspace", async () => {
    const requestedUrls: string[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      requestedUrls.push(url);
      if (url.endsWith("/api/device/detail")) {
        return new Response(
          JSON.stringify({
            hostId: HOST_ID,
            deviceId: "SIM-IPHONE-1",
            settings: { appearance: "light", textSize: "default" },
            foregroundApp: null,
            readAt: new Date().toISOString(),
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(JSON.stringify(makeDeviceState(true)), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    // 1. Physical iOS device must NOT call /api/device/detail or /api/device/action
    //    and must hide simulator-only Appearance, Text size, and Tools buttons.
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceWorkspace, {
            environmentId: ENV_ID,
            device: {
              hostId: HOST_ID,
              id: DeviceId.make("00008140-PHYS-GUARD"),
              platform: "ios",
              name: "Physical iPhone",
              version: "iOS 27.2",
              booted: true,
              physical: true,
              transport: "usb",
              allowControl: false,
              paused: false,
            } as unknown as React.ComponentProps<typeof DeviceWorkspace>["device"],
            hostLabel: "This machine",
            hostKind: "local",
            hostDiagnostics: undefined,
            visible: true,
            onClose: vi.fn(),
            onPowerOff: vi.fn(),
          }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(requestedUrls.some((url) => url.includes("/api/device/detail"))).toBe(false);
    expect(requestedUrls.some((url) => url.includes("/api/device/action"))).toBe(false);
    expect(host.querySelector('[data-physical-control-bar]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Device tools"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Text size"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Switch to dark mode"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Home"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Save screenshot"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="More device actions"]')).not.toBeNull();
    expect(host.querySelector('[role="alert"]')).toBeNull();

    // 2. Non-physical iOS Simulator still loads /api/device/detail and exposes Device tools.
    requestedUrls.length = 0;
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceWorkspace, {
            environmentId: ENV_ID,
            device: {
              hostId: HOST_ID,
              id: DeviceId.make("SIM-IPHONE-1"),
              platform: "ios",
              name: "iPhone 17 Simulator",
              version: "iOS 27.0",
              booted: true,
              physical: false,
            },
            hostLabel: "This machine",
            hostKind: "local",
            hostDiagnostics: undefined,
            visible: true,
            onClose: vi.fn(),
            onPowerOff: vi.fn(),
          }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    await vi.waitFor(() => {
      expect(requestedUrls.some((url) => url.includes("/api/device/detail"))).toBe(true);
    });
    expect(host.querySelector('[data-physical-control-bar]')).toBeNull();
    expect(host.querySelector('button[aria-label="Device tools"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Text size"]')).not.toBeNull();

    await act(async () => {
      root.unmount();
    });
  });

  it("emits cancel on pointercancel, lostpointercapture, and unmount cleanup instead of end", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    await act(async () => root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, { environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, hostId: HOST_ID, visible: true }))));
    const screen = host.querySelector<HTMLElement>("[data-device-screen]");
    expect(screen).not.toBeNull();
    if (!screen) { rectSpy.mockRestore(); return; }
    screen.setPointerCapture = vi.fn();
    const ptr = (type: string, id: number, x: number, y: number) => { const e = new MouseEvent(type, { bubbles: true, button: 0, clientX: x, clientY: y }); Object.defineProperty(e, "pointerId", { value: id }); return e; };
    await act(async () => { screen.dispatchEvent(ptr("pointerdown", 1, 20, 30)); screen.dispatchEvent(ptr("pointercancel", 1, 25, 35)); });
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.25, 0.35);
    await act(async () => { screen.dispatchEvent(ptr("pointerdown", 2, 40, 50)); screen.dispatchEvent(ptr("lostpointercapture", 2, 0, 0)); });
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.4, 0.5);
    await act(async () => { screen.dispatchEvent(ptr("pointerdown", 3, 60, 70)); });
    await act(async () => root.unmount());
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.6, 0.7);
    expect(sess.stream.sendTouch.mock.calls.some(([phase]) => phase === "end")).toBe(false);
    rectSpy.mockRestore();
  });

  it("yields and releases live device control capture on Escape without forwarding Escape to the device (PD-204)", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const onYieldControl = vi.fn();
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const rectSpy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(0, 0, 100, 100));
    await act(async () =>
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceStreamView, {
            environmentId: ENV_ID,
            platform: "ios",
            deviceId: DEVICE_ID,
            hostId: HOST_ID,
            visible: true,
            onYieldControl,
          }),
        ),
      ),
    );
    const appEl = host.querySelector<HTMLElement>('[role="application"]');
    const imeEl = host.querySelector<HTMLTextAreaElement>("[data-device-ime]");
    const screen = host.querySelector<HTMLElement>("[data-device-screen]");
    expect(appEl).not.toBeNull();
    expect(imeEl).not.toBeNull();
    expect(screen).not.toBeNull();
    if (!appEl || !imeEl || !screen) {
      rectSpy.mockRestore();
      return;
    }
    screen.setPointerCapture = vi.fn();
    const ptrDown = new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 30, clientY: 40 });
    Object.defineProperty(ptrDown, "pointerId", { value: 7 });
    await act(async () => {
      screen.dispatchEvent(ptrDown);
    });
    expect(document.activeElement).toBe(imeEl);

    await act(async () => {
      imeEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      imeEl.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(sess.stream.sendTouch).toHaveBeenLastCalledWith("cancel", 0.3, 0.4);
    expect(sess.stream.sendKey).not.toHaveBeenCalled();
    expect(document.activeElement).not.toBe(imeEl);
    expect(document.activeElement).not.toBe(appEl);
    expect(onYieldControl).toHaveBeenCalledTimes(1);

    // Also works when focus is directly on the application container.
    appEl.focus();
    expect(document.activeElement).toBe(appEl);
    await act(async () => {
      appEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      appEl.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(sess.stream.sendKey).not.toHaveBeenCalled();
    expect(document.activeElement).not.toBe(appEl);
    expect(onYieldControl).toHaveBeenCalledTimes(2);

    await act(async () => root.unmount());
    rectSpy.mockRestore();
  });

  it("keeps an Escape on the focused preview from reaching app shortcuts behind it; Escape elsewhere still does", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const onYieldControl = vi.fn();
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    await act(async () => root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, { environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, hostId: HOST_ID, visible: true, onYieldControl }))));
    const appEl = host.querySelector<HTMLElement>('[role="application"]');
    expect(appEl).not.toBeNull();
    appEl?.focus();
    const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => { appEl?.dispatchEvent(escape); });
    expect(onYieldControl).toHaveBeenCalledTimes(1);
    expect(escape.defaultPrevented).toBe(true);
    expect(behind).not.toHaveBeenCalled();
    // Focus left the preview: the next Escape is the app's again.
    await act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(onYieldControl).toHaveBeenCalledTimes(1);
    expect(behind).toHaveBeenCalledTimes(1);
    window.removeEventListener("keydown", behind);
    await act(async () => root.unmount());
    rectSpy.mockRestore();
  });

  it("stops the stream (0 fps) while the preview is off screen and resumes when it shows again", async () => {
    const sess = makeSession();
    mockState.session = sess;
    const observers: Array<(entries: Array<Partial<IntersectionObserverEntry>>) => void> = [];
    const original = globalThis.IntersectionObserver;
    globalThis.IntersectionObserver = class {
      constructor(callback: (entries: Array<Partial<IntersectionObserverEntry>>) => void) { observers.push(callback); }
      observe() {}
      disconnect() {}
      unobserve() {}
      takeRecords() { return []; }
    } as unknown as typeof IntersectionObserver;
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 100, 100));
    await act(async () => root.render(createElement(AppAtomRegistryProvider, null, createElement(DeviceStreamView, { environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, hostId: HOST_ID, visible: true }))));
    const report = async (onScreen: boolean) => act(async () => {
      for (const callback of observers) callback([{ isIntersecting: onScreen, intersectionRect: new DOMRect(0, 0, onScreen ? 100 : 0, onScreen ? 100 : 0) }]);
    });
    const tap = async () => {
      const screen = host.querySelector<HTMLElement>("[data-device-screen]");
      if (!screen) return;
      screen.setPointerCapture = vi.fn();
      const down = new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 10, clientY: 10 });
      Object.defineProperty(down, "pointerId", { value: 9 });
      await act(async () => { screen.dispatchEvent(down); });
    };
    expect(observers.length).toBeGreaterThan(0);
    await report(false);
    await tap();
    expect(sess.stream.sendTouch).not.toHaveBeenCalled();
    await report(true);
    await tap();
    expect(sess.stream.sendTouch).toHaveBeenCalledWith("begin", 0.1, 0.1);
    await act(async () => root.unmount());
    rectSpy.mockRestore();
    globalThis.IntersectionObserver = original;
    window.matchMedia = originalMatchMedia;
  });

  describe("held back pictures and snapshots", () => {
    const show = async () => {
      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);
      await act(async () => {
        root.render(
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(DeviceStreamView, {
              environmentId: ENV_ID,
              platform: "ios",
              deviceId: DEVICE_ID,
              deviceName: "GOAT Dev iPad",
              hostId: HOST_ID,
              visible: true,
            }),
          ),
        );
      });
      return { host, close: () => act(async () => root.unmount()) };
    };

    it.each([
      ["privacy", "Screen is hidden for privacy"],
      ["lock_unknown", "Waiting for the device"],
      ["locked", "Device is locked"],
      ["paused", "Device is paused"],
    ] as const)("explains the %s curtain calmly, never as an error or as loading", async (curtain, title) => {
      mockState.session = makeSession({ status: "connecting", hasFrame: false, curtain });
      const { host, close } = await show();
      const view = host.querySelector(`[data-device-curtain="${curtain}"]`);
      expect(view?.textContent).toContain(title);
      expect(view?.closest('[role="status"]')).not.toBeNull();
      expect(host.querySelector('[role="alert"]')).toBeNull();
      expect(host.textContent).not.toContain("Connecting video");
      expect(host.textContent).not.toContain("Reconnect");
      await close();
    });

    it("still shows a stream failure as an alert", async () => {
      mockState.session = makeSession({ status: "error", hasFrame: false, streamError: { code: "pairing_required", message: "m" } });
      const { host, close } = await show();
      expect(host.querySelector('[role="alert"]')?.textContent).toContain("pairing_required");
      expect(host.querySelector("[data-device-curtain]")).toBeNull();
      await close();
    });

    it("offers live video again in snapshot mode only where the stream can retry it", async () => {
      const retryLiveVideo = vi.fn();
      mockState.session = { ...makeSession({ snapshotFallback: true }), retryLiveVideo };
      let view = await show();
      const button = view.host.querySelector<HTMLButtonElement>("[data-device-snapshot-fallback] button");
      expect(button?.textContent).toBe("Try live video");
      await act(async () => button?.click());
      expect(retryLiveVideo).toHaveBeenCalledTimes(1);
      await view.close();

      mockState.session = makeSession({ snapshotFallback: true });
      view = await show();
      expect(view.host.querySelector("[data-device-snapshot-fallback]")).not.toBeNull();
      expect(view.host.querySelector("[data-device-snapshot-fallback] button")).toBeNull();
      await view.close();
    });
  });

  it("surfaces stream status detail while connecting and falls back to Connecting video… when empty", async () => {
    mockState.session = makeSession({ status: "connecting", hasFrame: false, detail: "Stream stalled, reconnecting…" });
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceStreamView, {
            environmentId: ENV_ID,
            platform: "ios",
            deviceId: DEVICE_ID,
            deviceName: "GOAT Dev iPhone",
            hostId: HOST_ID,
            visible: true,
          }),
        ),
      );
    });
    expect(host.textContent).toContain("Stream stalled, reconnecting…");
    expect(host.textContent).not.toContain("Connecting video…");

    mockState.session = makeSession({ status: "connecting", hasFrame: false, detail: undefined });
    await act(async () => {
      root.render(
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(DeviceStreamView, {
            environmentId: ENV_ID,
            platform: "ios",
            deviceId: DeviceId.make("SIM-GOAT-DEV-2"),
            deviceName: "GOAT Dev iPhone",
            hostId: HOST_ID,
            visible: true,
          }),
        ),
      );
    });
    expect(host.textContent).toContain("Connecting video…");

    await act(async () => root.unmount());
  });

  it("renders a Pause/Resume banner in DeviceWorkspace for paused simulators and emulators and posts /api/device/resume", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/resume")) {
        calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
        return new Response(JSON.stringify(makeDeviceState(true)), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(JSON.stringify(makeDeviceState(true)), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    for (const target of [
      { id: DeviceId.make("SIM-PAUSED-IOS"), platform: "ios" as const, name: "iPhone 18 Sim", version: "iOS 27.0" },
      { id: DeviceId.make("emulator-5554"), platform: "android" as const, name: "Pixel 10 Emu", version: "Android 16" },
    ]) {
      calls.length = 0;
      await act(async () => {
        root.render(
          createElement(
            AppAtomRegistryProvider,
            null,
            createElement(DeviceWorkspace, {
              environmentId: ENV_ID,
              device: {
                hostId: HOST_ID,
                id: target.id,
                platform: target.platform,
                name: target.name,
                version: target.version,
                booted: true,
                physical: false,
                paused: true,
              } as DeviceServiceState["devices"][number],
              hostLabel: "This machine",
              hostKind: "local",
              hostDiagnostics: undefined,
              visible: true,
              onClose: vi.fn(),
              onPowerOff: vi.fn(),
            }),
          ),
        );
      });

      const bar = host.querySelector("[data-device-pause-bar]");
      expect(bar).not.toBeNull();
      expect(bar?.textContent).toContain("Paused");
      const resumeBtn = [...bar!.querySelectorAll<HTMLButtonElement>("button")].find(
        (b) => b.textContent?.trim() === "Resume",
      );
      expect(resumeBtn).toBeDefined();

      await act(async () => {
        resumeBtn?.click();
        await Promise.resolve();
      });
      expect(calls).toEqual([
        {
          url: expect.stringContaining("/api/device/resume"),
          body: { deviceId: target.id, hostId: HOST_ID },
        },
      ]);
    }

    await act(async () => root.unmount());
  });
});
