package expo.modules.goatpen

import android.content.Context
import android.content.pm.PackageManager
import android.os.Trace
import expo.modules.core.interfaces.Package
import expo.modules.core.interfaces.ReactActivityLifecycleListener
import expo.modules.goatnativecontrols.PenGoUse
import kotlin.concurrent.thread
import mobile.Mobile

internal val penRelayStartup = PenRelayStartup {
  Trace.beginSection("PenRelayLoad")
  try {
    PenGoUse.shared.note("relayList", transport = false)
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

/**
 * The prebuild's link decision for the Rust library (written as main-application meta-data by the app's config
 * plugin). Every build links it since mobile Pen L3-A, so launch preloads nothing whatever the flag says, lacks, or a
 * failed lookup returns: the app makes no Go call at startup.
 */
internal const val RS_LINKED_META_DATA = "si.goat.pen.rs_linked"

@Suppress("UNUSED_PARAMETER")
internal fun shouldPreloadGoRelays(linkedMetaData: String?): Boolean = false

private fun linkedMetaData(context: Context): String? = runCatching {
  @Suppress("DEPRECATION")
  context.packageManager.getApplicationInfo(context.packageName, PackageManager.GET_META_DATA).metaData?.get(RS_LINKED_META_DATA)?.toString()
}.getOrNull()

/** Expo builds the listener list before loadAppImpl. The actual onCreate callback can be later.
 * Headless launches never construct this activity delegate. No Activity or Expo module is retained. */
class GoatPenStartupPackage : Package {
  override fun createReactActivityLifecycleListeners(activityContext: Context): List<ReactActivityLifecycleListener> {
    val app = activityContext.applicationContext
    penRelayStartup.schedule { work ->
      mark("PenRelaySchedule")
      thread(name = "goat-pen-relays", isDaemon = true) {
        // The flag is read here, off the main thread; only a build without the Rust library preloads Go's list.
        if (!shouldPreloadGoRelays(linkedMetaData(app))) return@thread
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
