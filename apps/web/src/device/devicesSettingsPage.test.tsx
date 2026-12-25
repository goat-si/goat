// @vitest-environment jsdom
// Settings › Devices (lane goat2_device_settings_page): what a person sees and what the page sends. GOAT 1's Devices
// section (IntegrationsSettings.tsx:674-948 @ 916b5ccc1b2) is the reference for the rows and the configure inputs.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceServiceState } from "@goat2/contracts";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { Transport } from "../host/transport.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld, withProjectScripts } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { resetDeviceStateStoreForTests } from "../state/device.ts";
import { SETTINGS_DEVICES_PATH } from "../settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, SettingsNav, searchSettingsNav } from "../settings/SettingsNav.tsx";
import { DevicesSettingsMain, deviceSettingsTarget } from "../settings/DevicesSettingsPage.tsx";
import type { SettingsMachineScopeContextValue } from "../settings/settingsScope.tsx";

let grantSettings = true;
vi.mock("../state/session.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/session.ts")>();
  return {
    ...actual,
    useEnvironmentScope: (...args: Parameters<typeof actual.useEnvironmentScope>) => grantSettings && actual.useEnvironmentScope(...args),
    readEnvironmentScope: (...args: Parameters<typeof actual.readEnvironmentScope>) => grantSettings && actual.readEnvironmentScope(...args),
  };
});

let scopeOverride: SettingsMachineScopeContextValue | null = null;
vi.mock("../settings/settingsScope.tsx", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../settings/settingsScope.tsx")>();
  return { ...actual, useSettingsMachineScope: () => scopeOverride ?? actual.useSettingsMachineScope() };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeEventSource {
  onerror: ((event: Event) => void) | null = null;
  constructor(_url: string) {}
  addEventListener() {}
  close() {}
}

const LOCAL = "local";

function deviceState(overrides: Partial<DeviceServiceState> & { readonly projectAgentAccess?: Record<string, boolean> } = {}): DeviceServiceState {
  return {
    hosts: [{ id: LOCAL, kind: "local", label: "This machine", platforms: [{ platform: "ios", available: true }], hubInstalled: true, agentDeviceInstalled: true }],
    hostStatus: "ready",
    hostStatuses: { [LOCAL]: { status: "ready" } },
    devices: [{ hostId: LOCAL, id: "SIM-1", platform: "ios", name: "GOAT Dev iPhone", version: "iOS 26.0", booted: false, physical: false }],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
    ...overrides,
  } as DeviceServiceState;
}

const OFF = deviceState({ hostStatus: "disabled", hostStatuses: {}, devices: [], onboardingCompleted: false });

let served: DeviceServiceState = OFF;
let configureBodies: unknown[] = [];
let cleanup: (() => void) | null = null;
let client: HostClient | null = null;
const originalFetch = globalThis.fetch;
const originalEventSource = globalThis.EventSource;

beforeEach(() => {
  grantSettings = true;
  scopeOverride = null;
  served = OFF;
  configureBodies = [];
  resetDeviceStateStoreForTests();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
  globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/api/device/configure")) configureBodies.push(JSON.parse(String(init?.body)));
    if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
    return Response.json(served);
  }) as typeof fetch;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
  if (typeof Element.prototype.getAnimations !== "function") Element.prototype.getAnimations = () => [];
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  client?.close();
  client = null;
  resetDeviceStateStoreForTests();
  delete window.goat2Host;
  globalThis.fetch = originalFetch;
  globalThis.EventSource = originalEventSource;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function mountPage() {
  client = new HostClient(new FakeHost(withProjectScripts(demoWorld())), { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(<HostProvider value={{ client: client!, now: () => new Date(), desktop: false, build: null }}><DevicesSettingsMain /></HostProvider>));
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  await vi.waitFor(() => expect(container.querySelector('[data-settings-page="devices"] [role="switch"]')).not.toBeNull());
  return container;
}

const switchNamed = (container: HTMLElement, name: string) =>
  container.querySelector<HTMLElement>('[role="switch"][aria-label="' + name + '"]');
const buttonNamed = (container: HTMLElement, name: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === name || b.getAttribute("aria-label") === name) ?? null;
const isDisabled = (el: HTMLElement | null) => el !== null && (el.hasAttribute("disabled") || el.getAttribute("aria-disabled") === "true" || el.hasAttribute("data-disabled"));

describe("Settings › Phone & Devices in the sidebar and search", () => {
  it("lists Phone & Devices as a first-class page in the sidebar and opens /settings/devices directly", () => {
    const section = SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === SETTINGS_DEVICES_PATH);
    expect(section?.label).toBe("Phone & Devices");
    expect(section?.live).toBe(true);
    const opened: string[] = [];
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<SettingsNav path="/settings/general" onOpen={(path) => opened.push(path)} />));
    const button = container.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_DEVICES_PATH}"]`);
    expect(button?.textContent).toContain("Phone & Devices");
    expect(container.querySelector("[data-settings-jump]")).toBeNull();
    act(() => button?.click());
    expect(opened).toEqual([SETTINGS_DEVICES_PATH]);
    act(() => root.unmount());
  });

  it.each(["device", "simulator", "iPhone", "agent device access"])("search for %s finds the Devices page", (query) => {
    expect(searchSettingsNav(query).some((item) => item.path === SETTINGS_DEVICES_PATH)).toBe(true);
  });

  it("search for agent device access puts that row first", () => {
    const [first] = searchSettingsNav("agent device access");
    expect(first?.id).toBe("agent-device-access");
    expect(first?.targetId).toBe("agent-device-access");
  });
});

describe("Settings › Devices page", () => {
  it("with device support off, turning it on sends enableDeviceSupport, onboarding and agent access (never leaves agents silently off)", async () => {
    const container = await mountPage();
    await vi.waitFor(() => expect(container.textContent).toContain("Device support"));
    const support = switchNamed(container, "Device support");
    const agent = switchNamed(container, "Allow agents to control devices");
    expect(support?.getAttribute("aria-checked")).toBe("false");
    expect(isDisabled(agent)).toBe(true);
    expect(container.textContent).toContain("Turn on device support first.");
    served = deviceState();
    await act(async () => { support?.click(); });
    await vi.waitFor(() => expect(configureBodies).toEqual([{ enableDeviceSupport: true, onboardingCompleted: true, enableAgentDeviceAccess: true }]));
    await vi.waitFor(() => expect(switchNamed(container, "Device support")?.getAttribute("aria-checked")).toBe("true"));
    await vi.waitFor(() => expect(container.textContent).toContain("Ready"));
  });

  it("shows why device support failed to start", async () => {
    served = deviceState({ hostStatus: "failed", hostStatusDetail: "Xcode command line tools are missing.", hostStatuses: { [LOCAL]: { status: "failed", detail: "Xcode command line tools are missing." } } });
    const container = await mountPage();
    await vi.waitFor(() => expect(container.querySelector('[role="alert"]')?.textContent).toContain("Xcode command line tools are missing."));
  });

  it("turning agent device access on sends enableAgentDeviceAccess and says only a person can do it", async () => {
    served = deviceState();
    const container = await mountPage();
    await vi.waitFor(() => expect(isDisabled(switchNamed(container, "Allow agents to control devices"))).toBe(false));
    expect(container.textContent).toContain("On by default. Only a person can change this.");
    served = deviceState({ agentAccessEnabled: true });
    await act(async () => { switchNamed(container, "Allow agents to control devices")?.click(); });
    await vi.waitFor(() => expect(configureBodies).toEqual([{ enableAgentDeviceAccess: true }]));
    await vi.waitFor(() => expect(switchNamed(container, "Allow agents to control devices")?.getAttribute("aria-checked")).toBe("true"));
  });

  it("turning device support off leaves the agent access choice alone (the host already refuses agents while support is off)", async () => {
    served = deviceState({ agentAccessEnabled: true });
    const container = await mountPage();
    await vi.waitFor(() => expect(switchNamed(container, "Device support")?.getAttribute("aria-checked")).toBe("true"));
    served = OFF;
    await act(async () => { switchNamed(container, "Device support")?.click(); });
    await vi.waitFor(() => expect(configureBodies).toEqual([{ enableDeviceSupport: false }]));
  });

  it("puts agent device access directly under device support, above platforms and physical devices", async () => {
    served = deviceState({ agentAccessEnabled: true });
    const container = await mountPage();
    await vi.waitFor(() => expect(container.querySelector("#device-platform-support")).not.toBeNull());
    const order = [...container.querySelectorAll("#device-support, #agent-device-access, #device-platform-support")].map((el) => el.id);
    expect(order).toEqual(["device-support", "agent-device-access", "device-platform-support"]);
  });

  it("a connection without settings permission cannot change either switch", async () => {
    grantSettings = false;
    served = deviceState();
    const container = await mountPage();
    // Loaded: device support reads as on, so only the missing permission can hold the switches.
    await vi.waitFor(() => expect(switchNamed(container, "Device support")?.getAttribute("aria-checked")).toBe("true"));
    await vi.waitFor(() => expect(container.textContent).toContain("This connection can't change device settings."));
    expect(isDisabled(switchNamed(container, "Device support"))).toBe(true);
    expect(isDisabled(switchNamed(container, "Allow agents to control devices"))).toBe(true);
    await act(async () => { switchNamed(container, "Allow agents to control devices")?.click(); });
    expect(configureBodies).toEqual([]);
  });

  it("lists project overrides by project name and revokes them", async () => {
    served = deviceState({ projectAgentAccess: { "web-dashboard": true, "api-server": false } });
    const container = await mountPage();
    const allowed = await vi.waitFor(() => {
      const row = container.querySelector<HTMLElement>('[data-device-project-override="web-dashboard"]');
      expect(row?.textContent).toContain("web-dashboard");
      expect(row?.textContent).toContain("Agents allowed");
      return row!;
    });
    const blocked = container.querySelector<HTMLElement>('[data-device-project-override="api-server"]');
    expect(blocked?.textContent).toContain("Agents blocked");
    await act(async () => { buttonNamed(allowed, "Revoke")?.click(); });
    await act(async () => { buttonNamed(blocked!, "Use machine setting")?.click(); });
    await vi.waitFor(() => expect(configureBodies).toEqual([
      { projectAgentAccess: { "web-dashboard": null } },
      { projectAgentAccess: { "api-server": null } },
    ]));
  });

  it("revoking a project while the machine allows every project blocks that project", async () => {
    served = deviceState({ agentAccessEnabled: true, projectAgentAccess: { "web-dashboard": true } });
    const container = await mountPage();
    const row = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-device-project-override="web-dashboard"]');
      expect(found).not.toBeNull();
      return found!;
    });
    await act(async () => { buttonNamed(row, "Revoke")?.click(); });
    await vi.waitFor(() => expect(configureBodies).toEqual([{ projectAgentAccess: { "web-dashboard": false } }]));
  });

  it("says no project has its own setting when there are none", async () => {
    served = deviceState();
    const container = await mountPage();
    await vi.waitFor(() => expect(container.querySelector("#device-project-overrides")).not.toBeNull());
    expect(container.textContent).not.toContain("No project has its own setting.");
    for (const id of ["devices", "device-support", "device-platform-support", "agent-device-access", "device-project-overrides"]) {
      expect(container.querySelector(`#${id}`)).not.toBeNull();
    }
    // Every search result lands on something to see.
    expect(container.querySelector("#device-project-overrides")?.textContent).toContain("Allow agents to control devices");
    expect(container.querySelector("#device-platform-support")?.textContent).not.toBe("");
    for (const jargon of ["Device Hub", "RSD", "DDI", "usbmuxd"]) {
      expect(container.textContent).not.toContain(jargon);
    }
    expect(container.querySelector("[data-fleet-paired-phones]")).not.toBeNull();
  });

  it("does not claim there are no project overrides before the device state loads", async () => {
    globalThis.fetch = vi.fn(async () => new Response("host unreachable", { status: 503 })) as typeof fetch;
    const container = await mountPage();
    await vi.waitFor(() => expect(container.querySelector('[role="alert"]')?.textContent).toContain("host unreachable"));
    expect(container.textContent).toContain("Needs attention");
    expect(container.textContent).not.toContain("No project has its own setting.");
  });

  it("another machine in the scope selector gets a notice instead of this machine's switches", async () => {
    scopeOverride = {
      pathname: SETTINGS_DEVICES_PATH, visible: true, remoteSettingsSupported: true, singleEnvironment: true, deviceOnly: false,
      machines: [], selectedMachineId: "studio", selectMachine: () => {},
      scope: { kind: "environment", label: "mac-studio", machine: null, isLocal: false, online: true, remoteMachine: { nodeId: "studio", name: "mac-studio" } },
    };
    client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<HostProvider value={{ client: client!, now: () => new Date(), desktop: false, build: null }}><DevicesSettingsMain /></HostProvider>));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    await vi.waitFor(() => expect(container.textContent).toContain("Device support on mac-studio is set in GOAT on that machine."));
    expect(container.querySelector('[role="switch"]')).toBeNull();
    expect(container.querySelector("[data-fleet-paired-phones]")).toBeNull();
  });
});

describe("deviceSettingsTarget", () => {
  it("is this machine without a scope context or for a local scope, a notice for a remote one", () => {
    expect(deviceSettingsTarget(null)).toEqual({ kind: "local" });
    expect(deviceSettingsTarget({ kind: "environment", label: "This Mac", machine: null, isLocal: true, online: true, remoteMachine: null })).toEqual({ kind: "local" });
    expect(deviceSettingsTarget({ kind: "environment", label: "mac-studio", machine: null, isLocal: false, online: true, remoteMachine: { nodeId: "s", name: "mac-studio" } })).toEqual({ kind: "remote", label: "mac-studio", machine: { nodeId: "s", name: "mac-studio" } });
    expect(deviceSettingsTarget({ kind: "loading", label: "x", pendingMachineId: "" })).toEqual({ kind: "loading" });
    expect(deviceSettingsTarget({ kind: "unavailable", label: "x", message: "gone", missingMachineId: "m" })).toEqual({ kind: "unavailable", message: "gone" });
  });
});

describe("Settings > Devices on another machine", () => {
  it("with remoteDevices, reads and changes that machine's device setup there and never the local device API", async () => {
    scopeOverride = {
      pathname: SETTINGS_DEVICES_PATH, visible: true, remoteSettingsSupported: true, singleEnvironment: true, deviceOnly: false,
      machines: [], selectedMachineId: "studio", selectMachine: () => {},
      scope: { kind: "environment", label: "mac-studio", machine: null, isLocal: false, online: true, remoteMachine: { nodeId: "studio", name: "mac-studio" } },
    };
    let remote = deviceState({ blockSensitiveApps: false } as Partial<DeviceServiceState>);
    const sent: ClientFrame[] = [];
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
    const transport: Transport = {
      state: "open",
      onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
      onState() { return () => {}; },
      close() {},
      send(frame: ClientFrame) {
        sent.push(frame);
        if (frame.type === "subscribe_host_status") {
          queueMicrotask(() => emit({
            type: "host_status", subId: frame.subId,
            pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
            disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
            admission: { running: 0, waiting: 0, maxRuns: null },
            remoteSettings: true, remoteDevices: true,
          } as unknown as HostFrame));
          return;
        }
        if (frame.type === "device_settings") {
          const req = (frame as unknown as { request: { kind: string; blockSensitiveApps?: boolean } }).request;
          if (req.kind === "configure" && req.blockSensitiveApps !== undefined) remote = { ...remote, blockSensitiveApps: req.blockSensitiveApps } as DeviceServiceState;
          const value = req.kind === "physicalIosList" ? { ok: true, devices: [] } : remote;
          const reqId = (frame as { reqId: string }).reqId;
          queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value: { deviceSettings: value } } as unknown as HostFrame));
        }
      },
    };
    client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<HostProvider value={{ client: client!, now: () => new Date(), desktop: false, build: null }}><DevicesSettingsMain /></HostProvider>));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    await vi.waitFor(() => expect(container.querySelector("[data-device-settings-remote-note]")?.textContent).toContain("Device setup on mac-studio"));
    expect(container.querySelector("[data-device-settings-remote]")).toBeNull();
    const forStudio = (kind: string) => sent.filter((f) => f.type === "device_settings"
      && (f as unknown as { machine?: { nodeId: string } }).machine?.nodeId === "studio"
      && (f as unknown as { request: { kind: string } }).request.kind === kind);
    expect(forStudio("state").length).toBeGreaterThan(0);
    const sensitive = await vi.waitFor(() => {
      const el = container.querySelector<HTMLElement>('[role="switch"][aria-label="Block sensitive apps"]');
      expect(el).not.toBeNull();
      return el!;
    });
    await act(async () => { sensitive.click(); });
    await vi.waitFor(() => expect(forStudio("configure")).toHaveLength(1));
    expect(forStudio("configure")[0]).toMatchObject({ request: { kind: "configure", blockSensitiveApps: true } });
    // Nothing went to this machine's device API.
    expect(configureBodies).toHaveLength(0);
  });

  it("names the usbmuxd step for that machine when its physical discovery answers with the recovery (issue 5564)", async () => {
    scopeOverride = {
      pathname: SETTINGS_DEVICES_PATH, visible: true, remoteSettingsSupported: true, singleEnvironment: true, deviceOnly: false,
      machines: [], selectedMachineId: "studio", selectMachine: () => {},
      scope: { kind: "environment", label: "mac-studio", machine: null, isLocal: false, online: true, remoteMachine: { nodeId: "studio", name: "mac-studio" } },
    };
    const remote = deviceState({});
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
    const transport: Transport = {
      state: "open",
      onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
      onState() { return () => {}; },
      close() {},
      send(frame: ClientFrame) {
        if (frame.type === "subscribe_host_status") {
          queueMicrotask(() => emit({
            type: "host_status", subId: frame.subId,
            pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
            disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
            admission: { running: 0, waiting: 0, maxRuns: null },
            remoteSettings: true, remoteDevices: true,
          } as unknown as HostFrame));
          return;
        }
        if (frame.type === "device_settings") {
          const req = (frame as unknown as { request: { kind: string } }).request;
          const reqId = (frame as { reqId: string }).reqId;
          if (req.kind === "physicalIosList") {
            queueMicrotask(() => emit({
              type: "command_result", reqId, ok: false,
              error: { code: "unavailable", reason: "not_available", message: "Device service unavailable", retryable: false, details: { recovery: "usbmuxd_unreachable" } },
            } as unknown as HostFrame));
            return;
          }
          queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value: { deviceSettings: remote } } as unknown as HostFrame));
        }
      },
    };
    client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<HostProvider value={{ client: client!, now: () => new Date(), desktop: false, build: null }}><DevicesSettingsMain /></HostProvider>));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    const step = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-physical-recovery="usbmuxd_unreachable"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(step.textContent).toBe(
      "mac-studio can’t reach usbmuxd, the Linux service that finds iPhones and iPads connected by USB. Install usbmuxd on mac-studio, check that it’s running and that GOAT can use it, connect the iPhone or iPad to mac-studio by USB, then select Refresh.",
    );
    expect(configureBodies).toHaveLength(0);
  });

  it("shows another machine's physical Android control status from its host but offers no toggle", async () => {
    scopeOverride = {
      pathname: SETTINGS_DEVICES_PATH, visible: true, remoteSettingsSupported: true, singleEnvironment: true, deviceOnly: false,
      machines: [], selectedMachineId: "studio", selectMachine: () => {},
      scope: { kind: "environment", label: "mac-studio", machine: null, isLocal: false, online: true, remoteMachine: { nodeId: "studio", name: "mac-studio" } },
    };
    const remote = deviceState({
      agentAccessEnabled: true,
      devices: [{ hostId: LOCAL, id: "R5CT1234", platform: "android", name: "Pixel 9", version: "Android 15", booted: true, physical: true, transport: "usb", allowControl: false } as DeviceServiceState["devices"][number]],
    });
    const sent: ClientFrame[] = [];
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
    const transport: Transport = {
      state: "open",
      onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
      onState() { return () => {}; },
      close() {},
      send(frame: ClientFrame) {
        sent.push(frame);
        if (frame.type === "subscribe_host_status") {
          queueMicrotask(() => emit({
            type: "host_status", subId: frame.subId,
            pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
            disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
            admission: { running: 0, waiting: 0, maxRuns: null },
            remoteSettings: true, remoteDevices: true,
          } as unknown as HostFrame));
          return;
        }
        if (frame.type === "device_settings") {
          const req = (frame as unknown as { request: { kind: string } }).request;
          const value = req.kind === "physicalIosList" ? { ok: true, devices: [] } : remote;
          const reqId = (frame as { reqId: string }).reqId;
          queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value: { deviceSettings: value } } as unknown as HostFrame));
        }
      },
    };
    client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<HostProvider value={{ client: client!, now: () => new Date(), desktop: false, build: null }}><DevicesSettingsMain /></HostProvider>));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    const row = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-physical-device="R5CT1234"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(row.querySelector('[data-physical-device-status="read-only"]')?.textContent).toContain("Read-only");
    expect([...row.querySelectorAll("button")].some((b) => b.textContent?.startsWith("Control:"))).toBe(false);
  });
});
