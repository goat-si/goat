// P3-B slice 1 on the lifted v1 address row and webview hosting, in Chromium with a fake window.goat2Desktop.preview
// (the shared contract with apps/desktop): a Browser tab shows Back / Forward / Refresh and the address field with Ask as
// the row's last control, the first submit turns "browser:new" into a real tab whose <webview> appears only once the
// tab is shown, a later submit calls navigate, desktop state feeds the row, and closing the tab releases its guest.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";

type Listener = (tabId: string, state: unknown) => void;
const listeners = new Set<Listener>();
type AgentTabListener = (request: { action: "open"; threadKey: string; tabId: string; url: string } | { action: "close"; threadKey: string; tabId: string }) => void;
const agentTabListeners = new Set<AgentTabListener>();
const calls: Array<[string, ...unknown[]]> = [];
const record =
  (name: string) =>
  async (...args: unknown[]) => {
    calls.push([name, ...args]);
  };
const fakePreview = Object.freeze({
  setForwardedShortcuts: record("setForwardedShortcuts"),
  createTab: record("createTab"),
  closeTab: record("closeTab"),
  registerWebview: record("registerWebview"),
  navigate: record("navigate"),
  goBack: record("goBack"),
  goForward: record("goForward"),
  refresh: record("refresh"),
  stopLoading: record("stopLoading"),
  zoomIn: record("zoomIn"),
  zoomOut: record("zoomOut"),
  resetZoom: record("resetZoom"),
  setZoomFactor: record("setZoomFactor"),
  hardReload: record("hardReload"),
  setAudioMuted: record("setAudioMuted"),
  openDevTools: record("openDevTools"),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: Listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  onOpenLink: () => () => undefined,
  onAgentTab: (listener: AgentTabListener) => {
    agentTabListeners.add(listener);
    return () => agentTabListeners.delete(listener);
  },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

// Loaded after the fake bridge exists: the bridge seam reads window.goat2Desktop.preview once, as v1 reads desktopBridge.
const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { openGoat2BrowserTab, readGoat2ThreadBrowser } = await import("../../previewStateStore");

const THREAD = "p3b-browser-tab";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  calls.length = 0;
});

async function mount(onAsk?: (page: { url: string; title: string }) => void) {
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
      <Goat2BrowserHost />
      <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/p3b" container={row} onAsk={onAsk} />
    </V1Boundary>,
  );
  await expect.poll(() => document.querySelector("[data-right-panel-tabbar]")).not.toBeNull();
  return row;
}

const addressInput = () => document.querySelector<HTMLInputElement>("[data-preview-url-input]");
const webviews = () => [...document.querySelectorAll<HTMLElement>("webview")];
const activeBrowserTabId = () => {
  const id = useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey).find((key) => key.includes(THREAD))!]?.activeSurfaceId;
  return id?.startsWith("browser:") ? id.slice("browser:".length) : null;
};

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

  await userEvent.fill(addressInput()!, "example.com");
  await userEvent.keyboard("{Enter}");
  await expect.poll(activeBrowserTabId).not.toBeNull();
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
  for (const listener of listeners)
    listener(runtimeTabId, {
      tabId: runtimeTabId,
      webContentsId: 7,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example Domain" },
      canGoBack: true,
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
  await expect.poll(() => document.querySelector<HTMLButtonElement>('[aria-label="Back"]')?.disabled).toBe(false);
  await expect.poll(() => document.querySelector('[role="tab"]')?.textContent).toContain("Example Domain");
  await userEvent.click(document.querySelector<HTMLElement>('[aria-label="Back"]')!);
  await expect.poll(() => calls.some(([name, id]) => name === "goBack" && id === runtimeTabId)).toBe(true);
  await userEvent.click(document.querySelector<HTMLElement>("[data-browser-ask]")!);
  expect(onAsk).toHaveBeenCalledWith({ url: "https://example.com/", title: "Example Domain" });

  await userEvent.fill(addressInput()!, "https://example.org/path");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => calls.find(([name]) => name === "navigate")).toEqual(["navigate", runtimeTabId, "https://example.org/path"]);
  expect(webviews()).toHaveLength(1);

  // Closing the tab unhosts its guest and releases the desktop tab.
  useRightPanelStore.getState().closeSurface(ref, `browser:${tabId}`);
  await expect.poll(() => webviews().length).toBe(0);
  await expect.poll(() => calls.some(([name, id]) => name === "closeTab" && id === runtimeTabId)).toBe(true);
  expect(readGoat2ThreadBrowser(ref).tabs[tabId]).toBeUndefined();
});

it("starts no guest for a kept tab until its Browser tab is shown, and hides Ask without a composer", async () => {
  openGoat2BrowserTab(ref, "kept-tab", "https://kept.test/");
  const store = useRightPanelStore.getState();
  store.openBrowser(ref, "kept-tab");
  store.open(ref, "device");
  await mount();
  await expect.poll(() => document.querySelector("[data-planned-surface]")).not.toBeNull();
  expect(webviews()).toHaveLength(0);

  useRightPanelStore.getState().activateSurface(ref, "browser:kept-tab");
  await expect.poll(() => webviews().length).toBe(1);
  expect(webviews()[0]!.getAttribute("src")).toBe("https://kept.test/");
  expect(document.querySelector("[data-browser-ask]")).toBeNull();
  expect(addressInput()?.value).toBe("https://kept.test/");

  // Another tab shown keeps the first guest hosted (offscreen), in the same fixed order.
  useRightPanelStore.getState().activateSurface(ref, useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey).find((key) => key.includes(THREAD))!]!.surfaces.find((surface) => surface.kind === "device")!.id);
  await expect.poll(() => document.querySelector("[data-planned-surface]")).not.toBeNull();
  expect(webviews()).toHaveLength(1);
  expect(webviews()[0]!.getAttribute("aria-hidden")).toBe("true");
});

it("opens an agent tab from the desktop in the background, hosts its guest at once, and closes it on request", async () => {
  const store = useRightPanelStore.getState();
  store.open(ref, "device");
  await mount();
  const threadKey = `${ref.environmentId}:${ref.threadId}`;
  const activeBefore = useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey).find((key) => key.includes(THREAD))!]!.activeSurfaceId;
  for (const listener of agentTabListeners) listener({ action: "open", threadKey, tabId: "agent-1", url: "https://agent.test/" });
  // Hosted without being shown (its guest must attach for the open to settle), the person's tab stays active.
  await expect.poll(() => webviews().length).toBe(1);
  expect(webviews()[0]!.getAttribute("src")).toBe("https://agent.test/");
  expect(webviews()[0]!.getAttribute("data-preview-tab")).toBe(goat2RuntimeTabId(ref, "agent-1"));
  expect(readGoat2ThreadBrowser(ref).tabs["agent-1"]?.url).toBe("https://agent.test/");
  expect(useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey).find((key) => key.includes(THREAD))!]!.activeSurfaceId).toBe(activeBefore);

  for (const listener of agentTabListeners) listener({ action: "close", threadKey, tabId: "agent-1" });
  await expect.poll(() => webviews().length).toBe(0);
  await expect.poll(() => calls.some(([name, id]) => name === "closeTab" && id === goat2RuntimeTabId(ref, "agent-1"))).toBe(true);
  expect(readGoat2ThreadBrowser(ref).tabs["agent-1"]).toBeUndefined();
});

it("an agent open keeps the person's new-tab placeholder active and a closed panel closed (review P1/P2 on ba281b4)", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  await mount();
  await expect.poll(addressInput).not.toBeNull();
  const threadKey = `${ref.environmentId}:${ref.threadId}`;
  const panel = () => useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey).find((key) => key.includes(THREAD))!]!;
  for (const listener of agentTabListeners) listener({ action: "open", threadKey, tabId: "agent-2", url: "https://agent.test/" });
  await expect.poll(() => webviews().length).toBe(1);
  expect(panel().activeSurfaceId).toBe("browser:new");
  expect(panel().surfaces.map((surface) => surface.id)).toEqual(["browser:new", "browser:agent-2"]);

  useRightPanelStore.getState().close(ref);
  expect(panel().isOpen).toBe(false);
  for (const listener of agentTabListeners) listener({ action: "open", threadKey, tabId: "agent-3", url: "https://agent3.test/" });
  expect(panel().isOpen).toBe(false);
  expect(panel().surfaces.some((surface) => surface.id === "browser:agent-3")).toBe(true);
});

it("full view: with the sidebar collapsed the tab row starts after the title bar inset, as v1 (owner report 2026-12-01)", async () => {
  openGoat2BrowserTab(ref, "full-view", "https://example.com/");
  const store = useRightPanelStore.getState();
  store.openBrowser(ref, "full-view");
  store.setMaximized(ref, true);
  await mount();
  const tabbar = () => document.querySelector<HTMLElement>("[data-right-panel-tabbar]")!;
  // What ThreadMode sets on an element inside the v1 boundary, around the panel (v1 CSS is scoped under [data-v1]).
  const holder = document.querySelector<HTMLElement>("[data-preview-panel-maximized]")!;
  holder.setAttribute("data-sidebar-state", "collapsed");
  holder.style.setProperty("--workspace-titlebar-content-left", "180px");
  await expect.poll(() => getComputedStyle(tabbar()).paddingLeft).toBe("180px");
  // Sidebar open: ThreadMode sets the inset to 0 (the sidebar column holds the title bar controls), so no inset remains.
  holder.setAttribute("data-sidebar-state", "expanded");
  holder.style.setProperty("--workspace-titlebar-content-left", "0px");
  await expect.poll(() => parseFloat(getComputedStyle(tabbar()).paddingLeft)).toBeLessThanOrEqual(8);
});
