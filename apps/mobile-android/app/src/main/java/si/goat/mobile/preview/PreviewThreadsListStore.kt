package si.goat.mobile.preview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Deterministic preview/demo backing store for [ThreadsListClient].
 *
 * Supplies RN-faithful row metadata (provider, status, worktree, PR repository, lifecycle) for
 * [PreviewGoatCoreClient]'s threads without breaking existing Part A fixture counts, and implements
 * index paging, Priority mark-read / wake acknowledgement, and O(machines) shell summaries.
 */
internal class PreviewThreadsListStore(
    private val workspaceProvider: () -> WorkspaceSnapshot,
    private val loadMorePageAction: suspend () -> CoreActionResult,
    private val updateThreadsAction: ((List<ThreadSummary>) -> List<ThreadSummary>) -> Unit,
    private val archiveThreadAction: suspend (String) -> CoreActionResult = { CoreActionResult.Accepted },
    private val stopThreadRunAction: suspend (String) -> CoreActionResult = { CoreActionResult.Accepted },
    private val clockEpochMs: () -> Long = System::currentTimeMillis,
    initialMetadata: Map<String, ThreadListItemMetadata> = defaultPreviewMetadata(),
    initialDrafts: List<PendingThreadDraft> = emptyList(),
) : ThreadsListClient, ThreadsListActionsClient {

    private val _metadata = MutableStateFlow(initialMetadata)
    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = _metadata.asStateFlow()

    private val _pendingDrafts = MutableStateFlow(initialDrafts)
    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = _pendingDrafts.asStateFlow()

    override suspend fun loadThreadsIndexPage(
        request: ThreadsIndexPageRequest,
    ): CoreValueResult<ThreadsIndexPageResult> {
        val current = workspaceProvider()
        if (current.isOffline) {
            return CoreValueResult.Failure("Offline: cannot load more threads.", isUnavailable = true)
        }
        if (request.searchQuery.isNotBlank()) {
            val envIds = current.hosts.filter { it.isOnline }.map { it.id }
            val matches = PreviewPaletteData.searchMessages(current, envIds, request.searchQuery)
            return CoreValueResult.Success(
                ThreadsIndexPageResult(
                    threads = current.threads,
                    metadataByThreadId = _metadata.value,
                    hasMore = false,
                    hiddenCount = 0,
                    messageMatches = matches,
                ),
            )
        }
        if (current.threadPagination.hasMore && request.limit > 10) {
            loadMorePageAction()
        }
        val updated = workspaceProvider()
        val extraRemaining = if (updated.threadPagination.hasMore) {
            PreviewFixtures.extraThreadsPageTwo.count { extra ->
                (request.environmentId == null || extra.environmentId == request.environmentId) &&
                    (request.projectKey == null || extra.projectName.equals(request.projectKey, ignoreCase = true))
            }
        } else {
            0
        }
        return CoreValueResult.Success(
            ThreadsIndexPageResult(
                threads = updated.threads,
                metadataByThreadId = _metadata.value,
                hasMore = updated.threadPagination.hasMore && extraRemaining > 0,
                hiddenCount = extraRemaining,
            ),
        )
    }

    override suspend fun markThreadsRead(
        threadIds: List<String>,
        visitedAtEpochMs: Long,
    ): CoreActionResult {
        if (workspaceProvider().isOffline) {
            return CoreActionResult.Unavailable("Offline: cannot mark threads read.")
        }
        val targetSet = threadIds.toSet()
        _metadata.update { current ->
            current.toMutableMap().apply {
                for (id in targetSet) {
                    val existing = this[id]
                    if (existing != null) {
                        this[id] = existing.copy(
                            hasUnseenCompletion = false,
                            wokeAtEpochMs = null,
                            lastVisitedAtEpochMs = visitedAtEpochMs,
                        )
                    }
                }
            }
        }
        updateThreadsAction { threads ->
            threads.map { thread ->
                if (thread.id in targetSet) thread.copy(unreadCount = 0) else thread
            }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun acknowledgeThreadWoke(
        threadId: String,
        visitedAtEpochMs: Long,
    ): CoreActionResult = markThreadsRead(listOf(threadId), visitedAtEpochMs)

    override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> {
        val ws = workspaceProvider()
        val meta = _metadata.value
        val byMachine = ws.hosts.associate { host ->
            val hostThreads = ws.threads.filter { it.environmentId == host.id }
            val active = hostThreads.filterNot { it.isArchived }
            val needsYou = active.count { t ->
                val status = meta[t.id]?.status
                t.needsAttention || status == ThreadListStatus.APPROVAL ||
                    status == ThreadListStatus.INPUT || status == ThreadListStatus.REQUEST
            }
            val running = active.count { t ->
                val status = meta[t.id]?.status
                t.isRunning || status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING
            }
            host.id to ThreadsShellMachineCounts(
                machineId = host.id,
                totalCards = hostThreads.size,
                archivedCards = hostThreads.count { it.isArchived },
                runningCards = running,
                needsYouCards = needsYou,
            )
        }
        return CoreValueResult.Success(byMachine)
    }

    override suspend fun settleThread(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot settle thread.")
        val now = clockEpochMs()
        updateMeta(thread) {
            it.copy(
                isSettled = true,
                settledEpochMs = now,
                snoozedUntilEpochMs = null,
                snoozedUntilLabel = null,
                wokeAtEpochMs = null,
                hasUnseenCompletion = false,
            )
        }
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(isPinned = false, unreadCount = 0) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun unsettleThread(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot un-settle thread.")
        updateMeta(thread) { it.copy(isSettled = false, settledEpochMs = null) }
        return CoreActionResult.Accepted
    }

    override suspend fun snoozeThread(
        threadId: String,
        snoozedUntilEpochMs: Long,
        wakeLabel: String?,
    ): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot snooze thread.")
        if (snoozedUntilEpochMs <= clockEpochMs()) {
            return CoreActionResult.Rejected("Choose a date and time in the future.")
        }
        updateMeta(thread) {
            it.copy(
                isSettled = false,
                settledEpochMs = null,
                snoozedUntilEpochMs = snoozedUntilEpochMs,
                snoozedUntilLabel = wakeLabel ?: formatShortSnoozeWake(snoozedUntilEpochMs, clockEpochMs()),
                wokeAtEpochMs = null,
                hasUnseenCompletion = false,
            )
        }
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(isPinned = false) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun unsnoozeThread(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot wake thread.")
        updateMeta(thread) {
            it.copy(snoozedUntilEpochMs = null, snoozedUntilLabel = null, wokeAtEpochMs = null)
        }
        return CoreActionResult.Accepted
    }

    override suspend fun stopThread(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        val result = stopThreadRunAction(threadId)
        if (result == CoreActionResult.Accepted) {
            updateMeta(thread) { it.copy(status = ThreadListStatus.READY) }
        }
        return result
    }

    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        val result = markThreadsRead(listOf(threadId), visitedAtEpochMs)
        if (result == CoreActionResult.Accepted) {
            updateMeta(thread) { it.copy(canMarkUnread = true) }
        }
        return result
    }

    override suspend fun markThreadUnread(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot mark thread unread.")
        updateMeta(thread) { it.copy(hasUnseenCompletion = true, canMarkUnread = false) }
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(unreadCount = maxOf(1, it.unreadCount)) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun renameThread(threadId: String, title: String): CoreActionResult {
        val trimmed = title.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Thread title cannot be empty.")
        if (findThread(threadId) == null) return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot rename thread.")
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(title = trimmed) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun deleteThread(threadId: String): CoreActionResult {
        if (findThread(threadId) == null) return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot delete thread.")
        updateThreadsAction { list -> list.filterNot { it.id == threadId } }
        _metadata.update { it - threadId }
        return CoreActionResult.Accepted
    }

    override suspend fun archiveThread(threadId: String): CoreActionResult = archiveThreadAction(threadId)

    override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot pin thread.")
        updateMeta(thread) {
            it.copy(
                isSettled = false,
                settledEpochMs = null,
                snoozedUntilEpochMs = null,
                snoozedUntilLabel = null,
                pinOrderKey = restoreOrderKey ?: it.pinOrderKey,
            )
        }
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(isPinned = true) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun unpinThread(threadId: String): CoreActionResult {
        if (findThread(threadId) == null) return CoreActionResult.Rejected("Thread not found.")
        if (workspaceProvider().isOffline) return CoreActionResult.Unavailable("Offline: cannot unpin thread.")
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(isPinned = false) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult {
        val threads = workspaceProvider().threads
        val target = threads.find { it.id == threadId } ?: return CoreActionResult.Rejected("Thread not found.")
        val peers = threads.filter { !it.isArchived && it.isPinned == target.isPinned && _metadata.value[it.id]?.isSettled != true }
        val sortedPeers = if (target.isPinned) {
            peers.sortedWith(compareBy<ThreadSummary> { _metadata.value[it.id]?.pinOrderKey ?: "\uFFFF" }.thenByDescending { it.updatedEpochMs })
        } else {
            peers.sortedWith(compareBy<ThreadSummary> { _metadata.value[it.id]?.activeOrderKey ?: "\uFFFF" }.thenByDescending { it.updatedEpochMs })
        }
        val idx = sortedPeers.indexOfFirst { it.id == threadId }
        val swapIdx = if (direction == ThreadMoveDirection.UP) idx - 1 else idx + 1
        if (idx < 0 || swapIdx !in sortedPeers.indices) return CoreActionResult.Accepted
        val reordered = sortedPeers.toMutableList().apply {
            val moved = removeAt(idx)
            add(swapIdx, moved)
        }
        _metadata.update { current ->
            current.toMutableMap().apply {
                reordered.forEachIndexed { orderIdx, peer ->
                    val key = orderIdx.toString().padStart(6, '0')
                    val existing = this[peer.id] ?: ThreadListItemMetadata(peer.id, peer.environmentId)
                    this[peer.id] = if (target.isPinned) existing.copy(pinOrderKey = key) else existing.copy(activeOrderKey = key)
                }
            }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        updateMeta(thread) { it.copy(autoSettleDisabled = !enabled) }
        return CoreActionResult.Accepted
    }

    override suspend fun turnThreadIntoProject(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        val projectTitle = thread.title.trim().take(32).ifEmpty { "project" }
        updateMeta(thread) { it.copy(canTurnIntoProject = false, projectId = "proj-${thread.id}") }
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(projectName = projectTitle) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun regenerateThreadTitle(threadId: String): CoreActionResult {
        val thread = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.")
        val updatedTitle = if (thread.title.endsWith(" (updated)")) thread.title else "${thread.title} (updated)"
        updateThreadsAction { list ->
            list.map { if (it.id == threadId) it.copy(title = updatedTitle) else it }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val source = findThread(threadId) ?: return CoreActionResult.Rejected("Thread not found.") to null
        val forkId = "${source.id}-fork-${clockEpochMs()}"
        val forked = source.copy(
            id = forkId,
            title = "${source.title} (fork)",
            updatedRelativeLabel = "now",
            updatedEpochMs = clockEpochMs(),
            isPinned = false,
            unreadCount = 0,
        )
        val sourceMeta = _metadata.value[source.id] ?: ThreadListItemMetadata(source.id, source.environmentId)
        _metadata.update {
            it + (forkId to sourceMeta.copy(
                threadId = forkId,
                isSettled = false,
                settledEpochMs = null,
                snoozedUntilEpochMs = null,
                snoozedUntilLabel = null,
                worktreePath = if (newWorktree) "~/.goat2/worktrees/$forkId" else sourceMeta.worktreePath,
            ))
        }
        updateThreadsAction { listOf(forked) + it }
        return CoreActionResult.Accepted to forkId
    }

    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult {
        _pendingDrafts.update { list -> list.filterNot { it.key == draftKey } }
        return CoreActionResult.Accepted
    }

    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? = true

    private fun findThread(threadId: String): ThreadSummary? =
        workspaceProvider().threads.find { it.id == threadId }

    private fun updateMeta(thread: ThreadSummary, transform: (ThreadListItemMetadata) -> ThreadListItemMetadata) {
        _metadata.update { current ->
            val existing = current[thread.id] ?: ThreadListItemMetadata(thread.id, thread.environmentId)
            current + (thread.id to transform(existing))
        }
    }

    private fun formatShortSnoozeWake(wakeMs: Long, nowMs: Long): String {
        val minutes = ((wakeMs / 60_000L) - (nowMs / 60_000L)).coerceAtLeast(1L)
        return when {
            minutes < 60L -> "${minutes}m"
            minutes < 24L * 60L -> "${(minutes + 59L) / 60L}h"
            else -> "${(minutes + 24L * 60L - 1L) / (24L * 60L)}d"
        }
    }

    companion object {
        fun defaultPreviewMetadata(): Map<String, ThreadListItemMetadata> = mapOf(
            "thread-m3b" to ThreadListItemMetadata(
                threadId = "thread-m3b",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.APPROVAL,
                hasUnseenCompletion = true,
                providerId = "claude",
                projectId = "proj-goat",
                projectWorkspaceRoot = "~/Developer/goat",
                worktreePath = "~/.goat2/worktrees/goat2_nt_android_a2",
                prRepository = "goat-si/goat",
                prUrl = "https://github.com/goat-si/goat/pull/6423",
            ),
            "thread-pen-relay" to ThreadListItemMetadata(
                threadId = "thread-pen-relay",
                environmentId = "host-cc03-ts",
                status = ThreadListStatus.READY,
                providerId = "codex",
                projectId = "proj-goat",
                projectWorkspaceRoot = "~/Developer/goat",
                prRepository = "goat-si/goat",
                prUrl = "https://github.com/goat-si/goat/pull/6396",
            ),
            "thread-fleet-sync" to ThreadListItemMetadata(
                threadId = "thread-fleet-sync",
                environmentId = "host-cloud-pen",
                status = ThreadListStatus.READY,
                hasUnseenCompletion = true,
                providerId = "gemini",
                projectId = "proj-goat-docs",
                projectWorkspaceRoot = "~/Developer/goat-docs",
            ),
            "thread-fold-layout" to ThreadListItemMetadata(
                threadId = "thread-fold-layout",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.READY,
                isSettled = true,
                providerId = "claude",
                projectId = "proj-goat",
                projectWorkspaceRoot = "~/Developer/goat",
                prRepository = "goat-si/goat",
                prUrl = "https://github.com/goat-si/goat/pull/6312",
                settledEpochMs = 1_700_000_600_000L,
            ),
            "thread-memory-trim" to ThreadListItemMetadata(
                threadId = "thread-memory-trim",
                environmentId = "host-cc03-ts",
                status = ThreadListStatus.READY,
                isSettled = true,
                providerId = "codex",
                projectId = "proj-goat-core",
                projectWorkspaceRoot = "~/Developer/goat-core",
                settledEpochMs = 1_700_000_550_000L,
            ),
        )
    }
}
