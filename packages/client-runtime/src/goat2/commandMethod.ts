import { GOAT2_NO_PROJECT_ROOT } from "@goat2/contracts-rs";
import {
  OrchestrationV2DispatchCommandError,
  OrchestrationV2GetThreadProjectionError,
  OrchestrationV2StopHeldTurnError,
  OrchestrationV2ThreadForkError,
  OrchestrationV2ThreadLaunchError,
  OrchestrationV2ThreadProjection,
  ThreadId,
  type ChatAttachment,
  type ComposerContextRecord as V1ComposerContextRecord,
  type ModelSelection as V1ModelSelection,
  type OrchestrationMessageContext,
  type OrchestrationV2Command,
  type OrchestrationV2DispatchCommandResult,
  type OrchestrationV2GetTurnItemInput,
  type OrchestrationV2GetTurnItemResult,
  type OrchestrationV2StopHeldTurnInput,
  type OrchestrationV2StopHeldTurnResult,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadForkRefusal,
  type OrchestrationV2ThreadForkResult,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadLaunchResult,
  type OrchestrationV2ThreadLaunchWorkspaceStrategy,
} from "@goat2/contracts";
import { serializeLegacyContextMessage } from "@goat2/shared/composerContextLegacySend";
import {
  formatComposerContextReference,
  replaceComposerContextReferences,
} from "@goat2/shared/composerContextReferences";
import { capabilityRecordApp } from "@goat2/shared/turnCapabilities";
import type {
  ChatAttachmentInput,
  ComposerContextRecord as Goat2ComposerContextRecord,
  EngineDriver,
  ForkWorktreeOptions,
  GoalControlAction,
  GoalControlResult,
  InputModeKnown,
  JsonValue,
  LogLine,
  ModelSelection as Goat2ModelSelection,
  StopAgentTarget,
  WorkspaceStrategy,
} from "@goat2/contracts-rs";
import {
  CONTEXT_MENTION_ID_PATTERN,
  MAX_COMPOSER_CONTEXT_RECORDS,
  MAX_CONTEXT_MENTION_ID_CHARS,
  sanitizeContextField,
  sanitizeContextLabel,
} from "@goat2/client";
import { remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import { buildPersistenceControlCommand } from "@goat2/client/persistence";
import { DateTime, Effect, Option, Schema, Stream } from "effect";
import { BOT_CHAT_UNAVAILABLE } from "../goatBot/availability.ts";
import type { BotChatTarget } from "../operations/commands.ts";
import type { CommandBody } from "./frames.ts";
import { verifiedBotChatOwner } from "./botMethods.ts";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId, REMOTE_MACHINE_ID_PREFIX, wireThread } from "./remoteThreadIdentity.ts";
import { isActiveChildBackgroundCard, isGoat2FolderProjectId } from "./shellProjection.ts";
import { supportsGoat2PlanMode } from "./providersConfig.ts";
import {
  decodeScopedTurnItemId,
  GOAT2_DECISION_QUESTION_ID,
  GOAT2_RESEND_QUESTION_ID,
  projectTurnItem,
} from "./threadProjection.ts";
import {
  getGoat2CheckpointTurn,
  getGoat2ChildCards,
  getGoat2Subagent,
  getGoat2Subagents,
  getGoat2ThreadQueue,
  getGoat2ThreadFollowUpMode,
  getGoat2ThreadProviderInstanceId,
  getGoat2ThreadSeq,
  recordGoat2AttachmentThread,
} from "./threadRegistry.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  remoteHostCapabilities,
  type makeGoat2Wire,
} from "./wire.ts";

const PLAN_UNAVAILABLE = "Plan mode isn't available for this engine on the connected machine.";

/**
 * A host refusal of a Plan request because of Plan itself (goat2-host: "Plan mode is not enabled" while the host's
 * Plan switch is off, or the provider's ServerProviderEntry.planMode reason such as "the selected provider does not
 * support Plan mode"). Any other not_allowed refusal of the same request (an archived bot, a missing grant) keeps
 * the host's own reason.
 */
function isPlanRefusal(
  input: { readonly type: string; readonly interactionMode?: string },
  error: unknown,
): boolean {
  return (
    input.interactionMode === "plan" &&
    (input.type === "thread.interaction-mode.set" || input.type === "thread.create" || input.type === "thread.launch") &&
    error instanceof Goat2CommandError &&
    error.reason === "not_allowed" &&
    /plan mode is not enabled|does not support plan mode|interaction mode is not enabled/i.test(error.message)
  );
}

const FOLDER_PROJECT_PREFIX = "goat2-folder:";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type DispatchMessageCommand = Extract<OrchestrationV2Command, { type: "message.dispatch" }>;
type ForkWorkspaceInput =
  | OrchestrationV2ThreadForkInput["workspace"]
  | Extract<OrchestrationV2Command, { type: "thread.fork" }>["workspace"];

let localSequence = 0;
const nextSequence = (): number => ++localSequence;

export const isGoat2SendOutcomeUnknown = (error: unknown): error is Goat2ResultUnknownError =>
  error instanceof Goat2ResultUnknownError;

const dispatchError = (input: OrchestrationV2Command, message: string, detail?: string, cause?: unknown) =>
  new OrchestrationV2DispatchCommandError({
    commandId: input.commandId,
    commandType: input.type,
    message,
    ...(detail !== undefined ? { detail } : {}),
    ...(cause !== undefined ? { cause } : {}),
  });

interface AuthoritativeChildRunState {
  readonly activeRunId: string | null;
  readonly queued: number;
  readonly title: string | null;
}

/**
 * Authoritatively queries a child thread's current active run and queue count directly from the
 * host via a one-shot `subscribe_thread`, for clients that subscribed only to the parent thread
 * (or whose `subscribe_cards` cache has not yet delivered the child card).
 */
function resolveAuthoritativeChildRun(
  wire: Wire,
  childThreadId: string,
): Effect.Effect<AuthoritativeChildRunState, unknown> {
  return Effect.gen(function* () {
    let activeRunId: string | null = null;
    let title: string | null = null;
    const queuedInputIds = new Set<string>();
    const applyLine = (line: LogLine) => {
      switch (line.type) {
        case "checkpoint":
          activeRunId =
            typeof line.fold.activeRunId === "string" && line.fold.activeRunId.length > 0
              ? line.fold.activeRunId
              : typeof line.card.activeRunId === "string" && line.card.activeRunId.length > 0
                ? line.card.activeRunId
                : null;
          if (typeof line.card.title === "string" && line.card.title.trim().length > 0) {
            title = line.card.title.trim();
          }
          queuedInputIds.clear();
          for (const queued of line.fold.queuedInputs) {
            queuedInputIds.add(queued.inputId);
          }
          break;
        case "thread.created":
          title = line.title;
          break;
        case "thread.changed":
          if (typeof line.title === "string") title = line.title;
          break;
        case "input.accepted":
          queuedInputIds.add(line.inputId);
          break;
        case "input.changed":
          // Only `cancelled: true` removes a queued input; `startsRun: false` withdraws
          // start admission while keeping the input queued (fold.rs:445-450, log.rs:615-619).
          if (line.cancelled === true) {
            queuedInputIds.delete(line.inputId);
          }
          break;
        case "input.steering":
          queuedInputIds.delete(line.inputId);
          break;
        case "input.delivered":
          if (
            line.outcome === "accepted" ||
            line.outcome === "refused" ||
            line.outcome === "unknown"
          ) {
            queuedInputIds.delete(line.inputId);
          } else if (line.outcome === "declined") {
            queuedInputIds.add(line.inputId);
          }
          break;
        case "run.started":
          activeRunId = line.runId;
          for (const inputId of line.inputIds) queuedInputIds.delete(inputId);
          break;
        case "run.finished":
          if (activeRunId === line.runId) activeRunId = null;
          break;
        default:
          break;
      }
    };
    let caughtUp: AuthoritativeChildRunState | null = null;
    yield* wire
      .subscribe({ type: "subscribe_thread", threadId: childThreadId, after: null })
      .pipe(
      Stream.takeUntil((frame) => {
        if (frame.type === "thread_reset") {
          activeRunId = null;
          queuedInputIds.clear();
          if (frame.reason === "thread_missing") {
            caughtUp = { activeRunId: null, queued: 0, title: null };
            return true;
          }
          return false;
        }
        if (frame.type === "thread_event") {
          applyLine(frame.line);
          return false;
        }
        if (frame.type === "thread_event_batch") {
          for (const line of frame.lines) applyLine(line);
          return false;
        }
        if (frame.type === "thread_caught_up") {
          const foldActive =
            typeof frame.fold?.activeRunId === "string" && frame.fold.activeRunId.length > 0
              ? frame.fold.activeRunId
              : null;
          const cardActive =
            typeof frame.card?.activeRunId === "string" && frame.card.activeRunId.length > 0
              ? frame.card.activeRunId
              : null;
          const cardTitle =
            typeof frame.card?.title === "string" && frame.card.title.trim().length > 0
              ? frame.card.title.trim()
              : null;
          const foldQueued = Array.isArray(frame.fold?.queuedInputs)
            ? frame.fold.queuedInputs.length
            : queuedInputIds.size;
          caughtUp = {
            activeRunId: cardActive ?? foldActive ?? activeRunId,
            queued: frame.card?.status === "queued" ? Math.max(1, foldQueued) : foldQueued,
            title: cardTitle ?? title,
          };
          return true;
        }
        return false;
      }),
      Stream.runDrain,
    );
    return caughtUp ?? { activeRunId, queued: queuedInputIds.size, title };
  }).pipe(
    Effect.timeout("5 seconds"),
    Effect.catchIf(
      (err) => err instanceof Goat2SubscriptionError && err.code === "thread_not_found",
      () =>
        Effect.succeed<AuthoritativeChildRunState>({
          activeRunId: null,
          queued: 0,
          title: null,
        }),
    ),
  );
}

function mapSendInputMode(wire: Wire, input: DispatchMessageCommand): InputModeKnown {
  if (input.dispatchMode.type === "steer_active") return "steer";
  if (input.dispatchMode.type === "restart_active") return "interrupt";
  if (input.deliveryIntent === "steer") return "steer";
  if (input.deliveryIntent === "restart") return "interrupt";
  if (input.dispatchMode.type === "start_immediately") {
    const mode = getGoat2ThreadFollowUpMode(wire, input.threadId);
    if (mode === "steer" || mode === "collect") return mode;
  }
  return "followup";
}

export function mapChatAttachments<E>(
  attachments: ReadonlyArray<ChatAttachment>,
  onUnsupported: (attachmentType: string) => E,
): Effect.Effect<Array<ChatAttachmentInput> | undefined, E> {
  if (attachments.length === 0) return Effect.succeed(undefined);
  const mapped: Array<ChatAttachmentInput> = [];
  for (const attachment of attachments) {
    if (attachment.type !== "image" && attachment.type !== "file") {
      return Effect.fail(onUnsupported(attachment.type));
    }
    mapped.push({
      type: attachment.type,
      id: attachment.id,
      name: attachment.name,
      mimeType: attachment.mimeType,
      sizeBytes: attachment.sizeBytes,
    });
  }
  return Effect.succeed(mapped);
}

function mapAttachments(
  input: DispatchMessageCommand,
): Effect.Effect<Array<ChatAttachmentInput> | undefined, OrchestrationV2DispatchCommandError> {
  return mapChatAttachments(input.attachments, (attachmentType) =>
    dispatchError(input, `Attachment type "${attachmentType}" is not supported by this host`),
  );
}

function mapModelSelection(selection: V1ModelSelection): Goat2ModelSelection {
  return {
    instanceId: selection.instanceId,
    model: selection.model,
    ...(selection.options !== undefined
      ? { options: selection.options.map((opt) => ({ id: opt.id, value: opt.value })) }
      : {}),
  };
}

function resolveProjectTarget(
  projectId: string,
  explicitCwd?: string | null,
): { readonly projectId?: string; readonly cwd?: string } {
  const trimmedCwd = explicitCwd?.trim();
  if (isGoat2FolderProjectId(projectId)) {
    const folderCwd = projectId.slice(FOLDER_PROJECT_PREFIX.length).trim();
    const cwd = trimmedCwd || (folderCwd === GOAT2_NO_PROJECT_ROOT ? undefined : folderCwd) || undefined;
    return cwd !== undefined ? { cwd } : {};
  }
  return {
    projectId,
    ...(trimmedCwd ? { cwd: trimmedCwd } : {}),
  };
}

function mapWorkspaceStrategy(strategy: OrchestrationV2ThreadLaunchWorkspaceStrategy): WorkspaceStrategy {
  switch (strategy.type) {
    case "root":
      return { type: "root", ...(strategy.branch !== undefined ? { branch: strategy.branch } : {}) };
    case "existing_worktree":
      return {
        type: "existing_worktree",
        worktreePath: strategy.worktreePath,
        ...(strategy.branch !== undefined ? { branch: strategy.branch } : {}),
      };
    case "worktree":
      return {
        type: "worktree",
        ...(strategy.baseRef !== undefined ? { baseRef: strategy.baseRef } : {}),
        ...(strategy.branch !== undefined ? { branch: strategy.branch } : {}),
        ...(strategy.startFromOrigin !== undefined ? { startFromOrigin: strategy.startFromOrigin } : {}),
      };
  }
}

function mapForkWorktree(workspace: ForkWorkspaceInput): ForkWorktreeOptions | undefined {
  if (!workspace) return undefined;
  if ("type" in workspace) {
    if (workspace.type !== "worktree") return undefined;
    return workspace.includeUncommitted === undefined ? {} : { includeUncommitted: workspace.includeUncommitted };
  }
  return {};
}

const KNOWN_ENGINE_DRIVERS: ReadonlySet<string> = new Set([
  "codex",
  "claudeAgent",
  "grok",
  "fx",
  "antigravity",
  "opencode",
  "cursor",
  "muse",
  "pi",
  "omo",
  "mhc",
]);

function toEngineDriver(driver: string): EngineDriver {
  if (KNOWN_ENGINE_DRIVERS.has(driver)) {
    return driver as Exclude<EngineDriver, { acpRegistry: { agentId: string } }>;
  }
  return { acpRegistry: { agentId: driver } };
}

function computeReorderedQueue(
  current: ReadonlyArray<string>,
  runId: string,
  beforeRunId: string | null,
): Array<string> {
  const next = current.filter((id) => id !== runId);
  if (beforeRunId === null) {
    next.push(runId);
    return next;
  }
  const index = next.indexOf(beforeRunId);
  if (index >= 0) {
    next.splice(index, 0, runId);
    return next;
  }
  // Never fabricate an unknown beforeRunId that is not in the queue.
  next.push(runId);
  return next;
}


function toValidMentionId(raw: string, used: Set<string>, index: number): string {
  let base = raw.replace(/[^A-Za-z0-9_-]/g, "_").slice(0, MAX_CONTEXT_MENTION_ID_CHARS);
  if (base.length === 0 || !CONTEXT_MENTION_ID_PATTERN.test(base)) {
    base = `ctx_${index + 1}`;
  }
  let candidate = base;
  let suffix = 2;
  while (used.has(candidate)) {
    const tail = `_${suffix++}`;
    candidate = `${base.slice(0, MAX_CONTEXT_MENTION_ID_CHARS - tail.length)}${tail}`;
  }
  used.add(candidate);
  return candidate;
}

function escapeReadableMarkdownLabel(label: string): string {
  return label
    .replace(/\s+/g, " ")
    .trim()
    .replace(/[\\[\]]/g, (ch) => (ch === "[" ? "&#91;" : ch === "]" ? "&#93;" : "\\\\"));
}

function firstNonEmptyText(...values: ReadonlyArray<string | undefined>): string {
  for (const value of values) {
    if (typeof value === "string" && value.trim().length > 0) return value;
  }
  return "";
}

function renderMappedReadableReference(record: V1ComposerContextRecord): string | null {
  if (record.kind === "thread" && "threadId" in record) {
    const remote = decodeRemoteMachineThreadId(record.threadId);
    const rawThreadId = remote ? remote.threadId : record.threadId;
    const title = escapeReadableMarkdownLabel(
      firstNonEmptyText(record.title, record.label, rawThreadId),
    );
    const safeId = encodeURIComponent(rawThreadId.trim());
    const host = firstNonEmptyText(
      "host" in record && typeof record.host === "string" ? record.host : undefined,
      remote?.nodeId,
    ).trim();
    return host
      ? `[Thread: ${title}](thread:${encodeURIComponent(host)}:${safeId})`
      : `[Thread: ${title}](thread:${safeId})`;
  }
  if (record.kind === "capability" && "capability" in record) {
    const app = capabilityRecordApp(record);
    if (app) {
      const name = escapeReadableMarkdownLabel(firstNonEmptyText(app.name, record.label, app.id));
      return `[@${name}](app:${encodeURIComponent(app.id.trim())})`;
    }
    return null;
  }
  if (record.kind === "preview-tab" && "tabId" in record) {
    const title = firstNonEmptyText(record.title, record.label, record.tabId).trim();
    return `@tab(${record.environmentId}/${record.browserInstanceId}/${record.tabId}; ${title}; ${record.url})`;
  }
  return null;
}

function toGoat2ContextRecord(
  record: V1ComposerContextRecord,
  usedIds: Set<string>,
  index: number,
): Goat2ComposerContextRecord | null {
  if (record.kind === "thread" && "threadId" in record) {
    const remote = decodeRemoteMachineThreadId(record.threadId);
    const threadId = sanitizeContextField(remote ? remote.threadId : record.threadId);
    if (threadId === undefined) return null;
    const title = sanitizeContextLabel(record.title) ?? sanitizeContextLabel(record.label);
    const hostName = sanitizeContextLabel(
      "host" in record && typeof record.host === "string" ? record.host : undefined,
    );
    const mentionId = toValidMentionId(record.contextId, usedIds, index);
    return {
      kind: "thread",
      mentionId,
      threadId,
      ...(title !== undefined ? { title } : {}),
      ...(remote !== null
        ? { machine: { nodeId: remote.nodeId, name: hostName ?? remote.nodeId } }
        : {}),
    };
  }
  if (record.kind === "capability" && "capability" in record) {
    const app = capabilityRecordApp(record);
    if (!app) return null;
    const appBundleId = sanitizeContextField(app.id);
    if (appBundleId === undefined) return null;
    const name = sanitizeContextLabel(app.name) ?? sanitizeContextLabel(record.label);
    const mentionId = toValidMentionId(record.contextId, usedIds, index);
    return {
      kind: "app",
      mentionId,
      appBundleId,
      ...(name !== undefined ? { name } : {}),
    };
  }
  if (record.kind === "preview-tab" && "tabId" in record) {
    const tabId = sanitizeContextField(record.tabId);
    if (tabId === undefined) return null;
    const title = sanitizeContextLabel(record.title) ?? sanitizeContextLabel(record.label);
    const url = sanitizeContextField(record.url);
    const environmentId = sanitizeContextField(record.environmentId);
    const browserInstanceId = sanitizeContextField(record.browserInstanceId);
    const mentionId = toValidMentionId(record.contextId, usedIds, index);
    return {
      kind: "tab",
      mentionId,
      tabId,
      ...(title !== undefined ? { title } : {}),
      ...(url !== undefined ? { url } : {}),
      ...(environmentId !== undefined ? { environmentId } : {}),
      ...(browserInstanceId !== undefined ? { browserInstanceId } : {}),
    };
  }
  return null;
}

function prepareGoat2MessageWithContext(
  text: string,
  context: OrchestrationMessageContext | undefined,
  options?: {
    /**
     * False writes every record into the text: a start relayed to another machine carries no
     * contextRecords (execute_remote_start), so structured records would be dropped there.
     */
    readonly structuredRecords?: boolean;
  },
): {
  readonly text: string;
  readonly contextRecords?: Array<Goat2ComposerContextRecord>;
} {
  const records = context?.records ?? [];
  if (records.length === 0) return { text };
  const structured = options?.structuredRecords !== false;

  const mappedRecords: Array<Goat2ComposerContextRecord> = [];
  const mappedById = new Map<string, V1ComposerContextRecord>();
  const unmappedRecords: Array<V1ComposerContextRecord> = [];
  const usedIds = new Set<string>();

  for (const [i, record] of records.entries()) {
    const mapped =
      structured && mappedRecords.length < MAX_COMPOSER_CONTEXT_RECORDS
        ? toGoat2ContextRecord(record, usedIds, i)
        : null;
    if (mapped !== null) {
      mappedRecords.push(mapped);
      mappedById.set(record.contextId, record);
    } else {
      unmappedRecords.push(record);
    }
  }

  let preparedText = replaceComposerContextReferences(text, (ref) => {
    const mapped = mappedById.get(ref.contextId);
    if (mapped) {
      return renderMappedReadableReference(mapped) ?? mapped.label;
    }
    return formatComposerContextReference(ref);
  });

  if (unmappedRecords.length > 0) {
    preparedText = serializeLegacyContextMessage({
      text: preparedText,
      records: unmappedRecords,
    });
  }

  return {
    text: preparedText,
    ...(mappedRecords.length > 0 ? { contextRecords: mappedRecords } : {}),
  };
}

function buildCommandBody(
  wire: Wire,
  input: OrchestrationV2Command & BotChatTarget,
): Effect.Effect<CommandBody, OrchestrationV2DispatchCommandError> {
  switch (input.type) {
    case "message.dispatch":
      return Effect.gen(function* () {
        const attachments = yield* mapAttachments(input);
        const owner = yield* verifiedBotChatOwner(wire, input.botChat);
        if (owner === null) return yield* Effect.fail(dispatchError(input, BOT_CHAT_UNAVAILABLE));
        const workspaceStrategy =
          input.dispatchMode.type === "defer_start" && input.dispatchMode.workspaceStrategy !== undefined
            ? mapWorkspaceStrategy(input.dispatchMode.workspaceStrategy)
            : undefined;
        const prepared = prepareGoat2MessageWithContext(input.text, input.context);
        return {
          type: "send_input" as const,
          threadId: input.threadId,
          ...(owner ? { expectedPoolOwner: owner } : {}),
          text: prepared.text,
          mode: mapSendInputMode(wire, input),
          ...(attachments !== undefined ? { attachments } : {}),
          ...(workspaceStrategy !== undefined ? { workspaceStrategy } : {}),
          ...(prepared.contextRecords !== undefined
            ? { contextRecords: prepared.contextRecords }
            : {}),
        };
      });
    case "thread.stop":
    case "run.interrupt":
      return Effect.succeed<CommandBody>({ type: "stop_thread", threadId: input.threadId });
    case "thread.archive":
    case "thread.unarchive":
      return Effect.succeed<CommandBody>({
        type: "archive_thread",
        threadId: input.threadId,
        archived: input.type === "thread.archive",
      });
    case "thread.delete":
      return Effect.succeed<CommandBody>({ type: "delete_thread", threadId: input.threadId });
    case "thread.settle":
      return Effect.succeed<CommandBody>({
        type: "settle_thread",
        threadId: input.threadId,
        ...(input.expectedLatestRunId !== undefined
          ? { expectedLatestRunId: input.expectedLatestRunId }
          : {}),
      });
    case "thread.unsettle":
      return Effect.succeed<CommandBody>({ type: "unsettle_thread", threadId: input.threadId });
    case "thread.auto-settle.set":
      return Effect.succeed<CommandBody>({
        type: "set_auto_settle",
        threadId: input.threadId,
        enabled: input.enabled,
      });
    case "thread.snooze":
      return Effect.succeed<CommandBody>({
        type: "snooze_thread",
        threadId: input.threadId,
        snoozedUntil: input.snoozedUntil,
      });
    case "thread.unsnooze":
      return Effect.succeed<CommandBody>({ type: "unsnooze_thread", threadId: input.threadId });
    case "thread.pin":
      return Effect.succeed<CommandBody>({
        type: "pin_thread",
        threadId: input.threadId,
        ...(input.orderKey !== undefined ? { orderKey: input.orderKey } : {}),
      });
    case "thread.unpin":
      return Effect.succeed<CommandBody>({ type: "unpin_thread", threadId: input.threadId });
    case "thread.pin.reorder":
      return Effect.succeed<CommandBody>({
        type: "reorder_pinned_thread",
        threadId: input.threadId,
        orderKey: input.orderKey,
      });
    case "thread.visit":
      return Effect.succeed<CommandBody>({
        type: "mark_read",
        threadId: input.threadId,
        // Host clamps seq to the latest log sequence when the card seq has not been observed yet.
        seq: getGoat2ThreadSeq(wire, input.threadId) ?? Number.MAX_SAFE_INTEGER,
      });
    case "thread.metadata.update": {
      if (input.regenerateTitle === true) {
        return Effect.succeed<CommandBody>({
          type: "regenerate_thread_title",
          threadId: input.threadId,
        });
      }
      if (input.title !== undefined) {
        return Effect.succeed<CommandBody>({
          type: "rename_thread",
          threadId: input.threadId,
          title: input.title,
        });
      }
      if (input.worktreePath !== undefined || input.branch !== undefined) {
        const workspaceStrategy: WorkspaceStrategy =
          typeof input.worktreePath === "string" && input.worktreePath.trim().length > 0
            ? {
                type: "existing_worktree",
                worktreePath: input.worktreePath,
                ...(typeof input.branch === "string" ? { branch: input.branch } : {}),
              }
            : {
                type: "root",
                ...(typeof input.branch === "string" ? { branch: input.branch } : {}),
              };
        return Effect.succeed<CommandBody>({
          type: "change_thread_workspace",
          threadId: input.threadId,
          workspaceStrategy,
          ...(input.expectedWorktreePath !== undefined
            ? { expectedWorktreePath: input.expectedWorktreePath }
            : {}),
          ...(input.expectedBranch !== undefined ? { expectedBranch: input.expectedBranch } : {}),
        });
      }
      return Effect.fail(
        dispatchError(input, `Command "${input.type}" is not supported by this host`),
      );
    }
    case "thread.runtime-mode.set":
      return Effect.succeed<CommandBody>({
        type: "change_thread",
        threadId: input.threadId,
        runtimeMode: input.runtimeMode,
      });
    case "thread.interaction-mode.set": {
      // A local thread's Plan switch is checked against the provider's advertised Plan capability before any frame
      // leaves; a thread on another machine goes to the paired host, which owns that machine's capability.
      if (
        input.interactionMode === "plan" &&
        decodeRemoteMachineThreadId(input.threadId) === null &&
        !supportsGoat2PlanMode(wire, getGoat2ThreadProviderInstanceId(wire, input.threadId))
      ) {
        return Effect.fail(dispatchError(input, PLAN_UNAVAILABLE));
      }
      return Effect.succeed<CommandBody>({
        type: "change_thread",
        threadId: input.threadId,
        interactionMode: input.interactionMode,
      });
    }
    case "thread.model-selection.set":
    case "provider.switch":
      return Effect.succeed<CommandBody>({
        type: "change_thread",
        threadId: input.threadId,
        modelSelection: mapModelSelection(input.modelSelection),
      });
    case "prepared-run.retry":
      return Effect.succeed<CommandBody>({
        type: "retry_thread",
        threadId: input.threadId,
        ...(input.skipSetup !== undefined ? { skipSetup: input.skipSetup } : {}),
        ...(input.skipSetup === true ? { expectedRunId: input.runId } : {}),
      });
    case "queue.resume":
      return Effect.succeed<CommandBody>({ type: "resume_queue", threadId: input.threadId });
    case "subagent.stop": {
      const subagent = getGoat2Subagent(wire, input.threadId, input.subagentId);
      if (subagent?.origin === "app_owned" && subagent.childThreadId !== null) {
        const childThreadId = subagent.childThreadId;
        const childCard = getGoat2ChildCards(wire, input.threadId).find(
          (card) => card.id === childThreadId,
        );
        // Queued app-owned children with no active run cannot match a host `expectedRunId` fence;
        // stop and hold their queue with `stop_thread`, matching parent `thread.stop`.
        if (
          subagent.childActiveRunId == null &&
          childCard?.status === "queued" &&
          !childCard.activeRunId
        ) {
          return Effect.succeed<CommandBody>({
            type: "stop_thread",
            threadId: childThreadId,
          });
        }
        const knownRunId =
          typeof subagent.childActiveRunId === "string" && subagent.childActiveRunId.length > 0
            ? subagent.childActiveRunId
            : typeof childCard?.activeRunId === "string" && childCard.activeRunId.length > 0
              ? childCard.activeRunId
              : null;
        if (knownRunId !== null) {
          return Effect.succeed<CommandBody>({
            type: "stop_agents",
            threadId: input.threadId,
            targets: [
              {
                kind: "thread",
                threadId: childThreadId,
                expectedRunId: knownRunId,
              },
            ],
          });
        }
        if (childCard === undefined && decodeRemoteMachineThreadId(input.threadId) === null) {
          return resolveAuthoritativeChildRun(wire, childThreadId).pipe(
            Effect.flatMap((resolved): Effect.Effect<CommandBody, OrchestrationV2DispatchCommandError> => {
              if (resolved.activeRunId !== null) {
                return Effect.succeed<CommandBody>({
                  type: "stop_agents",
                  threadId: input.threadId,
                  targets: [
                    {
                      kind: "thread",
                      threadId: childThreadId,
                      expectedRunId: resolved.activeRunId,
                    },
                  ],
                });
              }
              if (resolved.queued > 0) {
                return Effect.succeed<CommandBody>({
                  type: "stop_thread",
                  threadId: childThreadId,
                });
              }
              return Effect.fail(
                dispatchError(
                  input,
                  "Child run changed or is no longer running; check child status",
                  "not_running",
                ),
              );
            }),
            Effect.mapError((error) =>
              error instanceof OrchestrationV2DispatchCommandError
                ? error
                : dispatchError(
                    input,
                    error instanceof Error ? error.message : String(error),
                    undefined,
                    error,
                  ),
            ),
          );
        }
      }
      const target: StopAgentTarget =
        subagent?.origin === "app_owned" && subagent.childThreadId !== null
          ? {
              kind: "thread",
              threadId: subagent.childThreadId,
              expectedRunId: subagent.childActiveRunId ?? subagent.runId ?? input.runId,
            }
          : subagent !== undefined
            ? {
                kind: "native",
                driver: toEngineDriver(subagent.driver),
                subagentId: subagent.subagentId,
                expectedRunId: subagent.runId ?? input.runId,
              }
            : {
                kind: "thread",
                threadId: input.subagentId,
                expectedRunId: input.runId,
              };
      return Effect.succeed<CommandBody>({
        type: "stop_agents",
        threadId: input.threadId,
        targets: [target],
      });
    }
    case "queued-run.edit":
      return Effect.succeed<CommandBody>({
        type: "edit_queued",
        threadId: input.threadId,
        inputId: input.runId,
        text: input.text,
      });
    case "queued-run.cancel":
      return Effect.succeed<CommandBody>({
        type: "cancel_queued",
        threadId: input.threadId,
        inputId: input.runId,
      });
    case "queued-run.reorder": {
      const currentQueue = getGoat2ThreadQueue(wire, input.threadId);
      const inputIds = computeReorderedQueue(currentQueue, input.runId, input.beforeRunId);
      return Effect.succeed<CommandBody>({
        type: "reorder_queued",
        threadId: input.threadId,
        inputIds,
      });
    }
    case "queued-message.promote-to-steer":
      return Effect.succeed<CommandBody>({
        type: "promote_to_steer",
        threadId: input.threadId,
        inputId: input.queuedRunId,
      });
    case "checkpoint.rollback": {
      const turn = getGoat2CheckpointTurn(wire, input.threadId, input.checkpointId);
      if (turn === undefined) {
        return Effect.fail(
          dispatchError(
            input,
            "Checkpoint turn is unknown; refusing to roll back without an authoritative turn",
          ),
        );
      }
      return Effect.succeed<CommandBody>({
        type: "revert_checkpoint",
        threadId: input.threadId,
        turn,
        restoreFiles: input.restoreFiles ?? true,
      });
    }
    case "thread.merge_back": {
      const runId = input.sourcePoint.type === "run" ? input.sourcePoint.runId : undefined;
      return Effect.succeed<CommandBody>({
        type: "merge_back",
        threadId: input.sourceThreadId,
        targetThreadId: input.targetThreadId,
        ...(runId !== undefined ? { runId } : {}),
      });
    }
    case "runtime-request.respond": {
      if (input.decision !== undefined) {
        return Effect.succeed<CommandBody>({
          type: "resolve_request",
          threadId: input.threadId,
          requestId: input.requestId,
          outcome: input.decision,
          ...(input.feedback !== undefined ? { text: input.feedback } : {}),
        });
      }
      if (input.answers !== undefined) {
        // The GOAT 2 wire has no field for files attached to an answer (ResolveRequest in
        // crates/goat2-contracts/src/subscribe.rs), and desktop GOAT 2 has no answer-attachment path.
        // Refuse visibly instead of resolving the question with the text alone, which would silently
        // drop the attachment. GOAT 1 parity (backlog): the server claims the uploads
        // (apps/server/src/orchestration-v2/ThreadMessageIntake.ts, runtime-request.respond branch)
        // and appendUserInputAttachmentPaths (apps/server/src/provider/userInputAttachments.ts) appends
        // quoted file references to each answer before it reaches the provider.
        if (
          input.attachmentsByQuestionId !== undefined &&
          Object.values(input.attachmentsByQuestionId).some((items) => items.length > 0)
        ) {
          return Effect.fail(
            dispatchError(
              input,
              "Files can't be attached to an answer yet. Answer without the file, then send the file as a normal message in this thread.",
            ),
          );
        }
        const answerEntries = Object.entries(input.answers);
        if (answerEntries.length === 1 && answerEntries[0]?.[0] === GOAT2_RESEND_QUESTION_ID) {
          const rawChoice = answerEntries[0][1];
          const choice =
            typeof rawChoice === "string"
              ? rawChoice.trim()
              : Array.isArray(rawChoice) && rawChoice.length === 1 && typeof rawChoice[0] === "string"
                ? rawChoice[0].trim()
                : "";
          const normalized = choice.toLowerCase();
          const outcome =
            normalized === "resend"
              ? ("resend" as const)
              : normalized === "dropped" || normalized === "drop"
                ? ("dropped" as const)
                : null;
          if (outcome === null) {
            return Effect.fail(dispatchError(input, "Resend answer requires 'resend' or 'dropped'"));
          }
          return Effect.succeed<CommandBody>({
            type: "resolve_request",
            threadId: input.threadId,
            requestId: input.requestId,
            outcome,
            ...(input.feedback !== undefined ? { text: input.feedback } : {}),
          });
        }
        if (answerEntries.length === 1 && answerEntries[0]?.[0] === GOAT2_DECISION_QUESTION_ID) {
          const rawChoice = answerEntries[0][1];
          const optionId =
            typeof rawChoice === "string"
              ? rawChoice.trim()
              : Array.isArray(rawChoice) && rawChoice.length === 1 && typeof rawChoice[0] === "string"
                ? rawChoice[0].trim()
                : "";
          if (optionId.length === 0) {
            return Effect.fail(dispatchError(input, "Decision answer requires a non-empty optionId"));
          }
          return Effect.succeed<CommandBody>({
            type: "resolve_request",
            threadId: input.threadId,
            requestId: input.requestId,
            outcome: "decided",
            optionId,
            ...(input.feedback !== undefined ? { text: input.feedback } : {}),
          });
        }
        return Effect.succeed<CommandBody>({
          type: "resolve_request",
          threadId: input.threadId,
          requestId: input.requestId,
          outcome: "answered",
          answers: input.answers as Record<string, JsonValue>,
          ...(input.feedback !== undefined ? { text: input.feedback } : {}),
        });
      }
      return Effect.fail(dispatchError(input, "runtime-request.respond requires decision or answers"));
    }
    case "thread.user-input.dismiss":
      return Effect.succeed<CommandBody>({
        type: "resolve_request",
        threadId: input.threadId,
        requestId: input.requestId,
        outcome: "cancel",
      });
    case "thread.create": {
      if (input.interactionMode !== "default" && !supportsGoat2PlanMode(wire, input.modelSelection.instanceId)) {
        return Effect.fail(
          dispatchError(
            input,
            PLAN_UNAVAILABLE,
          ),
        );
      }
      const initialAttachments = input.initialMessage?.attachments ?? [];
      return mapChatAttachments(initialAttachments, (attachmentType) =>
        dispatchError(input, `Attachment type "${attachmentType}" is not supported by this host`),
      ).pipe(
        Effect.map((attachments): CommandBody => {
          const target = resolveProjectTarget(input.projectId, input.worktreePath);
          const workspaceStrategy: WorkspaceStrategy | undefined =
            input.initialMessage?.workspaceStrategy !== undefined
              ? mapWorkspaceStrategy(input.initialMessage.workspaceStrategy)
              : input.worktreePath
                ? {
                    type: "existing_worktree",
                    worktreePath: input.worktreePath,
                    ...(input.branch ? { branch: input.branch } : {}),
                  }
                : input.branch
                  ? { type: "root", branch: input.branch }
                  : undefined;
          const prepared =
            input.initialMessage !== undefined
              ? prepareGoat2MessageWithContext(
                  input.initialMessage.text,
                  input.initialMessage.context,
                )
              : undefined;
          return {
            type: "start_thread",
            kind: "user",
            ...(input.title ? { title: input.title } : {}),
            modelSelection: mapModelSelection(input.modelSelection),
            runtimeMode: input.runtimeMode,
            ...(input.interactionMode !== "default"
              ? { interactionMode: input.interactionMode }
              : {}),
            ...(target.projectId !== undefined ? { projectId: target.projectId } : {}),
            ...(target.cwd !== undefined ? { cwd: target.cwd } : {}),
            ...(input.sideChatOf !== undefined ? { sideChatOf: input.sideChatOf } : {}),
            ...(prepared !== undefined ? { text: prepared.text } : {}),
            ...(attachments !== undefined ? { attachments } : {}),
            ...(workspaceStrategy !== undefined ? { workspaceStrategy } : {}),
            ...(prepared?.contextRecords !== undefined
              ? { contextRecords: prepared.contextRecords }
              : {}),
          };
        }),
      );
    }
    case "thread.fork": {
      if (input.sideChat === true) {
        return Effect.fail(dispatchError(input, "Side chat fork is not supported by this host"));
      }
      if (input.sourcePoint.type === "checkpoint") {
        return Effect.fail(dispatchError(input, "Checkpoint fork is not supported by this host"));
      }
      const runId = input.sourcePoint.type === "run" ? input.sourcePoint.runId : undefined;
      const worktree = mapForkWorktree(input.workspace);
      return Effect.succeed<CommandBody>({
        type: "fork_thread",
        threadId: input.sourceThreadId,
        ...(runId !== undefined ? { runId } : {}),
        ...(input.title ? { title: input.title } : {}),
        ...(worktree !== undefined ? { worktree } : {}),
      });
    }
    default:
      return Effect.fail(
        dispatchError(input, `Command "${input.type}" is not supported by this host`),
      );
  }
}

function mapDispatchError(input: OrchestrationV2Command, error: unknown): unknown {
  // Preserve unknown-outcome failures directly so callers never auto-resend a command whose
  // effect on the host is uncertain (operations/dispatch.ts and thread-outbox-model.ts).
  if (error instanceof Goat2ResultUnknownError) return error;
  if (error instanceof Goat2CommandError) {
    if (error.code === "unknown_outcome") {
      return new Goat2ResultUnknownError({ code: 0, reason: error.reason });
    }
    if (
      error.code === "not_allowed" ||
      error.code === "unsupported" ||
      error.reason === "not_allowed" ||
      error.reason === "not_available"
    ) {
      return dispatchError(
        input,
        isPlanRefusal(input, error)
          ? PLAN_UNAVAILABLE
          : error.message.trim() || "This operation is not supported on this connection",
        "unsupported",
        error,
      );
    }
    return dispatchError(input, error.message, error.reason, error);
  }
  if (error instanceof Goat2WireClosedError) {
    return dispatchError(
      input,
      "GOAT 2 wire is closed before command could be sent",
      error.reason || undefined,
      error,
    );
  }
  return dispatchError(input, error instanceof Goat2WireError ? error.message : String(error), undefined, error);
}

const REMOTE_CONTROL_COMMANDS: ReadonlyArray<string> = ["message.dispatch", "thread.stop", "run.interrupt", "runtime-request.respond", "thread.user-input.dismiss"];
const REMOTE_FORWARDED_COMMANDS: ReadonlyArray<string> = [
  "thread.settle", "thread.unsettle", "thread.auto-settle.set", "thread.snooze", "thread.unsnooze", "thread.pin", "thread.unpin",
  // Also needs host status remoteMoreThreadCommands (REMOTE_THREAD_OPS reorder_pinned_thread); checked below.
  "thread.pin.reorder",
  "thread.runtime-mode.set", "thread.interaction-mode.set", "thread.model-selection.set", "prepared-run.retry", "queue.resume",
  "subagent.stop", "queued-run.edit", "queued-run.cancel", "queued-run.reorder", "queued-message.promote-to-steer", "checkpoint.rollback",
  // Rename and title regeneration; workspace-only metadata updates use their own capability below.
  "thread.metadata.update",
];

export function dispatchGoat2Command(
  wire: Wire,
  input: OrchestrationV2Command,
): Effect.Effect<OrchestrationV2DispatchCommandResult, unknown> {
  const threadId = "threadId" in input ? input.threadId : undefined;
  const remote = threadId === undefined ? null : decodeRemoteMachineThreadId(threadId);
  if (input.type === "thread.merge_back") {
    const fork = decodeRemoteMachineThreadId(input.sourceThreadId);
    const origin = decodeRemoteMachineThreadId(input.targetThreadId);
    if (fork?.nodeId !== origin?.nodeId) {
      return Effect.fail(dispatchError(input, "Merge-back requires the fork and its origin to be on the same machine.", "unsupported"));
    }
    if (fork) {
      return buildCommandBody(wire, input).pipe(
        Effect.flatMap(body => wire.command(body, { clientRequestId: input.commandId })),
        Effect.map((): OrchestrationV2DispatchCommandResult => ({ sequence: nextSequence() })),
        Effect.mapError(error => mapDispatchError(input, error)),
      );
    }
  }
  if (input.type === "thread.create" && typeof input.sideChatOf === "string") {
    const remoteSideChat = decodeRemoteMachineThreadId(input.sideChatOf);
    if (remoteSideChat !== null) {
      const target = wireThread(input.sideChatOf, wire);
      if (!target.machine) {
        return Effect.fail(dispatchError(input, "This action is unavailable on a remote thread.", "unsupported"));
      }
      const machineName = target.machine.name || remoteSideChat.nodeId;
      if (wire.remoteSideChatFork() !== true) {
        return Effect.fail(
          dispatchError(
            input,
            `Starting a side chat on ${machineName} isn't available from here yet.`,
            "unsupported",
          ),
        );
      }
      if (input.initialMessage !== undefined) {
        return Effect.fail(
          dispatchError(
            input,
            "Initial message is not supported when starting a remote side chat.",
            "unsupported",
          ),
        );
      }
      if (input.interactionMode !== "default") {
        return Effect.fail(dispatchError(input, PLAN_UNAVAILABLE, "unsupported"));
      }
      // ui_thread_control.side_chat_fork/1 (crates/goat2-host-peer/src/rpc.rs) accepts only kind,
      // title, and sideChatOf after the paired host strips machine; the owner inherits model/mode/cwd.
      const body: CommandBody = {
        type: "start_thread",
        kind: "user",
        ...(input.title ? { title: input.title } : {}),
        sideChatOf: target.threadId,
        machine: target.machine,
      };
      return wire.command(body, { clientRequestId: input.commandId }).pipe(
        Effect.mapError((error) => mapDispatchError(input, error)),
        Effect.flatMap((value) => {
          if (!value?.threadId) {
            return Effect.fail(dispatchError(input, "Host did not return a created threadId"));
          }
          return Effect.succeed<OrchestrationV2DispatchCommandResult>({
            sequence: nextSequence(),
            threadId: ThreadId.make(encodeRemoteMachineThreadId(remoteSideChat.nodeId, value.threadId)),
          });
        }),
      );
    }
  }
  // Fork and side chats name their threads in other fields; a remote thread there would
  // reach the paired host as a foreign id, so refuse before anything is sent.
  const linkedThreadIds = [
    "sourceThreadId" in input ? input.sourceThreadId : undefined,
    "targetThreadId" in input ? input.targetThreadId : undefined,
    "sideChatOf" in input ? input.sideChatOf : undefined,
  ];
  if (linkedThreadIds.some((id) => typeof id === "string" && decodeRemoteMachineThreadId(id) !== null)) {
    return Effect.fail(dispatchError(input, "This action is unavailable on a remote thread.", "unsupported"));
  }
  if (remote && threadId !== undefined) {
    if (input.type === "thread.visit") {
      const supported = wire.remoteMarkRead();
      if (supported !== true) {
        return Effect.fail(
          dispatchError(
            input,
            supported === false
              ? "Read marks for threads on other machines require updating this host."
              : "This host has not confirmed remote read support yet; keeping remote thread unread.",
            "unsupported",
          ),
        );
      }
      const observedSeq = getGoat2ThreadSeq(wire, threadId);
      if (observedSeq === undefined) {
        return Effect.fail(
          dispatchError(
            input,
            "Cannot mark remote thread read before its latest activity is observed.",
            "unsupported",
          ),
        );
      }
      return wire
        .command(
          { type: "mark_read", ...wireThread(threadId, wire), seq: observedSeq },
          { clientRequestId: input.commandId },
        )
        .pipe(
          Effect.map((): OrchestrationV2DispatchCommandResult => ({ sequence: nextSequence() })),
          Effect.mapError((error) => mapDispatchError(input, error)),
        );
    }
    // Archive and delete run on the thread's machine through a host that forwards them (host_status.remoteDeleteArchive;
    // GOAT 1 addresses both to the thread's own environment, useThreadActionMenu.ts:346 @ 916b5ccc1b2).
    const deleteOrArchive = input.type === "thread.archive" || input.type === "thread.unarchive" || input.type === "thread.delete";
    if (deleteOrArchive && wire.remoteDeleteArchive() !== true) {
      return Effect.fail(
        dispatchError(input, "Update the GOAT 2 this phone is paired with to archive or delete threads on other machines.", "unsupported"),
      );
    }
    // With host status remoteThreadCommands the paired host also forwards these (REMOTE_THREAD_OPS since
    // "remoteThreadCommands"); the body check below still refuses anything the table does not route.
    const forwarded = wire.remoteThreadCommands() === true ? REMOTE_FORWARDED_COMMANDS : [];
    const workspaceChange = input.type === "thread.metadata.update" && (input.worktreePath !== undefined || input.branch !== undefined);
    // A combined rename and move needs two writes; keep it refused rather than silently dropping either part.
    if (workspaceChange && (input.title !== undefined || input.regenerateTitle === true)) {
      return Effect.fail(dispatchError(input, "This action is unavailable on a remote thread.", "unsupported"));
    }
    if (!workspaceChange && !deleteOrArchive && ![...REMOTE_CONTROL_COMMANDS, ...forwarded].includes(input.type)) {
      return Effect.fail(dispatchError(input, "This action is unavailable on a remote thread.", "unsupported"));
    }
    // Attachments are draft uploads on the paired host; it carries their bytes to the thread's machine before the send
    // (crates/goat2-host-core/src/mcp/remote_attachments.rs). An owner without that refuses with its reason.
    return buildCommandBody(wire, input).pipe(
      Effect.flatMap((body) => {
        // Only frames the host forwards to the thread's machine leave here (REMOTE_THREAD_OPS, shared with web).
        const op = remoteThreadOp(body.type, remoteHostCapabilities(wire));
        if (op?.remote !== "owner") {
          const target = wireThread(threadId, wire);
          const message = op?.remote === "unsupported"
            ? remoteThreadOpRefusal(op, target.machine?.name ?? remote.nodeId)
            : "This action is unavailable on a remote thread.";
          return Effect.fail(dispatchError(input, message, "unsupported"));
        }
        return wire.command({ ...body, ...wireThread(threadId, wire) }, { clientRequestId: input.commandId }).pipe(
          Effect.map((): OrchestrationV2DispatchCommandResult => ({ sequence: nextSequence() })),
          Effect.mapError((error) => mapDispatchError(input, error)),
        );
      }),
    );
  }
  if (
    input.type === "thread.metadata.update" &&
    input.regenerateTitle !== true &&
    input.title !== undefined &&
    (input.worktreePath !== undefined || input.branch !== undefined)
  ) {
    const renameBody: CommandBody = {
      type: "rename_thread",
      threadId: input.threadId,
      title: input.title,
    };
    const workspaceStrategy: WorkspaceStrategy =
      typeof input.worktreePath === "string" && input.worktreePath.trim().length > 0
        ? {
            type: "existing_worktree",
            worktreePath: input.worktreePath,
            ...(typeof input.branch === "string" ? { branch: input.branch } : {}),
          }
        : {
            type: "root",
            ...(typeof input.branch === "string" ? { branch: input.branch } : {}),
          };
    const workspaceBody: CommandBody = {
      type: "change_thread_workspace",
      threadId: input.threadId,
      workspaceStrategy,
      ...(input.expectedWorktreePath !== undefined
        ? { expectedWorktreePath: input.expectedWorktreePath }
        : {}),
      ...(input.expectedBranch !== undefined ? { expectedBranch: input.expectedBranch } : {}),
    };
    return wire.command(renameBody, { clientRequestId: `${input.commandId}:title` }).pipe(
      Effect.andThen(
        wire.command(workspaceBody, { clientRequestId: `${input.commandId}:workspace` }),
      ),
      Effect.map((): OrchestrationV2DispatchCommandResult => ({ sequence: nextSequence() })),
      Effect.mapError((error) => mapDispatchError(input, error)),
    );
  }
  return buildCommandBody(wire, input).pipe(
    Effect.flatMap((body) =>
      wire.command(body, { clientRequestId: input.commandId }).pipe(
        Effect.mapError((error) => mapDispatchError(input, error)),
        Effect.flatMap((value) => {
          if (input.type === "message.dispatch" && input.attachments.length > 0) {
            for (const att of input.attachments) {
              recordGoat2AttachmentThread(wire, att.id, input.threadId);
            }
          }
          if (
            input.type === "thread.create" &&
            typeof value?.threadId === "string" &&
            value.threadId.length > 0 &&
            input.initialMessage?.attachments !== undefined
          ) {
            for (const att of input.initialMessage.attachments) {
              recordGoat2AttachmentThread(wire, att.id, value.threadId);
            }
          }
          if (input.type === "thread.create" && input.sideChatOf !== undefined && !value?.threadId) {
            return Effect.fail(dispatchError(input, "Host did not return a created threadId"));
          }
          if (input.type === "subagent.stop" && Array.isArray(value?.stopAgents)) {
            const failed = value.stopAgents.find(
              (entry) =>
                entry.status === "unsupported" ||
                entry.status === "failed" ||
                entry.status === "not_running",
            );
            if (failed !== undefined) {
              const message =
                failed.status === "unsupported"
                  ? "Stopping this subagent is not supported by its provider"
                  : failed.status === "not_running"
                    ? failed.target.kind === "thread"
                      ? "Child run changed or is no longer running; check child status"
                      : "Subagent is no longer running"
                    : "Failed to stop subagent";
              return Effect.fail(dispatchError(input, message, failed.status));
            }
          }
          if (input.type === "thread.stop" && decodeRemoteMachineThreadId(input.threadId) === null) {
            const activeChildren = getGoat2ChildCards(wire, input.threadId).filter(
              (child) =>
                !child.machine &&
                child.parent?.threadId === input.threadId &&
                isActiveChildBackgroundCard(child),
            );
            const seenChildIds = new Set(activeChildren.map((child) => child.id));
            const runningTargets: Array<StopAgentTarget> = [];
            const noRunChildIds: Array<string> = [];
            const titleByChildId = new Map<string, string>(
              activeChildren.map((child) => [child.id, child.title.trim() || child.id]),
            );
            for (const child of activeChildren) {
              if (typeof child.activeRunId === "string" && child.activeRunId.length > 0) {
                runningTargets.push({
                  kind: "thread",
                  threadId: child.id,
                  expectedRunId: child.activeRunId,
                });
              } else {
                noRunChildIds.push(child.id);
              }
            }
            // Also include any active app-owned child known from the parent's thread projection
            // whose card has not reached the local cards cache yet (e.g. subscribe_thread-only).
            const missingCardChildIds: Array<string> = [];
            for (const subagent of getGoat2Subagents(wire, input.threadId)) {
              if (
                subagent.origin !== "app_owned" ||
                subagent.childThreadId === null ||
                seenChildIds.has(subagent.childThreadId) ||
                subagent.active === false
              ) {
                continue;
              }
              seenChildIds.add(subagent.childThreadId);
              titleByChildId.set(
                subagent.childThreadId,
                subagent.title?.trim() || subagent.childThreadId,
              );
              if (typeof subagent.childActiveRunId === "string" && subagent.childActiveRunId.length > 0) {
                runningTargets.push({
                  kind: "thread",
                  threadId: subagent.childThreadId,
                  expectedRunId: subagent.childActiveRunId,
                });
              } else {
                missingCardChildIds.push(subagent.childThreadId);
              }
            }
            const hydrateMissingChildren: Effect.Effect<void, unknown> =
              missingCardChildIds.length === 0
                ? Effect.void
                : Effect.forEach(
                    missingCardChildIds,
                    (childId) =>
                      resolveAuthoritativeChildRun(wire, childId).pipe(
                        Effect.map((resolved) => {
                          if (resolved.title) titleByChildId.set(childId, resolved.title);
                          if (resolved.activeRunId !== null) {
                            runningTargets.push({
                              kind: "thread",
                              threadId: childId,
                              expectedRunId: resolved.activeRunId,
                            });
                          } else if (resolved.queued > 0) {
                            noRunChildIds.push(childId);
                          }
                        }),
                      ),
                    { concurrency: "unbounded" },
                  ).pipe(Effect.asVoid);
            if (runningTargets.length > 0 || noRunChildIds.length > 0 || missingCardChildIds.length > 0) {
              return hydrateMissingChildren.pipe(
                Effect.flatMap(() => {
                  const stopEffects: Array<Effect.Effect<void, unknown>> = [];
                  if (runningTargets.length > 0) {
                    stopEffects.push(
                      wire
                        .command(
                          {
                            type: "stop_agents",
                            threadId: input.threadId,
                            targets: runningTargets,
                          },
                          { clientRequestId: `${input.commandId}:stop-children` },
                        )
                        .pipe(
                          Effect.flatMap((stopValue) => {
                            const results = Array.isArray(stopValue?.stopAgents)
                              ? stopValue.stopAgents
                              : [];
                            const failed = results.filter(
                              (entry) =>
                                entry.status === "failed" ||
                                entry.status === "unsupported" ||
                                entry.status === "not_running",
                            );
                            if (failed.length === 0) return Effect.void;
                            const stoppedCount = results.filter(
                              (entry) => entry.status === "stopped" || entry.status === "stopping",
                            ).length;
                            const detail = failed
                              .map((entry) => {
                                const label =
                                  entry.target.kind === "thread"
                                    ? (titleByChildId.get(entry.target.threadId) ??
                                      entry.target.threadId)
                                    : entry.target.subagentId;
                                const statusLabel =
                                  entry.status === "not_running" && entry.target.kind === "thread"
                                    ? "run changed or not running"
                                    : entry.status;
                                return `${label} (${statusLabel})`;
                              })
                              .join(", ");
                            const prefix =
                              stoppedCount > 0
                                ? `Stopped ${stoppedCount}; could not stop`
                                : "Could not stop";
                            return Effect.fail(
                              dispatchError(input, `${prefix} ${detail}`, failed[0]?.status),
                            );
                          }),
                        ),
                    );
                  }
                  for (const childId of noRunChildIds) {
                    stopEffects.push(
                      wire
                        .command(
                          { type: "stop_thread", threadId: childId },
                          { clientRequestId: `${input.commandId}:stop-child:${childId}` },
                        )
                        .pipe(Effect.asVoid),
                    );
                  }
                  if (stopEffects.length === 0) return Effect.void;
                  return Effect.all(stopEffects, { concurrency: "unbounded" }).pipe(Effect.asVoid);
                }),
                Effect.mapError((error) =>
                  error instanceof OrchestrationV2DispatchCommandError
                    ? error
                    : mapDispatchError(input, error),
                ),
                Effect.as<OrchestrationV2DispatchCommandResult>({ sequence: nextSequence() }),
              );
            }
          }
          return Effect.succeed<OrchestrationV2DispatchCommandResult>({
            sequence: nextSequence(),
            ...(input.type === "thread.create" && value?.threadId
              ? { threadId: ThreadId.make(value.threadId) }
              : {}),
          });
        }),
      ),
    ),
  );
}

const KNOWN_FORK_REFUSALS: ReadonlySet<string> = new Set<OrchestrationV2ThreadForkRefusal>([
  "side_chat",
  "scratch_project",
  "cloud_provider",
  "checkout_missing",
  "not_git_repository",
  "branch_exists",
  "uncommitted_unsupported",
  "worktree_failed",
  "fork_failed",
  "unsupported",
]);

function isKnownForkRefusal(reason: string): reason is OrchestrationV2ThreadForkRefusal {
  return KNOWN_FORK_REFUSALS.has(reason);
}

function mapForkRefusal(error: Goat2CommandError): OrchestrationV2ThreadForkRefusal {
  if (isKnownForkRefusal(error.reason)) return error.reason;
  if (
    error.reason === "remote_unsupported" ||
    error.reason === "not_allowed" ||
    error.reason === "not_available" ||
    error.code === "unsupported" ||
    error.code === "not_implemented" ||
    error.code === "unavailable"
  ) {
    return "unsupported";
  }
  if (error.reason.includes("not_git_repository") || error.reason.includes("not_a_git_repo")) {
    return "not_git_repository";
  }
  if (error.reason.includes("side_chat")) return "side_chat";
  if (error.reason.includes("branch_exists")) return "branch_exists";
  if (error.reason.includes("checkout_missing")) return "checkout_missing";
  if (error.reason.includes("scratch_project")) return "scratch_project";
  if (error.reason.includes("cloud_provider")) return "cloud_provider";
  if (error.reason.includes("uncommitted")) return "uncommitted_unsupported";
  if (error.reason.includes("worktree")) return "worktree_failed";
  return "fork_failed";
}

function wireErrorMessage(error: unknown, unknownFallback: string, closedFallback: string): string {
  if (error instanceof Goat2CommandError || error instanceof Goat2WireError) return error.message;
  if (error instanceof Goat2ResultUnknownError) return error.reason ? `${unknownFallback}: ${error.reason}` : unknownFallback;
  if (error instanceof Goat2WireClosedError) return error.reason || closedFallback;
  return String(error);
}

function mapForkError(input: OrchestrationV2ThreadForkInput, error: unknown): OrchestrationV2ThreadForkError {
  if (error instanceof OrchestrationV2ThreadForkError) return error;
  return new OrchestrationV2ThreadForkError({
    commandId: input.commandId,
    sourceThreadId: input.sourceThreadId,
    reason: error instanceof Goat2CommandError ? mapForkRefusal(error) : "fork_failed",
    message: wireErrorMessage(error, "Thread fork outcome unknown", "GOAT 2 wire closed during thread fork"),
    cause: error,
  });
}

export function forkGoat2Thread(
  wire: Wire,
  input: OrchestrationV2ThreadForkInput,
): Effect.Effect<OrchestrationV2ThreadForkResult, unknown> {
  if (input.sourcePoint.type === "checkpoint") {
    return Effect.fail(
      new OrchestrationV2ThreadForkError({
        commandId: input.commandId,
        sourceThreadId: input.sourceThreadId,
        reason: "unsupported",
        message: "Checkpoint fork is not supported by this host",
      }),
    );
  }
  const runId = input.sourcePoint.type === "run" ? input.sourcePoint.runId : undefined;
  const worktree = mapForkWorktree(input.workspace);
  const body: CommandBody = {
    type: "fork_thread",
    threadId: input.sourceThreadId,
    ...(runId !== undefined ? { runId } : {}),
    ...(input.title ? { title: input.title } : {}),
    ...(worktree !== undefined ? { worktree } : {}),
  };
  return wire.command(body, { clientRequestId: input.commandId }).pipe(
    Effect.flatMap((value) => {
      if (!value?.threadId) {
        return Effect.fail(
          new OrchestrationV2ThreadForkError({
            commandId: input.commandId,
            sourceThreadId: input.sourceThreadId,
            reason: "fork_failed",
            message: "Host did not return a forked threadId",
          }),
        );
      }
      // A fork of a thread on another machine is created there (host_status remoteSideChatFork): the host answers that
      // machine's id, addressed on the phone like every remote thread.
      const source = decodeRemoteMachineThreadId(input.sourceThreadId);
      return Effect.succeed<OrchestrationV2ThreadForkResult>({
        sequence: nextSequence(),
        targetThreadId: ThreadId.make(source ? encodeRemoteMachineThreadId(source.nodeId, value.threadId) : value.threadId),
      });
    }),
    Effect.mapError((error) => mapForkError(input, error)),
  );
}

function mapLaunchError(input: OrchestrationV2ThreadLaunchInput, error: unknown): unknown {
  if (error instanceof Goat2ResultUnknownError) return error;
  if (error instanceof Goat2CommandError && error.code === "unknown_outcome") {
    return new Goat2ResultUnknownError({ code: 0, reason: error.reason });
  }
  if (error instanceof OrchestrationV2ThreadLaunchError) return error;
  return new OrchestrationV2ThreadLaunchError({
    commandId: input.commandId,
    projectId: input.projectId,
    message: isPlanRefusal({ type: "thread.launch", interactionMode: input.interactionMode }, error)
      ? PLAN_UNAVAILABLE
      : wireErrorMessage(error, "Thread launch outcome unknown", "GOAT 2 wire closed during thread launch"),
    cause: error,
  });
}

function buildLaunchThreadProjection(
  threadId: ThreadId,
  input: OrchestrationV2ThreadLaunchInput,
): OrchestrationV2ThreadProjection {
  const now = DateTime.nowUnsafe();
  const branch = input.workspaceStrategy.branch ?? null;
  const worktreePath =
    input.workspaceStrategy.type === "existing_worktree" ? input.workspaceStrategy.worktreePath : null;
  return Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)({
    thread: {
      createdBy: "user",
      creationSource: input.creationSource ?? "mobile",
      id: threadId,
      projectId: input.projectId,
      title: input.title,
      providerInstanceId: input.modelSelection.instanceId,
      modelSelection: input.modelSelection,
      runtimeMode: input.runtimeMode,
      interactionMode: input.interactionMode,
      branch,
      worktreePath,
      activeProviderThreadId: null,
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
      latestAnswerExcerpt: "",
      sideChatOf: null,
      forkedFrom: null,
      createdAt: now,
      updatedAt: now,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      unsettledAt: null,
      snoozedUntil: null,
      snoozedAt: null,
      lastSnoozeWakeAt: null,
      pinnedAt: null,
      pinOrderKey: null,
      autoSettleDisabledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
    runs: [],
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [],
    providerTurns: [],
    runtimeRequests: [],
    messages: [],
    plans: [],
    turnItems: [],
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems: [],
    updatedAt: now,
  });
}

export function launchGoat2Thread(
  wire: Wire,
  input: OrchestrationV2ThreadLaunchInput,
): Effect.Effect<OrchestrationV2ThreadLaunchResult, unknown> {
  if (input.reuseExistingThread === true) {
    return Effect.fail(
      new OrchestrationV2ThreadLaunchError({
        commandId: input.commandId,
        projectId: input.projectId,
        message: "Reusing an existing thread during launch is not supported by this host",
      }),
    );
  }
  const remote = input.threadId === undefined ? null : decodeRemoteMachineThreadId(input.threadId);
  if (remote !== null && input.threadId !== undefined) {
    const remoteThreadId = input.threadId;
    // Suspended: the machine's name is read when the launch runs (rememberRemoteMachine may come just before).
    return Effect.suspend(() => launchRemoteGoat2Thread(wire, input, remoteThreadId, remote.nodeId));
  }
  if (input.interactionMode !== "default" && !supportsGoat2PlanMode(wire, input.modelSelection.instanceId)) {
    return Effect.fail(
      new OrchestrationV2ThreadLaunchError({
        commandId: input.commandId,
        projectId: input.projectId,
        message: PLAN_UNAVAILABLE,
      }),
    );
  }
  const rawAttachments = input.initialMessage?.attachments ?? [];
  return mapChatAttachments(
    rawAttachments,
    (attachmentType) =>
      new OrchestrationV2ThreadLaunchError({
        commandId: input.commandId,
        projectId: input.projectId,
        message: `Attachment type "${attachmentType}" is not supported by this host`,
      }),
  ).pipe(
    Effect.flatMap((attachments) => {
      const explicitCwd =
        input.workspaceStrategy.type === "existing_worktree"
          ? input.workspaceStrategy.worktreePath
          : undefined;
      const target = resolveProjectTarget(input.projectId, explicitCwd);
      const prepared =
        input.initialMessage !== undefined
          ? prepareGoat2MessageWithContext(
              input.initialMessage.text,
              input.initialMessage.context,
            )
          : undefined;
      const body: CommandBody = {
        type: "start_thread",
        kind: "user",
        ...(input.title ? { title: input.title } : {}),
        modelSelection: mapModelSelection(input.modelSelection),
        runtimeMode: input.runtimeMode,
        ...(input.interactionMode !== "default"
          ? { interactionMode: input.interactionMode }
          : {}),
        ...(target.projectId !== undefined ? { projectId: target.projectId } : {}),
        ...(target.cwd !== undefined ? { cwd: target.cwd } : {}),
        workspaceStrategy: mapWorkspaceStrategy(input.workspaceStrategy),
        ...(prepared !== undefined ? { text: prepared.text } : {}),
        ...(attachments !== undefined ? { attachments } : {}),
        ...(prepared?.contextRecords !== undefined
          ? { contextRecords: prepared.contextRecords }
          : {}),
      };
      return wire.command(body, { clientRequestId: input.commandId }).pipe(
        Effect.flatMap((value) => {
          if (!value?.threadId) {
            return Effect.fail(
              new OrchestrationV2ThreadLaunchError({
                commandId: input.commandId,
                projectId: input.projectId,
                message: "Host did not return a created threadId",
              }),
            );
          }
          const threadId = ThreadId.make(value.threadId);
          for (const att of rawAttachments) {
            recordGoat2AttachmentThread(wire, att.id, threadId);
          }
          return Effect.succeed<OrchestrationV2ThreadLaunchResult>({
            threadId,
            projection: buildLaunchThreadProjection(threadId, input),
            resumed: Boolean(value.deduped),
            sequence: nextSequence(),
          });
        }),
        Effect.mapError((error) => mapLaunchError(input, error)),
      );
    }),
  );
}

/**
 * A new thread on another machine of the paired host's fleet: the client names it with a
 * 'goat2-remote:<node>:<id>' thread id, and the paired host relays start_thread with that machine
 * (execute_remote_start; the phone socket allows it with orchestration:operate). The relayed start
 * carries no attachments and no structured context records, so attachments are refused here with
 * the reason and context records go into the text. The owner checks the model and Plan support,
 * so this host's provider list is not consulted. The created thread is returned in the same
 * remote form the shell lists that machine's threads in.
 */
function launchRemoteGoat2Thread(
  wire: Wire,
  input: OrchestrationV2ThreadLaunchInput,
  remoteThreadId: string,
  nodeId: string,
): Effect.Effect<OrchestrationV2ThreadLaunchResult, unknown> {
  const target = wireThread(remoteThreadId, wire);
  const machine = target.machine ?? { nodeId, name: nodeId };
  const machineName = machine.name.trim() || nodeId;
  if ((input.initialMessage?.attachments.length ?? 0) > 0) {
    return Effect.fail(
      new OrchestrationV2ThreadLaunchError({
        commandId: input.commandId,
        projectId: input.projectId,
        message: `Attachments can't be sent with a new thread on ${machineName} yet. Remove them and try again.`,
      }),
    );
  }
  const explicitCwd =
    input.workspaceStrategy.type === "existing_worktree"
      ? input.workspaceStrategy.worktreePath
      : undefined;
  const projectTarget = resolveProjectTarget(input.projectId, explicitCwd);
  const prepared =
    input.initialMessage !== undefined
      ? prepareGoat2MessageWithContext(input.initialMessage.text, input.initialMessage.context, {
          structuredRecords: false,
        })
      : undefined;
  const body: CommandBody = {
    type: "start_thread",
    kind: "user",
    ...(input.title ? { title: input.title } : {}),
    modelSelection: mapModelSelection(input.modelSelection),
    runtimeMode: input.runtimeMode,
    ...(input.interactionMode !== "default" ? { interactionMode: input.interactionMode } : {}),
    ...(projectTarget.projectId !== undefined ? { projectId: projectTarget.projectId } : {}),
    ...(projectTarget.cwd !== undefined ? { cwd: projectTarget.cwd } : {}),
    workspaceStrategy: mapWorkspaceStrategy(input.workspaceStrategy),
    ...(prepared !== undefined ? { text: prepared.text } : {}),
    machine,
  };
  return wire.command(body, { clientRequestId: input.commandId }).pipe(
    Effect.flatMap((value) => {
      if (!value?.threadId) {
        return Effect.fail(
          new OrchestrationV2ThreadLaunchError({
            commandId: input.commandId,
            projectId: input.projectId,
            message: `${machineName} did not return the created thread`,
          }),
        );
      }
      const threadId = ThreadId.make(encodeRemoteMachineThreadId(nodeId, value.threadId));
      return Effect.succeed<OrchestrationV2ThreadLaunchResult>({
        threadId,
        projection: buildLaunchThreadProjection(threadId, input),
        resumed: Boolean(value.deduped),
        sequence: nextSequence(),
      });
    }),
    Effect.mapError((error) => mapLaunchError(input, error)),
  );
}

export interface HandoffGoat2WorktreeInput {
  readonly threadId: string;
  readonly branch: string;
  readonly baseRef?: string;
  readonly startFromOrigin?: boolean;
  readonly runSetupScript?: boolean;
  readonly continuationPrompt?: string;
  readonly clientRequestId?: string;
}

export function handoffGoat2Worktree(wire: Wire, input: HandoffGoat2WorktreeInput) {
  return wire.command(
    {
      type: "handoff_worktree",
      threadId: input.threadId,
      branch: input.branch,
      ...(input.baseRef !== undefined ? { baseRef: input.baseRef } : {}),
      ...(input.startFromOrigin !== undefined ? { startFromOrigin: input.startFromOrigin } : {}),
      ...(input.runSetupScript !== undefined ? { runSetupScript: input.runSetupScript } : {}),
      ...(input.continuationPrompt !== undefined
        ? { continuationPrompt: input.continuationPrompt }
        : {}),
    },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export function getGoat2TurnItem(
  wire: Wire,
  input: OrchestrationV2GetTurnItemInput,
): Effect.Effect<OrchestrationV2GetTurnItemResult, unknown> {
  const scoped = decodeScopedTurnItemId(input.itemId);
  const body: CommandBody = scoped
    ? { type: "get_turn_item", threadId: input.threadId, itemId: scoped.itemId, runId: scoped.runId }
    : { type: "get_turn_item", threadId: input.threadId, itemId: input.itemId };
  return wire.command(body).pipe(
    Effect.map((value): OrchestrationV2GetTurnItemResult => {
      if (!value?.turnItem) return { item: null };
      const rawItem = scoped ? { ...value.turnItem, id: input.itemId } : value.turnItem;
      return { item: projectTurnItem(rawItem) };
    }),
    Effect.catch((error) => {
      if (
        error instanceof Goat2CommandError &&
        error.code === "not_found" &&
        error.reason !== "thread_not_found"
      ) {
        return Effect.succeed<OrchestrationV2GetTurnItemResult>({ item: null });
      }
      return Effect.fail(
        new OrchestrationV2GetThreadProjectionError({
          threadId: input.threadId,
          message: wireErrorMessage(
            error,
            "Turn item request outcome unknown",
            "GOAT 2 wire closed while loading turn item",
          ),
          cause: error,
        }),
      );
    }),
  );
}

/**
 * Stops an unowned native Codex turn holding a thread's next start (GOAT 1
 * `orchestration.stopHeldTurn`, `CodexHeldTurnStop.ts`).
 */
export function stopGoat2HeldTurn(
  wire: Wire,
  input: OrchestrationV2StopHeldTurnInput,
): Effect.Effect<OrchestrationV2StopHeldTurnResult, OrchestrationV2StopHeldTurnError> {
  // A thread on another machine: the wire sends it there through a host with remoteMoreThreadCommands and refuses it
  // with its reason on an older host (scopeRemoteThreadCommand, REMOTE_THREAD_OPS stop_held_turn).
  return wire
    .command({
      type: "stop_held_turn",
      threadId: input.threadId,
      nativeTurnId: input.nativeTurnId,
    })
    .pipe(
      Effect.map(
        (value): OrchestrationV2StopHeldTurnResult => ({
          outcome: value?.stopHeldTurnOutcome ?? "none",
        }),
      ),
      Effect.mapError(
        (error) =>
          new OrchestrationV2StopHeldTurnError({
            threadId: input.threadId,
            detail: wireErrorMessage(
              error,
              "Stop held turn outcome unknown",
              "GOAT 2 wire closed while stopping held turn",
            ),
            cause: error,
          }),
      ),
    );
}

export const GOAT2_PERSISTENCE_CONTROL_METHOD = "goat2.persistenceControl" as const;

const persistenceControlId = Schema.String.check(Schema.isNonEmpty(), Schema.isTrimmed());
const decodePersistenceControl = Schema.decodeUnknownOption(
  Schema.Struct({
    threadId: persistenceControlId,
    action: Schema.Literals(["pause", "resume"]),
    expectedRunId: persistenceControlId,
  }),
  { onExcessProperty: "error" },
);

export function controlGoat2Persistence(wire: Wire, input: unknown): Effect.Effect<void, Error> {
  const decoded = decodePersistenceControl(input);
  if (Option.isNone(decoded)) return Effect.fail(new Error("Invalid persistence control request."));
  const { threadId } = decoded.value;
  if (threadId.startsWith(REMOTE_MACHINE_ID_PREFIX) && !decodeRemoteMachineThreadId(threadId)) {
    return Effect.fail(new Error("Invalid remote thread ID."));
  }
  // Only the scoped thread id determines the owner. The wire checks remote support before sending.
  return wire.command(buildPersistenceControlCommand(decoded.value)).pipe(
    Effect.asVoid,
    Effect.mapError((error) =>
      new Error(wireErrorMessage(error, "Persistence control outcome unknown", "Connection closed while updating persistence")),
    ),
  );
}

export const GOAT2_GOAL_CONTROL_METHOD = "goat2.goalControl" as const;

export interface Goat2GoalControlInput {
  readonly threadId: string;
  readonly action: GoalControlAction;
}

/**
 * Direct non-chat 1-click Codex goal control (Resume / Pause / Clear), sending the `goal_control`
 * ClientFrame without injecting chat messages or synthetic assistant turns.
 */
export function controlGoat2Goal(
  wire: Wire,
  input: Goat2GoalControlInput,
): Effect.Effect<GoalControlResult, Error> {
  // The remote id goes to the wire as it is: scopeRemoteThreadCommand adds the thread's machine through a host with
  // remoteMoreThreadCommands and refuses it on an older host, which would act on a local thread of the same id.
  return wire
    .command({
      type: "goal_control",
      threadId: input.threadId,
      action: input.action,
    })
    .pipe(
      Effect.map(
        (value): GoalControlResult =>
          value?.goalControl ?? {
            cleared: input.action === "clear",
          },
      ),
      Effect.mapError(
        (error) =>
          new Error(
            wireErrorMessage(
              error,
              "Goal control outcome unknown",
              "GOAT 2 wire closed while updating thread goal",
            ),
          ),
      ),
    );
}
