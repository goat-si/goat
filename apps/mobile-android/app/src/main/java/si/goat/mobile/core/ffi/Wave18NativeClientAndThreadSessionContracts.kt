package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin Wave 18-A (`NativeClientHandle` managed sockets, SQLite v3 root cards, shell
 * summary counts, card sync cursors) and Wave 17-B / 19-C (`ThreadSessionHandle` replayGap /
 * backfill / host-frame routing) contracts shared by `uniffiDirect` and `uniffiStub`.
 */

enum class RustManagedPassthroughMode { NONE, UNHANDLED_ONLY, ALL_NON_PING }

data class RustManagedSocketOptions(
    val passthroughMode: RustManagedPassthroughMode = RustManagedPassthroughMode.NONE,
    val includeSchemaBinary: Boolean = false,
    val autoReplyPing: Boolean = true,
)

data class RustManagedSocketOpenEvent(
    val environmentId: String,
    val socketId: String,
    val generation: Long,
    val attachmentEpoch: Long,
    val path: String,
)

data class RustManagedSocketCloseEvent(
    val environmentId: String,
    val socketId: String,
    val generation: Long,
    val attachmentEpoch: Long,
    val code: Int,
    val reason: String,
    val clean: Boolean,
    val refusalReason: String?,
    val error: String?,
)

data class RustManagedPassthroughFrame(
    val environmentId: String,
    val socketId: String,
    val generation: Long,
    val attachmentEpoch: Long,
    val frameType: String,
    val rawJson: String,
)

interface RustManagedSocketListener {
    fun onOpen(event: RustManagedSocketOpenEvent)
    fun onClose(event: RustManagedSocketCloseEvent)
    fun onPassthroughFrame(frame: RustManagedPassthroughFrame)
}

data class RustManagedSocketInfo(
    val environmentId: String,
    val socketId: String,
    val generation: Long,
    val attachmentEpoch: Long,
    val connected: Boolean,
    val path: String,
    val closeCode: Int?,
    val closeReason: String?,
    val clean: Boolean?,
    val refusalReason: String?,
    val error: String?,
    val includeSchemaBinary: Boolean = false,
)

data class RustCardQueryCursor(
    val updatedAtMs: Long,
    val threadId: String,
    val machineId: String,
    val sortRank: Int? = null,
)

data class RustRootCardsPageQuery(
    val environmentId: String? = null,
    val projectKey: String? = null,
    val parentThreadId: String? = null,
    val launcherKey: String? = null,
    val rootOnly: Boolean? = true,
    val priorityOnly: Boolean? = null,
    val needsYou: Boolean? = null,
    val running: Boolean? = null,
    val archived: Boolean? = false,
    val search: String? = null,
    val cursor: RustCardQueryCursor? = null,
    val limit: Int = 60,
)

data class RustShellCardV3Record(
    val machineId: String,
    val threadId: String,
    val projectId: String,
    val parentThreadId: String?,
    val title: String,
    val status: String,
    val running: Boolean,
    val needsYou: Boolean,
    val archived: Boolean,
    val updatedAtMs: Long,
    val cardSeq: Long,
    val payload: ByteArray,
    val launcherKey: String? = null,
    val isRoot: Boolean = true,
    val priorityFlags: Int = 0,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RustShellCardV3Record) return false
        return machineId == other.machineId && threadId == other.threadId &&
            projectId == other.projectId && parentThreadId == other.parentThreadId &&
            title == other.title && status == other.status && running == other.running &&
            needsYou == other.needsYou && archived == other.archived &&
            updatedAtMs == other.updatedAtMs && cardSeq == other.cardSeq &&
            payload.contentEquals(other.payload) && launcherKey == other.launcherKey &&
            isRoot == other.isRoot && priorityFlags == other.priorityFlags
    }

    override fun hashCode(): Int {
        var result = machineId.hashCode()
        result = 31 * result + threadId.hashCode()
        result = 31 * result + updatedAtMs.hashCode()
        result = 31 * result + cardSeq.hashCode()
        result = 31 * result + payload.contentHashCode()
        return result
    }
}

data class RustShellCardsPage(
    val cards: List<RustShellCardV3Record>,
    val nextCursor: RustCardQueryCursor?,
    val hasMore: Boolean,
)

data class RustMachineCardSummary(
    val machineId: String,
    val totalCards: Long,
    val archivedCards: Long,
    val runningCards: Long,
    val needsYouCards: Long,
    val latestUpdatedAtMs: Long,
    val rootCards: Long = 0L,
)

data class RustLauncherCardSummary(
    val launcherKey: String,
    val totalCards: Long,
    val runningCards: Long,
    val needsYouCards: Long,
    val unreadCards: Long,
    val liftRunningCards: Long,
    val latestUpdatedAtMs: Long,
)

data class RustProjectRootSummary(
    val machineId: String,
    val projectId: String,
    val rootCards: Long,
)

data class RustShellSummaryCounts(
    val totalCards: Long,
    val archivedCards: Long,
    val totalRunning: Long,
    val totalNeedsYou: Long,
    val machines: List<RustMachineCardSummary>,
    val totalRoots: Long = 0L,
    val launchers: List<RustLauncherCardSummary> = emptyList(),
    val projects: List<RustProjectRootSummary> = emptyList(),
)

// ---- ThreadSessionHandle Contracts (Wave 17-B + Wave 19-C) ----

data class RustBackfillMachineRef(val nodeId: String, val name: String)

data class RustReplayGap(
    val fromSeq: Long,
    val toSeq: Long,
    val omittedCount: Long,
    val cursorEpoch: String,
    val cursorSeq: Long,
)

data class RustThreadBackfillState(
    val environmentId: String,
    val threadId: String,
    val cursorEpoch: String,
    val cursorSeq: Long,
    val replayGap: RustReplayGap?,
    val inFlightReqId: String?,
    val lastError: String?,
    val hasOlder: Boolean,
)

data class RustHistoryBackfillCommand(
    val reqId: String,
    val threadId: String,
    val machine: RustBackfillMachineRef?,
    val fromSeq: Long,
    val beforeSeq: Long,
    val limit: Int,
    val maxBytes: Int?,
    val wireJson: String,
)

data class RustHistoryBackfillApplyResult(
    val applied: Boolean,
    val threadId: String,
    val reqId: String,
    val lineCount: Int,
    val hasMore: Boolean,
    val nextBeforeSeq: Long?,
    val replayGap: RustReplayGap?,
    val hasOlder: Boolean,
)

data class RustSessionDeltaPacket(
    val environmentId: String,
    val threadId: String,
    val deltas: List<String>,
    val totalBytes: Long,
    val coalesceWindowMs: Long,
)

data class RustSessionCoalesceDecision(
    val flushed: RustSessionDeltaPacket?,
    val nextFlushAtMs: Long?,
    val effectiveWindowMs: Long,
)

data class RustThreadSessionMemoryEviction(
    val evictedThreadIds: List<String>,
    val retainedSessionCount: Int,
    val freedBufferedBytes: Long,
)

data class RustThreadSessionStats(
    val openSessions: Int,
    val deltasIn: Long,
    val packetsFlushed: Long,
    val memoryEvictions: Long,
)

data class RustActivityHandleStats(
    val listenerFailures: Long,
    val pendingChanges: Long,
    val revision: Long,
    val itemCount: Int,
    val openSessions: Int,
)

/**
 * Pure-Kotlin binding for Rust `ThreadSessionHandle` (`thread_session_ffi/handle.rs`).
 */
interface RustThreadSessionBinding : AutoCloseable {
    fun setActiveSurface(surface: NativeClientSurface)
    fun openThreadSession(environmentId: String, threadId: String, nowMs: Long): Boolean
    fun closeThreadSession(environmentId: String, threadId: String): Boolean
    fun applyThreadCaughtUpJson(environmentId: String, caughtUpJson: String): RustThreadBackfillState
    fun replayGapState(environmentId: String, threadId: String): RustThreadBackfillState?
    fun beginHistoryBackfill(
        environmentId: String,
        threadId: String,
        reqId: String,
        machine: RustBackfillMachineRef?,
        limit: Int,
        maxBytes: Int?,
    ): RustHistoryBackfillCommand
    fun applyHistoryBackfillJson(environmentId: String, backfillJson: String): RustHistoryBackfillApplyResult
    fun failHistoryBackfill(environmentId: String, threadId: String, reqId: String, errorMessage: String): Boolean
    fun reconcilePageReadWithReplayGap(
        environmentId: String,
        threadId: String,
        requestedBeforeSeq: Long?,
        lineSeqs: List<Long>,
        hasMore: Boolean,
        isInternal: Boolean,
    ): RustThreadBackfillState?
    fun noteThreadWindowEvicted(
        environmentId: String,
        threadId: String,
        oldestRetainedSeq: Long,
    ): RustThreadBackfillState?
    fun clearReplayGap(environmentId: String, threadId: String): Boolean
    fun routeHostFrameJson(environmentId: String, rawJson: String): RustNormalizedHostFrame
    fun enqueueSessionDelta(
        environmentId: String,
        threadId: String,
        delta: String,
        nowMs: Long,
    ): RustSessionCoalesceDecision
    fun flushDueSessionDeltas(nowMs: Long): List<RustSessionDeltaPacket>
    fun nextSessionFlushDeadlineMs(): Long?
    fun evictSessionsOnMemoryWarning(keepActiveSurface: Boolean): RustThreadSessionMemoryEviction
    fun sessionStats(): RustThreadSessionStats
    fun handleStats(): RustActivityHandleStats
    override fun close() = Unit
}
