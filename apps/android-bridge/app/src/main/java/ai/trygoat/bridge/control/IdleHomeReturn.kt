package ai.trygoat.bridge.control

import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.DeviceKey
import ai.trygoat.bridge.rpc.DevicePort
import ai.trygoat.bridge.rpc.PresencePort
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch

/**
 * Takes a phone that its host left alone for [RemoteUse.IDLE_MS] back to the home screen, so that whatever the host opened does not stay
 * on the display. A black cover hides the way there. It is lifted only when the home screen was seen in front with nothing above it.
 * When that does not happen in time the cover stays, and only the person lifts it.
 */
class IdleHomeReturn(
    private val use: RemoteUse,
    private val device: () -> DevicePort?,
    private val presence: () -> PresencePort?,
    private val scope: CoroutineScope,
    private val passes: BoundedPass,
) {
    fun start() {
        scope.launch {
            // A change restarts the countdown. A return that began is a job of its own, so no change stops it half way.
            use.changes.collectLatest {
                val begun = awaitIdle()
                if (begun != null) scope.launch { goHome(begun) }
            }
        }
    }

    private suspend fun awaitIdle(): RemoteUse.HomeReturn? {
        while (true) {
            val left = use.msUntilIdle() ?: return null
            when {
                left > 0 -> delay(left)
                // Nothing shows. The person who unlocks the phone touches it, and that ends the countdown.
                device()?.let { it.isLocked() || it.isDisplayOff() } == true -> delay(LOCKED_RECHECK_MS)
                else -> use.beginReturn()?.let { return it }
            }
        }
    }

    private suspend fun goHome(begun: RemoteUse.HomeReturn) {
        try {
            val port = device() ?: return
            val cover = presence() ?: return
            if (begun.isCancelled) return
            val isCovered = cover.holdCover(true)
            // Covering took a moment. What allowed the way home has to hold right before the key, or the cover stays without it.
            val mayLeave = isCovered && device() === port && !port.isLocked() && use.leave(begun)
            val isHome = mayLeave && port.press(DeviceKey.HOME) && seesHome(port, begun)
            if (isHome || begun.isCancelled) cover.holdCover(false)
        } finally {
            use.endReturn(begun)
        }
    }

    /** Two looks in a row, because one can fall into the moment in which windows change places. */
    private suspend fun seesHome(port: DevicePort, begun: RemoteUse.HomeReturn): Boolean {
        val end = passes.deadline(HOME_LIMIT_MS)
        var seen = 0
        while (end.remainingMs > LOOK_EVERY_MS && !begun.isCancelled) {
            delay(LOOK_EVERY_MS)
            val shows = try {
                passes.run(LOOK_MS, end) { port.isHomeInFront(it) } && !port.isLocked()
            } catch (error: CancellationException) {
                throw error
            } catch (_: BridgeException) {
                false
            } catch (_: RuntimeException) {
                // A screen that cannot be read is not the home screen.
                false
            }
            seen = if (shows) seen + 1 else 0
            if (seen == LOOKS) return !begun.isCancelled
        }
        return false
    }

    companion object {
        const val HOME_LIMIT_MS = 8000L
        const val LOOK_EVERY_MS = 250L
        const val LOCKED_RECHECK_MS = 30_000L
        private const val LOOK_MS = 1500L
        private const val LOOKS = 2
    }
}
