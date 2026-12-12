// The local host's authenticated endpoint as the renderer sees it (P4-A): one snapshot ({wsUrl, token}) answered by
// goat2:host-info and pushed on goat2:host-endpoint-changed whenever it changes, so a window that loaded before the
// host was ready binds to it in place, without a reload. Only a ready host with a token has an endpoint; a page main
// does not trust (another origin, a subframe) only ever gets the empty endpoint, so the token never leaves the app.

/**
 * pending: the host is about to start, starting or restarting (the page shows "connecting"); ready: wsUrl and token are
 * set; down: the host is not coming by itself (blocked, stuck, crash loop, exited, quitting; the page shows "offline").
 */
export type HostEndpointStatus = "pending" | "ready" | "down";

/** A down host's cause the page can name in the person's language (#5624); other causes show the raw reason only. */
export type HostDownReasonKind = "port_busy";

export interface HostEndpoint {
  readonly wsUrl: string | null;
  readonly token: string | null;
  readonly status: HostEndpointStatus;
  readonly serviceVersion?: string;
  /** Redacted diagnostic reason when status is "down". */
  readonly reason?: string;
  /** What the reason says, when it is a cause the page names (status "down" only). */
  readonly reasonKind?: HostDownReasonKind;
  /** The port another server holds, with reasonKind "port_busy". */
  readonly port?: number;
}

export const NO_HOST_ENDPOINT: HostEndpoint = Object.freeze({ wsUrl: null, token: null, status: "pending" });
const HOST_DOWN: HostEndpoint = Object.freeze({ wsUrl: null, token: null, status: "down" });
// "stopped" is the supervisor's phase before its first start (the window loads while the start still waits for the
// login shell and the passkey bridge) and after it stopped at quit.
const PENDING_PHASES = new Set(["stopped", "starting", "restarting"]);

/** The host state fields the endpoint depends on (HostSupervisor's HostState). */
export interface HostEndpointState {
  readonly phase: string;
  readonly announce: { readonly wsUrl?: string | null; readonly serviceVersion?: string } | null;
  readonly token: string | null;
  readonly blockedBy?: string | null;
  readonly lastError?: string | null;
  readonly lastExit?: string | null;
}

// goat2-host's own line for a port another server holds (crates/goat2-host-kit/src/net.rs bind_exclusive, pinned by
// hostEndpoint.test.ts). Only this line counts: a bare EADDRINUSE can be any socket of the host.
const PORT_BUSY = /\bport (\d{1,5}) is already used by another server on this machine\b/;

function downCause(reason: string): { readonly reasonKind: HostDownReasonKind; readonly port: number } | null {
  const port = Number(PORT_BUSY.exec(reason)?.[1]);
  return Number.isInteger(port) && port >= 1 && port <= 65_535 ? { reasonKind: "port_busy", port } : null;
}

/** {wsUrl, token} of a ready host that announced an address and has a token; an empty endpoint otherwise. */
export function hostEndpointOf(state: HostEndpointState): HostEndpoint {
  const wsUrl = state.announce?.wsUrl;
  const ready =
    state.phase === "ready" && typeof wsUrl === "string" && wsUrl.length > 0 && typeof state.token === "string" && state.token.length > 0;
  if (ready) return Object.freeze({ wsUrl, token: state.token, status: "ready", ...(state.announce?.serviceVersion !== undefined ? { serviceVersion: state.announce.serviceVersion } : {}) });
  // A ready host without an address or token cannot be reached yet: still pending.
  if (PENDING_PHASES.has(state.phase) || state.phase === "ready") return NO_HOST_ENDPOINT;
  const reason = state.blockedBy?.trim() || state.lastError?.trim() || state.lastExit?.trim() || undefined;
  if (!reason) return HOST_DOWN;
  return Object.freeze({ wsUrl: null, token: null, status: "down", reason, ...downCause(reason) });
}

export function sameHostEndpoint(a: HostEndpoint, b: HostEndpoint): boolean {
  return a.wsUrl === b.wsUrl && a.token === b.token && a.status === b.status && a.serviceVersion === b.serviceVersion && a.reason === b.reason
    && a.reasonKind === b.reasonKind && a.port === b.port;
}
