package expo.modules.goatpenrs

import android.util.Log
import expo.modules.goatpen.SuspensionParticipant
import expo.modules.goatpenrs.core.CacheQuiesceOutcome
import expo.modules.goatpenrs.core.CacheQuiesceReport
import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.CacheWriteOp
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.ConversationCacheConfig
import expo.modules.goatpenrs.core.ConversationCacheException
import expo.modules.goatpenrs.core.defaultConversationCacheConfig
import java.io.File

/**
 * The phone's conversation cache (PRD Part 12 P12-15): the Rust ConversationCache (crates/goat2-client-ffi,
 * goat2-client-cache) in one SQLite file, driven by goat-pen's NativeSuspension (ProcessLifecycleOwner) so its
 * connections close whenever the app leaves the foreground, as on iOS, and serving the JS thread persistence
 * (src/connection/conversation-cache.ts).
 *
 * Built only when JS starts it, which it does only with mobile.conversationCache = "on". Call the work methods on one
 * thread (GoatConversationCacheModule's executor), never the main thread; NativeSuspension calls the lifecycle methods
 * on its own thread. iOS twin: ios/GoatConversationCacheHost.swift.
 */
class GoatConversationCacheHost(
  val directory: File,
  config: ConversationCacheConfig = defaultConversationCacheConfig(),
) : SuspensionParticipant {
  val cache: ConversationCache

  init {
    // noBackupFilesDir: a cache, never part of a backup.
    if (!directory.isDirectory && !directory.mkdirs()) throw IllegalStateException("cannot create $directory")
    cache = ConversationCache(File(directory, FILE_NAME).path, config)
  }

  /** What a save did. Lifecycle refusals are deferred: the caller keeps the baseline and saves it again later. */
  sealed class SaveOutcome {
    object Saved : SaveOutcome()
    data class Deferred(val reason: String) : SaveOutcome()
  }

  // SuspensionParticipant (NativeSuspension's lifecycle thread). Android has no background task that expires.
  override fun willResignActive() { cache.willResignActive() }
  override fun didEnterBackground() { check(cache.didEnterBackground()) }
  override fun willEnterForeground() { cache.willEnterForeground() }
  override fun didBecomeActive() { cache.didBecomeActive() }
  override val isQuiescent: Boolean
    get() = cache.openConnectionCount() == 0u && cache.activeTransactionCount() == 0u

  /** A close that failed leaves a handle for the life of the process; it cannot be repaired here, so it is logged. */
  private fun check(report: CacheQuiesceReport) {
    if (report.outcome == CacheQuiesceOutcome.CLOSE_FAILED || report.openConnectionsAfter > 0u) {
      Log.w("GoatConversationCache", "${report.outcome} left ${report.openConnectionsAfter} connection(s) open")
    }
  }

  /** The scope's baseline (seq and UTF-8 text), or null when not stored. */
  fun loadBaseline(scope: String): Pair<ULong, String>? {
    val snap = cache.loadScope(cache.generation(), CacheReadClass.REQUIRED, scope) ?: return null
    return snap.cursorSeq to snap.baseline.toString(Charsets.UTF_8)
  }

  /** Replaces the scope's baseline. Essential while the app is leaving the foreground (the background flush). */
  fun saveBaseline(scope: String, seq: ULong, payload: String, essential: Boolean): SaveOutcome =
    try {
      cache.write(
        cache.generation(),
        if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
        CacheWriteOp.ReplaceBaseline(scope, seq, payload.toByteArray(Charsets.UTF_8)),
      )
      SaveOutcome.Saved
    } catch (error: ConversationCacheException) {
      SaveOutcome.Deferred(deferral(error) ?: throw error)
    }

  /** Removes scopes in transactions of at most 512. */
  fun removeScopes(scopes: List<String>) {
    for (chunk in scopes.chunked(512)) {
      cache.writeBatch(cache.generation(), CacheWriteClass.ESSENTIAL, chunk.map { CacheWriteOp.RemoveScope(it) })
    }
  }

  fun scopes(): List<String> = cache.listScopes(cache.generation(), CacheReadClass.REQUIRED)

  fun clear() = removeScopes(scopes())

  fun status(): Map<String, Any> {
    val stats = cache.stats()
    return mapOf(
      "phase" to stats.phase.name.lowercase(),
      "generation" to stats.generation.toDouble(),
      "opened" to stats.opened,
      "openConnections" to stats.openConnections.toDouble(),
      "activeTransactions" to stats.activeTransactions.toDouble(),
      "committedWrites" to stats.committedWrites.toDouble(),
      "txP99Micros" to stats.txP99Micros.toDouble(),
      "closeFailures" to stats.closeFailures.toDouble(),
    )
  }

  companion object {
    const val DIRECTORY_NAME = "goat-conversation-cache"
    const val FILE_NAME = "conversations.sqlite"

    fun databaseFiles(directory: File): List<File> = listOf("", "-wal", "-shm").map { File(directory, FILE_NAME + it) }

    /** Lifecycle refusals: the work is kept and submitted again under a later generation. */
    fun deferral(error: ConversationCacheException): String? = when (error) {
      is ConversationCacheException.Paused -> "paused"
      is ConversationCacheException.Suspended -> "suspended"
      is ConversationCacheException.StaleGeneration -> "stale-generation"
      is ConversationCacheException.Interrupted -> "interrupted"
      is ConversationCacheException.Busy -> "busy"
      else -> null
    }
  }
}
