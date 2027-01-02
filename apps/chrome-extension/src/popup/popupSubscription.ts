// Push-based popup snapshot subscription over chrome.runtime.connect with bounded reconnect and safe fallback.

import { isRecord, POPUP_PORT_NAME, type BridgeUiSnapshot } from "../protocol.ts";

const RECONNECT_BASE_MS = 250;
const RECONNECT_MAX_MS = 4_000;
const MAX_RECONNECT_ATTEMPTS = 5;

export interface PopupSubscriptionOptions {
  readonly api: ChromeGlobalApi | null;
  readonly onSnapshot: (snapshot: BridgeUiSnapshot | null) => void;
  readonly fetchSnapshot: () => Promise<void>;
  readonly setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
}

export interface PopupSubscription {
  start(): void;
  dispose(): void;
}

function parsePushSnapshot(message: unknown): BridgeUiSnapshot | null {
  if (!isRecord(message) || message["type"] !== "goat.ui.snapshot" || !isRecord(message["snapshot"])) {
    return null;
  }
  return message["snapshot"] as unknown as BridgeUiSnapshot;
}

export function createPopupSubscription(options: PopupSubscriptionOptions): PopupSubscription {
  const setTimer = options.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = options.clearTimer ?? ((id) => clearTimeout(id));
  let port: chrome.runtime.Port | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  let receivedPush = false;
  let reconnectAttempts = 0;

  const cancelReconnect = (): void => {
    if (reconnectTimer !== null) {
      clearTimer(reconnectTimer);
      reconnectTimer = null;
    }
  };

  const onMessage = (message: unknown): void => {
    if (disposed) return;
    const snapshot = parsePushSnapshot(message);
    if (!snapshot) return;
    receivedPush = true;
    reconnectAttempts = 0;
    cancelReconnect();
    options.onSnapshot(snapshot);
  };

  const detachPort = (disconnect: boolean): void => {
    const active = port;
    if (!active) return;
    port = null;
    active.onMessage.removeListener(onMessage);
    active.onDisconnect.removeListener(onDisconnect);
    if (disconnect) {
      try {
        active.disconnect();
      } catch {
        // Port already closed.
      }
    }
  };

  const onDisconnect = (): void => {
    detachPort(false);
    if (disposed) return;
    // If the runtime closed the port before any push (unsupported listener), fall back once without looping.
    if (!receivedPush) {
      void options.fetchSnapshot();
      return;
    }
    if (reconnectAttempts >= MAX_RECONNECT_ATTEMPTS) {
      void options.fetchSnapshot();
      return;
    }
    const delayMs = Math.min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * 2 ** reconnectAttempts);
    reconnectAttempts += 1;
    cancelReconnect();
    reconnectTimer = setTimer(() => {
      reconnectTimer = null;
      if (!disposed) connect();
    }, delayMs);
  };

  const connect = (): void => {
    if (disposed || port !== null) return;
    const connectFn = options.api?.runtime.connect;
    if (typeof connectFn !== "function") {
      void options.fetchSnapshot();
      return;
    }
    try {
      const next = connectFn.call(options.api?.runtime, { name: POPUP_PORT_NAME });
      port = next;
      next.onMessage.addListener(onMessage);
      next.onDisconnect.addListener(onDisconnect);
    } catch {
      void options.fetchSnapshot();
    }
  };

  return {
    start(): void {
      if (disposed) return;
      connect();
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      cancelReconnect();
      detachPort(true);
    },
  };
}
