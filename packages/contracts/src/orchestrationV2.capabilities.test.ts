import { it, expect } from "vite-plus/test";
import * as Schema from "effect/Schema";
import {
  OrchestrationV2ProviderCapabilities,
  OrchestrationV2TurnCapabilities,
} from "./orchestrationV2.ts";

const decodeOrchestrationV2ProviderCapabilities = Schema.decodeUnknownSync(
  OrchestrationV2ProviderCapabilities,
);

const legacyCapabilities = {
  sessions: {
    supportsMultipleProviderThreadsPerSession: false,
    supportsModelSwitchInSession: false,
    supportsProviderSwitchingViaHandoff: true,
    supportsRuntimeModeSwitchInSession: false,
    pendingRequestsSurviveRestart: false,
  },
  threads: {
    canCreateEmptyThread: true,
    canReadThreadSnapshot: false,
    canRollbackThread: true,
    canForkThread: false,
    canForkFromTurn: false,
    canForkFromSubagentThread: false,
    exposesNativeThreadId: true,
  },
  turns: {
    exposesNativeTurnId: false,
    emitsTurnStarted: true,
    emitsTurnCompleted: true,
    supportsInterrupt: true,
    supportsActiveSteering: false,
    supportsSteeringByInterruptRestart: true,
    supportsQueuedMessages: true,
    terminalStatusQuality: "strong",
  },
  streaming: {
    streamsAssistantText: true,
    streamsReasoning: true,
    streamsToolOutput: true,
    streamsPlanText: false,
    emitsMessageCompleted: true,
  },
  tools: {
    exposesToolItemIds: true,
    emitsToolStarted: true,
    emitsToolCompleted: true,
    emitsToolOutput: true,
    supportsMcpTools: false,
    supportsDynamicToolCallbacks: false,
  },
  approvals: {
    supportsCommandApproval: true,
    supportsFileReadApproval: true,
    supportsFileChangeApproval: true,
    supportsApplyPatchApproval: false,
    approvalsHaveNativeRequestIds: false,
    approvalCallbacksAreLiveOnly: true,
    approvalsCanOriginateFromSubagents: false,
  },
  planning: {
    emitsPlanUpdated: true,
    emitsTodoList: true,
    emitsProposedPlan: false,
    supportsStructuredQuestions: true,
    planDeltasHaveItemIds: false,
  },
  subagents: {
    supportsSubagents: false,
    exposesSubagentThreadIds: false,
    emitsSubagentLifecycle: false,
    canWaitForSubagents: false,
    canCloseSubagents: false,
    canForkSubagentThread: false,
  },
  context: {
    acceptsSystemContext: false,
    acceptsDeveloperContext: false,
    acceptsSyntheticUserContext: true,
    canGenerateSummaries: true,
    canConsumeHandoffSummaries: true,
    supportsDeltaHandoff: true,
    supportsFullThreadHandoff: true,
    maxRecommendedHandoffChars: null,
  },
  checkpointing: {
    appCanCheckpointFilesystem: true,
    supportsNestedCheckpointScopes: true,
    providerCanRollbackConversation: true,
    providerRollbackReturnsSnapshot: true,
    providerCanReadConversationSnapshot: false,
  },
  identity: {
    nativeThreadIds: "strong",
    nativeTurnIds: "weak",
    nativeItemIds: "weak",
    nativeRequestIds: "weak",
  },
};

it("decodes persisted capability snapshots across older and newer peers", () => {
  const decoded = decodeOrchestrationV2ProviderCapabilities(legacyCapabilities);
  expect(decoded.runtimePolicy).toEqual({ enforcement: "client-boundary" });
  expect(decoded.turns.supportsNativeGoals).toBeUndefined();
  expect(() =>
    decodeOrchestrationV2ProviderCapabilities({
      ...legacyCapabilities,
      turns: { ...legacyCapabilities.turns, supportsNativeGoals: "yes" },
    }),
  ).toThrow();

  const {
    supportsNativeGoals: _goals,
    activeSteeringDuringCompaction: _steer,
    ...olderTurnFields
  } = OrchestrationV2TurnCapabilities.fields;
  const sessionFields = { ...OrchestrationV2ProviderCapabilities.fields.sessions.fields };
  Reflect.deleteProperty(sessionFields, "ownsProcess");
  const decodeOlderPeer = Schema.decodeUnknownSync(
    Schema.Struct({
      ...OrchestrationV2ProviderCapabilities.fields,
      sessions: Schema.Struct(sessionFields),
      turns: Schema.Struct(olderTurnFields),
    }),
  );

  const snapshot = JSON.parse(
    JSON.stringify({
      ...legacyCapabilities,
      sessions: { ...legacyCapabilities.sessions, ownsProcess: true },
      turns: {
        ...legacyCapabilities.turns,
        supportsNativeGoals: true,
        activeSteeringDuringCompaction: true,
      },
    }),
  );
  const older = decodeOlderPeer(snapshot);
  expect(older.turns).toEqual(legacyCapabilities.turns);
  expect(older.sessions).toEqual(decoded.sessions);
  expect(decodeOrchestrationV2ProviderCapabilities(snapshot).turns.supportsNativeGoals).toBe(true);
});
