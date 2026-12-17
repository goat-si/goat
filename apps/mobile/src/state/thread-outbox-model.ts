import { isTransportConnectionErrorMessage } from "@goat2/client-runtime/errors";
import {
  clampFileAttachmentUploadBytes,
  fileAttachmentTooLargeMessage,
} from "@goat2/client-runtime/state/attachments";
import type { EnvironmentShellStatus } from "@goat2/client-runtime/state/shell";
import type { ThreadFamilyRead } from "@goat2/client-runtime/state/threads";
import {
  CommandId,
  EnvironmentId,
  IsoDateTime,
  MessageId,
  ModelSelection,
  OrchestrationMessageContext,
  ProjectId,
  ProviderInteractionMode,
  RuntimeMode,
  ThreadId,
  type ModelSelection as ModelSelectionType,
  type ProjectId as ProjectIdType,
  type ProviderInteractionMode as ProviderInteractionModeType,
  type RuntimeMode as RuntimeModeType,
  type ServerProvider,
  type ServerProviderModel,
} from "@goat2/contracts";
import * as Schema from "effect/Schema";

import type { ExpectedPoolOwner } from "./mobilePoolReadings";
import { DraftComposerAttachmentSchema } from "../lib/composer-image-schema";
import { withImplicitFastModeSelection } from "../lib/providerOptions";
import type { ComposerDispatchMode } from "@goat2/client-runtime/state/composer-dispatch";
import type { DraftComposerAttachment } from "../lib/composerImages";
import { scopedThreadKey } from "../lib/scopedEntities";
import { resolveSendInteractionMode } from "./legacy-plan-mode";

// Keep current writes until a compatible native baseline includes the v4 reader.
const THREAD_OUTBOX_SCHEMA_VERSION = 3;
const THREAD_OUTBOX_MAX_RETRY_DELAY_MS = 16_000;

const QueuedThreadCreationSchema = Schema.Struct({
  primaryHost: Schema.optional(EnvironmentId),
  projectId: ProjectId,
  projectTitle: Schema.optional(Schema.String),
  projectCwd: Schema.optional(Schema.String),
  workspaceMode: Schema.Literals(["local", "worktree"]),
  branch: Schema.NullOr(Schema.String),
  worktreePath: Schema.NullOr(Schema.String),
  startFromOrigin: Schema.optional(Schema.Boolean),
  pullRequestReference: Schema.optional(Schema.String),
});

export const ThreadOutboxItemStateSchema = Schema.Literals(["queued", "sending", "conflict"]);
export type ThreadOutboxItemState = typeof ThreadOutboxItemStateSchema.Type;

export const ThreadOutboxConflictSchema = Schema.Struct({
  reason: Schema.String,
  detectedAt: IsoDateTime,
  code: Schema.optional(Schema.String),
});
export type ThreadOutboxConflict = typeof ThreadOutboxConflictSchema.Type;

export type ThreadOutboxConflictResolution = "retry" | "discard";

export const QueuedThreadMessageSchema = Schema.Struct({
  schemaVersion: Schema.Literals([1, 2, THREAD_OUTBOX_SCHEMA_VERSION, 4]),
  environmentId: EnvironmentId,
  threadId: ThreadId,
  messageId: MessageId,
  commandId: CommandId,
  text: Schema.String,
  context: Schema.optional(OrchestrationMessageContext),
  attachments: Schema.Array(DraftComposerAttachmentSchema),
  modelSelection: Schema.optional(ModelSelection),
  dispatchMode: Schema.optional(Schema.Literals(["auto", "queue", "steer", "restart"])),
  compactBeforeSend: Schema.optional(Schema.Boolean),
  botSession: Schema.optional(Schema.Boolean),
  classificationUnknown: Schema.optional(Schema.Boolean),
  poolOwnerAtEnqueue: Schema.optional(Schema.NullOr(Schema.Struct({
    clusterId: Schema.String, nodeId: Schema.String, generation: Schema.String, rosterRevision: Schema.String,
  }))),
  runtimeMode: Schema.optional(RuntimeMode),
  interactionMode: Schema.optional(ProviderInteractionMode),
  creation: Schema.optional(QueuedThreadCreationSchema),
  outboxState: Schema.optional(ThreadOutboxItemStateSchema),
  conflict: Schema.optional(ThreadOutboxConflictSchema),
  createdAt: IsoDateTime,
});

const decodeStoredQueuedThreadMessage = Schema.decodeUnknownSync(QueuedThreadMessageSchema);
const encodeStoredQueuedThreadMessage = Schema.encodeUnknownSync(QueuedThreadMessageSchema);

export interface QueuedThreadCreation {
  readonly primaryHost?: EnvironmentId;
  readonly projectId: ProjectIdType;
  readonly projectTitle?: string;
  readonly projectCwd?: string;
  readonly workspaceMode: "local" | "worktree";
  readonly branch: string | null;
  readonly worktreePath: string | null;
  readonly startFromOrigin?: boolean;
  readonly pullRequestReference?: string;
}

export interface QueuedThreadMessage {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly messageId: MessageId;
  readonly commandId: CommandId;
  readonly text: string;
  readonly context?: OrchestrationMessageContext;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly modelSelection?: ModelSelectionType;
  readonly runtimeMode?: RuntimeModeType;
  readonly interactionMode?: ProviderInteractionModeType;
  /** Captured at enqueue because draining may occur long after the tap. */
  readonly dispatchMode?: ComposerDispatchMode;
  readonly compactBeforeSend?: boolean;
  readonly botSession?: boolean;
  /** No card at submission. If it never arrives, recover the text like a missing bot chat. */
  readonly classificationUnknown?: boolean;
  /** Only bot cards use this snapshot. null means the Hub was unavailable at submission. */
  readonly poolOwnerAtEnqueue?: ExpectedPoolOwner | null | undefined;
  readonly creation?: QueuedThreadCreation;
  readonly outboxState?: ThreadOutboxItemState;
  readonly conflict?: ThreadOutboxConflict;
  readonly createdAt: string;
}

export function isQueuedMessageInConflict(message: QueuedThreadMessage): boolean {
  return message.outboxState === "conflict" || message.conflict !== undefined;
}

export function resolveQueuedMessageState(
  message: QueuedThreadMessage,
  options?: { readonly sending?: boolean },
): ThreadOutboxItemState {
  if (isQueuedMessageInConflict(message)) return "conflict";
  if (options?.sending === true || message.outboxState === "sending") return "sending";
  return "queued";
}

export function markQueuedMessageConflict(
  message: QueuedThreadMessage,
  conflict: ThreadOutboxConflict,
): QueuedThreadMessage {
  return {
    ...message,
    outboxState: "conflict",
    conflict,
  };
}

export function clearQueuedMessageConflict(
  message: QueuedThreadMessage,
  nextCommandId?: CommandId,
): QueuedThreadMessage {
  const { conflict: _removedConflict, ...rest } = message;
  return {
    ...rest,
    ...(nextCommandId !== undefined ? { commandId: nextCommandId } : {}),
    outboxState: "queued",
  };
}

export interface ThreadSettingsSnapshot {
  readonly modelSelection: ModelSelectionType;
  readonly runtimeMode: RuntimeModeType;
  readonly interactionMode: ProviderInteractionModeType;
}

export function resolveQueuedThreadSettings(
  message: QueuedThreadMessage,
  thread: ThreadSettingsSnapshot,
  providers: ReadonlyArray<
    Pick<ServerProvider, "instanceId" | "showInteractionModeToggle"> & {
      readonly models: ReadonlyArray<Pick<ServerProviderModel, "slug" | "capabilities">>;
    }
  > = [],
): ThreadSettingsSnapshot {
  const modelSelection = withImplicitFastModeSelection(
    message.modelSelection ?? thread.modelSelection,
    providers,
  );
  const provider = providers.find(
    (candidate) => candidate.instanceId === modelSelection.instanceId,
  );
  return {
    modelSelection,
    runtimeMode: message.runtimeMode ?? thread.runtimeMode,
    interactionMode: resolveSendInteractionMode(provider, message.interactionMode, thread.interactionMode),
  };
}

export function modelSelectionsEqual(left: ModelSelectionType, right: ModelSelectionType): boolean {
  return (
    left.instanceId === right.instanceId &&
    left.model === right.model &&
    JSON.stringify(left.options ?? null) === JSON.stringify(right.options ?? null)
  );
}

export function encodeQueuedThreadMessage(message: QueuedThreadMessage): unknown {
  return encodeStoredQueuedThreadMessage({
    schemaVersion: THREAD_OUTBOX_SCHEMA_VERSION,
    ...message,
  });
}

export function decodeQueuedThreadMessage(value: unknown): QueuedThreadMessage {
  const { schemaVersion: _, ...message } = decodeStoredQueuedThreadMessage(value);
  return message;
}

export function groupQueuedThreadMessages(
  messages: ReadonlyArray<QueuedThreadMessage>,
): Record<string, ReadonlyArray<QueuedThreadMessage>> {
  const deduplicated = new Map<MessageId, QueuedThreadMessage>();
  for (const message of messages) {
    deduplicated.set(message.messageId, message);
  }

  const grouped: Record<string, Array<QueuedThreadMessage>> = {};
  for (const message of deduplicated.values()) {
    const threadKey = scopedThreadKey(message.environmentId, message.threadId);
    (grouped[threadKey] ??= []).push(message);
  }
  for (const queue of Object.values(grouped)) {
    queue.sort((left, right) => left.createdAt.localeCompare(right.createdAt));
  }
  return grouped;
}

export function flattenQueuedThreadMessages(
  queues: Record<string, ReadonlyArray<QueuedThreadMessage>>,
): ReadonlyArray<QueuedThreadMessage> {
  return Object.values(queues).flat();
}

export function threadOutboxRetryDelayMs(attempt: number): number {
  return Math.min(1_000 * 2 ** Math.max(0, attempt - 1), THREAD_OUTBOX_MAX_RETRY_DELAY_MS);
}

export type ThreadOutboxDeliveryAction = "wait" | "remove" | "send";

export function resolveThreadOutboxDeliveryAction(input: {
  readonly isCreation: boolean;
  readonly threadExists: boolean;
  readonly shellStatus: EnvironmentShellStatus;
  readonly environmentConnected: boolean;
  readonly threadBusy: boolean;
  /**
   * Set when the shell can leave idle subagent children out: absence alone is not deletion there,
   * only a settled family read without the row is.
   */
  readonly familyRead?: ThreadFamilyRead;
  /** True when a newly delivered thread creation has not yet appeared in the live shell list. */
  readonly creationPendingShell?: boolean;
}): ThreadOutboxDeliveryAction {
  if (input.isCreation) {
    if (input.threadExists) {
      return "remove";
    }
    // Wait for live shells; an unsynchronized list can hide delivered creations and cause duplicate re-issuance.
    return input.environmentConnected && input.shellStatus === "live" ? "send" : "wait";
  }
  if (!input.threadExists) {
    if (input.creationPendingShell) {
      return "wait";
    }
    return input.shellStatus === "live" &&
      (input.familyRead === undefined || input.familyRead === "settled")
      ? "remove"
      : "wait";
  }
  return input.environmentConnected ? "send" : "wait";
}

export type ThreadOutboxDispatchStep =
  | { readonly step: "wait" }
  | { readonly step: "remove" }
  | { readonly step: "retry" }
  | { readonly step: "restore"; readonly reason: string }
  | { readonly step: "send" };

export function resolveThreadOutboxDispatchStep(input: {
  readonly deliveryAction: ThreadOutboxDeliveryAction;
  readonly fileAttachments: ReadonlyArray<{ readonly name: string; readonly sizeBytes: number }>;
  readonly serverConfig: { readonly maxFileUploadBytes: number | undefined } | null;
}): ThreadOutboxDispatchStep {
  if (input.deliveryAction !== "send") {
    return { step: input.deliveryAction };
  }
  if (input.serverConfig === null) {
    return { step: "retry" };
  }
  if (input.fileAttachments.length === 0) {
    return { step: "send" };
  }
  const maxBytes = input.serverConfig.maxFileUploadBytes;
  if (maxBytes === undefined) {
    return { step: "restore", reason: "This server does not support file attachments." };
  }
  const effectiveMaxBytes = clampFileAttachmentUploadBytes(maxBytes);
  const oversized = input.fileAttachments.find(
    (attachment) => attachment.sizeBytes > effectiveMaxBytes,
  );
  return oversized
    ? { step: "restore", reason: fileAttachmentTooLargeMessage(oversized.name, effectiveMaxBytes) }
    : { step: "send" };
}

export function isQueuedThreadCreationSendable(message: QueuedThreadMessage): boolean {
  if (!message.creation) {
    return false;
  }
  const hasContent = message.text.trim().length > 0 || message.attachments.length > 0;
  if (!hasContent || message.modelSelection === undefined) {
    return false;
  }
  return message.creation.workspaceMode !== "worktree" || Boolean(message.creation.branch);
}

function errorMessage(error: unknown): string | null {
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error === "object" && error !== null && "message" in error) {
    return typeof error.message === "string" ? error.message : null;
  }
  return typeof error === "string" ? error : null;
}

/** True when the host connection dropped after a command was sent and its outcome is unknown. */
export function isResultUnknownOutboxError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  if ("_tag" in error && error._tag === "Goat2ResultUnknownError") return true;
  if (error instanceof Error && error.name === "Goat2ResultUnknownError") return true;
  if ("cause" in error && error.cause !== error && error.cause !== undefined) {
    return isResultUnknownOutboxError(error.cause);
  }
  return false;
}

/** Dispatch/auth rejections and unknown-outcome errors must never auto-retry; other typed failures may be disconnected transports and must retry. */
export function shouldRetryThreadOutboxDelivery(error: unknown): boolean {
  if (isResultUnknownOutboxError(error)) {
    return false;
  }
  if (typeof error === "object" && error !== null && "_tag" in error) {
    switch (error._tag) {
      case "OrchestrationDispatchCommandError":
      case "EnvironmentAuthorizationError":
        return false;
      case "ComposerAttachmentUploadError":
        return (
          "cause" in error && error.cause !== error && shouldRetryThreadOutboxDelivery(error.cause)
        );
      case "ConnectionTransientError":
      case "RpcClientError":
      case "EnvironmentRpcUnavailableError":
      case "EnvironmentNotRegisteredError":
        return true;
      default:
        break;
    }
  }
  return isTransportConnectionErrorMessage(errorMessage(error));
}

const CONFLICT_REASONS: ReadonlySet<string> = new Set([
  "idempotency_conflict",
  "unknown_outcome",
  "sequence_conflict",
  "stale_revision",
  "conflict",
]);

/** Extracts a normalized conflict code when a failed send is a conflict/unknown-outcome error. */
export function extractThreadOutboxConflictCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const rec = error as {
    readonly _tag?: unknown;
    readonly code?: unknown;
    readonly reason?: unknown;
    readonly detail?: unknown;
    readonly cause?: unknown;
  };
  if (rec._tag === "Goat2ResultUnknownError") return "unknown_outcome";
  if (typeof rec.reason === "string" && CONFLICT_REASONS.has(rec.reason)) return rec.reason;
  if (typeof rec.detail === "string" && CONFLICT_REASONS.has(rec.detail)) return rec.detail;
  if (rec.cause !== undefined && rec.cause !== error) {
    const nested = extractThreadOutboxConflictCode(rec.cause);
    if (nested !== undefined) return nested;
  }
  if (typeof rec.code === "string" && rec.code === "conflict") return "conflict";
  return undefined;
}

/** True when a failed send may have conflicted or left host state uncertain and needs user review. */
export function isThreadOutboxConflictError(error: unknown): boolean {
  return extractThreadOutboxConflictCode(error) !== undefined;
}

export type ThreadOutboxCommandStage = "settings-sync" | "start-turn";
export type ThreadOutboxFailureAction = "retry" | "restore" | "uncertain" | "conflict";

export function resolveThreadOutboxFailureAction(input: {
  readonly stage: ThreadOutboxCommandStage;
  readonly error: unknown;
  readonly interrupted: boolean;
}): ThreadOutboxFailureAction {
  if (input.stage === "settings-sync") return "retry";
  // A supervisor interrupt can beat the socket's lost-receipt error after dispatch.
  if (input.interrupted || isResultUnknownOutboxError(input.error)) return "uncertain";
  if (isThreadOutboxConflictError(input.error)) return "conflict";
  if (shouldRetryThreadOutboxDelivery(input.error)) return "retry";
  return "restore";
}

export type AcknowledgedThreadMessage = QueuedThreadMessage & {
  /** The server sequence that committed the message; older servers do not report it. */
  readonly sequence?: number;
};
