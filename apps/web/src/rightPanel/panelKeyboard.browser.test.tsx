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
const menu = { items: [] as Array<{ id: string; label: string }>, action: null as string | null };
vi.mock("../localApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../localApi")>();
  return { ...actual, readLocalApi: () => ({ ...actual.readLocalApi(), contextMenu: { show: async (items: typeof menu.items) => { menu.items = items; return menu.action; } } }) };
});
const noop = async () => undefined;
let onMute: (muted: boolean) => void = () => undefined;
type Forwarded = ReadonlyArray<{ command: string; shortcut: { key: string; modKey: boolean; shiftKey: boolean; altKey: boolean } }>;
const forwarded = { last: [] as Forwarded };
const menuListeners = new Set<(action: string) => void>();
const fakePreview = Object.freeze({
  setForwardedShortcuts: async (shortcuts: Forwarded) => { forwarded.last = shortcuts; }, createTab: noop, closeTab: noop, registerWebview: noop, navigate: noop, goBack: noop, goForward: noop,
  refresh: noop, stopLoading: noop, zoomIn: noop, zoomOut: noop, resetZoom: noop, setZoomFactor: noop, hardReload: noop,
  setAudioMuted: async (_id: string, muted: boolean) => onMute(muted), openDevTools: noop,
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: Listener) => { listeners.add(listener); return () => listeners.delete(listener); },
  onOpenLink: () => () => undefined,
  recording: { onInput: () => () => undefined, onPrivate: () => () => undefined },
  onAgentTab: (listener: AgentTabListener) => { agentTabListeners.add(listener); return () => agentTabListeners.delete(listener); },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({
  platform: "darwin",
  preview: fakePreview,
  onMenuAction: (listener: (action: string) => void) => { menuListeners.add(listener); return () => menuListeners.delete(listener); },
});
/** The desktop forwarding a chord pressed in a focused web page (apps/desktop/src/preview/Input.ts -> menu action). */
const pressInPage = (command: string) => { for (const listener of menuListeners) listener(command); };

const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore");
const { useClosedViewStore } = await import("../closedViewStore");
const { V1Boundary } = await import("../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("./V1ThreadRightPanel");
const { Goat2BrowserHost } = await import("../browser/Goat2BrowserHost");
const { openGoat2BrowserTab, applyPreviewDesktopState } = await import("../previewStateStore");
const { dispatchDailyShortcut, dispatchForwardedCommand, liveDailyShortcutLookup } = await import("../ui-state/v1ShortcutsDispatch");
const { startWorkspaceFocus, workspaceAreaProps } = await import("../lib/workspaceFocus");
const { upsertLocalKeybindingRule, __resetKeybindingsForTests } = await import("../keybindingsStore");
const { DEFAULT_UI } = await import("../ui-state/uiState");
const { scopedThreadKey } = await import("~/runtime-overrides/client-runtime/environment/index.ts");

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
  __resetKeybindingsForTests();
});

/** Mounts the panel of `shownThread` and the app's keydown -> dispatchDailyShortcut route; returns the setUi spy. */
async function mount(shownThread: string) {
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  const stopFocus = startWorkspaceFocus();
  const setUi = vi.fn();
  const deps = () => ({
    state: { ui: { ...DEFAULT_UI, mode: "threads" as const, threadId: shownThread }, rows: [], main: null, bot: null, cards: { [THREAD]: card(THREAD), [OTHER]: card(OTHER) }, projects: [] },
    client: { command: vi.fn() } as never,
    setUi,
    toggleSidebar: vi.fn(),
    lookup: liveDailyShortcutLookup,
    platform: "MacIntel",
    confirmDialogActive: false,
  });
  const onKey = (event: KeyboardEvent) => dispatchDailyShortcut(event, deps());
  window.addEventListener("keydown", onKey);
  // As App.tsx routes forwarded chords.
  const unsubscribeForwarded = window.goat2Desktop!.onMenuAction!((command) => dispatchForwardedCommand(command, deps()));
  cleanups.push(() => {
    window.removeEventListener("keydown", onKey);
    unsubscribeForwarded();
    stopFocus();
    root.unmount();
    row.remove();
  });
  root.render(
    <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
      <div {...workspaceAreaProps("conversation", 1, "Conversation")}><button>Conversation control</button></div>
      <div {...workspaceAreaProps("composer", 2, "Composer")}><button>Composer control</button></div>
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
  await userEvent.click(tabs()[0]!.closest<HTMLElement>("[data-right-panel-tab]")!.querySelector<HTMLElement>('button[aria-label^="Close"]')!);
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

const forwardedChords = () =>
  forwarded.last.map(({ command, shortcut }) => command + "=" + (shortcut.modKey ? "mod+" : "") + (shortcut.altKey ? "alt+" : "") + (shortcut.shiftKey ? "shift+" : "") + shortcut.key);

it("Cmd+W and Cmd+Shift+T work while the web page itself has focus (GOAT 1 forwards them out of the page)", async () => {
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  await mount(THREAD);
  await expect.poll(() => webviewSrcs()).toEqual(["https://example.com/"]);

  // The desktop is asked to hand back v1's layout chords from a focused page; Cmd+Shift+T only once something can come back.
  await expect.poll(forwardedChords).toEqual(expect.arrayContaining(["rightPanel.close=mod+w", "rightPanel.toggle=mod+alt+b", "rightPanel.new=mod+t", "sidebar.toggle=mod+b"]));
  expect(forwardedChords().some((chord) => chord.startsWith("view.reopenClosed="))).toBe(false);

  pressInPage("rightPanel.close");
  await expect.poll(() => tabs().length).toBe(0);
  await expect.poll(forwardedChords).toContain("view.reopenClosed=mod+shift+t");

  pressInPage("view.reopenClosed");
  await expect.poll(() => tabs().length).toBe(1);
  await expect.poll(() => webviewSrcs()).toEqual(["https://example.com/"]);
});

it("after closing every tab, Cmd+Shift+T first brings back the tab that was showing", async () => {
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  // The Agents tab is showing (its page is the thread's own; none is passed here). "Close all" is the store action the
  // tab menu runs (RightPanelTabs.tsx "close-all" -> onCloseAllSurfaces).
  useRightPanelStore.getState().openAgents(ref);
  await mount(THREAD);
  expect(panel(ref).activeSurfaceId).toBe("agents");
  await expect.poll(() => agentTabListeners.size).toBeGreaterThan(0);

  useRightPanelStore.getState().closeAllSurfaces(ref);
  await expect.poll(() => panel(ref).surfaces.length).toBe(0);

  await userEvent.keyboard("{Meta>}{Shift>}t{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).surfaces.map((surface) => surface.id)).toEqual(["agents"]);
  await userEvent.keyboard("{Meta>}{Shift>}t{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).surfaces.map((surface) => surface.kind)).toEqual(["agents", "preview"]);
});

it("a chord forwarded from the page does not act behind an open dialog (same guard as a key pressed in the app)", async () => {
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  await mount(THREAD);
  await expect.poll(() => tabs().length).toBe(1);

  const dialog = document.createElement("div");
  dialog.setAttribute("role", "dialog");
  dialog.textContent = "Rename thread";
  document.body.append(dialog);
  cleanups.push(() => dialog.remove());
  pressInPage("rightPanel.close");
  pressInPage("sidebar.toggleActivity");
  await new Promise((resolve) => setTimeout(resolve, 100));
  expect(tabs().length).toBe(1);

  dialog.remove();
  pressInPage("rightPanel.close");
  await expect.poll(() => tabs().length).toBe(0);
});

it("forwards workspace focus and maximizes the open panel", async () => {
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  await mount(THREAD);
  await expect.poll(forwardedChords).toEqual(expect.arrayContaining(["workspace.focusNext=f6", "workspace.focusPrevious=shift+f6"]));
  await expect.poll(() => document.querySelector('[data-workspace-area="panel"]') !== null).toBe(true);
  // At this width the panel opens as a modal sheet, which moves focus into itself a moment after it mounts and makes the
  // conversation and composer inert. Until then focus is on the body, and F6 from the page rightly goes to the only area
  // left, the panel (CI run 47669486151 took "before" then: body, and F6 focused the address bar). Measure from the
  // settled state: the sheet holds focus, and F6 from its page keeps it there.
  const focusedArea = () => {
    const active = document.activeElement;
    return active?.closest('[data-slot="sheet-popup"]') ? active.closest("[data-workspace-area]")?.getAttribute("data-workspace-area") : "outside the sheet";
  };
  await expect.poll(focusedArea).toBe("panel");
  const before = document.activeElement;
  pressInPage("workspace.focusNext");
  expect(document.activeElement).toBe(before);
  pressInPage("rightPanel.toggleMaximized");
  await expect.poll(() => panel(ref).maximized).toBe(true);
  await expect.poll(() => !!document.querySelector('[aria-label="Restore panel size"]')).toBe(true);
  await expect.poll(() => document.activeElement?.closest("[data-workspace-area]")?.getAttribute("data-workspace-area")).toBe("panel");
  pressInPage("workspace.focusNext");
  await expect.poll(() => document.activeElement?.getAttribute("data-workspace-area")).toBe("conversation");
  await userEvent.keyboard("{F6}");
  expect(document.activeElement?.textContent).toBe("Composer control");
  await userEvent.keyboard("{Shift>}{F6}{/Shift}");
  expect(document.activeElement?.getAttribute("data-workspace-area")).toBe("conversation");
  pressInPage("workspace.focusPrevious");
  await expect.poll(() => document.activeElement?.textContent).toBe("Composer control");
  pressInPage("rightPanel.toggleMaximized");
  await expect.poll(() => Boolean(panel(ref).maximized)).toBe(false);
  await expect.poll(() => !!document.querySelector('[aria-label="Maximize panel"]')).toBe(true);
});

it("runs a custom maximize binding and forwards it to the page", async () => {
  expect(upsertLocalKeybindingRule({ command: "rightPanel.toggleMaximized", key: "mod+shift+y" }).ok).toBe(true);
  openGoat2BrowserTab(ref, "tab-1", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "tab-1");
  await mount(THREAD);
  await expect.poll(forwardedChords).toContain("rightPanel.toggleMaximized=mod+shift+y");
  await userEvent.keyboard("{Meta>}{Shift>}y{/Shift}{/Meta}");
  await expect.poll(() => panel(ref).maximized).toBe(true);
});

it("forwards the next waiting pane shortcut and the user's Inbox shortcut from the browser", async () => {
  expect(upsertLocalKeybindingRule({ command: "inbox.open", key: "mod+alt+i" }).ok).toBe(true);
  openGoat2BrowserTab(ref, "inbox-shortcut-tab", "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, "inbox-shortcut-tab");
  useRightPanelStore.getState().setMaximized(ref, true);
  const setUi = await mount(THREAD);
  await expect.poll(forwardedChords).toEqual(expect.arrayContaining([
    "workspace.nextNeedsAnswer=mod+shift+u", "inbox.open=mod+alt+i",
  ]));
  pressInPage("inbox.open");
  expect(setUi).toHaveBeenCalledWith({ mode: "inbox" });
});


it("a focused playing browser tab can be muted and unmuted with M", async () => {
  openGoat2BrowserTab(ref, "audio-tab", "https://example.com/");
  const overlay = {
    hasWebContents: true, navStatus: { _tag: "Success" as const, url: "https://example.com/", title: "Audio" },
    canGoBack: false, canGoForward: false, loading: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system" as const, audioMuted: false, audible: true, controller: "none" as const, favicon: null,
  };
  applyPreviewDesktopState(ref, "audio-tab", overlay as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
  onMute = (muted) => applyPreviewDesktopState(ref, "audio-tab", { ...overlay, audioMuted: muted } as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
  useRightPanelStore.getState().openBrowser(ref, "audio-tab");
  await mount(THREAD);
  await expect.poll(() => tabs().length).toBe(1);
  const tab = tabs()[0]!;
  expect(tab.getAttribute("aria-keyshortcuts")).toContain("M");
  tab.focus();
  await userEvent.keyboard("m");
  await expect.poll(() => tab.getAttribute("aria-description")).toContain("Muted");
  await userEvent.keyboard("m");
  await expect.poll(() => tab.getAttribute("aria-description")).toContain("Playing audio");
});


it("a silent browser tab can be pre-muted by keyboard and its context menu", async () => {
  openGoat2BrowserTab(ref, "menu-audio", "https://example.com/");
  const overlay = {
    hasWebContents: true, navStatus: { _tag: "Success" as const, url: "https://example.com/", title: "Audio" },
    canGoBack: false, canGoForward: false, loading: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system" as const, audioMuted: false, audible: false, controller: "none" as const, favicon: null,
  };
  applyPreviewDesktopState(ref, "menu-audio", overlay as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
  onMute = (muted) => applyPreviewDesktopState(ref, "menu-audio", { ...overlay, audioMuted: muted } as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
  useRightPanelStore.getState().openBrowser(ref, "menu-audio");
  await mount(THREAD);
  await expect.poll(() => tabs().length).toBe(1);
  const tab = tabs()[0]!;
  menu.action = null;
  await userEvent.click(tab, { button: "right" });
  expect(menu.items.find((item) => item.id === "toggle-mute")?.label).toBe("Mute tab");
  expect(tab.getAttribute("aria-keyshortcuts")).toContain("M");
  tab.focus();
  await userEvent.keyboard("m");
  await expect.poll(() => tab.getAttribute("aria-description")).toContain("Muted");
  menu.action = "toggle-mute";
  await userEvent.click(tab, { button: "right" });
  expect(menu.items.find((item) => item.id === "toggle-mute")?.label).toBe("Unmute tab");
  await expect.poll(() => tab.getAttribute("aria-description")).toBeNull();
  await userEvent.click(tab, { button: "right" });
  expect(menu.items.find((item) => item.id === "toggle-mute")?.label).toBe("Mute tab");
  await expect.poll(() => tab.getAttribute("aria-description")).toContain("Muted");
});

it("repeated M keydown does not toggle the tab a second time", async () => {
  openGoat2BrowserTab(ref, "repeat-audio", "https://example.com/");
  const overlay = {
    hasWebContents: true, navStatus: { _tag: "Success" as const, url: "https://example.com/", title: "Audio" },
    canGoBack: false, canGoForward: false, loading: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system" as const, audioMuted: false, audible: true, controller: "none" as const, favicon: null,
  };
  applyPreviewDesktopState(ref, "repeat-audio", overlay as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
  let calls = 0;
  onMute = (muted) => { calls++; applyPreviewDesktopState(ref, "repeat-audio", { ...overlay, audioMuted: muted } as unknown as Parameters<typeof applyPreviewDesktopState>[2]); };
  useRightPanelStore.getState().openBrowser(ref, "repeat-audio");
  await mount(THREAD);
  await expect.poll(() => tabs().length).toBe(1);
  const tab = tabs()[0]!;
  tab.focus();
  await userEvent.keyboard("m");
  await expect.poll(() => tab.getAttribute("aria-description")).toContain("Muted");
  tab.dispatchEvent(new KeyboardEvent("keydown", { key: "m", repeat: true, bubbles: true, cancelable: true }));
  expect(calls).toBe(1);
  expect(tab.getAttribute("aria-description")).toContain("Muted");
});
