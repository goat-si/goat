// An agent tab's HTTP and WebSocket record for tab.network / tab.wsFrames / tab.analyze (2026-12-09), fed by the log
// collector's debugger events (AutomationPorts.ts startLogs). Bounded and redacted when recorded: URLs keep no
// credentials, query values or fragment (scrubLogUrl, as logs); only safe header values are kept, other headers by
// name; no request or response body is ever read (Network.enable keeps zero body buffers); WebSocket text previews are
// cut and scrubbed. Readers still pass every reply through the thread's masking session (page secret values).
import { redactDiagnosticText } from "@goat2/secret-redaction";
import { scrubCdpPayload } from "./cdpPayloadScrub.ts";
import { HTTP_METHODS, scrubLogUrl } from "./Observation.ts";

export const HTTP_RING = 200;
export const WS_RING = 200;
export const MAX_TRACKED = 512;
export const MAX_SOCKETS = 64;
export const WS_PREVIEW_CHARS = 256;
export const MAX_HEADER_NAMES = 32;
export const DEFAULT_READ_LIMIT = 50;
const MAX_HEADER_VALUE_CHARS = 256;
const MAX_TEXT_CHARS = 200;
/** Raw text looked at for a preview: the cut plus room so a scrubber never sees half a token. */
const PREVIEW_LOOKAHEAD = 256;

/** Headers whose values are shown; every other header is listed by name only. */
export const SAFE_HEADER_VALUES: ReadonlySet<string> = new Set([
  "content-type",
  "content-length",
  "content-encoding",
  "cache-control",
  "access-control-allow-origin",
  "server",
]);

const RESOURCE_TYPES: Readonly<Record<string, string>> = {
  Document: "document",
  Stylesheet: "stylesheet",
  Image: "image",
  Media: "media",
  Font: "font",
  Script: "script",
  XHR: "xhr",
  Fetch: "fetch",
  EventSource: "event_source",
  WebSocket: "websocket",
  Manifest: "manifest",
  Ping: "ping",
  Preflight: "preflight",
};

export interface SafeHeaders {
  readonly values: Readonly<Record<string, string>>;
  readonly names: ReadonlyArray<string>;
}

export interface HttpEntry {
  readonly seq: number;
  readonly url: string;
  readonly method: string;
  resourceType: string;
  readonly startedAt: number;
  status?: number;
  mimeType?: string;
  fromCache?: boolean;
  failed?: string;
  canceled?: boolean;
  durationMs?: number;
  encodedBytes?: number;
  readonly requestHeaders: SafeHeaders;
  responseHeaders?: SafeHeaders;
}

export interface WsEntry {
  readonly seq: number;
  readonly url: string;
  readonly kind: "open" | "handshake" | "frame" | "error" | "closed";
  readonly at: number;
  readonly direction?: "sent" | "received";
  readonly opcode?: number;
  readonly size?: number;
  readonly preview?: string;
  readonly status?: number;
  readonly error?: string;
}

export interface NetworkQuery {
  readonly url?: string;
  readonly method?: string;
  readonly status?: number;
  readonly resourceType?: string;
  readonly failedOnly?: boolean;
  readonly limit?: number;
}

export interface WsQuery {
  readonly url?: string;
  readonly direction?: "sent" | "received";
  readonly limit?: number;
}

export interface NetworkRecorder {
  feed(method: string, params: unknown, now: number): void;
  http(query?: NetworkQuery): { readonly entries: ReadonlyArray<HttpEntry>; readonly dropped: number; readonly matched: number };
  ws(query?: WsQuery): { readonly entries: ReadonlyArray<WsEntry>; readonly dropped: number; readonly matched: number };
}

const cut = (text: string, max: number) => (text.length > max ? text.slice(0, max) : text);

/** The Network events feed() records; every other event is ignored before any scrub work. */
const RECORDED_EVENTS: ReadonlySet<string> = new Set([
  "Network.requestWillBeSent",
  "Network.responseReceived",
  "Network.loadingFinished",
  "Network.loadingFailed",
  "Network.webSocketCreated",
  "Network.webSocketHandshakeResponseReceived",
  "Network.webSocketFrameSent",
  "Network.webSocketFrameReceived",
  "Network.webSocketFrameError",
  "Network.webSocketClosed",
]);

/** A URL fit to record: http(s)/ws(s) scrubbed like a log URL; any other scheme (data:, blob:) only by its scheme. */
export function recordableUrl(raw: unknown): string {
  if (typeof raw !== "string") return "";
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(raw)?.[1]?.toLowerCase();
  if (scheme === undefined) return "";
  if (scheme !== "http" && scheme !== "https" && scheme !== "ws" && scheme !== "wss") return scheme + ":";
  return scrubLogUrl(raw);
}

const HEADER_NAME = /^[a-z0-9!#$%&'*+.^_\x60|~-]{1,64}$/;

/** Allowlisted header values (cut), every other header by name only (sorted, capped). */
export function safeHeaders(raw: unknown): SafeHeaders {
  const values: Record<string, string> = {};
  const names = new Set<string>();
  if (raw !== null && typeof raw === "object" && !Array.isArray(raw)) {
    for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
      const name = key.toLowerCase();
      if (!HEADER_NAME.test(name)) continue;
      if (SAFE_HEADER_VALUES.has(name) && typeof value === "string") values[name] = cut(value, MAX_HEADER_VALUE_CHARS);
      else names.add(name);
    }
  }
  return { values, names: [...names].sort().slice(0, MAX_HEADER_NAMES) };
}

const SENSITIVE_KEY = "(?:[a-z0-9_.-]*(?:token|secret|passw(?:or)?d|passwd|auth|session|cookie|api[_-]?key|credential|otp|signature|sig|private)[a-z0-9_.-]*)";
const SENSITIVE_KEY_NAME = new RegExp("^" + SENSITIVE_KEY + "$", "i");
/** A sensitive key in text that is not JSON: everything after its first one is dropped. */
const SENSITIVE_MARKER = new RegExp("[\"']?\\b" + SENSITIVE_KEY + "[\"']?\\s*[:=]", "i");
/** JSON payloads up to this size are parsed and redacted by key at any depth. */
const MAX_PREVIEW_PARSE_CHARS = 65_536;
const MAX_REDACT_DEPTH = 32;
const PAIR_SENSITIVE = new RegExp("(\\b" + SENSITIVE_KEY + "=)[^&\\s\"']+", "gi");
const BEARER = /\b(Bearer|Basic)\s+[A-Za-z0-9._~+/-]+=*/gi;
const JWT = /\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*/g;

/** Every value under a sensitive key, at any depth (objects and arrays alike), replaced. */
function redactJsonKeys(value: unknown, depth: number): unknown {
  if (depth > MAX_REDACT_DEPTH) return "[redacted]";
  if (Array.isArray(value)) return value.map((item) => redactJsonKeys(item, depth + 1));
  if (value === null || typeof value !== "object") return value;
  const out: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
    out[key] = SENSITIVE_KEY_NAME.test(key) ? "[redacted]" : redactJsonKeys(item, depth + 1);
  }
  return out;
}

/**
 * A WebSocket text preview, fail closed: a JSON payload is parsed and every value under a sensitive key (any depth)
 * replaced; other text is cut right after its first sensitive key. Then key=value pairs, bearer/basic credentials, JWTs
 * and the secret-redaction ruleset are scrubbed, and the result is cut.
 */
export function redactPreview(text: string): string {
  let out: string | null = null;
  const start = text.trimStart()[0];
  if (text.length <= MAX_PREVIEW_PARSE_CHARS && (start === "{" || start === "[")) {
    try {
      out = JSON.stringify(redactJsonKeys(JSON.parse(text) as unknown, 0));
    } catch {
      out = null;
    }
  }
  if (out === null) {
    const head = cut(text, WS_PREVIEW_CHARS + PREVIEW_LOOKAHEAD);
    const marker = SENSITIVE_MARKER.exec(head);
    out = marker ? head.slice(0, marker.index + marker[0].length) + "[redacted]" : head;
  }
  const scrubbed = redactDiagnosticText(
    cut(out, WS_PREVIEW_CHARS + PREVIEW_LOOKAHEAD)
      .replace(PAIR_SENSITIVE, "$1[redacted]")
      .replace(BEARER, "$1 [redacted]")
      .replace(JWT, "[redacted]"),
  );
  return cut(scrubbed, WS_PREVIEW_CHARS);
}

function newestMatching<T>(ring: ReadonlyArray<T>, match: (entry: T) => boolean, limit: number | undefined): { entries: T[]; matched: number } {
  const all = ring.filter(match);
  const take = Math.max(1, Math.min(limit ?? DEFAULT_READ_LIMIT, HTTP_RING));
  return { entries: all.slice(-take), matched: all.length };
}

export function createNetworkRecorder(): NetworkRecorder {
  const httpRing: HttpEntry[] = [];
  const wsRing: WsEntry[] = [];
  const inflight = new Map<string, { entry: HttpEntry; startMono?: number }>();
  const sockets = new Map<string, string>();
  let seq = 0;
  let httpDropped = 0;
  let wsDropped = 0;

  const pushHttp = (entry: HttpEntry) => {
    httpRing.push(entry);
    if (httpRing.length > HTTP_RING) {
      httpRing.shift();
      httpDropped += 1;
    }
  };
  const pushWs = (entry: Omit<WsEntry, "seq">) => {
    seq += 1;
    wsRing.push({ seq, ...entry });
    if (wsRing.length > WS_RING) {
      wsRing.shift();
      wsDropped += 1;
    }
  };
  const track = (requestId: string, value: { entry: HttpEntry; startMono?: number }) => {
    inflight.set(requestId, value);
    if (inflight.size > MAX_TRACKED) inflight.delete(inflight.keys().next().value as string);
  };
  const finish = (requestId: string, p: Record<string, unknown>) => {
    const tracked = inflight.get(requestId);
    inflight.delete(requestId);
    if (!tracked) return undefined;
    if (typeof p["timestamp"] === "number" && tracked.startMono !== undefined) {
      tracked.entry.durationMs = Math.max(0, Math.round((p["timestamp"] - tracked.startMono) * 1000));
    }
    return tracked.entry;
  };

  return {
    feed(method, params, now) {
      if (!RECORDED_EVENTS.has(method)) return;
      // Cookie and credential fields never enter the record, at any depth this reader could walk.
      const p = (scrubCdpPayload(params ?? {}) ?? {}) as Record<string, unknown>;
      const requestId = typeof p["requestId"] === "string" ? p["requestId"] : null;
      if (requestId === null) return;
      switch (method) {
        case "Network.requestWillBeSent": {
          const redirect = p["redirectResponse"] as { status?: unknown; headers?: unknown } | undefined;
          if (redirect) {
            const previous = finish(requestId, p);
            if (previous && typeof redirect.status === "number") {
              previous.status = redirect.status;
              previous.responseHeaders = safeHeaders(redirect.headers);
            }
          }
          const request = (p["request"] ?? {}) as { url?: unknown; method?: unknown; headers?: unknown };
          const url = recordableUrl(request.url);
          if (url === "") return;
          const verb = typeof request.method === "string" ? request.method.toUpperCase() : "GET";
          seq += 1;
          const entry: HttpEntry = {
            seq,
            url,
            method: HTTP_METHODS.has(verb) ? verb : "OTHER",
            resourceType: RESOURCE_TYPES[String(p["type"])] ?? "other",
            startedAt: now,
            requestHeaders: safeHeaders(request.headers),
          };
          pushHttp(entry);
          track(requestId, { entry, ...(typeof p["timestamp"] === "number" ? { startMono: p["timestamp"] } : {}) });
          return;
        }
        case "Network.responseReceived": {
          const tracked = inflight.get(requestId);
          if (!tracked) return;
          const response = (p["response"] ?? {}) as Record<string, unknown>;
          if (typeof response["status"] === "number") tracked.entry.status = response["status"];
          if (typeof response["mimeType"] === "string") tracked.entry.mimeType = cut(response["mimeType"], 128);
          if (response["fromDiskCache"] === true || response["fromServiceWorker"] === true) tracked.entry.fromCache = true;
          tracked.entry.responseHeaders = safeHeaders(response["headers"]);
          if (typeof p["type"] === "string" && RESOURCE_TYPES[p["type"]]) tracked.entry.resourceType = RESOURCE_TYPES[p["type"]] as string;
          return;
        }
        case "Network.loadingFinished": {
          const entry = finish(requestId, p);
          if (entry && typeof p["encodedDataLength"] === "number") entry.encodedBytes = Math.round(p["encodedDataLength"]);
          return;
        }
        case "Network.loadingFailed": {
          const entry = finish(requestId, p);
          if (!entry) return;
          entry.failed = cut(redactDiagnosticText(String(p["errorText"] ?? "failed")), MAX_TEXT_CHARS);
          if (p["canceled"] === true) entry.canceled = true;
          return;
        }
        case "Network.webSocketCreated": {
          const url = recordableUrl(p["url"]);
          if (url === "") return;
          sockets.set(requestId, url);
          if (sockets.size > MAX_SOCKETS) sockets.delete(sockets.keys().next().value as string);
          pushWs({ url, kind: "open", at: now });
          return;
        }
        case "Network.webSocketHandshakeResponseReceived": {
          const url = sockets.get(requestId);
          const status = ((p["response"] ?? {}) as { status?: unknown }).status;
          if (url !== undefined) pushWs({ url, kind: "handshake", at: now, ...(typeof status === "number" ? { status } : {}) });
          return;
        }
        case "Network.webSocketFrameSent":
        case "Network.webSocketFrameReceived": {
          const url = sockets.get(requestId);
          if (url === undefined) return;
          const frame = (p["response"] ?? {}) as { opcode?: unknown; payloadData?: unknown };
          const opcode = typeof frame.opcode === "number" ? frame.opcode : undefined;
          const payload = typeof frame.payloadData === "string" ? frame.payloadData : "";
          const size = opcode === 1 ? Buffer.byteLength(payload, "utf8") : Math.floor((payload.length * 3) / 4);
          pushWs({
            url,
            kind: "frame",
            at: now,
            direction: method === "Network.webSocketFrameSent" ? "sent" : "received",
            ...(opcode !== undefined ? { opcode } : {}),
            size,
            ...(opcode === 1 && payload.length > 0 ? { preview: redactPreview(payload) } : {}),
          });
          return;
        }
        case "Network.webSocketFrameError": {
          const url = sockets.get(requestId);
          if (url !== undefined) pushWs({ url, kind: "error", at: now, error: cut(redactDiagnosticText(String(p["errorMessage"] ?? "error")), MAX_TEXT_CHARS) });
          return;
        }
        case "Network.webSocketClosed": {
          const url = sockets.get(requestId);
          sockets.delete(requestId);
          if (url !== undefined) pushWs({ url, kind: "closed", at: now });
          return;
        }
        default:
          return;
      }
    },
    http(query = {}) {
      const method = query.method?.toUpperCase();
      const { entries, matched } = newestMatching(
        httpRing,
        (entry) =>
          (query.url === undefined || entry.url.includes(query.url)) &&
          (method === undefined || entry.method === method) &&
          (query.status === undefined || entry.status === query.status) &&
          (query.resourceType === undefined || entry.resourceType === query.resourceType) &&
          (query.failedOnly !== true || entry.failed !== undefined || (entry.status ?? 0) >= 400),
        query.limit,
      );
      return { entries: entries.map((entry) => structuredClone(entry)), dropped: httpDropped, matched };
    },
    ws(query = {}) {
      const { entries, matched } = newestMatching(
        wsRing,
        (entry) =>
          (query.url === undefined || entry.url.includes(query.url)) &&
          (query.direction === undefined || entry.direction === query.direction),
        query.limit,
      );
      return { entries: entries.map((entry) => ({ ...entry })), dropped: wsDropped, matched };
    },
  };
}
