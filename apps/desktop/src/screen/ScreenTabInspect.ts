// tab.network, tab.wsFrames and tab.analyze (2026-12-09): request checks, serving through the automation port, and the
// one-call site analysis built from the port's redacted snapshot. The record itself and every debugger call live in
// ../preview/automation (AutomationNetworkRecorder.ts, AutomationInspectActions.ts).
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import type { HttpEntry, NetworkQuery, WsEntry, WsQuery } from "../preview/automation/AutomationNetworkRecorder.ts";
import type { SiteSnapshot } from "../preview/automation/AutomationInspectActions.ts";
import { isRefusal, refused, type ScreenTabOutcome } from "./ScreenTabVerify.ts";

export const INSPECT_LIMIT_MAX = 200;
const MAX_FILTER_CHARS = 256;
const MAX_HOSTS = 20;
const MAX_PATHS_PER_HOST = 20;
const MAX_FAILURE_SAMPLES = 10;
const RESOURCE_TYPES: ReadonlySet<string> = new Set(["document", "stylesheet", "image", "media", "font", "script", "xhr", "fetch", "event_source", "websocket", "manifest", "ping", "preflight", "other"]);
const NETWORK_KEYS: ReadonlySet<string> = new Set(["url", "method", "status", "resourceType", "failedOnly", "limit"]);
const WS_KEYS: ReadonlySet<string> = new Set(["url", "direction", "limit"]);

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value) && Object.getPrototypeOf(value) === Object.prototype;
const filterText = (value: unknown): value is string =>
  typeof value === "string" && value.length > 0 && value.length <= MAX_FILTER_CHARS && !/[\u0000-\u001f\u007f]/.test(value);
const limitOk = (value: unknown) => value === undefined || (Number.isSafeInteger(value) && (value as number) >= 1 && (value as number) <= INSPECT_LIMIT_MAX);

/** The checked network filters (the contract's bounds again), or null. */
export function parseNetworkQuery(raw: unknown): NetworkQuery | null {
  if (!isPlainObject(raw) || Object.keys(raw).some((key) => !NETWORK_KEYS.has(key))) return null;
  const { url, method, status, resourceType, failedOnly, limit } = raw;
  if (url !== undefined && !filterText(url)) return null;
  if (method !== undefined && (typeof method !== "string" || !/^[A-Za-z]{1,16}$/.test(method))) return null;
  if (status !== undefined && (!Number.isSafeInteger(status) || (status as number) < 100 || (status as number) > 599)) return null;
  if (resourceType !== undefined && (typeof resourceType !== "string" || !RESOURCE_TYPES.has(resourceType))) return null;
  if (failedOnly !== undefined && typeof failedOnly !== "boolean") return null;
  if (!limitOk(limit)) return null;
  return {
    ...(url !== undefined ? { url: url as string } : {}),
    ...(method !== undefined ? { method: method as string } : {}),
    ...(status !== undefined ? { status: status as number } : {}),
    ...(resourceType !== undefined ? { resourceType: resourceType as string } : {}),
    ...(failedOnly !== undefined ? { failedOnly: failedOnly as boolean } : {}),
    ...(limit !== undefined ? { limit: limit as number } : {}),
  };
}

export function parseWsQuery(raw: unknown): WsQuery | null {
  if (!isPlainObject(raw) || Object.keys(raw).some((key) => !WS_KEYS.has(key))) return null;
  const { url, direction, limit } = raw;
  if (url !== undefined && !filterText(url)) return null;
  if (direction !== undefined && direction !== "sent" && direction !== "received") return null;
  if (!limitOk(limit)) return null;
  return {
    ...(url !== undefined ? { url: url as string } : {}),
    ...(direction !== undefined ? { direction: direction as "sent" | "received" } : {}),
    ...(limit !== undefined ? { limit: limit as number } : {}),
  };
}

const bytes = (value: unknown) => Buffer.byteLength(JSON.stringify(value), "utf8");

/** Entries cut from the oldest until the reply fits; truncated says so. */
function fitEntries<T>(entries: ReadonlyArray<T>, extra: Record<string, unknown>, maxBytes: number): Record<string, unknown> {
  let kept = [...entries];
  let value: Record<string, unknown> = { entries: kept, ...extra, truncated: false };
  while (kept.length > 0 && bytes(value) > maxBytes) {
    kept = kept.slice(Math.ceil(kept.length / 8));
    value = { entries: kept, ...extra, truncated: true };
  }
  return value;
}

interface InspectOpInput {
  readonly port: AutomationPort;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly maxReplyBytes: number;
}

export async function serveNetworkOp({ port, tabRef, request, maxReplyBytes }: InspectOpInput): Promise<ScreenTabOutcome> {
  const query = parseNetworkQuery(request["query"]);
  if (query === null) return refused("params_not_allowed");
  if (typeof port.networkLog !== "function") return refused("unsupported_op");
  const read = await port.networkLog(tabRef, query);
  if (isRefusal(read)) return refused(read.reason);
  const { entries, matched, dropped } = read.value;
  const value = fitEntries(entries, { matched, dropped }, maxReplyBytes);
  return bytes(value) <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
}

export async function serveWsFramesOp({ port, tabRef, request, maxReplyBytes }: InspectOpInput): Promise<ScreenTabOutcome> {
  const query = parseWsQuery(request["query"]);
  if (query === null) return refused("params_not_allowed");
  if (typeof port.wsFrames !== "function") return refused("unsupported_op");
  const read = await port.wsFrames(tabRef, query);
  if (isRefusal(read)) return refused(read.reason);
  const { entries, matched, dropped } = read.value;
  const value = fitEntries(entries, { matched, dropped }, maxReplyBytes);
  return bytes(value) <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
}

export async function serveAnalyzeOp({ port, tabRef, request, maxReplyBytes }: InspectOpInput): Promise<ScreenTabOutcome> {
  if (Object.keys(request).some((key) => key !== "op" && key !== "tabRef")) return refused("params_not_allowed");
  if (typeof port.siteSnapshot !== "function") return refused("unsupported_op");
  const snapshot = await port.siteSnapshot(tabRef);
  if (isRefusal(snapshot)) return refused(snapshot.reason);
  const value = buildSiteAnalysis(snapshot.value);
  return bytes(value) <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
}

const ID_SEGMENT = /^(?:\d+|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{16,}|[A-Za-z0-9_-]{24,})$/i;

/** A path with id-like segments folded to :id, so /users/42 and /users/43 are one endpoint. */
export function endpointPath(pathname: string): string {
  return pathname
    .split("/")
    .map((segment) => (ID_SEGMENT.test(segment) ? ":id" : segment))
    .join("/");
}

const API_TYPES: ReadonlySet<string> = new Set(["xhr", "fetch", "event_source", "preflight"]);

interface EndpointGroup {
  host: string;
  paths: Map<string, { methods: Set<string>; statuses: Set<number>; count: number; failed: number }>;
}

function groupEndpoints(entries: ReadonlyArray<HttpEntry>, graphql: boolean): Array<Record<string, unknown>> {
  const hosts = new Map<string, EndpointGroup>();
  for (const entry of entries) {
    if (!API_TYPES.has(entry.resourceType)) continue;
    let url: URL;
    try { url = new URL(entry.url); } catch { continue; }
    if (/graphql/i.test(url.pathname) !== graphql) continue;
    const group = hosts.get(url.host) ?? (hosts.size < MAX_HOSTS ? { host: url.host, paths: new Map() } : undefined);
    if (!group) continue;
    hosts.set(url.host, group);
    const key = endpointPath(url.pathname);
    const path = group.paths.get(key) ?? (group.paths.size < MAX_PATHS_PER_HOST ? { methods: new Set<string>(), statuses: new Set<number>(), count: 0, failed: 0 } : undefined);
    if (!path) continue;
    group.paths.set(key, path);
    path.count += 1;
    path.methods.add(entry.method);
    if (entry.status !== undefined) path.statuses.add(entry.status);
    if (entry.failed !== undefined || (entry.status ?? 0) >= 400) path.failed += 1;
  }
  return [...hosts.values()].map((group) => ({
    host: group.host,
    paths: [...group.paths.entries()].map(([path, info]) => ({
      path,
      methods: [...info.methods].sort(),
      statuses: [...info.statuses].sort((a, b) => a - b),
      count: info.count,
      ...(info.failed > 0 ? { failed: info.failed } : {}),
    })),
  }));
}

function webSockets(frames: ReadonlyArray<WsEntry>): Array<Record<string, unknown>> {
  const sockets = new Map<string, { sent: number; received: number; open: boolean }>();
  for (const frame of frames) {
    const socket = sockets.get(frame.url) ?? { sent: 0, received: 0, open: false };
    sockets.set(frame.url, socket);
    if (frame.kind === "open" || frame.kind === "handshake") socket.open = true;
    if (frame.kind === "closed") socket.open = false;
    if (frame.direction === "sent") socket.sent += 1;
    if (frame.direction === "received") socket.received += 1;
  }
  return [...sockets.entries()].slice(0, MAX_HOSTS).map(([url, info]) => ({ url, ...info }));
}

/** The one-call site analysis: page, timing, endpoints, failures, resource totals, DOM, storage key names, emulation. */
export function buildSiteAnalysis(snapshot: SiteSnapshot): Record<string, unknown> {
  const failures = snapshot.http.filter((entry) => entry.failed !== undefined || (entry.status ?? 0) >= 400);
  const byType: Record<string, number> = {};
  let encodedBytes = 0;
  for (const entry of snapshot.http) {
    byType[entry.resourceType] = (byType[entry.resourceType] ?? 0) + 1;
    encodedBytes += entry.encodedBytes ?? 0;
  }
  const probe = snapshot.probe;
  return {
    page: snapshot.page,
    timing: probe?.timing ?? null,
    endpoints: {
      rest: groupEndpoints(snapshot.http, false),
      graphql: groupEndpoints(snapshot.http, true),
      websocket: webSockets(snapshot.ws),
    },
    requests: { recorded: snapshot.http.length, dropped: snapshot.httpDropped, byType, encodedBytes },
    failures: {
      count: failures.length,
      samples: failures.slice(-MAX_FAILURE_SAMPLES).map((entry) => ({
        method: entry.method,
        url: entry.url,
        ...(entry.status !== undefined ? { status: entry.status } : {}),
        ...(entry.failed !== undefined ? { error: entry.failed } : {}),
      })),
    },
    consoleErrors: snapshot.consoleErrors,
    dom: probe?.dom ?? null,
    storageKeys: probe?.storage ?? null,
    emulation: snapshot.emulation ?? {},
    ...(snapshot.probeSkipped !== undefined ? { probeSkipped: snapshot.probeSkipped } : {}),
  };
}
