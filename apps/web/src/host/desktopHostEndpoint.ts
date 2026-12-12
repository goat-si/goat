// The desktop app's live host endpoint (P4-A). The window loads before the local host is ready and is never reloaded
// for it: the preload (apps/desktop/src/preload.cts) answers the current {wsUrl, token} with getHostEndpoint() and
// tells of every change with onHostEndpointChanged(). The frozen wsUrl/token fields stay for older desktop builds,
// whose window still reloads when the host comes up.

export interface DesktopHostEndpoint {
  readonly wsUrl: string | null;
  readonly token: string | null;
  /** pending: the host is starting; ready: wsUrl and token are set; down: the host is not coming by itself. */
  readonly status?: "pending" | "ready" | "down";
  readonly serviceVersion?: string;
  readonly reason?: string;
  /** A down host's cause the page names in the person's language (#5624; apps/desktop/src/app/hostEndpoint.ts). */
  readonly reasonKind?: "port_busy";
  /** The port another server holds, with reasonKind "port_busy". */
  readonly port?: number;
}

/** The part of `window.goat2Host` this module reads. */
export interface DesktopHostEndpointBridge {
  readonly wsUrl?: string | null;
  readonly token?: string | null;
  readonly getHostEndpoint?: () => DesktopHostEndpoint;
  readonly onHostEndpointChanged?: (listener: (endpoint: DesktopHostEndpoint) => void) => () => void;
}

const PENDING: DesktopHostEndpoint = Object.freeze({ wsUrl: null, token: null, status: "pending" });
const DOWN: DesktopHostEndpoint = Object.freeze({ wsUrl: null, token: null, status: "down" });

function bridgeOf(bridge?: DesktopHostEndpointBridge | null): DesktopHostEndpointBridge | undefined {
  if (bridge !== undefined) return bridge ?? undefined;
  return typeof window !== "undefined" ? (window.goat2Host as DesktopHostEndpointBridge | undefined) : undefined;
}

function normalize(value: { readonly wsUrl?: unknown; readonly token?: unknown; readonly status?: unknown; readonly serviceVersion?: unknown; readonly reason?: unknown; readonly reasonKind?: unknown; readonly port?: unknown } | null | undefined): DesktopHostEndpoint {
  const wsUrl = value?.wsUrl;
  const token = value?.token;
  if (typeof wsUrl !== "string" || wsUrl.length === 0) {
    if (value?.status === "down") {
      const reason = typeof value.reason === "string" && value.reason.trim().length > 0 ? value.reason.trim() : undefined;
      if (!reason) return DOWN;
      const port = value.port;
      const portBusy = value.reasonKind === "port_busy" && typeof port === "number" && Number.isInteger(port) && port >= 1 && port <= 65_535;
      return { wsUrl: null, token: null, status: "down", reason, ...(portBusy ? { reasonKind: "port_busy" as const, port } : {}) };
    }
    return PENDING;
  }
  return { wsUrl, token: typeof token === "string" && token.length > 0 ? token : null, status: "ready", ...(typeof value?.serviceVersion === "string" ? { serviceVersion: value.serviceVersion } : {}) };
}

/** The current endpoint in the desktop app (empty until the host is ready); null outside the desktop app. */
export function desktopHostEndpoint(bridge?: DesktopHostEndpointBridge | null): DesktopHostEndpoint | null {
  const host = bridgeOf(bridge);
  if (host === undefined) return null;
  if (typeof host.getHostEndpoint === "function") return normalize(host.getHostEndpoint());
  return normalize(host);
}

/** Calls `listener` on every endpoint change; a no-op outside the desktop app or with an older preload. */
export function subscribeDesktopHostEndpoint(
  listener: (endpoint: DesktopHostEndpoint) => void,
  bridge?: DesktopHostEndpointBridge | null,
): () => void {
  const host = bridgeOf(bridge);
  if (typeof host?.onHostEndpointChanged !== "function") return () => {};
  return host.onHostEndpointChanged((endpoint) => listener(normalize(endpoint)));
}
