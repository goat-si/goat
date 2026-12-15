import { workspacePreparationLog } from "../state/turnItemPresentation.ts";
import {
  EnvironmentId,
  NodeId,
  OrchestrationV2ExecutionNode,
  OrchestrationV2ProviderTurn,
  OrchestrationV2RunAttempt,
  OrchestrationV2TurnItem,
  OrchestrationV2ProviderGoal,
  PREVIEW_HANDOFF_PATH,
  ProviderInstanceId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  ThreadId,
  TurnItemId,
  type HandoffState,
  type OrchestrationV2RunStatus,
  type OrchestrationV2SecretRequestStatus,
  type OrchestrationV2Subagent,
  type OrchestrationV2TurnItemStatus,
  type ThreadTokenUsageSnapshot,
} from "@goat2/contracts";
import { trimNonEmpty } from "@goat2/client";
import type {
  EngineRef,
  NativeAgentSummary,
  ProviderCapabilities,
  RequestOpened,
  ThreadCard,
  TurnItem,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { extractCardGoal } from "./shellProjection.ts";

export interface ProjectGoat2ThreadOptions {
  readonly environmentId?: string;
  readonly providerHandoff?: boolean;
  readonly providerCapabilities?: ProviderCapabilities;
  readonly resolveProviderCapabilities?: (instanceId: string) => ProviderCapabilities | undefined;
  readonly childCards?: ReadonlyArray<ThreadCard>;
  readonly liveCard?: ThreadCard | null;
  readonly resolveProviderDriver?: (instanceId: string) => string | undefined;
  readonly threadCard?: ThreadCard | null;
}

export interface RequestProjectionRecord {
  readonly opened: RequestOpened;
  readonly createdAt: DateTime.Utc;
  readonly status: "pending" | "resolved" | "expired" | "cancelled";
  readonly resolvedAt: DateTime.Utc | null;
  readonly outcome?: string;
}

const decodeProviderGoal = Schema.decodeUnknownOption(OrchestrationV2ProviderGoal);
const decodeTurnItemUnionSync = Schema.decodeUnknownSync(OrchestrationV2TurnItem);
const decodeTurnItemUnionOption = Schema.decodeUnknownOption(OrchestrationV2TurnItem);

const turnItemSyncDecodersByType = new Map<string, (input: unknown) => OrchestrationV2TurnItem>();
const turnItemOptionDecodersByType = new Map<
  string,
  (input: unknown) => Option.Option<OrchestrationV2TurnItem>
>();
for (const member of OrchestrationV2TurnItem.members) {
  const typeField = (member as { readonly fields?: { readonly type?: { readonly literal?: unknown } } })
    .fields?.type;
  if (typeof typeField?.literal === "string") {
    const schema = member as unknown as Schema.Codec<OrchestrationV2TurnItem, unknown, never, never>;
    turnItemSyncDecodersByType.set(typeField.literal, Schema.decodeUnknownSync(schema));
    turnItemOptionDecodersByType.set(typeField.literal, Schema.decodeUnknownOption(schema));
  }
}

function turnItemTag(input: unknown): string | undefined {
  if (typeof input !== "object" || input === null || !("type" in input)) return undefined;
  const tag = (input as { readonly type?: unknown }).type;
  return typeof tag === "string" ? tag : undefined;
}

export function decodeTurnItemSync(input: unknown): OrchestrationV2TurnItem {
  const tag = turnItemTag(input);
  const decoder = tag !== undefined ? turnItemSyncDecodersByType.get(tag) : undefined;
  return (decoder ?? decodeTurnItemUnionSync)(input);
}

export function decodeTurnItemOption(input: unknown): Option.Option<OrchestrationV2TurnItem> {
  const tag = turnItemTag(input);
  const decoder = tag !== undefined ? turnItemOptionDecodersByType.get(tag) : undefined;
  return (decoder ?? decodeTurnItemUnionOption)(input);
}

const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;

const nonBlank = (v: string | null | undefined, fb: string): string => trimNonEmpty(v) ?? fb;
const slug = (v: string | null | undefined, fb: string): string => {
  const s = trimNonEmpty(v) ?? "";
  return s.length > 0 && s.length <= 64 && SLUG_RE.test(s) ? s : fb;
};
const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try {
    return DateTime.makeUnsafe(v);
  } catch {
    return null;
  }
};

export function projectScreenCellItem(
  item: Extract<TurnItem, { type: "screen_cell" }>,
  base: Record<string, unknown>,
): Record<string, unknown> {
  const label = trimNonEmpty(item.title) ?? item.action;
  const duration = Number.isFinite(item.durationMs) ? `${item.durationMs}ms` : "";
  const summary = [label, item.cellStatus, duration].filter((part) => part.length > 0).join(" · ");
  const input: Record<string, unknown> = {
    action: item.action,
    ...(item.engine !== undefined ? { engine: item.engine } : {}),
  };
  const output: Record<string, unknown> = {
    cellStatus: item.cellStatus,
    durationMs: item.durationMs,
    images: item.images,
  };
  return {
    ...base,
    type: "dynamic_tool",
    toolName: "screen_run",
    toolSummary: summary.slice(0, 256),
    input,
    output,
  };
}

export function projectWorkspacePreparationItem(
  item: Extract<TurnItem, { type: "workspace_preparation" }>,
  base: Record<string, unknown>,
): Record<string, unknown> {
  const log = workspacePreparationLog(item.log);
  const code = trimNonEmpty(item.reason)?.slice(0, 128) ?? "workspace_preparation";
  const failure: Record<string, unknown> = {
    class: "unknown",
    message: nonBlank(item.error, "Workspace preparation failed").slice(0, 4096),
    code,
    retryable: Boolean(item.canRetry),
    ...(log ? { log } : {}),
    ...(item.setupScriptApproval !== undefined
      ? { setupScriptApproval: item.setupScriptApproval }
      : {}),
  };
  return {
    ...base,
    title: base.title ?? "Workspace preparation failed",
    type: "error",
    failure,
  };
}

function mapSecretStatus(req: RequestProjectionRecord): OrchestrationV2SecretRequestStatus {
  if (req.status === "pending") return "pending";
  if (req.outcome === "saved" || req.outcome === "accept") return "saved";
  if (req.outcome === "decline") return "declined";
  return "cancelled";
}

function mapHandoffState(req: RequestProjectionRecord): HandoffState {
  if (req.status === "pending") return "pending";
  if (req.status === "expired") return "expired";
  if (req.outcome === "accept" || req.outcome === "saved" || req.outcome === "answered") {
    return "completed";
  }
  if (req.outcome === "decline") return "declined";
  return "cancelled";
}

function statusForRequestCard(req: RequestProjectionRecord): OrchestrationV2TurnItemStatus {
  if (req.status === "pending") return "waiting";
  if (req.status === "resolved") return "completed";
  return "cancelled";
}

export function buildSpecialRequestCard(input: {
  readonly req: RequestProjectionRecord;
  readonly threadId: string;
  readonly providerInstanceId: string;
  readonly environmentId: string;
  readonly cardId: string;
  readonly ordinal: number;
}): OrchestrationV2TurnItem | null {
  const { req, threadId, providerInstanceId, environmentId, cardId, ordinal } = input;
  const base = {
    id: cardId,
    threadId,
    runId: trimNonEmpty(req.opened.runId) ?? null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: statusForRequestCard(req),
    title: trimNonEmpty(req.opened.summary) ?? null,
    startedAt: req.createdAt,
    completedAt: req.resolvedAt,
    updatedAt: req.resolvedAt ?? req.createdAt,
  };

  if (req.opened.kind === "secret") {
    const secret = req.opened.secret;
    const rawKind = secret?.kind;
    const requestKind = rawKind === "login" || rawKind === "card" ? rawKind : undefined;
    const decoded = decodeTurnItemOption({
      ...base,
      type: "secret_request",
      label: nonBlank(secret?.label ?? req.opened.summary, "Secret"),
      reason: secret?.reason ?? req.opened.context ?? "",
      ...(secret?.placeholder !== undefined ? { placeholder: secret.placeholder } : {}),
      ...(secret?.delivery === "file" ? { delivery: "file" as const } : {}),
      secretStatus: mapSecretStatus(req),
      ...(secret?.siteOrigin !== undefined ? { siteOrigin: secret.siteOrigin } : {}),
      ...(requestKind !== undefined ? { requestKind } : {}),
    });
    return Option.isSome(decoded) ? decoded.value : null;
  }

  if (req.opened.kind === "handoff") {
    const handoff = req.opened.handoff;
    const handoffId = nonBlank(req.opened.requestId, cardId);
    const desktopPurpose =
      handoff?.target.kind === "desktop"
        ? nonBlank(handoff.location ?? req.opened.context ?? handoff.title, "Finish a step on this computer")
        : undefined;
    const decoded = decodeTurnItemOption({
      ...base,
      type: "human_handoff",
      handoff: {
        handoffId: TurnItemId.make(handoffId),
        kind: "approval" as const,
        title: nonBlank(handoff?.title ?? req.opened.summary, "Finish a step"),
        reason: req.opened.context ?? handoff?.location ?? "",
        requestedBy: {
          threadId: ThreadId.make(threadId),
          providerInstanceId: ProviderInstanceId.make(slug(providerInstanceId, "codex")),
          path: PREVIEW_HANDOFF_PATH,
        },
        target: {
          environmentId: EnvironmentId.make(nonBlank(environmentId, "goat2")),
          path: PREVIEW_HANDOFF_PATH,
        },
        dedupeKey: handoffId,
        state: mapHandoffState(req),
        expiresAt: parseDate(req.opened.expiresAt),
        createdAt: req.createdAt,
        ...(req.resolvedAt !== null ? { resolvedAt: req.resolvedAt } : {}),
        actor: { type: "agent" as const, threadId: ThreadId.make(threadId) },
        ...(desktopPurpose !== undefined
          ? { computerUseForeground: { purpose: desktopPurpose, target: "desktop" as const } }
          : {}),
      },
    });
    return Option.isSome(decoded) ? decoded.value : null;
  }

  return null;
}

export function projectCheckpoints(input: {
  readonly threadId: string;
  readonly cwd: string;
  readonly items: ReadonlyArray<OrchestrationV2TurnItem>;
  readonly runOrdinals: ReadonlyMap<string, number>;
}): {
  readonly checkpointScopes: Array<Record<string, unknown>>;
  readonly checkpoints: Array<Record<string, unknown>>;
  readonly runCheckpointIds: Map<string, string>;
} {
  const scopeMap = new Map<string, Record<string, unknown>>();
  const scopeCount = new Map<string, number>();
  const lastCheckpointInScope = new Map<string, string>();
  const checkpoints: Array<Record<string, unknown>> = [];
  const runCheckpointIds = new Map<string, string>();
  const effectiveCwd = trimNonEmpty(input.cwd) ?? "/";

  for (const item of input.items) {
    if (item.type !== "checkpoint") continue;
    const scopeId = item.scopeId;
    if (!scopeMap.has(scopeId)) {
      scopeMap.set(scopeId, {
        id: scopeId,
        threadId: input.threadId,
        runId: item.runId,
        nodeId: item.runId ?? scopeId,
        parentScopeId: null,
        providerThreadId: item.providerThreadId,
        kind: "root_run",
        ordinalWithinParent: scopeMap.size,
        advancesAppRunCount: true,
        cwd: effectiveCwd,
        createdAt: item.startedAt ?? item.updatedAt,
      });
    }
    const ordinalWithinScope = scopeCount.get(scopeId) ?? 0;
    scopeCount.set(scopeId, ordinalWithinScope + 1);
    const parentCheckpointId = lastCheckpointInScope.get(scopeId) ?? null;
    lastCheckpointInScope.set(scopeId, item.checkpointId);
    const appRunOrdinal = item.runId !== null ? (input.runOrdinals.get(item.runId) ?? null) : null;
    checkpoints.push({
      id: item.checkpointId,
      threadId: input.threadId,
      scopeId,
      runId: item.runId,
      nodeId: item.id,
      parentCheckpointId,
      ordinalWithinScope,
      appRunOrdinal,
      ref: item.checkpointId,
      status: item.status === "failed" ? "error" : "ready",
      files: item.files,
      ...(item.filesTotal !== undefined ? { filesTotal: item.filesTotal } : {}),
      capturedAt: item.completedAt ?? item.updatedAt,
    });
    if (item.runId !== null) {
      runCheckpointIds.set(item.runId, item.checkpointId);
    }
  }

  return {
    checkpointScopes: [...scopeMap.values()],
    checkpoints,
    runCheckpointIds,
  };
}

function buildProviderCapabilities(
  caps: Partial<ProviderCapabilities> | undefined,
  providerHandoff: boolean,
): Record<string, unknown> {
  const supportsSwitch =
    providerHandoff && (caps?.sessions?.supportsProviderSwitchingViaHandoff ?? true);
  return {
    sessions: {
      supportsMultipleProviderThreadsPerSession:
        caps?.sessions?.supportsMultipleProviderThreadsPerSession ?? false,
      supportsModelSwitchInSession: caps?.sessions?.supportsModelSwitchInSession ?? true,
      supportsProviderSwitchingViaHandoff: supportsSwitch,
      supportsRuntimeModeSwitchInSession: caps?.sessions?.supportsRuntimeModeSwitchInSession ?? true,
      pendingRequestsSurviveRestart: caps?.sessions?.pendingRequestsSurviveRestart ?? true,
    },
    threads: {
      canCreateEmptyThread: caps?.threads?.canCreateEmptyThread ?? true,
      canReadThreadSnapshot: caps?.threads?.canReadThreadSnapshot ?? true,
      canRollbackThread: caps?.threads?.canRollbackThread ?? true,
      canForkThread: caps?.threads?.canForkThread ?? true,
      canForkFromTurn: caps?.threads?.canForkFromTurn ?? true,
      canForkFromSubagentThread: caps?.threads?.canForkFromSubagentThread ?? false,
      exposesNativeThreadId: caps?.threads?.exposesNativeThreadId ?? true,
    },
    turns: {
      ...(caps?.turns?.supportsNativeGoals !== undefined ? { supportsNativeGoals: caps.turns.supportsNativeGoals } : {}),
      exposesNativeTurnId: caps?.turns?.exposesNativeTurnId ?? false,
      emitsTurnStarted: caps?.turns?.emitsTurnStarted ?? true,
      emitsTurnCompleted: caps?.turns?.emitsTurnCompleted ?? true,
      supportsInterrupt: caps?.turns?.supportsInterrupt ?? true,
      supportsActiveSteering: caps?.turns?.supportsActiveSteering ?? true,
      supportsSteeringByInterruptRestart: caps?.turns?.supportsSteeringByInterruptRestart ?? false,
      supportsQueuedMessages: caps?.turns?.supportsQueuedMessages ?? true,
      terminalStatusQuality: caps?.turns?.terminalStatusQuality ?? "strong",
    },
    streaming: {
      streamsAssistantText: caps?.streaming?.streamsAssistantText ?? true,
      streamsReasoning: caps?.streaming?.streamsReasoning ?? true,
      streamsToolOutput: caps?.streaming?.streamsToolOutput ?? true,
      streamsPlanText: caps?.streaming?.streamsPlanText ?? true,
      emitsMessageCompleted: caps?.streaming?.emitsMessageCompleted ?? true,
    },
    tools: {
      exposesToolItemIds: caps?.tools?.exposesToolItemIds ?? true,
      emitsToolStarted: caps?.tools?.emitsToolStarted ?? true,
      emitsToolCompleted: caps?.tools?.emitsToolCompleted ?? true,
      emitsToolOutput: caps?.tools?.emitsToolOutput ?? true,
      supportsMcpTools: caps?.tools?.supportsMcpTools ?? true,
      supportsDynamicToolCallbacks: caps?.tools?.supportsDynamicToolCallbacks ?? true,
    },
    approvals: {
      supportsCommandApproval: caps?.approvals?.supportsCommandApproval ?? true,
      supportsFileReadApproval: caps?.approvals?.supportsFileReadApproval ?? true,
      supportsFileChangeApproval: caps?.approvals?.supportsFileChangeApproval ?? true,
      supportsApplyPatchApproval: caps?.approvals?.supportsApplyPatchApproval ?? true,
      approvalsHaveNativeRequestIds: caps?.approvals?.approvalsHaveNativeRequestIds ?? true,
      approvalCallbacksAreLiveOnly: caps?.approvals?.approvalCallbacksAreLiveOnly ?? false,
      approvalsCanOriginateFromSubagents:
        caps?.approvals?.approvalsCanOriginateFromSubagents ?? true,
    },
    planning: {
      emitsPlanUpdated: caps?.planning?.emitsPlanUpdated ?? true,
      emitsTodoList: caps?.planning?.emitsTodoList ?? true,
      emitsProposedPlan: caps?.planning?.emitsProposedPlan ?? true,
      supportsStructuredQuestions: caps?.planning?.supportsStructuredQuestions ?? true,
      planDeltasHaveItemIds: caps?.planning?.planDeltasHaveItemIds ?? true,
    },
    subagents: {
      supportsSubagents: caps?.subagents?.supportsSubagents ?? true,
      exposesSubagentThreadIds: caps?.subagents?.exposesSubagentThreadIds ?? true,
      emitsSubagentLifecycle: caps?.subagents?.emitsSubagentLifecycle ?? true,
      canWaitForSubagents: caps?.subagents?.canWaitForSubagents ?? true,
      canCloseSubagents: caps?.subagents?.canCloseSubagents ?? true,
      canForkSubagentThread: caps?.subagents?.canForkSubagentThread ?? false,
    },
    context: {
      acceptsSystemContext: caps?.context?.acceptsSystemContext ?? true,
      acceptsDeveloperContext: caps?.context?.acceptsDeveloperContext ?? true,
      acceptsSyntheticUserContext: caps?.context?.acceptsSyntheticUserContext ?? true,
      canGenerateSummaries: caps?.context?.canGenerateSummaries ?? true,
      canConsumeHandoffSummaries: caps?.context?.canConsumeHandoffSummaries ?? true,
      supportsDeltaHandoff: caps?.context?.supportsDeltaHandoff ?? false,
      supportsFullThreadHandoff: caps?.context?.supportsFullThreadHandoff ?? true,
      maxRecommendedHandoffChars: caps?.context?.maxRecommendedHandoffChars ?? null,
    },
    checkpointing: {
      appCanCheckpointFilesystem: caps?.checkpointing?.appCanCheckpointFilesystem ?? true,
      supportsNestedCheckpointScopes: caps?.checkpointing?.supportsNestedCheckpointScopes ?? false,
      providerCanRollbackConversation: caps?.checkpointing?.providerCanRollbackConversation ?? true,
      providerRollbackReturnsSnapshot: caps?.checkpointing?.providerRollbackReturnsSnapshot ?? false,
      providerCanReadConversationSnapshot:
        caps?.checkpointing?.providerCanReadConversationSnapshot ?? false,
    },
    identity: {
      nativeThreadIds: caps?.identity?.nativeThreadIds ?? "strong",
      nativeTurnIds: caps?.identity?.nativeTurnIds ?? "weak",
      nativeItemIds: caps?.identity?.nativeItemIds ?? "strong",
      nativeRequestIds: caps?.identity?.nativeRequestIds ?? "strong",
    },
    runtimePolicy: {
      enforcement: caps?.runtimePolicy?.enforcement ?? "native",
    },
  };
}

export function projectProviderSessionsAndThreads(input: {
  readonly threadId: string;
  readonly cwd: string;
  readonly providerInstanceId: string;
  readonly model: string;
  readonly engineRef: EngineRef | null;
  readonly activeRunId: string | null;
  readonly runCount: number;
  readonly decodedUsage: Option.Option<ThreadTokenUsageSnapshot>;
  readonly goal: ThreadCard["goal"] | null;
  readonly usageUpdatedAt: DateTime.Utc | null;
  readonly createdAt: DateTime.Utc;
  readonly updatedAt: DateTime.Utc;
  readonly options?: ProjectGoat2ThreadOptions | undefined;
}): {
  readonly activeProviderThreadId: string | null;
  readonly providerSessions: Array<Record<string, unknown>>;
  readonly providerThreads: Array<Record<string, unknown>>;
} {
  // The card folds the whole log, so it is the authority when the caller has it; without a card
  // the goal replayed from this page of the log is used (goal.updated, cleared on a switch).
  const logGoal = decodeProviderGoal(input.goal);
  const goal =
    input.options?.threadCard != null
      ? extractCardGoal(input.options.threadCard)
      : Option.isSome(logGoal)
        ? logGoal.value
        : null;
  const hasProviderSignal =
    input.engineRef !== null ||
    Option.isSome(input.decodedUsage) ||
    input.options?.providerCapabilities !== undefined ||
    input.options?.providerHandoff === true ||
    input.runCount > 0 ||
    goal !== null;
  if (!hasProviderSignal) {
    return { activeProviderThreadId: null, providerSessions: [], providerThreads: [] };
  }

  const rawDriver =
    input.engineRef !== null && typeof input.engineRef.driver === "string"
      ? input.engineRef.driver
      : input.providerInstanceId;
  const driver = slug(rawDriver, slug(input.providerInstanceId, "codex"));
  const nativeId = trimNonEmpty(input.engineRef?.id);
  const providerThreadId = nativeId ?? `${input.threadId}:provider`;
  const providerSessionId = `${input.threadId}:session:${input.providerInstanceId}`;
  const providerCapabilities =
    input.options?.providerCapabilities ??
    input.options?.resolveProviderCapabilities?.(input.providerInstanceId);
  const providerHandoff = input.options?.providerHandoff === true;
  const nativeThreadRef =
    nativeId !== undefined ? { driver, nativeId, strength: "strong" as const } : null;

  const providerSessions: Array<Record<string, unknown>> = [
    {
      id: providerSessionId,
      driver,
      providerInstanceId: input.providerInstanceId,
      status: input.activeRunId !== null ? "running" : "ready",
      cwd: trimNonEmpty(input.cwd) ?? "/",
      model: trimNonEmpty(input.model) ?? null,
      capabilities: buildProviderCapabilities(providerCapabilities, providerHandoff),
      extensionStatuses: [],
      createdAt: input.createdAt,
      updatedAt: input.updatedAt,
      lastError: null,
    },
  ];

  const providerThreads: Array<Record<string, unknown>> = [
    {
      id: providerThreadId,
      driver,
      providerInstanceId: input.providerInstanceId,
      providerSessionId,
      appThreadId: input.threadId,
      ownerNodeId: null,
      nativeThreadRef,
      nativeConversationHeadRef: null,
      status: input.activeRunId !== null ? "active" : "idle",
      firstRunOrdinal: input.runCount > 0 ? 1 : null,
      lastRunOrdinal: input.runCount > 0 ? input.runCount : null,
      handoffIds: [],
      forkedFrom: null,
      pendingBackgroundTasks: [],
      contextUsage: Option.isSome(input.decodedUsage) ? input.decodedUsage.value : null,
      nativeMetadata: null,
      goal,
      createdAt: input.createdAt,
      updatedAt: input.usageUpdatedAt ?? input.updatedAt,
    },
  ];

  return {
    activeProviderThreadId: providerThreadId,
    providerSessions,
    providerThreads,
  };
}

export interface ExecutionRunInput {
  readonly id: string;
  readonly userMessageId: string;
  readonly providerInstanceId: string;
  readonly status: OrchestrationV2RunStatus;
  readonly requestedAt: DateTime.Utc;
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
}

const mapRunStatusToTurnStatus = (
  status: OrchestrationV2RunStatus,
): OrchestrationV2ProviderTurn["status"] => {
  switch (status) {
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "interrupted";
    default:
      return "running";
  }
};

const mapRunStatusToNodeStatus = (
  status: OrchestrationV2RunStatus,
): OrchestrationV2ExecutionNode["status"] => {
  switch (status) {
    case "queued":
    case "preparing":
    case "starting":
      return "pending";
    case "waiting":
      return "waiting";
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "interrupted";
    default:
      return "running";
  }
};

const mapRunStatusToAttemptStatus = (
  status: OrchestrationV2RunStatus,
): OrchestrationV2RunAttempt["status"] => {
  switch (status) {
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "interrupted";
    case "queued":
    case "preparing":
    case "starting":
      return "pending";
    default:
      return "running";
  }
};

const decodeNode = Schema.decodeUnknownOption(OrchestrationV2ExecutionNode);
const decodeProviderTurn = Schema.decodeUnknownOption(OrchestrationV2ProviderTurn);
const decodeRunAttempt = Schema.decodeUnknownOption(OrchestrationV2RunAttempt);

export function projectExecutionEntities(input: {
  readonly threadId: string;
  readonly runs: ReadonlyArray<ExecutionRunInput>;
  readonly activeRunId: string | null;
  readonly activeProviderThreadId: string | null;
  readonly turnItems: ReadonlyArray<OrchestrationV2TurnItem>;
  readonly streaming: Readonly<Record<string, string>>;
  readonly toolOutput: Readonly<Record<string, { readonly finishedRunId?: string | undefined }>>;
  readonly nativeAgents?: ReadonlyArray<NativeAgentSummary> | undefined;
  readonly subagents: ReadonlyArray<OrchestrationV2Subagent>;
  readonly fenced: boolean;
  readonly effectiveUpdatedAt: DateTime.Utc;
}): {
  readonly runRefsById: ReadonlyMap<string, { readonly rootNodeId: typeof NodeId.Type; readonly activeAttemptId: typeof RunAttemptId.Type | null }>;
  readonly attempts: ReadonlyArray<OrchestrationV2RunAttempt>;
  readonly nodes: ReadonlyArray<OrchestrationV2ExecutionNode>;
  readonly providerTurns: ReadonlyArray<OrchestrationV2ProviderTurn>;
} {
  const threadId = ThreadId.make(nonBlank(input.threadId, "thread"));
  const activeStreaming =
    !input.fenced &&
    (Object.keys(input.streaming).length > 0 ||
      Object.values(input.toolOutput).some((out) => out.finishedRunId === undefined));

  const providerItemRuns = new Set<string>();
  for (const item of input.turnItems) {
    if (
      item.runId !== null &&
      item.type !== "user_message" &&
      item.type !== "run_interrupt_result"
    ) {
      providerItemRuns.add(item.runId);
    }
  }
  const nativeAgentRuns = new Set<string>();
  for (const agent of input.nativeAgents ?? []) {
    if (agent.runId) nativeAgentRuns.add(agent.runId);
  }

  const runRefsById = new Map<string, { readonly rootNodeId: typeof NodeId.Type; readonly activeAttemptId: typeof RunAttemptId.Type | null }>();
  const turnIdByRunId = new Map<string, typeof ProviderTurnId.Type>();
  const attempts: Array<OrchestrationV2RunAttempt> = [];
  const nodes: Array<OrchestrationV2ExecutionNode> = [];
  const providerTurns: Array<OrchestrationV2ProviderTurn> = [];

  for (let i = 0; i < input.runs.length; i += 1) {
    const r = input.runs[i]!;
    const runIdStr = nonBlank(r.id, `run-${i + 1}`);
    const runId = RunId.make(runIdStr);
    const rootNodeId = NodeId.make(`root:${runIdStr}`);
    const attemptId =
      input.activeProviderThreadId !== null ? RunAttemptId.make(`attempt:${runIdStr}`) : null;
    runRefsById.set(r.id, { rootNodeId, activeAttemptId: attemptId });

    const isStreamingForRun = !input.fenced && input.activeRunId === r.id && activeStreaming;
    const hasActivity =
      isStreamingForRun ||
      providerItemRuns.has(r.id) ||
      nativeAgentRuns.has(r.id) ||
      r.status === "completed" ||
      r.status === "failed" ||
      (r.status === "interrupted" && (r.startedAt !== null || r.completedAt !== null));

    let turnId: typeof ProviderTurnId.Type | null = null;
    if (input.activeProviderThreadId !== null && attemptId !== null && hasActivity) {
      const candidateTurnId = ProviderTurnId.make(`turn:${runIdStr}`);
      const turnStatus = input.fenced
        ? "interrupted"
        : mapRunStatusToTurnStatus(r.status);
      const completedAt =
        turnStatus === "completed" || turnStatus === "failed" || turnStatus === "interrupted"
          ? (r.completedAt ?? input.effectiveUpdatedAt)
          : null;
      const decodedTurn = decodeProviderTurn({
        id: candidateTurnId,
        providerThreadId: ProviderThreadId.make(input.activeProviderThreadId),
        nodeId: rootNodeId,
        runAttemptId: attemptId,
        nativeTurnRef: null,
        ordinal: 1,
        status: turnStatus,
        startedAt: r.startedAt ?? r.requestedAt,
        completedAt,
      });
      if (Option.isSome(decodedTurn)) {
        providerTurns.push(decodedTurn.value);
        turnId = candidateTurnId;
        turnIdByRunId.set(r.id, candidateTurnId);
      }
    }

    if (input.activeProviderThreadId !== null && attemptId !== null) {
      const decodedAttempt = decodeRunAttempt({
        id: attemptId,
        runId,
        attemptOrdinal: 1,
        rootNodeId,
        providerInstanceId: ProviderInstanceId.make(nonBlank(r.providerInstanceId, "codex")),
        providerThreadId: ProviderThreadId.make(input.activeProviderThreadId),
        providerTurnId: turnId,
        reason: "initial",
        status: mapRunStatusToAttemptStatus(r.status),
        startedAt: r.startedAt,
        completedAt: r.completedAt,
      });
      if (Option.isSome(decodedAttempt)) attempts.push(decodedAttempt.value);
    }

    const decodedRootNode = decodeNode({
      id: rootNodeId,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId,
      kind: "root_turn",
      status: mapRunStatusToNodeStatus(r.status),
      countsForRun: true,
      providerThreadId: input.activeProviderThreadId,
      providerTurnId: turnId,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: r.startedAt,
      completedAt: r.completedAt,
    });
    if (Option.isSome(decodedRootNode)) nodes.push(decodedRootNode.value);
  }

  for (const sub of input.subagents) {
    if (sub.origin !== "provider_native") continue;
    const subNodeId = NodeId.make(nonBlank(sub.id, "subagent-node"));
    const rootNodeId = NodeId.make(
      sub.runId !== null ? `root:${sub.runId}` : nonBlank(sub.parentNodeId, sub.id),
    );
    const parentNodeId =
      sub.parentNodeId !== null
        ? NodeId.make(sub.parentNodeId)
        : sub.runId !== null
          ? rootNodeId
          : null;
    const decodedSubNode = decodeNode({
      id: subNodeId,
      threadId,
      runId: sub.runId,
      parentNodeId,
      rootNodeId,
      kind: "subagent",
      status: sub.status,
      countsForRun: false,
      providerThreadId: sub.providerThreadId ?? input.activeProviderThreadId,
      providerTurnId: sub.runId !== null ? (turnIdByRunId.get(sub.runId) ?? null) : null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: sub.startedAt,
      completedAt: sub.completedAt,
    });
    if (Option.isSome(decodedSubNode)) nodes.push(decodedSubNode.value);
  }

  return { runRefsById, attempts, nodes, providerTurns };
}
