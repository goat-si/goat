package ai.trygoat.bridge.net

import kotlin.math.min
import kotlin.random.Random

/** How long to wait before the next dial. Times are milliseconds of a clock that also runs while the phone sleeps. */
class ReconnectPolicy(private val now: () -> Long, private val random: () -> Double = Random::nextDouble) {
    private var failures = 0
    private var connectedAt: Long? = null

    fun onConnected() {
        connectedAt = now()
    }

    /** The wait after a dial or a link ended. A link that broke right away counts as another failure. */
    fun onEnded(): Long {
        val since = connectedAt
        connectedAt = null
        if (since != null && now() - since >= STABLE_MS) failures = 0
        val base = min(MAX_MS, MIN_MS shl min(failures, 10))
        failures++
        // Up to a fifth more, so phones do not all come back in the same second.
        return base + (base * 0.2 * random()).toLong()
    }

    /** Another network can work at once. The caller still keeps [MIN_MS] between two dials. */
    fun onNetworkChanged() {
        failures = 0
    }

    companion object {
        const val MIN_MS = 1000L
        const val MAX_MS = 60_000L
        const val STABLE_MS = 30_000L
    }
}

