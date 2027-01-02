// Origin-scoped, consent-gated Electron session cookies & storage export/import parity
// mirroring Rust `crates/goat2-host-screen/src/direct_cdp/state_handoff.rs`.
//
// Security invariants:
// - Requires an explicit, unexpired BrowserStateConsentScope with canonical http(s) origins.
// - Rejects cross-origin cookies or storage entries before performing any mutation.
// - Never logs or includes raw cookie or storage values in receipts or error messages.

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
        "Consent origin must be a valid http(s) origin.",
      );
    }
    const norm = normalizeBrowserStateOrigin(rawOrigin);
    if (norm === null) {
      throw new BrowserStateConsentError(
        "state_handoff_consent_required",
        "Consent origin must be a valid http(s) origin.",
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

export interface BrowserSessionStorageAdapter {
  readonly readOriginStorage?: (origin: string) => Promise<BrowserOriginStorageRecord | null>;
  readonly applyOriginStorage?: (record: BrowserOriginStorageRecord) => Promise<number>;
}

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
    for (const origin of sortedOrigins) {
      const originHost = new URL(origin).hostname.toLowerCase();
      const rawCookies = await session.cookies.get({ url: origin });
      for (const item of rawCookies) {
        const domain = item.domain ?? originHost;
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

  // Fail closed on any cross-origin cookie or storage entry before mutating session state.
  if (consent.includeCookies) {
    for (const cookie of payload.cookies) {
      if (!cookieMatchesConsentedOrigins(cookie, allowedSet)) {
        throw new BrowserStateConsentError(
          "state_handoff_consent_required",
          "Cookie domain is outside the consented origins.",
        );
      }
    }
  }
  if (consent.includeStorage) {
    for (const record of payload.storage) {
      const norm = normalizeBrowserStateOrigin(record.origin);
      if (norm === null || !allowedSet.has(norm)) {
        throw new BrowserStateConsentError(
          "state_handoff_consent_required",
          "Storage origin is outside the consented origins.",
        );
      }
    }
    if (payload.storage.length > 0 && typeof storageAdapter?.applyOriginStorage !== "function") {
      throw new BrowserStateConsentError("unavailable", "Browser storage writer is unavailable for this session.");
    }
  }

  let appliedCookies = 0;
  let deletedCookies = 0;
  if (consent.includeCookies && payload.cookies.length > 0) {
    if (typeof session.cookies?.set !== "function") {
      throw new BrowserStateConsentError("unavailable", "Browser session does not support writing cookies.");
    }
    const nowSecs = nowMs / 1000;
    for (const cookie of payload.cookies) {
      const url = cookieUrlForConsentedOrigin(cookie, sortedOrigins);
      if (url === null) {
        throw new BrowserStateConsentError(
          "state_handoff_consent_required",
          "Cookie domain is outside the consented origins.",
        );
      }
      const expired = typeof cookie.expires === "number" && cookie.expires > 0 && cookie.expires <= nowSecs;
      if (expired) {
        if (typeof session.cookies.remove !== "function") {
          throw new BrowserStateConsentError("unavailable", "Browser session does not support removing cookies.");
        }
        await session.cookies.remove(url, cookie.name);
        deletedCookies += 1;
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
      appliedCookies += 1;
    }
    if (typeof session.cookies.flushStore === "function") {
      await session.cookies.flushStore();
    }
  }

  let appliedStorage = 0;
  if (consent.includeStorage && payload.storage.length > 0 && storageAdapter?.applyOriginStorage) {
    for (const record of payload.storage) {
      const norm = normalizeBrowserStateOrigin(record.origin);
      if (norm === null || !allowedSet.has(norm)) {
        throw new BrowserStateConsentError(
          "state_handoff_consent_required",
          "Storage origin is outside the consented origins.",
        );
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
  }

  return { ok: true, appliedCookies, deletedCookies, appliedStorage };
};

export interface TabCdpStorageDebugger {
  sendCommand(method: string, params?: Record<string, unknown>): Promise<unknown>;
}

/** Creates a CDP isolated-world storage adapter bound to a live tab debugger session. */
export const createTabCdpStorageAdapter = (
  cdpDebugger: TabCdpStorageDebugger,
): BrowserSessionStorageAdapter => ({
  readOriginStorage: async (expectedOrigin) => {
    const evalRes = (await cdpDebugger.sendCommand("Runtime.evaluate", {
      expression: `((expectedOrigin)=>{try{if(!window||window.origin==="null"||window.origin!==expectedOrigin)return null;const r=(s)=>{const o=[];if(!s)return o;for(let i=0;i<s.length;i+=1){const k=s.key(i);if(k!==null)o.push([String(k),String(s.getItem(k)||"")]);}return o;};return{origin:window.origin,localStorage:r(window.localStorage),sessionStorage:r(window.sessionStorage)};}catch(_){return null;}})(${JSON.stringify(expectedOrigin)})`,
      returnByValue: true,
      silent: true,
      userGesture: false,
      awaitPromise: false,
    })) as { readonly result?: { readonly value?: unknown } };
    return (evalRes?.result?.value as BrowserOriginStorageRecord | null | undefined) ?? null;
  },
  applyOriginStorage: async (record) => {
    const evalRes = (await cdpDebugger.sendCommand("Runtime.evaluate", {
      expression: `((expectedOrigin,localEntries,sessionEntries)=>{try{if(!window||window.origin==="null"||window.origin!==expectedOrigin)return -1;let c=0;if(Array.isArray(localEntries)&&window.localStorage){for(const [k,v] of localEntries){window.localStorage.setItem(String(k),String(v));c+=1;}}if(Array.isArray(sessionEntries)&&window.sessionStorage){for(const [k,v] of sessionEntries){window.sessionStorage.setItem(String(k),String(v));c+=1;}}return c;}catch(_){return -1;}})(${JSON.stringify(record.origin)},${JSON.stringify(record.localStorage)},${JSON.stringify(record.sessionStorage)})`,
      returnByValue: true,
      silent: true,
      userGesture: false,
      awaitPromise: false,
    })) as { readonly result?: { readonly value?: unknown } };
    return typeof evalRes?.result?.value === "number" ? evalRes.result.value : -1;
  },
});
