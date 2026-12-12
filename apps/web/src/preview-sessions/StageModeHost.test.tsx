// @vitest-environment jsdom
// Stage Mode wired to the host (Part 15 P15-4): AppLock's first press or key yields the shown surface in the same task
// (cua.yield), the stage reads holding only from the host, Resume hands back, Escape in the stage stops, and a device's
// owner badge comes from DeviceServiceState.bootedBy.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

type Control = { threadId: string; surface: string; controller: string; canOperate: boolean; generation: number };
const s = vi.hoisted(() => ({
  cards: [] as PreviewCard[],
  stopped: false,
  device: { hostStatus: "ready", sessions: [], devices: [], hosts: [], bootedBy: [], bootingDevices: [] } as Record<string, unknown>,
  client: null as unknown,
  pausePhysicalIos: vi.fn().mockResolvedValue({ ok: true }),
  pauseDevice: vi.fn().mockResolvedValue({ ok: true }),
}));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: s.cards, desktopActive: false, stopped: s.stopped, client: s.client }) }));
vi.mock("../state/device.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device.ts")>();
  return { ...actual, useDeviceState: () => ({ state: s.device, refresh: () => {} }), devicePhysicalPause: s.pausePhysicalIos, devicePause: s.pauseDevice };
});
vi.mock("./PreviewSessionPicture.tsx", () => ({
  PreviewSessionPicture: (props: { card: PreviewCard; interactiveLiveView?: boolean; liveControlToggle?: boolean }) => (
    <div data-test-picture={props.card.kind} data-interactive={String(props.interactiveLiveView)} data-toggle={String(props.liveControlToggle)}>
      <div data-fitted-screen="true" />
    </div>
  ),
}));
vi.mock("../device/DeviceLiveView.tsx", () => ({
  DeviceLiveView: (props: { deviceId: string; hostId: string; escapeLayer?: boolean }) => (
    <div data-test-device-live={props.deviceId} data-host={props.hostId} data-escape-layer={String(props.escapeLayer)}><div data-device-screen="" /></div>
  ),
}));

const { StageModeSurface } = await import("./StageModeHost.tsx");
const { HostProvider } = await import("../host/HostProvider.tsx");
const { releaseDesktopThread, useDesktopHolds } = await import("./desktopHolds.ts");
const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
const { emptyState } = await import("../host/store.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let controlListeners: Set<(control: Control) => void>;
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
function makeClient(take: (input: unknown) => Promise<unknown>) {
  const state = emptyState();
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  return {
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    getPreviewDisconnectEpoch: () => 0,
    setDocumentHidden: () => {},
    subscribeLiveViewControl: (cb: (control: Control) => void) => { controlListeners.add(cb); return () => controlListeners.delete(cb); },
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    liveViewTakeControl: vi.fn(take),
    liveViewReleaseControl: vi.fn().mockResolvedValue({ ok: true }),
    stopComputerUse: vi.fn().mockResolvedValue({ ok: true }),
    resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }),
    command: vi.fn().mockResolvedValue({ ok: true }),
  };
}
async function render() {
  await act(async () => root.render(<HostProvider value={{ client: s.client as never, now: () => new Date(), desktop: false, build: null } as never}><StageModeSurface threadId="t1" /></HostProvider>));
}
const q = <T extends Element = HTMLElement>(selector: string) => host.querySelector<T>(selector);
const viewport = () => q<HTMLDivElement>("[data-stage-viewport]");
async function press() {
  await act(async () => { viewport()?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
}

beforeEach(() => {
  controlListeners = new Set();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  usePreviewSessionStack.setState({ stage: { t1: true } });
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  for (const id of Object.keys(useDesktopHolds.getState().held)) releaseDesktopThread(id, null, () => {});
  s.cards = [];
  s.stopped = false;
  s.device = { hostStatus: "ready", sessions: [], devices: [], hosts: [], bootedBy: [], bootingDevices: [] };
  s.pausePhysicalIos.mockClear();
  s.pauseDevice.mockClear();
});

const desktopCard: PreviewCard = { id: "desk", threadId: "t1", target: "Notes", thread: "T", status: "working", kind: "desktop", runId: "run" };

it("yields the shown app on the first press within 50 ms, shows pending until the host grants it, then Resume hands back", async () => {
  let grant: (value: unknown) => void = () => {};
  const client = makeClient(() => new Promise((resolve) => { grant = resolve; }));
  s.client = client;
  s.cards = [desktopCard];
  await render();
  expect(q("[data-test-picture='desktop']")?.getAttribute("data-toggle")).toBe("false");
  expect(q("[data-stage-resume]")).toBeNull();
  const started = performance.now();
  await act(async () => { viewport()?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  expect(client.liveViewTakeControl).toHaveBeenCalledWith({ threadId: "t1", surface: "desktop" });
  expect(performance.now() - started).toBeLessThan(50);
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("yielding");
  expect(q("[data-stage-resume]")).toBeNull();
  await press();
  expect(client.liveViewTakeControl).toHaveBeenCalledTimes(1);
  await act(async () => { grant({ ok: true }); });
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("yielded");
  await act(async () => q<HTMLButtonElement>("[data-stage-resume]")?.click());
  expect(client.liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "t1", surface: "desktop" });
  expect(useDesktopHolds.getState().held.t1).toBeUndefined();
});

it("shows a refused yield as the agent's again", async () => {
  const client = makeClient(() => Promise.resolve({ ok: false, error: { message: "app not admitted" } }));
  s.client = client;
  s.cards = [desktopCard];
  await render();
  await press();
  expect(client.liveViewTakeControl).toHaveBeenCalledTimes(1);
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("working");
  expect(q("[data-stage-resume]")).toBeNull();
});

it("drops the hold when the host revokes the person's lease", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [desktopCard];
  await render();
  await press();
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("yielded");
  await act(async () => { for (const cb of controlListeners) cb({ threadId: "t1", surface: "desktop", controller: "none", canOperate: true, generation: 2 }); });
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("working");
});

it("yields a browser tab on a typed key, never on an app shortcut, and reads holding from live-view control", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [{ id: "tab", threadId: "t1", target: "example.com", thread: "T", status: "working", kind: "browser", tabId: "tab-1" }];
  await render();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true })); });
  expect(client.liveViewTakeControl).not.toHaveBeenCalled();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })); });
  expect(client.liveViewTakeControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: "tab-1" });
  await act(async () => { for (const cb of controlListeners) cb({ threadId: "t1", surface: "browser", tabId: "tab-1", controller: "you", canOperate: true, generation: 1 } as Control); });
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("yielded");
  await act(async () => q<HTMLButtonElement>("[data-stage-resume]")?.click());
  expect(client.liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: "tab-1" });
});

it("stops the shown surface on Escape only while focus is inside the stage", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [desktopCard];
  await render();
  document.body.focus();
  await act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  viewport()?.focus();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped by user");
  expect(client.liveViewTakeControl).not.toHaveBeenCalled();
});

it("leaves the agent alone with AppLock off: view only, nothing yields", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [desktopCard];
  await render();
  await act(async () => q<HTMLButtonElement>("[data-stage-applock]")?.click());
  expect(q("[data-stage-applock]")?.getAttribute("aria-checked")).toBe("false");
  expect(q("[data-stage-view-only]")).not.toBeNull();
  expect(q("[data-test-picture]")?.getAttribute("data-interactive")).toBe("false");
  await press();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })); });
  expect(client.liveViewTakeControl).not.toHaveBeenCalled();
});

it("shows a phone's interactive stream with its owner badge and pauses it on its own host", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.device = {
    hostStatus: "ready",
    hosts: [{ id: "studio-host", label: "Studio", kind: "ssh" }],
    devices: [
      { hostId: "studio-host", id: "UDID", name: "Jun's iPhone", platform: "ios", physical: true, booted: true },
      { hostId: "local", id: "SIM-1", name: "iPhone 17", platform: "ios", physical: false, booted: true },
    ],
    sessions: [
      { threadId: "t1", hostId: "studio-host", deviceId: "UDID", platform: "ios", openedAt: "2026-12-12T00:00:00Z" },
      { threadId: "t1", hostId: "local", deviceId: "SIM-1", platform: "ios", openedAt: "2026-12-12T00:00:01Z" },
    ],
    bootedBy: [],
    bootingDevices: [],
  };
  await render();
  expect(q("[data-test-device-live='UDID']")?.getAttribute("data-escape-layer")).toBe("false");
  expect(q("[data-stage-boot-badge]")?.getAttribute("data-stage-boot-badge")).toBe("yourDevice");
  expect(q("[data-stage-boot-badge]")?.textContent).toContain("Your device — GOAT will not shut it down");
  expect(q("[data-stage-device-kind]")?.getAttribute("data-stage-device-kind")).toBe("physical");
  await press();
  expect(s.pauseDevice).toHaveBeenCalledWith({ deviceId: "UDID", hostId: "studio-host" }, expect.anything());
  expect(s.pausePhysicalIos).not.toHaveBeenCalled();
  const tabs = host.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab]");
  expect(tabs).toHaveLength(2);
  await act(async () => tabs[1]?.click());
  expect(q("[data-test-device-live='SIM-1']")).not.toBeNull();
  expect(q("[data-stage-boot-badge]")?.textContent).toContain("Booted by you — GOAT will not shut down");
  s.device = { ...s.device, bootedBy: [{ hostId: "local", deviceId: "SIM-1", deviceName: "iPhone 17", threadId: "t1" }] };
  await render();
  expect(q("[data-stage-boot-badge]")).toBeNull();
});

it("exits back to the standard view", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.cards = [desktopCard];
  await render();
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(usePreviewSessionStack.getState().stage.t1).toBeUndefined();
});
