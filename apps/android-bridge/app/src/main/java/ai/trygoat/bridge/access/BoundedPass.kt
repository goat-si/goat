package ai.trygoat.bridge.access

import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.withTimeoutOrNull

/** When one pass over the screen has to end. The pass asks before each call that another app has to answer. */
class PassDeadline(private val endsAtMs: Long, private val nowMs: () -> Long) {
    fun check() {
        if (nowMs() >= endsAtMs) throw exceeded()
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
    private val nowMs: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    private class Done<T>(val value: T)

    private val workers = CoroutineScope(SupervisorJob() + dispatcher)

    suspend fun <T> run(budgetMs: Long, pass: suspend (PassDeadline) -> T): T {
        val deadline = PassDeadline(nowMs() + budgetMs, nowMs)
        val work = workers.async {
            deadline.check()
            Done(pass(deadline))
        }
        try {
            val done = withTimeoutOrNull(budgetMs) { work.await() } ?: throw PassDeadline.exceeded()
            return done.value
        } finally {
            work.cancel()
        }
    }

    private companion object {
        const val MAX_THREADS = 4
    }
}
