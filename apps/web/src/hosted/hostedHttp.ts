// ART-UX (owner 2026-12-08): the hosted web's HTTP to the connected host over its E2EE Pen session (HostedPenTransport
// httpFetch). HostProvider registers the source when it runs hosted; everywhere else there is none, and callers use
// the host's own HTTP origin (hostHttpBase) as before.

/** The Pen service origin requests to the host are made against (hostedPenTransport.ts PEN_SERVICE_HTTP_ORIGIN). */
export const HOSTED_HTTP_ORIGIN = "http://goat2.pen";

export interface HostedHttp {
  readonly fetch: typeof fetch;
  readonly base: string;
}

let source: (() => typeof fetch | null) | null = null;

/** Registered once by HostProvider for the hosted browser workspace; null clears it (tests). */
export function setHostedHttpSource(next: (() => typeof fetch | null) | null) {
  source = next;
}

/** HTTP to the connected host through the tunnel, or null when this is not the hosted web or no session is open. */
export function hostedHttp(): HostedHttp | null {
  const fetcher = source?.() ?? null;
  return fetcher === null ? null : { fetch: fetcher, base: HOSTED_HTTP_ORIGIN };
}

/** Whether this window runs the hosted web (a source is registered), open session or not. */
export function isHostedWeb(): boolean {
  return source !== null;
}
