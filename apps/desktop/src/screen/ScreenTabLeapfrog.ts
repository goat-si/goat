import { DOM_SETTLE_BOUNDS, DOM_SETTLE_DEFAULTS } from "@goat2/browser-core/shared/domSettle";
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import type { PdfOptions } from "../preview/automation/AutomationLeapfrogActions.ts";
import type { RouteAction, RouteSpec } from "../preview/automation/AutomationRoutes.ts";
import { parseStorageKinds } from "../preview/automation/AutomationClearStorage.ts";
import type {
  BrowserStateConsentScope,
  BrowserStatePayload,
} from "../preview/StateHandoff.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

export const LEAPFROG_EFFECTING_OPS: ReadonlyArray<string> = ["open_with_profile", "route", "unroute", "clear_storage", "import_browser_state"];
export const LEAPFROG_READ_OPS: ReadonlyArray<string> = ["wait_for_function", "wait_for_download", "pdf", "export_har", "dom_settle", "export_browser_state"];

/** Never set by a route (mirrors goat2-contracts SCREEN_TAB_ROUTE_FORBIDDEN_HEADERS and its sensitive name parts). */
const FORBIDDEN_HEADERS = new Set(["authorization", "proxy-authorization", "cookie", "cookie2", "set-cookie", "set-cookie2", "host", "content-length", "transfer-encoding", "connection", "keep-alive", "upgrade", "te", "trailer", "origin", "referer"]);
const SENSITIVE_HEADER_PARTS = ["token", "secret", "password", "passwd", "pwd", "auth", "session", "cookie", "apikey", "api-key", "api_key", "credential", "otp", "signature", "sig", "private", "csrf", "xsrf"];
const HEADER_NAME = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]{1,64}$/;
const ERROR_REASONS = new Set(["failed", "aborted", "timed_out", "access_denied", "connection_closed", "connection_reset", "connection_refused", "connection_aborted", "connection_failed", "name_not_resolved", "internet_disconnected", "address_unreachable", "blocked_by_client", "blocked_by_response"]);
const PAPERS = new Set(["letter", "legal", "a4", "a3", "tabloid"]);

const refused = (reason: string): ScreenTabOutcome => ({ kind: "refused", reason });
const bytes = (value: unknown) => Buffer.byteLength(JSON.stringify(value), "utf8");
const isRecord = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const only = (v: Record<string, unknown>, keys: ReadonlyArray<string>) => Object.keys(v).every((k) => keys.includes(k));
const intIn = (v: unknown, min: number, max: number): v is number => Number.isSafeInteger(v) && (v as number) >= min && (v as number) <= max;
const text = (v: unknown, max: number, min = 1): v is string => typeof v === "string" && v.length >= min && v.length <= max && !/[\u0000-\u001f\u007f]/.test(v);

export function routeHeaderAllowed(name: string): boolean {
  const lower = name.toLowerCase();
  return HEADER_NAME.test(name) && !FORBIDDEN_HEADERS.has(lower) && !lower.startsWith("proxy-") && !lower.startsWith("sec-") && !SENSITIVE_HEADER_PARTS.some((part) => lower.includes(part));
}

function parseHeaders(raw: unknown): Array<{ name: string; value: string }> | null | undefined {
  if (raw === undefined) return undefined;
  if (!Array.isArray(raw) || raw.length > 16) return null;
  const out: Array<{ name: string; value: string }> = [];
  for (const item of raw) {
    if (!isRecord(item) || !only(item, ["name", "value"]) || typeof item["name"] !== "string" || !routeHeaderAllowed(item["name"]) || !text(item["value"], 1024, 0)) return null;
    out.push({ name: item["name"], value: item["value"] });
  }
  return out;
}

export function parseRouteSpec(raw: unknown): RouteSpec | null {
  if (!isRecord(raw) || !only(raw, ["pattern", "action", "times"]) || !text(raw["pattern"], 512)) return null;
  if (raw["times"] !== undefined && !intIn(raw["times"], 1, 1000)) return null;
  const a = raw["action"];
  if (!isRecord(a)) return null;
  let action: RouteAction;
  if (a["kind"] === "abort") {
    if (!only(a, ["kind", "errorReason"]) || (a["errorReason"] !== undefined && !ERROR_REASONS.has(String(a["errorReason"])))) return null;
    action = { kind: "abort", ...(a["errorReason"] !== undefined ? { errorReason: String(a["errorReason"]) } : {}) };
  } else if (a["kind"] === "fulfill") {
    const headers = parseHeaders(a["headers"]);
    if (!only(a, ["kind", "status", "headers", "body", "contentType"]) || !intIn(a["status"], 200, 599) || headers === null) return null;
    if (a["body"] !== undefined && (typeof a["body"] !== "string" || a["body"].length > 65_536)) return null;
    if (a["contentType"] !== undefined && !text(a["contentType"], 256)) return null;
    action = { kind: "fulfill", status: a["status"], ...(headers ? { headers } : {}), ...(a["body"] !== undefined ? { body: a["body"] as string } : {}), ...(a["contentType"] !== undefined ? { contentType: a["contentType"] as string } : {}) };
  } else if (a["kind"] === "continue") {
    const setHeaders = parseHeaders(a["setHeaders"]);
    const remove = a["removeHeaders"];
    if (!only(a, ["kind", "setHeaders", "removeHeaders"]) || setHeaders === null) return null;
    // Removals follow the set rule: Origin, Referer, Sec-* and credential headers stay on the request.
    if (remove !== undefined && (!Array.isArray(remove) || remove.length > 16 || !remove.every((n) => typeof n === "string" && routeHeaderAllowed(n)))) return null;
    action = { kind: "continue", ...(setHeaders ? { setHeaders } : {}), ...(remove !== undefined ? { removeHeaders: remove as string[] } : {}) };
  } else if (a["kind"] === "delay") {
    if (!only(a, ["kind", "ms"]) || !intIn(a["ms"], 0, 10_000)) return null;
    action = { kind: "delay", ms: a["ms"] };
  } else return null;
  return { pattern: raw["pattern"], action, ...(raw["times"] !== undefined ? { times: raw["times"] as number } : {}) };
}

export function parsePdfOptions(raw: unknown): PdfOptions | null {
  if (!isRecord(raw) || !only(raw, ["landscape", "printBackground", "scale", "paper", "pageRanges"])) return null;
  const { landscape, printBackground, scale, paper, pageRanges } = raw;
  if (landscape !== undefined && typeof landscape !== "boolean") return null;
  if (printBackground !== undefined && typeof printBackground !== "boolean") return null;
  if (scale !== undefined && (typeof scale !== "number" || !Number.isFinite(scale) || scale < 0.1 || scale > 2)) return null;
  if (paper !== undefined && !PAPERS.has(String(paper))) return null;
  if (pageRanges !== undefined && (typeof pageRanges !== "string" || !/^[0-9, -]{1,64}$/.test(pageRanges) || !/[0-9]/.test(pageRanges))) return null;
  return {
    ...(landscape !== undefined ? { landscape } : {}),
    ...(printBackground !== undefined ? { printBackground } : {}),
    ...(scale !== undefined ? { scale } : {}),
    ...(paper !== undefined ? { paper: String(paper) } : {}),
    ...(pageRanges !== undefined ? { pageRanges } : {}),
  };
}

function outcomeOf(receipt: AutomationReceipt): ScreenTabOutcome {
  if (receipt.kind === "dispatched") return { kind: "ok", receipt: { kind: "dispatched", requestId: receipt.requestId } };
  return { kind: receipt.kind === "refused" ? "refused" : "unknown", reason: receipt.reason };
}

const valueOrRefusal = (read: { readonly value: unknown } | { readonly kind: "refused"; readonly reason: string }, maxReplyBytes: number, tooLarge = "unavailable"): ScreenTabOutcome => {
  if ("kind" in read) return refused(read.reason);
  return bytes(read.value) <= maxReplyBytes ? { kind: "ok", value: read.value } : refused(tooLarge);
};

/** open_with_profile: the port opens the tab on about:blank in the profile, reads the partition back, then loads the url. */
export async function serveOpenWithProfileOp(port: AutomationPort, id: string, request: Record<string, unknown>, deadline: number): Promise<ScreenTabOutcome | { readonly opened: AgentTabRef }> {
  const url = request["url"];
  const profile = request["profile"];
  if (typeof url !== "string" || !isRecord(profile) || !only(profile, ["profileId", "incognito"])) return refused("params_not_allowed");
  const profileId = profile["profileId"];
  const incognito = profile["incognito"];
  const named = typeof profileId === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(profileId);
  if ((profileId !== undefined && !named) || (incognito !== undefined && typeof incognito !== "boolean")) return refused("params_not_allowed");
  if (!(named && incognito !== true) && !(profileId === undefined && incognito === true)) return refused("params_not_allowed");
  const opened = await port.openAgentTab({ requestId: id, url, deadlineAt: deadline, profile: incognito === true ? { incognito: true } : { profileId: profileId as string } });
  if ("kind" in opened) return opened.kind === "refused" ? refused(opened.reason) : { kind: "unknown", reason: opened.reason };
  return { opened };
}

export async function serveLeapfrogOp(input: {
  readonly port: AutomationPort;
  readonly op: string;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly maxReplyBytes: number;
}): Promise<ScreenTabOutcome> {
  const { port, op, id, tabRef, request, deadline, maxReplyBytes } = input;
  switch (op) {
    case "clear_storage": {
      const kinds = parseStorageKinds(request["storages"]);
      if (kinds === null) return refused("params_not_allowed");
      if (typeof port.clearStorage !== "function") return refused("unsupported_op");
      const result = await port.clearStorage(id, tabRef, kinds, { deadlineAt: deadline });
      const base = outcomeOf(result.receipt);
      return base.kind === "ok" && result.origin ? { ...base, value: { cleared: kinds, origin: result.origin } } : base;
    }
    case "wait_for_function": {
      const expression = request["expression"];
      const timeoutMs = request["timeoutMs"] ?? 15_000;
      const pollingMs = request["pollingMs"] ?? 100;
      if (typeof expression !== "string" || expression.length === 0 || expression.length > 16_384 || !intIn(timeoutMs, 0, 30_000) || !intIn(pollingMs, 50, 2_000)) return refused("params_not_allowed");
      if (typeof port.waitForFunction !== "function") return refused("unsupported_op");
      return valueOrRefusal(await port.waitForFunction(tabRef, expression, { timeoutMs, pollingMs, deadlineAt: deadline }), maxReplyBytes);
    }
    case "dom_settle": {
      const quietMs = request["quietMs"] ?? DOM_SETTLE_DEFAULTS.quietMs;
      const noisyCeilingMs = request["noisyCeilingMs"] ?? DOM_SETTLE_DEFAULTS.noisyCeilingMs;
      const timeoutMs = request["timeoutMs"] ?? DOM_SETTLE_DEFAULTS.timeoutMs;
      if (!intIn(quietMs, ...DOM_SETTLE_BOUNDS.quietMs) || !intIn(noisyCeilingMs, ...DOM_SETTLE_BOUNDS.noisyCeilingMs) || !intIn(timeoutMs, ...DOM_SETTLE_BOUNDS.timeoutMs)) return refused("params_not_allowed");
      if (quietMs > Math.min(noisyCeilingMs, timeoutMs)) return refused("params_not_allowed");
      if (typeof port.domSettle !== "function") return refused("unsupported_op");
      const result = await port.domSettle(tabRef, { quietMs, noisyCeilingMs, timeoutMs }, { deadlineAt: deadline });
      return "kind" in result ? refused(result.reason) : { kind: "ok", value: result };
    }
    case "wait_for_download": {
      const { filename, urlIncludes } = request;
      const timeoutMs = request["timeoutMs"] ?? 30_000;
      if ((filename !== undefined && !text(filename, 256)) || (urlIncludes !== undefined && !text(urlIncludes, 256)) || !intIn(timeoutMs, 0, 120_000)) return refused("params_not_allowed");
      if (typeof port.waitForDownload !== "function") return refused("unsupported_op");
      const query = { timeoutMs, ...(filename !== undefined ? { filename: filename as string } : {}), ...(urlIncludes !== undefined ? { urlIncludes: urlIncludes as string } : {}) };
      return valueOrRefusal(await port.waitForDownload(tabRef, query, { deadlineAt: deadline }), maxReplyBytes);
    }
    case "pdf": {
      const options = parsePdfOptions(request["pdf"] ?? {});
      if (options === null) return refused("params_not_allowed");
      if (typeof port.printPdf !== "function") return refused("unsupported_op");
      return valueOrRefusal(await port.printPdf(tabRef, options, { deadlineAt: deadline }), maxReplyBytes, "image_too_large");
    }
    case "export_har": {
      const query = request["query"] ?? {};
      if (!isRecord(query) || !only(query, ["url", "limit"]) || (query["url"] !== undefined && !text(query["url"], 256)) || (query["limit"] !== undefined && !intIn(query["limit"], 1, 200))) return refused("params_not_allowed");
      if (typeof port.exportHar !== "function") return refused("unsupported_op");
      const read = await port.exportHar(tabRef, { ...(query["url"] !== undefined ? { url: query["url"] as string } : {}), ...(query["limit"] !== undefined ? { limit: query["limit"] as number } : {}) });
      if ("kind" in read) return refused(read.reason);
      const entries = [...read.value.har.log.entries];
      let value = { ...read.value, truncated: false };
      while (bytes(value) > maxReplyBytes && entries.length > 0) {
        entries.splice(0, Math.ceil(entries.length / 8));
        value = { ...read.value, har: { log: { ...read.value.har.log, entries: [...entries] } }, truncated: true };
      }
      return bytes(value) <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
    }
    case "route": {
      const spec = parseRouteSpec(request["route"]);
      if (spec === null) return refused("params_not_allowed");
      if (typeof port.routeTab !== "function") return refused("unsupported_op");
      const result = await port.routeTab(id, tabRef, spec, { deadlineAt: deadline });
      const base = outcomeOf(result.receipt);
      return base.kind === "ok" ? { ...base, value: { routes: result.routes ?? 0 } } : base;
    }
    case "unroute": {
      const pattern = request["pattern"];
      if (pattern !== undefined && !text(pattern, 512)) return refused("params_not_allowed");
      if (typeof port.unrouteTab !== "function") return refused("unsupported_op");
      const result = await port.unrouteTab(id, tabRef, pattern as string | undefined, { deadlineAt: deadline });
      const base = outcomeOf(result.receipt);
      return base.kind === "ok" ? { ...base, value: { routes: result.routes ?? 0, ...(result.clearPending ? { clearPending: true } : {}) } } : base;
    }
    default:
      return serveStateHandoffOp(input);
  }
}

async function serveStateHandoffOp(input: {
  readonly port: AutomationPort;
  readonly op: string;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly maxReplyBytes: number;
}): Promise<ScreenTabOutcome> {
  const { port, op, id, tabRef, request, deadline, maxReplyBytes } = input;
  if (op === "export_browser_state") {
    const consent = parseConsentScope(request["consent"]);
    if (consent === null) return refused("params_not_allowed");
    if (typeof port.exportBrowserState !== "function") return refused("unsupported_op");
    return valueOrRefusal(await port.exportBrowserState(tabRef, consent), maxReplyBytes);
  }
  if (op === "import_browser_state") {
    const consent = parseConsentScope(request["consent"]);
    const payload = parseStatePayload(request["payload"]);
    const nav = request["navigateUrl"];
    if (consent === null || payload === null || (nav !== undefined && !text(nav, 2048))) return refused("params_not_allowed");
    if (typeof port.importBrowserState !== "function") return refused("unsupported_op");
    const result = await port.importBrowserState(id, tabRef, consent, payload, {
      ...(nav !== undefined ? { navigateUrl: nav as string } : {}),
      deadlineAt: deadline,
    });
    const base = outcomeOf(result.receipt);
    return base.kind === "ok" && result.value !== undefined ? { ...base, value: result.value } : base;
  }
  return refused("unsupported_op");
}

function parseConsentScope(raw: unknown): BrowserStateConsentScope | null {
  if (!isRecord(raw)) return null;
  const consentId = raw["consentId"];
  const allowedOrigins = raw["allowedOrigins"];
  const includeCookies = raw["includeCookies"];
  const includeStorage = raw["includeStorage"];
  const expiresAtMs = raw["expiresAtMs"];
  if (
    !text(consentId, 128) ||
    !Array.isArray(allowedOrigins) ||
    allowedOrigins.length === 0 ||
    allowedOrigins.length > 64 ||
    !allowedOrigins.every((o) => text(o, 256)) ||
    typeof includeCookies !== "boolean" ||
    typeof includeStorage !== "boolean" ||
    typeof expiresAtMs !== "number" ||
    !Number.isFinite(expiresAtMs)
  ) {
    return null;
  }
  return { consentId, allowedOrigins: allowedOrigins as string[], includeCookies, includeStorage, expiresAtMs };
}

function parseStatePayload(raw: unknown): BrowserStatePayload | null {
  if (!isRecord(raw) || !Array.isArray(raw["cookies"]) || !Array.isArray(raw["storage"])) return null;
  return {
    cookies: raw["cookies"] as BrowserStatePayload["cookies"],
    storage: raw["storage"] as BrowserStatePayload["storage"],
  };
}
