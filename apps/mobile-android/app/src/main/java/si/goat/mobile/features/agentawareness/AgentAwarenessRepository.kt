package si.goat.mobile.features.agentawareness

import java.util.Locale
import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot

/**
 * Composer mention, skill, and pull-request lookup, plus capsule stop.
 * Pull-request rows: use-composer-command-menu.ts:627-658.
 * Context reference: packages/shared/src/composerContextReferences.ts:107-114.
 */

internal fun pullRequestContextReference(number: Int, contextId: String): String =
    "[#" + number + "](goat-context://v1/review-comment/" + contextId + ")"

/**
 * Numeric queries match the number (a zero-padded exact match or a digit substring).
 * Other queries keep a row when every word is in the title or branch names.
 * Order stays the repository order, with an exact number first. No frecency sort.
 * composerPullRequestMatches.ts:125-166.
 */
internal fun filterPullRequests(
    candidates: List<PullRequestCandidate>,
    query: String,
): List<PullRequestCandidate> {
    val trimmed = query.trim()
    if (trimmed.isEmpty()) return candidates.take(20)
    if (trimmed.all { it.isDigit() }) {
        val exact = trimmed.toLongOrNull()
        return candidates
            .filter { candidate ->
                val asText = candidate.number.toString()
                asText.contains(trimmed) || (exact != null && candidate.number.toLong() == exact)
            }
            .sortedByDescending { candidate -> exact != null && candidate.number.toLong() == exact }
            .take(20)
    }
    val words = trimmed.lowercase(Locale.ROOT).split(Regex("\\s+")).filter { it.isNotEmpty() }
    return candidates
        .filter { candidate ->
            val haystack = candidate.title + " " + candidate.headBranch + " " + candidate.baseBranch
            words.all { word -> haystack.lowercase(Locale.ROOT).contains(word) }
        }
        .take(20)
}


/**
 * Preview rows for this repository. Descriptions omit the repository prefix, matching
 * use-composer-command-menu.ts:654-658 when the entry repository is the one being searched.
 */
private val previewPullRequests = listOf(
        PullRequestCandidate(
            id = "pr:goat-si/goat:42",
            number = 42,
            state = "open",
            isDraft = false,
            title = "Composer trigger menu",
            description = "open · Composer trigger menu",
            url = "https://github.com/goat-si/goat/pull/42",
            headBranch = "android-composer-trigger",
            baseBranch = "goat2",
        ),
        PullRequestCandidate(
            id = "pr:goat-si/goat:18",
            number = 18,
            state = "merged",
            isDraft = false,
            title = "Capsule stop policy",
            description = "merged · Capsule stop policy",
            url = "https://github.com/goat-si/goat/pull/18",
            headBranch = "capsule-stop",
            baseBranch = "goat2",
        ),
        PullRequestCandidate(
            id = "pr:goat-si/goat:7",
            number = 7,
            state = "open",
            isDraft = true,
            title = "Pull request context chips",
            description = "Draft · Pull request context chips",
            url = "https://github.com/goat-si/goat/pull/7",
            headBranch = "pr-context-chips",
            baseBranch = "goat2",
        ),
)


interface AgentAwarenessRepository {
    suspend fun mentionCandidates(query: MentionQuery): List<TriggerCandidate>
    suspend fun skillCandidates(query: String): List<TriggerCandidate>

    /**
     * Live pull requests for a '#' query.
     * The default is empty so a repository that only stubs mentions, skills, and stop still compiles.
     * use-composer-command-menu.ts:627-658.
     */
    @Suppress("UNUSED_PARAMETER")
    suspend fun pullRequestCandidates(query: String): List<PullRequestCandidate> = emptyList()

    /** Result-preserving lookup wrappers so UI error/retry rows surface host errors (ComposerCommandPopover.tsx:403-422). */
    suspend fun loadMentionCandidates(query: MentionQuery): Result<List<TriggerCandidate>> =
        runLookup { mentionCandidates(query) }

    suspend fun loadSkillCandidates(query: String): Result<List<TriggerCandidate>> =
        runLookup { skillCandidates(query) }

    suspend fun loadPullRequestCandidates(query: String): Result<List<PullRequestCandidate>> =
        runLookup { pullRequestCandidates(query) }

    suspend fun interruptThread(threadId: String): Result<Unit>

    /** RN: apps/mobile/src/features/threads/SubagentStopButton.tsx:29,42. */
    suspend fun interruptSubagent(
        threadId: String,
        @Suppress("UNUSED_PARAMETER") subagentId: String,
        childThreadId: String? = null,
    ): Result<Unit> = interruptThread(childThreadId ?: threadId)

    /** RN: apps/mobile/src/features/threads/SubagentStopButton.tsx:28,41. */
    suspend fun stopWorkflow(
        threadId: String,
        @Suppress("UNUSED_PARAMETER") subagentId: String,
    ): Result<Unit> = interruptThread(threadId)

    /** RN: apps/mobile/src/features/threads/floating-working-status.ts:87-103. */
    @Suppress("UNUSED_PARAMETER")
    suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): Result<StopHeldTurnOutcome> =
        Result.success(StopHeldTurnOutcome.STOPPING)

    /** RN: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638. */
    suspend fun forceStop(runId: String): Result<ForceStopResult>

    /** Subagent roster, background tasks, stop state, and queued count for a thread. */
    suspend fun loadThreadAwareness(threadId: String): Result<ThreadAgentAwarenessSnapshot> =
        Result.failure(IllegalStateException("Thread awareness unavailable for $threadId"))
}

private inline fun <T> runLookup(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (error: Exception) {
    Result.failure(error)
}

class PreviewAgentAwarenessRepository(
    private val mentions: List<TriggerCandidate> = listOf(
        TriggerCandidate(
            id = "file:readme",
            kind = MentionKind.FILE,
            title = "README.md",
            description = "Project readme",
            insertText = "[README.md](README.md)",
        ),
        TriggerCandidate(
            id = "thread:design",
            kind = MentionKind.THREAD,
            title = "Design review",
            description = "Open design thread",
            insertText = "thread:design",
        ),
    ),
    private val skills: List<TriggerCandidate> = listOf(
        TriggerCandidate(
            id = "skill:cxc-dev",
            kind = MentionKind.SKILL,
            title = "cxc-dev",
            description = "Implementation loop",
            insertText = "$" + "cxc-dev",
        ),
    ),
    pullRequests: List<PullRequestCandidate>? = null,
) : AgentAwarenessRepository {
    private val pullRequestRows = pullRequests ?: previewPullRequests

    override suspend fun mentionCandidates(query: MentionQuery): List<TriggerCandidate> = mentions
    override suspend fun skillCandidates(query: String): List<TriggerCandidate> = skills
    override suspend fun pullRequestCandidates(query: String): List<PullRequestCandidate> =
        filterPullRequests(pullRequestRows, query)
    override suspend fun interruptThread(threadId: String): Result<Unit> = Result.success(Unit)
    override suspend fun forceStop(runId: String): Result<ForceStopResult> =
        Result.success(ForceStopResult(ForceStopOutcome.STOPPED))
}
