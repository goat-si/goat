package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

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
    initialMetadata: Map<String, ThreadListItemMetadata> = defaultPreviewMetadata(),
    initialDrafts: List<PendingThreadDraft> = emptyList(),
) : ThreadsListClient {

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
