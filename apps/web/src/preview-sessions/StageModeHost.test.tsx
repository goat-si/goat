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
  touches: [] as string[],
}));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: s.cards, desktopActive: false, stopped: s.stopped, client: s.client }) }));
vi.mock("../state/device.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device.ts")>();
  return { ...actual, useDeviceState: () => ({ state: s.device, refresh: () => {} }), devicePhysicalPause: s.pausePhysicalIos, devicePause: s.pauseDevice };
});
vi.mock("./PreviewSessionPicture.tsx", () => ({
  PreviewSessionPicture: (props: { card: PreviewCard; interactiveLiveView?: boolean; liveControlToggle?: boolean }) => (
    <div data-test-picture={props.card.kind} data-interactive={String(props.interactiveLiveView)} data-toggle={String(props.liveControlToggle)}>
      <div data-fitted-screen="true" data-live-view-interactive="true" tabIndex={0} />
    </div>
  ),
}));
vi.mock("../device/DeviceLiveView.tsx", () => ({
  DeviceLiveView: (props: { deviceId: string; hostId: string; escapeLayer?: boolean }) => (
    <div data-test-device-live={props.deviceId} data-host={props.hostId} data-escape-layer={String(props.escapeLayer)} onPointerDown={() => { s.touches.push(props.deviceId); }}><div data-device-screen="" role="application" tabIndex={0} /></div>
  ),
}));

const { StageModeSurface } = await import("./StageModeHost.tsx");
const { HostProvider } = await import("../host/HostProvider.tsx");
const { releaseDesktopThread, useDesktopHolds } = await import("./desktopHolds.ts");
const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
const { emptyState } = await import("../host/store.ts");
const { reloadPersonHoldsForTests, usePersonHeldBrowserTabs } = await import("../browser/personHold.ts");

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
async function render(threads: readonly string[] = ["t1"]) {
  await act(async () => root.render(<HostProvider value={{ client: s.client as never, now: () => new Date(), desktop: false, build: null } as never}>{threads.map((id, index) => <StageModeSurface key={`${id}-${index}`} threadId={id} />)}</HostProvider>));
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
  s.touches = [];
  reloadPersonHoldsForTests();
});

const desktopCard: PreviewCard = { id: "desk", threadId: "t1", target: "Notes", thread: "T", status: "working", kind: "desktop", runId: "run" };

it("yields the shown app on the first press within 50 ms, shows pending until the host grants it, then Resume hands back", async () => {
  let grant: (value: unknown) => void = () => {};
  let calledAt = Number.NaN;
  const client = makeClient(() => {
    calledAt = performance.now();
    return new Promise((resolve) => { grant = resolve; });
  });
  s.client = client;
  s.cards = [desktopCard];
  await render();
  expect(q("[data-test-picture='desktop']")?.getAttribute("data-toggle")).toBe("false");
  expect(q("[data-stage-resume]")).toBeNull();
  const started = performance.now();
  await act(async () => { viewport()?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  expect(client.liveViewTakeControl).toHaveBeenCalledWith({ threadId: "t1", surface: "desktop" });
  // The host command leaves inside the press's own dispatch, before React renders the pending state.
  expect(calledAt - started).toBeLessThan(50);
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

it("uses a browser card's scoped runtime tab id for Stage takeover and control state", async () => {
  const runtimeTabId = JSON.stringify(["goat2-local", "t1", null, "tab-1"]);
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [{ id: "tab", threadId: "t1", target: "example.com", thread: "T", status: "working", kind: "browser", tabId: "tab-1", runtimeTabId }];
  await render();
  await press();
  expect(client.liveViewTakeControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: runtimeTabId });
  await act(async () => { for (const cb of controlListeners) cb({ threadId: "t1", surface: "browser", tabId: runtimeTabId, controller: "you", canOperate: true, generation: 1 } as Control); });
  expect(q("[data-stage-status]")?.getAttribute("data-stage-status")).toBe("yielded");
  await act(async () => q<HTMLButtonElement>("[data-stage-resume]")?.click());
  expect(client.liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: runtimeTabId });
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
  expect(q("[data-stage-picture]")?.hasAttribute("inert")).toBe(true);
  expect(q("[data-test-picture]")?.getAttribute("data-interactive")).toBe("false");
  await press();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })); });
  expect(client.liveViewTakeControl).not.toHaveBeenCalled();
});

it("co-drives a physical phone, holds a simulator with its first press, and shows each one's owner", async () => {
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
  expect(q("[data-stage-meta]")?.textContent).toContain("Studio");
  // A physical phone gets the press itself (the host yields on the person's touch); it is never paused by a press.
  await act(async () => { q("[data-device-screen]")?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  expect(s.touches).toEqual(["UDID"]);
  expect(s.pauseDevice).not.toHaveBeenCalled();
  expect(s.pausePhysicalIos).not.toHaveBeenCalled();
  // Escape typed into the co-driven phone is the phone stream's; elsewhere in the stage it stops (pauses) the phone.
  const phoneScreen = q<HTMLElement>("[data-device-screen]")!;
  phoneScreen.focus();
  await act(async () => { phoneScreen.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(s.pauseDevice).not.toHaveBeenCalled();
  viewport()?.focus();
  await act(async () => { viewport()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(s.pauseDevice).toHaveBeenCalledWith({ deviceId: "UDID", hostId: "studio-host" }, expect.anything());
  s.pauseDevice.mockClear();
  // A simulator is held: the first press pauses it on its own host and never reaches it.
  const tabs = host.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab]");
  expect(tabs).toHaveLength(2);
  await act(async () => tabs[1]?.click());
  expect(q("[data-test-device-live='SIM-1']")).not.toBeNull();
  expect(q("[data-stage-boot-badge]")?.textContent).toContain("Booted by you — GOAT will not shut down");
  await act(async () => { q("[data-device-screen]")?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  expect(s.pauseDevice).toHaveBeenCalledWith({ deviceId: "SIM-1", hostId: "local" }, expect.anything());
  expect(s.touches).toEqual(["UDID"]);
  s.device = { ...s.device, bootedBy: [{ hostId: "local", deviceId: "SIM-1", deviceName: "iPhone 17", threadId: "t1" }] };
  await render();
  expect(q("[data-stage-boot-badge]")).toBeNull();
});

it("reads a paused physical phone as Paused, never as the person's control", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.device = {
    hostStatus: "ready", hosts: [], bootedBy: [], bootingDevices: [],
    devices: [{ hostId: "local", id: "UDID", name: "iPhone", platform: "ios", physical: true, booted: true, paused: true }],
    sessions: [{ threadId: "t1", hostId: "local", deviceId: "UDID", platform: "ios", openedAt: "2026-12-12T00:00:00Z" }],
  };
  await render();
  expect(q("[data-stage-status]")?.textContent).toBe("Paused");
  expect(q("[data-stage-in-control]")).toBeNull();
  expect(q("[data-stage-resume]")).not.toBeNull();
});

it("leaves Escape to the surface the person holds, and stops only the stage whose pane has focus", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  s.cards = [
    { id: "tab-a", threadId: "t1", target: "a.example", thread: "A", status: "working", kind: "browser", tabId: "tab-a" },
    { id: "tab-b", threadId: "t2", target: "b.example", thread: "B", status: "working", kind: "browser", tabId: "tab-b" },
  ];
  await render(["t1", "t2"]);
  const panes = host.querySelectorAll<HTMLElement>("[data-stage-surface-pane]");
  const second = panes[1]!.querySelector<HTMLElement>("[data-stage-viewport]")!;
  second.focus();
  await act(async () => { second.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  const held = Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers);
  expect(held.some((id) => id.includes("tab-b"))).toBe(true);
  expect(held.some((id) => id.includes("tab-a"))).toBe(false);
  // The first stage's person takes the tab; Escape typed into it then belongs to the page.
  reloadPersonHoldsForTests();
  await act(async () => { for (const cb of controlListeners) cb({ threadId: "t1", surface: "browser", tabId: "tab-a", controller: "you", canOperate: true, generation: 1 } as Control); });
  const inside = panes[0]!.querySelector<HTMLElement>("[data-live-view-interactive]")!;
  inside.focus();
  await act(async () => { inside.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers).toEqual({});
  expect(client.liveViewReleaseControl).not.toHaveBeenCalled();
});

it("stops only the focused pane's surface when one thread shows in two panes", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.cards = [
    { id: "tab-a", threadId: "t1", target: "a.example", thread: "A", status: "working", kind: "browser", tabId: "tab-a" },
    { id: "tab-b", threadId: "t1", target: "b.example", thread: "A", status: "working", kind: "browser", tabId: "tab-b" },
  ];
  await render(["t1", "t1"]);
  const panes = host.querySelectorAll<HTMLElement>("[data-stage-surface-pane]");
  const keys = [...panes].map((pane) => pane.getAttribute("data-stage-pane-key"));
  expect(keys[0]).not.toBe(keys[1]);
  // The first pane shows tab-b; the second (registered last) still shows tab-a.
  const tabB = [...panes[0]!.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab]")].find((tab) => tab.textContent?.includes("b.example"))!;
  await act(async () => tabB.click());
  const first = panes[0]!.querySelector<HTMLElement>("[data-stage-viewport]")!;
  first.focus();
  await act(async () => { first.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  const held = Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers);
  expect(held.some((id) => id.includes("tab-b"))).toBe(true);
  expect(held.some((id) => id.includes("tab-a"))).toBe(false);
});

it("moves focus into the live view once the host grants the yield", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.cards = [desktopCard];
  await render();
  await press();
  await act(async () => { await new Promise<void>((resolve) => requestAnimationFrame(() => resolve())); });
  expect(document.activeElement).toBe(q("[data-live-view-interactive]"));
});

it("exits back to the standard view", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  s.cards = [desktopCard];
  await render();
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(usePreviewSessionStack.getState().stage.t1).toBeUndefined();
});

it("wires Electron OS tiling buttons and restores bounds on exit", async () => {
  const calls: string[] = [];
  (window as unknown as Record<string, unknown>).goat2Desktop = {
    setStageModeTiling: async (preset: string) => {
      calls.push(preset);
      return { active: preset !== "restore", preset: preset === "restore" ? null : preset, applied: true };
    },
  };
  try {
    s.client = makeClient(() => Promise.resolve({ ok: true }));
    s.cards = [desktopCard];
    await render();
    const tileLeftBtn = q<HTMLButtonElement>('[data-stage-tile="split-left"]');
    expect(tileLeftBtn).not.toBeNull();
    await act(async () => {
      tileLeftBtn!.click();
      await Promise.resolve();
    });
    expect(calls).toEqual(["split-left"]);
    const restoreBtn = q<HTMLButtonElement>('[data-stage-tile="restore"]');
    expect(restoreBtn).not.toBeNull();
    await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
    expect(calls).toEqual(["split-left", "restore"]);
  } finally {
    delete (window as unknown as Record<string, unknown>).goat2Desktop;
  }
});

it("hydrates initial tiling state via getStageModeTilingState and never double-restores on unmount", async () => {
  const calls: string[] = [];
  const getCalls = { count: 0 };
  (window as unknown as Record<string, unknown>).goat2Desktop = {
    getStageModeTilingState: async () => {
      getCalls.count += 1;
      return { active: true, preset: "split-right", applied: true };
    },
    setStageModeTiling: async (preset: string) => {
      calls.push(preset);
      return { active: preset !== "restore", preset: preset === "restore" ? null : preset, applied: true };
    },
  };
  try {
    s.client = makeClient(() => Promise.resolve({ ok: true }));
    s.cards = [desktopCard];
    await render();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getCalls.count).toBe(1);
    expect(q<HTMLButtonElement>('[data-stage-tile="restore"]')).not.toBeNull();
    // Exiting a pane that did not initiate tiling itself does not clobber tiling.
    await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
    expect(calls).toEqual([]);
  } finally {
    delete (window as unknown as Record<string, unknown>).goat2Desktop;
  }
});

const { useRightPanelStore } = await import("../rightPanelStore.ts");
const { scopeThreadRef, scopedThreadKey } = await import("@goat2/client/scoped-refs");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const panelKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, "t1" as never));
const tabCard = (id: string, status: PreviewCard["status"]): PreviewCard => ({ id, threadId: "t1", target: id + ".example", thread: "T", status, kind: "browser", tabId: id });
function setPanel(isOpen: boolean, activeTab: string, tabs: readonly string[]) {
  useRightPanelStore.setState({
    byThreadKey: {
      [panelKey]: {
        isOpen,
        activeSurfaceId: `browser:${activeTab}`,
        surfaces: tabs.map((tab) => ({ id: `browser:${tab}` as const, kind: "preview" as const, resourceId: tab })),
      },
    },
  });
}
const selectedTab = () => [...host.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab]")].find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent;
const tabNamed = (name: string) => [...host.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab]")].find((tab) => tab.textContent === name)!;

it("opens on the right panel's active tab and follows the agent once that tab stops", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  setPanel(true, "tab-b", ["tab-a", "tab-b"]);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "waiting")];
  await render();
  expect(selectedTab()).toBe("tab-b.example");
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "stopped")];
  await render();
  expect(selectedTab()).toBe("tab-a.example");
  // The preference is gone: tab-b coming back does not pull the stage back to it.
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  expect(selectedTab()).toBe("tab-a.example");
});

it("keeps a tab the person clicked, even after it stops, until Resume", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  setPanel(false, "tab-a", []);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  await act(async () => tabNamed("tab-b.example").click());
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "stopped")];
  await render();
  expect(selectedTab()).toBe("tab-b.example");
});

const tabControl = (tabId: string, controller: string, generation: number) =>
  act(async () => { for (const cb of controlListeners) cb({ threadId: "t1", surface: "browser", tabId, controller, canOperate: true, generation } as Control); });
const releasedTabs = (client: ReturnType<typeof makeClient>) => client.liveViewReleaseControl.mock.calls.map((call) => (call[0] as { tabId?: string }).tabId);

it("hands back only the lease this pane took, on switching away, and never twice on exit and unmount", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  setPanel(false, "tab-a", []);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  await press();
  expect(client.liveViewTakeControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: "tab-a" });
  await tabControl("tab-a", "you", 1);
  await act(async () => tabNamed("tab-b.example").click());
  expect(releasedTabs(client)).toEqual(["tab-a"]);
  await tabControl("tab-a", "none", 2);
  // Switching or exiting without a lease of its own sends no release.
  await act(async () => tabNamed("tab-a.example").click());
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(releasedTabs(client)).toEqual(["tab-a"]);
  // A lease taken and then left by exit is handed back once, not again on unmount.
  await press();
  await tabControl("tab-a", "you", 3);
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  act(() => root.render(<div />));
  expect(releasedTabs(client)).toEqual(["tab-a", "tab-a"]);
});

it("hands a held tab back on unmount", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  setPanel(false, "tab-a", []);
  s.cards = [tabCard("tab-a", "working")];
  await render();
  await press();
  await tabControl("tab-a", "you", 1);
  act(() => root.render(<div />));
  expect(client.liveViewReleaseControl).toHaveBeenCalledTimes(1);
  expect(client.liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "t1", surface: "browser", tabId: "tab-a" });
});

it("forgets a lease the host already took back: no release for a tab nobody holds", async () => {
  const client = makeClient(() => Promise.resolve({ ok: true }));
  s.client = client;
  setPanel(false, "tab-a", []);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  await press();
  await tabControl("tab-a", "you", 1);
  await tabControl("tab-a", "agent", 2);
  await act(async () => tabNamed("tab-b.example").click());
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  act(() => root.render(<div />));
  expect(client.liveViewReleaseControl).not.toHaveBeenCalled();
});

it("hands a late-granted lease straight back when the person moved on or the pane closed", async () => {
  let grant: (value: unknown) => void = () => {};
  const client = makeClient(() => new Promise((resolve) => { grant = resolve; }));
  s.client = client;
  setPanel(false, "tab-a", []);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  await press();
  await act(async () => tabNamed("tab-b.example").click());
  expect(client.liveViewReleaseControl).not.toHaveBeenCalled();
  await act(async () => { grant({ ok: true }); });
  expect(releasedTabs(client)).toEqual(["tab-a"]);
  // Exit afterwards sends nothing more: the pane never stored that lease.
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(releasedTabs(client)).toEqual(["tab-a"]);

  act(() => root.render(<div />));
  usePreviewSessionStack.setState({ stage: { t1: true } });
  s.cards = [tabCard("tab-b", "working")];
  await render();
  await press();
  act(() => root.render(<div />));
  await act(async () => { grant({ ok: true }); });
  expect(releasedTabs(client)).toEqual(["tab-a", "tab-b"]);
});

it("shows the stage's tab in the open right panel on exit, and never opens a closed panel", async () => {
  s.client = makeClient(() => Promise.resolve({ ok: true }));
  setPanel(true, "tab-a", ["tab-a", "tab-b"]);
  s.cards = [tabCard("tab-a", "working"), tabCard("tab-b", "working")];
  await render();
  await act(async () => tabNamed("tab-b.example").click());
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(useRightPanelStore.getState().byThreadKey[panelKey]).toMatchObject({ isOpen: true, activeSurfaceId: "browser:tab-b" });

  act(() => root.render(<div />));
  usePreviewSessionStack.setState({ stage: { t1: true } });
  setPanel(false, "tab-a", ["tab-a", "tab-b"]);
  await render();
  await act(async () => tabNamed("tab-b.example").click());
  await act(async () => q<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(useRightPanelStore.getState().byThreadKey[panelKey]).toMatchObject({ isOpen: false, activeSurfaceId: "browser:tab-a" });
});
