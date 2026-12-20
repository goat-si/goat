package expo.modules.goatpenrs.core

import android.util.Log
import si.goat.mobile.platform.SuspensionParticipant
import java.io.File

/**
 * The phone's conversation cache (PRD Part 12 P12-15): the Rust ConversationCache (crates/goat2-client-ffi,
 * goat2-client-cache) in one SQLite file, driven by goat-native-controls' NativeSuspension (ProcessLifecycleOwner) so its
 * connections close whenever the app leaves the foreground, as on iOS, and serving the JS thread persistence
 * (src/connection/conversation-cache.ts).
 *
 * Built when JS first requests thread persistence. Call the work methods on one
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

  fun clear() {
    removeScopes(scopes())
    cache.clearAllKv(cache.generation(), CacheWriteClass.ESSENTIAL)
    cache.clearAllShellCards(cache.generation(), CacheWriteClass.ESSENTIAL)
  }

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
      "walBytes" to stats.walBytes.toDouble(),
      "incompleteCheckpoints" to stats.incompleteCheckpoints.toDouble(),
      "walTruncations" to stats.walTruncations.toDouble(),
    )
  }

  fun getKv(key: String, nowMs: Long?): Map<String, Any>? =
    cache.getKv(cache.generation(), CacheReadClass.REQUIRED, key, nowMs)?.let(::encodeKv)

  fun getKvBatch(keys: List<String>, nowMs: Long?): List<Map<String, Any>> =
    cache.getKvBatch(cache.generation(), CacheReadClass.REQUIRED, keys, nowMs).map(::encodeKv)

  fun listKvPrefix(prefix: String, afterKey: String?, nowMs: Long?, limit: UInt): List<Map<String, Any>> =
    cache.listKvPrefix(cache.generation(), CacheReadClass.REQUIRED, prefix, afterKey, nowMs, limit).map(::encodeKv)

  fun clearKvPrefix(prefix: String, essential: Boolean): SaveOutcome = writeDeferred {
    cache.clearKvPrefix(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      prefix,
    )
  }

  fun clearAllKv(essential: Boolean): SaveOutcome = writeDeferred {
    cache.clearAllKv(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
    )
  }

  fun putKv(
    key: String,
    value: String,
    version: ULong,
    updatedAtMs: Long,
    expiresAtMs: Long?,
    essential: Boolean,
  ): SaveOutcome = writeDeferred {
    cache.putKv(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      FfiCacheKvEntry(key, value.toByteArray(Charsets.UTF_8), version, updatedAtMs, expiresAtMs),
    )
  }

  fun deleteKv(key: String, essential: Boolean): SaveOutcome = writeDeferred {
    cache.deleteKv(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      key,
    )
  }

  fun pruneExpiredKv(nowMs: Long, essential: Boolean): SaveOutcome = writeDeferred {
    cache.pruneExpiredKv(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      nowMs,
    )
  }

  fun upsertShellCards(cards: List<FfiShellCardRecord>, essential: Boolean): SaveOutcome = writeDeferred {
    val kind = if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL
    for (chunk in cards.chunked(512)) {
      cache.upsertShellCards(cache.generation(), kind, chunk)
    }
  }

  fun deleteShellCards(keys: List<FfiCacheShellCardKey>, essential: Boolean): SaveOutcome = writeDeferred {
    val kind = if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL
    for (chunk in keys.chunked(512)) {
      cache.deleteShellCards(cache.generation(), kind, chunk)
    }
  }

  fun syncShellDelta(
    upserts: List<FfiShellCardRecord>,
    deletes: List<FfiCacheShellCardKey>,
    kvPuts: List<FfiCacheKvEntry>,
    kvDeletes: List<String>,
    essential: Boolean,
  ): SaveOutcome = writeDeferred {
    cache.syncShellDelta(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      upserts,
      deletes,
      kvPuts,
      kvDeletes,
    )
  }

  fun clearShellMachine(machineId: String, essential: Boolean): SaveOutcome = writeDeferred {
    cache.clearShellMachine(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
      machineId,
    )
  }

  fun clearAllShellCards(essential: Boolean): SaveOutcome = writeDeferred {
    cache.clearAllShellCards(
      cache.generation(),
      if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL,
    )
  }

  fun queryShellCards(
    filter: FfiCardQueryFilter,
    cursor: FfiCardQueryCursor?,
    limit: UInt,
  ): Map<String, Any> {
    val page = cache.queryCards(cache.generation(), CacheReadClass.REQUIRED, filter, cursor, limit)
    val out = mutableMapOf<String, Any>(
      "cards" to page.cards.map(::encodeCard),
      "hasMore" to page.hasMore,
    )
    page.nextCursor?.let { next ->
      val cursorMap = mutableMapOf<String, Any>(
        "updatedAtMs" to next.updatedAtMs.toDouble(),
        "threadId" to next.threadId,
        "machineId" to next.machineId,
      )
      next.sortRank?.let { cursorMap["sortRank"] = it.toDouble() }
      out["nextCursor"] = cursorMap
    }
    return out
  }

  fun getShellCards(keys: List<FfiCacheShellCardKey>): List<Map<String, Any>> {
    if (keys.isEmpty()) return emptyList()
    val seen = HashSet<String>(keys.size)
    val unique = ArrayList<FfiCacheShellCardKey>(keys.size)
    for (key in keys) {
      if (seen.add("${key.machineId}\u0000${key.threadId}")) {
        unique.add(key)
      }
    }
    val out = ArrayList<Map<String, Any>>(unique.size)
    for (chunk in unique.chunked(512)) {
      val cards = cache.getShellCards(cache.generation(), CacheReadClass.REQUIRED, chunk)
      for (card in cards) {
        out.add(encodeCard(card))
      }
    }
    return out
  }

  fun shellSummary(): Map<String, Any> {
    val summary = cache.shellSummary(cache.generation(), CacheReadClass.REQUIRED)
    return mapOf(
      "totalCards" to summary.totalCards.toDouble(),
      "archivedCards" to summary.archivedCards.toDouble(),
      "totalRunning" to summary.totalRunning.toDouble(),
      "totalNeedsYou" to summary.totalNeedsYou.toDouble(),
      "totalRoots" to summary.totalRoots.toDouble(),
      "machines" to summary.machines.map { m ->
        mapOf(
          "machineId" to m.machineId,
          "totalCards" to m.totalCards.toDouble(),
          "archivedCards" to m.archivedCards.toDouble(),
          "runningCards" to m.runningCards.toDouble(),
          "needsYouCards" to m.needsYouCards.toDouble(),
          "rootCards" to m.rootCards.toDouble(),
          "latestUpdatedAtMs" to m.latestUpdatedAtMs.toDouble(),
        )
      },
      "launchers" to summary.launchers.map { l ->
        mapOf(
          "launcherKey" to l.launcherKey,
          "totalCards" to l.totalCards.toDouble(),
          "runningCards" to l.runningCards.toDouble(),
          "needsYouCards" to l.needsYouCards.toDouble(),
          "unreadCards" to l.unreadCards.toDouble(),
          "liftRunningCards" to l.liftRunningCards.toDouble(),
          "latestUpdatedAtMs" to l.latestUpdatedAtMs.toDouble(),
        )
      },
      "projects" to summary.projects.map { p ->
        mapOf(
          "machineId" to p.machineId,
          "projectId" to p.projectId,
          "rootCards" to p.rootCards.toDouble(),
        )
      },
    )
  }

  private inline fun writeDeferred(block: () -> Unit): SaveOutcome =
    try {
      block()
      SaveOutcome.Saved
    } catch (error: ConversationCacheException) {
      SaveOutcome.Deferred(deferral(error) ?: throw error)
    }

  private fun encodeKv(entry: FfiCacheKvEntry): Map<String, Any> {
    val out = mutableMapOf<String, Any>(
      "key" to entry.key,
      "value" to entry.value.toString(Charsets.UTF_8),
      "version" to entry.version.toDouble(),
      "updatedAtMs" to entry.updatedAtMs.toDouble(),
    )
    entry.expiresAtMs?.let { out["expiresAtMs"] = it.toDouble() }
    return out
  }

  private fun encodeCard(card: FfiShellCardRecord): Map<String, Any> {
    val out = mutableMapOf<String, Any>(
      "machineId" to card.machineId,
      "threadId" to card.threadId,
      "projectId" to card.projectId,
      "title" to card.title,
      "status" to card.status,
      "running" to card.running,
      "needsYou" to card.needsYou,
      "archived" to card.archived,
      "updatedAtMs" to card.updatedAtMs.toDouble(),
      "cardSeq" to card.cardSeq.toDouble(),
      "isRoot" to card.isRoot,
      "priorityFlags" to card.priorityFlags.toDouble(),
    )
    card.parentThreadId?.let { out["parentThreadId"] = it }
    card.launcherKey?.let { out["launcherKey"] = it }
    if (card.payload.isNotEmpty()) {
      out["payload"] = card.payload.toString(Charsets.UTF_8)
    }
    return out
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
