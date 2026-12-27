// Dedicated zero-`/ws` binary media & human takeover input WebSocket client.
// Mints a scoped single-use ticket via `POST /api/control/media/ticket`, connects to
// `/ws/control/media`, decodes 17-byte binary frame envelopes, refreshes tickets on `401`
// upgrade failure, and immediately wipes retained frames + stops reconnecting on `4401`.
import {
  CONTROL_MEDIA_CLOSE_REVOKED,
  controlMediaMimeType,
  parseControlMediaFrame,
  type ControlMediaSurface,
  type ParsedControlMediaFrame,
} from "@goat2/client/control-media-envelope";
import type { LiveViewInputEvent, PreviewFrameCap, PreviewFrameNoPicture } from "@goat2/contracts-rs";

const VALID_UNAVAILABLE_REASONS: ReadonlySet<string> = new Set<PreviewFrameNoPicture>([
  "screenRecordingNotGranted",
  "windowUnknown",
  "windowGone",
  "appNotApproved",
  "private",
  "paused",
  "stopped",
  "unsupported",
  "captureFailed",
]);

function parseUnavailableReason(raw: unknown): PreviewFrameNoPicture | null {
  return typeof raw === "string" && VALID_UNAVAILABLE_REASONS.has(raw)
    ? (raw as PreviewFrameNoPicture)
    : null;
}

export const CONTROL_MEDIA_TICKET_ENDPOINT = "/api/control/media/ticket";
export const CONTROL_MEDIA_REVOKE_ENDPOINT = "/api/control/media/revoke";
export const CONTROL_MEDIA_WS_ENDPOINT = "/ws/control/media";

export interface ControlMediaStreamTarget {
  readonly httpBase: string;
  readonly token: string;
  readonly surface: Exclude<ControlMediaSurface, "phone">;
  readonly threadId: string;
  readonly targetId?: string | undefined;
  readonly bundleId?: string | undefined;
  readonly maxWidth?: number | undefined;
  readonly frameIntervalMs?: number | undefined;
  readonly frameCap?: PreviewFrameCap | undefined;
}

export interface ControlMediaStreamCallbacks {
  readonly onFrame: (frame: ParsedControlMediaFrame, mimeType: string | null) => void;
  readonly onPrivateWipe: () => void;
  readonly onUnavailable?: ((reason: PreviewFrameNoPicture) => void) | undefined;
  readonly onViewport?: ((viewportWidth: number, viewportHeight: number) => void) | undefined;
  readonly onDisconnected?: (() => void) | undefined;
  readonly onControlMessage?: ((message: Readonly<Record<string, unknown>>) => void) | undefined;
  readonly onConnectedChange?: ((connected: boolean) => void) | undefined;
  /** Fired on WebSocket close code `4401`: client must immediately clear any painted canvas. */
  readonly onRevoked: (reason: string) => void;
  readonly onUnauthorized?: (() => void) | undefined;
}

export interface ControlMediaStreamClient {
  readonly sessionId: () => string | null;
  readonly takeControl: (reqId?: string) => boolean;
  readonly releaseControl: (reqId?: string) => boolean;
  readonly sendInput: (event: LiveViewInputEvent, reqId?: string) => boolean;
  readonly revoke: (reason?: string) => Promise<void>;
  readonly stop: () => void;
}

export interface ControlMediaStreamDeps {
  readonly fetchFn?: typeof fetch | undefined;
  readonly WebSocketCtor?: typeof WebSocket | undefined;
  readonly scheduleRetry?: ((fn: () => void, delayMs: number) => () => void) | undefined;
}

function toWsBase(httpBase: string): string {
  const trimmed = httpBase.replace(/\/+$/, "");
  if (trimmed.startsWith("https://")) return `wss://${trimmed.slice("https://".length)}`;
  if (trimmed.startsWith("http://")) return `ws://${trimmed.slice("http://".length)}`;
  return trimmed;
}

const MAX_TICKET_REFRESH_ATTEMPTS = 2;

export function createControlMediaStreamClient(
  target: ControlMediaStreamTarget,
  callbacks: ControlMediaStreamCallbacks,
  deps: ControlMediaStreamDeps = {},
): ControlMediaStreamClient {
  const fetchImpl = deps.fetchFn ?? globalThis.fetch;
  const WsCtor = deps.WebSocketCtor ?? globalThis.WebSocket;
  const schedule =
    deps.scheduleRetry ??
    ((fn: () => void, delayMs: number) => {
      const id = globalThis.setTimeout(fn, delayMs);
      return () => globalThis.clearTimeout(id);
    });

  let stopped = false;
  let socket: WebSocket | null = null;
  let cancelRetry: (() => void) | null = null;
  let activeSessionId: string | null = null;
  let refreshAttempts = 0;

  const clearRetry = () => {
    cancelRetry?.();
    cancelRetry = null;
  };

  const mintAndConnect = async () => {
    if (stopped) return;
    const base = target.httpBase.replace(/\/+$/, "");
    let response: Response;
    try {
      response = await fetchImpl(`${base}${CONTROL_MEDIA_TICKET_ENDPOINT}`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          authorization: `Bearer ${target.token}`,
        },
        body: JSON.stringify({
          surface: target.surface,
          threadId: target.threadId,
          ...(target.targetId ? { targetId: target.targetId } : {}),
          ...(target.bundleId ? { bundleId: target.bundleId } : {}),
          ...(target.maxWidth ? { maxWidth: target.maxWidth } : {}),
          ...(target.frameIntervalMs ? { frameIntervalMs: target.frameIntervalMs } : {}),
          ...(target.frameCap ? { frameCap: target.frameCap } : {}),
        }),
      });
    } catch {
      if (!stopped) {
        cancelRetry = schedule(() => void mintAndConnect(), 1_000);
      }
      return;
    }

    if (stopped) return;
    if (response.status === 401 || response.status === 403) {
      stopped = true;
      callbacks.onUnauthorized?.();
      return;
    }
    if (!response.ok) {
      cancelRetry = schedule(() => void mintAndConnect(), 1_000);
      return;
    }

    let payload: { ticket?: unknown; sessionId?: unknown };
    try {
      payload = (await response.json()) as { ticket?: unknown; sessionId?: unknown };
    } catch {
      return;
    }
    if (typeof payload.ticket !== "string" || typeof payload.sessionId !== "string") {
      return;
    }
    if (stopped) return;

    activeSessionId = payload.sessionId;
    const params = new URLSearchParams({
      ticket: payload.ticket,
      surface: target.surface,
      threadId: target.threadId,
    });
    const wsUrl = `${toWsBase(base)}${CONTROL_MEDIA_WS_ENDPOINT}?${params.toString()}`;
    const ws = new WsCtor(wsUrl);
    ws.binaryType = "arraybuffer";
    socket = ws;
    let opened = false;

    ws.addEventListener("open", () => {
      if (socket !== ws) return;
      opened = true;
      refreshAttempts = 0;
      callbacks.onConnectedChange?.(true);
    });

    ws.addEventListener("message", (event) => {
      if (socket !== ws) return;
      if (event.data instanceof ArrayBuffer || event.data instanceof Uint8Array) {
        const parsed = parseControlMediaFrame(event.data);
        if (!parsed) return;
        if (parsed.isPrivateWipe) {
          callbacks.onPrivateWipe();
          return;
        }
        callbacks.onFrame(parsed, controlMediaMimeType(parsed.codec));
        return;
      }
      if (typeof event.data === "string") {
        try {
          const decoded = JSON.parse(event.data) as unknown;
          if (typeof decoded === "object" && decoded !== null && !Array.isArray(decoded)) {
            const record = decoded as Readonly<Record<string, unknown>>;
            if (record.type === "unavailable") {
              const reason = parseUnavailableReason(record.reason) ?? "captureFailed";
              if (reason === "private") {
                callbacks.onPrivateWipe();
              } else {
                callbacks.onUnavailable?.(reason);
              }
            } else if (
              record.type === "viewport" &&
              typeof record.viewportWidth === "number" &&
              typeof record.viewportHeight === "number" &&
              record.viewportWidth > 0 &&
              record.viewportHeight > 0
            ) {
              callbacks.onViewport?.(record.viewportWidth, record.viewportHeight);
            }
            callbacks.onControlMessage?.(record);
          }
        } catch {
          // Ignore malformed control text.
        }
      }
    });

    ws.addEventListener("close", (event) => {
      if (socket !== ws) return;
      socket = null;
      if (opened) {
        callbacks.onConnectedChange?.(false);
        if (event.code !== CONTROL_MEDIA_CLOSE_REVOKED) {
          callbacks.onDisconnected?.();
        }
      }
      if (stopped) return;

      // Instant revocation (`4401`): wipe immediately and NEVER auto-reconnect.
      if (event.code === CONTROL_MEDIA_CLOSE_REVOKED) {
        stopped = true;
        activeSessionId = null;
        callbacks.onPrivateWipe();
        callbacks.onRevoked(event.reason || "session_revoked");
        return;
      }

      // Rejected upgrade (`401` surfaces as 1006 pre-open or 1008): refresh ticket boundedly.
      if (!opened && (event.code === 1006 || event.code === 1008)) {
        refreshAttempts += 1;
        if (refreshAttempts <= MAX_TICKET_REFRESH_ATTEMPTS) {
          cancelRetry = schedule(() => void mintAndConnect(), 200 * refreshAttempts);
        } else {
          stopped = true;
          callbacks.onUnauthorized?.();
        }
        return;
      }

      cancelRetry = schedule(() => void mintAndConnect(), 750);
    });
  };

  void mintAndConnect();

  const sendJson = (body: Record<string, unknown>): boolean => {
    if (!socket || socket.readyState !== 1) return false;
    socket.send(JSON.stringify(body));
    return true;
  };

  return {
    sessionId: () => activeSessionId,
    takeControl: (reqId) =>
      sendJson({
        type: "takeControl",
        surface: target.surface,
        ...(reqId ? { reqId } : {}),
      }),
    releaseControl: (reqId) =>
      sendJson({
        type: "releaseControl",
        surface: target.surface,
        ...(reqId ? { reqId } : {}),
      }),
    sendInput: (event, reqId) =>
      sendJson({
        type: "input",
        surface: target.surface,
        event,
        ...(reqId ? { reqId } : {}),
      }),
    revoke: async (reason = "session_revoked") => {
      const sid = activeSessionId;
      stopped = true;
      clearRetry();
      socket?.close();
      socket = null;
      activeSessionId = null;
      callbacks.onPrivateWipe();
      if (!sid) return;
      const base = target.httpBase.replace(/\/+$/, "");
      try {
        await fetchImpl(`${base}${CONTROL_MEDIA_REVOKE_ENDPOINT}`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            authorization: `Bearer ${target.token}`,
          },
          body: JSON.stringify({ sessionId: sid, reason }),
        });
      } catch {
        // Best-effort revoke cleanup.
      }
    },
    stop: () => {
      stopped = true;
      clearRetry();
      const ws = socket;
      socket = null;
      ws?.close();
    },
  };
}
