// @vitest-environment jsdom
import { resolveDeviceModelId } from "~/runtime-overrides/client-runtime/device/model.ts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import {
  DeviceHostId,
  DeviceId,
  EnvironmentId,
  ThreadId,
  type DeviceDetail,
  type DeviceServiceState,
  type DeviceSession,
} from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fitDeviceFrame } from "../components/device/deviceFrameLayout";
import { deviceKeyboard, deviceModel } from "../components/device/deviceModels";
import {
  deviceAction,
  deviceAdbPair,
  deviceAdbConnect,
  deviceAdbDisconnect,
  deviceAndroidControlMode,
  devicePhysicalInputTicket,
  devicePhysicalList,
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
} from "../state/device";
import { V1DeviceTab } from "./V1DeviceTab";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";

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

describe("Device 3D model resolution & layout", () => {
  it("resolves supported iPhone and iPad models and their .glb URLs", () => {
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

  it("pairs and connects with separate addresses, and never exposes pairing codes in errors", async () => {
    const calls: Array<{ url: string; init?: RequestInit | undefined }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), init });
      if (String(input).endsWith('/pair')) return new Response('failure 123456', { status: 400 });
      return jsonResponse({ duplicateTransport: true });
    }) as typeof fetch;
    await expect(deviceAdbPair({ address: ' host:123 ', pairingCode: '123456' })).rejects.not.toThrow('123456');
    expect(JSON.parse(String(calls[0]?.init?.body))).toEqual({ address: 'host:123', pairingCode: '123456' });
    await expect(deviceAdbPair({ address: 'host:123', pairingCode: 'abc' })).rejects.toThrow();
    await expect(deviceAdbConnect({ address: 'host:456' })).resolves.toEqual({ duplicateTransport: true });
    expect(calls[1]?.url).toContain('/api/device/adb/connect');
  });

  it("posts physical Android control grants and surfaces the host's refusal", async () => {
    const calls: Array<{ url: string; init?: RequestInit | undefined }> = [];
    let answer: Response = jsonResponse({ ok: true, serial: "R5CT1234", allowControl: true });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), init });
      if (String(input).endsWith("/api/device/android/control-mode")) return answer;
      return jsonResponse(sampleState());
    }) as typeof fetch;
    await expect(deviceAndroidControlMode({ serial: "  ", allowControl: true })).rejects.toThrow("Device serial is required.");
    expect(calls).toEqual([]);
    await expect(deviceAndroidControlMode({ serial: " R5CT1234 ", allowControl: true, hostId: "local" })).resolves.toEqual({ ok: true, serial: "R5CT1234", allowControl: true });
    const sent = calls.find((call) => call.url.endsWith("/api/device/android/control-mode"))!;
    expect(sent.init?.method).toBe("POST");
    expect(JSON.parse(String(sent.init?.body))).toEqual({ serial: "R5CT1234", allowControl: true, hostId: "local" });
    expect(new Headers(sent.init?.headers).get("Authorization")).toBe("Bearer secret-bearer");
    answer = jsonResponse({ ok: true, serial: "R5CT1234", allowControl: false });
    await deviceAndroidControlMode({ serial: "R5CT1234", allowControl: false });
    expect(JSON.parse(String(calls.filter((call) => call.url.endsWith("/api/device/android/control-mode"))[1]?.init?.body))).toEqual({ serial: "R5CT1234", allowControl: false });
    answer = jsonResponse({ ok: false, message: "Phone is not ready" });
    await expect(deviceAndroidControlMode({ serial: "R5CT1234", allowControl: true })).rejects.toThrow("Phone is not ready");
    answer = jsonResponse({ ok: false });
    await expect(deviceAndroidControlMode({ serial: "R5CT1234", allowControl: true })).rejects.toThrow("The host did not change control of the device.");
  });

  it("validates wireless ports and accepts safe mDNS disconnect serials", async () => {
    globalThis.fetch = vi.fn(async () => jsonResponse({})) as typeof fetch;
    expect(() => deviceAdbConnect({ address: "host:0" })).toThrow();
    expect(() => deviceAdbConnect({ address: "host:99999" })).toThrow();
    expect(() => deviceAdbDisconnect({ address: "bad _adb-tls-connect" })).toThrow();
    await expect(deviceAdbDisconnect({ address: "adb-123._adb-tls-connect._tcp" })).resolves.toEqual({});
  });

  it('normalizes physical iOS records in either response envelope', async () => {
    globalThis.fetch = vi.fn(async () => jsonResponse({ devices: [{ udid: 'a', name: 'Phone', product_type: 'iPhone', device_class: 'iPhone', ios_version: '18', transport: 'usb', paired_wifi: true, locked: false, paused: true, allow_control: false }] })) as typeof fetch;
    const devices = await devicePhysicalList();
    expect(devices[0]).toMatchObject({ udid: 'a', productType: 'iPhone', deviceClass: 'iPhone', iosVersion: '18', pairedWifi: true, allowControl: false });
  });

  it("validates udid and posts a UDID-bound JSON body for physical iOS input tickets", async () => {
    const calls: Array<{ url: string; method: string; body: unknown }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({
        url: String(input),
        method: init?.method ?? "GET",
        body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
      });
      return jsonResponse({ ticket: "in-ticket-1", expiresAtMs: 9_999_999_999, expiresInSecs: 60 });
    }) as typeof fetch;

    await expect(devicePhysicalInputTicket("   ")).rejects.toThrow("Device ID is required.");
    expect(calls).toHaveLength(0);

    const res = await devicePhysicalInputTicket("00008130-BOUND");
    expect(res.ticket).toBe("in-ticket-1");
    expect(calls).toEqual([
      {
        url: "http://127.0.0.1:49201/api/device/physical-ios/input-ticket",
        method: "POST",
        body: { udid: "00008130-BOUND" },
      },
    ]);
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

  it("preserves updateTool on /api/device/list requests and round-trips state cleanly (C-F07)", async () => {
    const bodies: Array<Record<string, unknown> | undefined> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/list")) {
        const parsed = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : undefined;
        bodies.push(parsed);
        return jsonResponse(sampleState({ revision: bodies.length + 10 }));
      }
      return jsonResponse(sampleState());
    }) as typeof fetch;

    const hubState = await deviceList({ updateTool: "hub" }, ENV_ID);
    const agentState = await deviceList(
      { inspectOnly: true, retryHostId: HOST_ID, updateTool: "agent" },
      ENV_ID,
    );

    expect(bodies).toEqual([
      { updateTool: "hub" },
      { inspectOnly: true, retryHostId: HOST_ID, updateTool: "agent" },
    ]);
    expect(hubState.revision).toBe(11);
    expect(agentState.revision).toBe(12);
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

    expect((latestState as DeviceServiceState | null)?.revision).toBe(1);
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(FakeEventSource.instances[0]?.url).toBe(
      "http://127.0.0.1:49201/api/device/events?wsTicket=sse-ticket-42",
    );

    await act(async () => {
      FakeEventSource.instances[0]?.emit("state", sampleState({ revision: 5 }));
    });
    expect((latestState as DeviceServiceState | null)?.revision).toBe(5);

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
          surface: { id: "device-1" as `device:${string}`, kind: "device" },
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
          surface: { id: "device-1" as `device:${string}`, kind: "device" },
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

  it("groups iOS and Android devices, hides Erase/Stop on physical devices, and wires Disconnect + operator Pause/Resume", async () => {
    const disconnectBodies: unknown[] = [];
    const physicalActions: Array<{ url: string; body: unknown }> = [];
    const mixedState = sampleState({
      revision: 3,
      hosts: [
        {
          id: HOST_ID,
          kind: "local",
          label: "This machine",
          platforms: [
            { platform: "ios", available: true },
            { platform: "android", available: true },
          ],
          hubInstalled: true,
          agentDeviceInstalled: true,
        },
      ],
      devices: [
        {
          hostId: HOST_ID,
          id: DeviceId.make("00008130-IOS"),
          platform: "ios",
          name: "Jun iPhone",
          version: "iOS 27.0",
          booted: true,
          physical: true,
          transport: "usb",
          paused: false,
          allowControl: false,
        } as DeviceServiceState["devices"][number],
        {
          hostId: HOST_ID,
          id: DeviceId.make("00008130-UNKNOWN"),
          platform: "ios",
          name: "Unknown State iPad",
          version: "iPadOS 27.0",
          booted: true,
          physical: true,
          transport: "wifi",
        } as DeviceServiceState["devices"][number],
        {
          hostId: HOST_ID,
          id: DeviceId.make("192.168.1.42:37123"),
          platform: "android",
          name: "Pixel 9 Pro",
          version: "Android 15",
          booted: true,
          physical: true,
          transport: "wifi",
        } as DeviceServiceState["devices"][number],
        {
          hostId: HOST_ID,
          id: DeviceId.make("emulator-5554"),
          platform: "android",
          name: "Pixel Emulator",
          version: "Android 15",
          booted: true,
          physical: false,
        },
      ],
    });

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "tab-ticket", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/adb/disconnect")) {
        disconnectBodies.push(JSON.parse(String(init?.body)));
        return jsonResponse({});
      }
      if (url.includes("/api/device/physical-ios/")) {
        physicalActions.push({ url, body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined });
        return jsonResponse({});
      }
      return jsonResponse(mixedState);
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        createElement(V1DeviceTab, {
          mode: "inline",
          threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
          surface: { id: "device-1" as `device:${string}`, kind: "device" },
          visible: true,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    await vi.waitFor(() => {
      expect(host.textContent).toContain("iOS & iPadOS Devices");
      expect(host.textContent).toContain("Android Devices");
    });

    expect(host.textContent).toContain("Jun iPhone");
    expect(host.textContent).toContain("Pixel 9 Pro");
    expect(host.textContent).toContain("Pixel Emulator");
    expect(host.textContent).toContain("Physical");
    expect(host.textContent).toContain("USB");
    expect(host.textContent).toContain("Wi-Fi");

    // Erase and Stop MUST be hidden for physical devices, present for emulator.
    expect(host.querySelector('button[aria-label="Erase Jun iPhone"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Stop Jun iPhone"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Erase Pixel 9 Pro"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Stop Pixel 9 Pro"]')).toBeNull();
    expect(host.querySelector('button[aria-label="Stop Pixel Emulator"]')).not.toBeNull();

    // Wireless ADB Disconnect calls /api/device/adb/disconnect.
    const disconnectButton = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Disconnect",
    );
    expect(disconnectButton).toBeDefined();
    await act(async () => {
      disconnectButton?.click();
      await Promise.resolve();
    });
    expect(disconnectBodies).toEqual([{ address: "192.168.1.42:37123" }]);

    // Physical iOS Pause calls /api/device/physical-ios/00008130-IOS/pause.
    const pauseButton = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Pause",
    );
    expect(pauseButton).toBeDefined();
    await act(async () => {
      pauseButton?.click();
      await Promise.resolve();
    });
    expect(physicalActions.some((entry) => entry.url.endsWith("/api/device/physical-ios/00008130-IOS/pause"))).toBe(true);

    // Physical iOS Control: Off toggle calls /api/device/physical-ios/00008130-IOS/control-mode { allowControl: true }.
    const controlButton = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Control: Off",
    );
    expect(controlButton).toBeDefined();
    await act(async () => {
      controlButton?.click();
      await Promise.resolve();
    });
    expect(
      physicalActions.some(
        (entry) =>
          entry.url.endsWith("/api/device/physical-ios/00008130-IOS/control-mode") &&
          JSON.stringify(entry.body) === JSON.stringify({ allowControl: true }),
      ),
    ).toBe(true);

    // Unknown paused state must render explicit "Control state unknown" rather than assuming Pause.
    expect(host.textContent).toContain("Unknown State iPad");
    expect(host.textContent).toContain("Control state unknown");

    await act(async () => {
      root.unmount();
    });
  });

  it("renders DeviceRuntimeAuthCard in DevicePanel when a thread session device reports waitAuth and wires Resume/TakeOver/Stop", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    const authState = sampleState({
      revision: 4,
      devices: [
        {
          hostId: HOST_ID,
          id: DeviceId.make("00008130-AUTH"),
          platform: "ios",
          name: "Jun iPhone Pro",
          version: "iOS 27.0",
          booted: true,
          physical: true,
          transport: "usb",
          paused: true,
          allowControl: true,
          waitAuth: { reason: "Face ID required", threadId: THREAD_ID },
        } as DeviceServiceState["devices"][number],
      ],
      sessions: [
        {
          threadId: THREAD_ID,
          hostId: HOST_ID,
          deviceId: DeviceId.make("00008130-AUTH"),
          platform: "ios",
          openedAt: "2026-12-05T00:00:00.000Z",
        },
      ],
    });

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
      if (url.endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "tab-ticket", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      if (url.includes("/api/device/physical-ios/") || url.endsWith("/api/device/close")) {
        calls.push({ url, body });
        return jsonResponse({});
      }
      return jsonResponse(authState);
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        createElement(V1DeviceTab, {
          mode: "inline",
          threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
          surface: { id: "device-1" as `device:${string}`, kind: "device" },
          visible: true,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    const dialog = await vi.waitFor(() => {
      const found = host.querySelector('[role="dialog"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(dialog.textContent).toContain("Jun iPhone Pro");
    expect(dialog.textContent).toContain("Face ID required");

    const clickCardBtn = async (label: string) => {
      const btn = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find(
        (item) => item.textContent?.trim() === label,
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn?.click();
        await Promise.resolve();
      });
    };

    await clickCardBtn("Resume");
    await clickCardBtn("Take over manually");
    await clickCardBtn("Stop (keep completed steps)");

    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-AUTH/resume"))).toBe(true);
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-AUTH/pause"))).toBe(true);
    expect(
      calls.some(
        (c) =>
          c.url.endsWith("/api/device/close") &&
          JSON.stringify(c.body) ===
            JSON.stringify({
              threadId: THREAD_ID,
              hostId: HOST_ID,
              deviceId: "00008130-AUTH",
              shutdown: false,
            }),
      ),
    ).toBe(true);

    await act(async () => {
      root.unmount();
    });
  });

  it("resets waitAuth dismissal when auth clears so an identical later prompt recurs, and ignores another thread's waitAuth", async () => {
    const makeAuthState = (
      revision: number,
      waitAuth: { reason: string; threadId: string } | null,
    ) =>
      sampleState({
        revision,
        devices: [
          {
            hostId: HOST_ID,
            id: DeviceId.make("00008130-RECUR"),
            platform: "ios",
            name: "Shared iPhone",
            version: "iOS 27.0",
            booted: true,
            physical: true,
            transport: "usb",
            paused: true,
            allowControl: true,
            ...(waitAuth ? { waitAuth } : {}),
          } as DeviceServiceState["devices"][number],
        ],
        sessions: [
          {
            threadId: THREAD_ID,
            hostId: HOST_ID,
            deviceId: DeviceId.make("00008130-RECUR"),
            platform: "ios",
            openedAt: "2026-12-05T00:00:00.000Z",
          },
        ],
      });

    let currentState = makeAuthState(10, { reason: "Face ID required", threadId: "other-thread-99" });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device-hub/ticket")) {
        return jsonResponse({ ticket: "tab-ticket", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });
      }
      return jsonResponse(currentState);
    }) as typeof fetch;

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        createElement(V1DeviceTab, {
          mode: "inline",
          threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
          surface: { id: "device-1" as `device:${string}`, kind: "device" },
          visible: true,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    // WaitAuth belonging to another thread MUST NOT render in this thread.
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    expect(host.querySelector('[role="dialog"]')).toBeNull();

    // 1) Matching thread waitAuth appears and receives focus on heading.
    currentState = makeAuthState(11, { reason: "Face ID required", threadId: THREAD_ID });
    await act(async () => {
      FakeEventSource.instances[0]?.emit("state", currentState);
    });
    const firstDialog = await vi.waitFor(() => {
      const found = host.querySelector('[role="dialog"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(document.activeElement).toBe(firstDialog.querySelector("h3"));

    // 2) Dismiss with Escape -> dialog hides.
    await act(async () => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    expect(host.querySelector('[role="dialog"]')).toBeNull();

    // 3) Auth clears -> then identical Face ID prompt recurs -> dialog MUST reappear!
    currentState = makeAuthState(12, null);
    await act(async () => {
      FakeEventSource.instances[0]?.emit("state", currentState);
    });
    currentState = makeAuthState(13, { reason: "Face ID required", threadId: THREAD_ID });
    await act(async () => {
      FakeEventSource.instances[0]?.emit("state", currentState);
    });
    await vi.waitFor(() => {
      expect(host.querySelector('[role="dialog"]')?.textContent).toContain("Face ID required");
    });

    await act(async () => {
      root.unmount();
    });
  });
});
