package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheShellHandle
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.FfiKvDurability
import expo.modules.goatpenrs.core.FfiKvWrite
import expo.modules.goatpenrs.core.FleetProjectorHandle
import expo.modules.goatpenrs.core.NativeClientHandle
import expo.modules.goatpenrs.core.usageAggregateFleetJson as nativeUsageAggregateFleetJson
import expo.modules.goatpenrs.core.usageProjectLedgerJson as nativeUsageProjectLedgerJson
import si.goat.mobile.features.usage.RustUsageQueueEnvelope

internal data class RustFleetApplyOutcome(
    val handled: Boolean,
    val suppressed: Boolean,
    val changedCount: Int,
    val totalMachines: Int,
    val filteredJson: String?,
)

internal data class RustFleetProjectorStats(
    val framesIn: Long,
    val framesSuppressed: Long,
    val machinesTracked: Long,
    val dirtyEmitted: Long,
)

internal interface RustFleetProjectorHandle : AutoCloseable {
    fun applyFrameJson(frameJson: String): RustFleetApplyOutcome
    fun reset()
    fun stats(): RustFleetProjectorStats
    override fun close() = Unit
}

internal interface RustShellKvStore {
    fun get(namespace: String, key: String, nowMs: Long): String?
    fun getEntry(namespace: String, key: String, nowMs: Long): Pair<String, Long>? =
        get(namespace, key, nowMs)?.let { it to nowMs }
    fun set(namespace: String, key: String, value: String, ttlMs: Long, nowMs: Long): Boolean
    fun delete(namespace: String, key: String): Boolean
    fun prefixKeys(namespace: String, prefix: String, nowMs: Long): List<String>
}

internal interface RustThreadBaselineStore {
    fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean = true): Pair<Long, String>?
    fun saveThreadBaselineJson(
        environmentId: String,
        threadId: String,
        seq: Long,
        rawPageJson: String,
        essential: Boolean = false,
    ): Long?
}

/**
 * Direct compile-time UniFFI adapters (zero reflection, 100% R8-safe) for Beta 13 Wave A4 & B3:
 * - `FleetProjectorHandle` (`fleet_ffi.rs`)
 * - `usage_project_ledger_json` & `usage_aggregate_fleet_json` (`usage_queue.rs`)
 * - `CacheShellHandle` KV (`shell-store.sqlite`, 7-day TTL)
 * - `ConversationCache` thread baselines (`conversations.sqlite`)
 */
internal object DirectFleetBoardUsageUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    @Volatile internal var fleetProjectorFactoryOverride: (() -> RustFleetProjectorHandle)? = null
    @Volatile internal var shellKvStoreFactoryOverride: ((NativeClientBridge) -> RustShellKvStore?)? = null
    @Volatile internal var threadBaselineStoreFactoryOverride: ((NativeClientBridge) -> RustThreadBaselineStore?)? = null
    @Volatile internal var usageProjectLedgerOverride: ((String, String, String, String, String, Long, String?) -> RustUsageQueueEnvelope?)? = null
    @Volatile internal var usageAggregateFleetOverride: ((String, String?, Long) -> RustUsageQueueEnvelope?)? = null

    internal fun resetForTests() {
        fleetProjectorFactoryOverride = null
        shellKvStoreFactoryOverride = null
        threadBaselineStoreFactoryOverride = null
        usageProjectLedgerOverride = null
        usageAggregateFleetOverride = null
    }

    fun createFleetProjector(): RustFleetProjectorHandle? {
        fleetProjectorFactoryOverride?.let { return it() }
        return try {
            DirectFleetProjectorAdapter(FleetProjectorHandle())
        } catch (_: LinkageError) {
            null
        }
    }

    fun createShellKvStore(bridge: NativeClientBridge): RustShellKvStore? {
        shellKvStoreFactoryOverride?.let { return it(bridge) }
        val nativeHandle = (bridge as? UniFFINativeClientBridge)?.rawHandle as? NativeClientHandle ?: return null
        return try {
            DirectShellKvStoreAdapter(nativeHandle.shellCache())
        } catch (_: Throwable) {
            null
        }
    }

    fun createThreadBaselineStore(bridge: NativeClientBridge): RustThreadBaselineStore? {
        threadBaselineStoreFactoryOverride?.let { return it(bridge) }
        val nativeHandle = (bridge as? UniFFINativeClientBridge)?.rawHandle as? NativeClientHandle ?: return null
        return try {
            DirectThreadBaselineStoreAdapter(nativeHandle.conversationCache())
        } catch (_: Throwable) {
            null
        }
    }

    fun usageProjectLedgerJson(
        environmentId: String,
        label: String,
        rawLedgerJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
        fallbackLimitsJson: String? = null,
    ): RustUsageQueueEnvelope? {
        usageProjectLedgerOverride?.let {
            return it(environmentId, label, rawLedgerJson, sinceDay, untilDay, nowEpochMs, fallbackLimitsJson)
        }
        return try {
            val env = nativeUsageProjectLedgerJson(
                environmentId, label, rawLedgerJson, sinceDay, untilDay, nowEpochMs, fallbackLimitsJson,
            )
            RustUsageQueueEnvelope(env.schemaVersion, env.kind, env.payloadJson)
        } catch (_: Throwable) {
            null
        }
    }

    fun usageAggregateFleetJson(
        environmentsJson: String,
        fleetOverviewJson: String?,
        nowEpochMs: Long,
    ): RustUsageQueueEnvelope? {
        usageAggregateFleetOverride?.let { return it(environmentsJson, fleetOverviewJson, nowEpochMs) }
        return try {
            val env = nativeUsageAggregateFleetJson(environmentsJson, fleetOverviewJson, nowEpochMs)
            RustUsageQueueEnvelope(env.schemaVersion, env.kind, env.payloadJson)
        } catch (_: Throwable) {
            null
        }
    }
}

private class DirectFleetProjectorAdapter(
    private val handle: FleetProjectorHandle,
) : RustFleetProjectorHandle {
    override fun applyFrameJson(frameJson: String): RustFleetApplyOutcome {
        val out = handle.applyFrameJson(frameJson)
        return RustFleetApplyOutcome(
            handled = out.handled,
            suppressed = out.suppressed,
            changedCount = out.changedCount.toInt(),
            totalMachines = out.totalMachines.toInt(),
            filteredJson = out.filteredJson,
        )
    }

    override fun reset() = handle.reset()

    override fun stats(): RustFleetProjectorStats {
        val s = handle.stats()
        return RustFleetProjectorStats(
            framesIn = s.framesIn.toLong(),
            framesSuppressed = s.framesSuppressed.toLong(),
            machinesTracked = s.machinesTracked.toLong(),
            dirtyEmitted = s.dirtyEmitted.toLong(),
        )
    }

    override fun close() {
        runCatching { handle.close() }
    }
}

private class DirectShellKvStoreAdapter(
    private val shell: CacheShellHandle,
) : RustShellKvStore {
    override fun get(namespace: String, key: String, nowMs: Long): String? =
        getEntry(namespace, key, nowMs)?.first

    override fun getEntry(namespace: String, key: String, nowMs: Long): Pair<String, Long>? =
        runCatching {
            shell.kvGet(shell.generation(), CacheReadClass.REQUIRED, namespace, key, nowMs)
                ?.let { it.value to it.updatedAtMs }
        }.getOrNull()

    override fun set(namespace: String, key: String, value: String, ttlMs: Long, nowMs: Long): Boolean =
        runCatching {
            val expiresAt = if (ttlMs > 0L) nowMs + ttlMs else null
            shell.kvSet(
                shell.generation(),
                CacheWriteClass.OPTIONAL,
                FfiKvWrite(
                    namespace = namespace,
                    key = key,
                    value = value,
                    durability = FfiKvDurability.DURABLE,
                    expiresAtMs = expiresAt,
                    updatedAtMs = nowMs,
                ),
            )
            true
        }.getOrDefault(false)

    override fun delete(namespace: String, key: String): Boolean =
        runCatching {
            shell.kvDelete(shell.generation(), CacheWriteClass.OPTIONAL, namespace, key)
        }.getOrDefault(false)

    override fun prefixKeys(namespace: String, prefix: String, nowMs: Long): List<String> =
        runCatching {
            shell.kvPrefixScan(shell.generation(), CacheReadClass.REQUIRED, namespace, prefix, null, nowMs)
                .map { it.key }
                .sorted()
        }.getOrDefault(emptyList())
}

private class DirectThreadBaselineStoreAdapter(
    private val cache: ConversationCache,
) : RustThreadBaselineStore {
    override fun loadThreadBaselineJson(
        environmentId: String,
        threadId: String,
        required: Boolean,
    ): Pair<Long, String>? {
        val env = environmentId.trim()
        val tid = threadId.trim()
        if (env.isEmpty() || tid.isEmpty()) return null
        return runCatching {
            val kind = if (required) CacheReadClass.REQUIRED else CacheReadClass.SPECULATIVE
            val scope = cache.loadThreadBaseline(cache.generation(), kind, env, tid) ?: return@runCatching null
            val raw = scope.baseline.toString(Charsets.UTF_8)
            if (raw.isBlank()) null else scope.baselineSeq.toLong() to raw
        }.getOrNull()
    }

    override fun saveThreadBaselineJson(
        environmentId: String,
        threadId: String,
        seq: Long,
        rawPageJson: String,
        essential: Boolean,
    ): Long? {
        val env = environmentId.trim()
        val tid = threadId.trim()
        if (env.isEmpty() || tid.isEmpty() || seq < 0L || rawPageJson.isBlank()) return null
        return runCatching {
            val kind = if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL
            val receipt = cache.saveThreadBaseline(
                cache.generation(),
                kind,
                env,
                tid,
                seq.toULong(),
                rawPageJson.toByteArray(Charsets.UTF_8),
            )
            receipt.generation.toLong()
        }.getOrNull()
    }
}
