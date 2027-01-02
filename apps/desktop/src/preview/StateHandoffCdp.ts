// Isolated-world CDP storage adapter and PreviewManager / Subsystem bridges for StateHandoff.
// Verifies CDP Page.getFrameTree securityOrigin and executes strictly in Page.createIsolatedWorld.

import {
  normalizeBrowserStateOrigin,
  type BrowserOriginStorageRecord,
  type BrowserSessionStorageAdapter,
  type BrowserSessionsStateBridge,
  type BrowserStateConsentScope,
  type BrowserStateImportReceipt,
  type BrowserStatePayload,
  type TabCdpStorageDebugger,
} from "./StateHandoff.ts";

export type { BrowserSessionsStateBridge };

const ISOLATED_WORLD_NAME = "__goat_state_handoff__";

interface CdpFrameTreeReply {
  readonly frameTree?: {
    readonly frame?: { readonly id?: string; readonly securityOrigin?: string; readonly url?: string };
  };
}

const verifyMainFrameOrigin = async (cdpDebugger: TabCdpStorageDebugger, expectedOrigin: string): Promise<string | null> => {
  const tree = (await cdpDebugger.sendCommand("Page.getFrameTree")) as CdpFrameTreeReply | undefined;
  const frame = tree?.frameTree?.frame;
  const frameId = frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) return null;
  const rawOrigin =
    typeof frame?.securityOrigin === "string" && frame.securityOrigin.length > 0
      ? frame.securityOrigin
      : typeof frame?.url === "string"
        ? frame.url
        : "";
  if (rawOrigin === "null" || normalizeBrowserStateOrigin(rawOrigin) !== expectedOrigin) return null;
  return frameId;
};

const createVerifiedIsolatedContext = async (cdpDebugger: TabCdpStorageDebugger, expectedOrigin: string): Promise<number | null> => {
  const frameId = await verifyMainFrameOrigin(cdpDebugger, expectedOrigin);
  if (frameId === null) return null;
  const world = (await cdpDebugger.sendCommand("Page.createIsolatedWorld", {
    frameId,
    worldName: ISOLATED_WORLD_NAME,
    grantUniveralAccess: false,
  })) as { readonly executionContextId?: number } | undefined;
  const contextId = world?.executionContextId;
  return typeof contextId === "number" && Number.isSafeInteger(contextId) ? contextId : null;
};

/** Creates a CDP isolated-world storage adapter bound to a live tab debugger session. */
export const createTabCdpStorageAdapter = (cdpDebugger: TabCdpStorageDebugger): BrowserSessionStorageAdapter => ({
  verifyCurrentOrigin: async (expectedOrigin) => (await verifyMainFrameOrigin(cdpDebugger, expectedOrigin)) !== null,
  readOriginStorage: async (expectedOrigin) => {
    const contextId = await createVerifiedIsolatedContext(cdpDebugger, expectedOrigin);
    if (contextId === null) return null;
    const evalRes = (await cdpDebugger.sendCommand("Runtime.evaluate", {
      contextId,
      expression: `((expectedOrigin)=>{try{if(typeof location==="undefined"||location.origin==="null"||location.origin!==expectedOrigin)return null;const r=(s)=>{const o=[];if(!s)return o;for(let i=0;i<s.length;i+=1){const k=s.key(i);if(k!==null)o.push([String(k),String(s.getItem(k)||"")]);}return o;};return{origin:location.origin,localStorage:r(window.localStorage),sessionStorage:r(window.sessionStorage)};}catch(_){return null;}})(${JSON.stringify(expectedOrigin)})`,
      returnByValue: true,
      silent: true,
      userGesture: false,
      awaitPromise: false,
    })) as { readonly result?: { readonly value?: unknown } };
    return (evalRes?.result?.value as BrowserOriginStorageRecord | null | undefined) ?? null;
  },
  applyOriginStorage: async (record) => {
    const contextId = await createVerifiedIsolatedContext(cdpDebugger, record.origin);
    if (contextId === null) return -1;
    if ((await verifyMainFrameOrigin(cdpDebugger, record.origin)) === null) return -1;
    const evalRes = (await cdpDebugger.sendCommand("Runtime.evaluate", {
      contextId,
      expression: `((expectedOrigin,localEntries,sessionEntries)=>{try{if(typeof location==="undefined"||location.origin==="null"||location.origin!==expectedOrigin)return -1;let c=0;if(Array.isArray(localEntries)&&window.localStorage){for(const [k,v] of localEntries){window.localStorage.setItem(String(k),String(v));c+=1;}}if(Array.isArray(sessionEntries)&&window.sessionStorage){for(const [k,v] of sessionEntries){window.sessionStorage.setItem(String(k),String(v));c+=1;}}return c;}catch(_){return -1;}})(${JSON.stringify(record.origin)},${JSON.stringify(record.localStorage)},${JSON.stringify(record.sessionStorage)})`,
      returnByValue: true,
      silent: true,
      userGesture: false,
      awaitPromise: false,
    })) as { readonly result?: { readonly value?: unknown } };
    return typeof evalRes?.result?.value === "number" ? evalRes.result.value : -1;
  },
});

export const createPreviewTabStateHandoff = (
  getSessions: () => BrowserSessionsStateBridge | undefined,
  sessionFor: (tabId: string) => Promise<{ readonly wc: { readonly session: unknown }; readonly session: { readonly debugger: TabCdpStorageDebugger } } | string | null>,
) => ({
  exportTabState: async (tabId: string, consent: BrowserStateConsentScope): Promise<BrowserStatePayload> => {
    const browserSessions = getSessions();
    if (!browserSessions) throw new Error("Browser session state handoff is not wired.");
    const found = await sessionFor(tabId);
    if (found === null || typeof found === "string") throw new Error("Tab debugger session unavailable.");
    const partition = browserSessions.partitionOfSession(found.wc.session);
    if (!partition) throw new Error("Tab belongs to an unregistered browser session partition.");
    return browserSessions.exportState(partition, consent, createTabCdpStorageAdapter(found.session.debugger));
  },
  importTabState: async (
    tabId: string,
    consent: BrowserStateConsentScope,
    payload: BrowserStatePayload,
    beforeStorageNavigate?: () => Promise<string | undefined>,
  ): Promise<BrowserStateImportReceipt> => {
    const browserSessions = getSessions();
    if (!browserSessions) throw new Error("Browser session state handoff is not wired.");
    const found = await sessionFor(tabId);
    if (found === null || typeof found === "string") throw new Error("Tab debugger session unavailable.");
    const partition = browserSessions.partitionOfSession(found.wc.session);
    if (!partition) throw new Error("Tab belongs to an unregistered browser session partition.");
    const dynamicAdapter: BrowserSessionStorageAdapter = {
      verifyCurrentOrigin: async (expectedOrigin) => {
        const live = await sessionFor(tabId);
        if (live === null || typeof live === "string") return false;
        return (await createTabCdpStorageAdapter(live.session.debugger).verifyCurrentOrigin?.(expectedOrigin)) ?? false;
      },
      applyOriginStorage: async (record) => {
        const live = await sessionFor(tabId);
        if (live === null || typeof live === "string") return -1;
        return (await createTabCdpStorageAdapter(live.session.debugger).applyOriginStorage?.(record)) ?? -1;
      },
    };
    return browserSessions.importState(partition, consent, payload, dynamicAdapter, beforeStorageNavigate);
  },
});

export const createBrowserSessionsBridge = (
  getBrowserSessions: () => BrowserSessionsStateBridge | undefined,
): BrowserSessionsStateBridge => ({
  partitionOfSession: (guestSession) => getBrowserSessions()?.partitionOfSession(guestSession),
  exportState: (partition, consent, adapter) => {
    const sessions = getBrowserSessions();
    if (!sessions) throw new Error("Browser sessions are not initialized.");
    return sessions.exportState(partition, consent, adapter);
  },
  importState: (partition, consent, payload, adapter, beforeStorageNavigate) => {
    const sessions = getBrowserSessions();
    if (!sessions) throw new Error("Browser sessions are not initialized.");
    return sessions.importState(partition, consent, payload, adapter, beforeStorageNavigate);
  },
});
