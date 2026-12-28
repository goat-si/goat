package ai.trygoat.bridge.access

import android.accessibilityservice.AccessibilityService.GestureResultCallback
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import ai.trygoat.bridge.control.TouchFence
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull

/** One touch at a time, taken back when the person or the host pauses while it is under way. */
class FencedGesture(private val dispatch: (GestureDescription, GestureResultCallback?) -> Boolean) {
    /** False when Android refused the touch, or when it did not run to its end. */
    suspend fun run(path: Path, durationMs: Long, fence: TouchFence): Boolean =
        run(GestureDescription.StrokeDescription(path, 0, durationMs), fence)

    /**
     * Holds the finger on [start] for [holdMs], so that the app picks the element up, then moves it along [path] without lifting
     * it. [path] begins at [start]. Android waits for the second part with the finger down, so whatever ends the drag before
     * its end takes the finger away, a dropped connection too.
     */
    suspend fun runHeld(start: Path, holdMs: Long, path: Path, durationMs: Long, fence: TouchFence): Boolean {
        var finished = false
        try {
            val hold = GestureDescription.StrokeDescription(start, 0, holdMs, true)
            finished = run(hold, fence) && run(hold.continueStroke(path, 0, durationMs, false), fence)
            return finished
        } finally {
            if (!finished) cancelInjected()
        }
    }

    private suspend fun run(stroke: GestureDescription.StrokeDescription, fence: TouchFence): Boolean {
        val done = CompletableDeferred<Boolean>()
        val callback = object : GestureResultCallback() {
            override fun onCompleted(gestureDescription: GestureDescription) {
                done.complete(true)
            }

            override fun onCancelled(gestureDescription: GestureDescription) {
                done.complete(false)
            }
        }
        val stop = {
            cancelInjected()
            done.complete(false)
            Unit
        }
        return fence.onLost(stop).use {
            if (fence.isLost || !dispatch(gestureOf(stroke), callback)) {
                return@use false
            }
            // A pause just before the dispatch found nothing to take back.
            if (fence.isLost) stop()
            withTimeoutOrNull(stroke.duration + TIMEOUT_MS) { done.await() } ?: false
        }
    }

    /**
     * Android has no call that takes a gesture back, and a new gesture would touch the screen. A gesture that continues a stroke
     * Android does not know is refused, and with it everything still pending is cancelled without another touch
     * (MotionEventInjector, Android 10 to 15).
     */
    private fun cancelInjected() {
        val nowhere = Path().apply { moveTo(0f, 0f) }
        val unknown = GestureDescription.StrokeDescription(nowhere, 0, 1, true)
        dispatch(gestureOf(unknown.continueStroke(nowhere, 0, 1, false)), null)
    }

    private fun gestureOf(stroke: GestureDescription.StrokeDescription) = GestureDescription.Builder().addStroke(stroke).build()

    private companion object {
        const val TIMEOUT_MS = 2000L
    }
}
