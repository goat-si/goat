// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DeviceHostId, DeviceId, EnvironmentId, ThreadId, type DeviceServiceState } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { resetDeviceStateStoreForTests } from "../../state/device";
import { DevicePanel } from "./DevicePanel";
import { V1Boundary } from "../../surfaces";
import { ToastProvider } from "../ui/toast";
vi.mock("~/state/session", async (original) => ({ ...await original<typeof import("../../state/session")>(), useEnvironmentScope: () => true }));
const mock = vi.hoisted(() => ({ state: null as unknown }));
vi.mock("~/state/device", async (original) => {
  const actual = await original<typeof import("../../state/device")>();
  return { ...actual, useDeviceState: () => ({ state: mock.state, loaded: true, error: null, refresh: vi.fn() }), useThreadDeviceProjectId: () => undefined };
});
const env = EnvironmentId.make("goat2-local"), hostId = DeviceHostId.make("local"), deviceId = DeviceId.make("test-device"), threadId = ThreadId.make("test-thread");
function state(platform: "ios" | "android" = "ios"): DeviceServiceState {
  return { hosts: [{ id: hostId, kind: "local", label: "Local", platforms: [{ platform, available: true }], hubInstalled: true, agentDeviceInstalled: false }], hostStatus: "ready", hostStatuses: { [hostId]: { status: "ready" } }, devices: [{ hostId, id: deviceId, platform, name: "Test phone", version: "1", booted: true, physical: true, waitAuth: { reason: "Unlock phone" } } as DeviceServiceState["devices"][number]], sessions: [{ threadId, hostId, deviceId, platform, openedAt: "2026-01-01T00:00:00Z" }], onboardingCompleted: true, agentAccessEnabled: false, hubBasePath: "/api/device-hub", revision: 1 };
}
class FakeEventSource { addEventListener() {} close() {} }
const originalFetch = globalThis.fetch, originalEventSource = globalThis.EventSource;
afterEach(() => { resetDeviceStateStoreForTests(); globalThis.fetch = originalFetch; globalThis.EventSource = originalEventSource; delete window.goat2Host; document.body.innerHTML = ""; });
type Respond = (url: string, init: RequestInit | undefined) => Response | undefined;
async function mount(value: DeviceServiceState, expected: string, respond?: Respond) {
  mock.state = value;
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "test-token" };
  globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
  const calls: string[] = [];
  const requests: Array<{ url: string; init: RequestInit | undefined }> = [];
  globalThis.fetch = vi.fn(async (url, init?: RequestInit) => { calls.push(String(url)); requests.push({ url: String(url), init }); return respond?.(String(url), init) ?? new Response(JSON.stringify(value), { status: 200, headers: { "Content-Type": "application/json" } }); }) as typeof fetch;
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  await act(async () => { root.render(createElement(V1Boundary, null, createElement(ToastProvider, null, createElement(AppAtomRegistryProvider, null, createElement(DevicePanel, { mode: "inline", threadRef: scopeThreadRef(env, threadId), surface: { id: "device-test" as `device:${string}`, kind: "device" }, visible: true, onDismissSetup: () => {} }))))); });
  await vi.waitFor(() => expect(document.body.textContent).toContain(expected));
  return { container, root, calls, requests };
}
function pausedAndroid(): DeviceServiceState {
  const value = state("android");
  return { ...value, sessions: [], devices: [{ hostId, id: DeviceId.make("R5CT1234"), platform: "android", name: "Pixel 9", version: "15", booted: true, physical: true, transport: "usb", paused: true } as DeviceServiceState["devices"][number]] };
}
const resumeButton = (container: HTMLElement) => [...container.querySelectorAll("button")].find((item) => item.textContent === "Resume");
function physicalAndroid(allowControl: boolean | undefined): DeviceServiceState {
  const value = state("android");
  return { ...value, sessions: [], devices: [{ hostId, id: DeviceId.make("R5CT1234"), platform: "android", name: "Pixel 9", version: "15", booted: true, physical: true, transport: "usb", paused: false, ...(allowControl === undefined ? {} : { allowControl }) } as DeviceServiceState["devices"][number]] };
}
const buttonNamed = (container: HTMLElement, label: string) => [...container.querySelectorAll("button")].find((item) => item.textContent === label);
const controlModeRequests = (requests: Array<{ url: string; init: RequestInit | undefined }>) => requests.filter((request) => request.url.endsWith("/api/device/android/control-mode"));
describe("DevicePanel auth and discovery", () => {
  it.each([
    [false, "Control: Off", true],
    [true, "Control: On", false],
  ] as const)("toggles control on a physical Android phone (allowControl %s)", async (allowControl, label, next) => {
    const { container, root, requests } = await mount(physicalAndroid(allowControl), "Pixel 9", (url) => (url.endsWith("/api/device/android/control-mode") ? Response.json({ ok: true, serial: "R5CT1234", allowControl: next }) : undefined));
    await act(async () => { buttonNamed(container, label)!.click(); });
    await vi.waitFor(() => expect(controlModeRequests(requests)).toHaveLength(1));
    const sent = controlModeRequests(requests)[0]!;
    expect(sent.init?.method).toBe("POST");
    expect(JSON.parse(String(sent.init?.body))).toEqual({ serial: "R5CT1234", allowControl: next, hostId: "local" });
    expect((sent.init?.headers as Record<string, string>).Authorization).toBe("Bearer test-token");
    expect(requests.filter((request) => request.url.includes("physical-ios"))).toEqual([]);
    await act(async () => root.unmount());
  });
  it.each([
    ["the host answers ok:false", () => Response.json({ ok: false, message: "Phone is not ready" })],
    ["the request fails", () => Response.json({ ok: false, code: "invalid_input", message: "Phone is not ready" }, { status: 400 })],
  ])("shows why changing Android control failed when %s", async (_name, failure) => {
    const { container, root } = await mount(physicalAndroid(false), "Pixel 9", (url) => (url.endsWith("/api/device/android/control-mode") ? failure() : undefined));
    await act(async () => { buttonNamed(container, "Control: Off")!.click(); });
    await vi.waitFor(() => expect(container.textContent).toContain("Phone is not ready"));
    await act(async () => root.unmount());
  });
  it("offers no control toggle for a physical Android phone whose host does not report control", async () => {
    const { container, root } = await mount(physicalAndroid(undefined), "Pixel 9");
    expect(buttonNamed(container, "Control: Off")).toBeUndefined();
    expect(buttonNamed(container, "Control: On")).toBeUndefined();
    await act(async () => root.unmount());
  });
  it("keeps the physical iOS control toggle on the iOS control route", async () => {
    const value = state();
    const ios = { ...value, devices: [{ ...value.devices[0]!, waitAuth: undefined, allowControl: false, paused: false } as DeviceServiceState["devices"][number]] };
    const { container, root, requests } = await mount(ios, "Test phone");
    await act(async () => { buttonNamed(container, "Control: Off")!.click(); });
    await vi.waitFor(() => expect(requests.some((request) => request.url.endsWith("/api/device/physical-ios/test-device/control-mode"))).toBe(true));
    const sent = requests.find((request) => request.url.endsWith("/api/device/physical-ios/test-device/control-mode"))!;
    expect(JSON.parse(String(sent.init?.body))).toEqual({ allowControl: true });
    expect(controlModeRequests(requests)).toEqual([]);
    await act(async () => root.unmount());
  });
  it("resumes a paused Android phone from the device list", async () => {
    const { container, root, requests } = await mount(pausedAndroid(), "Pixel 9");
    expect(container.textContent).toContain("Paused");
    await act(async () => { resumeButton(container)!.click(); });
    const sent = requests.find((request) => request.url.endsWith("/api/device/android/resume"));
    expect(sent?.init?.method).toBe("POST");
    expect(JSON.parse(String(sent?.init?.body))).toEqual({ serial: "R5CT1234", hostId: "local" });
    expect((sent?.init?.headers as Record<string, string>).Authorization).toBe("Bearer test-token");
    await act(async () => root.unmount());
  });
  it.each([
    ["the host answers ok:false", () => new Response(JSON.stringify({ ok: false, message: "Phone is offline" }), { status: 200 })],
    ["the request fails", () => new Response(JSON.stringify({ ok: false, code: "device_not_found", message: "Phone is offline" }), { status: 404 })],
  ])("shows why resuming failed when %s", async (_name, failure) => {
    const { container, root } = await mount(pausedAndroid(), "Pixel 9", (url) => (url.endsWith("/api/device/android/resume") ? failure() : undefined));
    await act(async () => { resumeButton(container)!.click(); });
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't resume Pixel 9"));
    expect(document.body.textContent).toContain("Phone is offline");
    await act(async () => root.unmount());
  });
  it("reopens a dismissed authorization prompt", async () => {
    const { container, root } = await mount(state(), "Action needed on Test phone");
    await act(async () => { container.querySelector<HTMLButtonElement>('[aria-label="Close"]')!.click(); });
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.includes("Action needed on Test phone"));
    expect(button).toBeDefined();
    await act(async () => { button!.click(); });
    expect(container.querySelector('[role="dialog"]')).not.toBeNull();
    await act(async () => root.unmount());
  });
  it("does not invoke iOS actions for Android authorization", async () => {
    const { container, root, calls } = await mount(state("android"), "Action needed on Test phone");
    const resume = [...container.querySelectorAll("button")].find((item) => item.textContent === "Resume")!;
    await act(async () => { resume.click(); });
    expect(calls.filter((url) => url.includes("physical-ios"))).toEqual([]);
    expect(calls.some((url) => url.includes("/api/device/list"))).toBe(true);
    const takeover = [...container.querySelectorAll("button")].find((item) => item.textContent === "Take over manually")!;
    await act(async () => { takeover.click(); });
    expect(calls.filter((url) => url.includes("physical-ios"))).toEqual([]);
    await act(async () => root.unmount());
  });
  it("names incomplete discovery platforms", async () => {
    const value = state();
    const { container, root } = await mount({ ...value, hostStatuses: { [hostId]: { status: "ready", incompletePlatforms: ["android"] } } }, "Action needed on Test phone");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Android");
    await act(async () => root.unmount());
  });
  it("shows connected physical devices before onboarding is completed", async () => {
    const value = state();
    const { container, root } = await mount({ ...value, onboardingCompleted: false }, "Action needed on Test phone");
    expect(container.textContent).toContain("Test phone");
    await act(async () => root.unmount());
  });
  it("shows an active session before onboarding when the device is absent", async () => {
    const value = state();
    const { container, root } = await mount({ ...value, devices: [], onboardingCompleted: false }, "Agent access");
    expect(container.textContent).not.toContain("Device support");
    await act(async () => root.unmount());
  });
  it.each(["empty", "disabled"] as const)("shows setup when %s", async (kind) => {
    const value = state();
    const { root } = await mount({ ...value, onboardingCompleted: false, ...(kind === "empty" ? { devices: [], sessions: [] } : { hostStatus: "disabled" as const }) }, "Device support");
    await act(async () => root.unmount());
  });
  it("renders the Paused badge for a paused physical iOS device", async () => {
    const base = state("ios");
    const pausedIos: DeviceServiceState = {
      ...base,
      sessions: [],
      devices: [
        {
          hostId,
          id: DeviceId.make("00008130-PAUSED-IOS"),
          platform: "ios",
          name: "Paused iPhone",
          version: "iOS 27.0",
          booted: true,
          physical: true,
          transport: "usb",
          paused: true,
          allowControl: true,
        } as DeviceServiceState["devices"][number],
      ],
    };
    const { container, root } = await mount(pausedIos, "Paused iPhone");
    expect(container.textContent).toContain("Physical · USB · Paused");
    expect(resumeButton(container)).toBeDefined();
    await act(async () => root.unmount());
  });
  it.each([
    ["ios" as const, "SIM-PAUSED-1", "iPhone 18 Sim"],
    ["android" as const, "emulator-5554", "Pixel Emu"],
  ])("shows Paused badge and Resume action for a paused %s simulator/emulator", async (platform, id, name) => {
    const base = state(platform);
    const pausedSim: DeviceServiceState = {
      ...base,
      sessions: [],
      devices: [
        {
          hostId,
          id: DeviceId.make(id),
          platform,
          name,
          version: platform === "ios" ? "iOS 27.0" : "Android 16",
          booted: true,
          physical: false,
          paused: true,
        } as DeviceServiceState["devices"][number],
      ],
    };
    const { container, root, requests } = await mount(pausedSim, name);
    expect(container.textContent).toContain("Paused");
    const btn = resumeButton(container);
    expect(btn).toBeDefined();
    await act(async () => { btn!.click(); });
    const sent = requests.find((request) => request.url.endsWith("/api/device/resume"));
    expect(sent?.init?.method).toBe("POST");
    expect(JSON.parse(String(sent?.init?.body))).toEqual({ deviceId: id, hostId: "local" });
    await act(async () => root.unmount());
  });
  it("lists iOS simulators alongside booted/stopped Android emulators and physical Android devices, wires emulator actions, and hides Erase on Android emulators", async () => {
    const base = state("ios");
    const mixed: DeviceServiceState = {
      ...base,
      hosts: [
        {
          id: hostId,
          kind: "local",
          label: "Local",
          platforms: [
            { platform: "ios", available: true },
            { platform: "android", available: true },
          ],
          hubInstalled: true,
          agentDeviceInstalled: true,
        },
      ],
      sessions: [],
      devices: [
        {
          hostId,
          id: DeviceId.make("SIM-18-PRO"),
          platform: "ios",
          name: "iPhone 18 Pro",
          version: "iOS 27.0",
          booted: false,
          physical: false,
        },
        {
          hostId,
          id: DeviceId.make("emulator-5554"),
          platform: "android",
          name: "Pixel Booted Emu",
          version: "Android 16",
          booted: true,
          physical: false,
          paused: true,
        } as DeviceServiceState["devices"][number],
        {
          hostId,
          id: DeviceId.make("Pixel_9_API_35"),
          platform: "android",
          name: "Pixel Stopped Emu",
          version: "Android 15",
          booted: false,
          physical: false,
        },
        {
          hostId,
          id: DeviceId.make("R5CT9999"),
          platform: "android",
          name: "Galaxy S25",
          version: "Android 16",
          booted: true,
          physical: true,
          transport: "usb",
        } as DeviceServiceState["devices"][number],
      ],
    };
    const { container, root, requests } = await mount(mixed, "Pixel Booted Emu", (url) => {
      if (url.endsWith("/api/device/open")) {
        return new Response(
          JSON.stringify({
            threadId,
            hostId,
            deviceId: "Pixel_9_API_35",
            platform: "android",
            openedAt: "2026-01-01T00:00:00Z",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/api/device/shutdown") || url.endsWith("/api/device/resume")) {
        return new Response(JSON.stringify({}), { status: 200, headers: { "Content-Type": "application/json" } });
      }
      return undefined;
    });

    expect(container.textContent).toContain("iOS & iPadOS Simulators");
    expect(container.textContent).toContain("Android Devices");
    expect(container.textContent).toContain("iPhone 18 Pro");
    expect(container.textContent).toContain("Pixel Booted Emu");
    expect(container.textContent).toContain("Pixel Stopped Emu");
    expect(container.textContent).toContain("Galaxy S25");

    // Erase is iOS-simulator-only; Android emulators and physical devices must never render Erase.
    expect(container.querySelector('button[aria-label="Erase iPhone 18 Pro"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Erase Pixel Booted Emu"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Erase Pixel Stopped Emu"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Erase Galaxy S25"]')).toBeNull();

    // Stop renders only for booted non-physical devices (booted Android emulator), not stopped or physical.
    const stopBootedEmu = container.querySelector<HTMLButtonElement>('button[aria-label="Stop Pixel Booted Emu"]');
    expect(stopBootedEmu).not.toBeNull();
    expect(container.querySelector('button[aria-label="Stop Pixel Stopped Emu"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Stop Galaxy S25"]')).toBeNull();

    // Wave-B Resume works for the paused Android emulator.
    const resumeBtn = resumeButton(container);
    expect(resumeBtn).toBeDefined();
    await act(async () => { resumeBtn!.click(); });
    const resumeReq = requests.find((request) => request.url.endsWith("/api/device/resume"));
    expect(resumeReq?.init?.method).toBe("POST");
    expect(JSON.parse(String(resumeReq?.init?.body))).toEqual({ deviceId: "emulator-5554", hostId: "local" });

    // Stop calls /api/device/shutdown for the booted Android emulator.
    await act(async () => { stopBootedEmu!.click(); });
    const stopReq = requests.find((request) => request.url.endsWith("/api/device/shutdown"));
    expect(stopReq?.init?.method).toBe("POST");
    expect(JSON.parse(String(stopReq?.init?.body))).toEqual({
      hostId: "local",
      deviceId: "emulator-5554",
      platform: "android",
    });

    // Open/Start buttons render properly and Start invokes /api/device/open for stopped Android emulator.
    expect(container.querySelector('button[aria-label="Open Pixel Booted Emu"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Open Galaxy S25"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Start iPhone 18 Pro"]')).not.toBeNull();
    const startStoppedEmu = container.querySelector<HTMLButtonElement>('button[aria-label="Start Pixel Stopped Emu"]');
    expect(startStoppedEmu).not.toBeNull();
    await act(async () => { startStoppedEmu!.click(); });
    const openReq = requests.find((request) => request.url.endsWith("/api/device/open"));
    expect(openReq?.init?.method).toBe("POST");
    expect(JSON.parse(String(openReq?.init?.body))).toEqual({
      threadId: "test-thread",
      hostId: "local",
      deviceId: "Pixel_9_API_35",
      platform: "android",
    });

    await act(async () => root.unmount());
  });
  it("renders the Android Emulators heading when only Android emulators are present and omits Erase", async () => {
    const base = state("android");
    const emulatorsOnly: DeviceServiceState = {
      ...base,
      sessions: [],
      devices: [
        {
          hostId,
          id: DeviceId.make("Pixel_9_API_35"),
          platform: "android",
          name: "Pixel 9 Emu",
          version: "Android 15",
          booted: false,
          physical: false,
        },
      ],
    };
    const { container, root } = await mount(emulatorsOnly, "Pixel 9 Emu");
    expect(container.textContent).toContain("Android Emulators");
    expect(container.querySelector('button[aria-label="Erase Pixel 9 Emu"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Start Pixel 9 Emu"]')).not.toBeNull();
    await act(async () => root.unmount());
  });
});

