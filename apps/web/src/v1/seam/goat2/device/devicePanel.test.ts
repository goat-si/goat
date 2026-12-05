// @vitest-environment jsdom
import { resolveDeviceModelId } from "@goat/client-runtime/device/model";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  DeviceHostId,
  DeviceId,
  EnvironmentId,
  ThreadId,
  type DeviceDetail,
  type DeviceServiceState,
  type DeviceSession,
} from "@goat/contracts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fitDeviceFrame } from "../../../components/device/deviceFrameLayout";
import { deviceKeyboard, deviceModel } from "../../../components/device/deviceModels";
import {
  deviceAction,
  deviceClose,
  deviceConfigure,
  deviceDetail,
  deviceErase,
  deviceList,
  deviceOpen,
  deviceShutdown,
  getActiveHostHttpConfig,
  renewDeviceHubAccess,
  resetDeviceStateStoreForTests,
  useDeviceState,
} from "../../state/device";
import { V1DeviceTab } from "./V1DeviceTab";
import { setGoat2Navigator } from "../../npm/tanstack-react-router";

class FakeEventSource {
  static instances: FakeEventSource[] = [];
  readonly url: string;
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  private listeners = new Map<string, Set<(event: MessageEvent) => void>>();

  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }

  addEventListener(type: string, listener: (event: MessageEvent) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  emit(type: string, data: unknown): void {
    const event = { data: JSON.stringify(data) } as MessageEvent;
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  close(): void {
    this.closed = true;
  }
}

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-18-PRO");
const THREAD_ID = ThreadId.make("thread-device-1");

function sampleState(overrides: Partial<DeviceServiceState> = {}): DeviceServiceState {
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
    hostStatuses: {
      [HOST_ID]: { status: "ready" },
    },
    devices: [
      {
        hostId: HOST_ID,
        id: DEVICE_ID,
        platform: "ios",
        name: "iPhone 18 Pro",
        version: "iOS 26.0",
        booted: false,
        physical: false,
      },
    ],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
    ...overrides,
  };
}

function jsonResponse(payload: unknown, status = 200): Response {
  return new Response(JSON.stringify(payload), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("Stage 1 Device 3D model resolution & layout", () => {
  it("resolves iPhone 18 Pro and iPhone 18 Pro Max model IDs and .glb URLs", () => {
    expect(resolveDeviceModelId("ios", "iPhone 18 Pro")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iphone 18 pro max")).toBe("iphone-18-pro-max");
    expect(resolveDeviceModelId("android", "iPhone 18 Pro")).toBeNull();

    const pro = deviceModel("ios", "iPhone 18 Pro");
    const proMax = deviceModel("ios", "iPhone 18 Pro Max");
    expect(pro?.id).toBe("iphone-18-pro");
    expect(pro?.url).toContain("iphone-18-pro.glb");
    expect(proMax?.id).toBe("iphone-18-pro-max");
    expect(proMax?.url).toContain("iphone-18-pro-max.glb");

    expect(deviceModel("ios", "iPhone Duo")).toMatchObject({ id: "iphone-duo", url: expect.stringContaining("iphone-duo.glb") });
    expect(deviceModel("ios", "iPad Pro 13-inch (M5)")).toMatchObject({ id: "ipad-pro-13-m5", url: expect.stringContaining("ipad-pro-13-m5.glb") });
    expect(deviceKeyboard("ios", "iPad Pro 13-inch (M5)")).toMatchObject({ id: "ipad-pro-13-m5-magic-keyboard", modelId: "ipad-pro-13-m5", url: expect.stringContaining("ipad-pro-13-m5-magic-keyboard.glb") });
  });

  it("fits portrait and landscape frames inside available container bounds with rail inset", () => {
    expect(fitDeviceFrame(0.5, 400, 600, 56)).toEqual({ width: 300, height: 600 });
    expect(fitDeviceFrame(0.5, 256, 600, 56)).toEqual({ width: 200, height: 400 });
    expect(fitDeviceFrame(0.5, 40, 600, 56)).toEqual({ width: 0, height: 0 });
  });
});

describe("Device HTTP/SSE seam client and V1DeviceTab", () => {
  const originalFetch = globalThis.fetch;
  const originalEventSource = globalThis.EventSource;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    FakeEventSource.instances = [];
    resetDeviceStateStoreForTests();
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "secret-bearer" };
    globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
  });

  afterEach(() => {
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
    document.body.innerHTML = "";
  });

  it("derives HTTP origin and token from active host config", () => {
    expect(getActiveHostHttpConfig()).toEqual({
      httpBase: "http://127.0.0.1:49201",
      token: "secret-bearer",
    });
    window.goat2Host = { wsUrl: "wss://remote.example:8443/ws", token: "tok-2" };
    expect(getActiveHostHttpConfig()).toEqual({
      httpBase: "https://remote.example:8443",
      token: "tok-2",
    });
  });

  it("routes all device RPC helpers and ticket renewal to host HTTP endpoints", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null; body: unknown }> = [];
    const detail: DeviceDetail = {
      hostId: HOST_ID,
      deviceId: DEVICE_ID,
      settings: { appearance: "dark" },
      foregroundApp: null,
      readAt: "2026-12-03T00:00:00.000Z",
    };
    const session: DeviceSession = {
      threadId: THREAD_ID,
      hostId: HOST_ID,
      deviceId: DEVICE_ID,
      platform: "ios",
      openedAt: "2026-12-03T00:00:00.000Z",
    };

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
      calls.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("Authorization"),
        body,
      });
      if (url.endsWith("/api/device/list")) return jsonResponse(sampleState({ revision: 2 }));
      if (url.endsWith("/api/device/configure")) return jsonResponse(sampleState({ revision: 3 }));
      if (url.endsWith("/api/device/open")) return jsonResponse(session);
      if (url.endsWith("/api/device/close")) return jsonResponse({});
      if (url.endsWith("/api/device/shutdown")) return jsonResponse({});
      if (url.endsWith("/api/device/erase")) return jsonResponse({});
      if (url.endsWith("/api/device/detail")) return jsonResponse(detail);
      if (url.endsWith("/api/device/action")) return jsonResponse(detail);
      if (url.endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "hub-ticket-1", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      return jsonResponse(sampleState());
    }) as typeof fetch;

    await deviceList({ inspectOnly: true });
    await deviceConfigure({ enabled: true, agentAccessEnabled: false, onboardingCompleted: true });
    await deviceOpen({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" });
    await deviceClose({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DEVICE_ID, shutdown: true });
    await deviceShutdown({ hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" });
    await deviceErase({ hostId: HOST_ID, deviceId: DEVICE_ID });
    await deviceDetail({ hostId: HOST_ID, deviceId: DEVICE_ID });
    await deviceAction({ hostId: HOST_ID, deviceId: DEVICE_ID, type: "setAppearance", value: "dark" });
    const access = await renewDeviceHubAccess(ENV_ID, "local");

    expect(calls.every((call) => call.auth === "Bearer secret-bearer")).toBe(true);
    expect(calls.find((c) => c.url.endsWith("/api/device/configure"))?.body).toEqual({
      enableDeviceSupport: true,
      enableAgentDeviceAccess: false,
      onboardingCompleted: true,
    });
    expect(calls.find((c) => c.url.endsWith("/api/device/erase"))?.body).toEqual({
      hostId: HOST_ID,
      deviceId: DEVICE_ID,
    });
    expect(access).toEqual({
      httpBase: "http://127.0.0.1:49201/api/device-hub",
      wsBase: "ws://127.0.0.1:49201/api/device-hub",
      query: { wsTicket: "hub-ticket-1", hostId: "local" },
      credentials: false,
    });
  });

  it("loads initial state, subscribes to SSE with wsTicket, and updates on pushed revisions", async () => {
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device/state")) return jsonResponse(sampleState({ revision: 1 }));
      if (url.endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "sse-ticket-42", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      return jsonResponse({});
    }) as typeof fetch;

    let latestState: DeviceServiceState | null = null;
    function Probe() {
      const { state } = useDeviceState(ENV_ID);
      latestState = state;
      return createElement("div", null, `${state.revision}:${state.devices.length}`);
    }

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(createElement(Probe));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(latestState?.revision).toBe(1);
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(FakeEventSource.instances[0]?.url).toBe(
      "http://127.0.0.1:49201/api/device/events?wsTicket=sse-ticket-42",
    );

    await act(async () => {
      FakeEventSource.instances[0]?.emit("state", sampleState({ revision: 5 }));
    });
    expect(latestState?.revision).toBe(5);

    await act(async () => {
      root.unmount();
    });
    expect(FakeEventSource.instances[0]?.closed).toBe(true);
  });

  it("renders V1DeviceTab inside [data-v1] and triggers POST /api/device/erase on confirmation", async () => {
    const eraseBodies: unknown[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/state") || url.endsWith("/api/device/list")) {
        return jsonResponse(sampleState({ revision: 2 }));
      }
      if (url.endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "tab-ticket", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/erase")) {
        eraseBodies.push(typeof init?.body === "string" ? JSON.parse(init.body) : null);
        return jsonResponse({});
      }
      return jsonResponse({});
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const threadRef = scopeThreadRef(ENV_ID, THREAD_ID);

    await act(async () => {
      root.render(
        createElement(V1DeviceTab, {
          mode: "inline",
          threadRef,
          surface: { id: "device-1", kind: "device" },
          visible: true,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(host.querySelector('[data-v1][data-right-panel="device"]')).not.toBeNull();
    expect(host.textContent).toContain("iPhone 18 Pro");

    const eraseTrigger = host.querySelector<HTMLButtonElement>('button[aria-label="Erase iPhone 18 Pro"]');
    expect(eraseTrigger).not.toBeNull();
    await act(async () => {
      eraseTrigger?.click();
    });
    const confirmErase = host.querySelector<HTMLButtonElement>('button[aria-label="Confirm erase iPhone 18 Pro"]');
    expect(confirmErase).not.toBeNull();
    await act(async () => {
      confirmErase?.click();
      await Promise.resolve();
    });

    expect(eraseBodies).toEqual([{ hostId: HOST_ID, deviceId: DEVICE_ID }]);

    await act(async () => {
      root.unmount();
    });
  });

  it("links the agent access bar to Settings › Devices", async () => {
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "tab-ticket", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      return jsonResponse(sampleState({ revision: 2 }));
    }) as typeof fetch;
    const navigated: unknown[] = [];
    setGoat2Navigator((options) => navigated.push(options));
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        createElement(V1DeviceTab, {
          mode: "inline",
          threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
          surface: { id: "device-1", kind: "device" },
          visible: true,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    const link = await vi.waitFor(() => {
      const found = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
        (button) => button.textContent?.trim() === "Device settings",
      );
      expect(found).toBeDefined();
      return found!;
    });
    await act(async () => {
      link.click();
    });
    expect(navigated).toEqual([{ to: "/settings/devices" }]);
    setGoat2Navigator(() => {});
    await act(async () => {
      root.unmount();
    });
  });
});
