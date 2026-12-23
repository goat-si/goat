// Shared fake tab source, renderer and fixtures for the automation port tests (AutomationPorts.test.ts,
// AutomationPortsObserve.test.ts).
import type { DesktopPreviewTabState } from "../../previewContracts.ts";
import type { ManagedPopupTabRecord } from "../../PopupLifecycle.ts";
import { DispatchExpiredError, type AgentTabRef } from "../AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../AutomationPorts.ts";

export const THREAD = "env1:thread1";
export const OTHER = "env1:thread2";
/** Minimal ready fake CDP session for non-CDP tests whose openAgentTab verifies DOM.getDocument({ depth: 0 }). */
export const readyCdpStub = () => ({
  devtoolsOpen: () => false,
  onEvent: () => () => undefined,
  onDetach: () => () => undefined,
  send: async (method: string) => (method === "DOM.getDocument" ? { root: { nodeId: 1 } } : {}),
});
export const state = (tabId: string, over: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState =>
  ({
    tabId,
    webContentsId: null,
    navStatus: { kind: "Idle" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "",
    ...over,
  }) as DesktopPreviewTabState;

/**
 * now: the ports' clock; partition: what guestPartition answers (left out: this build cannot tell); onOpen: runs inside the
 * renderer's open, after it recorded the request (a test that creates or attaches the tab there leaves no gap a timer
 * could fall into).
 */
export function harness(
  openWaitMs = 1000,
  openCommitWaitMs = 5_000,
  opts: {
    readonly now?: () => number;
    readonly partition?: string | null | ((id: string) => string | null);
    /** Managed popups of any tab, read on every call. */
    readonly popups?: () => ReadonlyArray<ManagedPopupTabRecord>;
    readonly evaluateExpression?: Parameters<typeof createAutomationPorts>[0]["tabs"]["evaluateExpression"];
    readonly egress?: Parameters<typeof createAutomationPorts>[0]["egress"];
    /** Answers fillSecret; without it the build has none. */
    readonly fillSecretField?: Parameters<typeof createAutomationPorts>[0]["tabs"]["fillSecretField"];
    readonly onOpen?: (request: { threadKey: string; tabId: string; url: string }) => void;
  } = {},
) {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  const calls: string[] = [];
  const opens: Array<{ threadKey: string; tabId: string; url: string }> = [];
  const wakes: Array<{ threadKey: string; tabId: string }> = [];
  // One fake debugger session per tab: records sends, emits events and detaches on demand.
  const sent: Array<[string, string, Record<string, unknown>]> = [];
  const eventListeners = new Set<(method: string, params: unknown) => void>();
  const detachListeners = new Set<() => void>();
  let devtools = false;
  let sendResult: unknown = {};
  let sendFails = false;
  let sources: unknown = null;
  let sourcesThrow = false;
  let sourcesReads = 0;
  /** The tab source's navigate waits past the caller's deadline (a busy page) and does not act. */
  let navigateExpires = false;
  let navigateFails = false;
  /** Runs inside the fake debugger's send; a returned promise is the command's answer. */
  let onSend: ((method: string) => Promise<unknown> | void) | undefined;
  /** Runs while a page helper reads which document the tab shows. */
  let onDocRead: (() => void) | undefined;
  /** Main drops the renderer request: its deadline passed before it could be sent (Manager.rendererDeadline). */
  let rendererLate = false;
  let next = 0;
  const ports = createAutomationPorts({
    epoch: "0".repeat(32),
    newTabId: () => `tab${++next}`,
    openWaitMs,
    openCommitWaitMs,
    ...(opts.now ? { now: opts.now } : {}),
    ...(opts.egress ? { egress: opts.egress } : {}),
    renderer: {
      open: (request) => {
        if (rendererLate) return false;
        opens.push(request);
        opts.onOpen?.(request);
        return true;
      },
      close: ({ threadKey, tabId }) => {
        if (rendererLate) return false;
        calls.push(`close ${tabId}`);
        remove(runtimeTabIdFor(threadKey, tabId) as string);
      },
      wake: ({ threadKey, tabId }) => {
        if (rendererLate) return false;
        wakes.push({ threadKey, tabId });
        return true;
      },
    },
    tabs: {
      observeSources: async (id) => { sourcesReads++; if (sourcesThrow) throw new Error("collection failed"); return devtools ? "devtools_open" : tabs.get(id)?.webContentsId ? (sources as never) : null; },
      cdp: async (id) =>
        devtools
          ? "devtools_open"
          : tabs.get(id)?.webContentsId
            ? {
                send: async (method, params) => {
                  sent.push([id, method, params]);
                  if (sendFails) throw new Error("detached");
                  const answer = onSend?.(method);
                  if (answer !== undefined) return answer;
                  if (method === "DOM.getDocument" && sendResult && typeof sendResult === "object" && !("root" in sendResult)) {
                    return { root: { nodeId: 1 } };
                  }
                  return sendResult;
                },
                onEvent: (listener) => (eventListeners.add(listener), () => eventListeners.delete(listener)),
                onDetach: (listener) => (detachListeners.add(listener), () => detachListeners.delete(listener)),
                devtoolsOpen: () => devtools,
              }
            : null,
      state: (id) => tabs.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async (id, url) => {
        if (navigateExpires) throw new DispatchExpiredError();
        if (navigateFails) throw new Error("the guest went away");
        calls.push(`navigate ${id} ${url}`);
      },
      goBack: async (id) => void calls.push(`back ${id}`),
      goForward: async (id) => void calls.push(`forward ${id}`),
      listLiveTabs: () => [...tabs.keys()],
      wakeGuest: async (id) => void calls.push(`wakeGuest ${id}`),
      giveDialogsBack: (id) => void calls.push(`dialogs ${id}`),
      restoreForPerson: (id) => void calls.push(`restore ${id}`),
      ...(opts.popups ? { listPopups: (opener) => (opts.popups?.() ?? []).filter((popup) => opener === undefined || popup.openerTabId === opener), getPopup: (id) => opts.popups?.().find((popup) => popup.tabId === id) } : {}),
      ...(opts.evaluateExpression ? { evaluateExpression: opts.evaluateExpression, mainFrameLoaderId: async () => { await flush(); onDocRead?.(); return "loader"; }, mainFrameHistoryEntryId: async () => 1 } : {}),
      ...(opts.fillSecretField ? { fillSecretField: opts.fillSecretField } : {}),
      ...("partition" in opts ? { guestPartition: (id) => (typeof opts.partition === "function" ? opts.partition(id) : opts.partition ?? null) } : {}),
    },
  });
  const set = (id: string, s: DesktopPreviewTabState) => {
    tabs.set(id, s);
    for (const listener of [...listeners]) listener(id, s);
  };
  const remove = (id: string) => {
    const last = tabs.get(id) ?? state(id);
    tabs.delete(id);
    for (const listener of [...listeners]) listener(id, { ...last, webContentsId: null, navStatus: { kind: "Idle" } });
  };
  /** The renderer hosted the last requested tab and its guest attached. */
  const attach = (webContentsId = 7, over: Partial<DesktopPreviewTabState> = {}) => {
    const request = opens.at(-1) as { threadKey: string; tabId: string; url: string };
    const id = runtimeTabIdFor(request.threadKey, request.tabId) as string;
    set(id, state(id, { webContentsId, navStatus: { kind: "Success", url: request.url, title: "" }, ...over }));
    return id;
  };
  const cdpEvent = (method: string, params: unknown) => {
    for (const listener of [...eventListeners]) listener(method, params);
  };
  const detach = () => {
    for (const listener of [...detachListeners]) listener();
  };
  /** TabLife's idle close of the tab's guest (Manager wires onIdleClose to noteAgentTabSleeping). */
  const idleClose = (id: string) => {
    ports.noteAgentTabSleeping(id);
    remove(id);
  };
  return {
    ports, tabs, calls, opens, wakes, idleClose, set, remove, attach, sent, cdpEvent, detach,
    listenerCount: () => eventListeners.size + detachListeners.size,
    setDevtools: (value: boolean) => (devtools = value),
    setSendResult: (value: unknown) => (sendResult = value),
    setSendFails: (value: boolean) => (sendFails = value),
    setSources: (value: unknown) => (sources = value),
    setSourcesThrow: (value: boolean) => (sourcesThrow = value),
    sourcesReads: () => sourcesReads,
    setNavigateExpires: (value: boolean) => (navigateExpires = value),
    setNavigateFails: (value: boolean) => (navigateFails = value),
    setOnSend: (value: typeof onSend) => (onSend = value),
    setDocRead: (value: typeof onDocRead) => (onDocRead = value),
    setRendererLate: (value: boolean) => (rendererLate = value),
  };
}
export const flush = () => new Promise((resolve) => setImmediate(resolve));
export const E = "0".repeat(32);
export const id = (seq: number) => `${E}.host-1:${seq}`;

export async function openTab(h: ReturnType<typeof harness>, port: ReturnType<ReturnType<typeof harness>["ports"]["portFor"]>, seq = 1) {
  const opening = port.openAgentTab({ requestId: id(seq), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(40 + seq);
  return { ref: (await opening) as AgentTabRef, runtime };
}

/** A one-document page: a password field holding a value and a text run that echoes it, plus a heading. */
export const echoPage = (secret: string) => ({
  title: "Login",
  cookiesComplete: true,
  metadataSourcesComplete: true,
  cookies: [{ name: "sid", value: "s3ssionCookieValue42" }],
  ax: [{ backendDOMNodeId: 3, role: { value: "heading" }, name: { value: "Sign in" } }],
  frameTree: { frame: { id: "F0", url: "https://login.example/" } },
  snapshot: {
    strings: ["https://login.example/", "F0", "#document", "H1", "INPUT", "type", "password", "#text", "Sign in", `You typed ${secret}`, secret, "visible", "none", "Cookie s3ssionCookieValue42"],
    documents: [
      {
        documentURL: 0,
        frameId: 1,
        nodes: {
          parentIndex: [-1, 0, 1, 0, 0, 0],
          nodeType: [9, 1, 3, 1, 3, 3],
          nodeName: [2, 3, 7, 4, 7, 7],
          backendNodeId: [1, 3, 4, 5, 6, 7],
          attributes: [[], [], [], [5, 6], [], []],
          inputValue: { index: [3], value: [10] },
        },
        layout: {
          nodeIndex: [1, 2, 3, 4, 5],
          styles: [[11, 12], [11, 12], [11, 12], [11, 12], [11, 12]],
          bounds: [[0, 0, 10, 10], [0, 0, 10, 10], [0, 10, 10, 10], [0, 20, 10, 10], [0, 30, 10, 10]],
          text: [-1, 8, -1, 9, 13],
        },
      },
    ],
  },
});
