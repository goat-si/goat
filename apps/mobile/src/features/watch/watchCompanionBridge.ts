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

export const WATCH_SYNC_MIN_INTERVAL_MS = 5_000;
export const WATCH_SYNC_LOW_POWER_INTERVAL_MS = 15_000;

export interface WatchCompanionBridgeDeps {
  readonly now?: () => number;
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

export function createWatchCompanionBridge(
  deps: WatchCompanionBridgeDeps,
): WatchCompanionBridge {
  const now = deps.now ?? Date.now;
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
  let stopListener: (() => void) | null = null;

  const syncSnapshot = async (snapshot: WatchSnapshotInput): Promise<boolean> => {
    if (disposed || !isSupported()) return false;
    const session = await nativeBridge.getSessionState();
    if (!session.supported || !session.paired || !session.watchAppInstalled) {
      return false;
    }

    const encoded = encodeWatchApplicationContext(snapshot);
    const hasUrgent =
      snapshot.pendingApprovalCount > 0 ||
      snapshot.items.some(
        (item) =>
          item.phase === "waiting_for_approval" ||
          item.phase === "waiting_for_input" ||
          item.phase === "failed",
      );

    if (encoded.json === lastPushedJson) {
      return false;
    }

    const minIntervalMs = isLowPowerMode()
      ? WATCH_SYNC_LOW_POWER_INTERVAL_MS
      : WATCH_SYNC_MIN_INTERVAL_MS;
    if (!hasUrgent && lastPushedAtMs !== null && now() - lastPushedAtMs < minIntervalMs) {
      return false;
    }

    const sent = await nativeBridge.updateApplicationContext(encoded.json);
    if (sent) {
      lastPushedAtMs = now();
      lastPushedJson = encoded.json;
    }
    return sent;
  };

  const startListening = (): (() => void) => {
    stopListener?.();
    if (disposed || !isSupported()) return () => {};
    stopListener = nativeBridge.addApprovalReplyListener((payload) => {
      if (disposed) return;
      void approvalHook.handleReply(payload).then((outcome) => {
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
    stopListener?.();
    stopListener = null;
  };

  return { syncSnapshot, startListening, dispose };
}
