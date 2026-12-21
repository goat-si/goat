package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiBackfillMachineRef
import expo.modules.goatpenrs.core.FfiHistoryBackfillApplyResult
import expo.modules.goatpenrs.core.FfiHistoryBackfillCommand
import expo.modules.goatpenrs.core.FfiReplayGap
import expo.modules.goatpenrs.core.FfiSessionDeltaPacket
import expo.modules.goatpenrs.core.FfiThreadBackfillState
import expo.modules.goatpenrs.core.ThreadSessionHandle

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for Rust
 * `ThreadSessionHandle` (`crates/goat2-client-ffi/src/thread_session_ffi/handle.rs`),
 * covering latest-first `replayGap` / `history_backfill` (`R-17B`), exhaustive 85-`HostFrame`
 * `route_host_frame_json` (`R-19C`), and delta coalescing / eviction.
 */
internal object DirectThreadSessionUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun create(): RustThreadSessionBinding? =
        try {
            DirectThreadSessionBinding(ThreadSessionHandle(), ownsHandle = true)
        } catch (_: LinkageError) {
            null
        }

    fun wrap(rawHandle: Any?): RustThreadSessionBinding? = when (rawHandle) {
        is RustThreadSessionBinding -> rawHandle
        is ThreadSessionHandle -> DirectThreadSessionBinding(rawHandle, ownsHandle = false)
        else -> null
    }
}

private class DirectThreadSessionBinding(
    private val handle: ThreadSessionHandle,
    private val ownsHandle: Boolean,
) : RustThreadSessionBinding {
    override fun setActiveSurface(surface: NativeClientSurface) {
        handle.setActiveSurface(DirectNativeClientMappers.toFfiSurface(surface))
    }

    override fun openThreadSession(environmentId: String, threadId: String, nowMs: Long): Boolean =
        handle.openThreadSession(environmentId, threadId, nowMs.coerceAtLeast(0L).toULong())

    override fun closeThreadSession(environmentId: String, threadId: String): Boolean =
        handle.closeThreadSession(environmentId, threadId)

    override fun applyThreadCaughtUpJson(environmentId: String, caughtUpJson: String): RustThreadBackfillState =
        handle.applyThreadCaughtUpJson(environmentId, caughtUpJson).toDomain()

    override fun replayGapState(environmentId: String, threadId: String): RustThreadBackfillState? =
        handle.replayGapState(environmentId, threadId)?.toDomain()

    override fun beginHistoryBackfill(
        environmentId: String,
        threadId: String,
        reqId: String,
        machine: RustBackfillMachineRef?,
        limit: Int,
        maxBytes: Int?,
    ): RustHistoryBackfillCommand = handle.beginHistoryBackfill(
        environmentId = environmentId,
        threadId = threadId,
        reqId = reqId,
        machine = machine?.let { FfiBackfillMachineRef(nodeId = it.nodeId, name = it.name) },
        limit = limit.coerceAtLeast(0).toUInt(),
        maxBytes = maxBytes?.coerceAtLeast(0)?.toUInt(),
    ).toDomain()

    override fun applyHistoryBackfillJson(
        environmentId: String,
        backfillJson: String,
    ): RustHistoryBackfillApplyResult = handle.applyHistoryBackfillJson(environmentId, backfillJson).toDomain()

    override fun failHistoryBackfill(
        environmentId: String,
        threadId: String,
        reqId: String,
        errorMessage: String,
    ): Boolean = handle.failHistoryBackfill(environmentId, threadId, reqId, errorMessage)

    override fun reconcilePageReadWithReplayGap(
        environmentId: String,
        threadId: String,
        requestedBeforeSeq: Long?,
        lineSeqs: List<Long>,
        hasMore: Boolean,
        isInternal: Boolean,
    ): RustThreadBackfillState? = handle.reconcilePageReadWithReplayGap(
        environmentId = environmentId,
        threadId = threadId,
        requestedBeforeSeq = requestedBeforeSeq?.coerceAtLeast(0L)?.toULong(),
        lineSeqs = lineSeqs.map { it.coerceAtLeast(0L).toULong() },
        hasMore = hasMore,
        isInternal = isInternal,
    )?.toDomain()

    override fun noteThreadWindowEvicted(
        environmentId: String,
        threadId: String,
        oldestRetainedSeq: Long,
    ): RustThreadBackfillState? = handle.noteThreadWindowEvicted(
        environmentId = environmentId,
        threadId = threadId,
        oldestRetainedSeq = oldestRetainedSeq.coerceAtLeast(0L).toULong(),
    )?.toDomain()

    override fun clearReplayGap(environmentId: String, threadId: String): Boolean =
        handle.clearReplayGap(environmentId, threadId)

    override fun routeHostFrameJson(environmentId: String, rawJson: String): RustNormalizedHostFrame =
        DirectWave19RoutingAndDeliveryMappers.mapHostFrame(handle.routeHostFrameJson(environmentId, rawJson))

    override fun enqueueSessionDelta(
        environmentId: String,
        threadId: String,
        delta: String,
        nowMs: Long,
    ): RustSessionCoalesceDecision {
        val raw = handle.enqueueSessionDelta(environmentId, threadId, delta, nowMs.coerceAtLeast(0L).toULong())
        return RustSessionCoalesceDecision(
            flushed = raw.flushed?.toDomain(),
            nextFlushAtMs = raw.nextFlushAtMs?.toLong(),
            effectiveWindowMs = raw.effectiveWindowMs.toLong(),
        )
    }

    override fun flushDueSessionDeltas(nowMs: Long): List<RustSessionDeltaPacket> =
        handle.flushDueSessionDeltas(nowMs.coerceAtLeast(0L).toULong()).map { it.toDomain() }

    override fun nextSessionFlushDeadlineMs(): Long? =
        handle.nextSessionFlushDeadlineMs()?.toLong()

    override fun evictSessionsOnMemoryWarning(keepActiveSurface: Boolean): RustThreadSessionMemoryEviction {
        val raw = handle.evictSessionsOnMemoryWarning(keepActiveSurface)
        return RustThreadSessionMemoryEviction(
            evictedThreadIds = raw.evictedThreadIds,
            retainedSessionCount = raw.retainedSessionCount.toInt(),
            freedBufferedBytes = raw.freedBufferedBytes.toLong(),
        )
    }

    override fun sessionStats(): RustThreadSessionStats {
        val raw = handle.sessionStats()
        return RustThreadSessionStats(
            openSessions = raw.openSessions.toInt(),
            deltasIn = raw.deltasIn.toLong(),
            packetsFlushed = raw.packetsFlushed.toLong(),
            memoryEvictions = raw.memoryEvictions.toLong(),
        )
    }

    override fun handleStats(): RustActivityHandleStats {
        val raw = handle.handleStats()
        return RustActivityHandleStats(
            listenerFailures = raw.listenerFailures.toLong(),
            pendingChanges = raw.pendingChanges.toLong(),
            revision = raw.revision.toLong(),
            itemCount = raw.itemCount.toInt(),
            openSessions = raw.openSessions.toInt(),
        )
    }

    override fun close() {
        if (ownsHandle) {
            runCatching { handle.close() }
        }
    }

    private fun FfiReplayGap.toDomain(): RustReplayGap = RustReplayGap(
        fromSeq = fromSeq.toLong(),
        toSeq = toSeq.toLong(),
        omittedCount = omittedCount.toLong(),
        cursorEpoch = cursorEpoch,
        cursorSeq = cursorSeq.toLong(),
    )

    private fun FfiThreadBackfillState.toDomain(): RustThreadBackfillState = RustThreadBackfillState(
        environmentId = environmentId,
        threadId = threadId,
        cursorEpoch = cursorEpoch,
        cursorSeq = cursorSeq.toLong(),
        replayGap = replayGap?.toDomain(),
        inFlightReqId = inFlightReqId,
        lastError = lastError,
        hasOlder = hasOlder,
    )

    private fun FfiHistoryBackfillCommand.toDomain(): RustHistoryBackfillCommand = RustHistoryBackfillCommand(
        reqId = reqId,
        threadId = threadId,
        machine = machine?.let { RustBackfillMachineRef(it.nodeId, it.name) },
        fromSeq = fromSeq.toLong(),
        beforeSeq = beforeSeq.toLong(),
        limit = limit.toInt(),
        maxBytes = maxBytes?.toInt(),
        wireJson = wireJson,
    )

    private fun FfiHistoryBackfillApplyResult.toDomain(): RustHistoryBackfillApplyResult = RustHistoryBackfillApplyResult(
        applied = applied,
        threadId = threadId,
        reqId = reqId,
        lineCount = lineCount.toInt(),
        hasMore = hasMore,
        nextBeforeSeq = nextBeforeSeq?.toLong(),
        replayGap = replayGap?.toDomain(),
        hasOlder = hasOlder,
    )

    private fun FfiSessionDeltaPacket.toDomain(): RustSessionDeltaPacket = RustSessionDeltaPacket(
        environmentId = environmentId,
        threadId = threadId,
        deltas = deltas,
        totalBytes = totalBytes.toLong(),
        coalesceWindowMs = coalesceWindowMs.toLong(),
    )
}
