package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadsViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadsListV2ViewModelTest {

    @Test
    fun collapsingSettledShelfResetsSettledPagingAndHonorsPreferencesLoaded() =
        runTest(UnconfinedTestDispatcher()) {
            val settledThreads = (1..15).map { idx ->
                ThreadSummary(
                    id = "s-$idx",
                    title = "Settled task $idx",
                    projectName = "goat",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "${idx}h",
                    environmentId = "host-mac-lan",
                    updatedEpochMs = 1_000_000L - idx * 1_000L,
                )
            }
            val meta = settledThreads.associate {
                it.id to ThreadListItemMetadata(
                    threadId = it.id,
                    environmentId = "host-mac-lan",
                    isSettled = true,
                    settledEpochMs = it.updatedEpochMs,
                )
            }
            val fakeClient = FakeThreadsListCoreClient(
                base = PreviewGoatCoreClient(),
                threads = settledThreads,
                metadata = meta,
                hasMore = false,
            )
            val storage = InMemoryFleetKeyValueStore()
            val filterStore = ThreadsFilterStore(storage, initialPreferencesLoaded = false)
            val vm = ThreadsViewModel(
                coreClient = fakeClient,
                scope = backgroundScope,
                filterStore = filterStore,
            )

            // While preferences are still loading, shelf header is disabled and toggle is ignored.
            val loadingShelf = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ShelfHeader>().single()
            assertTrue(loadingShelf.disabled)
            assertFalse(loadingShelf.expanded)
            vm.toggleSettledShelf()
            assertFalse(vm.uiState.value.settledShelfExpanded)

            // Once preferences load, expanding Settled reveals 10 rows and Show more (5).
            filterStore.setPreferencesLoaded(true)
            vm.toggleSettledShelf()
            assertTrue(vm.uiState.value.settledShelfExpanded)
            assertEquals(10, vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().size)
            assertEquals(5 to null, vm.uiState.value.paging.run { step to left })

            // Loading page 2 shows all 15 rows and Show less.
            vm.loadMore()
            assertEquals(15, vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().size)
            assertTrue(vm.uiState.value.paging.canShowLess)

            // R5-05: Collapsing Settled resets settled paging back to initial 10.
            vm.toggleSettledShelf()
            assertFalse(vm.uiState.value.settledShelfExpanded)
            vm.toggleSettledShelf()
            assertTrue(vm.uiState.value.settledShelfExpanded)
            assertEquals(10, vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().size)
            assertEquals(5 to null, vm.uiState.value.paging.run { step to left })
            assertFalse(vm.uiState.value.paging.canShowLess)
        }

    @Test
    fun pagingShowsLoadingAndLoadFailedRetryThenRecovers() = runTest(UnconfinedTestDispatcher()) {
        val gate = CompletableDeferred<CoreValueResult<ThreadsIndexPageResult>>()
        val fakeClient = FakeThreadsListCoreClient(
            base = PreviewGoatCoreClient(),
            hasMore = true,
            pageHandler = { gate.await() },
        )
        val vm = ThreadsViewModel(coreClient = fakeClient, scope = backgroundScope)

        // Start loadMore -> enters Loading state.
        vm.loadMore()
        assertTrue(vm.uiState.value.paging.run { canLoadMore && isLoading })
        assertTrue(vm.uiState.value.paging.isLoading)

        // Complete with failure -> enters "Load failed · Retry".
        gate.complete(CoreValueResult.Failure("Timeout", isUnavailable = false))
        assertTrue(vm.uiState.value.paging.run { canLoadMore && isFailed })
        assertTrue(vm.uiState.value.paging.isFailed)

        // Retry succeeds -> clears failed state and hides footer when hasMore becomes false.
        fakeClient.pageHandler = {
            CoreValueResult.Success(
                ThreadsIndexPageResult(
                    threads = fakeClient.workspace.value.threads,
                    hasMore = false,
                    hiddenCount = 0,
                ),
            )
        }
        vm.loadMore()
        assertFalse(vm.uiState.value.paging.isFailed)
        assertFalse(vm.uiState.value.paging.isLoading)
        assertFalse(vm.uiState.value.paging.canLoadMore)
    }

    @Test
    fun priorityActionsUseSeamAndHideWhenSeamMissing() = runTest(UnconfinedTestDispatcher()) {
        // Preview client implements ThreadsListClient -> Priority header exposes menu and Mark all as read works.
        val preview = PreviewGoatCoreClient()
        val previewVm = ThreadsViewModel(coreClient = preview, scope = backgroundScope)
        val priorityHeader = previewVm.uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.PriorityHeader>()
            .single()
        assertTrue(priorityHeader.hasPrioritySeam)
        assertTrue(priorityHeader.canMarkAllRead)

        previewVm.markAllPriorityRead()
        // Unread-only thread-fleet-sync leaves Priority, which is then empty. The pinned thread-m3b (APPROVAL) stands in
        // Pinned at the top all along and keeps its status.
        val afterMarkAll = previewVm.uiState.value.listItems
        assertTrue(afterMarkAll.none { it is ThreadListV2Entry.PriorityHeader })
        assertEquals(ThreadListV2Entry.PinnedHeader(), afterMarkAll.first())
        val pinnedRow = afterMarkAll.filterIsInstance<ThreadListV2Entry.ThreadRow>().single { it.thread.id == "thread-m3b" }
        assertTrue(pinnedRow.isPinned)
        assertEquals(ThreadListStatus.APPROVAL, pinnedRow.status)

        // Unbound client does NOT implement ThreadsListClient -> hasPrioritySeam is false.
        val unboundVm = ThreadsViewModel(coreClient = UnboundGoatCoreClient(), scope = backgroundScope)
        assertFalse(unboundVm.uiState.value.hasPrioritySeam)
    }

    @Test
    fun pullRefreshTracksIsRefreshingAndCallsRefreshWorkspace() = runTest(UnconfinedTestDispatcher()) {
        val gate = CompletableDeferred<CoreActionResult>()
        var refreshCalls = 0
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base, ThreadsListClient by base {
            override suspend fun refreshWorkspace(): CoreActionResult {
                refreshCalls++
                return gate.await()
            }
        }
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        assertFalse(vm.uiState.value.isRefreshing)

        vm.pullRefresh()
        assertTrue(vm.uiState.value.isRefreshing)
        assertEquals(1, refreshCalls)

        gate.complete(CoreActionResult.Accepted)
        assertFalse(vm.uiState.value.isRefreshing)
    }

    private class FakeThreadsListCoreClient(
        private val base: PreviewGoatCoreClient,
        threads: List<ThreadSummary> = base.workspace.value.threads,
        metadata: Map<String, ThreadListItemMetadata> = base.threadsListMetadata.value,
        hasMore: Boolean = true,
        var pageHandler: suspend (ThreadsIndexPageRequest) -> CoreValueResult<ThreadsIndexPageResult> = {
            CoreValueResult.Success(
                ThreadsIndexPageResult(threads = threads, hasMore = false, hiddenCount = 0),
            )
        },
    ) : GoatCoreClient by base, ThreadsListClient {
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(
                threads = threads,
                threadPagination = ThreadPageCursor(
                    nextCursor = if (hasMore) "cursor-2" else null,
                    hasMore = hasMore,
                ),
            ),
        )
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> =
            MutableStateFlow(metadata)
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> =
            MutableStateFlow(emptyList())

        override suspend fun loadThreadsIndexPage(
            request: ThreadsIndexPageRequest,
        ): CoreValueResult<ThreadsIndexPageResult> = pageHandler(request)

        override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) =
            CoreActionResult.Accepted

        override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) =
            CoreActionResult.Accepted

        override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> =
            CoreValueResult.Success(emptyMap())
    }
}
