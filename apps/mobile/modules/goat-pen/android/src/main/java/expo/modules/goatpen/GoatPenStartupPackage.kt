package expo.modules.goatpen

import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.os.Bundle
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

/**
 * Expo builds the listener list inside MainActivity.<init>(), before Activity.attachBaseContext(): [activityContext] is
 * then a ContextWrapper with a null base, and any context call on it throws (the 20261218.1 launch crash). So nothing
 * here touches it; the listener's onCreate, which runs after attachBaseContext, reads the application context.
 * Headless launches never construct this activity delegate. No Activity or Expo module is retained.
 */
class GoatPenStartupPackage : Package {
  override fun createReactActivityLifecycleListeners(activityContext: Context): List<ReactActivityLifecycleListener> =
    listOf(PenRelayPreloadListener(penRelayStartup))
}

/** Schedules the speculative relay-list read once per process, from the first activity onCreate. */
internal class PenRelayPreloadListener(private val startup: PenRelayStartup) : ReactActivityLifecycleListener {
  override fun onCreate(activity: Activity, savedInstanceState: Bundle?) {
    // Only the application context goes to the worker; the activity itself is never kept.
    val app = activity.applicationContext
    startup.schedule { work ->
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
  }
}
