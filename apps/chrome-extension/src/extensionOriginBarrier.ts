// Extension Origin Barrier, Foreign-Extension Inline Iframe Mitigation, and PDF/Internal Withheld Classifier.
//
// Enforces:
// 1. Blocking CDP storage/cookie/origin/navigation commands targeting chrome-extension://,
//    moz-extension://, chrome://, edge://, about:, and other browser-internal origins.
// 2. Classifying embedded PDF viewers and browser internal pages for fail-closed `withheld`
//    state preservation on automation-driven tabs.
// 3. Transient `srcdoc=""` hiding of foreign extension iframes strictly on driven tabs with
//    bounded [50, 100, 200, 400] ms attach retries.

import { isRecord } from "./protocol.ts";

export const FOREIGN_IFRAME_RETRY_BACKOFF_MS: readonly number[] = [50, 100, 200, 400];

const CHROME_PDF_VIEWER_EXTENSION_ID = "mhjfbmdgcfjbbpaeojofohoefgiehjai";

const EXTENSION_ORIGIN_SCHEMES = new Set([
  "chrome-extension:",
  "moz-extension:",
  "safari-extension:",
  "safari-web-extension:",
  "ms-browser-extension:",
]);

const INTERNAL_PAGE_SCHEMES = new Set([
  "chrome:",
  "edge:",
  "brave:",
  "opera:",
  "vivaldi:",
  "chrome-search:",
  "chrome-untrusted:",
  "chrome-error:",
  "chrome-devtools:",
  "chrome-native:",
  "chrome-distiller:",
  "devtools:",
  "view-source:",
]);

const STORAGE_OR_ORIGIN_CDP_DOMAINS = ["Storage.", "DOMStorage.", "IndexedDB."];
const COOKIE_OR_NAV_CDP_METHODS = new Set([
  "Network.getCookies",
  "Network.getAllCookies",
  "Network.setCookie",
  "Network.setCookies",
  "Network.deleteCookies",
  "Network.clearBrowserCookies",
  "Page.navigate",
  "Page.navigateToHistoryEntry",
  "Target.createTarget",
]);

// Global unscoped cookie/storage/target methods that can escape tab origin boundaries
const GLOBAL_UNSCOPED_BARRIER_METHODS = new Set([
  "Network.getAllCookies",
  "Storage.getCookies",
  "Storage.clearCookies",
  "Network.clearBrowserCookies",
  "Target.attachToTarget",
  "Target.attachToBrowserTarget",
  "Target.getTargets",
  "Target.setDiscoverTargets",
  "Target.setAutoAttach",
  "Target.exposeDevToolsProtocol",
  "Target.createBrowserContext",
  "Target.disposeBrowserContext",
  "Target.closeTarget",
]);

const ORIGIN_LIKE_PARAM_KEYS = new Set([
  "url",
  "urls",
  "origin",
  "securityOrigin",
  "ownerOrigin",
  "storageKey",
  "topLevelSite",
  "domain",
]);

/** The URL a Page.navigateToHistoryEntry would show, null unless the tab's own history holds the entry and it is a web page. */
export function historyEntryUrl(history: Record<string, unknown> | undefined, entryId: unknown): string | null {
  const entries = Array.isArray(history?.["entries"]) ? history["entries"].filter(isRecord) : [];
  const url = entries.find((entry) => typeof entryId === "number" && entry["id"] === entryId)?.["url"];
  return typeof url === "string" && !isRestrictedExtensionOrInternalOrigin(url) ? url : null;
}

const FOREIGN_IFRAME_ATTR_SAVED = "data-goat2-orig-srcdoc";
const FOREIGN_IFRAME_ATTR_HAD = "data-goat2-had-srcdoc";

export type ExtensionOriginBarrierDecision =
  | { readonly allowed: true }
  | {
      readonly allowed: false;
      readonly code: "restricted_url" | "restricted_cdp_method";
      readonly message: string;
    };

export type WithheldTabClassification =
  | { readonly withheld: false }
  | {
      readonly withheld: true;
      readonly reason: "embedded_pdf" | "browser_internal" | "extension_origin";
    };

export interface MinimalIframeElement {
  readonly src?: string;
  getAttribute(name: string): string | null;
  setAttribute(name: string, value: string): void;
  removeAttribute(name: string): void;
  hasAttribute(name: string): boolean;
}

export interface MinimalIframeQueryDocument {
  querySelectorAll(selector: string): Iterable<MinimalIframeElement>;
}

/**
 * Return true if `raw` references an extension origin, browser-internal scheme, or `about:` page.
 * Handles both full URLs (`chrome-extension://id/...`) and CDP storageKeys (`chrome-extension://id/^0...`).
 */
export function isRestrictedExtensionOrInternalOrigin(raw: string): boolean {
  const trimmed = raw.trim().toLowerCase();
  if (trimmed.length === 0) return false;
  const schemeMatch = /^([a-z][a-z0-9+.-]*:)/u.exec(trimmed);
  if (!schemeMatch) return false;
  const scheme = schemeMatch[1] ?? "";
  if (EXTENSION_ORIGIN_SCHEMES.has(scheme) || INTERNAL_PAGE_SCHEMES.has(scheme)) {
    return true;
  }
  if (scheme === "about:") {
    return trimmed !== "about:blank";
  }
  return false;
}

function scanValueForRestrictedOrigin(
  value: unknown,
  depth: number,
  strictStorage: boolean,
  keyHint?: string,
): string | null {
  if (depth > 6 || value === null || value === undefined) return null;
  if (typeof value === "string") {
    const shouldCheck = strictStorage || (keyHint !== undefined && ORIGIN_LIKE_PARAM_KEYS.has(keyHint));
    if (shouldCheck) {
      const trimmed = value.trim().toLowerCase();
      if (strictStorage && trimmed.startsWith("about:")) {
        return value;
      }
      if (isRestrictedExtensionOrInternalOrigin(value)) {
        return value;
      }
      if (
        /(?:chrome-extension|moz-extension|safari-extension|safari-web-extension|ms-browser-extension|chrome|edge|devtools|chrome-untrusted):\/\//iu.test(
          value,
        ) ||
        (strictStorage ? /\babout:/iu.test(value) : /\babout:(?!blank(?:\b|$))/iu.test(value))
      ) {
        return value;
      }
    }
    return null;
  }
  if (Array.isArray(value)) {
    for (const item of value) {
      const hit = scanValueForRestrictedOrigin(item, depth + 1, strictStorage, keyHint);
      if (hit !== null) return hit;
    }
    return null;
  }
  if (isRecord(value)) {
    for (const [k, v] of Object.entries(value)) {
      const hit = scanValueForRestrictedOrigin(v, depth + 1, strictStorage, k);
      if (hit !== null) return hit;
    }
  }
  return null;
}

/**
 * Inspect CDP storage, cookie, DOMStorage, IndexedDB, and navigation parameters to prevent
 * cross-origin extension/internal page access from an attached web tab.
 */
export function checkCdpExtensionOriginBarrier(
  method: string,
  params?: Record<string, unknown>,
): ExtensionOriginBarrierDecision {
  // Unscoped browser-wide cookie/storage/target/history methods can escape tab origin boundaries.
  if (GLOBAL_UNSCOPED_BARRIER_METHODS.has(method)) {
    return {
      allowed: false,
      code: "restricted_cdp_method",
      message: `CDP method "${method}" is blocked by the extension origin barrier.`,
    };
  }

  const isStorageDomain = STORAGE_OR_ORIGIN_CDP_DOMAINS.some((prefix) => method.startsWith(prefix));
  const isCookieOrNav = COOKIE_OR_NAV_CDP_METHODS.has(method);
  if (!isStorageDomain && !isCookieOrNav) {
    return { allowed: true };
  }

  const isStrictStorage =
    isStorageDomain || (method !== "Page.navigate" && method !== "Target.createTarget");
  if (params !== undefined) {
    const restrictedHit = scanValueForRestrictedOrigin(params, 0, isStrictStorage);
    if (restrictedHit !== null) {
      return {
        allowed: false,
        code: "restricted_url",
        message: `CDP method "${method}" blocked by extension origin barrier for restricted target "${restrictedHit}".`,
      };
    }
  }

  return { allowed: true };
}

function isPdfHttpUrl(parsed: URL): boolean {
  const scheme = parsed.protocol.toLowerCase();
  if (scheme !== "http:" && scheme !== "https:" && scheme !== "file:") {
    return false;
  }
  const pathLower = parsed.pathname.toLowerCase();
  return pathLower.endsWith(".pdf");
}

/**
 * Classify whether a driven tab's URL (or MIME type) represents an embedded PDF viewer,
 * browser internal page, or extension origin where tab ownership should be retained in
 * fail-closed `withheld` state until returning to a normal `http:`/`https:` URL.
 */
export function classifyWithheldTabUrl(
  rawUrl: string | undefined,
  mimeType?: string,
): WithheldTabClassification {
  if (mimeType !== undefined && mimeType.trim().toLowerCase().split(";")[0] === "application/pdf") {
    return { withheld: true, reason: "embedded_pdf" };
  }
  if (!rawUrl || rawUrl.trim().length === 0) {
    return { withheld: false };
  }
  const trimmed = rawUrl.trim();
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { withheld: false };
  }

  const scheme = parsed.protocol.toLowerCase();
  if (scheme === "chrome-extension:") {
    if (parsed.hostname.toLowerCase() === CHROME_PDF_VIEWER_EXTENSION_ID) {
      return { withheld: true, reason: "embedded_pdf" };
    }
    return { withheld: true, reason: "extension_origin" };
  }
  if (EXTENSION_ORIGIN_SCHEMES.has(scheme)) {
    return { withheld: true, reason: "extension_origin" };
  }
  if ((scheme === "chrome:" || scheme === "edge:") && parsed.hostname.toLowerCase() === "pdf") {
    return { withheld: true, reason: "embedded_pdf" };
  }
  if (INTERNAL_PAGE_SCHEMES.has(scheme)) {
    return { withheld: true, reason: "browser_internal" };
  }
  if (scheme === "about:") {
    const lowerHref = parsed.href.toLowerCase();
    if (lowerHref !== "about:blank") {
      return { withheld: true, reason: "browser_internal" };
    }
    return { withheld: false };
  }
  if (isPdfHttpUrl(parsed)) {
    return { withheld: true, reason: "embedded_pdf" };
  }
  return { withheld: false };
}

function isForeignExtensionIframeSrc(rawSrc: string, ownExtensionId: string): boolean {
  const trimmed = rawSrc.trim().toLowerCase();
  if (trimmed.length === 0) return false;
  const ownPrefix =
    ownExtensionId.length > 0 ? `chrome-extension://${ownExtensionId.toLowerCase()}/` : "";
  if (ownPrefix.length > 0 && trimmed.startsWith(ownPrefix)) {
    return false;
  }
  for (const scheme of EXTENSION_ORIGIN_SCHEMES) {
    if (trimmed.startsWith(`${scheme}//`)) {
      return true;
    }
  }
  return false;
}

/**
 * Pure DOM helper executed strictly on an automation-driven tab when debugger attach fails due
 * to a foreign extension's inline iframe (e.g. password manager overlay). Sets transient
 * `srcdoc=""` on foreign extension iframes so Chromium releases the restricted OOPIF target.
 */
export function mitigateForeignExtensionIframesInDocument(
  doc: MinimalIframeQueryDocument,
  ownExtensionId: string,
): number {
  let hiddenCount = 0;
  for (const iframe of doc.querySelectorAll("iframe")) {
    const src = iframe.getAttribute("src") || iframe.src || "";
    if (!isForeignExtensionIframeSrc(src, ownExtensionId)) {
      continue;
    }
    if (!iframe.hasAttribute(FOREIGN_IFRAME_ATTR_HAD)) {
      const hadSrcdoc = iframe.hasAttribute("srcdoc");
      iframe.setAttribute(FOREIGN_IFRAME_ATTR_HAD, hadSrcdoc ? "1" : "0");
      if (hadSrcdoc) {
        iframe.setAttribute(FOREIGN_IFRAME_ATTR_SAVED, iframe.getAttribute("srcdoc") ?? "");
      }
    }
    iframe.setAttribute("srcdoc", "");
    hiddenCount += 1;
  }
  return hiddenCount;
}

/**
 * Restore any transient `srcdoc=""` override applied by `mitigateForeignExtensionIframesInDocument`.
 */
export function restoreForeignExtensionIframesInDocument(doc: MinimalIframeQueryDocument): number {
  let restoredCount = 0;
  for (const iframe of doc.querySelectorAll(`iframe[${FOREIGN_IFRAME_ATTR_HAD}]`)) {
    const had = iframe.getAttribute(FOREIGN_IFRAME_ATTR_HAD);
    if (had === null) continue;
    if (had === "1") {
      iframe.setAttribute("srcdoc", iframe.getAttribute(FOREIGN_IFRAME_ATTR_SAVED) ?? "");
    } else {
      iframe.removeAttribute("srcdoc");
    }
    iframe.removeAttribute(FOREIGN_IFRAME_ATTR_HAD);
    iframe.removeAttribute(FOREIGN_IFRAME_ATTR_SAVED);
    restoredCount += 1;
  }
  return restoredCount;
}

/**
 * Self-contained zero-closure function safe for `chrome.scripting.executeScript({ func })`.
 * Contains zero outer imports or lexical bindings so MV3 serialization runs cleanly in-page.
 */
export function injectableHideForeignExtensionIframes(ownExtensionId: string): number {
  const attrSaved = "data-goat2-orig-srcdoc";
  const attrHad = "data-goat2-had-srcdoc";
  const schemes = [
    "chrome-extension://",
    "moz-extension://",
    "safari-extension://",
    "safari-web-extension://",
    "ms-browser-extension://",
  ];
  const ownPrefix =
    ownExtensionId.length > 0 ? `chrome-extension://${ownExtensionId.toLowerCase()}/` : "";
  let hiddenCount = 0;
  const iframes = document.querySelectorAll("iframe");
  for (let i = 0; i < iframes.length; i += 1) {
    const iframe = iframes[i];
    if (!iframe) continue;
    const rawSrc = (iframe.getAttribute("src") || iframe.src || "").trim().toLowerCase();
    if (rawSrc.length === 0) continue;
    if (ownPrefix.length > 0 && rawSrc.startsWith(ownPrefix)) continue;
    let isForeign = false;
    for (let j = 0; j < schemes.length; j += 1) {
      const prefix = schemes[j];
      if (prefix !== undefined && rawSrc.startsWith(prefix)) {
        isForeign = true;
        break;
      }
    }
    if (!isForeign) continue;
    if (!iframe.hasAttribute(attrHad)) {
      const hadSrcdoc = iframe.hasAttribute("srcdoc");
      iframe.setAttribute(attrHad, hadSrcdoc ? "1" : "0");
      if (hadSrcdoc) {
        iframe.setAttribute(attrSaved, iframe.getAttribute("srcdoc") ?? "");
      }
    }
    iframe.setAttribute("srcdoc", "");
    hiddenCount += 1;
  }
  return hiddenCount;
}

/**
 * Self-contained zero-closure restore function safe for `chrome.scripting.executeScript({ func })`.
 */
export function injectableRestoreForeignExtensionIframes(): number {
  const attrSaved = "data-goat2-orig-srcdoc";
  const attrHad = "data-goat2-had-srcdoc";
  let restoredCount = 0;
  const iframes = document.querySelectorAll(`iframe[${attrHad}]`);
  for (let i = 0; i < iframes.length; i += 1) {
    const iframe = iframes[i];
    if (!iframe) continue;
    const had = iframe.getAttribute(attrHad);
    if (had === null) continue;
    if (had === "1") {
      iframe.setAttribute("srcdoc", iframe.getAttribute(attrSaved) ?? "");
    } else {
      iframe.removeAttribute("srcdoc");
    }
    iframe.removeAttribute(attrHad);
    iframe.removeAttribute(attrSaved);
    restoredCount += 1;
  }
  return restoredCount;
}
