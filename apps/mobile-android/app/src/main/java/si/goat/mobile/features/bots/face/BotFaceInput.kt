package si.goat.mobile.features.bots.face

/** The bot's conversation thread as its face reads it (`FfiBotFaceShell`). Times are epoch milliseconds. */
data class BotFaceShell(
    /** Only `failed` and `completed` change the face. */
    val status: String,
    /** The status of the run going on now, null when none is. */
    val runStatus: String? = null,
    /** An open request that waits on the person. */
    val asksPerson: Boolean = false,
    val runCompletedAtMs: Long? = null,
    val userMessageAtMs: Long? = null,
    val createdAtMs: Long? = null,
)

enum class BotFaceTaskOutcome { COMPLETED, FAILED, CANCELLED }

/** The bot's worker threads, counted as apps/web/src/face/faceShell.ts counts them. */
data class BotFaceTasks(
    val waiting: Int = 0,
    val active: Int = 0,
    /** The newest one that ended, when none waits or goes on. */
    val ended: BotFaceTaskOutcome? = null,
    val endedAtMs: Long? = null,
)

/** Everything the state of a bot's face depends on besides the clock. The shared Rust function decides the state. */
data class BotFaceInput(
    /** When the person wrote the message the bot has not answered yet. The face reads it for a while. */
    val unansweredSinceMs: Long? = null,
    /** Things that wait on the person for this bot. */
    val waitingCount: Int = 0,
    val shell: BotFaceShell? = null,
    val tasks: BotFaceTasks? = null,
    /** The computer or the provider is not reached yet. */
    val connecting: Boolean = false,
    /** The computer is away, so nothing here is news. The face holds still. */
    val away: Boolean = false,
    /** Since when the bot works, which decides between two bots that work. */
    val workingSinceMs: Long? = null,
) {
    /** When the newest failure here happened. It tells one failure from the next. */
    val failedAtMs: Long?
        get() = listOfNotNull(
            shell?.takeIf { it.status == ThreadFaceFacts.FAILED }?.runCompletedAtMs,
            tasks?.takeIf { it.ended == BotFaceTaskOutcome.FAILED }?.endedAtMs,
        ).maxOrNull()
}

/** What a face shows, how long it must stay, and when to ask again with no new data (`FfiBotFaceTrack`). */
data class BotFaceTrack(val shown: BotFaceState, val lockedUntilMs: Long, val wakeAtMs: Long?)
