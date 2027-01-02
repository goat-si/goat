// Push-based popup snapshot subscription over chrome.runtime.connect with bounded reconnect,
// safe one-shot fallback, and targeted pause-persistence retry only while agentPauseSaved is false.

import { isRecord, POPUP_PORT_NAME, type BridgeUiSnapshot } from "../protocol.ts";

const RECONNECT_BASE_MS = 250;
const RECONNECT_MAX_MS = 4_000;
const MAX_RECONNECT_ATTEMPTS = 5;
const PAUSE_RETRY_MS = 1_500;

export interface PopupSubscriptionOptions {
  readonly api: ChromeGlobalApi | null;
  readonly onSnapshot: (snapshot: BridgeUiSnapshot | null) => void;
  readonly fetchSnapshot: () => Promise<BridgeUiSnapshot | null>;
  readonly setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
}

export interface PopupSubscription {
  start(): void;
  syncPauseRetry(snapshot: BridgeUiSnapshot | null): void;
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
  let pauseRetryTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  let receivedPush = false;
  let reconnectAttempts = 0;

  const cancelReconnect = (): void => {
    if (reconnectTimer !== null) {
      clearTimer(reconnectTimer);
      reconnectTimer = null;
    }
  };

  const cancelPauseRetry = (): void => {
    if (pauseRetryTimer !== null) {
      clearTimer(pauseRetryTimer);
      pauseRetryTimer = null;
    }
  };

  /** Retries goat.ui.get_status only while a pause failed to persist; never resets an armed timer on repeated unsaved pushes. */
  const syncPauseRetry = (snapshot: BridgeUiSnapshot | null): void => {
    if (disposed || !snapshot || !snapshot.agentPaused || snapshot.agentPauseSaved) {
      cancelPauseRetry();
      return;
    }
    if (pauseRetryTimer !== null) return;
    pauseRetryTimer = setTimer(() => {
      pauseRetryTimer = null;
      if (disposed) return;
      void options.fetchSnapshot().then((next) => {
        if (!disposed) syncPauseRetry(next);
      });
    }, PAUSE_RETRY_MS);
  };

  const fetchOnce = (): void => {
    void options.fetchSnapshot().then((next) => {
      if (!disposed) syncPauseRetry(next);
    });
  };

  const onMessage = (message: unknown): void => {
    if (disposed) return;
    const snapshot = parsePushSnapshot(message);
    if (!snapshot) return;
    receivedPush = true;
    reconnectAttempts = 0;
    cancelReconnect();
    options.onSnapshot(snapshot);
    syncPauseRetry(snapshot);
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
    if (!receivedPush || reconnectAttempts >= MAX_RECONNECT_ATTEMPTS) {
      fetchOnce();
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
      fetchOnce();
      return;
    }
    try {
      const next = connectFn.call(options.api?.runtime, { name: POPUP_PORT_NAME });
      port = next;
      next.onMessage.addListener(onMessage);
      next.onDisconnect.addListener(onDisconnect);
    } catch {
      fetchOnce();
    }
  };

  return {
    start(): void {
      if (disposed) return;
      connect();
    },
    syncPauseRetry,
    dispose(): void {
      if (disposed) return;
      disposed = true;
      cancelReconnect();
      cancelPauseRetry();
      detachPort(true);
    },
  };
}
