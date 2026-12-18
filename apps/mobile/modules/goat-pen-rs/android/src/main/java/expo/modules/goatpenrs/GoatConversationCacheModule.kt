package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.NativeSuspension
import android.content.ComponentCallbacks2
import android.content.res.Configuration
import java.util.concurrent.RejectedExecutionException
import expo.modules.goatpenrs.core.ConversationCacheException
import expo.modules.goatpenrs.core.GoatConversationCacheHost
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel

/**
 * Expo entrypoint of the conversation cache (PRD Part 12 P12-15). On first use, JS calls
 * start, which builds the host (no file is opened yet) and registers it with goat-native-controls'
 * NativeSuspension. Every call runs on the module's own single thread: never the JS thread, the main thread or Expo's
 * shared queue. Linked only into builds whose Rust artifacts match the sources (plugins/withGoatPenRs.cjs). iOS twin:
 * ios/GoatConversationCacheModule.swift.
 */
class GoatConversationCacheModule : Module() {
  private val executor = Executors.newSingleThreadExecutor { work -> Thread(work, "goat-conversation-cache") }
  private val moduleScope = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher())
  /** Touched only on executor. */
  private var host: GoatConversationCacheHost? = null
  private val memoryCallbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level < ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) return
      try { executor.execute { host?.cache?.trimMemory() } } catch (_: RejectedExecutionException) { }
    }
    override fun onLowMemory() = onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
    override fun onConfigurationChanged(configuration: Configuration) = Unit
  }

  private fun directory(): File {
    val context = appContext.reactContext ?: throw IllegalStateException("no React context")
    return File(context.noBackupFilesDir, GoatConversationCacheHost.DIRECTORY_NAME)
  }

  private fun startedHost(): GoatConversationCacheHost =
    host ?: GoatConversationCacheHost(directory()).also {
      NativeSuspension.shared.register(it)
      host = it
    }

  private fun seq(value: Double): ULong {
    if (value < 0 || value > 9_007_199_254_740_991.0 || value != Math.rint(value)) throw IllegalArgumentException("invalid seq")
    return value.toLong().toULong()
  }

  override fun definition() = ModuleDefinition {
    Name("GoatConversationCache")

    OnCreate { appContext.applicationContext.registerComponentCallbacks(memoryCallbacks) }

    OnDestroy {
      appContext.applicationContext.unregisterComponentCallbacks(memoryCallbacks)
      executor.execute {
        host?.let {
          // Closed first, then unregistered. No destroy(): a lifecycle call queued before the unregister may still
          // reach this object, and a shut-down cache answers it with NoChange instead of throwing.
          it.cache.shutdown()
          NativeSuspension.shared.unregister(it)
        }
        host = null
      }
      executor.shutdown()
      moduleScope.cancel()
    }

    // Builds the host (the directory; no SQLite file yet) and joins the lifecycle.
    AsyncFunction("start") {
      startedHost().status()
    }.runOnQueue(moduleScope)

    // One read transaction; a lifecycle refusal resolves as a miss.
    AsyncFunction("loadBaseline") { scope: String ->
      try {
        startedHost().loadBaseline(scope)?.let { (seq, payload) -> mapOf("seq" to seq.toDouble(), "payload" to payload) }
      } catch (error: ConversationCacheException) {
        if (GoatConversationCacheHost.deferral(error) == null) throw error
        null
      }
    }.runOnQueue(moduleScope)

    // One bounded write transaction (crate limits: 8 MiB, p99 <= 20 ms).
    AsyncFunction("saveBaseline") { scope: String, seq: Double, payload: String, essential: Boolean ->
      when (val outcome = startedHost().saveBaseline(scope, seq(seq), payload, essential)) {
        GoatConversationCacheHost.SaveOutcome.Saved -> mapOf("status" to "saved")
        is GoatConversationCacheHost.SaveOutcome.Deferred -> mapOf("status" to "deferred", "reason" to outcome.reason)
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("removeScopes") { scopes: List<String> ->
      startedHost().removeScopes(scopes)
    }.runOnQueue(moduleScope)

    AsyncFunction("listScopes") {
      startedHost().scopes()
    }.runOnQueue(moduleScope)

    // Started this launch: one transaction per 512 scopes. Not started: nothing in this process
    // holds the files, so an earlier launch's files are deleted without opening SQLite.
    AsyncFunction("clear") {
      val started = host
      if (started != null) {
        started.clear()
      } else {
        GoatConversationCacheHost.databaseFiles(directory()).forEach { if (it.exists() && !it.delete()) throw IllegalStateException("cannot delete $it") }
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("status") {
      host?.status()
    }.runOnQueue(moduleScope)
  }
}
