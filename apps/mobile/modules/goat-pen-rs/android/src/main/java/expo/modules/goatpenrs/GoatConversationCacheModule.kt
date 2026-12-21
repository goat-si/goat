package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.NativeSuspension
import android.content.ComponentCallbacks2
import android.content.res.Configuration
import java.util.concurrent.RejectedExecutionException
import expo.modules.goatpenrs.core.ConversationCacheException
import expo.modules.goatpenrs.core.FfiCardQueryCursor
import expo.modules.goatpenrs.core.FfiCardQueryFilter
import expo.modules.goatpenrs.core.FfiCacheKvEntry
import expo.modules.goatpenrs.core.FfiCacheShellCardKey
import expo.modules.goatpenrs.core.FfiShellCardRecord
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
    if (!value.isFinite() || value < 0.0 || value > 9_007_199_254_740_991.0 || value != Math.rint(value)) {
      throw IllegalArgumentException("invalid seq")
    }
    return value.toLong().toULong()
  }

  private fun signedTimestamp(value: Double): Long {
    if (!value.isFinite() || value < -9_007_199_254_740_991.0 || value > 9_007_199_254_740_991.0 || value != Math.rint(value)) {
      throw IllegalArgumentException("invalid timestamp")
    }
    return value.toLong()
  }

  private fun optionalTimestamp(value: Double?): Long? = value?.let(::signedTimestamp)

  private fun boundedLimit(value: Int, maxValue: Int): UInt {
    if (value < 1) throw IllegalArgumentException("invalid limit")
    return minOf(value, maxValue).toUInt()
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

    AsyncFunction("trimMemory") {
      val report = host?.cache?.trimMemory()
      if (report == null) {
        mapOf("ran" to false, "closedReaders" to 0.0, "vacuumedPages" to 0.0, "walBytesBefore" to 0.0, "walBytesAfter" to 0.0)
      } else {
        mapOf(
          "ran" to report.ran,
          "closedReaders" to report.closedReaders.toDouble(),
          "vacuumedPages" to report.vacuumedPages.toDouble(),
          "walBytesBefore" to report.walBytesBefore.toDouble(),
          "walBytesAfter" to report.walBytesAfter.toDouble(),
        )
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("getKv") { key: String, nowMs: Double? ->
      val validatedNow = optionalTimestamp(nowMs)
      try {
        startedHost().getKv(key, validatedNow)
      } catch (error: ConversationCacheException) {
        if (GoatConversationCacheHost.deferral(error) == null) throw error
        null
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("getKvBatch") { keys: List<String>, nowMs: Double? ->
      val validatedNow = optionalTimestamp(nowMs)
      try {
        startedHost().getKvBatch(keys, validatedNow)
      } catch (error: ConversationCacheException) {
        if (GoatConversationCacheHost.deferral(error) == null) throw error
        emptyList<Map<String, Any>>()
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("listKvPrefix") { prefix: String, afterKey: String?, nowMs: Double?, limit: Int ->
      val validatedNow = optionalTimestamp(nowMs)
      val validatedLimit = boundedLimit(limit, 1_024)
      try {
        startedHost().listKvPrefix(prefix, afterKey, validatedNow, validatedLimit)
      } catch (error: ConversationCacheException) {
        if (GoatConversationCacheHost.deferral(error) == null) throw error
        emptyList<Map<String, Any>>()
      }
    }.runOnQueue(moduleScope)

    AsyncFunction("putKv") { key: String, value: String, version: Double, updatedAtMs: Double, expiresAtMs: Double?, essential: Boolean ->
      encodeOutcome(
        startedHost().putKv(
          key,
          value,
          seq(version),
          signedTimestamp(updatedAtMs),
          optionalTimestamp(expiresAtMs),
          essential,
        ),
      )
    }.runOnQueue(moduleScope)

    AsyncFunction("deleteKv") { key: String, essential: Boolean ->
      encodeOutcome(startedHost().deleteKv(key, essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("pruneExpiredKv") { nowMs: Double, essential: Boolean ->
      encodeOutcome(startedHost().pruneExpiredKv(signedTimestamp(nowMs), essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("clearKvPrefix") { prefix: String, essential: Boolean ->
      encodeOutcome(startedHost().clearKvPrefix(prefix, essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("clearAllKv") { essential: Boolean ->
      encodeOutcome(startedHost().clearAllKv(essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("upsertShellCards") { cards: List<Map<String, Any?>>, essential: Boolean ->
      encodeOutcome(startedHost().upsertShellCards(cards.map(::decodeCard), essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("deleteShellCards") { keys: List<Map<String, Any?>>, essential: Boolean ->
      encodeOutcome(startedHost().deleteShellCards(keys.map(::decodeCardKey), essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("syncShellDelta") { upserts: List<Map<String, Any?>>, deletes: List<Map<String, Any?>>, kvPuts: List<Map<String, Any?>>, kvDeletes: List<String>, essential: Boolean ->
      encodeOutcome(
        startedHost().syncShellDelta(
          upserts.map(::decodeCard),
          deletes.map(::decodeCardKey),
          kvPuts.map(::decodeKvEntry),
          kvDeletes,
          essential,
        ),
      )
    }.runOnQueue(moduleScope)

    AsyncFunction("clearShellMachine") { machineId: String, essential: Boolean ->
      encodeOutcome(startedHost().clearShellMachine(machineId, essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("clearAllShellCards") { essential: Boolean ->
      encodeOutcome(startedHost().clearAllShellCards(essential))
    }.runOnQueue(moduleScope)

    AsyncFunction("queryShellCards") { filter: Map<String, Any?>, cursor: Map<String, Any?>?, limit: Int ->
      startedHost().queryShellCards(decodeFilter(filter), cursor?.let(::decodeCursor), boundedLimit(limit, 256))
    }.runOnQueue(moduleScope)

    AsyncFunction("getShellCards") { keys: List<Map<String, Any?>> ->
      startedHost().getShellCards(keys.map(::decodeCardKey))
    }.runOnQueue(moduleScope)

    AsyncFunction("shellSummary") {
      startedHost().shellSummary()
    }.runOnQueue(moduleScope)
  }

  private fun encodeOutcome(outcome: GoatConversationCacheHost.SaveOutcome): Map<String, Any> = when (outcome) {
    GoatConversationCacheHost.SaveOutcome.Saved -> mapOf("status" to "saved")
    is GoatConversationCacheHost.SaveOutcome.Deferred -> mapOf("status" to "deferred", "reason" to outcome.reason)
  }

  private fun decodeCard(raw: Map<String, Any?>): FfiShellCardRecord {
    val machineId = raw["machineId"] as? String ?: throw IllegalArgumentException("missing machineId")
    val threadId = raw["threadId"] as? String ?: throw IllegalArgumentException("missing threadId")
    val projectId = raw["projectId"] as? String ?: throw IllegalArgumentException("missing projectId")
    val title = raw["title"] as? String ?: throw IllegalArgumentException("missing title")
    val status = raw["status"] as? String ?: throw IllegalArgumentException("missing status")
    val updatedAtMs = signedTimestamp((raw["updatedAtMs"] as? Number)?.toDouble() ?: 0.0)
    val cardSeq = seq((raw["cardSeq"] as? Number)?.toDouble() ?: 0.0)
    val payload = (raw["payload"] as? String)?.toByteArray(Charsets.UTF_8) ?: ByteArray(0)
    val priorityFlags = (raw["priorityFlags"] as? Number)?.toDouble()
      ?.takeIf { it.isFinite() && it >= 0.0 && it <= UInt.MAX_VALUE.toDouble() }
      ?.toLong()
      ?.toUInt()
      ?: 0u
    return FfiShellCardRecord(
      machineId = machineId,
      threadId = threadId,
      projectId = projectId,
      parentThreadId = raw["parentThreadId"] as? String,
      title = title,
      status = status,
      running = (raw["running"] as? Boolean) ?: false,
      needsYou = (raw["needsYou"] as? Boolean) ?: false,
      archived = (raw["archived"] as? Boolean) ?: false,
      updatedAtMs = updatedAtMs,
      cardSeq = cardSeq,
      payload = payload,
      launcherKey = raw["launcherKey"] as? String,
      isRoot = (raw["isRoot"] as? Boolean) ?: true,
      priorityFlags = priorityFlags,
    )
  }

  private fun decodeCardKey(raw: Map<String, Any?>): FfiCacheShellCardKey {
    val machineId = raw["machineId"] as? String ?: throw IllegalArgumentException("missing machineId")
    val threadId = raw["threadId"] as? String ?: throw IllegalArgumentException("missing threadId")
    return FfiCacheShellCardKey(machineId, threadId)
  }

  private fun decodeKvEntry(raw: Map<String, Any?>): FfiCacheKvEntry {
    val key = raw["key"] as? String ?: throw IllegalArgumentException("missing kv key")
    val value = raw["value"] as? String ?: throw IllegalArgumentException("missing kv value")
    val version = seq((raw["version"] as? Number)?.toDouble() ?: 1.0)
    val updatedAtMs = signedTimestamp((raw["updatedAtMs"] as? Number)?.toDouble() ?: 0.0)
    val expiresAtMs = optionalTimestamp((raw["expiresAtMs"] as? Number)?.toDouble())
    return FfiCacheKvEntry(key, value.toByteArray(Charsets.UTF_8), version, updatedAtMs, expiresAtMs)
  }

  private fun decodeFilter(raw: Map<String, Any?>): FfiCardQueryFilter = FfiCardQueryFilter(
    machineId = raw["machineId"] as? String,
    projectId = raw["projectId"] as? String,
    parentThreadId = raw["parentThreadId"] as? String,
    needsYou = raw["needsYou"] as? Boolean,
    running = raw["running"] as? Boolean,
    searchQuery = raw["searchQuery"] as? String,
    archived = raw["archived"] as? Boolean,
    rootOnly = raw["rootOnly"] as? Boolean,
    priorityOnly = raw["priorityOnly"] as? Boolean,
    launcherKey = raw["launcherKey"] as? String,
  )

  private fun decodeCursor(raw: Map<String, Any?>): FfiCardQueryCursor? {
    val threadId = raw["threadId"] as? String ?: return null
    val machineId = raw["machineId"] as? String ?: return null
    val updatedAtMs = signedTimestamp((raw["updatedAtMs"] as? Number)?.toDouble() ?: 0.0)
    val sortRank = (raw["sortRank"] as? Number)?.toDouble()
      ?.takeIf { it.isFinite() && it >= 0.0 && it <= UByte.MAX_VALUE.toDouble() }
      ?.toInt()
      ?.toUByte()
    return FfiCardQueryCursor(updatedAtMs, threadId, machineId, sortRank)
  }
}
