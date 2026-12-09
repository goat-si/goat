// tab.exportHar() (Browser 4.1, 2026-12-09): a HAR 1.2 log built ONLY from the #4816 network record, which is already
// scrubbed: urls without credentials, query values or fragments; header values only from the safe allowlist (every other
// header is listed by name with the value "[redacted]"); no cookies, no request or response bodies. The caller then
// passes the whole log through the thread's masking session.
import type { HttpEntry } from "./AutomationNetworkRecorder.ts";

export const HAR_REDACTED = "[redacted]";

export interface HarLog {
  readonly log: {
    readonly version: "1.2";
    readonly creator: { readonly name: "GOAT"; readonly version: "browser-4.1" };
    readonly pages: ReadonlyArray<never>;
    readonly entries: ReadonlyArray<HarEntry>;
    readonly comment: string;
  };
}

interface HarHeader { readonly name: string; readonly value: string }

export interface HarEntry {
  readonly startedDateTime: string;
  readonly time: number;
  readonly request: {
    readonly method: string; readonly url: string; readonly httpVersion: string;
    readonly cookies: ReadonlyArray<never>; readonly headers: ReadonlyArray<HarHeader>;
    readonly queryString: ReadonlyArray<HarHeader>; readonly headersSize: -1; readonly bodySize: -1;
  };
  readonly response: {
    readonly status: number; readonly statusText: string; readonly httpVersion: string;
    readonly cookies: ReadonlyArray<never>; readonly headers: ReadonlyArray<HarHeader>;
    readonly content: { readonly size: number; readonly mimeType: string; readonly comment?: string };
    readonly redirectURL: ""; readonly headersSize: -1; readonly bodySize: number;
  };
  readonly cache: Record<string, never>;
  readonly timings: { readonly send: 0; readonly wait: number; readonly receive: 0 };
  readonly _resourceType: string;
  readonly _fromCache?: boolean;
  readonly _failed?: string;
}

function harHeaders(safe: HttpEntry["requestHeaders"] | undefined): HarHeader[] {
  if (!safe) return [];
  const out: HarHeader[] = Object.entries(safe.values).map(([name, value]) => ({ name, value }));
  for (const name of safe.names) out.push({ name, value: HAR_REDACTED });
  return out;
}

/** Query parameter names of an already scrubbed url (their values were removed by the recorder). */
function queryNames(url: string): HarHeader[] {
  try {
    return [...new URL(url).searchParams.keys()].slice(0, 64).map((name) => ({ name, value: "" }));
  } catch {
    return [];
  }
}

export function buildHar(entries: ReadonlyArray<HttpEntry>, epochOffsetMs: number): HarLog {
  return {
    log: {
      version: "1.2",
      creator: { name: "GOAT", version: "browser-4.1" },
      pages: [],
      comment: "Recorded by GOAT's browser: query values, cookies, bodies and non-allowlisted header values are removed.",
      entries: entries.map((entry): HarEntry => {
        const duration = Math.max(0, Math.round(entry.durationMs ?? 0));
        return {
          startedDateTime: new Date(Math.round(entry.startedAt + epochOffsetMs)).toISOString(),
          time: duration,
          request: {
            method: entry.method, url: entry.url, httpVersion: "HTTP/1.1", cookies: [],
            headers: harHeaders(entry.requestHeaders), queryString: queryNames(entry.url), headersSize: -1, bodySize: -1,
          },
          response: {
            status: entry.status ?? 0, statusText: "", httpVersion: "HTTP/1.1", cookies: [],
            headers: harHeaders(entry.responseHeaders),
            content: { size: entry.encodedBytes ?? 0, mimeType: entry.mimeType ?? "", comment: "body not recorded" },
            redirectURL: "", headersSize: -1, bodySize: entry.encodedBytes ?? -1,
          },
          cache: {},
          timings: { send: 0, wait: duration, receive: 0 },
          _resourceType: entry.resourceType,
          ...(entry.fromCache ? { _fromCache: true } : {}),
          ...(entry.failed !== undefined ? { _failed: entry.failed } : entry.canceled ? { _failed: "canceled" } : {}),
        };
      }),
    },
  };
}
