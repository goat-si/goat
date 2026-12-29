// @vitest-environment jsdom
import { resolveDeviceModelId } from "~/features/phone/viewer/model.ts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  DeviceHostId, DeviceId, EnvironmentId, ThreadId,
  type DeviceDetail, type DeviceServiceState, type DeviceSession,
} from "@goat2/contracts";
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fitDeviceFrame } from "../components/device/deviceFrameLayout";
import { deviceKeyboard, deviceModel } from "../components/device/deviceModels";
import {
  deviceAction, deviceAdbConnect, deviceAdbDisconnect, deviceAdbPair,
  deviceAndroidControlMode, deviceClose, deviceConfigure, deviceDetail,
  deviceErase, deviceList, deviceOpen, devicePhysicalInputTicket,
  devicePhysicalList, deviceShutdown, getActiveHostHttpConfig,
  renewDeviceHubAccess, resetDeviceStateStoreForTests, useDeviceState,
} from "../state/device";
import { V1DeviceTab } from "./V1DeviceTab";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";

class FakeEventSource {
  static instances: FakeEventSource[] = [];
  readonly url: string;
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  private listeners = new Map<string, Set<(event: MessageEvent) => void>>();
  constructor(url: string) { this.url = url; FakeEventSource.instances.push(this); }
  addEventListener(type: string, listener: (event: MessageEvent) => void): void {
    const set = this.listeners.get(type) ?? new Set();
    set.add(listener);
    this.listeners.set(type, set);
  }
  emit(type: string, data: unknown): void {
    const event = { data: JSON.stringify(data) } as MessageEvent;
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }
  close(): void { this.closed = true; }
}

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-18-PRO");
const THREAD_ID = ThreadId.make("thread-device-1");
const mountedRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

function sampleState(overrides: Partial<DeviceServiceState> = {}): DeviceServiceState {
  return {
    hosts: [{ id: HOST_ID, kind: "local", label: "This machine", platforms: [{ platform: "ios", available: true }], hubInstalled: true, agentDeviceInstalled: false }],
    hostStatus: "ready",
    hostStatuses: { [HOST_ID]: { status: "ready" } },
    devices: [{ hostId: HOST_ID, id: DEVICE_ID, platform: "ios", name: "iPhone 18 Pro", version: "iOS 26.0", booted: false, physical: false }],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
    ...overrides,
  };
}

const makeDevice = (id: string, overrides: Record<string, unknown> = {}) =>
  ({ hostId: HOST_ID, id: DeviceId.make(id), platform: "ios", name: "Jun iPhone", version: "iOS 27.0", booted: true, physical: true, ...overrides }) as DeviceServiceState["devices"][number];

const makeSession = (deviceId: string, openedAt = "2026-12-05T00:00:00.000Z"): DeviceSession =>
  ({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DeviceId.make(deviceId), platform: "ios", openedAt });

const jsonResponse = (payload: unknown, status = 200) =>
  new Response(JSON.stringify(payload), { status, headers: { "Content-Type": "application/json" } });

const ticketResponse = (ticket = "tab-ticket") =>
  jsonResponse({ ticket, expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 });

const parseJsonBody = (init?: RequestInit) => (typeof init?.body === "string" ? JSON.parse(init.body) : undefined);

const findButton = (root: ParentNode, label: string) =>
  [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);

async function clickButton(root: ParentNode, label: string): Promise<void> {
  const btn = findButton(root, label);
  expect(btn).toBeDefined();
  await act(async () => { btn?.click(); await Promise.resolve(); });
}

function mockFetch(handler: (url: string, init?: RequestInit) => Response | Promise<Response | undefined> | undefined): void {
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const res = await handler(url, init);
    if (res) return res;
    if (url.endsWith("/api/device-hub/ticket")) return ticketResponse();
    return jsonResponse(sampleState());
  }) as typeof fetch;
}

async function mountEl(el: ReactElement) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const entry = { root, host };
  mountedRoots.push(entry);
  await act(async () => { root.render(el); await Promise.resolve(); await Promise.resolve(); });
  return {
    host,
    unmount: async () => {
      const idx = mountedRoots.indexOf(entry);
      if (idx >= 0) mountedRoots.splice(idx, 1);
      await act(async () => root.unmount());
      host.remove();
    },
  };
}

const mountDeviceTab = () =>
  mountEl(
    createElement(V1DeviceTab, {
      mode: "inline",
      threadRef: scopeThreadRef(ENV_ID, THREAD_ID),
      surface: { id: "device-1" as `device:${string}`, kind: "device" },
      visible: true,
    }),
  );

describe("Device 3D model resolution & layout", () => {
  it("resolves supported iPhone and iPad models and their .glb URLs", () => {
    expect(resolveDeviceModelId("ios", "iPhone 18 Pro")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iphone 18 pro max")).toBe("iphone-18-pro-max");
    expect(resolveDeviceModelId("android", "iPhone 18 Pro")).toBeNull();

    for (const [name, id, glb] of [
      ["iPhone 18 Pro", "iphone-18-pro", "iphone-18-pro.glb"],
      ["iPhone 18 Pro Max", "iphone-18-pro-max", "iphone-18-pro-max.glb"],
      ["iPhone Duo", "iphone-duo", "iphone-duo.glb"],
      ["iPad Pro 13-inch (M5)", "ipad-pro-13-m5", "ipad-pro-13-m5.glb"],
    ] as const) {
      expect(deviceModel("ios", name)).toMatchObject({ id, url: expect.stringContaining(glb) });
    }
    expect(deviceKeyboard("ios", "iPad Pro 13-inch (M5)")).toMatchObject({
      id: "ipad-pro-13-m5-magic-keyboard", modelId: "ipad-pro-13-m5", url: expect.stringContaining("ipad-pro-13-m5-magic-keyboard.glb"),
    });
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

  afterEach(async () => {
    while (mountedRoots.length > 0) {
      const { root, host } = mountedRoots.pop()!;
      await act(async () => root.unmount());
      host.remove();
    }
    setGoat2Navigator(() => {});
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
    document.body.innerHTML = "";
  });

  it("derives HTTP origin and token from active host config", () => {
    expect(getActiveHostHttpConfig()).toEqual({ httpBase: "http://127.0.0.1:49201", token: "secret-bearer" });
    window.goat2Host = { wsUrl: "wss://remote.example:8443/ws", token: "tok-2" };
    expect(getActiveHostHttpConfig()).toEqual({ httpBase: "https://remote.example:8443", token: "tok-2" });
  });

  it("pairs and connects with separate addresses, and never exposes pairing codes in errors", async () => {
    const calls: Array<{ url: string; init?: RequestInit | undefined }> = [];
    mockFetch((url, init) => {
      calls.push({ url, init });
      return url.endsWith("/pair") ? new Response("failure 123456", { status: 400 }) : jsonResponse({ duplicateTransport: true });
    });

    await expect(deviceAdbPair({ address: " host:123 ", pairingCode: "123456" })).rejects.not.toThrow("123456");
    expect(parseJsonBody(calls[0]?.init)).toEqual({ address: "host:123", pairingCode: "123456" });
    await expect(deviceAdbPair({ address: "host:123", pairingCode: "abc" })).rejects.toThrow();
    await expect(deviceAdbConnect({ address: "host:456" })).resolves.toEqual({ duplicateTransport: true });
    expect(calls[1]?.url).toContain("/api/device/adb/connect");
  });

  it("posts physical Android control grants and surfaces the host's refusal", async () => {
    const calls: Array<{ url: string; init?: RequestInit | undefined }> = [];
    let answer: Response = jsonResponse({ ok: true, serial: "R5CT1234", allowControl: true });
    mockFetch((url, init) => {
      calls.push({ url, init });
      return url.endsWith("/api/device/android/control-mode") ? answer : undefined;
    });

    await expect(deviceAndroidControlMode({ serial: "  ", allowControl: true })).rejects.toThrow("Device serial is required.");
    expect(calls).toEqual([]);
    await expect(deviceAndroidControlMode({ serial: " R5CT1234 ", allowControl: true, hostId: "local" })).resolves.toEqual({
      ok: true, serial: "R5CT1234", allowControl: true,
    });
    const controlCalls = () => calls.filter((c) => c.url.endsWith("/api/device/android/control-mode"));
    const first = controlCalls()[0]!;
    expect(first.init?.method).toBe("POST");
    expect(parseJsonBody(first.init)).toEqual({ serial: "R5CT1234", allowControl: true, hostId: "local" });
    expect(new Headers(first.init?.headers).get("Authorization")).toBe("Bearer secret-bearer");

    answer = jsonResponse({ ok: true, serial: "R5CT1234", allowControl: false });
    await deviceAndroidControlMode({ serial: "R5CT1234", allowControl: false });
    expect(parseJsonBody(controlCalls()[1]?.init)).toEqual({ serial: "R5CT1234", allowControl: false });

    answer = jsonResponse({ ok: false, message: "Phone is not ready" });
    await expect(deviceAndroidControlMode({ serial: "R5CT1234", allowControl: true })).rejects.toThrow("Phone is not ready");
    answer = jsonResponse({ ok: false });
    await expect(deviceAndroidControlMode({ serial: "R5CT1234", allowControl: true })).rejects.toThrow("The host did not change control of the device.");
  });

  it("validates wireless ports and accepts safe mDNS disconnect serials", async () => {
    mockFetch(() => jsonResponse({}));
    expect(() => deviceAdbConnect({ address: "host:0" })).toThrow();
    expect(() => deviceAdbConnect({ address: "host:99999" })).toThrow();
    expect(() => deviceAdbDisconnect({ address: "bad _adb-tls-connect" })).toThrow();
    await expect(deviceAdbDisconnect({ address: "adb-123._adb-tls-connect._tcp" })).resolves.toEqual({});
  });

  it("normalizes physical iOS records in either response envelope", async () => {
    mockFetch(() =>
      jsonResponse({
        devices: [{ udid: "a", name: "Phone", product_type: "iPhone", device_class: "iPhone", ios_version: "18", transport: "usb", paired_wifi: true, locked: false, paused: true, allow_control: false }],
      }),
    );
    expect((await devicePhysicalList())[0]).toMatchObject({
      udid: "a", productType: "iPhone", deviceClass: "iPhone", iosVersion: "18", pairedWifi: true, allowControl: false,
    });
  });

  it("validates udid and posts a UDID-bound JSON body for physical iOS input tickets", async () => {
    const calls: Array<{ url: string; method: string; body: unknown }> = [];
    mockFetch((url, init) => {
      calls.push({ url, method: init?.method ?? "GET", body: parseJsonBody(init) });
      return jsonResponse({ ticket: "in-ticket-1", expiresAtMs: 9_999_999_999, expiresInSecs: 60 });
    });

    await expect(devicePhysicalInputTicket("   ")).rejects.toThrow("Device ID is required.");
    expect(calls).toHaveLength(0);
    expect((await devicePhysicalInputTicket("00008130-BOUND")).ticket).toBe("in-ticket-1");
    expect(calls).toEqual([{ url: "http://127.0.0.1:49201/api/device/physical-ios/input-ticket", method: "POST", body: { udid: "00008130-BOUND" } }]);
  });

  it("routes all device RPC helpers and ticket renewal to host HTTP endpoints", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null; body: unknown }> = [];
    const detail: DeviceDetail = { hostId: HOST_ID, deviceId: DEVICE_ID, settings: { appearance: "dark" }, foregroundApp: null, readAt: "2026-12-03T00:00:00.000Z" };
    const session = makeSession(DEVICE_ID, "2026-12-03T00:00:00.000Z");

    mockFetch((url, init) => {
      calls.push({ url, method: init?.method ?? "GET", auth: new Headers(init?.headers).get("Authorization"), body: parseJsonBody(init) });
      if (url.endsWith("/api/device/list")) return jsonResponse(sampleState({ revision: 2 }));
      if (url.endsWith("/api/device/configure")) return jsonResponse(sampleState({ revision: 3 }));
      if (url.endsWith("/api/device/open")) return jsonResponse(session);
      if (url.endsWith("/api/device/detail") || url.endsWith("/api/device/action")) return jsonResponse(detail);
      if (url.endsWith("/api/device-hub/ticket")) return ticketResponse("hub-ticket-1");
      if (url.endsWith("/close") || url.endsWith("/shutdown") || url.endsWith("/erase")) return jsonResponse({});
      return undefined;
    });

    await deviceList({ inspectOnly: true });
    await deviceConfigure({ enabled: true, agentAccessEnabled: false, onboardingCompleted: true });
    await deviceOpen({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" });
    await deviceClose({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: DEVICE_ID, shutdown: true });
    await deviceShutdown({ hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" });
    await deviceErase({ hostId: HOST_ID, deviceId: DEVICE_ID });
    await deviceDetail({ hostId: HOST_ID, deviceId: DEVICE_ID });
    await deviceAction({ hostId: HOST_ID, deviceId: DEVICE_ID, type: "setAppearance", value: "dark" });
    const access = await renewDeviceHubAccess(ENV_ID, "local");

    expect(calls.every((c) => c.auth === "Bearer secret-bearer")).toBe(true);
    expect(calls.find((c) => c.url.endsWith("/api/device/configure"))?.body).toEqual({
      enableDeviceSupport: true, enableAgentDeviceAccess: false, onboardingCompleted: true,
    });
    expect(calls.find((c) => c.url.endsWith("/api/device/erase"))?.body).toEqual({ hostId: HOST_ID, deviceId: DEVICE_ID });
    expect(access).toEqual({
      httpBase: "http://127.0.0.1:49201/api/device-hub",
      wsBase: "ws://127.0.0.1:49201/api/device-hub",
      query: { wsTicket: "hub-ticket-1", hostId: "local" },
      credentials: false,
    });
  });

  it("preserves updateTool on /api/device/list requests and round-trips state cleanly (C-F07)", async () => {
    const bodies: unknown[] = [];
    mockFetch((url, init) => {
      if (!url.endsWith("/api/device/list")) return undefined;
      bodies.push(parseJsonBody(init));
      return jsonResponse(sampleState({ revision: bodies.length + 10 }));
    });

    const hubState = await deviceList({ updateTool: "hub" }, ENV_ID);
    const agentState = await deviceList({ inspectOnly: true, retryHostId: HOST_ID, updateTool: "agent" }, ENV_ID);
    expect(bodies).toEqual([{ updateTool: "hub" }, { inspectOnly: true, retryHostId: HOST_ID, updateTool: "agent" }]);
    expect(hubState.revision).toBe(11);
    expect(agentState.revision).toBe(12);
  });

  it("loads initial state, subscribes to SSE with wsTicket, and updates on pushed revisions", async () => {
    mockFetch((url) => {
      if (url.endsWith("/api/device/state")) return jsonResponse(sampleState({ revision: 1 }));
      if (url.endsWith("/api/device-hub/ticket")) return ticketResponse("sse-ticket-42");
      return jsonResponse({});
    });

    let latestState: DeviceServiceState | null = null;
    function Probe() {
      const { state } = useDeviceState(ENV_ID);
      latestState = state;
      return createElement("div", null, `${state.revision}:${state.devices.length}`);
    }

    const { unmount } = await mountEl(createElement(Probe));
    expect((latestState as DeviceServiceState | null)?.revision).toBe(1);
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(FakeEventSource.instances[0]?.url).toBe("http://127.0.0.1:49201/api/device/events?wsTicket=sse-ticket-42");

    await act(async () => FakeEventSource.instances[0]?.emit("state", sampleState({ revision: 5 })));
    expect((latestState as DeviceServiceState | null)?.revision).toBe(5);
    await unmount();
    expect(FakeEventSource.instances[0]?.closed).toBe(true);
  });

  it("renders V1DeviceTab inside [data-v1] and triggers POST /api/device/erase on confirmation", async () => {
    const eraseBodies: unknown[] = [];
    mockFetch((url, init) => {
      if (url.endsWith("/api/device/state") || url.endsWith("/api/device/list")) return jsonResponse(sampleState({ revision: 2 }));
      if (url.endsWith("/api/device/erase")) { eraseBodies.push(parseJsonBody(init) ?? null); return jsonResponse({}); }
      return undefined;
    });

    const { host } = await mountDeviceTab();
    expect(host.querySelector('[data-v1][data-right-panel="device"]')).not.toBeNull();
    expect(host.textContent).toContain("iPhone 18 Pro");

    const eraseTrigger = host.querySelector<HTMLButtonElement>('button[aria-label="Erase iPhone 18 Pro"]');
    expect(eraseTrigger).not.toBeNull();
    await act(async () => eraseTrigger?.click());
    const confirmErase = host.querySelector<HTMLButtonElement>('button[aria-label="Confirm erase iPhone 18 Pro"]');
    expect(confirmErase).not.toBeNull();
    await act(async () => { confirmErase?.click(); await Promise.resolve(); });
    expect(eraseBodies).toEqual([{ hostId: HOST_ID, deviceId: DEVICE_ID }]);
  });

  it("links the agent access bar to Settings › Devices", async () => {
    mockFetch((url) => (url.endsWith("/api/device-hub/ticket") ? undefined : jsonResponse(sampleState({ revision: 2 }))));
    const navigated: unknown[] = [];
    setGoat2Navigator((options) => navigated.push(options));

    const { host } = await mountDeviceTab();
    const link = await vi.waitFor(() => {
      const found = findButton(host, "Device settings");
      expect(found).toBeDefined();
      return found!;
    });
    await act(async () => link.click());
    expect(navigated).toEqual([{ to: "/settings/devices" }]);
  });

  it("groups iOS and Android devices, hides Erase/Stop on physical devices, and wires Disconnect + operator Pause/Resume", async () => {
    const disconnectBodies: unknown[] = [];
    const physicalActions: Array<{ url: string; body: unknown }> = [];
    const mixedState = sampleState({
      revision: 3,
      hosts: [{
        id: HOST_ID, kind: "local", label: "This machine",
        platforms: [{ platform: "ios", available: true }, { platform: "android", available: true }],
        hubInstalled: true, agentDeviceInstalled: true,
      }],
      devices: [
        makeDevice("00008130-IOS", { name: "Jun iPhone", transport: "usb", paused: false, allowControl: false }),
        makeDevice("00008130-UNKNOWN", { name: "Unknown State iPad", version: "iPadOS 27.0", transport: "wifi" }),
        makeDevice("192.168.1.42:37123", { platform: "android", name: "Pixel 9 Pro", version: "Android 15", transport: "wifi" }),
        makeDevice("emulator-5554", { platform: "android", name: "Pixel Emulator", version: "Android 15", physical: false }),
      ],
    });

    mockFetch((url, init) => {
      if (url.endsWith("/api/device/adb/disconnect")) { disconnectBodies.push(parseJsonBody(init)); return jsonResponse({}); }
      if (url.includes("/api/device/physical-ios/")) { physicalActions.push({ url, body: parseJsonBody(init) }); return jsonResponse({}); }
      return url.endsWith("/api/device-hub/ticket") ? undefined : jsonResponse(mixedState);
    });

    const { host } = await mountDeviceTab();
    await vi.waitFor(() => {
      expect(host.textContent).toContain("iOS & iPadOS Devices");
      expect(host.textContent).toContain("Android Devices");
    });

    for (const label of ["Jun iPhone", "Pixel 9 Pro", "Pixel Emulator", "Physical", "USB", "Wi-Fi", "Unknown State iPad", "Control state unknown"]) {
      expect(host.textContent).toContain(label);
    }
    for (const absent of ["Erase Jun iPhone", "Stop Jun iPhone", "Erase Pixel 9 Pro", "Stop Pixel 9 Pro"]) {
      expect(host.querySelector(`button[aria-label="${absent}"]`)).toBeNull();
    }
    expect(host.querySelector('button[aria-label="Stop Pixel Emulator"]')).not.toBeNull();

    for (const label of ["Disconnect", "Pause", "Control: Off"]) await clickButton(host, label);
    expect(disconnectBodies).toEqual([{ address: "192.168.1.42:37123" }]);
    expect(physicalActions.some((e) => e.url.endsWith("/api/device/physical-ios/00008130-IOS/pause"))).toBe(true);
    expect(
      physicalActions.some(
        (e) => e.url.endsWith("/api/device/physical-ios/00008130-IOS/control-mode") && JSON.stringify(e.body) === JSON.stringify({ allowControl: true }),
      ),
    ).toBe(true);
  });

  it("renders DeviceRuntimeAuthCard in DevicePanel when a thread session device reports waitAuth and wires Resume/TakeOver/Stop", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    const authState = sampleState({
      revision: 4,
      devices: [
        makeDevice("00008130-AUTH", { name: "Jun iPhone Pro", transport: "usb", paused: true, allowControl: true, waitAuth: { reason: "Face ID required", threadId: THREAD_ID } }),
      ],
      sessions: [makeSession("00008130-AUTH")],
    });

    mockFetch((url, init) => {
      if (url.includes("/api/device/physical-ios/") || url.endsWith("/api/device/close")) {
        calls.push({ url, body: parseJsonBody(init) });
        return jsonResponse({});
      }
      return url.endsWith("/api/device-hub/ticket") ? undefined : jsonResponse(authState);
    });

    const { host } = await mountDeviceTab();
    const dialog = await vi.waitFor(() => {
      const found = host.querySelector('[role="dialog"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(dialog.textContent).toContain("Jun iPhone Pro");
    expect(dialog.textContent).toContain("Face ID required");

    for (const label of ["Resume", "Take over manually", "Stop (keep completed steps)"]) await clickButton(dialog, label);
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-AUTH/resume"))).toBe(true);
    expect(calls.some((c) => c.url.endsWith("/api/device/physical-ios/00008130-AUTH/pause"))).toBe(true);
    expect(
      calls.some(
        (c) => c.url.endsWith("/api/device/close") && JSON.stringify(c.body) === JSON.stringify({ threadId: THREAD_ID, hostId: HOST_ID, deviceId: "00008130-AUTH", shutdown: false }),
      ),
    ).toBe(true);
  });

  it("resets waitAuth dismissal when auth clears so an identical later prompt recurs, and ignores another thread's waitAuth", async () => {
    const makeAuthState = (revision: number, waitAuth: { reason: string; threadId: string } | null) =>
      sampleState({
        revision,
        devices: [makeDevice("00008130-RECUR", { name: "Shared iPhone", transport: "usb", paused: true, allowControl: true, ...(waitAuth ? { waitAuth } : {}) })],
        sessions: [makeSession("00008130-RECUR")],
      });

    let currentState = makeAuthState(10, { reason: "Face ID required", threadId: "other-thread-99" });
    mockFetch((url) => (url.endsWith("/api/device-hub/ticket") ? undefined : jsonResponse(currentState)));

    const { host } = await mountDeviceTab();
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    expect(host.querySelector('[role="dialog"]')).toBeNull();

    currentState = makeAuthState(11, { reason: "Face ID required", threadId: THREAD_ID });
    await act(async () => FakeEventSource.instances[0]?.emit("state", currentState));
    const firstDialog = await vi.waitFor(() => {
      const found = host.querySelector('[role="dialog"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(document.activeElement).toBe(firstDialog.querySelector("h3"));

    await act(async () => {
      document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(host.querySelector('[role="dialog"]')).toBeNull();

    for (const [rev, auth] of [[12, null], [13, { reason: "Face ID required", threadId: THREAD_ID }]] as const) {
      currentState = makeAuthState(rev, auth);
      await act(async () => FakeEventSource.instances[0]?.emit("state", currentState));
    }
    await vi.waitFor(() => expect(host.querySelector('[role="dialog"]')?.textContent).toContain("Face ID required"));
  });
});
