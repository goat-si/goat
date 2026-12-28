package si.goat.mobile.ui.features.threads

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2ShelfKind
import si.goat.mobile.features.threads.list.ThreadsViewModel

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class ThreadsViewModelTest {

    @Test
    fun threadsFiltersPinPriorityAndPaginationFollowRnRules() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)

        // Active list excludes archived threads by default and groups Priority + Threads divider (RN HomeScreen.tsx).
        assertEquals(3, vm.uiState.value.flatThreads.size)
        assertEquals(2, vm.uiState.value.availableProjects.size)
        assertTrue(vm.uiState.value.listItems.any { it is ThreadListV2Entry.PriorityHeader })
        assertTrue(vm.uiState.value.listItems.any { it is ThreadListV2Entry.ThreadsDivider })

        // Machine filter + project filter + reset + search
        vm.selectMachine("host-cc03-ts")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.first().id)

        vm.resetThreadFilters()
        assertEquals(3, vm.uiState.value.flatThreads.size)

        vm.selectProject("goat-docs")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-fleet-sync", vm.uiState.value.flatThreads.first().id)

        vm.resetThreadFilters()
        vm.openSearch()
        vm.updateSearchQuery("backoff")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.first().id)
        vm.cancelSearch()
        assertEquals(3, vm.uiState.value.flatThreads.size)

        // Reverse state: Pin / Unpin updates pinned flag
        vm.togglePin("thread-pen-relay")
        assertTrue(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)
        vm.togglePin("thread-pen-relay")
        assertFalse(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)

        // R5-05: Index pagination starts with Show more (2), then loads page 2 settled threads.
        assertTrue(vm.uiState.value.hasMorePages)
        assertEquals(2 to null, vm.uiState.value.paging.run { step to left })
        val countBefore = vm.uiState.value.allThreads.size
        vm.loadMore()
        assertFalse(vm.uiState.value.hasMorePages)
        assertTrue(vm.uiState.value.allThreads.size > countBefore)
        assertTrue(
            vm.uiState.value.listItems.any {
                it is ThreadListV2Entry.ShelfHeader && it.kind == ThreadListV2ShelfKind.SETTLED
            },
        )
    }
}
