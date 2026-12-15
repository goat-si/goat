import {
  createNativeWatchBridgeAdapter,
  type GoatWatchBridgeAdapter,
} from "../../../modules/goat-watch-bridge";
import {
  createWatchApprovalReplyHook,
  type WatchApprovalReply,
  type WatchApprovalReplyOutcome,
} from "./watchApprovalHook";
import {
  encodeWatchApplicationContext,
  type WatchSnapshotInput,
} from "./watchPayload";
import { WATCH_SYNC_LOW_POWER_INTERVAL_MS, WATCH_SYNC_MIN_INTERVAL_MS } from "./watchSyncIntervals";

export { WATCH_SYNC_LOW_POWER_INTERVAL_MS, WATCH_SYNC_MIN_INTERVAL_MS };

export interface WatchTimerDriver {
  readonly setTimeout: (fn: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

export interface WatchCompanionBridgeDeps {
  readonly now?: () => number;
  readonly timers?: WatchTimerDriver;
  readonly isLowPowerMode?: () => boolean;
  readonly isSupported?: () => boolean;
  readonly nativeBridge?: GoatWatchBridgeAdapter;
  readonly onApprovalDecision: (reply: WatchApprovalReply) => Promise<void>;
  readonly onApprovalOutcome?: (outcome: WatchApprovalReplyOutcome) => void;
}

export interface WatchCompanionBridge {
  readonly syncSnapshot: (snapshot: WatchSnapshotInput) => Promise<boolean>;
  readonly startListening: () => () => void;
  readonly dispose: () => void;
}

function extractReplyId(payload: unknown): string | null {
  if (typeof payload !== "object" || payload === null) return null;
  const replyId = (payload as Record<string, unknown>).replyId;
  return typeof replyId === "string" && replyId.length > 0 ? replyId : null;
}

export function createWatchCompanionBridge(
  deps: WatchCompanionBridgeDeps,
): WatchCompanionBridge {
  const now = deps.now ?? Date.now;
  const timers: WatchTimerDriver = deps.timers ?? {
    setTimeout: (fn, ms) => setTimeout(fn, ms),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  };
  const isLowPowerMode = deps.isLowPowerMode ?? (() => false);
  const nativeBridge = deps.nativeBridge ?? createNativeWatchBridgeAdapter();
  const isSupported = deps.isSupported ?? (() => nativeBridge.isSupported());

  const approvalHook = createWatchApprovalReplyHook({
    now,
    onApprovalDecision: deps.onApprovalDecision,
  });

  let disposed = false;
  let lastPushedAtMs: number | null = null;
  let lastPushedJson: string | null = null;
  let pendingSnapshot: WatchSnapshotInput | null = null;
  let pendingTimer: unknown = null;
  let stopListener: (() => void) | null = null;

  const cancelPendingTimer = () => {
    if (pendingTimer !== null) {
      timers.clearTimeout(pendingTimer);
      pendingTimer = null;
    }
  };

  const pushNow = async (snapshot: WatchSnapshotInput): Promise<boolean> => {
    if (disposed || !isSupported()) return false;
    const session = await nativeBridge.getSessionState();
    if (!session.supported || !session.paired || !session.watchAppInstalled) {
      return false;
    }
    const encoded = encodeWatchApplicationContext(snapshot);
    if (encoded.json === lastPushedJson) {
      return false;
    }
    const sent = await nativeBridge.updateApplicationContext(encoded.json);
    if (sent) {
      lastPushedAtMs = now();
      lastPushedJson = encoded.json;
    }
    return sent;
  };

  const syncSnapshot = async (snapshot: WatchSnapshotInput): Promise<boolean> => {
    if (disposed || !isSupported()) return false;
    const encoded = encodeWatchApplicationContext(snapshot);
    if (encoded.json === lastPushedJson && pendingSnapshot === null) {
      return false;
    }

    const hasUrgent =
      snapshot.pendingApprovalCount > 0 ||
      snapshot.items.some(
        (item) =>
          item.phase === "waiting_for_approval" ||
          item.phase === "waiting_for_input" ||
          item.phase === "failed",
      );

    const minIntervalMs = isLowPowerMode()
      ? WATCH_SYNC_LOW_POWER_INTERVAL_MS
      : WATCH_SYNC_MIN_INTERVAL_MS;

    if (hasUrgent || lastPushedAtMs === null || now() - lastPushedAtMs >= minIntervalMs) {
      cancelPendingTimer();
      pendingSnapshot = null;
      return pushNow(snapshot);
    }

    // Queue trailing update instead of dropping routine changes inside the throttle window.
    pendingSnapshot = snapshot;
    if (pendingTimer === null) {
      const remainingMs = Math.max(1, minIntervalMs - (now() - lastPushedAtMs));
      pendingTimer = timers.setTimeout(() => {
        pendingTimer = null;
        const queued = pendingSnapshot;
        pendingSnapshot = null;
        if (queued !== null && !disposed) {
          void pushNow(queued).catch(() => undefined);
        }
      }, remainingMs);
    }
    return false;
  };

  const startListening = (): (() => void) => {
    stopListener?.();
    if (disposed || !isSupported()) return () => {};
    stopListener = nativeBridge.addApprovalReplyListener((payload) => {
      if (disposed) return;
      const replyId = extractReplyId(payload);
      void approvalHook.handleReply(payload).then((outcome) => {
        if (replyId !== null && typeof nativeBridge.acknowledgeApprovalReply === "function") {
          const accepted =
            outcome.status === "applied" ||
            outcome.status === "duplicate" ||
            outcome.status === "closed";
          void nativeBridge
            .acknowledgeApprovalReply(replyId, accepted, outcome.status)
            .catch(() => undefined);
        }
        deps.onApprovalOutcome?.(outcome);
      });
    });
    return () => {
      stopListener?.();
      stopListener = null;
    };
  };

  const dispose = (): void => {
    disposed = true;
    cancelPendingTimer();
    pendingSnapshot = null;
    stopListener?.();
    stopListener = null;
  };

  return { syncSnapshot, startListening, dispose };
}
