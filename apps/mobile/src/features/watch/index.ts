export {
  WATCH_CONTEXT_MAX_BYTES,
  assertWatchContextByteLimit,
  encodeWatchApplicationContext,
  utf8ByteLength,
  type EncodedWatchApplicationContext,
  type WatchActivityItem,
  type WatchApplicationContextV1,
  type WatchSnapshotInput,
} from "./watchPayload";
export {
  WatchApprovalClosedError,
  createWatchApprovalReplyHook,
  decodeWatchApprovalReply,
  type WatchApprovalDecision,
  type WatchApprovalReply,
  type WatchApprovalReplyHook,
  type WatchApprovalReplyHookDeps,
  type WatchApprovalReplyOutcome,
} from "./watchApprovalHook";
export {
  WATCH_SYNC_LOW_POWER_INTERVAL_MS,
  WATCH_SYNC_MIN_INTERVAL_MS,
  createWatchCompanionBridge,
  type WatchCompanionBridge,
  type WatchCompanionBridgeDeps,
} from "./watchCompanionBridge";
