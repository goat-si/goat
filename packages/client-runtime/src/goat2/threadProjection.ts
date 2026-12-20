import { previewPrefix, threadAnswerPreview } from "@goat2/client/goat-bot-preview-text";
import {
  ChatAttachment,
  isGoatBotSessionThreadId,
  MessageId,
  ModelSelection,
  OrchestrationV2AppThread,
  OrchestrationV2Checkpoint,
  OrchestrationV2CheckpointScope,
  OrchestrationV2ProviderSession,
  OrchestrationV2ProviderThread,
  OrchestrationV2Run,
  OrchestrationV2RuntimeRequest,
  PlanId,
  RunId,
  ThreadId,
  ThreadTokenUsageSnapshot,
  TurnItemId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2RunStatus,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
  type OrchestrationV2TurnItemStatus,
  type ProviderApprovalDecision,
  type ProviderRequestKind,
} from "@goat2/contracts";
import {
  isKnownTurnItem,
  itemSeenKey,
  orderAroundSteers,
  steerOrderFacts,
  withFirstSeen,
  type ContentStreamKind,
  type EngineRef,
  type FirstSeen,
  type Fold,
  type LaunchLineage,
  type LogLine,
  type NativeAgentSummary,
  type ReplayGap,
  type RequestOpened,
  type ThreadCard,
  type ThreadCursor,
  type ThreadTokenUsageSnapshot as Goat2TokenUsage,
  type TurnItem,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { FrameOf, HostFrame } from "./frames.ts";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId, scopeRemoteTurnItem } from "./remoteThreadIdentity.ts";
import { deriveThreadAttribution, projectLaunchLineage } from "./shellProjection.ts";
import { GOAT2_PLAN_MODE_ENABLED } from "@goat2/client/plan-mode-switch";
import { recordGoat2ProjectionClientRequestIds, recordGoat2ProjectionFollowUpMode } from "@goat2/client/thread-confirmation";
import {
  buildSpecialRequestCard,
  decodeTurnItemOption,
  projectCheckpoints,
  projectExecutionEntities,
  projectProviderSessionsAndThreads,
  type ProjectGoat2ThreadOptions,
} from "./threadProjectionDetails.ts";
import { projectTurnItem } from "./threadProjectionItems.ts";
import {
  applyEvictedQueueFoldLine,
  applyQueueTrackerLine,
  collectPendingQueuedInputIds,
  createGoat2QueueTracker,
  emptyFold,
  foldResendRequests,
  resolveCaughtUpFoldSeq,
  seedQueueTrackerFromFold,
  type Goat2InputDraft,
  type Goat2QueueInputFactory,
} from "./threadProjectionQueue.ts";
import {
  advanceReplayGap,
  appendStream,
  approvalRequestKind,
  applyChildReportedDraft,
  applyChildStartedDraft,
  applyTextAppendUpdate,
  classifyChildCompletionWake,
  couldBeBotNoReplyPlaceholderPrefix,
  finishToolOutputMap,
  isBotNoReplyPlaceholder,
  keepTail,
  mergeLines,
  newestRunId,
  newestSeqGapBefore,
  outputPersisted,
  projectThreadBranches,
  recordResolvedGapBefore,
  reopenedNative,
  trimNonEmpty,
  type StreamBuffer,
  type ToolOutput,
  type ToolOutputKind,
} from "@goat2/client";
import {
  buildChildSubagentTurnItem,
  buildChildWakeNotificationItem,
  parseChildCompletionWakeHeader,
  parseRunIdFromByItemId,
  projectGoat2Subagents,
  type ChildSubagentDraft,
} from "./threadProjectionSubagents.ts";
import {
  createGoat2ResultWatermarks,
  goat2ResultWatermarkSeed,
  isHostNotice,
  isSessionResult,
  selectProjectedUserNotified,
  type Goat2ResultWatermarkSeed,
  type Goat2UserNotifiedDraft,
} from "./threadProjectionUserNotified.ts";

export { appendStream, keepTail, newestRunId, projectTurnItem, type ProjectGoat2ThreadOptions, type StreamBuffer };

export const MAX_IN_MEMORY_THREAD_LINES = 600;
export const MAX_EXPANDED_THREAD_LINES = 6_000;
export const DEFAULT_THREAD_PAGE_LIMIT = 100;
export const GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD = "goat2.loadEarlierThreadHistory";

export type Goat2ToolOutputKind = ToolOutputKind;
export type Goat2ToolOutput = ToolOutput;
export interface Goat2RetainedMeta {
  title: string; projectId: string | null; cwd: string; providerInstanceId: string; runtimeMode: string;
  interactionMode?: "default" | "plan";
  modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: unknown };
  branch: string | null; worktreePath: string | null; parentThreadId: string | null;
  relationshipToParent: "fork" | "subagent" | null; sideChatOf: string | null;
  forkedFrom: { readonly type: "run"; readonly threadId: string; readonly runId: string } | null;
  latestAnswerExcerpt: string; pinOrderKey: string | null; settledOverride: "settled" | "active" | null;
  createdAt: DateTime.Utc | null; updatedAt: DateTime.Utc | null; archivedAt: DateTime.Utc | null;
  settledAt: DateTime.Utc | null; unsettledAt: DateTime.Utc | null; snoozedUntil: DateTime.Utc | null;
  snoozedAt: DateTime.Utc | null; lastSnoozeWakeAt: DateTime.Utc | null; pinnedAt: DateTime.Utc | null;
  autoSettleDisabledAt: DateTime.Utc | null;
  botId?: string | null; launchedBy?: LaunchLineage | null; engineRef?: EngineRef | null;
  goal?: ThreadCard["goal"] | null;
  followUpMode?: string;
}
export interface Goat2ThreadState {
  readonly threadId: string;
  readonly caughtUp: boolean;
  readonly cursor: ThreadCursor | null;
  readonly lines: ReadonlyArray<LogLine>;
  readonly oldestSeq: number | null;
  readonly hasOlder: boolean;
  readonly replayGap?: ReplayGap | null | undefined;
  readonly clearedGapBefores?: ReadonlyArray<number> | undefined;
  readonly expanded?: boolean;
  readonly retainedMeta?: Goat2RetainedMeta | undefined;
  readonly checkpointCard: ThreadCard | null;
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  /** Bot threads: what the result watermarks learned from lines no longer held (a trim, or before a thread_reset). */
  readonly resultWatermarkSeed?: Goat2ResultWatermarkSeed | undefined;
  readonly nativeAgents?: ReadonlyArray<NativeAgentSummary>;
  readonly streaming: Readonly<Record<string, string>>;
  readonly streamKinds: Readonly<Record<string, ContentStreamKind>>;
  readonly running: Readonly<Record<string, TurnItem>>;
  /**
   * When each live row first showed (@goat2/contracts-rs steerOrder.ts): a steer stays below the rows that showed
   * before it and above those that showed after it. Live only, set once the subscription caught up.
   */
  readonly firstSeen?: FirstSeen | undefined;
  readonly toolOutput: Readonly<Record<string, Goat2ToolOutput>>;
  readonly usage: { readonly usage: Goat2TokenUsage; readonly updatedAt: string } | null;
  readonly resetCount: number;
}

const FALLBACK_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
const FOLDER_PREFIX = "goat2-folder:";
const SCOPED_ITEM_PREFIX = "goat2-run:";
const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;

/** Sentinel question id marking an in-thread GOAT 2 decision ask so `runtime-request.respond` sends `outcome: "decided"`. */
export const GOAT2_DECISION_QUESTION_ID = "goat2:decision";
/** Sentinel question id marking an in-thread GOAT 2 resend ask so `runtime-request.respond` sends `outcome: "resend" | "dropped"`. */
export const GOAT2_RESEND_QUESTION_ID = "goat2:resend";

/** Encodes a reused `(runId, itemId)` pair into a reversible v1 `TurnItemId`. */
export const encodeScopedTurnItemId = (runId: string, itemId: string): string =>
  `${SCOPED_ITEM_PREFIX}${encodeURIComponent(runId)}:${itemId}`;

/** Decodes a scoped `TurnItemId` back into `{ runId, itemId }` for `get_turn_item`. */
export function decodeScopedTurnItemId(id: string): { readonly runId: string; readonly itemId: string } | null {
  if (!id.startsWith(SCOPED_ITEM_PREFIX)) return null;
  const rest = id.slice(SCOPED_ITEM_PREFIX.length);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  try {
    const runId = decodeURIComponent(rest.slice(0, sep));
    const itemId = rest.slice(sep + 1);
    return runId.length > 0 && itemId.length > 0 ? { runId, itemId } : null;
  } catch {
    return null;
  }
}

const DECISIONS: ReadonlySet<string> = new Set<ProviderApprovalDecision>(["accept", "acceptForSession", "acceptAlways", "decline", "cancel"]);
const SINGLE_CALL_APPROVAL_DECISIONS: ReadonlySet<string> = new Set<ProviderApprovalDecision>(["accept", "decline", "cancel"]);
const CUA_PERMISSION_REQUEST_KINDS: ReadonlySet<string> = new Set(["computer_use_permission", "permission_needed"]);
const CUA_APPROVAL_KINDS: ReadonlySet<string> = new Set([
  "computer_use",
  "computer_use_app",
  "computer_use_site",
  "computer_use_sensitive",
  "computer_use_bring_to_front",
]);
const CUA_PERMISSION_TEXT_PATTERN =
  /accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation/i;
const CUA_HUMAN_PAUSE_PATTERN =
  /paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard/i;
const CUA_SUMMARY_APP_PATTERN = /^allow\s+computer\s+use\s+for\s+([^:\n]+?)(?::|\s*$)/i;
const CUA_CONTEXT_APP_PATTERN =
  /requested\s+(?:additional\s+)?computer\s+use(?:\s+access)?\s+for\s+apps:\s*([^\n.]+)/i;
const CUA_APPROVAL_TEXT_PATTERN = /^(?:allow|request(?:ed)?)\s+computer\s+use\b/i;

type ProjectedApprovalCard = Extract<OrchestrationV2TurnItem, { readonly type: "approval_request" }>;
type ApprovalOptionItem = {
  readonly decision: ProviderApprovalDecision;
  readonly label: string;
  readonly warning?: string | undefined;
};

const DEFAULT_SINGLE_CALL_APPROVAL_OPTIONS: ReadonlyArray<ApprovalOptionItem> = [
  { decision: "accept", label: "Allow once" },
  { decision: "decline", label: "Decline" },
];
const DEFAULT_CUA_APP_APPROVAL_OPTIONS: ReadonlyArray<ApprovalOptionItem> = [
  { decision: "accept", label: "Allow once" },
  { decision: "acceptForSession", label: "Allow session" },
  { decision: "decline", label: "Decline" },
];
const SIGNIN_APPROVAL_OPTIONS: ReadonlyArray<ApprovalOptionItem> = [
  { decision: "accept", label: "Continue" },
  { decision: "cancel", label: "Cancel" },
];
const CUA_RESUME_APPROVAL_OPTIONS: ReadonlyArray<ApprovalOptionItem> = [
  { decision: "accept", label: "Resume" },
  { decision: "decline", label: "Keep paused" },
];
const CUA_PERMISSION_APPROVAL_OPTIONS: ReadonlyArray<ApprovalOptionItem> = [
  { decision: "accept", label: "Check again" },
  { decision: "cancel", label: "Not now" },
];

function singleCallApprovalOptions(
  existing: ProjectedApprovalCard["options"],
): ReadonlyArray<ApprovalOptionItem> {
  if (existing !== undefined && existing.length > 0) {
    const filtered = existing.filter((opt) => SINGLE_CALL_APPROVAL_DECISIONS.has(opt.decision));
    return filtered.length > 0 ? filtered : [{ decision: "cancel", label: "Dismiss" }];
  }
  return DEFAULT_SINGLE_CALL_APPROVAL_OPTIONS;
}

function extractCuaApprovalTarget(opened: RequestOpened): string | null {
  const structured = trimNonEmpty(opened.computerUseApp?.app);
  if (structured !== undefined) return structured;
  const fromSummary = trimNonEmpty(CUA_SUMMARY_APP_PATTERN.exec(opened.summary.trim())?.[1]);
  if (fromSummary !== undefined) return fromSummary;
  const fromContext = opened.context
    ? trimNonEmpty(CUA_CONTEXT_APP_PATTERN.exec(opened.context)?.[1])
    : undefined;
  return fromContext ?? null;
}

function normalizeApprovalRequestCard(
  card: ProjectedApprovalCard,
  opened: RequestOpened,
  rawRequestKind?: string,
): ProjectedApprovalCard {
  const combined = `${opened.summary} ${opened.context ?? ""} ${card.prompt ?? ""} ${card.reason ?? ""}`;
  if (opened.kind === "signin") {
    return {
      ...card,
      appName: card.appName ?? "Sign in",
      prompt: nonBlank(card.prompt ?? opened.summary, "Sign in required"),
      options: SIGNIN_APPROVAL_OPTIONS,
    };
  }
  const isCuaId = opened.requestId.startsWith("cua_");
  if (isCuaId && CUA_HUMAN_PAUSE_PATTERN.test(combined)) {
    return {
      ...card,
      appName: "Computer use paused",
      prompt: nonBlank(card.prompt ?? opened.summary, "Paused, you used the screen"),
      options: CUA_RESUME_APPROVAL_OPTIONS,
    };
  }
  if (
    CUA_PERMISSION_REQUEST_KINDS.has(opened.kind) ||
    ((isCuaId || card.requestKind === "permission") && CUA_PERMISSION_TEXT_PATTERN.test(combined))
  ) {
    return {
      ...card,
      appName: "Computer use permission",
      prompt: nonBlank(card.prompt ?? opened.summary, "Computer use permission needed"),
      options: CUA_PERMISSION_APPROVAL_OPTIONS,
    };
  }
  const cuaTarget = extractCuaApprovalTarget(opened);
  const isCuaKind = rawRequestKind !== undefined && CUA_APPROVAL_KINDS.has(rawRequestKind);
  const isCuaApproval =
    cuaTarget !== null ||
    isCuaKind ||
    isCuaId ||
    CUA_APPROVAL_TEXT_PATTERN.test(opened.summary.trim()) ||
    (opened.context !== undefined && CUA_APPROVAL_TEXT_PATTERN.test(opened.context.trim()));
  if (isCuaApproval) {
    const appName = cuaTarget !== null ? `Computer use: ${cuaTarget}` : "Computer use";
    const isSensitive = rawRequestKind === "computer_use_sensitive";
    const options =
      opened.codeCellApproval !== undefined
        ? singleCallApprovalOptions(card.options)
        : card.options !== undefined && card.options.length > 0
          ? card.options
          : isSensitive
            ? DEFAULT_SINGLE_CALL_APPROVAL_OPTIONS
            : DEFAULT_CUA_APP_APPROVAL_OPTIONS;
    return {
      ...card,
      appName,
      options,
    };
  }
  if (opened.codeCellApproval !== undefined) {
    return {
      ...card,
      options: singleCallApprovalOptions(card.options),
    };
  }
  return card;
}
const ACTORS: ReadonlySet<string> = new Set(["user", "agent", "system"]);
const SOURCES: ReadonlySet<string> = new Set(["web", "mobile", "mcp", "provider", "server"]);
const RUNTIME_MODES: ReadonlySet<string> = new Set(["approval-required", "auto-accept-edits", "auto", "full-access"]);

const decodeAttachment = Schema.decodeUnknownOption(ChatAttachment);
const decodeModel = Schema.decodeUnknownOption(ModelSelection);
const decodeUsage = Schema.decodeUnknownOption(ThreadTokenUsageSnapshot);
const decodeProjectionEnvelope = Schema.decodeUnknownSync(
  Schema.Struct({
    thread: OrchestrationV2AppThread,
    runs: Schema.Array(OrchestrationV2Run),
    providerSessions: Schema.Array(OrchestrationV2ProviderSession),
    providerThreads: Schema.Array(OrchestrationV2ProviderThread),
    runtimeRequests: Schema.Array(OrchestrationV2RuntimeRequest),
    checkpointScopes: Schema.Array(OrchestrationV2CheckpointScope),
    checkpoints: Schema.Array(OrchestrationV2Checkpoint),
    updatedAt: Schema.DateTimeUtc,
  }),
);

const compact = (obj: Record<string, unknown>): Record<string, unknown> => {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) if (v !== undefined) out[k] = v;
  return out;
};
const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try { return DateTime.makeUnsafe(v); } catch { return null; }
};
const nonBlank = (v: string | null | undefined, fb: string): string => trimNonEmpty(v) ?? fb;
const optNull = (v: string | null | undefined): string | null => trimNonEmpty(v) ?? null;
const slug = (v: string | null | undefined, fb: string): string => {
  const s = trimNonEmpty(v) ?? "";
  return s.length > 0 && s.length <= 64 && SLUG_RE.test(s) ? s : fb;
};

const sanitizeAttachments = (items: ReadonlyArray<unknown> | undefined): Array<ChatAttachment> => {
  if (!Array.isArray(items)) return [];
  const out: Array<ChatAttachment> = [];
  for (const x of items) { const d = decodeAttachment(x); if (Option.isSome(d)) out.push(d.value); }
  return out;
};

const sanitizeModel = (raw: { readonly instanceId?: string; readonly model?: string; readonly options?: unknown } | undefined, fbInstance = "codex") => {
  const instanceId = slug(raw?.instanceId, fbInstance);
  const model = nonBlank(raw?.model, "unknown");
  if (raw?.options == null) return { instanceId, model };
  const full = { instanceId, model, options: raw.options };
  return Option.isSome(decodeModel(full)) ? full : { instanceId, model };
};

const finishOutputs = (
  outputs: Readonly<Record<string, Goat2ToolOutput>>,
  runId: string,
  itemId?: string,
): Readonly<Record<string, Goat2ToolOutput>> => finishToolOutputMap(outputs, runId, itemId);

const defaultMeta = (): Goat2RetainedMeta => ({
  title: "Untitled", projectId: null, cwd: "", providerInstanceId: "codex", runtimeMode: "full-access",
  modelSelection: { instanceId: "codex", model: "unknown" },
  branch: null, worktreePath: null, parentThreadId: null, relationshipToParent: null, sideChatOf: null,
  forkedFrom: null, latestAnswerExcerpt: "", pinOrderKey: null, settledOverride: null,
  createdAt: null, updatedAt: null, archivedAt: null, settledAt: null, unsettledAt: null,
  snoozedUntil: null, snoozedAt: null, lastSnoozeWakeAt: null, pinnedAt: null, autoSettleDisabledAt: null,
});

const applyLineageMeta = (
  meta: Goat2RetainedMeta,
  threadId: string,
  parent: { readonly threadId: string } | null | undefined,
  forked: { readonly threadId: string; readonly runId?: string | null } | null | undefined,
) => {
  if (parent) { meta.parentThreadId = optNull(parent.threadId); meta.relationshipToParent = meta.parentThreadId !== null ? "subagent" : null; }
  else if (forked) { meta.parentThreadId = optNull(forked.threadId); meta.relationshipToParent = meta.parentThreadId !== null ? "fork" : null; }
  meta.forkedFrom = forked?.runId ? { type: "run", threadId: nonBlank(forked.threadId, threadId), runId: nonBlank(forked.runId, "run") } : null;
};

const applyCardMeta = (meta: Goat2RetainedMeta, c: ThreadCard, threadId: string) => {
  meta.goal = c.goal ?? null;
  meta.followUpMode = c.followUpMode;
  meta.title = nonBlank(c.title, meta.title); meta.projectId = c.projectId; meta.cwd = c.engine.cwd;
  meta.providerInstanceId = slug(c.engine.providerInstanceId, meta.providerInstanceId);
  meta.modelSelection = sanitizeModel(c.engine.modelSelection, meta.providerInstanceId);
  if (RUNTIME_MODES.has(c.engine.runtimeMode)) meta.runtimeMode = c.engine.runtimeMode;
  meta.interactionMode = (c.interactionMode ?? c.engine.interactionMode) === "plan" ? "plan" : "default";
  meta.branch = optNull(c.workspace?.branch); meta.worktreePath = optNull(c.workspace?.worktreePath);
  applyLineageMeta(meta, threadId, c.parent, c.forkedFrom); meta.sideChatOf = optNull(c.sideChatOf);
  meta.latestAnswerExcerpt = c.latestAnswerExcerpt;
  if (meta.createdAt === null) meta.createdAt = parseDate(c.createdAt);
  meta.updatedAt = parseDate(c.updatedAt) ?? meta.updatedAt;
  meta.archivedAt = parseDate(c.archivedAt);
  meta.settledOverride = c.settledOverride === "settled" ? "settled" : c.settledOverride === "active" ? "active" : null;
  meta.settledAt = parseDate(c.settledAt); meta.unsettledAt = parseDate(c.unsettledAt);
  meta.snoozedUntil = parseDate(c.snoozedUntil); meta.snoozedAt = parseDate(c.snoozedAt); meta.lastSnoozeWakeAt = parseDate(c.lastSnoozeWakeAt);
  meta.pinnedAt = parseDate(c.pinnedAt); meta.pinOrderKey = optNull(c.pinOrderKey); meta.autoSettleDisabledAt = parseDate(c.autoSettleDisabledAt);
  meta.botId = c.botId; if (c.launchedBy !== undefined) meta.launchedBy = c.launchedBy; if (c.engineRef !== null) meta.engineRef = c.engineRef;
};

const applyMetaLine = (meta: Goat2RetainedMeta, line: LogLine, threadId: string): DateTime.Utc => {
  const lineAt = parseDate(line.at);
  if (lineAt !== null) { if (meta.createdAt === null) meta.createdAt = lineAt; meta.updatedAt = lineAt; }
  const at = lineAt ?? meta.updatedAt ?? FALLBACK_EPOCH;
  switch (line.type) {
    case "goal.updated":
      meta.goal = line.goal;
      break;
    case "thread.created":
      meta.followUpMode = line.followUpMode;
      meta.title = nonBlank(line.title, "Untitled"); meta.projectId = line.projectId; meta.cwd = line.engine.cwd;
      meta.providerInstanceId = slug(line.engine.providerInstanceId, "codex");
      meta.modelSelection = sanitizeModel(line.engine.modelSelection, meta.providerInstanceId);
      meta.runtimeMode = RUNTIME_MODES.has(line.engine.runtimeMode) ? line.engine.runtimeMode : "full-access";
      meta.interactionMode = line.engine.interactionMode === "plan" ? "plan" : "default";
      meta.branch = optNull(line.workspace?.branch); meta.worktreePath = optNull(line.workspace?.worktreePath);
      applyLineageMeta(meta, threadId, line.parent, line.forkedFrom); meta.sideChatOf = optNull(line.sideChatOf); meta.createdAt = at;
      meta.botId = line.botId; if (line.launchedBy !== undefined) meta.launchedBy = line.launchedBy; if (line.engineRef !== undefined) meta.engineRef = line.engineRef;
      break;
    case "checkpoint":
      applyCardMeta(meta, line.card, threadId);
      break;
    case "thread.changed":
      if (line.followUpMode !== undefined) meta.followUpMode = line.followUpMode;
      if (line.title !== undefined) meta.title = nonBlank(line.title, meta.title);
      if (line.providerInstanceId !== undefined) meta.providerInstanceId = slug(line.providerInstanceId, meta.providerInstanceId);
      if (line.modelSelection !== undefined) meta.modelSelection = sanitizeModel(line.modelSelection, meta.providerInstanceId);
      if (line.runtimeMode !== undefined && RUNTIME_MODES.has(line.runtimeMode)) meta.runtimeMode = line.runtimeMode;
      if (line.interactionMode !== undefined) meta.interactionMode = line.interactionMode === "plan" ? "plan" : "default";
      if (line.workspace !== undefined) { meta.branch = optNull(line.workspace?.branch); meta.worktreePath = optNull(line.workspace?.worktreePath); }
      if (line.archivedAt !== undefined) meta.archivedAt = parseDate(line.archivedAt);
      if (line.pinnedAt !== undefined) meta.pinnedAt = parseDate(line.pinnedAt);
      if (line.pinOrderKey !== undefined) meta.pinOrderKey = optNull(line.pinOrderKey);
      if (line.snoozedUntil !== undefined) meta.snoozedUntil = parseDate(line.snoozedUntil);
      if (line.snoozedAt !== undefined) meta.snoozedAt = parseDate(line.snoozedAt);
      if (line.lastSnoozeWakeAt !== undefined) meta.lastSnoozeWakeAt = parseDate(line.lastSnoozeWakeAt);
      if (line.settledAt !== undefined) meta.settledAt = parseDate(line.settledAt);
      if (line.unsettledAt !== undefined) meta.unsettledAt = parseDate(line.unsettledAt);
      if (line.settledOverride !== undefined) meta.settledOverride = line.settledOverride === "settled" ? "settled" : line.settledOverride === "active" ? "active" : null;
      if (line.autoSettleDisabledAt !== undefined) meta.autoSettleDisabledAt = parseDate(line.autoSettleDisabledAt);
      if (line.forkedFrom !== undefined) meta.forkedFrom = line.forkedFrom?.runId ? { type: "run", threadId: nonBlank(line.forkedFrom.threadId, threadId), runId: nonBlank(line.forkedFrom.runId, "run") } : null;
      break;
    case "provider.switched":
      meta.providerInstanceId = slug(line.providerInstanceId, meta.providerInstanceId);
      meta.modelSelection = sanitizeModel(line.modelSelection, meta.providerInstanceId);
      break;
    case "session.cleared":
      meta.goal = null;
      break;
    case "item.completed":
      if (isKnownTurnItem(line.item) && line.item.type === "assistant_message" && line.item.text.length > 0) meta.latestAnswerExcerpt = previewPrefix(line.item.text);
      break;
  }
  return at;
};

const applyEvictedFoldLine = (fold: Fold, line: LogLine): Fold => applyEvictedQueueFoldLine(fold, line);

const capLines = (
  lines: ReadonlyArray<LogLine>,
  retainedMeta: Goat2RetainedMeta | undefined,
  threadId: string,
  maxLines: number = MAX_IN_MEMORY_THREAD_LINES,
  checkpointCard: ThreadCard | null = null,
  checkpointFold: Fold | null = null,
  checkpointFoldSeq: number | null = null,
  resultWatermarkSeed: Goat2ResultWatermarkSeed | undefined = undefined,
): {
  readonly lines: ReadonlyArray<LogLine>;
  readonly evicted: boolean;
  readonly retainedMeta: Goat2RetainedMeta | undefined;
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq: number | null;
  readonly resultWatermarkSeed: Goat2ResultWatermarkSeed | undefined;
} => {
  if (lines.length <= maxLines) {
    return { lines, evicted: false, retainedMeta, checkpointFold, checkpointFoldSeq, resultWatermarkSeed };
  }
  const cut = lines.length - maxLines;
  const tid = nonBlank(threadId, "thread");
  const nextMeta = retainedMeta !== undefined ? { ...retainedMeta } : defaultMeta();
  if (retainedMeta === undefined && checkpointCard !== null) {
    applyCardMeta(nextMeta, checkpointCard, tid);
  }
  let nextFold = checkpointFold;
  let nextFoldSeq = checkpointFoldSeq;
  for (let i = 0; i < cut; i++) {
    const evictedLine = lines[i];
    if (evictedLine !== undefined) {
      applyMetaLine(nextMeta, evictedLine, tid);
      if (evictedLine.type === "checkpoint") {
        if (nextFold === null || nextFoldSeq === null || evictedLine.seq > nextFoldSeq) {
          nextFold = evictedLine.fold;
          nextFoldSeq = evictedLine.seq;
        }
      } else if (nextFold === null) {
        nextFold = applyEvictedFoldLine(emptyFold(), evictedLine);
        nextFoldSeq = evictedLine.seq;
      } else if (nextFoldSeq === null || evictedLine.seq > nextFoldSeq) {
        nextFold = applyEvictedFoldLine(nextFold, evictedLine);
        nextFoldSeq = evictedLine.seq;
      }
    }
  }
  return {
    lines: lines.slice(cut),
    evicted: true,
    retainedMeta: nextMeta,
    checkpointFold: nextFold,
    checkpointFoldSeq: nextFoldSeq,
    // An evicted result still hides its run's closing words (threadProjectionUserNotified.ts).
    resultWatermarkSeed: goat2ResultWatermarkSeed(resultWatermarkSeed, checkpointFold, lines.slice(0, cut)),
  };
};

const maxLinesForState = (state: Goat2ThreadState): number =>
  state.expanded === true ? MAX_EXPANDED_THREAD_LINES : MAX_IN_MEMORY_THREAD_LINES;

export function earlierHistoryBeforeSeq(state: Goat2ThreadState): number | null {
  if (state.replayGap != null) return state.replayGap.toSeq + 1;
  return newestSeqGapBefore(state.lines, undefined, state.clearedGapBefores);
}

export function hasEarlierThreadHistory(state: Goat2ThreadState): boolean {
  if (state.lines.length >= MAX_EXPANDED_THREAD_LINES) return false;
  if (state.replayGap != null) return true;
  const gapBefore = earlierHistoryBeforeSeq(state);
  if (gapBefore === null) return false;
  if (state.oldestSeq !== null && state.oldestSeq > 1) return state.hasOlder;
  return true;
}

export function hasVisibleTimelineContent(state: Goat2ThreadState): boolean {
  if ((state.checkpointFold?.openRequests.length ?? 0) > 0) return true;
  if (Object.keys(state.running).length > 0 || Object.keys(state.streaming).length > 0 || Object.keys(state.toolOutput).length > 0) return true;
  const visibleSeqs = projectThreadBranches(state.lines).visibleLineSeqs;
  return state.lines.some(
    (l) =>
      (visibleSeqs === null || visibleSeqs.has(l.seq)) &&
      (l.type === "item.completed" ||
        l.type === "input.accepted" ||
        l.type === "user.notified" ||
        l.type === "session.cleared" ||
        l.type === "request.opened" ||
        l.type === "child.started" ||
        l.type === "child.reported"),
  );
}

export function emptyThreadState(threadId: string): Goat2ThreadState {
  return { threadId, caughtUp: false, cursor: null, lines: [], oldestSeq: null, hasOlder: false, expanded: false, checkpointCard: null, checkpointFold: null, checkpointFoldSeq: null, streaming: {}, streamKinds: {}, running: {}, toolOutput: {}, usage: null, resetCount: 0 };
}

export function applyThreadReset(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_reset">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  // The replay starts at a checkpoint, which says nothing about results: keep what the dropped lines showed, so a run
  // that already delivered its result still hides its closing words (threadProjectionUserNotified.ts).
  const resultWatermarkSeed = goat2ResultWatermarkSeed(state.resultWatermarkSeed, state.checkpointFold, state.lines);
  return {
    ...emptyThreadState(state.threadId),
    resetCount: state.resetCount + 1,
    ...(resultWatermarkSeed !== undefined ? { resultWatermarkSeed } : {}),
  };
}

/** Merges a batch of log lines in a single O(N) pass, capping once and applying transitions in order. */
export function applyThreadEvents(
  state: Goat2ThreadState,
  threadId: string,
  batchLines: ReadonlyArray<LogLine>,
): Goat2ThreadState {
  if (threadId !== state.threadId || batchLines.length === 0) return state;

  let strictlyAppending = true;
  let prevSeq = state.lines.length > 0 ? state.lines[state.lines.length - 1]!.seq : -Infinity;
  let maxBatchSeq = -Infinity;
  for (let i = 0; i < batchLines.length; i++) {
    const seq = batchLines[i]!.seq;
    if (seq > maxBatchSeq) maxBatchSeq = seq;
    if (strictlyAppending) {
      if (seq <= prevSeq) strictlyAppending = false;
      else prevSeq = seq;
    }
  }

  const merged = strictlyAppending
    ? state.lines.length === 0
      ? batchLines.slice()
      : state.lines.concat(batchLines)
    : mergeLines(state.lines, batchLines);
  const capped = capLines(
    merged,
    state.retainedMeta,
    state.threadId,
    maxLinesForState(state),
    state.checkpointCard,
    state.checkpointFold,
    state.checkpointFoldSeq ?? state.cursor?.seq ?? null,
    state.resultWatermarkSeed,
  );
  const lines = capped.lines;
  const oldestSeq = lines[0]?.seq ?? null;
  const cursor =
    state.cursor !== null && maxBatchSeq > state.cursor.seq
      ? { epoch: state.cursor.epoch, seq: maxBatchSeq }
      : state.cursor;

  let { hasOlder, checkpointCard, running, streaming, streamKinds, toolOutput } = state;
  let replayGap = state.replayGap ?? null;
  let checkpointFold = capped.checkpointFold;
  let checkpointFoldSeq = capped.checkpointFoldSeq;
  if (state.lines.length === 0 && oldestSeq !== null && oldestSeq > 1) hasOlder = true;
  if (capped.evicted) {
    hasOlder = true;
    if (replayGap !== null && oldestSeq !== null && oldestSeq > replayGap.toSeq) {
      replayGap = null;
    }
  }

  let currentNewestRunId: string | null = null;
  let currentNewestRunSeq = -Infinity;
  for (let i = state.lines.length - 1; i >= 0; i--) {
    const l = state.lines[i];
    if (l !== undefined && l.type === "run.started") {
      currentNewestRunId = l.runId;
      currentNewestRunSeq = l.seq;
      break;
    }
  }

  let runningCloned = false;
  let streamingCloned = false;
  let streamKindsCloned = false;

  for (let i = 0; i < batchLines.length; i++) {
    const line = batchLines[i]!;
    if (line.type === "run.started") {
      if (line.seq >= currentNewestRunSeq) {
        currentNewestRunId = line.runId;
        currentNewestRunSeq = line.seq;
      }
    } else if (line.type === "checkpoint") {
      checkpointCard = line.card;
      if (checkpointFoldSeq === null || line.seq >= checkpointFoldSeq) {
        checkpointFold = line.fold;
        checkpointFoldSeq = line.seq;
      }
    } else if (line.type === "item.completed") {
      const started = running[line.item.id];
      if (started !== undefined && (started.runId ?? line.runId) === line.runId) {
        if (!runningCloned) {
          running = { ...running };
          runningCloned = true;
        }
        delete (running as Record<string, TurnItem>)[line.item.id];
      }
      if (currentNewestRunId === null || currentNewestRunId === line.runId) {
        if (streaming[line.item.id] !== undefined) {
          if (!streamingCloned) {
            streaming = { ...streaming };
            streamingCloned = true;
          }
          delete (streaming as Record<string, string>)[line.item.id];
          if (!streamKindsCloned) {
            streamKinds = { ...streamKinds };
            streamKindsCloned = true;
          }
          delete (streamKinds as Record<string, ContentStreamKind>)[line.item.id];
        }
        if (toolOutput[line.item.id] !== undefined) {
          if (outputPersisted(line)) {
            const { [line.item.id]: _o, ...ro } = toolOutput;
            toolOutput = ro;
          } else {
            toolOutput = finishOutputs(toolOutput, line.runId, line.item.id);
          }
        }
      }
    } else if (line.type === "run.finished") {
      const lateFinish = (currentNewestRunId ?? line.runId) !== line.runId;
      const entries = Object.entries(running);
      if (entries.length > 0) {
        const kept: Record<string, TurnItem> = {};
        let dropped = false;
        for (const [id, s] of entries) {
          if (s.runId !== line.runId || reopenedNative(s, lines)) kept[id] = s;
          else dropped = true;
        }
        if (dropped) {
          running = kept;
          runningCloned = true;
        }
      }
      if (!lateFinish) {
        if (Object.keys(streaming).length > 0) {
          streaming = {};
          streamingCloned = true;
        }
        if (Object.keys(streamKinds).length > 0) {
          streamKinds = {};
          streamKindsCloned = true;
        }
        toolOutput = finishOutputs(toolOutput, line.runId);
      }
    }
  }

  return {
    ...state,
    cursor,
    lines,
    oldestSeq,
    hasOlder,
    replayGap,
    ...(capped.retainedMeta !== undefined ? { retainedMeta: capped.retainedMeta } : {}),
    checkpointCard,
    checkpointFold,
    checkpointFoldSeq,
    ...(capped.resultWatermarkSeed !== undefined ? { resultWatermarkSeed: capped.resultWatermarkSeed } : {}),
    running,
    streaming,
    streamKinds,
    toolOutput,
  };
}

export function applyThreadEvent(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_event">): Goat2ThreadState {
  return applyThreadEvents(state, frame.threadId, [frame.line]);
}

export function applyThreadCaughtUp(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_caught_up">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  // Ephemeral overlays (`startHold`, `runStop`) are authoritative from the fresh catch-up card.
  // If an older host omits `card` on a same-cursor reconnect, strip any previously retained
  // ephemeral overlay so a cleared hold/stop is never resurrected from stale checkpoint state.
  let checkpointCard = state.checkpointCard;
  if (frame.card !== undefined) {
    checkpointCard = frame.card;
  } else if (
    state.checkpointCard !== null &&
    (state.checkpointCard.startHold !== undefined || state.checkpointCard.runStop !== undefined)
  ) {
    const { startHold: _sh, runStop: _rs, ...rest } = state.checkpointCard;
    checkpointCard = rest;
  }
  const checkpointFold = frame.fold !== undefined ? frame.fold : state.checkpointFold;
  const checkpointFoldSeq =
    frame.fold !== undefined ? frame.cursor.seq : (state.checkpointFoldSeq ?? null);
  const nativeAgents = frame.nativeAgents !== undefined ? frame.nativeAgents : state.nativeAgents;
  const replayGap = frame.replayGap !== undefined ? frame.replayGap : (state.replayGap ?? null);
  return {
    ...state,
    caughtUp: true,
    cursor: frame.cursor,
    replayGap,
    hasOlder: state.hasOlder || replayGap !== null || earlierHistoryBeforeSeq(state) !== null,
    checkpointCard,
    checkpointFold,
    checkpointFoldSeq,
    ...(nativeAgents !== undefined ? { nativeAgents } : {}),
  };
}

export function applyItemStarted(state: Goat2ThreadState, frame: FrameOf<HostFrame, "item_started">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const done = state.lines.some((l) => l.type === "item.completed" && l.item.id === frame.item.id && (frame.item.runId === null || l.runId === frame.item.runId));
  if (done && !reopenedNative(frame.item, state.lines)) return state;
  return withFirstSeen(
    { ...state, running: { ...state.running, [frame.item.id]: frame.item } },
    itemSeenKey(frame.item.runId ?? newestRunId(state.lines), frame.item.id),
  );
}

export function applyTextAppend(
  state: Goat2ThreadState,
  frame: FrameOf<HostFrame, "text_append">,
): { readonly state: Goat2ThreadState; readonly needsResync: boolean; readonly changed: boolean } {
  if (frame.threadId !== state.threadId) return { state, needsResync: false, changed: false };
  const update = applyTextAppendUpdate(state, frame);
  if (update.kind === "noop") return { state, needsResync: false, changed: false };
  if (update.kind === "resync") return { state, needsResync: true, changed: false };
  if (update.kind === "tool_output") {
    return {
      state: { ...state, toolOutput: { ...state.toolOutput, [update.itemId]: update.value } },
      needsResync: false,
      changed: true,
    };
  }
  const streamed: Goat2ThreadState = {
    ...state,
    streaming: { ...state.streaming, [update.itemId]: update.text },
    streamKinds: { ...state.streamKinds, [update.itemId]: update.streamKind },
  };
  return {
    // A stream's first text is when its row shows (a live stream belongs to the newest run).
    state: update.isFirstDelta ? withFirstSeen(streamed, itemSeenKey(newestRunId(state.lines), update.itemId)) : streamed,
    needsResync: false,
    changed: true,
  };
}

export function applyThreadPage(
  state: Goat2ThreadState,
  frame: FrameOf<HostFrame, "page">,
  options?: { readonly expand?: boolean; readonly beforeSeq?: number },
): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const expanded = options?.expand === true || state.expanded === true;
  const maxLines = expanded ? MAX_EXPANDED_THREAD_LINES : MAX_IN_MEMORY_THREAD_LINES;
  const merged = mergeLines(frame.lines, state.lines);
  const capped = capLines(
    merged,
    state.retainedMeta,
    state.threadId,
    maxLines,
    state.checkpointCard,
    state.checkpointFold,
    state.checkpointFoldSeq ?? state.cursor?.seq ?? null,
    state.resultWatermarkSeed,
  );
  const lines = capped.lines;
  const oldestSeq = lines[0]?.seq ?? null;
  let { checkpointCard } = state;
  let checkpointFold = capped.checkpointFold;
  let checkpointFoldSeq = capped.checkpointFoldSeq;
  if (checkpointCard === null) {
    for (let i = merged.length - 1; i >= 0; i--) {
      const l = merged[i];
      if (l !== undefined && l.type === "checkpoint") {
        checkpointCard = l.card;
        if (checkpointFoldSeq === null || l.seq >= checkpointFoldSeq) {
          checkpointFold = l.fold;
          checkpointFoldSeq = l.seq;
        }
        break;
      }
    }
  }
  const requestedBefore = options?.beforeSeq ?? earlierHistoryBeforeSeq(state) ?? undefined;
  const clearedGapBefores = recordResolvedGapBefore(merged, requestedBefore, state.clearedGapBefores, frame.hasMore);
  const replayGap =
    state.replayGap != null && requestedBefore === state.replayGap.toSeq + 1
      ? advanceReplayGap(state.replayGap, frame.lines, frame.hasMore)
      : (state.replayGap ?? null);
  const hasGap = replayGap !== null || newestSeqGapBefore(lines, undefined, clearedGapBefores) !== null;
  return {
    ...state,
    expanded,
    lines,
    oldestSeq,
    replayGap,
    hasOlder: replayGap !== null || frame.hasMore || capped.evicted || hasGap,
    ...(clearedGapBefores !== undefined ? { clearedGapBefores } : {}),
    ...(capped.retainedMeta !== undefined ? { retainedMeta: capped.retainedMeta } : {}),
    checkpointCard,
    checkpointFold,
    checkpointFoldSeq,
    ...(capped.resultWatermarkSeed !== undefined ? { resultWatermarkSeed: capped.resultWatermarkSeed } : {}),
  };
}

/** Merges a bounded `history_backfill` slice into `state` without duplicates or sequence inversions. */
export function applyHistoryBackfill(
  state: Goat2ThreadState,
  frame: FrameOf<HostFrame, "history_backfill">,
): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const merged = mergeLines(frame.lines, state.lines);
  const capped = capLines(
    merged,
    state.retainedMeta,
    state.threadId,
    MAX_EXPANDED_THREAD_LINES,
    state.checkpointCard,
    state.checkpointFold,
    state.checkpointFoldSeq ?? state.cursor?.seq ?? null,
    state.resultWatermarkSeed,
  );
  const lines = capped.lines;
  const oldestSeq = lines[0]?.seq ?? null;
  let { checkpointCard } = state;
  let checkpointFold = capped.checkpointFold;
  let checkpointFoldSeq = capped.checkpointFoldSeq;
  if (checkpointCard === null) {
    for (let i = merged.length - 1; i >= 0; i--) {
      const l = merged[i];
      if (l !== undefined && l.type === "checkpoint") {
        checkpointCard = l.card;
        if (checkpointFoldSeq === null || l.seq >= checkpointFoldSeq) {
          checkpointFold = l.fold;
          checkpointFoldSeq = l.seq;
        }
        break;
      }
    }
  }
  let replayGap = advanceReplayGap(state.replayGap, frame.lines, frame.hasMore, frame.nextBeforeSeq);
  if (capped.evicted && replayGap !== null && oldestSeq !== null && oldestSeq > replayGap.toSeq) {
    replayGap = null;
  }
  const hasGap =
    replayGap !== null ||
    newestSeqGapBefore(lines, undefined, state.clearedGapBefores) !== null;
  return {
    ...state,
    expanded: true,
    lines,
    oldestSeq,
    replayGap,
    hasOlder: replayGap !== null || frame.hasMore || capped.evicted || hasGap,
    ...(capped.retainedMeta !== undefined ? { retainedMeta: capped.retainedMeta } : {}),
    checkpointCard,
    checkpointFold,
    checkpointFoldSeq,
    ...(capped.resultWatermarkSeed !== undefined ? { resultWatermarkSeed: capped.resultWatermarkSeed } : {}),
  };
}

export function applyThreadUsage(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_usage">): Goat2ThreadState {
  return frame.threadId !== state.threadId ? state : { ...state, usage: { usage: frame.usage, updatedAt: frame.updatedAt } };
}

interface RunDraft {
  readonly id: string; userMessageId: string; providerInstanceId: string;
  modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: unknown };
  status: OrchestrationV2RunStatus; requestedAt: DateTime.Utc; startedAt: DateTime.Utc | null; completedAt: DateTime.Utc | null;
}
interface RequestDraft {
  readonly opened: RequestOpened; readonly createdAt: DateTime.Utc;
  status: "pending" | "resolved" | "expired" | "cancelled"; resolvedAt: DateTime.Utc | null;
  outcome?: string; decision?: ProviderApprovalDecision; feedback?: string; answers?: Record<string, unknown>;
}

const mapRunOutcome = (o: string): OrchestrationV2RunStatus =>
  o === "failed" ? "failed" : o === "interrupted" || o === "unknown" ? "interrupted" : "completed";

const mapReqKind = (k: string, item: TurnItem | undefined): ProviderRequestKind | "user_input" | "auth_refresh" | null =>
  k === "approval" ? (item !== undefined && isKnownTurnItem(item) && item.type === "approval_request" ? approvalRequestKind(item.requestKind ?? "") : "permission")
    : CUA_PERMISSION_REQUEST_KINDS.has(k) ? "permission"
    : k === "secret" || k === "handoff" ? "permission"
    : k === "question" || k === "decision" || k === "resend" ? "user_input"
    : k === "signin" ? "auth_refresh" : null;

export const overlayOutput = (item: OrchestrationV2TurnItem, out: Goat2ToolOutput | undefined): OrchestrationV2TurnItem => {
  if (out === undefined) return item;
  if (item.type === "command_execution" && out.kind === "command_output" && item.output === undefined) {
    const { outputOmitted: _omitted, ...rest } = item;
    return { ...rest, output: out.text };
  }
  if (item.type === "file_change" && out.kind === "file_change_output" && item.diffStr === undefined) {
    return { ...item, diffStr: out.text };
  }
  return item;
};

const makeBaseItem = (id: string, threadId: string, runId: string | null, ordinal: number, status: OrchestrationV2TurnItemStatus, startedAt: DateTime.Utc, completedAt: DateTime.Utc | null, updatedAt: DateTime.Utc, title: string | null = null) => ({
  id, threadId, runId, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal, status, title, startedAt, completedAt, updatedAt,
});

const makeValidatedBaseItem = (
  id: string,
  threadId: string,
  runId: string | null,
  ordinal: number,
  status: OrchestrationV2TurnItemStatus,
  startedAt: DateTime.Utc,
  completedAt: DateTime.Utc | null,
  updatedAt: DateTime.Utc,
  title: string | null = null,
) => {
  if (typeof id !== "string" || typeof threadId !== "string") return null;
  if (!Number.isSafeInteger(ordinal) || ordinal < 0) return null;
  const trimmedId = id.trim();
  const trimmedThreadId = threadId.trim();
  if (trimmedId.length === 0 || trimmedThreadId.length === 0) return null;
  let validatedRunId: RunId | null = null;
  if (runId !== null) {
    if (typeof runId !== "string") return null;
    const trimmedRunId = runId.trim();
    if (trimmedRunId.length === 0) return null;
    validatedRunId = RunId.make(trimmedRunId);
  }
  return {
    id: TurnItemId.make(trimmedId),
    threadId: ThreadId.make(trimmedThreadId),
    runId: validatedRunId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status,
    title,
    startedAt,
    completedAt,
    updatedAt,
  } as const;
};

/**
 * An engine's own user_message for a person's input (Muse, ACP and OpenCode pass one through carrying the host
 * input id) replaces the projected input row, which held the read time (run.started / input.delivered). An engine
 * only echoes a message it took into a run, so the echo keeps that input's run and read time when the engine left
 * them out (no runId, not completed, or no completedAt), and the bot chat can say "Read".
 */
function withEchoReadTime(item: TurnItem, lineRunId: string, input: Goat2InputDraft | undefined): TurnItem {
  if (!isKnownTurnItem(item) || item.type !== "user_message") return item;
  if (item.createdBy === "agent" || item.createdBy === "system") return item;
  if (item.runId !== null && item.status === "completed" && item.completedAt !== null) return item;
  const readAt =
    input?.readAt != null
      ? DateTime.formatIso(input.readAt)
      : (item.completedAt ?? item.startedAt ?? item.updatedAt);
  return { ...item, runId: item.runId ?? input?.runId ?? lineRunId, status: "completed", completedAt: readAt };
}

/** Projects a GOAT 2 thread state into a schema-validated v1 OrchestrationV2ThreadProjection. */
export function projectGoat2Thread(
  state: Goat2ThreadState,
  options?: ProjectGoat2ThreadOptions,
): OrchestrationV2ThreadProjection {
  const threadId = nonBlank(state.threadId, "thread");
  const meta: Goat2RetainedMeta = state.retainedMeta !== undefined ? { ...state.retainedMeta } : defaultMeta();
  let latestUsage: Goat2TokenUsage | undefined = state.usage?.usage;

  const hasCheckpointLine = state.lines.some((l) => l.type === "checkpoint");
  if (state.checkpointCard !== null && !hasCheckpointLine) {
    if (state.retainedMeta === undefined) applyCardMeta(meta, state.checkpointCard, threadId);
    if (latestUsage === undefined && state.checkpointCard.contextUsage !== undefined) latestUsage = state.checkpointCard.contextUsage;
  }

  const runs = new Map<string, RunDraft>();
  // Each run's run.started line (where the inputs that start it show).
  const runStartSeq = new Map<string, number>();
  const acceptedRuns = new Set<string>();
  const inputs = new Map<string, Goat2InputDraft>();
  const requests = new Map<string, RequestDraft>();
  const foldOpenedRequests = new Set<string>();
  const completedByKey = new Map<string, { readonly seq: number; readonly runId: string; readonly item: TurnItem }>();
  const coveredUserInputIds = new Set<string>();
  // Bot threads: completed assistant messages met after their run's delivered result (threadProjectionUserNotified.ts).
  const resultWatermarks = createGoat2ResultWatermarks();
  // A trimmed log's fold (capLines) or a subscription's checkpoint still names the active run and its messages.
  if (state.resultWatermarkSeed !== undefined) resultWatermarks.restore(state.resultWatermarkSeed);
  if (state.checkpointFold !== null) resultWatermarks.seedFold(state.checkpointFold);
  const postResultCompletedKeys = new Set<string>();
  const childCardsById = new Map<string, ThreadCard>(
    (options?.childCards ?? []).map((card) => [
      card.machine ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id) : card.id,
      card,
    ]),
  );
  const remoteParent = decodeRemoteMachineThreadId(threadId);
  const findChildCardForParent = (bareChildId: string): ThreadCard | undefined => {
    if (remoteParent) {
      return childCardsById.get(encodeRemoteMachineThreadId(remoteParent.nodeId, bareChildId));
    }
    const localCard = childCardsById.get(bareChildId);
    return localCard !== undefined && !localCard.machine ? localCard : undefined;
  };
  const interruptedRuns: Array<{ readonly seq: number; readonly runId: string; readonly at: DateTime.Utc }> = [];
  const clearedSessions: Array<{ readonly seq: number; readonly reason: "user_clear" | "bot_session_reset"; readonly at: DateTime.Utc }> = [];
  const userNotifiedLines: Array<Goat2UserNotifiedDraft> = [];
  const childDrafts = new Map<string, ChildSubagentDraft>();
  const childReportStatusById = new Map<string, string>();
  const completedSubagentItems: Array<{ readonly seq: number; readonly runId: string; readonly item: TurnItem }> = [];
  const queueTracker = createGoat2QueueTracker();
  const buildInputDraft = (params: {
    readonly seq: number;
    readonly inputId: string;
    readonly clientRequestId: string;
    readonly text: string;
    readonly at: DateTime.Utc;
    readonly from: { readonly kind: string; readonly threadId?: string | undefined };
    readonly createdBy?: string | undefined;
    readonly creationSource?: string | undefined;
    readonly senderThreadId?: string | undefined;
    readonly attachments?: ReadonlyArray<unknown> | undefined;
  }): Goat2InputDraft => {
    const childThreadId = params.from.kind === "child" ? trimNonEmpty(params.from.threadId) : undefined;
    const sender = trimNonEmpty(params.senderThreadId) ?? childThreadId;
    const reportedStatusAtAccept =
      childThreadId !== undefined ? childReportStatusById.get(childThreadId) : undefined;
    const wake = classifyChildCompletionWake({
      fromKind: params.from.kind,
      text: params.text,
      childThreadId,
      reportedStatus: reportedStatusAtAccept,
    });
    const isChildWake = wake.isWake;
    const childWakeStatus = wake.reportedStatus;
    return {
      seq: params.seq,
      inputId: params.inputId,
      clientRequestId: params.clientRequestId,
      text: params.text,
      at: params.at,
      fromKind: params.from.kind,
      ...(childThreadId !== undefined ? { childThreadId } : {}),
      isChildWake,
      ...(childWakeStatus !== undefined ? { childWakeStatus } : {}),
      createdBy:
        params.createdBy !== undefined && ACTORS.has(params.createdBy)
          ? params.createdBy
          : params.from.kind === "system"
            ? "system"
            : params.from.kind === "child"
              ? "agent"
              : "user",
      creationSource:
        params.creationSource !== undefined && SOURCES.has(params.creationSource)
          ? params.creationSource
          : "web",
      ...(sender !== undefined ? { senderThreadId: sender } : {}),
      attachments: sanitizeAttachments(params.attachments),
      cancelled: false,
      held: false,
      runId: null,
      readAt: null,
    };
  };
  const queueInputFactory: Goat2QueueInputFactory = {
    fromQueuedInput: (q, at, seq) =>
      buildInputDraft({
        seq,
        inputId: q.inputId,
        clientRequestId: "",
        text: q.text,
        at,
        from: q.source,
        createdBy: q.createdBy,
        creationSource: q.creationSource,
        senderThreadId: q.senderThreadId,
        attachments: q.attachments,
      }),
    fromAcceptedLine: (line, at) =>
      buildInputDraft({
        seq: line.seq,
        inputId: line.inputId,
        clientRequestId: line.clientRequestId,
        text: line.text,
        at,
        from: line.from,
        createdBy: line.createdBy,
        creationSource: line.creationSource,
        senderThreadId: line.senderThreadId,
        attachments: line.attachments,
      }),
  };
  const caughtUpFoldSeq = resolveCaughtUpFoldSeq(state);
  let currentRunId: string | null = null;
  let caughtUpFoldApplied = false;
  const applyCaughtUpFold = () => {
    if (caughtUpFoldApplied || state.checkpointFold === null) return;
    caughtUpFoldApplied = true;
    const fold = state.checkpointFold;
    const seedAt = meta.updatedAt ?? meta.createdAt ?? FALLBACK_EPOCH;
    currentRunId = fold.activeRunId;
    if (fold.activeRunId !== null && !runs.has(fold.activeRunId)) {
      const st = parseDate(fold.activeRunStartedAt) ?? seedAt;
      runs.set(fold.activeRunId, {
        id: fold.activeRunId,
        userMessageId: fold.activeRunInputIds[0] ?? fold.activeRunId,
        providerInstanceId: meta.providerInstanceId,
        modelSelection: meta.modelSelection,
        status: "running",
        requestedAt: st,
        startedAt: st,
        completedAt: null,
      });
    }
    for (const req of fold.openRequests) {
      if (!requests.has(req.requestId)) {
        requests.set(req.requestId, {
          opened: req,
          createdAt: parseDate(req.openedAt) ?? seedAt,
          status: "pending",
          resolvedAt: null,
        });
      }
    }
    seedQueueTrackerFromFold(
      queueTracker,
      fold,
      inputs,
      seedAt,
      caughtUpFoldSeq ?? 0,
      queueInputFactory,
    );
  };

  const hasPendingRequest = (requestId: string): boolean =>
    requests.get(requestId)?.status === "pending";

  const branchProjection = projectThreadBranches(state.lines);
  const visibleBranchSeqs = branchProjection.visibleLineSeqs;
  for (const line of state.lines) {
    if (caughtUpFoldSeq !== null && !caughtUpFoldApplied && line.seq > caughtUpFoldSeq) {
      applyCaughtUpFold();
    }
    const prevRunId = currentRunId;
    const isVisibleBranchLine = visibleBranchSeqs === null || visibleBranchSeqs.has(line.seq);
    if (!isVisibleBranchLine) {
      // Reconcile run lifecycle & queue tracker across ALL lines even on dormant branches so
      // fold-seeded inputs (after live 600-line eviction) bind to their dormant runId and are
      // never leaked as unassigned pending inputs onto the active branch.
      if (line.type === "checkpoint") {
        currentRunId = line.fold.activeRunId;
      } else if (line.type === "run.started") {
        currentRunId = line.runId;
      } else if (line.type === "run.finished" && currentRunId === line.runId) {
        currentRunId = null;
      }
      const dormantAt = parseDate(line.at) ?? meta.updatedAt ?? meta.createdAt ?? FALLBACK_EPOCH;
      applyQueueTrackerLine(
        queueTracker,
        line,
        inputs,
        line.type === "run.finished" ? prevRunId : currentRunId,
        hasPendingRequest,
        dormantAt,
        queueInputFactory,
      );
      continue;
    }
    const at = applyMetaLine(meta, line, threadId);
    resultWatermarks.observe(line);
    switch (line.type) {
      case "checkpoint":
        if (latestUsage === undefined && line.card.contextUsage !== undefined) latestUsage = line.card.contextUsage;
        currentRunId = line.fold.activeRunId;
        if (line.fold.activeRunId !== null && !runs.has(line.fold.activeRunId)) {
          const st = parseDate(line.fold.activeRunStartedAt) ?? at;
          runs.set(line.fold.activeRunId, { id: line.fold.activeRunId, userMessageId: line.fold.activeRunInputIds[0] ?? line.fold.activeRunId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: "running", requestedAt: st, startedAt: st, completedAt: null });
        }
        for (const req of line.fold.openRequests) if (!requests.has(req.requestId)) requests.set(req.requestId, { opened: req, createdAt: parseDate(req.openedAt) ?? at, status: "pending", resolvedAt: null });
        break;
      case "thread.created":
      case "thread.changed":
      case "provider.switched":
      case "input.accepted":
      case "input.changed":
      case "input.delivered":
      case "input.steering":
      case "input.steer_read":
        break;
      case "run.started": {
        currentRunId = line.runId;
        runStartSeq.set(line.runId, line.seq);
        const firstId = line.inputIds[0];
        const firstInp = firstId !== undefined ? inputs.get(firstId) : undefined;
        runs.set(line.runId, { id: line.runId, userMessageId: firstId ?? line.runId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: "running", requestedAt: firstInp?.at ?? at, startedAt: at, completedAt: null });
        break;
      }
      case "run.finished": {
        if (currentRunId === line.runId) currentRunId = null;
        const ex = runs.get(line.runId);
        const st = mapRunOutcome(line.outcome);
        if (ex !== undefined) { ex.status = st; ex.completedAt = at; }
        else runs.set(line.runId, { id: line.runId, userMessageId: line.runId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: st, requestedAt: at, startedAt: at, completedAt: at });
        if (line.outcome === "interrupted" || line.outcome === "unknown") {
          interruptedRuns.push({ seq: line.seq, runId: line.runId, at });
        }
        if (state.usage === null && line.tokenUsage !== undefined) latestUsage = line.tokenUsage;
        break;
      }
      case "item.completed": {
        const key = `${line.runId}\u0000${line.item.id}`;
        const prev = completedByKey.get(key);
        completedByKey.set(key, { seq: prev?.seq ?? line.seq, runId: line.runId, item: line.item });
        if (
          prev === undefined &&
          isKnownTurnItem(line.item) &&
          line.item.type === "assistant_message" &&
          resultWatermarks.hides(line.runId)
        ) {
          postResultCompletedKeys.add(key);
        }
        if (isKnownTurnItem(line.item)) {
          if (line.item.type === "assistant_message" && line.item.text.length > 0) meta.latestAnswerExcerpt = previewPrefix(line.item.text);
          if (line.item.type === "user_message") {
            const matchedInput = inputs.get(line.item.messageId);
            if (!matchedInput?.isChildWake) {
              coveredUserInputIds.add(line.item.messageId);
              coveredUserInputIds.add(line.item.id);
            }
          }
          if (line.item.type === "subagent") {
            completedSubagentItems.push({ seq: line.seq, runId: line.runId, item: line.item });
          }
        }
        break;
      }
      case "request.opened":
        // A request the queue fold opened first (below) keeps its first time, as fold.rs keeps openedAt.
        requests.set(line.requestId, { opened: line, createdAt: (foldOpenedRequests.delete(line.requestId) ? requests.get(line.requestId)?.createdAt : undefined) ?? parseDate(line.openedAt) ?? at, status: "pending", resolvedAt: null });
        break;
      case "request.resolved": {
        const req = requests.get(line.requestId);
        if (req !== undefined) {
          req.status = line.outcome === "expired" ? "expired" : line.outcome === "cancel" || line.outcome === "withdrawn" || line.outcome === "dropped" ? "cancelled" : "resolved";
          req.resolvedAt = at;
          req.outcome = line.outcome;
          if (DECISIONS.has(line.outcome)) req.decision = line.outcome as ProviderApprovalDecision;
          if (line.text !== undefined) req.feedback = line.text;
          if (line.answers !== undefined) req.answers = line.answers;
        }
        break;
      }
      case "child.started": {
        applyChildStartedDraft(childDrafts, childReportStatusById, {
          seq: line.seq,
          childThreadId: line.childThreadId,
          runId: currentRunId ?? parseRunIdFromByItemId(line.byItemId),
          task: line.task,
          at,
        });
        break;
      }
      case "child.reported": {
        applyChildReportedDraft(childDrafts, childReportStatusById, {
          seq: line.seq,
          childThreadId: line.childThreadId,
          runId: currentRunId,
          status: line.status,
          summary: line.summary,
          at,
        });
        break;
      }
      case "run.accepted":
        acceptedRuns.add(line.runId);
        break;
      case "user.notified": {
        const text = line.text.trim();
        if (text.length > 0) {
          userNotifiedLines.push({
            seq: line.seq,
            runId: line.runId,
            kind: line.kind,
            ...(line.source !== undefined ? { source: line.source } : {}),
            ...(line.stall ? { stall: { threadId: line.stall.threadId, runId: line.stall.runId, lastActivityAt: line.stall.lastActivityAt } } : {}),
            text,
            at,
            ...(isSessionResult(line) && resultWatermarks.hides(line.runId) ? { answersRun: true } : {}),
          });
        }
        break;
      }
      case "session.cleared": {
        clearedSessions.push({
          seq: line.seq,
          reason: line.reason === "bot_session_reset" ? "bot_session_reset" : "user_clear",
          at,
        });
        latestUsage = undefined;
        break;
      }
    }
    applyQueueTrackerLine(
      queueTracker,
      line,
      inputs,
      line.type === "run.finished" ? prevRunId : currentRunId,
      hasPendingRequest,
      at,
      queueInputFactory,
    );
    // The queue fold's own resend request (fold.rs ensure_resend: an unknown run or delivery, steers still sending when
    // a run ends) has no request.opened line; it is the resend/drop prompt for the inputs it holds.
    for (const opened of foldResendRequests(queueTracker)) {
      // Open here and settled in the list: the fold opened the id again (a run's resend:<runId> after an earlier one).
      if (requests.get(opened.requestId)?.status === "pending") continue;
      requests.set(opened.requestId, { opened, createdAt: parseDate(opened.openedAt) ?? at, status: "pending", resolvedAt: null });
      foldOpenedRequests.add(opened.requestId);
    }
  }
  if (caughtUpFoldSeq !== null && !caughtUpFoldApplied) {
    applyCaughtUpFold();
  }

  const threadCard = options?.threadCard ?? null;
  const fenced = threadCard?.fenced !== undefined && threadCard?.fenced !== null;
  const effectiveUpdatedAt = meta.updatedAt ?? meta.createdAt ?? FALLBACK_EPOCH;
  const effectiveCreatedAt = meta.createdAt ?? effectiveUpdatedAt;
  const newestSeq = state.lines.reduce(
    (max, entry) => (entry.seq > max ? entry.seq : max),
    state.checkpointFoldSeq ?? 0,
  );
  const fallbackLatestRunId = newestRunId(state.lines) ?? state.checkpointFold?.activeRunId ?? null;
  let activeRun: RunDraft | undefined;
  let activeRunId: string | null = null;
  if (fenced) {
    // Match Web ThreadMode.tsx:952 & ThreadCard.ts:55: a fenced thread shows stopped and drops live/queued/starting work.
    const fencedAt = parseDate(threadCard?.fenced?.at) ?? effectiveUpdatedAt;
    for (const r of runs.values()) {
      if (
        r.status === "running" ||
        r.status === "waiting" ||
        r.status === "preparing" ||
        r.status === "starting"
      ) {
        r.status = "interrupted";
        r.completedAt = r.completedAt ?? fencedAt;
      }
    }
  } else {
    const latestRunId = newestRunId(state.lines) ?? state.checkpointFold?.activeRunId ?? null;
    activeRun = latestRunId !== null ? runs.get(latestRunId) : undefined;
    activeRunId =
      activeRun !== undefined && (activeRun.status === "running" || activeRun.status === "waiting")
        ? activeRun.id
        : null;
    // Match Web timelineHelpers.tsx:31-40 (cardActiveRun): card counts while its appliedSeq >= newest loaded log seq.
    if (activeRunId === null && threadCard !== null && newestSeq <= threadCard.appliedSeq) {
      const cardRunId = threadCard.activeRunId
        ? threadCard.activeRunId
        : threadCard.status === "running"
          ? "card-active-run"
          : null;
      if (cardRunId !== null && !runs.has(cardRunId)) {
        const cardStartedAt = parseDate(threadCard.activeRunStartedAt) ?? null;
        const syntheticRun: RunDraft = {
          id: cardRunId,
          userMessageId: cardRunId,
          providerInstanceId: meta.providerInstanceId,
          modelSelection: meta.modelSelection,
          status: "running",
          requestedAt: cardStartedAt ?? effectiveUpdatedAt,
          startedAt: cardStartedAt,
          completedAt: null,
        };
        runs.set(cardRunId, syntheticRun);
        activeRun = syntheticRun;
        activeRunId = cardRunId;
      }
    }
  }

  // Engine items can carry a provider request id while request.opened assigns a host id.
  // The host's itemId and runId bind the persisted item to the answerable request, including
  // logs written before those ids were aligned. Do not match reused item ids across runs.
  let userInputRequestsByKey: Map<string, RequestDraft> | undefined;
  const requestForItem = (item: TurnItem, runId: string | null) => {
    if (!isKnownTurnItem(item) || item.type !== "user_input_request") return undefined;
    if (userInputRequestsByKey === undefined) {
      userInputRequestsByKey = new Map<string, RequestDraft>();
      for (const req of requests.values()) {
        if (
          req.opened.itemId != null &&
          mapReqKind(req.opened.kind, req.opened.item) === "user_input"
        ) {
          // Overwrite in insertion order so the latest matching request wins (matches findLast).
          userInputRequestsByKey.set(`${req.opened.runId ?? ""}\u0000${req.opened.itemId}`, req);
        }
      }
    }
    return userInputRequestsByKey.get(`${runId ?? ""}\u0000${item.id}`);
  };

  const projectedItems: Array<{ readonly item: OrchestrationV2TurnItem; readonly synthetic: boolean }> = [];
  const usedIds = new Set<string>();
  // Each row id's (run, item) as the live marks and the log name it (itemSeenKey), for the steer order below.
  const allocatedFrom = new Map<string, string>();
  let maxOrdinal = -1;
  const allocId = (rawId: string, runId: string | null): string => {
    const clean = nonBlank(rawId, "item");
    const chosen = !usedIds.has(clean) ? clean : runId !== null ? encodeScopedTurnItemId(runId, clean) : `${clean}:${usedIds.size + 1}`;
    usedIds.add(chosen);
    allocatedFrom.set(chosen, itemSeenKey(runId, rawId));
    return chosen;
  };

  const rawPendingQueueIds = collectPendingQueuedInputIds(
    queueTracker,
    inputs,
    coveredUserInputIds,
  ).filter((id) => !runs.has(id));

  const liveCard = options?.liveCard ?? threadCard;
  const snapCard = state.checkpointCard ?? null;
  const effectiveCard =
    liveCard === null
      ? snapCard
      : snapCard === null
        ? liveCard
        : snapCard.cardSeq > liveCard.cardSeq
          ? snapCard
          : liveCard;
  const cardFenced = effectiveCard?.fenced !== undefined && effectiveCard?.fenced !== null;
  // A steer the host just took into a running run is a queued input until its input.steering line, a durable write
  // later. It shows as the steer it is from the start, as the web hands it off (host/steerHandoff.ts), never as a hidden
  // queued row: the feed skips those (threadActivity.ts buildThreadFeed). The host keeps a steer queued only when the run
  // is stopping or the input is held (those stay queued), or when the engine declined it (input.delivered: a followup).
  const steerHandoff = new Set<string>();
  if (!fenced && activeRunId !== null && (activeRun?.status === "running" || activeRun?.status === "waiting") && effectiveCard?.runStop?.runId !== activeRunId) {
    const steerMode = new Set<string>();
    const settled = new Set<string>();
    for (const line of state.lines) {
      if ((line.type === "input.accepted" || line.type === "input.changed") && line.mode !== undefined) {
        if (line.mode === "steer") steerMode.add(line.inputId);
        else steerMode.delete(line.inputId);
      } else if (line.type === "input.steering" || line.type === "input.delivered") settled.add(line.inputId);
    }
    for (const id of rawPendingQueueIds) if (steerMode.has(id) && !settled.has(id)) steerHandoff.add(id);
  }
  const pendingQueueIds = fenced ? [] : rawPendingQueueIds.filter((id) => !steerHandoff.has(id));
  const pendingQueueSet = new Set(pendingQueueIds);
  const droppedQueueSet = fenced ? new Set(rawPendingQueueIds) : null;
  const isBotThread =
    (typeof meta.botId === "string" && meta.botId.trim().length > 0) ||
    (typeof effectiveCard?.botId === "string" && effectiveCard.botId.trim().length > 0) ||
    effectiveCard?.kind === "bot" ||
    isGoatBotSessionThreadId(threadId);
  // After a run's delivered result its assistant text is turn-closing chatter: completed ones met after the result,
  // and live ones while the run's result stands (no steer since).
  const hiddenAfterResult = (key: string) => isBotThread && postResultCompletedKeys.has(key);
  // A whole-reply placeholder ("NO_REPLY", "No response.") says nothing for the person: never a bot bubble, as on Web.
  const placeholderAnswer = (item: TurnItem) =>
    isBotThread && isKnownTurnItem(item) && item.type === "assistant_message" && isBotNoReplyPlaceholder(item.text);
  const hidesLiveBotPlaceholder = (text: string) => isBotThread && couldBeBotNoReplyPlaceholderPrefix(text);
  // Every line is in: a carried seed the replay never passed joins now (threadProjectionUserNotified.ts).
  resultWatermarks.settle();
  const liveAfterResult = (runId: string | null) => isBotThread && resultWatermarks.hides(runId);
  const completedAssistantTextsByRun = new Map<string, Array<string>>();
  const activeStreamingTexts: Array<string> = [];
  if (isBotThread && userNotifiedLines.length > 0) {
    for (const [key, entry] of completedByKey) {
      if (hiddenAfterResult(key)) continue;
      if (!isKnownTurnItem(entry.item) || entry.item.type !== "assistant_message") continue;
      if (placeholderAnswer(entry.item)) continue;
      const trimmed = entry.item.text.trim();
      if (trimmed.length === 0) continue;
      const bucket = completedAssistantTextsByRun.get(entry.runId);
      if (bucket !== undefined) bucket.push(trimmed);
      else completedAssistantTextsByRun.set(entry.runId, [trimmed]);
    }
    if (!fenced) {
      for (const [rawId, text] of Object.entries(state.streaming)) {
        const kind = state.streamKinds[rawId] ?? "assistant_text";
        if (
          kind === "assistant_text" &&
          text.trim().length > 0 &&
          !liveAfterResult(activeRunId) &&
          !hidesLiveBotPlaceholder(text)
        ) {
          activeStreamingTexts.push(text.trim());
        }
      }
      for (const item of Object.values(state.running)) {
        if (isKnownTurnItem(item) && item.type === "assistant_message") {
          const effectiveText = state.streaming[item.id] ?? item.text;
          if (
            effectiveText.trim().length > 0 &&
            !liveAfterResult(item.runId ?? activeRunId) &&
            !hidesLiveBotPlaceholder(effectiveText)
          ) {
            activeStreamingTexts.push(effectiveText.trim());
          }
        }
      }
    }
  }
  const projectedUserNotified = isBotThread
    ? selectProjectedUserNotified({
        lines: userNotifiedLines,
        completedAssistantTextsByRun,
        activeRunId,
        activeStreamingTexts,
      })
    : [];

  type SeqEntry =
    | { readonly kind: "completed"; readonly seq: number; readonly runId: string; readonly item: TurnItem }
    | { readonly kind: "input"; readonly seq: number; readonly input: Goat2InputDraft }
    | { readonly kind: "user_notified"; readonly seq: number; readonly notified: Goat2UserNotifiedDraft }
    | { readonly kind: "child"; readonly seq: number; readonly draft: ChildSubagentDraft }
    | { readonly kind: "interrupt_result"; readonly seq: number; readonly runId: string; readonly at: DateTime.Utc }
    | { readonly kind: "session_cleared"; readonly seq: number; readonly reason: "user_clear" | "bot_session_reset"; readonly at: DateTime.Utc };
  const timeline: Array<SeqEntry> = [
    ...[...completedByKey]
      .filter(([key, e]) => !hiddenAfterResult(key) && !placeholderAnswer(e.item))
      .map(([, e]) => ({ kind: "completed" as const, ...e })),
    ...[...inputs.values()]
      .filter(
        (i) =>
          !i.cancelled &&
          !i.held &&
          !coveredUserInputIds.has(i.inputId) &&
          !(droppedQueueSet?.has(i.inputId) ?? false) &&
          (visibleBranchSeqs === null ||
            (i.runId !== null
              ? branchProjection.activeRunIds.has(i.runId)
              : visibleBranchSeqs.has(i.seq) || pendingQueueSet.has(i.inputId))),
      )
      // An input that starts a run shows where that run starts, as GOAT 1 and the web draw it (projectThread.ts showInput
      // at run.started): one accepted while an earlier run went on (a queued followup, a declined steer) otherwise sat
      // inside that earlier run's rows.
      .map((input) => ({ kind: "input" as const, seq: input.deliveredAs !== "steer" && input.runId !== null ? Math.max(input.seq, runStartSeq.get(input.runId) ?? input.seq) : input.seq, input })),
    ...projectedUserNotified.map((notified) => ({ kind: "user_notified" as const, seq: notified.seq, notified })),
    ...[...childDrafts.values()].map((draft) => ({ kind: "child" as const, seq: draft.seq, draft })),
    ...interruptedRuns
      .map((entry) => ({ kind: "interrupt_result" as const, ...entry })),
    ...clearedSessions
      .map((entry) => ({ kind: "session_cleared" as const, ...entry })),
  ].sort((a, b) => a.seq - b.seq);

  for (const entry of timeline) {
    if (entry.kind === "session_cleared") {
      const itemId = allocId(`session_cleared:${entry.reason}:${entry.seq}`, null);
      maxOrdinal += 1;
      const base = makeValidatedBaseItem(itemId, threadId, null, maxOrdinal, "completed", entry.at, entry.at, entry.at, null);
      if (base !== null) {
        projectedItems.push({
          item: {
            ...base,
            type: "system_notice",
            message: entry.reason === "bot_session_reset" ? "Bot session reset" : "Context cleared",
            severity: "info",
          },
          synthetic: true,
        });
      }
    } else if (entry.kind === "interrupt_result") {
      const heldBackgroundStop =
        !fenced &&
        !cardFenced &&
        effectiveCard?.runStop?.background === true &&
        effectiveCard.runStop.runId === entry.runId &&
        effectiveCard.runStop.unresponsiveAt !== undefined;
      if (heldBackgroundStop) continue;
      const itemId = allocId(`interrupt-result:${entry.runId}`, entry.runId);
      maxOrdinal += 1;
      const base = makeValidatedBaseItem(itemId, threadId, entry.runId, maxOrdinal, "interrupted", entry.at, entry.at, entry.at, null);
      if (base !== null) {
        projectedItems.push({
          item: {
            ...base,
            type: "run_interrupt_result",
            message: "Run interrupted",
          },
          synthetic: true,
        });
      }
    } else if (entry.kind === "completed") {
      let source = entry.item;
      if (isKnownTurnItem(entry.item) && entry.item.type === "user_message") {
        const matchedInput = inputs.get(entry.item.messageId) ?? inputs.get(entry.item.id);
        if (matchedInput?.isChildWake === true) continue;
        source = withEchoReadTime(entry.item, entry.runId, matchedInput);
        // The echo of GOAT's own input (a pull request watch update or watchdog notice) stays GOAT's, as the input row it replaces.
        if (matchedInput?.createdBy === "system" && isKnownTurnItem(source) && source.type === "user_message") {
          source = { ...source, createdBy: "system" };
        } else if (
          matchedInput &&
          isKnownTurnItem(source) &&
          source.type === "user_message" &&
          (matchedInput.createdBy === "agent" || matchedInput.senderThreadId || matchedInput.creationSource === "mcp")
        ) {
          // The provider may describe a relayed input as a human turn on any thread. The host knows its sender.
          source = {
            ...source,
            createdBy: "agent",
            ...(matchedInput.senderThreadId ? { senderThreadId: matchedInput.senderThreadId } : {}),
            ...(matchedInput.creationSource ? { creationSource: matchedInput.creationSource } : {}),
          };
        } else if (
          matchedInput?.createdBy === "user" &&
          isKnownTurnItem(source) &&
          source.type === "user_message"
        ) {
          // Preserve the human sender's creationSource across provider echoes so human-pasted text stays theirs.
          source = {
            ...source,
            createdBy: "user",
            ...(matchedInput.creationSource ? { creationSource: matchedInput.creationSource } : {}),
          };
        }
      }
      const targetId = allocId(source.id, entry.runId);
      const matched = requestForItem(source, entry.runId);
      if (matched && isKnownTurnItem(source) && source.type === "user_input_request") source = { ...source, requestId: matched.opened.requestId };
      const projected = projectTurnItem(scopeRemoteTurnItem(targetId === source.id ? source : { ...source, id: targetId }, threadId));
      if (projected === null) continue;
      const out = state.toolOutput[entry.item.id];
      const outMatches = out !== undefined && (out.finishedRunId === entry.runId || (out.finishedRunId === undefined && entry.runId === (activeRunId ?? fallbackLatestRunId)));
      let item = outMatches ? overlayOutput(projected, out) : projected;
      if (item.type === "approval_request") {
        const req = matched ?? requests.get(item.requestId);
        if (req !== undefined) {
          const rawKind = isKnownTurnItem(source) && source.type === "approval_request" ? source.requestKind : undefined;
          item = normalizeApprovalRequestCard(item, req.opened, rawKind);
        }
      }
      if ((item.type === "approval_request" || item.type === "user_input_request") && (item.status === "waiting" || item.status === "running")) {
        const req = requests.get(item.requestId);
        if (req !== undefined && req.status !== "pending") item = { ...item, status: req.status === "resolved" ? "completed" : "cancelled" };
      }
      if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
      projectedItems.push({ item, synthetic: false });
    } else if (entry.kind === "user_notified") {
      const itemId = allocId(`user-notified:${entry.seq}`, entry.notified.runId);
      maxOrdinal += 1;
      const base = makeValidatedBaseItem(
        itemId,
        threadId,
        entry.notified.runId,
        maxOrdinal,
        "completed",
        entry.notified.at,
        entry.notified.at,
        entry.notified.at,
      );
      if (base !== null) {
        const item: OrchestrationV2TurnItem = isHostNotice(entry.notified)
          ? { ...base, type: "system_notice", message: entry.notified.text, severity: "info" }
          : {
              ...base,
              type: "assistant_message",
              messageId: MessageId.make(base.id),
              text: entry.notified.text,
              streaming: false,
              // The result that answers the run in full is its final answer (v1 marks it `final_answer`; zen keeps it).
              ...(entry.notified.answersRun === true ? { phase: "final_answer" as const } : {}),
            };
        projectedItems.push({ item, synthetic: true });
      }
    } else if (entry.kind === "child") {
      const itemId = allocId(`child:${entry.draft.childThreadId}`, entry.draft.runId);
      maxOrdinal += 1;
      const childItem = buildChildSubagentTurnItem({
        id: itemId,
        threadId,
        ordinal: maxOrdinal,
        draft: entry.draft,
        card: findChildCardForParent(entry.draft.childThreadId),
        fallbackProviderInstanceId: meta.providerInstanceId,
        ...(options?.resolveProviderDriver !== undefined ? { resolveProviderDriver: options.resolveProviderDriver } : {}),
      });
      if (childItem !== null) projectedItems.push({ item: childItem, synthetic: false });
    } else {
      const { input } = entry;
      const isPendingQueued = !input.isChildWake && pendingQueueSet.has(input.inputId);
      const handingOff = steerHandoff.has(input.inputId);
      const itemRunId = isPendingQueued ? nonBlank(input.inputId, "queued") : handingOff ? activeRunId : input.runId;
      const itemId = allocId(input.inputId, itemRunId);
      maxOrdinal += 1;
      if (input.isChildWake) {
        const wakeHeader = parseChildCompletionWakeHeader(input.text, input.childThreadId);
        const childId = input.childThreadId ?? wakeHeader?.childThreadId;
        const draft = childId !== undefined ? childDrafts.get(childId) : undefined;
        const notice = buildChildWakeNotificationItem({
          id: itemId,
          threadId,
          runId: input.runId,
          ordinal: maxOrdinal,
          at: input.at,
          childThreadId: childId,
          card: childId !== undefined ? findChildCardForParent(childId) : undefined,
          titleFallback: wakeHeader?.title || draft?.task,
          reportedStatus: input.childWakeStatus ?? wakeHeader?.status,
        });
        if (notice !== null) projectedItems.push({ item: notice, synthetic: true });
        continue;
      }
      const inputIntent = isPendingQueued
        ? ("queued_turn" as const)
        : input.deliveredAs === "steer" || handingOff
          ? ("steer" as const)
          : ("turn_start" as const);
      const readAt = isPendingQueued ? null : input.readAt;
      const trimmedMsgId = typeof input.inputId === "string" ? input.inputId.trim() : "";
      const base =
        trimmedMsgId.length > 0 && typeof input.text === "string"
          ? makeValidatedBaseItem(
              itemId,
              threadId,
              itemRunId,
              maxOrdinal,
              isPendingQueued ? "pending" : "completed",
              input.at,
              readAt,
              readAt ?? input.at,
            )
          : null;
      if (base !== null) {
        projectedItems.push({
          item: {
            ...base,
            type: "user_message",
            createdBy: input.createdBy as "user" | "agent" | "system",
            creationSource: input.creationSource as "web" | "mobile" | "mcp" | "provider" | "server",
            messageId: MessageId.make(trimmedMsgId),
            ...(input.senderThreadId !== undefined ? { senderThreadId: ThreadId.make(input.senderThreadId) } : {}),
            inputIntent,
            text: input.text,
            attachments: input.attachments,
          },
          synthetic: true,
        });
      }
    }
  }

  const handledStreaming = new Set<string>();
  const handledOutputs = new Set<string>();
  if (!fenced) {
    for (const [rawId, rItem] of Object.entries(state.running)) {
      const liveText = state.streaming[rawId];
      if (
        isKnownTurnItem(rItem) &&
        rItem.type === "assistant_message" &&
        (liveAfterResult(rItem.runId ?? activeRunId) || hidesLiveBotPlaceholder(liveText ?? rItem.text))
      ) {
        handledStreaming.add(rawId);
        continue;
      }
      const targetId = allocId(rawId, rItem.runId ?? activeRunId);
      const matched = requestForItem(rItem, rItem.runId ?? activeRunId);
      let enriched: TurnItem = matched && isKnownTurnItem(rItem) && rItem.type === "user_input_request" ? { ...rItem, id: targetId, requestId: matched.opened.requestId } : targetId === rItem.id ? rItem : { ...rItem, id: targetId };
      if (liveText !== undefined && isKnownTurnItem(enriched)) {
        if (enriched.type === "assistant_message" || enriched.type === "reasoning") { enriched = { ...enriched, text: liveText, streaming: true }; handledStreaming.add(rawId); }
        else if (enriched.type === "proposed_plan") { enriched = { ...enriched, markdown: liveText, streaming: true }; handledStreaming.add(rawId); }
      }
      const projected = projectTurnItem(scopeRemoteTurnItem(enriched, threadId));
      if (projected === null) continue;
      const out = state.toolOutput[rawId];
      let item = out !== undefined && out.finishedRunId === undefined ? overlayOutput(projected, out) : projected;
      if (item.type === "approval_request") {
        const req = matched ?? requests.get(item.requestId);
        if (req !== undefined) {
          const rawKind = isKnownTurnItem(enriched) && enriched.type === "approval_request" ? enriched.requestKind : undefined;
          item = normalizeApprovalRequestCard(item, req.opened, rawKind);
        }
      }
      if (out !== undefined && out.finishedRunId === undefined) handledOutputs.add(rawId);
      if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
      projectedItems.push({ item, synthetic: false });
    }

    for (const [rawId, text] of Object.entries(state.streaming)) {
      if (handledStreaming.has(rawId) || typeof text !== "string") continue;
      const kind = state.streamKinds[rawId] ?? "assistant_text";
      if (kind === "assistant_text" && (liveAfterResult(activeRunId) || hidesLiveBotPlaceholder(text))) continue;
      const itemId = allocId(rawId, activeRunId);
      maxOrdinal += 1;
      const base = makeValidatedBaseItem(itemId, threadId, activeRunId, maxOrdinal, "running", activeRun?.startedAt ?? effectiveUpdatedAt, null, effectiveUpdatedAt);
      if (base !== null) {
        const item: OrchestrationV2TurnItem =
          kind === "reasoning_text" || kind === "reasoning_summary_text"
            ? { ...base, type: "reasoning", text, streaming: true }
            : kind === "plan_text"
              ? { ...base, type: "proposed_plan", planId: PlanId.make(base.id), markdown: text, streaming: true }
              : { ...base, type: "assistant_message", messageId: MessageId.make(base.id), text, streaming: true };
        projectedItems.push({ item, synthetic: false });
      }
    }

    for (const [rawId, out] of Object.entries(state.toolOutput)) {
      if (out.finishedRunId !== undefined || handledOutputs.has(rawId) || typeof out.text !== "string") continue;
      const itemId = allocId(rawId, activeRunId);
      maxOrdinal += 1;
      const base = makeValidatedBaseItem(itemId, threadId, activeRunId, maxOrdinal, "running", activeRun?.startedAt ?? effectiveUpdatedAt, null, effectiveUpdatedAt);
      if (base !== null) {
        const item: OrchestrationV2TurnItem =
          out.kind === "file_change_output"
            ? { ...base, type: "file_change", fileName: "file", diffStr: out.text }
            : { ...base, type: "command_execution", input: "", output: out.text };
        projectedItems.push({ item, synthetic: false });
      }
    }
  }

  const runtimeRequests: Array<Record<string, unknown>> = [];
  const requestCards = new Map<string, string>();
  // A steer sits below the rows of its run that showed before it and above those that showed after it, the way the
  // web timeline orders it (@goat2/contracts-rs steerOrder.ts): the log alone puts it above an answer that was
  // streaming when it was sent, and that answer, logged after it, below it for good.
  const steerFacts = steerOrderFacts([{
    lines: state.lines,
    activeRunId,
    running: state.running,
    firstSeen: state.firstSeen,
    keys: { item: (itemId, runId) => itemSeenKey(runId, itemId), message: (inputId) => [inputId] },
  }]);
  const steerOrdered = orderAroundSteers(projectedItems, steerFacts, {
    steerId: ({ item }) =>
      item.type === "user_message" && (item.inputIntent === "steer" || item.inputIntent === "promoted_queued_to_steer") ? item.messageId : null,
    itemId: ({ item }) => allocatedFrom.get(item.id) ?? null,
    runId: ({ item }) => item.runId,
    activeRunId,
  });
  if (steerOrdered !== projectedItems) projectedItems.splice(0, projectedItems.length, ...steerOrdered);
  for (const { item } of projectedItems) if (item.type === "approval_request" || item.type === "user_input_request") requestCards.set(item.requestId, item.type);
  for (const req of requests.values()) {
    const kind = mapReqKind(req.opened.kind, req.opened.item);
    if (kind === null) continue;
    if (fenced && req.status === "pending") continue;
    if (!fenced && req.status === "pending" && activeRun !== undefined && activeRun.status === "running") activeRun.status = "waiting";
    runtimeRequests.push(compact({
      id: nonBlank(req.opened.requestId, "request"), nodeId: nonBlank(req.opened.itemId ?? req.opened.requestId, "request"),
      providerTurnId: null, nativeRequestRef: null, kind, status: req.status,
      responseCapability: req.status === "pending" ? { type: "live", providerSessionId: "goat2", supportsFeedback: true } : { type: "message" },
      createdAt: req.createdAt, resolvedAt: req.resolvedAt, decision: req.decision, feedback: req.feedback, answers: req.answers,
    }));
    if (req.opened.kind === "secret" || req.opened.kind === "handoff") {
      const cardId = allocId(req.opened.requestId, req.opened.runId);
      maxOrdinal += 1;
      const specialCard = buildSpecialRequestCard({
        req, threadId, providerInstanceId: meta.providerInstanceId,
        environmentId: options?.environmentId ?? "goat2", cardId, ordinal: maxOrdinal,
      });
      if (specialCard !== null) projectedItems.push({ item: specialCard, synthetic: true });
      continue;
    }
    if (req.status === "pending") {
      const expected = kind === "user_input" ? "user_input_request" : "approval_request";
      if (requestCards.get(req.opened.requestId) !== expected) {
        let card: OrchestrationV2TurnItem | null = null;
        if (req.opened.item !== undefined) {
          const p = projectTurnItem(scopeRemoteTurnItem({ ...req.opened.item, id: allocId(req.opened.item.id, req.opened.runId) }, threadId));
          if (p !== null && p.type === expected) {
            if (p.type === "approval_request") {
              const rawKind =
                isKnownTurnItem(req.opened.item) && req.opened.item.type === "approval_request"
                  ? req.opened.item.requestKind
                  : undefined;
              card = normalizeApprovalRequestCard(p, req.opened, rawKind);
            } else {
              card = p;
            }
          }
        }
        if (card === null) {
          const cardId = allocId(req.opened.itemId ?? `req-${req.opened.requestId}`, req.opened.runId);
          maxOrdinal += 1;
          const base = makeBaseItem(cardId, threadId, optNull(req.opened.runId), maxOrdinal, "waiting", req.createdAt, null, req.createdAt, optNull(req.opened.summary));
          const isDecision = req.opened.kind === "decision";
          const isResend = req.opened.kind === "resend";
          const isSignin = kind === "auth_refresh";
          const resendQuestion =
            req.opened.context && req.opened.context.trim().length > 0 && req.opened.context.trim() !== req.opened.summary.trim()
              ? `${req.opened.summary}\n\n${req.opened.context}`
              : req.opened.summary;
          const raw = expected === "user_input_request"
            ? {
                ...base, type: "user_input_request", requestId: nonBlank(req.opened.requestId, cardId),
                questions: isResend
                  ? [{
                      id: GOAT2_RESEND_QUESTION_ID,
                      header: "Held message",
                      question: nonBlank(resendQuestion, "The host could not tell whether this message reached the agent."),
                      options: [
                        { label: "Resend", description: "Send the held message again", value: "resend" },
                        { label: "Drop", description: "Discard the held message", value: "dropped" },
                      ],
                      allowCustomAnswer: false,
                    }]
                  : isDecision
                  ? [{
                      id: GOAT2_DECISION_QUESTION_ID,
                      header: nonBlank(req.opened.summary, "Decision"),
                      question: nonBlank(req.opened.context ?? req.opened.summary, "Please choose an option"),
                      options: (req.opened.options ?? []).map((o, idx) => { const l = nonBlank(o.label, o.id || `Option ${idx + 1}`); return { label: l, description: nonBlank(o.consequence, l), value: o.id }; }),
                      allowCustomAnswer: false,
                    }]
                  : req.opened.options && req.opened.options.length > 0
                    ? [{ id: "response", header: nonBlank(req.opened.summary, "Question"), question: nonBlank(req.opened.context ?? req.opened.summary, "Please choose an option"), options: req.opened.options.map((o, idx) => { const l = nonBlank(o.label, o.id || `Option ${idx + 1}`); return { label: l, description: nonBlank(o.consequence, l), value: o.id }; }) }]
                    : [{ id: "response", header: nonBlank(req.opened.summary, "Question"), question: nonBlank(req.opened.context ?? req.opened.summary, "Please respond"), options: [], allowCustomAnswer: true }],
              }
            : compact({
                ...base,
                type: "approval_request",
                requestId: nonBlank(req.opened.requestId, cardId),
                requestKind: approvalRequestKind(kind ?? ""),
                ...(isSignin ? { appName: "Sign in" } : {}),
                prompt: isSignin ? nonBlank(req.opened.summary, "Sign in required") : req.opened.summary,
                reason: req.opened.context,
              });
          const decoded = decodeTurnItemOption(raw);
          if (Option.isSome(decoded)) {
            card =
              decoded.value.type === "approval_request"
                ? normalizeApprovalRequestCard(decoded.value, req.opened)
                : decoded.value;
          }
        }
        if (card !== null) { requestCards.set(req.opened.requestId, expected); projectedItems.push({ item: card, synthetic: true }); }
      }
    }
  }

  const candidateStartHold = !cardFenced ? effectiveCard?.startHold : undefined;
  const startHoldRun = candidateStartHold !== undefined ? runs.get(candidateStartHold.runId) : undefined;
  const activeStartHold =
    candidateStartHold !== undefined &&
    startHoldRun !== undefined &&
    !acceptedRuns.has(candidateStartHold.runId) &&
    (startHoldRun.status === "running" ||
      startHoldRun.status === "waiting" ||
      startHoldRun.status === "starting") &&
    (effectiveCard?.activeRunId == null || effectiveCard.activeRunId === candidateStartHold.runId)
      ? candidateStartHold
      : undefined;

  const candidateRunStop = !cardFenced ? effectiveCard?.runStop : undefined;
  const stopRun = candidateRunStop !== undefined ? runs.get(candidateRunStop.runId) : undefined;
  const stopRunActive =
    stopRun !== undefined &&
    (stopRun.status === "running" || stopRun.status === "waiting" || stopRun.status === "starting");
  const activeRunStop =
    candidateRunStop !== undefined &&
    stopRun !== undefined &&
    (stopRunActive || (candidateRunStop.background && candidateRunStop.unresponsiveAt !== undefined))
      ? candidateRunStop
      : undefined;

  if (
    activeRunStop !== undefined &&
    !projectedItems.some(
      ({ item }) => item.type === "run_interrupt_request" && item.runId === activeRunStop.runId,
    )
  ) {
    const requestedAt =
      parseDate(activeRunStop.requestedAt) ?? stopRun?.startedAt ?? effectiveUpdatedAt;
    const unresponsiveAt = parseDate(activeRunStop.unresponsiveAt);
    const itemId = allocId(`run-interrupt-request:${activeRunStop.runId}`, activeRunStop.runId);
    maxOrdinal += 1;
    const base = makeValidatedBaseItem(
      itemId,
      threadId,
      activeRunStop.runId,
      maxOrdinal,
      "waiting",
      requestedAt,
      null,
      unresponsiveAt ?? requestedAt,
    );
    if (base !== null) {
      projectedItems.push({
        item: {
          ...base,
          type: "run_interrupt_request",
          message: "Stopped by user",
          ...(unresponsiveAt !== null ? { unresponsiveAt } : {}),
          holdsQueue: true,
        },
        synthetic: true,
      });
    }
  }

  const decodedUsage = latestUsage !== undefined ? decodeUsage(latestUsage) : Option.none();
  const runOrdinals = new Map<string, number>();
  let runOrdinal = 0;
  for (const r of runs.values()) { runOrdinal += 1; runOrdinals.set(r.id, runOrdinal); }
  const turnItems = projectedItems.map((e) => e.item);
  const { checkpointScopes, checkpoints, runCheckpointIds } = projectCheckpoints({ threadId, cwd: meta.cwd, items: turnItems, runOrdinals });
  const { activeProviderThreadId, providerSessions, providerThreads } = projectProviderSessionsAndThreads({
    threadId, cwd: meta.cwd, providerInstanceId: meta.providerInstanceId, model: meta.modelSelection.model,
    engineRef: meta.engineRef ?? options?.threadCard?.engineRef ?? null, activeRunId, runCount: runs.size + pendingQueueIds.length, decodedUsage, goal: meta.goal ?? null,
    usageUpdatedAt: parseDate(state.usage?.updatedAt), createdAt: effectiveCreatedAt, updatedAt: effectiveUpdatedAt, options,
  });
  const launchedBy = projectLaunchLineage(meta.launchedBy);
  const remote = decodeRemoteMachineThreadId(threadId);
  const scopeRelated = (id: string | null) => id !== null && remote ? encodeRemoteMachineThreadId(remote.nodeId, id) : id;
  const parentThreadId = scopeRelated(meta.parentThreadId);
  const projectId = remote
    ? meta.projectId === null
      ? `${FOLDER_PREFIX}remote:${encodeURIComponent(remote.nodeId)}:${meta.cwd}`
      : encodeRemoteMachineThreadId(remote.nodeId, meta.projectId)
    : meta.projectId ?? `${FOLDER_PREFIX}${meta.cwd}`;
  const attribution = deriveThreadAttribution({
    botId: meta.botId, launchedBy: meta.launchedBy,
    parent: meta.parentThreadId !== null ? { threadId: meta.parentThreadId } : null,
  });

  const subagents = projectGoat2Subagents({
    threadId,
    fallbackProviderInstanceId: meta.providerInstanceId,
    activeRunId,
    latestRunId: fallbackLatestRunId,
    effectiveUpdatedAt,
    childDrafts,
    childCardsById,
    nativeAgents: state.nativeAgents,
    completedSubagentItems,
    runningItems: fenced ? {} : state.running,
    ...(options?.resolveProviderDriver !== undefined ? { resolveProviderDriver: options.resolveProviderDriver } : {}),
  });
  const executionEntities = projectExecutionEntities({
    threadId,
    runs: [...runs.values()],
    activeRunId,
    activeProviderThreadId,
    turnItems,
    streaming: fenced ? {} : state.streaming,
    toolOutput: fenced ? {} : state.toolOutput,
    nativeAgents: state.nativeAgents,
    subagents,
    fenced,
    effectiveUpdatedAt,
  });

  // `turnItems`, `attempts`, `nodes`, `providerTurns`, and `subagents` are already schema-decoded above;
  // validate only the remaining envelope fields once instead of re-decoding every TurnItem 3 extra times.
  const envelope = decodeProjectionEnvelope({
    thread: compact({
      createdBy: attribution.createdBy, creationSource: attribution.creationSource, id: threadId, projectId,
      title: meta.title, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection,
      runtimeMode: meta.runtimeMode, interactionMode: GOAT2_PLAN_MODE_ENABLED ? (meta.interactionMode ?? "default") : "default", branch: meta.branch, worktreePath: meta.worktreePath,
      activeProviderThreadId, launchedBy,
      lineage: { parentThreadId, relationshipToParent: meta.relationshipToParent, rootThreadId: parentThreadId ?? threadId },
      latestAnswerExcerpt: threadAnswerPreview(meta.latestAnswerExcerpt), sideChatOf: scopeRelated(meta.sideChatOf), forkedFrom: meta.forkedFrom && { ...meta.forkedFrom, threadId: scopeRelated(meta.forkedFrom.threadId) },
      createdAt: effectiveCreatedAt, updatedAt: effectiveUpdatedAt, archivedAt: meta.archivedAt,
      settledOverride: meta.settledOverride, settledAt: meta.settledAt, unsettledAt: meta.unsettledAt,
      snoozedUntil: meta.snoozedUntil, snoozedAt: meta.snoozedAt, lastSnoozeWakeAt: meta.lastSnoozeWakeAt,
      pinnedAt: meta.pinnedAt, pinOrderKey: meta.pinOrderKey, autoSettleDisabledAt: meta.autoSettleDisabledAt,
      lastVisitedAt: null, deletedAt: null,
    }),
    runs: [
      ...[...runs.values()].map((r, i) => {
        const refs = executionEntities.runRefsById.get(r.id);
        const held = activeStartHold !== undefined && r.id === activeStartHold.runId;
        return {
          id: nonBlank(r.id, `run-${i + 1}`),
          threadId,
          ordinal: i + 1,
          providerInstanceId: r.providerInstanceId,
          modelSelection: r.modelSelection,
          providerThreadId: activeProviderThreadId,
          userMessageId: nonBlank(r.userMessageId, r.id),
          rootNodeId: refs?.rootNodeId ?? null,
          activeAttemptId: refs?.activeAttemptId ?? null,
          status: held ? ("starting" as const) : r.status,
          ...(held
            ? {
                startHold: {
                  reason:
                    activeStartHold.reason === "restart_survivor"
                      ? ("restart_survivor" as const)
                      : ("unowned_turn" as const),
                  ...(activeStartHold.nativeTurnId !== undefined
                    ? { nativeTurnId: activeStartHold.nativeTurnId }
                    : {}),
                },
              }
            : {}),
          requestedAt: r.requestedAt,
          startedAt: r.startedAt,
          completedAt: r.completedAt,
          checkpointId: runCheckpointIds.get(r.id) ?? null,
          contextHandoffId: null,
        };
      }),
      ...pendingQueueIds.flatMap((inputId, queueIdx) => {
        const inp = inputs.get(inputId);
        if (inp === undefined) return [];
        const queuedId = nonBlank(inputId, `queued-${queueIdx + 1}`);
        return [{
          id: queuedId,
          threadId,
          ordinal: runs.size + queueIdx + 1,
          providerInstanceId: meta.providerInstanceId,
          modelSelection: meta.modelSelection,
          providerThreadId: activeProviderThreadId,
          userMessageId: queuedId,
          rootNodeId: null,
          activeAttemptId: null,
          status: "queued" as const,
          queuePosition: queueIdx + 1,
          // An admitted start (input.accepted startsRun, still in startingInputIds) waits for its run.started, also
          // after an interrupted run ends or when restored from a checkpoint, but the host admits a start only with no
          // Stop hold (log.rs InputAccepted.starts_run), so it is never shown as a held queue.
          ...(activeRunId === null && !queueTracker.startingInputIds.has(inputId) ? { queueHeld: true } : {}),
          requestedAt: inp.at,
          startedAt: null,
          completedAt: null,
          checkpointId: null,
          contextHandoffId: null,
        }];
      }),
    ],
    providerSessions,
    providerThreads,
    runtimeRequests,
    checkpointScopes,
    checkpoints,
    updatedAt: effectiveUpdatedAt,
  });

  const validatedThreadId = envelope.thread.id;
  const messages: Array<OrchestrationV2ConversationMessage> = [];
  const seenMsgIds = new Set<string>();
  const visibleTurnItems: Array<OrchestrationV2ProjectedTurnItem> = new Array(projectedItems.length);
  for (let position = 0; position < projectedItems.length; position += 1) {
    const entry = projectedItems[position]!;
    const { item } = entry;
    visibleTurnItems[position] = {
      position,
      visibility: entry.synthetic ? "synthetic" : "local",
      sourceThreadId: validatedThreadId,
      sourceItemId: item.id,
      item,
    };
    if (item.type !== "user_message" && item.type !== "assistant_message") continue;
    const msgId = seenMsgIds.has(item.messageId) ? MessageId.make(item.id) : item.messageId;
    seenMsgIds.add(msgId);
    if (item.type === "user_message") {
      messages.push({
        id: msgId,
        threadId: validatedThreadId,
        runId: item.runId,
        nodeId: null,
        role: "user",
        text: item.text,
        attachments: item.attachments,
        streaming: false,
        createdBy: item.createdBy,
        creationSource: item.creationSource,
        ...(item.senderThreadId !== undefined ? { senderThreadId: item.senderThreadId } : {}),
        createdAt: item.startedAt ?? item.updatedAt,
        updatedAt: item.updatedAt,
      });
    } else {
      messages.push({
        id: msgId,
        threadId: validatedThreadId,
        runId: item.runId,
        nodeId: null,
        role: "assistant",
        text: item.text,
        attachments: item.attachments ?? [],
        streaming: item.streaming,
        createdBy: "agent",
        creationSource: "provider",
        createdAt: item.startedAt ?? item.updatedAt,
        updatedAt: item.updatedAt,
      });
    }
  }

  const projection: OrchestrationV2ThreadProjection = {
    thread: envelope.thread,
    runs: envelope.runs,
    attempts: [...executionEntities.attempts],
    nodes: [...executionEntities.nodes],
    subagents,
    providerSessions: envelope.providerSessions,
    providerThreads: envelope.providerThreads,
    providerTurns: [...executionEntities.providerTurns],
    runtimeRequests: envelope.runtimeRequests,
    messages,
    plans: [],
    turnItems,
    checkpointScopes: envelope.checkpointScopes,
    checkpoints: envelope.checkpoints,
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems,
    updatedAt: envelope.updatedAt,
  };
  const confirmedClientRequestIds = new Set<string>();
  if (meta.followUpMode !== undefined) recordGoat2ProjectionFollowUpMode(projection, meta.followUpMode, options?.environmentId, threadId);
  for (const input of inputs.values()) {
    if (!input.cancelled && input.clientRequestId.length > 0) {
      confirmedClientRequestIds.add(input.clientRequestId);
    }
  }
  recordGoat2ProjectionClientRequestIds(projection, projection.messages, confirmedClientRequestIds, {
    environmentId: options?.environmentId,
    threadId,
  });
  if (isBotThread) botThreadProjections.add(projection);
  return projection;
}

const botThreadProjections = new WeakSet<OrchestrationV2ThreadProjection>();

/** Whether `projectGoat2Thread` read this projection's thread as a bot's (its bot id, card kind or session id). */
export function isGoat2BotThreadProjection(projection: OrchestrationV2ThreadProjection): boolean {
  return botThreadProjections.has(projection);
}
