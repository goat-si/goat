// Origin-scoped, consent-gated Electron session cookies & storage handoff parity with Rust.
// Rejects unconsented or cross-origin payloads fail-closed and never logs raw cookie/storage values.

import type { BrowserSessionLike, BrowserSessionManager } from "./BrowserSession.ts";

export type { BrowserSessionManager };

export type BrowserStateSameSite = "unspecified" | "no_restriction" | "lax" | "strict";

export interface BrowserStateCookieRecord {
  readonly name: string;
  readonly value: string;
  readonly domain: string;
  readonly path: string;
  readonly secure: boolean;
  readonly httpOnly: boolean;
  readonly sameSite?: string | undefined;
  readonly expires?: number | undefined;
}

export interface BrowserOriginStorageRecord {
  readonly origin: string;
  readonly localStorage: ReadonlyArray<readonly [string, string]>;
  readonly sessionStorage: ReadonlyArray<readonly [string, string]>;
}

export interface BrowserStatePayload {
  readonly cookies: ReadonlyArray<BrowserStateCookieRecord>;
  readonly storage: ReadonlyArray<BrowserOriginStorageRecord>;
}

export interface BrowserStateConsentScope {
  readonly consentId: string;
  readonly allowedOrigins: ReadonlyArray<string>;
  readonly includeCookies: boolean;
  readonly includeStorage: boolean;
  readonly expiresAtMs: number;
}

export interface BrowserStateImportReceipt {
  readonly ok: true;
  readonly appliedCookies: number;
  readonly deletedCookies: number;
  readonly appliedStorage: number;
}

export type BrowserStateErrorCode =
  | "state_handoff_consent_required"
  | "params_not_allowed"
  | "unavailable";

export class BrowserStateConsentError extends Error {
  readonly code: BrowserStateErrorCode;
  constructor(code: BrowserStateErrorCode, message: string) {
    super(message);
    this.name = "BrowserStateConsentError";
    this.code = code;
  }
}

export interface BrowserSessionStorageAdapter {
  readonly readOriginStorage?: (origin: string) => Promise<BrowserOriginStorageRecord | null>;
  readonly applyOriginStorage?: (record: BrowserOriginStorageRecord) => Promise<number>;
}

export interface TabCdpStorageDebugger {
  sendCommand(method: string, params?: Record<string, unknown>): Promise<unknown>;
}

export type BrowserSessionsStateBridge = Pick<
  BrowserSessionManager,
  "partitionOfSession" | "exportState" | "importState"
>;

const isLoopbackHostname = (hostname: string): boolean => {
  const lower = hostname.toLowerCase();
  return lower === "localhost" || lower === "127.0.0.1" || lower === "::1" || lower === "[::1]";
};

export const normalizeBrowserStateOrigin = (raw: string): string | null => {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || /[\u0000-\u001f\u007f]/.test(trimmed)) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
  if (parsed.username.length > 0 || parsed.password.length > 0) return null;
  if (parsed.hostname.length === 0) return null;
  if (parsed.protocol === "http:" && !isLoopbackHostname(parsed.hostname)) return null;
  return `${parsed.protocol}//${parsed.host.toLowerCase()}`;
};

export const validateBrowserStateConsent = (
  consent: BrowserStateConsentScope,
  nowMs: number,
): ReadonlyArray<string> => {
  if (
    typeof consent.consentId !== "string" ||
    consent.consentId.trim().length === 0 ||
    !Array.isArray(consent.allowedOrigins) ||
    consent.allowedOrigins.length === 0 ||
    (!consent.includeCookies && !consent.includeStorage)
  ) {
    throw new BrowserStateConsentError(
      "state_handoff_consent_required",
      "Explicit consent with at least one valid origin is required for browser state handoff.",
    );
  }
  if (!Number.isFinite(consent.expiresAtMs) || nowMs >= consent.expiresAtMs) {
    throw new BrowserStateConsentError(
      "state_handoff_consent_required",
      "Browser state handoff consent has expired.",
    );
  }
  const canonical = new Set<string>();
  for (const rawOrigin of consent.allowedOrigins) {
    if (typeof rawOrigin !== "string") {
      throw new BrowserStateConsentError(
        "state_handoff_consent_required",
        "Consent origin must be a valid https:// or loopback http:// origin.",
      );
    }
    const norm = normalizeBrowserStateOrigin(rawOrigin);
    if (norm === null) {
      throw new BrowserStateConsentError(
        "state_handoff_consent_required",
        "Consent origin must be a valid https:// or loopback http:// origin.",
      );
    }
    canonical.add(norm);
  }
  return [...canonical].sort();
};

export const cookieMatchesConsentedOrigins = (
  cookie: Pick<BrowserStateCookieRecord, "domain" | "secure">,
  consentedOrigins: ReadonlySet<string>,
): boolean => {
  const rawDomain = cookie.domain.trim().toLowerCase();
  if (rawDomain.length === 0) return false;
  const isDomainCookie = rawDomain.startsWith(".");
  const domainHost = rawDomain.replace(/^\.+/, "").replace(/\.+$/, "");
  if (domainHost.length === 0) return false;
  for (const origin of consentedOrigins) {
    let parsed: URL;
    try {
      parsed = new URL(origin);
    } catch {
      continue;
    }
    if (cookie.secure && parsed.protocol !== "https:") continue;
    const host = parsed.hostname.toLowerCase().replace(/\.+$/, "");
    if (host === domainHost) return true;
    if (isDomainCookie && host.endsWith(`.${domainHost}`)) return true;
  }
  return false;
};

const mapSameSiteToElectron = (raw: string | undefined): BrowserStateSameSite | undefined => {
  if (raw === undefined) return undefined;
  const lower = raw.trim().toLowerCase();
  if (lower === "strict") return "strict";
  if (lower === "lax") return "lax";
  if (lower === "none" || lower === "no_restriction") return "no_restriction";
  if (lower === "unspecified") return "unspecified";
  return undefined;
};

const mapElectronSameSiteToWire = (raw: BrowserStateSameSite | undefined): string | undefined => {
  if (raw === "strict") return "Strict";
  if (raw === "lax") return "Lax";
  if (raw === "no_restriction") return "None";
  return undefined;
};

const cookieUrlForConsentedOrigin = (
  cookie: BrowserStateCookieRecord,
  consentedOrigins: ReadonlyArray<string>,
): string | null => {
  const rawDomain = cookie.domain.trim().toLowerCase();
  const isDomainCookie = rawDomain.startsWith(".");
  const domainHost = rawDomain.replace(/^\.+/, "").replace(/\.+$/, "");
  if (domainHost.length === 0) return null;
  const path = cookie.path.startsWith("/") ? cookie.path : "/";
  for (const origin of consentedOrigins) {
    let parsed: URL;
    try {
      parsed = new URL(origin);
    } catch {
      continue;
    }
    if (cookie.secure && parsed.protocol !== "https:") continue;
    const host = parsed.hostname.toLowerCase().replace(/\.+$/, "");
    if (host === domainHost || (isDomainCookie && host.endsWith(`.${domainHost}`))) {
      return `${origin}${path}`;
    }
  }
  return null;
};

export const exportBrowserSessionState = async (
  session: BrowserSessionLike,
  consent: BrowserStateConsentScope,
  nowMs: number,
  storageAdapter?: BrowserSessionStorageAdapter,
): Promise<BrowserStatePayload> => {
  const sortedOrigins = validateBrowserStateConsent(consent, nowMs);
  const allowedSet = new Set(sortedOrigins);
  const cookies: BrowserStateCookieRecord[] = [];
  if (consent.includeCookies) {
    if (typeof session.cookies?.get !== "function") {
      throw new BrowserStateConsentError("unavailable", "Browser session does not support reading cookies.");
    }
    const seen = new Set<string>();
    const rawCookies = await session.cookies.get({});
    for (const item of rawCookies) {
      const domain = item.domain ?? "";
      if (domain.trim().length === 0) continue;
      const path = item.path ?? "/";
      const key = `${item.name}\u0000${domain.toLowerCase()}\u0000${path}`;
      if (seen.has(key)) continue;
      const sameSite = mapElectronSameSiteToWire(item.sameSite);
      const record: BrowserStateCookieRecord = {
        name: item.name,
        value: item.value,
        domain,
        path,
        secure: item.secure === true,
        httpOnly: item.httpOnly === true,
        ...(sameSite !== undefined ? { sameSite } : {}),
        ...(typeof item.expirationDate === "number" ? { expires: item.expirationDate } : {}),
      };
      if (cookieMatchesConsentedOrigins(record, allowedSet)) {
        seen.add(key);
        cookies.push(record);
      }
    }
  }
  const storage: BrowserOriginStorageRecord[] = [];
  if (consent.includeStorage) {
    if (typeof storageAdapter?.readOriginStorage !== "function") {
      throw new BrowserStateConsentError("unavailable", "Browser storage reader is unavailable for this session.");
    }
    for (const origin of sortedOrigins) {
      const record = await storageAdapter.readOriginStorage(origin);
      if (record === null || normalizeBrowserStateOrigin(record.origin) !== origin) {
        throw new BrowserStateConsentError("unavailable", "Origin storage could not be verified for consented origin.");
      }
      storage.push({
        origin,
        localStorage: record.localStorage.map(([k, v]) => [String(k), String(v)] as const),
        sessionStorage: record.sessionStorage.map(([k, v]) => [String(k), String(v)] as const),
      });
    }
  }
  return { cookies, storage };
};

export const importBrowserSessionState = async (
  session: BrowserSessionLike,
  consent: BrowserStateConsentScope,
  nowMs: number,
  payload: BrowserStatePayload,
  storageAdapter?: BrowserSessionStorageAdapter,
): Promise<BrowserStateImportReceipt> => {
  const sortedOrigins = validateBrowserStateConsent(consent, nowMs);
  const allowedSet = new Set(sortedOrigins);
  if (consent.includeCookies) {
    for (const cookie of payload.cookies) {
      if (!cookieMatchesConsentedOrigins(cookie, allowedSet)) {
        throw new BrowserStateConsentError("state_handoff_consent_required", "Cookie domain is outside the consented origins.");
      }
    }
  }
  if (consent.includeStorage) {
    for (const record of payload.storage) {
      const norm = normalizeBrowserStateOrigin(record.origin);
      if (norm === null || !allowedSet.has(norm)) {
        throw new BrowserStateConsentError("state_handoff_consent_required", "Storage origin is outside the consented origins.");
      }
    }
    if (payload.storage.length > 0 && typeof storageAdapter?.applyOriginStorage !== "function") {
      throw new BrowserStateConsentError("unavailable", "Browser storage writer is unavailable for this session.");
    }
  }
  const cookieCounts = await applySessionCookies(session, consent, nowMs, sortedOrigins, payload.cookies);
  const appliedStorage = await applySessionStorage(consent, allowedSet, payload.storage, storageAdapter);
  return { ok: true, appliedCookies: cookieCounts.applied, deletedCookies: cookieCounts.deleted, appliedStorage };
};

const applySessionCookies = async (
  session: BrowserSessionLike,
  consent: BrowserStateConsentScope,
  nowMs: number,
  sortedOrigins: ReadonlyArray<string>,
  cookies: ReadonlyArray<BrowserStateCookieRecord>,
): Promise<{ readonly applied: number; readonly deleted: number }> => {
  if (!consent.includeCookies || cookies.length === 0) return { applied: 0, deleted: 0 };
  if (typeof session.cookies?.set !== "function") {
    throw new BrowserStateConsentError("unavailable", "Browser session does not support writing cookies.");
  }
  let applied = 0;
  let deleted = 0;
  const nowSecs = nowMs / 1000;
  for (const cookie of cookies) {
    const url = cookieUrlForConsentedOrigin(cookie, sortedOrigins);
    if (url === null) {
      throw new BrowserStateConsentError("state_handoff_consent_required", "Cookie domain is outside the consented origins.");
    }
    const expired = typeof cookie.expires === "number" && cookie.expires > 0 && cookie.expires <= nowSecs;
    if (expired) {
      if (typeof session.cookies.remove !== "function") {
        throw new BrowserStateConsentError("unavailable", "Browser session does not support removing cookies.");
      }
      await session.cookies.remove(url, cookie.name);
      deleted += 1;
      continue;
    }
    const sameSite = mapSameSiteToElectron(cookie.sameSite);
    await session.cookies.set({
      url,
      name: cookie.name,
      value: cookie.value,
      ...(cookie.domain.startsWith(".") ? { domain: cookie.domain } : {}),
      path: cookie.path.startsWith("/") ? cookie.path : "/",
      secure: cookie.secure,
      httpOnly: cookie.httpOnly,
      ...(typeof cookie.expires === "number" ? { expirationDate: cookie.expires } : {}),
      ...(sameSite !== undefined ? { sameSite } : {}),
    });
    applied += 1;
  }
  if (typeof session.cookies.flushStore === "function") await session.cookies.flushStore();
  return { applied, deleted };
};

const applySessionStorage = async (
  consent: BrowserStateConsentScope,
  allowedSet: ReadonlySet<string>,
  storage: ReadonlyArray<BrowserOriginStorageRecord>,
  storageAdapter?: BrowserSessionStorageAdapter,
): Promise<number> => {
  if (!consent.includeStorage || storage.length === 0 || !storageAdapter?.applyOriginStorage) return 0;
  let appliedStorage = 0;
  for (const record of storage) {
    const norm = normalizeBrowserStateOrigin(record.origin);
    if (norm === null || !allowedSet.has(norm)) {
      throw new BrowserStateConsentError("state_handoff_consent_required", "Storage origin is outside the consented origins.");
    }
    const count = await storageAdapter.applyOriginStorage({
      origin: norm,
      localStorage: record.localStorage,
      sessionStorage: record.sessionStorage,
    });
    if (!Number.isSafeInteger(count) || count < 0) {
      throw new BrowserStateConsentError("unavailable", "Applying origin storage failed.");
    }
    appliedStorage += count;
  }
  return appliedStorage;
};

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

export const createSessionStateMethods = <TSession extends BrowserSessionLike>(
  sessions: ReadonlyMap<string, { readonly session: TSession }>,
  isPartition: (partition: string) => boolean,
  now?: () => number,
) => {
  const clock = now ?? Date.now;
  return {
    exportState: async (
      partition: string,
      consent: BrowserStateConsentScope,
      storageAdapter?: BrowserSessionStorageAdapter,
    ): Promise<BrowserStatePayload> => {
      if (!isPartition(partition)) throw new Error(`Invalid browser session partition: ${partition}`);
      const entry = sessions.get(partition);
      if (!entry) throw new Error(`Unknown browser session partition: ${partition}`);
      return exportBrowserSessionState(entry.session, consent, clock(), storageAdapter);
    },
    importState: async (
      partition: string,
      consent: BrowserStateConsentScope,
      payload: BrowserStatePayload,
      storageAdapter?: BrowserSessionStorageAdapter,
    ): Promise<BrowserStateImportReceipt> => {
      if (!isPartition(partition)) throw new Error(`Invalid browser session partition: ${partition}`);
      const entry = sessions.get(partition);
      if (!entry) throw new Error(`Unknown browser session partition: ${partition}`);
      return importBrowserSessionState(entry.session, consent, clock(), payload, storageAdapter);
    },
  };
};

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
  ): Promise<BrowserStateImportReceipt> => {
    const browserSessions = getSessions();
    if (!browserSessions) throw new Error("Browser session state handoff is not wired.");
    const found = await sessionFor(tabId);
    if (found === null || typeof found === "string") throw new Error("Tab debugger session unavailable.");
    const partition = browserSessions.partitionOfSession(found.wc.session);
    if (!partition) throw new Error("Tab belongs to an unregistered browser session partition.");
    return browserSessions.importState(partition, consent, payload, createTabCdpStorageAdapter(found.session.debugger));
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
  importState: (partition, consent, payload, adapter) => {
    const sessions = getBrowserSessions();
    if (!sessions) throw new Error("Browser sessions are not initialized.");
    return sessions.importState(partition, consent, payload, adapter);
  },
});
