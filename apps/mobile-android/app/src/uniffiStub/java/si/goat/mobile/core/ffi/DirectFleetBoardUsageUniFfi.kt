package si.goat.mobile.core.ffi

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
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectFleetBoardUsageUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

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

    fun createFleetProjector(): RustFleetProjectorHandle? = fleetProjectorFactoryOverride?.invoke()

    fun createShellKvStore(bridge: NativeClientBridge): RustShellKvStore? = shellKvStoreFactoryOverride?.invoke(bridge)

    fun createThreadBaselineStore(bridge: NativeClientBridge): RustThreadBaselineStore? =
        threadBaselineStoreFactoryOverride?.invoke(bridge)

    fun usageProjectLedgerJson(
        environmentId: String,
        label: String,
        rawLedgerJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
        fallbackLimitsJson: String? = null,
    ): RustUsageQueueEnvelope? = usageProjectLedgerOverride?.invoke(
        environmentId, label, rawLedgerJson, sinceDay, untilDay, nowEpochMs, fallbackLimitsJson,
    )

    fun usageAggregateFleetJson(
        environmentsJson: String,
        fleetOverviewJson: String?,
        nowEpochMs: Long,
    ): RustUsageQueueEnvelope? = usageAggregateFleetOverride?.invoke(environmentsJson, fleetOverviewJson, nowEpochMs)
}
