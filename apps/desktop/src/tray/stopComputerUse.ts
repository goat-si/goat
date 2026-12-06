// Direct main-process emergency stop for Computer Use.
// Sends the host's closed `stop_computer_use` WebSocket command directly from Electron main so
// clicking "Stop all computer use" in the tray halts automation even when zero BrowserWindows
// are open or a renderer is closed/destroyed. No Electron imports: runs under `node --test`.
import { randomUUID } from "node:crypto";
import type { HostRecord } from "../hostAttach.ts";

export const TRAY_STOP_COMPUTER_USE_REASON = "Stopped from desktop tray";
const DEFAULT_STOP_TIMEOUT_MS = 5_000;

export interface HostEmergencyStopTarget {
  readonly wsUrl: string;
  readonly token: string;
}

export interface HostSupervisorStopState {
  readonly phase: string;
  readonly token: string | null;
  readonly announce: { readonly wsUrl: string } | null;
}

export interface StopComputerUseSocket {
  send(text: string): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { readonly data: unknown }) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export interface StopComputerUseConnectOptions {
  readonly headers?: Record<string, string>;
}

export interface StopComputerUseOptions {
  readonly target: HostEmergencyStopTarget | null;
  readonly reason?: string;
  readonly timeoutMs?: number;
  readonly connect?: (url: string, options?: StopComputerUseConnectOptions) => StopComputerUseSocket;
  readonly makeId?: () => string;
  readonly log?: (message: string) => void;
}

export type StopComputerUseOutcome =
  | { readonly ok: true }
  | { readonly ok: false; readonly reason: string };

/**
 * Resolves the local host WebSocket address + UI token from the live supervisor state,
 * falling back to `<dataDir>/host.json` when the supervisor state is not yet ready.
 */
export function resolveHostEmergencyStopTarget(
  state: HostSupervisorStopState,
  readFallbackRecord?: () => Pick<HostRecord, "port" | "token"> | null,
): HostEmergencyStopTarget | null {
  if (state.phase === "ready" && state.announce?.wsUrl && state.token) {
    return { wsUrl: state.announce.wsUrl, token: state.token };
  }
  const record = readFallbackRecord?.() ?? null;
  if (record !== null && record.token !== null && Number.isSafeInteger(record.port) && record.port > 0) {
    return {
      wsUrl: `ws://127.0.0.1:${record.port}/ws`,
      token: record.token,
    };
  }
  return null;
}

/**
 * Connects directly to `goat2-host`'s authenticated `/ws` endpoint and dispatches
 * `stop_computer_use` without requiring any open renderer window. Never throws.
 */
export function stopComputerUseOnHost(options: StopComputerUseOptions): Promise<StopComputerUseOutcome> {
  const { target, log } = options;
  if (target === null || !target.wsUrl || !target.token) {
    log?.("tray stop_computer_use: host address or token unavailable");
    return Promise.resolve({ ok: false, reason: "host_unavailable" });
  }

  let sanitizedUrl: string;
  try {
    const parsed = new URL(target.wsUrl);
    parsed.searchParams.delete("token");
    sanitizedUrl = parsed.toString();
  } catch {
    log?.("tray stop_computer_use: host address is not a valid URL");
    return Promise.resolve({ ok: false, reason: "invalid_url" });
  }

  const connectOptions: StopComputerUseConnectOptions = {
    headers: { Authorization: `Bearer ${target.token}` },
  };
  const makeId = options.makeId ?? (() => randomUUID());
  const reqId = makeId();
  const clientRequestId = makeId();
  const reason = options.reason?.trim() || TRAY_STOP_COMPUTER_USE_REASON;
  const timeoutMs = Math.max(50, options.timeoutMs ?? DEFAULT_STOP_TIMEOUT_MS);
  type NodeWebSocketCtor = new (url: string, init?: StopComputerUseConnectOptions) => StopComputerUseSocket;
  const NodeWebSocket = WebSocket as unknown as NodeWebSocketCtor;
  const connect =
    options.connect ??
    ((url: string, init?: StopComputerUseConnectOptions) =>
      init ? new NodeWebSocket(url, init) : new NodeWebSocket(url));

  return new Promise<StopComputerUseOutcome>((resolve) => {
    let settled = false;
    let socket: StopComputerUseSocket | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;

    const finish = (outcome: StopComputerUseOutcome) => {
      if (settled) return;
      settled = true;
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
      if (socket !== null) {
        socket.onopen = null;
        socket.onmessage = null;
        socket.onerror = null;
        socket.onclose = null;
        try {
          socket.close();
        } catch {
          // Best-effort close.
        }
        socket = null;
      }
      if (!outcome.ok) {
        log?.(`tray stop_computer_use failed (${outcome.reason})`);
      }
      resolve(outcome);
    };

    try {
      socket = connect(sanitizedUrl, connectOptions);
    } catch {
      finish({ ok: false, reason: "connect_failed" });
      return;
    }

    timer = setTimeout(() => {
      finish({ ok: false, reason: "timeout" });
    }, timeoutMs);
    if (typeof timer.unref === "function") {
      timer.unref();
    }

    socket.onopen = () => {
      if (settled || socket === null) return;
      try {
        socket.send(
          JSON.stringify({
            type: "stop_computer_use",
            reqId,
            clientRequestId,
            reason,
          }),
        );
      } catch {
        finish({ ok: false, reason: "send_failed" });
      }
    };

    socket.onmessage = (event) => {
      if (settled || typeof event.data !== "string") return;
      let frame: Record<string, unknown>;
      try {
        frame = JSON.parse(event.data) as Record<string, unknown>;
      } catch {
        return;
      }
      if (frame === null || typeof frame !== "object") return;
      if (frame["type"] === "command_result" && frame["reqId"] === reqId) {
        if (frame["ok"] === true) {
          finish({ ok: true });
          return;
        }
        const errorRecord = frame["error"] as
          | { readonly reason?: unknown; readonly code?: unknown; readonly message?: unknown }
          | undefined;
        const failureReason =
          typeof errorRecord?.reason === "string" && errorRecord.reason.length > 0
            ? errorRecord.reason
            : typeof errorRecord?.code === "string" && errorRecord.code.length > 0
              ? errorRecord.code
              : typeof errorRecord?.message === "string" && errorRecord.message.length > 0
                ? errorRecord.message
                : "command_refused";
        finish({ ok: false, reason: failureReason });
      }
    };

    socket.onerror = () => {
      finish({ ok: false, reason: "socket_error" });
    };

    socket.onclose = () => {
      finish({ ok: false, reason: "socket_closed" });
    };
  });
}

export interface HandleTrayStopComputerUseOptions<A extends { readonly kind: string }> {
  readonly action: A;
  readonly stopOnHost: () => Promise<StopComputerUseOutcome>;
  readonly dispatch: (action: A, onUndeliveredPassive: (failedAction: A) => void) => boolean;
  readonly onUndeliveredFailure: (reason: string) => void;
}

/**
 * Coordinates the tray "Stop all computer use" action:
 * 1. Sends `stop_computer_use` directly to the local host from main.
 * 2. On failure, falls back to a live renderer via `dispatch` without stealing focus.
 * 3. If no live renderer exists either, invokes `onUndeliveredFailure(reason)` so the failure
 *    is surfaced visibly (notification/dialog + opening GOAT to retry) rather than silently lost.
 */
export async function handleTrayStopComputerUse<A extends { readonly kind: string }>(
  options: HandleTrayStopComputerUseOptions<A>,
): Promise<StopComputerUseOutcome> {
  const outcome = await options.stopOnHost();
  if (outcome.ok) {
    return outcome;
  }
  options.dispatch(options.action, () => {
    options.onUndeliveredFailure(outcome.reason);
  });
  return outcome;
}
