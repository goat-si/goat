package si.goat.mobile.features.bots.face

import si.goat.mobile.core.models.ThreadSummary

/**
 * What a bot's face reads from a thread card beyond the thread list's own fields, with the rules of
 * apps/web/src/sidebar/cardShell.ts (`wireShellWith`) and, for how a run ended, apps/web/src/face/faceShell.ts.
 */
data class ThreadFaceFacts(
    /** idle, queued, running, waiting, failed, completed or stopped. */
    val status: String,
    /** Null while a run goes on, and for a thread that never ran. The times are only read for a bot's own cards. */
    val runCompletedAtMs: Long? = null,
    val userMessageAtMs: Long? = null,
    val createdAtMs: Long? = null,
    /** The threads that started this one, as scoped ids. Its work counts as theirs. */
    val ownerThreadIds: List<String> = emptyList(),
) {
    /** A live event said that a run goes on before the next card did. */
    fun started() = copy(status = RUNNING, runCompletedAtMs = null)

    companion object {
        const val QUEUED = "queued"
        const val RUNNING = "running"
        const val WAITING = "waiting"
        const val FAILED = "failed"
        const val COMPLETED = "completed"

        /** It ended, but not by itself: a person stopped it, something broke in, or nobody knows. No reason to be happy. */
        const val STOPPED = "stopped"
        const val IDLE = "idle"
    }
}

/** Cards without [ThreadSummary.face] come from this phone's cache, which keeps less. */
private val ThreadSummary.faceStatus: String
    get() = when {
        needsAttention -> ThreadFaceFacts.WAITING
        isAheadOfItsCard -> if (isRunning) ThreadFaceFacts.RUNNING else ThreadFaceFacts.IDLE
        face != null -> face.status
        isRunning -> ThreadFaceFacts.RUNNING
        lastMessagePreview.isNotEmpty() -> ThreadFaceFacts.STOPPED
        else -> ThreadFaceFacts.IDLE
    }

/** A live event ended the run or answered the request. The next card says what came of it. */
private val ThreadSummary.isAheadOfItsCard: Boolean
    get() = when (face?.status) {
        ThreadFaceFacts.RUNNING -> !isRunning
        ThreadFaceFacts.WAITING -> !needsAttention
        else -> false
    }

/**
 * The face of a bot from its conversation's card and the cards of the threads it started
 * (apps/web/src/face/faceShell.ts `botFaceInput`).
 */
internal fun botFaceInput(card: ThreadSummary?, workers: List<ThreadSummary>, waitingCount: Int): BotFaceInput {
    val status = card?.faceStatus
    val hasEnded = status == ThreadFaceFacts.FAILED || status == ThreadFaceFacts.COMPLETED || status == ThreadFaceFacts.STOPPED
    val tasks = botFaceTasks(workers)
    // A run that just ended is a sign of life, although nobody knows yet how it ended.
    val lastSignMs = workers.filter { it.isAheadOfItsCard }.maxOfOrNull { it.updatedEpochMs }
    return BotFaceInput(
        unansweredSinceMs = if (status == ThreadFaceFacts.QUEUED) card.face?.userMessageAtMs ?: card.updatedEpochMs else null,
        waitingCount = waitingCount,
        shell = card?.let {
            BotFaceShell(
                status = checkNotNull(status),
                runStatus = if (it.isRunning) ThreadFaceFacts.RUNNING else null,
                asksPerson = it.needsAttention,
                runCompletedAtMs = if (hasEnded) it.face?.runCompletedAtMs ?: it.updatedEpochMs else null,
                userMessageAtMs = it.face?.userMessageAtMs,
                createdAtMs = listOfNotNull(it.face?.createdAtMs ?: it.updatedEpochMs.takeIf { at -> at > 0 }, lastSignMs).maxOrNull(),
            )
        },
        tasks = tasks,
        workingSinceMs = card?.activeRunStartedAtMs ?: workers.filter { it.isRunning }.mapNotNull { it.activeRunStartedAtMs }.maxOrNull(),
    )
}

/** The face of an open chat, [sessionThreadId], from the cards. The chat adds its own requests. */
internal fun chatFaceInput(threads: List<ThreadSummary>, sessionThreadId: String): BotFaceInput = botFaceInput(
    card = threads.firstOrNull { it.id == sessionThreadId },
    workers = workersBySession(threads, setOf(sessionThreadId))[sessionThreadId].orEmpty(),
    waitingCount = 0,
)

private fun botFaceTasks(workers: List<ThreadSummary>): BotFaceTasks? {
    if (workers.isEmpty()) return null
    var waiting = 0
    var active = 0
    var last: ThreadSummary? = null
    for (worker in workers) {
        when (worker.faceStatus) {
            ThreadFaceFacts.WAITING -> waiting++
            ThreadFaceFacts.QUEUED, ThreadFaceFacts.RUNNING -> active++
            ThreadFaceFacts.FAILED, ThreadFaceFacts.COMPLETED, ThreadFaceFacts.STOPPED ->
                if (last == null || worker.updatedEpochMs > last.updatedEpochMs) last = worker
        }
    }
    // How an older worker ended is no news while the newest end is not known yet.
    val ended = last?.takeIf { waiting == 0 && active == 0 && workers.none { it.isAheadOfItsCard } }
    return BotFaceTasks(
        waiting = waiting,
        active = active,
        ended = ended?.let {
            when (it.faceStatus) {
                ThreadFaceFacts.FAILED -> BotFaceTaskOutcome.FAILED
                ThreadFaceFacts.COMPLETED -> BotFaceTaskOutcome.COMPLETED
                else -> BotFaceTaskOutcome.CANCELLED
            }
        },
        endedAtMs = ended?.updatedEpochMs,
    )
}

/**
 * The threads [sessionThreadId] started, by that id. Archived ones and the bot's own chats do not count
 * (apps/web/src/host/cardSelectors.ts `ownersOf`).
 */
internal fun workersBySession(threads: List<ThreadSummary>, sessionThreadIds: Set<String>): Map<String, List<ThreadSummary>> {
    val workers = HashMap<String, MutableList<ThreadSummary>>()
    for (thread in threads) {
        if (thread.isArchived || thread.id in sessionThreadIds) continue
        for (owner in thread.face?.ownerThreadIds.orEmpty()) {
            if (owner in sessionThreadIds) workers.getOrPut(owner, ::ArrayList) += thread
        }
    }
    return workers
}
