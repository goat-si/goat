package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * Live status reconciliation & bounded stale-merge protection for Threads List / Priority parity
 * with RN (`packages/client-runtime/src/state/threadListPriority.ts:30-63` &
 * `packages/shared/src/threadLaunchState.ts:27-46,120-138`).
 *
 * Solves two real-phone desync bugs without touching `ThreadsListV2Partition.kt` or
 * `LiveGoatCoreClientCardsStore.kt`:
 * 1. Live thread events (`run.started`/`run.finished`) and updated `ThreadCard` parses update
 *    [ThreadSummary.threadStatus] / [ThreadSummary.isRunning] even when cached
 *    [ThreadListItemMetadata.status] lags behind as `READY` or `WAITING`.
 * 2. Out-of-order / stale list snapshots carrying an older `updatedEpochMs` and `READY` cannot
 *    immediately wipe out an active `WORKING`/`WAITING` thread observed at a newer timestamp,
 *    while a bounded wall-clock TTL and reconnect/offline resets guarantee a thread can never
 *    stick in `Working` under clock skew, fenced cards, or host restarts.
 */
internal object ThreadsLiveStatusReconciler {
    private val NEEDS_YOU_STATUSES: Set<ThreadListStatus> = setOf(
        ThreadListStatus.APPROVAL,
        ThreadListStatus.INPUT,
        ThreadListStatus.REQUEST,
        ThreadListStatus.LIMITED,
    )

    private val ACTIVE_WORK_STATUSES: Set<ThreadListStatus> = setOf(
        ThreadListStatus.WORKING,
        ThreadListStatus.WAITING,
    )

    fun resolveLiveRawStatus(
        thread: ThreadSummary,
        meta: ThreadListItemMetadata?,
    ): ThreadListStatus {
        val summaryStatus = thread.threadStatus
        if (meta == null) {
            if (summaryStatus != null) return summaryStatus
            return when {
                thread.needsAttention -> ThreadListStatus.APPROVAL
                thread.isRunning -> ThreadListStatus.WORKING
                else -> ThreadListStatus.READY
            }
        }
        if (summaryStatus != null) {
            if (summaryStatus in NEEDS_YOU_STATUSES) {
                return if (
                    (summaryStatus == ThreadListStatus.APPROVAL || summaryStatus == ThreadListStatus.REQUEST) &&
                    meta.status in NEEDS_YOU_STATUSES &&
                    (meta.status == ThreadListStatus.APPROVAL || meta.status == ThreadListStatus.INPUT)
                ) {
                    meta.status
                } else {
                    summaryStatus
                }
            }
            if (summaryStatus in ACTIVE_WORK_STATUSES) return summaryStatus
            if (thread.isRunning) return ThreadListStatus.WORKING
            if (summaryStatus == ThreadListStatus.FAILED) return ThreadListStatus.FAILED
            return if (thread.needsAttention && meta.status in NEEDS_YOU_STATUSES) {
                meta.status
            } else {
                ThreadListStatus.READY
            }
        }
        if (meta.status == ThreadListStatus.READY) {
            return when {
                thread.needsAttention -> ThreadListStatus.APPROVAL
                thread.isRunning || meta.hasActiveRun -> ThreadListStatus.WORKING
                else -> ThreadListStatus.READY
            }
        }
        return meta.status
    }

    /**
     * Produces synchronized `(threads, metadata)` inputs for `buildThreadListV2Partition`, applying
     * [workingGuard] so stale older-timestamp snapshots never erase active `WORKING`/`WAITING`
     * state and keeping `ThreadListItemMetadata.status` / `hasActiveRun` / `workingDurationLabel`
     * aligned with live `ThreadSummary` updates.
     */
    fun reconcileForProjection(
        threads: List<ThreadSummary>,
        metadata: Map<String, ThreadListItemMetadata>,
        workingGuard: ThreadsLiveWorkingGuard? = null,
        nowEpochMs: Long = 0L,
        isOffline: Boolean = false,
    ): Pair<List<ThreadSummary>, Map<String, ThreadListItemMetadata>> {
        if (isOffline) {
            workingGuard?.clear()
        }
        if (threads.isEmpty()) {
            workingGuard?.pruneTo(emptySet())
            return threads to metadata
        }
        val reconciledThreads = if (workingGuard != null && !isOffline) {
            workingGuard.reconcile(threads, metadata, nowEpochMs)
        } else {
            threads
        }
        var adjustedMeta: MutableMap<String, ThreadListItemMetadata>? = null
        for (thread in reconciledThreads) {
            val existingMeta = metadata[thread.id] ?: continue
            val resolvedStatus = resolveLiveRawStatus(thread, existingMeta)
            val resolvedHasActiveRun = resolvedStatus == ThreadListStatus.WORKING ||
                resolvedStatus == ThreadListStatus.WAITING ||
                thread.isRunning
            val resolvedDuration = if (resolvedStatus in ACTIVE_WORK_STATUSES) {
                thread.workingDurationLabel ?: existingMeta.workingDurationLabel
            } else {
                null
            }
            val resolvedWorkingShelf = when {
                resolvedStatus in ACTIVE_WORK_STATUSES -> true
                existingMeta.status in ACTIVE_WORK_STATUSES -> false
                else -> existingMeta.isWorkingShelfCandidate
            }
            if (
                existingMeta.status != resolvedStatus ||
                existingMeta.hasActiveRun != resolvedHasActiveRun ||
                existingMeta.workingDurationLabel != resolvedDuration ||
                existingMeta.isWorkingShelfCandidate != resolvedWorkingShelf
            ) {
                if (adjustedMeta == null) adjustedMeta = HashMap(metadata)
                adjustedMeta[thread.id] = existingMeta.copy(
                    status = resolvedStatus,
                    hasActiveRun = resolvedHasActiveRun,
                    workingDurationLabel = resolvedDuration,
                    isWorkingShelfCandidate = resolvedWorkingShelf,
                )
            }
        }
        return reconciledThreads to (adjustedMeta ?: metadata)
    }
}

/**
 * Projection-local bounded monotonic live-working guard preventing out-of-order stale list merges
 * (carrying an older `updatedEpochMs` and `READY` status) from clobbering an active `Working` or
 * `Waiting` thread.
 *
 * Safety bounds against permanent stickiness:
 * - Checked ONLY AFTER terminal/closed states (`isArchived`, `isSettled`, `FAILED`, `LIMITED`,
 *   `APPROVAL`, `INPUT`, `REQUEST`).
 * - Equal-or-newer timestamps (including `fenced` cards republished at the same `cardSeq`/timestamp)
 *   clear immediately.
 * - Bounded by [STALE_MERGE_HOLD_TTL_MS] wall-clock TTL so phone-vs-host clock skew never pins a
 *   completed or fenced thread indefinitely.
 * - Cleared on offline / connection-state / host-connectivity transitions in [ThreadsViewModel].
 */
internal class ThreadsLiveWorkingGuard(
    private val staleMergeHoldTtlMs: Long = STALE_MERGE_HOLD_TTL_MS,
) {
    private data class ActiveWorkingRecord(
        val status: ThreadListStatus,
        val updatedEpochMs: Long,
        val recordedAtClockMs: Long,
        val activeRunStartedAtMs: Long?,
        val workingDurationLabel: String?,
    )

    private val activeByThreadId = HashMap<String, ActiveWorkingRecord>()

    @Synchronized
    fun clear() {
        activeByThreadId.clear()
    }

    @Synchronized
    fun reconcile(
        threads: List<ThreadSummary>,
        metadata: Map<String, ThreadListItemMetadata>,
        nowEpochMs: Long,
    ): List<ThreadSummary> {
        val presentIds = HashSet<String>(threads.size)
        var modified: ArrayList<ThreadSummary>? = null
        for (index in threads.indices) {
            val thread = threads[index]
            presentIds.add(thread.id)
            val meta = metadata[thread.id]
            val resolved = ThreadsLiveStatusReconciler.resolveLiveRawStatus(thread, meta)
            val isTerminalOrClosed = thread.isArchived ||
                isThreadSettled(thread, meta) ||
                resolved == ThreadListStatus.FAILED ||
                resolved == ThreadListStatus.LIMITED ||
                resolved == ThreadListStatus.APPROVAL ||
                resolved == ThreadListStatus.INPUT ||
                resolved == ThreadListStatus.REQUEST

            if (isTerminalOrClosed) {
                activeByThreadId.remove(thread.id)
                continue
            }

            if (resolved == ThreadListStatus.WORKING || resolved == ThreadListStatus.WAITING) {
                val prev = activeByThreadId[thread.id]
                val nextUpdated = if (prev != null) maxOf(prev.updatedEpochMs, thread.updatedEpochMs) else thread.updatedEpochMs
                activeByThreadId[thread.id] = ActiveWorkingRecord(
                    status = resolved,
                    updatedEpochMs = nextUpdated,
                    recordedAtClockMs = nowEpochMs,
                    activeRunStartedAtMs = thread.activeRunStartedAtMs ?: prev?.activeRunStartedAtMs,
                    workingDurationLabel = thread.workingDurationLabel ?: prev?.workingDurationLabel,
                )
                continue
            }

            val prev = activeByThreadId[thread.id] ?: continue
            val elapsed = nowEpochMs - prev.recordedAtClockMs
            val withinGraceTtl = nowEpochMs <= 0L || prev.recordedAtClockMs <= 0L || elapsed in 0L..staleMergeHoldTtlMs
            if (thread.updatedEpochMs < prev.updatedEpochMs && withinGraceTtl) {
                val preserved = thread.copy(
                    isRunning = prev.status == ThreadListStatus.WORKING,
                    threadStatus = prev.status,
                    updatedEpochMs = prev.updatedEpochMs,
                    activeRunStartedAtMs = thread.activeRunStartedAtMs ?: prev.activeRunStartedAtMs,
                    workingDurationLabel = thread.workingDurationLabel ?: prev.workingDurationLabel,
                )
                if (modified == null) {
                    modified = ArrayList(threads)
                }
                modified[index] = preserved
            } else {
                activeByThreadId.remove(thread.id)
            }
        }
        pruneTo(presentIds)
        return modified ?: threads
    }

    @Synchronized
    fun pruneTo(presentIds: Set<String>) {
        if (activeByThreadId.isEmpty()) return
        val iterator = activeByThreadId.entries.iterator()
        while (iterator.hasNext()) {
            if (iterator.next().key !in presentIds) iterator.remove()
        }
    }

    companion object {
        const val STALE_MERGE_HOLD_TTL_MS: Long = 8_000L
    }
}
