package si.goat.mobile.features.agentawareness

import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot
import si.goat.mobile.core.Wave12GAgentCoreCalls

/**
 * Adapter implementing [AgentAwarenessRepository] over [Wave12GAgentCoreCalls].
 * Fails closed when the underlying core client is not attached.
 */
class CoreAgentAwarenessRepository(
    private val coreClient: Wave12GAgentCoreCalls,
    private val parentThreadId: String = "",
) : AgentAwarenessRepository {
    override suspend fun mentionCandidates(query: MentionQuery): List<TriggerCandidate> =
        loadMentionCandidates(query).getOrDefault(emptyList())

    override suspend fun skillCandidates(query: String): List<TriggerCandidate> =
        loadSkillCandidates(query).getOrDefault(emptyList())

    override suspend fun pullRequestCandidates(query: String): List<PullRequestCandidate> =
        loadPullRequestCandidates(query).getOrDefault(emptyList())

    override suspend fun loadMentionCandidates(query: MentionQuery): Result<List<TriggerCandidate>> =
        when (val result = coreClient.loadAgentMentionCandidates(query)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    override suspend fun loadSkillCandidates(query: String): Result<List<TriggerCandidate>> =
        when (val result = coreClient.loadAgentSkillCandidates(query)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    override suspend fun loadPullRequestCandidates(query: String): Result<List<PullRequestCandidate>> =
        when (val result = coreClient.loadAgentPullRequestCandidates(query)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    override suspend fun interruptThread(threadId: String): Result<Unit> =
        coreClient.interruptAgentThread(threadId).toUnitResult()

    override suspend fun interruptSubagent(
        threadId: String,
        subagentId: String,
        childThreadId: String?,
    ): Result<Unit> = coreClient.interruptAgentSubagent(threadId, subagentId).toUnitResult()

    override suspend fun stopWorkflow(threadId: String, subagentId: String): Result<Unit> =
        coreClient.stopAgentWorkflow(threadId, subagentId).toUnitResult()

    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): Result<StopHeldTurnOutcome> =
        when (val result = coreClient.stopHeldAgentTurn(threadId, nativeTurnId)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    override suspend fun forceStop(runId: String): Result<ForceStopResult> =
        forceStopWithOutcome(threadId = parentThreadId.ifEmpty { runId }, runId = runId)

    /** Structured force-stop outcome (`stopped`, `releasing`, `shared` + count). ThreadDetailScreen.tsx:624-638. */
    suspend fun forceStopWithOutcome(threadId: String, runId: String? = null): Result<ForceStopResult> =
        when (val result = coreClient.forceStopAgentRun(threadId, runId)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    /** Subagent roster, background tasks, stop state, and queued count for a thread. */
    override suspend fun loadThreadAwareness(threadId: String): Result<ThreadAgentAwarenessSnapshot> =
        when (val result = coreClient.loadThreadAgentAwareness(threadId)) {
            is CoreValueResult.Success -> Result.success(result.value)
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(result.message))
        }

    private fun CoreActionResult.toUnitResult(): Result<Unit> = when (this) {
        CoreActionResult.Accepted -> Result.success(Unit)
        is CoreActionResult.QueuedOffline -> Result.success(Unit)
        is CoreActionResult.Unavailable -> Result.failure(IllegalStateException(reason))
        is CoreActionResult.Rejected -> Result.failure(IllegalStateException(message))
    }
}
