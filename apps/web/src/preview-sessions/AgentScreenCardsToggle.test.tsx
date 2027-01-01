// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { heldPopupCards } from "./heldPopupCards.ts";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { noteExplicitBrowserTakeover, reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../browser/personHold.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

const state = vi.hoisted(() => ({
  cards: [] as Array<{ id: string; threadId: string; target: string; thread: string; status: "working"; kind: "desktop" | "browser" | "unresolved"; tabId?: string }>,
  desktopActive: undefined as boolean | undefined,
  stop: vi.fn(),
  command: vi.fn(),
  devices: [] as Array<Record<string, unknown>>,
  sessions: [] as Array<Record<string, unknown>>,
  pausePhysicalIos: vi.fn().mockResolvedValue({ ok: true }),
  pauseDevice: vi.fn().mockResolvedValue({ ok: true }),
}));
vi.mock("./useComputerUseSessions.ts", () => ({
  useComputerUseSessions: () => ({
    cards: state.cards,
    desktopActive: state.desktopActive,
    stopped: false,
    client: {
      stopComputerUse: state.stop,
      command: state.command,
      getSnapshot: () => ({ state: { threads: {} } }),
    },
  }),
}));
vi.mock("../state/device.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device.ts")>();
  return {
    ...actual,
    useDeviceState: () => ({
      state: { hostStatus: "ready", devices: state.devices, sessions: state.sessions },
      loaded: true,
      error: null,
      refresh: vi.fn(),
    }),
    devicePhysicalPause: state.pausePhysicalIos,
    devicePause: state.pauseDevice,
  };
});
vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: () => [], useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
afterEach(() => {
  act(() => root.render(null));
  state.cards = [];
  state.desktopActive = undefined;
  state.devices = [];
  state.sessions = [];
  state.stop.mockClear();
  state.command.mockClear();
  state.pausePhysicalIos.mockClear();
  state.pauseDevice.mockClear();
  reloadPersonHoldsForTests();
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, narrow: false });
});
const card: PreviewCard & { threadId: string; status: "working"; kind: "desktop" } = { id: "s", threadId: "one", target: "Calendar", thread: "Thread", status: "working", kind: "desktop" };
const click = async (selector: string) => { await act(async () => host.querySelector<HTMLButtonElement>(selector)?.click()); };

it("hides the list toggle without sessions, honors desktopActive, and offers host stop across threads", async () => {
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  state.cards = [{ ...card, threadId: "other" }];
  state.desktopActive = true;
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector('[aria-label="Stop desktop computer use"]')).not.toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  await click('[aria-label="Stop desktop computer use"]'); expect(state.stop).toHaveBeenCalledWith("Stopped by user");

  // Completed recent desktop card with desktopActive=false must not keep Stop all lit.
  state.desktopActive = false;
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).toBeNull();
});

it("keeps the list toggle while the person holds a popup of this thread, and brings its closed card back", async () => {
  const popup = JSON.stringify([GOAT2_ENVIRONMENT_ID, "one", null, "tab-1"]) + ":popup:1";
  usePreviewSessionStack.getState().dismiss("one", heldPopupCards({ [popup]: "one" }, [], () => "")[0]!.id);
  noteExplicitBrowserTakeover("one", popup, true);
  await act(async () => root.render(<AgentScreenCardsToggle threadId="other" />));
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-stage-toggle]")).toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("false");
  await click("[data-agent-screen-toggle]");
  expect(usePreviewSessionStack.getState().hidden.one).toEqual([]);
  await act(async () => noteExplicitBrowserTakeover("one", popup, false));
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
});

it("stops desktop CUA, browser agent control, and active devices without ever calling stop_thread", async () => {
  const setExplicitHumanTakeover = vi.fn().mockResolvedValue(undefined);
  const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
  (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
    preview: { setExplicitHumanTakeover },
  };
  try {
    const browser = { ...card, id: "tab", kind: "browser" as const, tabId: "tab-1" };
    const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "one", null, "tab-1"]);
    state.cards = [browser];
    state.desktopActive = false;
    await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
    expect(host.querySelector('[aria-label="Stop all screen sessions"]')).not.toBeNull();
    expect(host.querySelector('[data-agent-screen-toggle]')).not.toBeNull();
    await click('[aria-label="Stop all screen sessions"]');
    expect(state.stop).not.toHaveBeenCalled();
    expect(state.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
    expect(setExplicitHumanTakeover).toHaveBeenCalledWith(runtimeTabId, true);
    expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[runtimeTabId]).toBe("one");

    reloadPersonHoldsForTests();
    state.stop.mockClear();
    state.command.mockClear();
    setExplicitHumanTakeover.mockClear();
    state.cards = [browser, { ...card, threadId: "other" }];
    state.desktopActive = true;
    state.devices = [
      { hostId: "local", id: "00008130-IOS", platform: "ios", physical: true, paused: false },
      { hostId: "local", id: "SIM-1", platform: "ios", physical: false },
    ];
    state.sessions = [
      { threadId: "one", hostId: "local", deviceId: "00008130-IOS", platform: "ios" },
      { threadId: "other", hostId: "local", deviceId: "SIM-1", platform: "ios" },
    ];
    await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
    expect(host.querySelector('[aria-label="Stop all screen sessions"]')).not.toBeNull();
    await click('[aria-label="Stop all screen sessions"]');
    expect(state.stop).toHaveBeenCalledWith("Stopped by user");
    expect(setExplicitHumanTakeover).toHaveBeenCalledWith(runtimeTabId, true);
    expect(state.pausePhysicalIos).toHaveBeenCalledWith({ udid: "00008130-IOS" }, GOAT2_ENVIRONMENT_ID);
    expect(state.pauseDevice).toHaveBeenCalledWith({ hostId: "local", deviceId: "SIM-1" }, GOAT2_ENVIRONMENT_ID);
    expect(state.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  } finally {
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
  }
});

it("shows the unresolved card toggle without offering desktop stop", async () => {
  state.cards = [{ ...card, kind: "unresolved", target: "" }];
  state.desktopActive = false;
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).toBeNull();
  expect(host.querySelector('[data-agent-screen-toggle]')).not.toBeNull();
});

it("keeps browser Stop and Take over active while desktop emergency stop only pauses the desktop card", async () => {
  const browser = { ...card, id: "tab", kind: "browser" as const };
  const stop = vi.fn();
  const takeOver = vi.fn();
  await act(async () => root.render(<PreviewSessionCards cards={[browser, card]} stopped onStop={stop} onTakeOver={takeOver} onResume={() => {}} />));
  const articles = host.querySelectorAll("article");
  expect(articles[0]?.getAttribute("aria-label")).toBe("Calendar: Working");
  expect(articles[0]?.textContent).not.toContain("Use Stop in the thread composer to end the turn.");
  expect(articles[0]?.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(articles[0]?.querySelector('[aria-label="Take over"]')).not.toBeNull();
  expect(articles[1]?.querySelector('[aria-label="Resume"]')).not.toBeNull();
  await act(async () => articles[0]?.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click());
  expect(takeOver).toHaveBeenCalledWith(browser);
  await act(async () => articles[0]?.querySelector<HTMLButtonElement>('[aria-label="Stop"]')?.click());
  expect(stop).toHaveBeenCalledWith(browser);
});

it("hides and restores a closed card and remembers shown choice per thread", async () => {
  state.cards = [card];
  function View() {
    const shown = usePreviewSessionStack((s) => s.shown.one !== false);
    return <><AgentScreenCardsToggle threadId="one" />{shown && <PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />}</>;
  }
  await act(async () => root.render(<View />));
  await click('[aria-label="Close"]'); expect(host.querySelector("article")).toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("false");
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).not.toBeNull();
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).toBeNull();
  expect(usePreviewSessionStack.getState().shown.one).toBe(false);
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).not.toBeNull();
});

it("closes a pinned card after its session stops", async () => {
  await act(async () => root.render(<PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />));
  await click('[aria-label="Pin"]');
  await act(async () => root.render(<PreviewSessionCards threadId="one" cards={[]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />));
  expect(host.querySelector("article")).not.toBeNull();
  await click('[aria-label="Close"]');
  expect(host.querySelector("article")).toBeNull();
});

it("remembers the expanded card per thread across remounts", async () => {
  const view = <PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />;
  await act(async () => root.render(view));
  await click('[aria-label="Expand"]');
  expect(host.querySelector('[data-expanded="true"]')).not.toBeNull();
  await act(async () => root.render(null));
  await act(async () => root.render(view));
  expect(host.querySelector('[data-expanded="true"]')).not.toBeNull();
});

it("syncs aria-pressed with narrow-viewport auto-hide and opens on a single click", async () => {
  state.cards = [card];
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, narrow: true });
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  const toggle = host.querySelector<HTMLButtonElement>("[data-agent-screen-toggle]");
  expect(toggle).not.toBeNull();
  expect(toggle?.getAttribute("aria-pressed")).toBe("false");
  await click("[data-agent-screen-toggle]");
  expect(usePreviewSessionStack.getState().shown.one).toBe(true);
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("true");
});

it("Stop all in a remote thread stops that machine's desktop and never this host's", async () => {
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const key = ':remote:["mac-studio","rt"]';
  state.cards = [{ ...card, id: "remote-app", threadId: key, keepLive: true, runId: "r", machine } as never];
  state.desktopActive = false;
  await act(async () => root.render(<AgentScreenCardsToggle threadId={key} />));
  await click('[aria-label="Stop desktop computer use"]');
  expect(state.stop).not.toHaveBeenCalled();
  expect(state.command).toHaveBeenCalledWith({ type: "stop_computer_use", reason: "Stopped by user", machine });
});

it("Stop all in a remote thread leaves this host's active desktop to the global Esc and stops only that machine", async () => {
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const key = ':remote:["mac-studio","rt"]';
  state.cards = [{ ...card, id: "local-app", threadId: "local" } as never, { ...card, id: "remote-app", threadId: key, keepLive: true, runId: "r", machine } as never];
  state.desktopActive = true;
  await act(async () => root.render(<AgentScreenCardsToggle threadId={key} />));
  await click('[aria-label="Stop desktop computer use"]');
  expect(state.stop).not.toHaveBeenCalled();
  expect(state.command).toHaveBeenCalledTimes(1);
  expect(state.command).toHaveBeenCalledWith({ type: "stop_computer_use", reason: "Stopped by user", machine });
});

it("Stop all in a remote thread leaves this host's browser cards and devices alone", async () => {
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const key = ':remote:["mac-studio","rt"]';
  const setExplicitHumanTakeover = vi.fn().mockResolvedValue(undefined);
  const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
  (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = { preview: { setExplicitHumanTakeover } };
  try {
    state.cards = [
      { ...card, id: "local-tab", threadId: "local", kind: "browser", tabId: "tab-1" } as never,
      { ...card, id: "remote-app", threadId: key, keepLive: true, runId: "r", machine } as never,
    ];
    state.sessions = [{ threadId: "local", hostId: "local", deviceId: "sim-1", platform: "ios" }];
    state.desktopActive = false;
    await act(async () => root.render(<AgentScreenCardsToggle threadId={key} />));
    await click("[data-agent-screen-stop-all]");
    expect(setExplicitHumanTakeover).not.toHaveBeenCalled();
    expect(state.pauseDevice).not.toHaveBeenCalled();
    expect(state.pausePhysicalIos).not.toHaveBeenCalled();
    expect(state.stop).not.toHaveBeenCalled();
    expect(state.command).toHaveBeenCalledTimes(1);
    expect(state.command).toHaveBeenCalledWith({ type: "stop_computer_use", reason: "Stopped by user", machine });
  } finally {
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
  }
});
