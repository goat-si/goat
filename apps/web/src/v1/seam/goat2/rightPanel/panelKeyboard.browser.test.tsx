// Part 3 #5 keyboard (lane goat2_ts_p3_right_sidebar_parity S2), in Chromium with a fake window.goat2Desktop.preview: the
// real right panel and Browser host, real key presses routed through the app's shortcut dispatcher as App.tsx routes them.
// GOAT 1 @ 916b5ccc1b2: Cmd+Shift+T reopens the last closed tab, a Browser tab at its page (ReopenClosedViewShortcut.tsx,
// reopenClosedView.ts, preview/closePreviewSession.ts:44), showing that tab's thread; Cmd+Shift+J opens and closes the
// Browser tab (shortcuts/chatRouteCommands.ts:118, chat/useRightPanelActions.ts:186-199). An agent closing its own tab
// leaves nothing to reopen (v1 remembers only a person's close).
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";

type Listener = (tabId: string, state: unknown) => void;
const listeners = new Set<Listener>();
type AgentTabListener = (request: { action: "open"; threadKey: string; tabId: string; url: string } | { action: "close"; threadKey: string; tabId: string }) => void;
const agentTabListeners = new Set<AgentTabListener>();
const noop = async () => undefined;
const fakePreview = Object.freeze({
  setForwardedShortcuts: noop, createTab: noop, closeTab: noop, registerWebview: noop, navigate: noop, goBack: noop, goForward: noop,
  refresh: noop, stopLoading: noop, zoomIn: noop, zoomOut: noop, resetZoom: noop, setZoomFactor: noop, hardReload: noop,
  setAudioMuted: noop, openDevTools: noop,
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: Listener) => { listeners.add(listener); return () => listeners.delete(listener); },
  onOpenLink: () => () => undefined,
  recording: { onInput: () => () => undefined, onPrivate: () => () => undefined },
  onAgentTab: (listener: AgentTabListener) => { agentTabListeners.add(listener); return () => agentTabListeners.delete(listener); },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

const { useRightPanelStore, selectThreadRightPanelState } = await import("../../../rightPanelStore");
const { useClosedViewStore } = await import("../../../closedViewStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("./V1ThreadRightPanel");
const { Goat2BrowserHost } = await import("../browser/Goat2BrowserHost");
const { openGoat2BrowserTab } = await import("../../previewStateStore");
const { dispatchDailyShortcut, liveDailyShortcutLookup } = await import("../../../../ui-state/v1ShortcutsDispatch");
const { DEFAULT_UI } = await import("../../../../ui-state/uiState");
const { scopedThreadKey } = await import("@goat/client-runtime/environment");

const THREAD = "p3rs-keys-a";
const OTHER = "p3rs-keys-b";
const ref = rightPanelThreadRef(THREAD);
const otherRef = rightPanelThreadRef(OTHER);
const card = (id: string) => ({ id, archivedAt: null, effectiveCwd: "/tmp/p3rs", workspace: null, engine: { cwd: "/tmp/p3rs" } }) as never;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  useRightPanelStore.getState().removeThread(otherRef);
  useClosedViewStore.setState({ entries: [] });
});

/** Mounts the panel of `shownThread` and the app's keydown -> dispatchDailyShortcut route; returns the setUi spy. */
async function mount(shownThread: string) {
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  const setUi = vi.fn();
  const onKey = (event: KeyboardEvent) =>
    dispatchDailyShortcut(event, {
      state: { ui: { ...DEFAULT_UI, mode: "threads", threadId: shownThread }, rows: [], main: null, bot: null, cards: { [THREAD]: card(THREAD), [OTHER]: card(OTHER) }, projects: [] },
      client: { command: vi.fn() } as never,
      setUi,
      toggleSidebar: vi.fn(),
      lookup: liveDailyShortcutLookup,
      platform: "MacIntel",
      confirmDialogActive: false,
    });
  window.addEventListener("keydown", onKey);
  cleanups.push(() => {
    window.removeEventListener("keydown", onKey);
    root.unmount();
    row.remove();
  });
  root.render(
    <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
      <Goat2BrowserHost />
      <V1ThreadRightPanel threadId={shownThread} cwd="/tmp/p3rs" container={row} />
    </V1Boundary>,
  );
  return setUi;
}

const tabs = () => [...document.querySelectorAll<HTMLElement>('[data-right-panel-tabbar] [role="tab"]')];
const webviewSrcs = () => [...document.querySelectorAll<HTMLElement>("webview")].map((webview) => webview.getAttribute("src"));
const panel = (threadRef: typeof ref) => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);

it("Cmd+Shift+T brings back a Browser tab a person closed, at the page it showed", async () => {
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  await mount(THREAD);
  await expect.poll(() => webviewSrcs()).toEqual(["https://example.com/"]);

  // A person closes it with the tab's x: tab and page go.
  await userEvent.click(tabs()[0]!.querySelector<HTMLElement>('button[aria-label^="Close"]')!);
  await expect.poll(() => tabs().length).toBe(0);
  await expect.poll(() => webviewSrcs()).toEqual([]);

  await userEvent.keyboard("{Meta>}{Shift>}t{/Shift}{/Meta}");
  await expect.poll(() => tabs().length).toBe(1);
  await expect.poll(() => webviewSrcs()).toEqual(["https://example.com/"]);
  expect(panel(ref).isOpen).toBe(true);
});

it("Cmd+Shift+T reopens a closed tab of another thread and shows that thread", async () => {
  useRightPanelStore.getState().open(ref, "files");
  useRightPanelStore.getState().closeSurface(ref, "files");
  const setUi = await mount(OTHER);

  await userEvent.keyboard("{Meta>}{Shift>}t{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).surfaces.map((surface) => surface.id)).toEqual(["files"]);
  expect(panel(ref).isOpen).toBe(true);
  expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: THREAD, nativeAgent: null });
});

it("a tab the agent closed itself is not offered back", async () => {
  await mount(THREAD);
  await expect.poll(() => agentTabListeners.size).toBeGreaterThan(0);
  for (const listener of agentTabListeners) listener({ action: "open", threadKey: scopedThreadKey(ref), tabId: "agent-tab", url: "https://agent.example/" });
  await expect.poll(() => panel(ref).surfaces.some((surface) => surface.id === "browser:agent-tab")).toBe(true);
  for (const listener of agentTabListeners) listener({ action: "close", threadKey: scopedThreadKey(ref), tabId: "agent-tab" });
  await expect.poll(() => panel(ref).surfaces.length).toBe(0);
  expect(useClosedViewStore.getState().entries).toEqual([]);
});

it("Cmd+Shift+J opens the Browser tab, closes the panel showing it, and opens the same tab again", async () => {
  await mount(THREAD);
  expect(panel(ref).isOpen).toBe(false);

  await userEvent.keyboard("{Meta>}{Shift>}j{/Shift}{/Meta}");
  await expect.poll(() => document.querySelector("[data-preview-url-input]")).not.toBeNull();
  expect(tabs().map((tab) => tab.getAttribute("aria-label"))).toEqual(["Browser"]);
  const first = panel(ref).activeSurfaceId;

  await userEvent.keyboard("{Meta>}{Shift>}j{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).isOpen).toBe(false);
  await expect.poll(() => document.querySelector("[data-preview-url-input]")).toBeNull();

  await userEvent.keyboard("{Meta>}{Shift>}j{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).isOpen).toBe(true);
  expect(panel(ref).activeSurfaceId).toBe(first);
  expect(panel(ref).surfaces.filter((surface) => surface.kind === "preview")).toHaveLength(1);
});
