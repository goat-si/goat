package si.goat.mobile.core

import si.goat.mobile.features.agentawareness.BackgroundTask
import si.goat.mobile.features.agentawareness.ChildThreadInputNotice
import si.goat.mobile.features.agentawareness.ConnectionPhase
import si.goat.mobile.features.agentawareness.MentionQuery
import si.goat.mobile.features.agentawareness.ProviderGoalSnapshot
import si.goat.mobile.features.agentawareness.PullRequestCandidate
import si.goat.mobile.features.agentawareness.RunStartHold
import si.goat.mobile.features.agentawareness.RunStopState
import si.goat.mobile.features.agentawareness.StopHeldTurnOutcome
import si.goat.mobile.features.agentawareness.SubagentEntry
import si.goat.mobile.features.agentawareness.TriggerCandidate
import si.goat.mobile.features.agentawareness.TurnRun

/**
 * Structured outcome of `orchestrationEnvironment.forceStopThread`.
 * RN truth: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638.
 */
enum class ForceStopOutcome {
    STOPPED,
    RELEASING,
    SHARED,
}

/**
 * Result of force-stopping an unresponsive run.
 * RN truth: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:624-638.
 */
data class ForceStopResult(
    val outcome: ForceStopOutcome,
    val sharedWithThreadIds: List<String> = emptyList(),
) {
    val sharedCount: Int get() = sharedWithThreadIds.size
}

/**
 * Subagent roster, pending background tasks, stop policy inputs, and queued turn count for a thread.
 * RN truth: packages/client-runtime/src/state/threadSubagents.ts:39-117,
 * packages/client-runtime/src/state/threadExecution.ts (presentPendingBackgroundWork),
 * apps/mobile/src/features/threads/floating-working-control.tsx:214-294.
 */
data class ThreadAgentAwarenessSnapshot(
    val threadId: String,
    val runs: List<TurnRun> = emptyList(),
    val subagents: List<SubagentEntry> = emptyList(),
    val backgroundTasks: List<BackgroundTask> = emptyList(),
    val runStop: RunStopState? = null,
    val parentBusy: Boolean = false,
    val canOperate: Boolean = true,
    val queuedCount: Int = 0,
    val environmentId: String = "",
    val devicePreviewCount: Int = 0,
    val browserTabCount: Int = 0,
    val extensionStatuses: List<String> = emptyList(),
    val compacting: Boolean = false,
    val preparingLabel: String? = null,
    val goal: ProviderGoalSnapshot? = null,
    val startHold: RunStartHold? = null,
    val childInputs: List<ChildThreadInputNotice> = emptyList(),
    val connectionState: ConnectionPhase = ConnectionPhase.CONNECTED,
    val environmentLabel: String? = null,
    val connectionError: String? = null,
    val canStopHeldTurn: Boolean = false,
)

/**
 * Wave 12G agent-awareness host calls. Defaults fail closed as not attached until the live client
 * (`M3-INT`) overrides them.
 */
interface Wave12GAgentCoreCalls {
    /** RN: apps/mobile/src/features/threads/use-composer-command-menu.ts:627-658 (mentions). */
    suspend fun loadAgentMentionCandidates(query: MentionQuery): CoreValueResult<List<TriggerCandidate>> =
        agentNotAttached()

    /** RN: apps/mobile/src/features/threads/use-composer-command-menu.ts:693-740 (skills). */
    suspend fun loadAgentSkillCandidates(query: String): CoreValueResult<List<TriggerCandidate>> =
        agentNotAttached()

    /** RN: apps/mobile/src/features/threads/use-composer-command-menu.ts:627-658 (PR candidates). */
    suspend fun loadAgentPullRequestCandidates(query: String): CoreValueResult<List<PullRequestCandidate>> =
        agentNotAttached()

    /** RN: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:746-756 (interrupt thread/subagent). */
    suspend fun interruptAgentThread(threadId: String): CoreActionResult =
        agentActionNotAttached()

    /** RN: apps/mobile/src/features/threads/SubagentStopButton.tsx:29,42 (threadEnvironment.interruptTurn). */
    suspend fun interruptAgentSubagent(threadId: String, subagentId: String): CoreActionResult =
        agentActionNotAttached()

    /** RN: apps/mobile/src/features/threads/SubagentStopButton.tsx:28,41 (orchestrationEnvironment.stopWorkflow). */
    suspend fun stopAgentWorkflow(threadId: String, subagentId: String): CoreActionResult =
        agentActionNotAttached()

    /** RN: apps/mobile/src/features/threads/floating-working-status.ts:87-103 (orchestrationEnvironment.stopHeldTurn). */
    suspend fun stopHeldAgentTurn(threadId: String, nativeTurnId: String): CoreValueResult<StopHeldTurnOutcome> =
        agentNotAttached()

    /** RN: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638 (forceStopThread). */
    suspend fun forceStopAgentRun(threadId: String, runId: String? = null): CoreValueResult<ForceStopResult> =
        agentNotAttached()

    /**
     * RN: packages/client-runtime/src/state/threadSubagents.ts:39-117,
     * packages/client-runtime/src/state/threadExecution.ts (presentPendingBackgroundWork),
     * apps/mobile/src/features/threads/floating-working-control.tsx:214-294.
     */
    suspend fun loadThreadAgentAwareness(threadId: String): CoreValueResult<ThreadAgentAwarenessSnapshot> =
        agentNotAttached()
}

private fun agentNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)

private fun agentActionNotAttached(): CoreActionResult =
    CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)
