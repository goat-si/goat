package expo.modules.goatnativecontrols

import android.app.Activity
import android.view.View
import android.view.ViewTreeObserver
import android.view.WindowManager
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner

/**
 * FLAG_SECURE while a secret is revealed. Setting it is immediate. The request to clear arrives
 * right after React committed the masked value, before React Native has mounted and drawn it, and
 * Android takes the Recents snapshot from the last frame the window drew. So the flag is cleared
 * only while the activity is resumed (React Native mounts nothing while its host is paused, though
 * a visible paused window can still draw): two animation frames for the masked commit to mount,
 * then the window's next draw and two more frames for that buffer to be handed off. A pause at any
 * point defers the clear until [onResumed]. A new reveal cancels a pending clear.
 */
internal class SecureWindowFlag(
  private val isResumed: (Activity) -> Boolean = ::isResumed,
  private val afterNextDraw: (View, Runnable) -> Unit = ::afterNextDraw,
) {
  private var generation = 0
  private var pendingClear: Activity? = null

  fun set(activity: Activity) {
    generation++
    pendingClear = null
    activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
  }

  fun clearAfterMaskedFrame(activity: Activity) {
    pendingClear = activity
    waitForMaskedDraw(activity, ++generation)
  }

  /** The activity resumed and React Native mounts again: restart a pending clear's wait. */
  fun onResumed(activity: Activity) {
    if (pendingClear === activity) waitForMaskedDraw(activity, ++generation)
  }

  private fun waitForMaskedDraw(activity: Activity, request: Int) {
    val window = activity.window
    val decor = window.decorView
    val current = { request == generation && isResumed(activity) }
    // React Native mounts a commit from a frame callback queued before this request arrived.
    decor.postOnAnimation {
      decor.postOnAnimation {
        if (!current()) return@postOnAnimation
        afterNextDraw(decor) {
          if (!current()) return@afterNextDraw
          pendingClear = null
          window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
        decor.invalidate()
      }
    }
  }
}

/** Activities that do not report a lifecycle are treated as resumed. */
private fun isResumed(activity: Activity): Boolean =
  (activity as? LifecycleOwner)?.lifecycle?.currentState?.isAtLeast(Lifecycle.State.RESUMED) ?: true

/**
 * Runs `run` two animation frames after the window next draws, so that frame has been synced to
 * the render thread and its buffer queued. OnDrawListener fires for software and hardware
 * rendering alike and never while the window is hidden. (Frame commit callbacks are skipped under
 * software rendering and when no hardware frame is produced, which would leave the flag set.)
 */
private fun afterNextDraw(view: View, run: Runnable) {
  val listener = object : ViewTreeObserver.OnDrawListener {
    private var drawn = false

    override fun onDraw() {
      if (drawn) return
      drawn = true
      // A listener cannot remove itself during onDraw.
      view.post { view.viewTreeObserver.removeOnDrawListener(this) }
      view.postOnAnimation { view.postOnAnimation(run) }
    }
  }
  view.viewTreeObserver.addOnDrawListener(listener)
}
