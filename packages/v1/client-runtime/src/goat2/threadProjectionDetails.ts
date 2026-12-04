import {
  EnvironmentId,
  OrchestrationV2TurnItem,
  PREVIEW_HANDOFF_PATH,
  ProviderInstanceId,
  ThreadId,
  TurnItemId,
  type HandoffState,
  type OrchestrationV2SecretRequestStatus,
  type OrchestrationV2TurnItemStatus,
  type ThreadTokenUsageSnapshot,
} from "@goat/contracts";
import type {
  EngineRef,
  ProviderCapabilities,
  RequestOpened,
  ThreadCard,
  TurnItem,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

export interface ProjectGoat2ThreadOptions {
  readonly environmentId?: string;
  readonly providerHandoff?: boolean;
  readonly providerCapabilities?: ProviderCapabilities;
  readonly resolveProviderCapabilities?: (instanceId: string) => ProviderCapabilities | undefined;
  readonly childCards?: ReadonlyArray<ThreadCard>;
  readonly resolveProviderDriver?: (instanceId: string) => string | undefined;
}

export interface RequestProjectionRecord {
  readonly opened: RequestOpened;
  readonly createdAt: DateTime.Utc;
  readonly status: "pending" | "resolved" | "expired" | "cancelled";
  readonly resolvedAt: DateTime.Utc | null;
  readonly outcome?: string;
}

const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;

const optStr = (v: string | null | undefined): string | undefined => {
  const s = typeof v === "string" ? v.trim() : "";
  return s.length > 0 ? s : undefined;
};
const nonBlank = (v: string | null | undefined, fb: string): string => optStr(v) ?? fb;
const slug = (v: string | null | undefined, fb: string): string => {
  const s = optStr(v) ?? "";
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
  const label = optStr(item.title) ?? item.action;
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
  const code = optStr(item.reason)?.slice(0, 128) ?? "workspace_preparation";
  const failure: Record<string, unknown> = {
    class: "unknown",
    message: nonBlank(item.error, "Workspace preparation failed").slice(0, 4096),
    code,
    retryable: Boolean(item.canRetry),
    ...(typeof item.log === "string" ? { log: item.log.slice(0, 6000) } : {}),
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
    runId: optStr(req.opened.runId) ?? null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: statusForRequestCard(req),
    title: optStr(req.opened.summary) ?? null,
    startedAt: req.createdAt,
    completedAt: req.resolvedAt,
    updatedAt: req.resolvedAt ?? req.createdAt,
  };

  if (req.opened.kind === "secret") {
    const secret = req.opened.secret;
    const rawKind = secret?.kind;
    const requestKind = rawKind === "login" || rawKind === "card" ? rawKind : undefined;
    const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)({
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
    const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)({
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
  const effectiveCwd = optStr(input.cwd) ?? "/";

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
  readonly usageUpdatedAt: DateTime.Utc | null;
  readonly createdAt: DateTime.Utc;
  readonly updatedAt: DateTime.Utc;
  readonly options?: ProjectGoat2ThreadOptions | undefined;
}): {
  readonly activeProviderThreadId: string | null;
  readonly providerSessions: Array<Record<string, unknown>>;
  readonly providerThreads: Array<Record<string, unknown>>;
} {
  const hasProviderSignal =
    input.engineRef !== null ||
    Option.isSome(input.decodedUsage) ||
    input.options?.providerCapabilities !== undefined ||
    input.options?.providerHandoff === true ||
    input.runCount > 0;
  if (!hasProviderSignal) {
    return { activeProviderThreadId: null, providerSessions: [], providerThreads: [] };
  }

  const rawDriver =
    input.engineRef !== null && typeof input.engineRef.driver === "string"
      ? input.engineRef.driver
      : input.providerInstanceId;
  const driver = slug(rawDriver, slug(input.providerInstanceId, "codex"));
  const nativeId = optStr(input.engineRef?.id);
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
      cwd: optStr(input.cwd) ?? "/",
      model: optStr(input.model) ?? null,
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
      goal: null,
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
