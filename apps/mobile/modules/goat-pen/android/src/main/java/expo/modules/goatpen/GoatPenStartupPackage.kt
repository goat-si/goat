package expo.modules.goatpen

import android.content.Context
import android.os.Trace
import expo.modules.core.interfaces.Package
import expo.modules.core.interfaces.ReactActivityLifecycleListener
import kotlin.concurrent.thread
import mobile.Mobile

internal val penRelayStartup = PenRelayStartup {
  Trace.beginSection("PenRelayLoad")
  try {
    Mobile.allowedRelays()
  } finally {
    Trace.endSection()
  }
}

private fun mark(name: String) {
  Trace.beginSection(name)
  Trace.endSection()
}

internal fun peekPenRelays(): List<String>? = penRelayStartup.peek().also {
  mark(if (it == null) "PenRelayMiss" else "PenRelayHit")
}

/** Expo builds the listener list before loadAppImpl. The actual onCreate callback can be later.
 * Headless launches never construct this activity delegate. No Activity or Expo module is retained. */
class GoatPenStartupPackage : Package {
  override fun createReactActivityLifecycleListeners(activityContext: Context): List<ReactActivityLifecycleListener> {
    penRelayStartup.schedule { work ->
      mark("PenRelaySchedule")
      thread(name = "goat-pen-relays", isDaemon = true) {
        try {
          work()
        } catch (_: Exception) {
          // A failed speculative read stays uncached. The authoritative read can retry and reject.
          mark("PenRelayLoadFailed")
        }
      }
    }
    return emptyList()
  }
}
