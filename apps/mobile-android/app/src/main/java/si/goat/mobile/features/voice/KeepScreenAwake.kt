package si.goat.mobile.features.voice

import android.view.View
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalView
import java.util.WeakHashMap

/**
 * Keeps the screen on while [isActive], so auto-lock never cuts a dictation or a call short. A dictation and a call can hold it
 * on the same screen, and the last one to let go puts back what was there before.
 */
@Composable
internal fun KeepScreenAwake(isActive: Boolean) {
    val view = LocalView.current
    DisposableEffect(view, isActive) {
        if (isActive) ScreenAwakeHolds.acquire(view)
        onDispose { if (isActive) ScreenAwakeHolds.release(view) }
    }
}

/** Compose runs its effects on the main thread, so nothing here needs a lock. */
private object ScreenAwakeHolds {
    private class Hold(val before: Boolean, var count: Int)

    private val holds = WeakHashMap<View, Hold>()

    fun acquire(view: View) {
        val hold = holds.getOrPut(view) { Hold(view.keepScreenOn, 0) }
        hold.count++
        view.keepScreenOn = true
    }

    fun release(view: View) {
        val hold = holds[view] ?: return
        hold.count--
        if (hold.count > 0) return
        holds.remove(view)
        view.keepScreenOn = hold.before
    }
}
