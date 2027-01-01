// P3-B slice 1 on the lifted v1 address row and webview hosting, in Chromium with a fake window.goat2Desktop.preview
// (the shared contract with apps/desktop): a Browser tab shows Back / Forward / Refresh and the address field with Ask as
// the row's last control, the first submit turns "browser:new" into a real tab whose <webview> appears only once the
// tab is shown, a later submit calls navigate, desktop state feeds the row, and closing the tab releases its guest.
import type { Goat2AgentTabRequest } from "../components/preview/previewBridge";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";

type Listener = (tabId: string, state: unknown) => void;
const listeners = new Set<Listener>();
type AgentTabListener = (request: Goat2AgentTabRequest) => void;
const agentTabListeners = new Set<AgentTabListener>();
const calls: Array<[string, ...unknown[]]> = [];
const record =
  (name: string) =>
  async (...args: unknown[]) => {
    calls.push([name, ...args]);
  };
const recordedMethods = [
  "setExplicitHumanTakeover", "setForwardedShortcuts", "createTab", "closeTab", "registerWebview", "navigate", "goBack", "goForward",
  "refresh", "stopLoading", "zoomIn", "zoomOut", "resetZoom", "setZoomFactor", "hardReload", "setAudioMuted", "openDevTools",
];
const fakePreview = Object.freeze({
  ...Object.fromEntries(recordedMethods.map((name) => [name, record(name)])),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: Listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  onOpenLink: () => () => undefined,
  recording: {
    onInput: () => () => undefined,
    onPrivate: () => () => undefined,
  },
  onAgentTab: (listener: AgentTabListener) => {
    agentTabListeners.add(listener);
    return () => agentTabListeners.delete(listener);
  },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

// The machine name the engine pill reads (localMachineName.ts reads it from the host's fleet snapshot; its own test
// covers that). Null by default: the pill then names the engine only.
const localMachine = vi.hoisted(() => ({ name: null as string | null }));
vi.mock("./localMachineName", () => ({ useLocalMachineName: () => localMachine.name }));

// Loaded after the fake bridge exists: the bridge seam reads window.goat2Desktop.preview once, as v1 reads desktopBridge.
const { useRightPanelStore } = await import("../rightPanelStore");
const { V1Boundary } = await import("../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { BrowserEnginePill } = await import("./BrowserEnginePill");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { openGoat2BrowserTab, readGoat2ThreadBrowser } = await import("../previewStateStore");
// Pre-load the right panel's lazy tab modules before any test runs so expect.poll never races cold Vite transforms under CI load.
await import("./V1BrowserTab");
await import("../device/V1DeviceTab");

const MOD = /mac/i.test(navigator.platform) ? "Meta" : "Control";

const THREAD = "p3b-browser-tab";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  calls.length = 0;
  localMachine.name = null;
});

async function mount(onAsk?: (page: { url: string; title: string }) => void, options?: { waitForTabbar?: boolean; card?: React.ReactNode }) {
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });
  root.render(
    <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
      {options?.card}
      <Goat2BrowserHost />
      <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/p3b" container={row} onAsk={onAsk} />
    </V1Boundary>,
  );
  if (options?.waitForTabbar !== false) {
    await expect.poll(() => document.querySelector("[data-right-panel-tabbar]")).not.toBeNull();
  } else {
    await expect.poll(() => document.querySelector("[data-goat2-browser-host]")).not.toBeNull();
  }
  return row;
}

const addressInput = () => document.querySelector<HTMLInputElement>("[data-preview-url-input]");
const webviews = () => [...document.querySelectorAll<HTMLElement>("webview")];
const reloadCalls = () => calls.filter(([name]) => name === "hardReload" || name === "refresh");
const threadKey = `${ref.environmentId}:${ref.threadId}`;

function openAgentTab(tabId: string, url: string, key = threadKey) {
  for (const listener of agentTabListeners) listener({ action: "open", threadKey: key, tabId, url });
}

async function submitExample() {
  await userEvent.fill(addressInput()!, "example.com");
  await userEvent.keyboard("{Enter}");
  await expect.poll(activeBrowserTabId).not.toBeNull();
}

function reportExample(runtimeTabId: string, canGoBack: boolean, keyboardShielded = false) {
  for (const listener of listeners)
    listener(runtimeTabId, {
      tabId: runtimeTabId,
      webContentsId: 7,
      keyboardShielded,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example Domain" },
      canGoBack,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: "now",
    });
}

function viewedPanel() {
  const { byThreadKey } = useRightPanelStore.getState();
  return byThreadKey[Object.keys(byThreadKey).find((key) => key.includes(THREAD))!];
}

const activeBrowserTabId = () => {
  const id = viewedPanel()?.activeSurfaceId;
  return id?.startsWith("browser:") ? id.slice("browser:".length) : null;
};

it("hides the engine pill in the address row for the local default builtin browser", async () => {
  localMachine.name = "mac-studio";
  useRightPanelStore.getState().openBrowser(ref, null);
  await mount();
  await expect.poll(addressInput).not.toBeNull();
  expect(document.querySelector("[data-surface-subheader] [data-browser-engine-pill]")).toBeNull();
  expect(addressInput()!.getBoundingClientRect().width).toBeGreaterThanOrEqual(120);
});

it("renders a 24px logo-only focusable engine button with remote dot and click popover for external or remote engines", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    root.unmount();
    host.remove();
  });
  root.render(
    <V1Boundary>
      <div className="flex items-center gap-2 p-4">
        <BrowserEnginePill engine="aside" device="mac-studio" />
        <BrowserEnginePill engine="builtin" device="remote-box" isRemote />
      </div>
    </V1Boundary>,
  );

  await expect.poll(() => host.querySelector<HTMLButtonElement>('[data-browser-engine-pill="aside"]')).not.toBeNull();
  const asideBtn = host.querySelector<HTMLButtonElement>('[data-browser-engine-pill="aside"]')!;
  expect(asideBtn.textContent).toBe("");
  expect(asideBtn.getAttribute("aria-label")).toBe("Aside · mac-studio");
  expect(asideBtn.querySelector("[data-browser-engine-remote-dot]")).toBeNull();
  expect(Math.round(asideBtn.getBoundingClientRect().width)).toBe(24);
  expect(Math.round(asideBtn.getBoundingClientRect().height)).toBe(24);

  const remoteBtn = host.querySelector<HTMLButtonElement>('[data-browser-engine-pill="builtin"]')!;
  expect(remoteBtn.textContent).toBe("");
  expect(remoteBtn.getAttribute("aria-label")).toBe("GOAT browser · remote-box");
  expect(remoteBtn.querySelector("[data-browser-engine-remote-dot]")).not.toBeNull();

  await userEvent.click(remoteBtn);
  await expect.poll(() => document.querySelector("[data-browser-engine-popover]")).not.toBeNull();
  const popover = document.querySelector("[data-browser-engine-popover]")!;
  expect(popover.textContent).toContain("GOAT browser");
  expect(popover.textContent).toContain("Remote");
  expect(popover.textContent).toContain("remote-box");
});

it("shows the v1 address row with Ask last, turns a new tab into a real one on submit and navigates after that", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  const onAsk = vi.fn();
  await mount(onAsk);

  await expect.poll(addressInput).not.toBeNull();
  const row = document.querySelector<HTMLElement>("[data-surface-subheader]")!;
  // Base UI's Autocomplete adds a hidden form input next to the visible one; only controls a person sees count.
  const controls = [...row.querySelectorAll<HTMLElement>("button, input")].filter((control) => control.getAttribute("aria-hidden") !== "true");
  expect(controls.map((control) => control.getAttribute("aria-label") ?? control.textContent?.trim())).toEqual([
    "Back",
    "Forward",
    "Refresh",
    "Search or enter URL",
    "Ask",
  ]);
  // A new tab takes focus in its address field (v1 focusUrlNonce) and has no guest yet.
  await expect.poll(() => document.activeElement).toBe(addressInput());
  expect(webviews()).toHaveLength(0);

  await submitExample();
  const tabId = activeBrowserTabId()!;
  const runtimeTabId = goat2RuntimeTabId(ref, tabId);
  expect(readGoat2ThreadBrowser(ref).tabs[tabId]?.url).toBe("https://example.com/");
  // Shown now: the host mounts its guest at the first URL in the one browser partition, after createTab.
  await expect.poll(() => webviews().length).toBe(1);
  expect(webviews()[0]!.getAttribute("src")).toBe("https://example.com/");
  expect(webviews()[0]!.getAttribute("partition")).toBe("persist:goat2-browser");
  expect(webviews()[0]!.getAttribute("data-preview-tab")).toBe(runtimeTabId);
  await expect.poll(() => calls.some(([name, id]) => name === "createTab" && id === runtimeTabId)).toBe(true);

  // The desktop reports the page; the row follows it (Back enabled) and Ask hands it to the composer.
  reportExample(runtimeTabId, true);
  await expect.poll(() => document.querySelector<HTMLButtonElement>('[aria-label="Back"]')?.disabled).toBe(false);
  await expect.poll(() => document.querySelector('[role="tab"]')?.textContent).toContain("Example Domain");
  await userEvent.click(document.querySelector<HTMLElement>('[aria-label="Back"]')!);
  await expect.poll(() => calls.some(([name, id]) => name === "goBack" && id === runtimeTabId)).toBe(true);
  await userEvent.click(document.querySelector<HTMLElement>("[data-browser-ask]")!);
  expect(onAsk).toHaveBeenCalledWith({ url: "https://example.com/", title: "Example Domain" });

  const destination = "https://example.org/path";
  const input = new URL(destination);
  input.username = "fixture-user";
  input.password = "fixture-password";
  await userEvent.fill(addressInput()!, input.href);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => calls.some(([name, id, url]) =>
    name === "navigate" && id === runtimeTabId && url === destination)).toBe(true);
  for (const listener of listeners)
    listener(runtimeTabId, {
      tabId: runtimeTabId,
      webContentsId: 7,
      navStatus: { kind: "Success", url: destination, title: "Example" },
      canGoBack: true,
      canGoForward: false,
      controller: "none",
      updatedAt: "now",
    });
  await expect.poll(() => addressInput()?.value === destination).toBe(true);
  const address = addressInput()!;
  address.focus();
  address.select();
  const pasteTarget = document.createElement("input");
  document.body.append(pasteTarget);
  try {
    await userEvent.keyboard(`{${MOD}>}c{/${MOD}}`);
    pasteTarget.focus();
    await userEvent.keyboard(`{${MOD}>}v{/${MOD}}`);
    expect(pasteTarget.value === destination).toBe(true);
  } finally {
    pasteTarget.remove();
  }
  expect(webviews()).toHaveLength(1);

  // Closing the tab unhosts its guest and releases the desktop tab.
  useRightPanelStore.getState().closeSurface(ref, `browser:${tabId}`);
  await expect.poll(() => webviews().length).toBe(0);
  await expect.poll(() => calls.some(([name, id]) => name === "closeTab" && id === runtimeTabId)).toBe(true);
  expect(readGoat2ThreadBrowser(ref).tabs[tabId]).toBeUndefined();
});

it("reloads the page, never the app, on the browser reload keys pressed in the panel's address bar, and hard-reloads on Shift+Click", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  await mount();
  await expect.poll(addressInput).not.toBeNull();
  await submitExample();
  const runtimeTabId = goat2RuntimeTabId(ref, activeBrowserTabId()!);
  reportExample(runtimeTabId, false);
  await expect.poll(() => document.querySelector('[role="tab"]')?.textContent).toContain("Example Domain");

  // Real key events in Chromium: the app-root listener consumes them (so the desktop's View > Reload / Force Reload
  // accelerators, which run only for unhandled keys, never fire) and reloads the panel's page instead.
  const prevented: boolean[] = [];
  const watch = (event: KeyboardEvent) => {
    if (event.code === "KeyR") prevented.push(event.defaultPrevented);
  };
  window.addEventListener("keydown", watch);
  cleanups.push(() => window.removeEventListener("keydown", watch));
  addressInput()!.focus();
  calls.length = 0;
  await userEvent.keyboard(`{${MOD}>}{Shift>}R{/Shift}{/${MOD}}`);
  await expect.poll(reloadCalls).toEqual([["hardReload", runtimeTabId]]);
  await userEvent.keyboard(`{${MOD}>}r{/${MOD}}`);
  await expect.poll(reloadCalls).toEqual([
    ["hardReload", runtimeTabId],
    ["refresh", runtimeTabId],
  ]);
  expect(prevented).toEqual([true, true]);
  expect(document.activeElement).toBe(addressInput());

  calls.length = 0;
  const refresh = document.querySelector<HTMLElement>('[data-surface-subheader] [aria-label="Refresh"]')!;
  await userEvent.click(refresh, { modifiers: ["Shift"] });
  await userEvent.click(refresh);
  await expect.poll(reloadCalls).toEqual([
    ["hardReload", runtimeTabId],
    ["refresh", runtimeTabId],
  ]);
});

it("starts no guest for a kept tab until its Browser tab is shown, and hides Ask without a composer", async () => {
  // The Device tab stands in for "another tab shown"; it renders V1DeviceTab since 81e0650c (before: a Planned placeholder).
  openGoat2BrowserTab(ref, "kept-tab", "https://kept.test/");
  const store = useRightPanelStore.getState();
  store.openBrowser(ref, "kept-tab");
  store.open(ref, "device");
  await mount();
  await expect.poll(() => document.querySelector('[data-right-panel="device"]')).not.toBeNull();
  expect(webviews()).toHaveLength(0);

  useRightPanelStore.getState().activateSurface(ref, "browser:kept-tab");
  await expect.poll(() => webviews().length).toBe(1);
  expect(webviews()[0]!.getAttribute("src")).toBe("https://kept.test/");
  expect(document.querySelector("[data-browser-ask]")).toBeNull();
  expect(addressInput()?.value).toBe("https://kept.test/");

  // Another tab shown keeps the first guest hosted (offscreen), in the same fixed order.
  useRightPanelStore.getState().activateSurface(ref, viewedPanel()!.surfaces.find((surface) => surface.kind === "device")!.id);
  await expect.poll(() => document.querySelector('[data-right-panel="device"]')).not.toBeNull();
  expect(webviews()).toHaveLength(1);
  expect(webviews()[0]!.getAttribute("aria-hidden")).toBe("true");
});

it("opens an agent tab from the desktop in the background, hosts its guest at once, and closes it on request", async () => {
  const store = useRightPanelStore.getState();
  store.open(ref, "device");
  await mount();
  const activeBefore = viewedPanel()!.activeSurfaceId;
  openAgentTab("agent-1", "https://agent.test/");
  // Hosted without being shown (its guest must attach for the open to settle), the person's tab stays active.
  await expect.poll(() => webviews().length).toBe(1);
  expect(webviews()[0]!.getAttribute("src")).toBe("https://agent.test/");
  expect(webviews()[0]!.getAttribute("data-preview-tab")).toBe(goat2RuntimeTabId(ref, "agent-1"));
  expect(readGoat2ThreadBrowser(ref).tabs["agent-1"]?.url).toBe("https://agent.test/");
  expect(viewedPanel()!.activeSurfaceId).toBe(activeBefore);

  for (const listener of agentTabListeners) listener({ action: "close", threadKey, tabId: "agent-1" });
  await expect.poll(() => webviews().length).toBe(0);
  await expect.poll(() => calls.some(([name, id]) => name === "closeTab" && id === goat2RuntimeTabId(ref, "agent-1"))).toBe(true);
  expect(readGoat2ThreadBrowser(ref).tabs["agent-1"]).toBeUndefined();
});

it("keeps a placeholder selected when an agent tab opens", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  await mount();
  openAgentTab("agent-2", "https://agent.test/");
  await expect.poll(() => webviews().length).toBe(1);
  const panel = useRightPanelStore.getState().byThreadKey[threadKey]!;
  expect(panel.isOpen).toBe(true);
  expect(panel.activeSurfaceId).toBe("browser:new");
  expect(panel.surfaces.map((surface) => surface.id)).toEqual(["browser:new", "browser:agent-2"]);
});

it("keeps the panel closed and the guest fixed when the first agent tab opens", async () => {
  await mount(undefined, { waitForTabbar: false });
  openAgentTab("agent-first", "https://first.test/");
  await expect.poll(() => webviews().length).toBe(1);
  expect(useRightPanelStore.getState().byThreadKey[threadKey]!.isOpen).toBe(false);
  expect(webviews()[0]!.dataset.previewCssWidth).toBe("1280");
  expect(webviews()[0]!.dataset.previewCssHeight).toBe("800");
  expect(webviews()[0]!.style.width).toBe("1280px");
  expect(webviews()[0]!.style.height).toBe("800px");
  useRightPanelStore.getState().open(ref, "preview");
  useRightPanelStore.getState().activateSurface(ref, "browser:agent-first");
  await expect.poll(() => webviews()[0]!.getAttribute("aria-hidden")).toBeNull();
  expect(webviews()[0]!.style.width).toBe("1280px");
  expect(webviews()[0]!.style.height).toBe("800px");
  const wrapper = webviews()[0]!.closest<HTMLElement>("[data-preview-viewport]")!;
  expect(wrapper.className).toContain("overflow-hidden");
  const guest = webviews()[0]!;
  await expect.poll(() => guest.getBoundingClientRect().width).toBeLessThan(1280);
  expect(guest.getBoundingClientRect().width).toBeLessThanOrEqual(wrapper.getBoundingClientRect().width + 1);
  expect(guest.getBoundingClientRect().height).toBeLessThanOrEqual(wrapper.getBoundingClientRect().height + 1);
  const oldWidth = guest.getBoundingClientRect().width;
  const slot = document.querySelector<HTMLElement>("[data-browser-surface-slot]")!;
  slot.style.setProperty("width", "200px", "important");
  await expect.poll(() => guest.getBoundingClientRect().width).not.toBe(oldWidth);
  expect(webviews()[0]!.style.width).toBe("1280px");
  expect(webviews()[0]!.style.height).toBe("800px");
  useRightPanelStore.getState().close(ref);
  await expect.poll(() => webviews()[0]!.getAttribute("aria-hidden")).toBe("true");
  expect(webviews()[0]!.dataset.previewCssWidth).toBe("1280");
  expect(webviews()[0]!.dataset.previewCssHeight).toBe("800");
});

it("lands an agent tab with a non-goat2-local environmentId in the viewed thread panel with matching runtimeTabId and clean close", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  await mount();
  await expect.poll(addressInput).not.toBeNull();

  const uuidNodeEnv = "node-550e8400-e29b-41d4-a716-446655440000";
  const remoteThreadKey = `${uuidNodeEnv}:${THREAD}`;
  const expectedRuntimeTabId = JSON.stringify([uuidNodeEnv, THREAD, null, "agent-uuid"]);

  openAgentTab("agent-uuid", "https://remote-env.test/", remoteThreadKey);
  await expect.poll(() => webviews().length).toBe(1);
  // Registered in the local panel room without taking the placeholder focus.
  const panelState = useRightPanelStore.getState().byThreadKey[threadKey]!;
  expect(panelState.isOpen).toBe(true);
  expect(panelState.activeSurfaceId).toBe("browser:new");
  expect(panelState.surfaces.map((surface) => surface.id)).toEqual(["browser:new", "browser:agent-uuid"]);
  expect(useRightPanelStore.getState().byThreadKey[remoteThreadKey]).toBeUndefined();

  // Guest webview and preview bridge use the exact runtimeTabId derived from request.threadKey.
  expect(webviews()[0]!.getAttribute("data-preview-tab")).toBe(expectedRuntimeTabId);
  await expect.poll(() => calls.some(([name, id]) => name === "createTab" && id === expectedRuntimeTabId)).toBe(true);

  // Select the agent tab before closing it.
  useRightPanelStore.getState().activateSurface(ref, "browser:agent-uuid");
  // Clicking the tab's real x close button propagates closeTab with that exact runtimeTabId.
  const closeButton = [...document.querySelectorAll<HTMLButtonElement>('[data-right-panel-tabbar] button[aria-label^="Close "]')].at(-1);
  expect(closeButton).not.toBeNull();
  await userEvent.click(closeButton!);
  await expect.poll(() => webviews().length).toBe(0);
  await expect.poll(() => calls.some(([name, id]) => name === "closeTab" && id === expectedRuntimeTabId)).toBe(true);
  expect(readGoat2ThreadBrowser(ref).tabs["agent-uuid"]).toBeUndefined();
});

it("does not open or hijack a background (non-viewed) thread when an agent opens a tab there", async () => {
  await mount(undefined, { waitForTabbar: false });
  const bgRef = rightPanelThreadRef("p3b-background-thread");
  const bgKey = `${bgRef.environmentId}:${bgRef.threadId}`;
  cleanups.push(() => useRightPanelStore.getState().removeThread(bgRef));

  openAgentTab("bg-agent-1", "https://bg.test/", bgKey);
  await expect.poll(() => webviews().length).toBe(1);
  const bgPanel = useRightPanelStore.getState().byThreadKey[bgKey]!;
  expect(bgPanel.isOpen).toBe(false);
  expect(bgPanel.surfaces.some((surface) => surface.id === "browser:bg-agent-1")).toBe(true);
});

it("focuses the page on Take over and loaded tab switches, keeping Resume accessible", async () => {
  await page.viewport(1280, 720);
  const { startWorkspaceFocus } = await import("../lib/workspaceFocus");
  const { usePreviewCardControls } = await import("../preview-sessions/previewCardControls");
  const { reloadPersonHoldsForTests } = await import("./personHold");
  cleanups.push(startWorkspaceFocus(), reloadPersonHoldsForTests);
  const tabId = "review";
  const runtime = goat2RuntimeTabId(ref, tabId);
  function Card() {
    const controls = usePreviewCardControls({ client: null, stopped: false, threadId: THREAD, refreshDevices: () => {} });
    return <button onClick={() => controls.takeOver({ id: "card", threadId: THREAD, tabId, kind: "browser", thread: "Browser", target: "example.com", status: "working" })}>Take over</button>;
  }
  await mount(undefined, { waitForTabbar: false, card: <Card /> });
  openAgentTab(tabId, "https://example.com/");
  openAgentTab("other", "https://example.com/help/keyboard-accessibility-and-browser-tabs");
  await expect.poll(() => webviews().length).toBe(2);
  for (const guest of webviews()) guest.tabIndex = -1;
  useRightPanelStore.getState().activateSurface(ref, "browser:other");
  await expect.poll(() => addressInput()?.value).toBe("https://example.com/help/keyboard-accessibility-and-browser-tabs");
  const activePage = () => document.activeElement?.getAttribute("data-preview-tab");
  reportExample(runtime, false, true);
  await page.getByRole("button", { name: "Take over" }).click();
  await expect.element(page.getByRole("button", { name: "Resume" })).toBeVisible();
  expect(activePage()).not.toBe(runtime);
  reportExample(runtime, false);
  await expect.poll(activePage).toBe(runtime);
  await expect.element(page.getByRole("button", { name: "Resume" })).toBeVisible();
  expect(addressInput()?.getAttribute("aria-expanded")).toBe("false");
  await userEvent.click(addressInput()!);
  await expect.poll(() => addressInput()?.getAttribute("aria-expanded")).toBe("true");
  useRightPanelStore.getState().activateSurface(ref, "browser:other");
  await expect.poll(activePage).toBe(goat2RuntimeTabId(ref, "other"));
  useRightPanelStore.getState().activateSurface(ref, "browser:review");
  await expect.poll(activePage).toBe(runtime);
  await page.getByRole("button", { name: "Resume" }).click();
  expect(calls).toContainEqual(["setExplicitHumanTakeover", runtime, false, true]);
  await page.getByRole("button", { name: "Take over" }).click();
  await expect.poll(activePage).toBe(runtime);
});
