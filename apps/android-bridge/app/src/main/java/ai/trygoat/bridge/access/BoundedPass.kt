package ai.trygoat.bridge.access

import android.os.SystemClock
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.withTimeoutOrNull

/** When a pass over the screen has to end. The pass asks before and after each call that another app has to answer. */
class PassDeadline(val deadlineElapsedMs: Long, private val nowMs: () -> Long) {
    val remainingMs: Long get() = deadlineElapsedMs - nowMs()

    fun check() {
        if (remainingMs <= 0) throw exceeded()
    }

    companion object {
        fun exceeded() = BridgeException(ErrorCode.DEADLINE_EXCEEDED, "The screen took too long to read. Try again.")
    }
}

/**
 * Runs one pass over the windows or the elements of the screen, and answers [ErrorCode.DEADLINE_EXCEEDED] when it takes too long.
 * A call into another app can block its thread and cannot be interrupted. So the pass has a thread of its own, which is left
 * behind and ends at its next [PassDeadline.check]. Only [MAX_THREADS] can be left behind: later passes then wait for a thread
 * and run into their own deadline.
 */
class BoundedPass(
    dispatcher: CoroutineDispatcher = Dispatchers.IO.limitedParallelism(MAX_THREADS),
    /** Also counts the time the phone sleeps, so a pass that slept does not act on an old screen. */
    private val nowMs: () -> Long = SystemClock::elapsedRealtime,
) {
    private class Done<T>(val value: T)

    private val workers = CoroutineScope(SupervisorJob() + dispatcher)

    fun deadline(budgetMs: Long) = PassDeadline(nowMs() + budgetMs, nowMs)

    /** [within] is the end of the operation this pass belongs to. The pass never gets more time than that leaves. */
    suspend fun <T> run(budgetMs: Long, within: PassDeadline? = null, pass: suspend (PassDeadline) -> T): T {
        within?.check()
        val allowedMs = minOf(budgetMs, within?.remainingMs ?: budgetMs)
        val deadline = deadline(allowedMs)
        val work = workers.async {
            deadline.check()
            // What comes in late describes a screen that may be gone.
            Done(pass(deadline)).also { deadline.check() }
        }
        try {
            val done = withTimeoutOrNull(allowedMs) { work.await() } ?: throw PassDeadline.exceeded()
            return done.value
        } finally {
            work.cancel()
        }
    }

    private companion object {
        const val MAX_THREADS = 4
    }
}
