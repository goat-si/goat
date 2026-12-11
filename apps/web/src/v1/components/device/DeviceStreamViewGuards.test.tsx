// @vitest-environment jsdom
// Cycle 1 guards for the live device view: one live view per device (UI-01), a locked or protected screen hidden at
// once (M13), and Escape yielding control even while an IME composition is open (PD-204).
import { DeviceHostId, DeviceId, EnvironmentId } from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DeviceStreamView } from "./DeviceStreamView";
import { DeviceLiveView } from "../../seam/goat2/device/DeviceLiveView";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { deviceLiveViewKey, deviceLiveViewOwner } from "../../seam/goat2/device/deviceLiveViews";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type SessionState = {
  status: "connecting" | "streaming" | "error";
  detail: string | undefined;
  hasFrame: boolean;
  screen: { width: number; height: number; orientation: "portrait" } | null;
  mjpegUrl: string | null;
  mjpegGeneration: number;
  input: { connected: boolean; detail?: string };
  duoControl: { pending: boolean; requested: null; error: null };
  phoneUnavailable: boolean;
  secureScreen?: boolean;
};

const mockState = vi.hoisted(() => ({
  session: null as unknown,
  sessionReads: 0,
  phoneViewportMounts: 0,
  access: {
    httpBase: "http://127.0.0.1:49201/api/device-hub",
    wsBase: "ws://127.0.0.1:49201/api/device-hub",
    query: { hostId: "local" },
    credentials: false,
  },
}));

vi.mock("./DevicePhoneViewport", () => ({
  preloadPhoneViewer: vi.fn(),
  DevicePhoneViewport: () => {
    mockState.phoneViewportMounts++;
    return createElement("div", { "data-testid": "mock-phone-viewport" });
  },
}));
vi.mock("./DeviceDuoViewport", () => ({ DeviceDuoViewport: () => null }));
vi.mock("./DeviceDuoControls", () => ({ DeviceDuoControls: () => null }));
vi.mock("./deviceStreamSession", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./deviceStreamSession")>();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    deviceStreamSessionAtom: () =>
      Atom.make(() => {
        mockState.sessionReads++;
        return mockState.session;
      }),
  };
});
vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../seam/state/device")>();
  return { ...actual, useDeviceHubAccess: () => mockState.access };
});

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-GOAT-DEV");

function makeSession(overrides: Partial<SessionState> = {}) {
  const state: SessionState = {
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
  };
  return {
    stream: {
      start: vi.fn(), stop: vi.fn(), setMjpegImage: vi.fn(), sendTouch: vi.fn(), sendKey: vi.fn(), sendText: vi.fn(),
      pressButton: vi.fn(), rotate: vi.fn(), setOrientation: vi.fn(), controlDuo: vi.fn(), setDuoPanels: vi.fn(),
      sendRawTouch: vi.fn(),
    },
    canvas: document.createElement("canvas"),
    setFrameListener: vi.fn(), setDirectFrameSink: vi.fn(), setControlRejectedListener: vi.fn(),
    markPhoneUnavailable: vi.fn(), reconnect: vi.fn(),
    state,
  };
}

const view = (extra: Record<string, unknown> = {}) =>
  createElement(DeviceStreamView, {
    environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, deviceName: "GOAT Dev iPhone", hostId: HOST_ID,
    visible: true, ...extra,
  });
const liveView = (extra: Record<string, unknown> = {}) =>
  createElement(DeviceLiveView, {
    environmentId: ENV_ID, platform: "ios", deviceId: DEVICE_ID, deviceName: "GOAT Dev iPhone", hostId: HOST_ID,
    visible: true, ...extra,
  });

const roots: Root[] = [];
async function mount(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  roots.push(root);
  await act(async () => root.render(createElement(AppAtomRegistryProvider, null, node)));
  return { host, root };
}

beforeEach(() => {
  mockState.session = makeSession();
  mockState.sessionReads = 0;
  mockState.phoneViewportMounts = 0;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 600));
});

afterEach(async () => {
  for (const root of roots.splice(0)) await act(async () => root.unmount());
  // Every panel hands the device back when it unmounts, so no claim leaks into the next test.
  expect(deviceLiveViewOwner(deviceLiveViewKey(ENV_ID, HOST_ID, DEVICE_ID))).toBeNull();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("one live view per device (UI-01)", () => {
  it("keeps a single live view when a second panel opens the same device, and Show here moves it back", async () => {
    const first = await mount(liveView());
    expect(first.host.querySelector('[role="application"]')).not.toBeNull();

    const second = await mount(liveView());
    expect(second.host.querySelector('[role="application"]')).not.toBeNull();
    // The older panel stops streaming and says where the device is shown instead of a second live picture.
    expect(first.host.querySelector('[role="application"]')).toBeNull();
    const elsewhere = first.host.querySelector<HTMLElement>("[data-device-live-elsewhere]");
    expect(elsewhere?.textContent).toContain("GOAT Dev iPhone is showing in another panel");
    expect(document.querySelectorAll('[role="application"]')).toHaveLength(1);

    const showHere = [...first.host.querySelectorAll("button")].find((button) => button.textContent === "Show here");
    expect(showHere).toBeDefined();
    await act(async () => showHere!.click());
    expect(first.host.querySelector('[role="application"]')).not.toBeNull();
    expect(second.host.querySelector('[role="application"]')).toBeNull();
    expect(document.querySelectorAll('[role="application"]')).toHaveLength(1);

    // Closing the panel that holds the device hands it back to the one still open.
    await act(async () => first.root.unmount());
    expect(second.host.querySelector('[role="application"]')).not.toBeNull();
  });

  it("does not hold the device while hidden, and a different device is never blocked", async () => {
    const hidden = await mount(liveView({ visible: false }));
    const other = await mount(liveView({ deviceId: DeviceId.make("SIM-OTHER") }));
    const shown = await mount(liveView());
    expect(hidden.host.querySelector("[data-device-live-elsewhere]")).toBeNull();
    expect(other.host.querySelector('[role="application"]')).not.toBeNull();
    expect(shown.host.querySelector('[role="application"]')).not.toBeNull();
  });
});

describe("locked or protected screen (M13)", () => {
  it("hides the picture and the 3D phone and shows a banner while the device reports a secure screen", async () => {
    mockState.session = makeSession({ input: { connected: true, detail: "device_locked" }, secureScreen: true });
    const { host } = await mount(view({ allowPhoneView: true }));
    const banner = host.querySelector<HTMLElement>("[data-device-secure-banner]");
    expect(banner?.getAttribute("role")).toBe("status");
    expect(banner?.textContent).toContain("Screen hidden");
    expect(mockState.phoneViewportMounts).toBe(0);
    const media = host.querySelector<HTMLElement>("[data-device-media]");
    expect(media?.className).toContain("invisible");
    expect(host.querySelector("[data-device-screen]")?.getAttribute("data-device-secure")).toBe("");
  });

  it("shows the picture without a banner once the screen is no longer secure", async () => {
    const { host } = await mount(view({ allowPhoneView: false }));
    expect(host.querySelector("[data-device-secure-banner]")).toBeNull();
    expect(host.querySelector<HTMLElement>("[data-device-media]")?.className).not.toContain("invisible");
  });
});

describe("Escape during IME composition (PD-204)", () => {
  it("yields control on Escape while composing and drops the open composition", async () => {
    const onYieldControl = vi.fn();
    const { host } = await mount(view({ onYieldControl, physical: true }));
    const session = mockState.session as ReturnType<typeof makeSession>;
    const ime = host.querySelector<HTMLTextAreaElement>("textarea[data-device-ime]")!;
    ime.focus();
    expect(document.activeElement).toBe(ime);

    await act(async () => {
      ime.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      ime.value = "안";
      ime.dispatchEvent(
        new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Escape", code: "Escape", isComposing: true }),
      );
    });
    expect(onYieldControl).toHaveBeenCalledTimes(1);
    expect(document.activeElement).not.toBe(ime);

    // Blurring commits the composition in a real browser; that text must not reach the device.
    await act(async () => {
      ime.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "안" }));
      ime.dispatchEvent(new KeyboardEvent("keyup", { bubbles: true, key: "Escape", code: "Escape" }));
    });
    expect(session.stream.sendText).not.toHaveBeenCalled();
    expect(session.stream.sendKey).not.toHaveBeenCalled();

    // A later composition is typed normally.
    await act(async () => {
      ime.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      ime.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "한" }));
    });
    expect(session.stream.sendText).toHaveBeenCalledWith("한");
  });

  it("yields on an Escape the IME reports as Process (key Process, code Escape)", async () => {
    const onYieldControl = vi.fn();
    const { host } = await mount(view({ onYieldControl }));
    const session = mockState.session as ReturnType<typeof makeSession>;
    const ime = host.querySelector<HTMLTextAreaElement>("textarea[data-device-ime]")!;
    ime.focus();
    await act(async () => {
      ime.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      ime.dispatchEvent(
        new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Process", code: "Escape", keyCode: 229 }),
      );
    });
    expect(onYieldControl).toHaveBeenCalledTimes(1);
    expect(session.stream.sendKey).not.toHaveBeenCalled();
  });
});
