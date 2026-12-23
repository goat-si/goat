// The tab source AutomationPorts reads, on real Chrome targets, for tests of the Desktop browser path without Electron.
// The page reads are the ones Manager.ts makes; its Electron-only parts (guests, input, popups) are left out.
import type { DesktopPreviewTabState } from "../../preview/previewContracts.ts";
import { createAutomationDomHelpers, type LiveSession } from "../../preview/automation/AutomationDomHelpers.ts";
import { createInPageRunner } from "../../preview/automation/AutomationPageWitness.ts";
import { runtimeTabIdFor, type AgentTabRenderer, type AutomationTabSource } from "../../preview/automation/AutomationPortsContract.ts";
import { SNAPSHOT_STYLES, type AxNode, type DomSnapshot, type FrameTreeNode } from "../../preview/automation/ObservationDraftBuilder.ts";
import type { ChromePage, TestChrome } from "./chromeBrowser.ts";

export function createChromeTabSource(chrome: TestChrome) {
  const pages = new Map<string, ChromePage>();
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let guests = 0;
  const publish = (id: string, patch: Partial<DesktopPreviewTabState>) => {
    const state = {
      tabId: id, webContentsId: null, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false, zoomFactor: 1,
      pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false, controller: "none", capturing: false,
      unresponsive: false, downloading: false, slowLoading: false, updatedAt: new Date().toISOString(), ...states.get(id), ...patch,
    } as DesktopPreviewTabState;
    states.set(id, state);
    for (const listener of [...listeners]) listener(id, state);
  };
  const sessionFor = async (id: string): Promise<LiveSession | null> => {
    const page = pages.get(id);
    return page ? { isDestroyed: () => false, isDevToolsOpened: () => false, send: (method, params) => page.send(method, params ?? {}) } : null;
  };
  /** Opens a page in a tab, as the renderer does for the agent or for a person. */
  const show = async (id: string, url: string): Promise<void> => {
    const page = await chrome.newPage();
    pages.set(id, page);
    let title = "";
    page.onEvent((method, params) => {
      const p = params as { frame?: { parentId?: string; url?: string }; name?: string };
      if (method === "Page.frameNavigated" && !p.frame?.parentId) {
        title = "";
        publish(id, { navStatus: { kind: "Loading", url: p.frame?.url ?? url, title } });
      } else if (method === "Page.loadEventFired") {
        void page.send("Runtime.evaluate", { expression: "document.title", returnByValue: true }).then((read) => {
          title = String((read as { result?: { value?: unknown } }).result?.value ?? "");
          const at = states.get(id)?.navStatus;
          publish(id, { navStatus: { kind: "Success", url: at && at.kind !== "Idle" ? at.url : url, title } });
        });
      }
    });
    await page.send("Page.enable");
    guests += 1;
    publish(id, { webContentsId: guests, navStatus: { kind: "Loading", url, title } });
    await page.send("Network.enable");
    await page.send("Page.navigate", { url });
  };
  const hide = (id: string): void => {
    const last = states.get(id);
    states.delete(id);
    pages.get(id)?.close();
    pages.delete(id);
    if (last) for (const listener of [...listeners]) listener(id, last);
  };
  const idOf = (request: { readonly threadKey: string; readonly tabId: string }) => runtimeTabIdFor(request.threadKey, request.tabId) as string;
  const renderer: AgentTabRenderer = {
    open: (request) => void show(idOf(request), request.url),
    close: (request) => hide(idOf(request)),
  };
  const tabs = {
    ...createAutomationDomHelpers(sessionFor),
    runInPage: createInPageRunner(sessionFor).runInPage,
    state: (id: string) => states.get(id) ?? null,
    subscribe: (listener: (id: string, state: DesktopPreviewTabState) => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    cdp: async (id: string) => {
      const page = pages.get(id);
      return page ? { send: (method: string, params: Record<string, unknown>) => page.send(method, params), onEvent: page.onEvent, onDetach: () => () => undefined, devtoolsOpen: () => false } : null;
    },
    readCookies: async () => [],
    observeSources: async (id: string) => {
      const page = pages.get(id);
      if (!page) return null;
      const [snapshot, ax, frames, metrics] = await Promise.all([
        page.send("DOMSnapshot.captureSnapshot", { computedStyles: [...SNAPSHOT_STYLES], includePaintOrder: true, includeDOMRects: true }),
        page.send("Accessibility.getFullAXTree"),
        page.send("Page.getFrameTree"),
        page.send("Page.getLayoutMetrics"),
      ]);
      const view = (metrics as { cssLayoutViewport: { clientWidth: number; clientHeight: number } }).cssLayoutViewport;
      const frameTree = (frames as { frameTree: FrameTreeNode }).frameTree;
      return {
        snapshot: snapshot as DomSnapshot,
        ax: (ax as { nodes: AxNode[] }).nodes.map((node) => ({ ...node, frameId: frameTree.frame.id })),
        frameTree, title: "", cookies: [], cookiesComplete: true,
        viewport: { width: view.clientWidth, height: view.clientHeight },
      };
    },
  } as unknown as AutomationTabSource;
  return { tabs, renderer, show, hide, publish, close: () => { for (const id of [...pages.keys()]) hide(id); } };
}
