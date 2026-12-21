package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.BoardProjectorHandle
import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheShellHandle
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.FfiBoardAuthor
import expo.modules.goatpenrs.core.FfiBoardDeliveryState
import expo.modules.goatpenrs.core.FfiBoardEventKind
import expo.modules.goatpenrs.core.FfiBoardMembershipOrigin
import expo.modules.goatpenrs.core.FfiBoardPatch
import expo.modules.goatpenrs.core.FfiBoardScope
import expo.modules.goatpenrs.core.FfiKvDurability
import expo.modules.goatpenrs.core.FfiKvWrite
import expo.modules.goatpenrs.core.FleetProjectorHandle
import expo.modules.goatpenrs.core.NativeClientHandle
import expo.modules.goatpenrs.core.usageAggregateFleetJson as nativeUsageAggregateFleetJson
import expo.modules.goatpenrs.core.usageProjectLedgerJson as nativeUsageProjectLedgerJson
import java.util.Locale
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardMemberOrigin
import si.goat.mobile.features.threads.board.BoardMemberStatus
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.BoardOutcomeStatus
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.advanceBoardReceipt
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
 * Direct compile-time UniFFI adapters (zero reflection, 100% R8-safe) for Beta 13 Wave A4 & B3:
 * - `FleetProjectorHandle` (`fleet_ffi.rs`)
 * - `BoardProjectorHandle` (`board_ffi.rs`)
 * - `usage_project_ledger_json` & `usage_aggregate_fleet_json` (`usage_queue.rs`)
 * - `CacheShellHandle` KV (`shell-store.sqlite`, 7-day TTL)
 * - `ConversationCache` thread baselines (`conversations.sqlite`)
 */
internal object DirectFleetBoardUsageUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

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

    fun createFleetProjector(): RustFleetProjectorHandle? {
        fleetProjectorFactoryOverride?.let { return it() }
        return try {
            DirectFleetProjectorAdapter(FleetProjectorHandle())
        } catch (_: LinkageError) {
            null
        }
    }

    fun createBoardProjector(): RustBoardProjectorHandle? {
        boardProjectorFactoryOverride?.let { return it() }
        return try {
            DirectBoardProjectorAdapter(BoardProjectorHandle())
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

private class DirectBoardProjectorAdapter(
    private val handle: BoardProjectorHandle,
) : RustBoardProjectorHandle {
    private fun RustBoardScope.toFfi() = FfiBoardScope(
        accountGeneration = accountGeneration.coerceAtLeast(0L).toULong(),
        environmentId = environmentId,
        machineId = machineId,
        boardId = boardId,
        epoch = epoch,
    )

    override fun resetSnapshotJson(scope: RustBoardScope, snapshotJson: String): RustBoardPatch? =
        runCatching { handle.resetSnapshotJson(scope.toFfi(), snapshotJson).toDomain() }.getOrNull()

    override fun applyUpdateJson(scope: RustBoardScope, updateJson: String): RustBoardApplyResult? =
        runCatching {
            val r = handle.applyUpdateJson(scope.toFfi(), updateJson)
            RustBoardApplyResult(r.revision.toLong(), r.applied, r.ignored?.name?.lowercase(Locale.US))
        }.getOrNull()

    override fun drainPatch(scope: RustBoardScope, fromRevision: Long): RustBoardPatch? =
        runCatching {
            handle.drainPatch(scope.toFfi(), fromRevision.coerceAtLeast(0L).toULong())?.toDomain()
        }.getOrNull()

    override fun markRead(scope: RustBoardScope, seq: Long): Boolean =
        runCatching { handle.markRead(scope.toFfi(), seq.coerceAtLeast(0L).toULong()) }.getOrDefault(false)

    override fun removeScope(scope: RustBoardScope): Boolean =
        runCatching { handle.removeScope(scope.toFfi()) }.getOrDefault(false)

    override fun revision(scope: RustBoardScope): Long? =
        runCatching { handle.revision(scope.toFfi())?.toLong() }.getOrNull()

    override fun scopeCount(): Int =
        runCatching { handle.scopeCount().toInt() }.getOrDefault(0)

    override fun close() {
        runCatching { handle.close() }
    }

    private fun FfiBoardPatch.toDomain(): RustBoardPatch {
        val mappedReceipts = LinkedHashMap<String, BoardReceiptState>()
        for (r in receipts) {
            val state = when (r.state) {
                FfiBoardDeliveryState.POSTED -> BoardReceiptState.POSTED
                FfiBoardDeliveryState.QUEUED -> BoardReceiptState.QUEUED
                FfiBoardDeliveryState.ACCEPTED -> BoardReceiptState.ACCEPTED
                FfiBoardDeliveryState.READ -> BoardReceiptState.READ
                FfiBoardDeliveryState.RESOLVED -> BoardReceiptState.RESOLVED
            }
            mappedReceipts[r.eventId] = advanceBoardReceipt(mappedReceipts[r.eventId], state)
        }
        val mappedEvents = events.map { ev ->
            BoardEvent(
                seq = ev.seq.toLong(),
                eventId = ev.eventId,
                author = when (val a = ev.author) {
                    is FfiBoardAuthor.Person -> BoardAuthor.Person
                    is FfiBoardAuthor.Member -> BoardAuthor.Member(a.memberId)
                    is FfiBoardAuthor.System -> BoardAuthor.System
                },
                kind = when (ev.kind) {
                    is FfiBoardEventKind.Instruction -> BoardEventKind.INSTRUCTION
                    is FfiBoardEventKind.Ask -> BoardEventKind.ASK
                    is FfiBoardEventKind.Answer -> BoardEventKind.ANSWER
                    is FfiBoardEventKind.Progress -> BoardEventKind.PROGRESS
                    is FfiBoardEventKind.Done -> BoardEventKind.DONE
                    is FfiBoardEventKind.Blocked -> BoardEventKind.BLOCKED
                    is FfiBoardEventKind.Emergency -> BoardEventKind.EMERGENCY
                    is FfiBoardEventKind.DecisionRef -> BoardEventKind.DECISION_REF
                    is FfiBoardEventKind.System -> BoardEventKind.SYSTEM
                    is FfiBoardEventKind.Other -> BoardEventKind.OTHER
                },
                text = ev.text,
                urgent = ev.urgent,
                rootEventId = ev.rootEventId,
                replyTo = ev.replyTo,
                channel = ev.channel,
                createdAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(ev.createdAt) ?: 0L,
            )
        }.sortedBy { it.seq }
        val mappedMembers = members.map { m ->
            BoardMembership(
                memberId = m.memberId,
                active = m.active,
                threadKey = m.threadKey,
                origin = when (m.origin) {
                    FfiBoardMembershipOrigin.OWNER -> BoardMemberOrigin.OWNER
                    FfiBoardMembershipOrigin.IMPLICIT_CHILD -> BoardMemberOrigin.IMPLICIT_CHILD
                    FfiBoardMembershipOrigin.EXPLICIT_JOIN -> BoardMemberOrigin.EXPLICIT_JOIN
                },
                alias = m.alias,
                hostName = m.hostName,
                channels = m.channels,
                status = when (m.status?.lowercase(Locale.US)) {
                    "working" -> BoardMemberStatus.WORKING
                    "waiting" -> BoardMemberStatus.WAITING
                    "done" -> BoardMemberStatus.DONE
                    "muted" -> BoardMemberStatus.MUTED
                    else -> null
                },
                muted = m.muted,
                lastReadSeq = m.lastReadSeq.toLong(),
            )
        }
        val mappedChannels = channels.filterNot { it.archived }.map { c ->
            BoardChannel(
                name = c.name,
                createdAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(c.createdAt) ?: 0L,
            )
        }
        val mappedOutcomes = outcomes.map { o ->
            BoardOutcome(
                id = o.id,
                text = o.text,
                index = o.index.toInt(),
                status = when (o.status.lowercase(Locale.US)) {
                    "needs_you" -> BoardOutcomeStatus.NEEDS_YOU
                    "working" -> BoardOutcomeStatus.WORKING
                    "done" -> BoardOutcomeStatus.DONE
                    "waiting" -> BoardOutcomeStatus.WAITING
                    else -> null
                },
                latestSeq = o.latestSeq?.toLong(),
                channel = o.channel,
                members = o.members,
                hostNames = o.hostNames,
            )
        }
        val planView = BoardPlanView(
            goal = summary.goal?.let { BoardGoal(it.title, it.line) },
            revision = summary.planRevision?.toLong() ?: 0L,
            readOnly = summary.readOnly,
            tombstoned = summary.tombstoned,
            outcomes = mappedOutcomes,
        )
        return RustBoardPatch(
            boardId = summary.boardId,
            epoch = summary.epoch,
            revision = revision.toLong(),
            highWaterSeq = summary.highWaterSeq.toLong(),
            activeMemberCount = summary.activeCount.toInt(),
            readOnly = summary.readOnly,
            tombstoned = summary.tombstoned,
            events = mappedEvents,
            receipts = mappedReceipts,
            members = mappedMembers,
            channels = mappedChannels,
            plan = planView,
        )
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
