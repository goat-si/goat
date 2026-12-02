// Seam (lane F, wp7 / Wave B-2): replaces v1 apps/web/src/state/v2ItemSupport.ts @916b5cc.
// Exposes live GOAT 2 provider-session capabilities (enabling Turn Fork on forkable non-bot, non-side-chat,
// connected threads via canForkProjectedAssistantItem) and checkpoint support for V2ItemInspector rollback.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useSyncExternalStore } from "react";
import * as DateTime from "effect/DateTime";
import {
  CheckpointRef,
  NodeId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  type EnvironmentId,
  type OrchestrationV2Checkpoint,
  type OrchestrationV2ProviderCapabilities,
  type OrchestrationV2ProviderSession,
  type ThreadId,
} from "@goat/contracts";
import type { ThreadCard } from "../../../host/wire.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import {
  EMPTY_V2_ITEM_SUPPORT,
  type V2ItemSupport,
} from "../../packages/client-runtime/src/state/itemSupport";
import {
  useTimelineIsGitRepo,
  useTimelineProjectedItems,
  useTimelineThreadId,
} from "../goat2/timeline/threadContext.ts";
import { useCheckpointRollbackStore } from "./checkpointRollback.ts";

type Goat2ItemSupport = V2ItemSupport;

const NO_SUBSCRIBE = () => () => {};
const READ_NULL_CARD = (): ThreadCard | null => null;
const READ_FALSE = (): boolean => false;
const EPOCH_UTC = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");

function makeCapabilities(
  canFork: boolean,
  canCheckpointFilesystem: boolean,
): OrchestrationV2ProviderCapabilities {
  return {
    sessions: {
      sourceRestriction: "published-ref",
      executionLocation: "local",
      followUp: { supported: true },
      supportsMultipleProviderThreadsPerSession: false,
      supportsModelSwitchInSession: true,
      supportsProviderSwitchingViaHandoff: true,
      supportsRuntimeModeSwitchInSession: true,
      pendingRequestsSurviveRestart: true,
    },
    threads: {
      canCreateEmptyThread: true,
      canReadThreadSnapshot: true,
      canRollbackThread: false,
      canForkThread: canFork,
      canForkFromTurn: canFork,
      canForkFromSubagentThread: false,
      exposesNativeThreadId: true,
    },
    turns: {
      exposesNativeTurnId: true,
      emitsTurnStarted: true,
      emitsTurnCompleted: true,
      supportsInterrupt: true,
      supportsActiveSteering: true,
      supportsSteeringByInterruptRestart: false,
      supportsQueuedMessages: true,
      terminalStatusQuality: "strong",
    },
    streaming: {
      streamsAssistantText: true,
      streamsReasoning: true,
      streamsToolOutput: true,
      streamsPlanText: true,
      emitsMessageCompleted: true,
    },
    tools: {
      exposesToolItemIds: true,
      emitsToolStarted: true,
      emitsToolCompleted: true,
      emitsToolOutput: true,
      supportsMcpTools: true,
      supportsDynamicToolCallbacks: true,
    },
    approvals: {
      supportsCommandApproval: true,
      supportsFileReadApproval: true,
      supportsFileChangeApproval: true,
      supportsApplyPatchApproval: true,
      approvalsHaveNativeRequestIds: false,
      approvalCallbacksAreLiveOnly: false,
      approvalsCanOriginateFromSubagents: true,
    },
    planning: {
      emitsPlanUpdated: true,
      emitsTodoList: true,
      emitsProposedPlan: true,
      supportsStructuredQuestions: true,
      planDeltasHaveItemIds: true,
    },
    subagents: {
      supportsSubagents: true,
      exposesSubagentThreadIds: true,
      emitsSubagentLifecycle: true,
      canWaitForSubagents: true,
      canCloseSubagents: true,
      canForkSubagentThread: false,
    },
    context: {
      acceptsSystemContext: true,
      acceptsDeveloperContext: true,
      acceptsSyntheticUserContext: true,
      canGenerateSummaries: true,
      canConsumeHandoffSummaries: true,
      supportsDeltaHandoff: false,
      supportsFullThreadHandoff: canFork,
      maxRecommendedHandoffChars: null,
    },
    checkpointing: {
      appCanCheckpointFilesystem: canCheckpointFilesystem,
      supportsNestedCheckpointScopes: false,
      providerCanRollbackConversation: false,
      providerRollbackReturnsSnapshot: false,
      providerCanReadConversationSnapshot: false,
    },
    identity: {
      nativeThreadIds: canFork ? "strong" : "none",
      nativeTurnIds: canFork ? "strong" : "none",
      nativeItemIds: "strong",
      nativeRequestIds: "weak",
    },
    runtimePolicy: { enforcement: "client-boundary" },
  };
}

const FORKABLE_GIT_CAPABILITIES = Object.freeze(makeCapabilities(true, true));
const FORKABLE_NONGIT_CAPABILITIES = Object.freeze(makeCapabilities(true, false));
const NON_FORKABLE_CAPABILITIES = Object.freeze(makeCapabilities(false, false));

function makeProviderSession(
  card: ThreadCard | null,
  canFork: boolean,
  canCheckpointFilesystem: boolean,
): OrchestrationV2ProviderSession {
  const instanceId = card?.engine.providerInstanceId || "codex";
  const driver = ProviderDriverKind.make(instanceId === "claudeAgent" ? "claudeAgent" : "codex");
  return {
    id: ProviderSessionId.make(`goat2-session:${card?.id ?? "unknown"}`),
    driver,
    providerInstanceId: ProviderInstanceId.make(instanceId),
    status: canFork ? "ready" : "stopped",
    cwd: card?.engine.cwd || "/",
    model: card?.engine.modelSelection.model ?? null,
    capabilities: canFork
      ? canCheckpointFilesystem
        ? FORKABLE_GIT_CAPABILITIES
        : FORKABLE_NONGIT_CAPABILITIES
      : NON_FORKABLE_CAPABILITIES,
    extensionStatuses: [],
    createdAt: EPOCH_UTC,
    updatedAt: EPOCH_UTC,
    lastError: null,
  };
}

/** Whether a GOAT 2 thread card supports turn fork & checkpoint rollback in the UI. */
export function isThreadCardForkable(card: ThreadCard | null, connected: boolean): boolean {
  if (!connected || card === null) return false;
  if (card.kind === "bot") return false;
  if (card.sideChatOf) return false;
  if (card.fenced !== undefined && card.fenced !== null) return false;
  return true;
}

export function useV2ItemSupport(input: {
  readonly environmentId: EnvironmentId;
  readonly sourceThreadId: ThreadId;
  readonly sourceItemId: string;
}): Goat2ItemSupport {
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const projectedItems = useTimelineProjectedItems();
  const isGitRepoOverride = useTimelineIsGitRepo();
  const threadId = input.sourceThreadId || timelineThreadId;
  const threadCheckpoints = useCheckpointRollbackStore((state) =>
    threadId ? state.checkpointsByThread[threadId] : undefined,
  );

  const card = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client && threadId ? () => client.getSnapshot().state.cards[threadId] ?? null : READ_NULL_CARD,
    READ_NULL_CARD,
  );
  const connected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );

  const projectedItem = projectedItems?.get(input.sourceItemId) ?? null;

  const canFork = client !== null && isThreadCardForkable(card, connected);
  const effectiveIsGitRepo =
    isGitRepoOverride === false ? false : (threadCheckpoints?.isGitRepo ?? false);
  const enforceHostResolution =
    client !== null || threadCheckpoints !== undefined || isGitRepoOverride !== null;

  const item = projectedItem?.item ?? null;
  let checkpoint: OrchestrationV2Checkpoint | null = null;
  if (item && item.type === "checkpoint") {
    const matchedHostTurn =
      threadCheckpoints?.turns.find((t) =>
        item.runId === null ? t.turn === 0 : t.runId === item.runId && t.turn > 0,
      ) ?? null;
    const hostRollbackReady =
      effectiveIsGitRepo &&
      (client === null || canFork) &&
      matchedHostTurn !== null &&
      matchedHostTurn.status === "ready";

    let checkpointStatus: OrchestrationV2Checkpoint["status"] | null = null;
    if (item.status === "failed") {
      checkpointStatus = "error";
    } else if (item.status === "cancelled") {
      checkpointStatus = "stale";
    } else if (item.status === "completed") {
      if (!enforceHostResolution) {
        checkpointStatus = "ready";
      } else if (hostRollbackReady) {
        checkpointStatus = "ready";
      } else if (matchedHostTurn?.status === "error") {
        checkpointStatus = "error";
      } else {
        // Non-git workspace or unresolved host checkpoint: never advertise active "Roll back".
        checkpointStatus = null;
      }
    } else {
      checkpointStatus = "missing";
    }

    if (checkpointStatus !== null) {
      checkpoint = {
        id: item.checkpointId,
        threadId: input.sourceThreadId,
        scopeId: item.scopeId,
        runId: item.runId,
        nodeId: NodeId.make(item.nodeId ?? `node:${item.id}`),
        parentCheckpointId: null,
        ordinalWithinScope: item.ordinal,
        appRunOrdinal:
          matchedHostTurn !== null
            ? matchedHostTurn.turn
            : !enforceHostResolution && item.ordinal > 0
              ? item.ordinal
              : null,
        ref: CheckpointRef.make(`checkpoint:${item.checkpointId}`),
        status: checkpointStatus,
        files: item.files,
        ...(item.filesTotal ? { filesTotal: item.filesTotal } : {}),
        capturedAt: item.completedAt ?? item.updatedAt,
      };
    }
  }

  // Without a mounted HostProvider (isolated unit tests), keep providerSession null so
  // canForkProjectedAssistantItem falls back to its portable check when onForkFromRun is supplied.
  if (client === null) {
    if (item === null && checkpoint === null) return EMPTY_V2_ITEM_SUPPORT;
    return {
      ...EMPTY_V2_ITEM_SUPPORT,
      item,
      checkpoint,
    };
  }

  const providerSession = makeProviderSession(card, canFork, canFork && effectiveIsGitRepo);

  return {
    ...EMPTY_V2_ITEM_SUPPORT,
    item,
    providerSession,
    checkpoint,
  };
}
