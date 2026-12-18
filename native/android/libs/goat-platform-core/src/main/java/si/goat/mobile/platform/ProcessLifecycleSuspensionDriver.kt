package si.goat.mobile.platform

import android.os.Handler
import android.os.Looper
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ProcessLifecycleOwner

/**
 * Pure Android ProcessLifecycleOwner driver for [NativeSuspension].
 *
 * SQLite cache quiesce runs strictly on [Lifecycle.Event.ON_STOP] (`didEnterBackground`) rather
 * than [Lifecycle.Event.ON_PAUSE] (`willResignActive`), because `ON_PAUSE` fires while the app is
 * still visible in Android Split-Screen, PiP, or DeX multi-window sessions.
 */
class ProcessLifecycleSuspensionDriver(
  private val suspension: NativeSuspension = NativeSuspension.shared,
  private val lifecycleProvider: () -> Lifecycle = { ProcessLifecycleOwner.get().lifecycle },
  private val mainPost: (Runnable) -> Unit = { Handler(Looper.getMainLooper()).post(it) },
) {
  @Volatile private var stopped = false
  @Volatile private var attached = false

  val observer: LifecycleEventObserver = LifecycleEventObserver { _, event ->
    when (event) {
      Lifecycle.Event.ON_START -> suspension.willEnterForeground()
      Lifecycle.Event.ON_RESUME -> suspension.didBecomeActive()
      Lifecycle.Event.ON_PAUSE -> suspension.willResignActive()
      Lifecycle.Event.ON_STOP -> suspension.didEnterBackground()
      else -> Unit
    }
  }

  fun start() {
    stopped = false
    mainPost(
      Runnable {
        if (!stopped && !attached) {
          lifecycleProvider().addObserver(observer)
          attached = true
        }
      },
    )
  }

  fun stop() {
    stopped = true
    mainPost(
      Runnable {
        if (attached) {
          lifecycleProvider().removeObserver(observer)
          attached = false
        }
      },
    )
  }
}
