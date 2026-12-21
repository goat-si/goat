package si.goat.mobile.core.ffi

import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardReceiptState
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

internal data class RustBoardScope(
    val accountGeneration: Long,
    val environmentId: String,
    val machineId: String,
    val boardId: String,
    val epoch: String,
)

internal data class RustBoardApplyResult(
    val revision: Long,
    val applied: Boolean,
    val ignoredReason: String? = null,
)

internal data class RustBoardPatch(
    val boardId: String,
    val epoch: String,
    val revision: Long,
    val highWaterSeq: Long,
    val activeMemberCount: Int,
    val readOnly: Boolean,
    val tombstoned: Boolean,
    val events: List<BoardEvent>,
    val receipts: Map<String, BoardReceiptState>,
    val members: List<BoardMembership>,
    val channels: List<BoardChannel>,
    val plan: BoardPlanView,
)

internal interface RustBoardProjectorHandle : AutoCloseable {
    fun resetSnapshotJson(scope: RustBoardScope, snapshotJson: String): RustBoardPatch?
    fun applyUpdateJson(scope: RustBoardScope, updateJson: String): RustBoardApplyResult?
    fun drainPatch(scope: RustBoardScope, fromRevision: Long): RustBoardPatch?
    fun markRead(scope: RustBoardScope, seq: Long): Boolean
    fun removeScope(scope: RustBoardScope): Boolean
    fun revision(scope: RustBoardScope): Long?
    fun scopeCount(): Int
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
    @Volatile internal var boardProjectorFactoryOverride: (() -> RustBoardProjectorHandle)? = null
    @Volatile internal var shellKvStoreFactoryOverride: ((NativeClientBridge) -> RustShellKvStore?)? = null
    @Volatile internal var threadBaselineStoreFactoryOverride: ((NativeClientBridge) -> RustThreadBaselineStore?)? = null
    @Volatile internal var usageProjectLedgerOverride: ((String, String, String, String, String, Long, String?) -> RustUsageQueueEnvelope?)? = null
    @Volatile internal var usageAggregateFleetOverride: ((String, String?, Long) -> RustUsageQueueEnvelope?)? = null

    internal fun resetForTests() {
        fleetProjectorFactoryOverride = null
        boardProjectorFactoryOverride = null
        shellKvStoreFactoryOverride = null
        threadBaselineStoreFactoryOverride = null
        usageProjectLedgerOverride = null
        usageAggregateFleetOverride = null
    }

    fun createFleetProjector(): RustFleetProjectorHandle? = fleetProjectorFactoryOverride?.invoke()

    fun createBoardProjector(): RustBoardProjectorHandle? = boardProjectorFactoryOverride?.invoke()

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
