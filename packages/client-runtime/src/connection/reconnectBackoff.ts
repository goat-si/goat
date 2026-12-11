// Full Jitter reconnect backoff (random(0, min(30_000, 300 * 2^n)), reset only after >= 30 s of healthy uptime or an
// OS network path change) lives in @goat2/client (backoff.ts), shared with the Web host transport.
import { createReconnectBackoff, type ReconnectBackoffController } from "@goat2/client";

export {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  fullJitterBackoffMs,
  type ReconnectBackoffController,
} from "@goat2/client";

export interface NodeReconnectBackoffRegistry {
  readonly get: (nodeId: string) => ReconnectBackoffController;
  readonly nextDelayMs: (nodeId: string) => number;
  readonly onConnected: (nodeId: string, atMs?: number) => void;
  readonly onDisconnected: (nodeId: string, atMs?: number) => void;
  readonly resetOnNetworkChange: (nodeId?: string) => void;
  readonly clear: (nodeId?: string) => void;
}

/**
 * Per-node registry of Full Jitter reconnect backoff controllers so sockets can track
 * independent attempt state per remote machine and reset all on network path changes.
 */
export function createNodeReconnectBackoffRegistry(options?: {
  readonly random?: () => number;
  readonly now?: () => number;
}): NodeReconnectBackoffRegistry {
  const controllers = new Map<string, ReconnectBackoffController>();
  const get = (nodeId: string): ReconnectBackoffController => {
    let controller = controllers.get(nodeId);
    if (controller === undefined) {
      controller = createReconnectBackoff(options);
      controllers.set(nodeId, controller);
    }
    return controller;
  };
  return {
    get,
    nextDelayMs: (nodeId) => get(nodeId).nextDelayMs(),
    onConnected: (nodeId, atMs) => get(nodeId).onConnected(atMs),
    onDisconnected: (nodeId, atMs) => get(nodeId).onDisconnected(atMs),
    resetOnNetworkChange: (nodeId) => {
      if (nodeId !== undefined) {
        controllers.get(nodeId)?.resetOnNetworkChange();
        return;
      }
      for (const controller of controllers.values()) {
        controller.resetOnNetworkChange();
      }
    },
    clear: (nodeId) => {
      if (nodeId !== undefined) {
        controllers.delete(nodeId);
      } else {
        controllers.clear();
      }
    },
  };
}
