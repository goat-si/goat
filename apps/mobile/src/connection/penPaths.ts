import type { DirectFailure } from "@goat2/client";

import type { SocketPathKind } from "./penNativeTypes";

/** What the phone saw of one machine's Pen sessions (Part 8 TS-4): whether one is live, its path, how the last ended. */
export interface PenPathState {
  readonly connected: boolean;
  /** The path of the most recently opened live socket; null while none is live or the native build cannot tell. */
  readonly path: "direct" | "relay" | null;
  /** How the last failed dial or session ended; null after a clean close or a new open. */
  readonly failure: DirectFailure | null;
  /** When it last changed (ms); 0 when the phone has seen nothing. */
  readonly at: number;
}

const NONE: PenPathState = { connected: false, path: null, failure: null, at: 0 };
const MAX_NODES = 256;

const NETWORK_FAILURE =
  /no direct path answered|deadline exceeded|i\/o timeout|timed out|connection refused|no route to host|network is unreachable|connection reset|dial tcp|relay: no relays/i;

const UNLISTED = "ERR_PEN_REFUSED: ERR_PEN_UNLISTED:";
const UNREGISTERED = "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED:";

/**
 * The failure kind of a native open error (crates/goat2-client-ffi pen_pairing_ffi_errors.rs, goat2-mobile-transport
 * pen/client.rs)
 * or of a live session's close code; null for a normal close.
 */
export function penFailureOf(error: unknown, closeCode?: number): DirectFailure | null {
  if (error === undefined || error === null) {
    if (closeCode === 4401) return "not-admitted";
    if (closeCode === 4404) return "node-offline";
    if (closeCode === 4429) return "busy";
    if (closeCode === 4430) return "over-cap";
    return null;
  }
  const code = typeof error === "object" ? (error as { readonly code?: unknown }).code : undefined;
  const message = typeof error === "object" ? String((error as { readonly message?: unknown }).message ?? "") : String(error);
  if (message.startsWith(UNLISTED) || message.includes(UNLISTED)) return "not-listed";
  if (message.startsWith(UNREGISTERED) || message.includes(UNREGISTERED)) return "unregistered";
  if (code === "ERR_PEN_REFUSED" || message.startsWith("ERR_PEN_REFUSED")) return "not-admitted";
  if (code === "ERR_PEN_OVER_CAP" || message.includes("ERR_PEN_OVER_CAP")) return "over-cap";
  if (message.includes("(4404)")) return "node-offline";
  if (message.includes("(4429)")) return "busy";
  // The native modules wrap every other failure as ERR_PEN_OPEN (a bad key or config included): only a network answer
  // (pen/internal/pathrace, net dial errors, the dial budget) counts as nothing answering.
  if (code === "ERR_PEN_OPEN" && NETWORK_FAILURE.test(message)) return "unreachable";
  return "other";
}

export function createPenPaths(now: () => number = Date.now) {
  const live = new Map<string, Map<string, "direct" | "relay" | null>>();
  const states = new Map<string, PenPathState>();
  const listeners = new Set<() => void>();
  const emit = () => {
    for (const listener of [...listeners]) listener();
  };
  const set = (nodeId: string, next: PenPathState) => {
    states.delete(nodeId);
    if (states.size >= MAX_NODES) {
      const oldest = states.keys().next();
      if (!oldest.done) {
        states.delete(oldest.value);
        live.delete(oldest.value);
      }
    }
    states.set(nodeId, next);
    emit();
  };
  const latestPath = (sockets: Map<string, "direct" | "relay" | null>) => [...sockets.values()].at(-1) ?? null;
  return {
    get: (nodeId: string): PenPathState => states.get(nodeId) ?? NONE,
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    opened(nodeId: string, socketId: string, path: SocketPathKind) {
      const sockets = live.get(nodeId) ?? new Map<string, "direct" | "relay" | null>();
      sockets.delete(socketId);
      sockets.set(socketId, path === "" ? null : path);
      live.set(nodeId, sockets);
      set(nodeId, { connected: true, path: latestPath(sockets), failure: null, at: now() });
    },
    closed(nodeId: string, socketId: string, failure: DirectFailure | null) {
      const sockets = live.get(nodeId);
      if (sockets === undefined || !sockets.delete(socketId)) return;
      if (sockets.size > 0) {
        set(nodeId, { connected: true, path: latestPath(sockets), failure: null, at: now() });
        return;
      }
      live.delete(nodeId);
      set(nodeId, { connected: false, path: null, failure, at: now() });
    },
    /** A dial that never opened. Ignored while another socket of the machine is live. */
    failed(nodeId: string, failure: DirectFailure | null) {
      if ((live.get(nodeId)?.size ?? 0) > 0) return;
      set(nodeId, { connected: false, path: null, failure, at: now() });
    },
    forget(nodeId: string) {
      live.delete(nodeId);
      if (states.delete(nodeId)) emit();
    },
  };
}

export type PenPaths = ReturnType<typeof createPenPaths>;

/** The phone's one registry, fed by PenSocket (machine sockets only). */
export const penPaths: PenPaths = createPenPaths();
