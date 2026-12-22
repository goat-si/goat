package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * Live status reconciliation & stale-merge protection for Threads List / Priority parity with RN
 * (`packages/client-runtime/src/state/threadListPriority.ts:30-63` &
 * `packages/shared/src/threadLaunchState.ts:27-46,120-138`).
 *
 * Solves two real-phone desync bugs without touching `ThreadsListV2Partition.kt` or
 * `LiveGoatCoreClientCardsStore.kt`:
 * 1. Live thread events (`run.started`/`run.finished`) and updated `ThreadCard` parses update
 *    [ThreadSummary.threadStatus] / [ThreadSummary.isRunning] even when cached
 *    [ThreadListItemMetadata.status] lags behind as `READY` or `WAITING`.
 * 2. Out-of-order / stale list snapshots carrying an older `updatedEpochMs` and `READY` cannot
 *    silently wipe out an active `WORKING` thread observed at a newer timestamp.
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
            // Wire-parsed `ThreadSummary` or live thread-event update is authoritative over stale
            // `meta.status`, while preserving specific needs-you sub-kinds (`INPUT`/`REQUEST`/`LIMITED`)
            // when both agree the thread needs human attention.
            if (summaryStatus in NEEDS_YOU_STATUSES) {
                return if (summaryStatus == ThreadListStatus.APPROVAL && meta.status in NEEDS_YOU_STATUSES) {
                    meta.status
                } else {
                    summaryStatus
                }
            }
            if (summaryStatus in ACTIVE_WORK_STATUSES) return summaryStatus
            if (thread.isRunning) return ThreadListStatus.WORKING
            if (summaryStatus == ThreadListStatus.FAILED) return ThreadListStatus.FAILED
            // `summaryStatus == READY` and `!thread.isRunning`: live run settled or card is idle.
            return if (thread.needsAttention && meta.status in NEEDS_YOU_STATUSES) {
                meta.status
            } else {
                ThreadListStatus.READY
            }
        }
        // Synthetic fixtures where `ThreadSummary.threadStatus == null`: preserve explicit non-READY
        // metadata while never letting stale `READY` metadata hide live `isRunning` / `hasActiveRun`.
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
     * [workingGuard] so stale older-timestamp snapshots never erase active `WORKING` state and
     * keeping `ThreadListItemMetadata.status` / `hasActiveRun` / `workingDurationLabel` aligned
     * with live `ThreadSummary` updates.
     */
    fun reconcileForProjection(
        threads: List<ThreadSummary>,
        metadata: Map<String, ThreadListItemMetadata>,
        workingGuard: ThreadsLiveWorkingGuard? = null,
    ): Pair<List<ThreadSummary>, Map<String, ThreadListItemMetadata>> {
        if (threads.isEmpty()) {
            workingGuard?.pruneTo(emptySet())
            return threads to metadata
        }
        val reconciledThreads = if (workingGuard != null) {
            workingGuard.reconcile(threads, metadata)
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
 * Projection-local monotonic live-working guard preventing stale list merges (carrying an older
 * `updatedEpochMs` and `READY` status) from clobbering an active `Working` thread until a newer
 * snapshot (`updatedEpochMs >= observedWorkingUpdatedMs`) or explicit attention/failure/settlement
 * arrives.
 */
internal class ThreadsLiveWorkingGuard {
    private data class ActiveWorkingRecord(
        val status: ThreadListStatus,
        val updatedEpochMs: Long,
        val activeRunStartedAtMs: Long?,
        val workingDurationLabel: String?,
    )

    private val activeByThreadId = HashMap<String, ActiveWorkingRecord>()

    fun reconcile(
        threads: List<ThreadSummary>,
        metadata: Map<String, ThreadListItemMetadata>,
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

            if (resolved == ThreadListStatus.WORKING || resolved == ThreadListStatus.WAITING) {
                val prev = activeByThreadId[thread.id]
                val nextUpdated = if (prev != null) maxOf(prev.updatedEpochMs, thread.updatedEpochMs) else thread.updatedEpochMs
                activeByThreadId[thread.id] = ActiveWorkingRecord(
                    status = resolved,
                    updatedEpochMs = nextUpdated,
                    activeRunStartedAtMs = thread.activeRunStartedAtMs ?: prev?.activeRunStartedAtMs,
                    workingDurationLabel = thread.workingDurationLabel ?: prev?.workingDurationLabel,
                )
                continue
            }

            if (isTerminalOrClosed) {
                activeByThreadId.remove(thread.id)
                continue
            }

            val prev = activeByThreadId[thread.id] ?: continue
            if (thread.updatedEpochMs < prev.updatedEpochMs) {
                // Stale older snapshot trying to overwrite an active Working/Waiting thread -> hold live status.
                val preserved = thread.copy(
                    isRunning = true,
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
                // Newer or equal snapshot explicitly reported READY -> clear guard cleanly.
                activeByThreadId.remove(thread.id)
            }
        }
        pruneTo(presentIds)
        return modified ?: threads
    }

    fun pruneTo(presentIds: Set<String>) {
        if (activeByThreadId.isEmpty()) return
        val iterator = activeByThreadId.entries.iterator()
        while (iterator.hasNext()) {
            if (iterator.next().key !in presentIds) iterator.remove()
        }
    }
}
