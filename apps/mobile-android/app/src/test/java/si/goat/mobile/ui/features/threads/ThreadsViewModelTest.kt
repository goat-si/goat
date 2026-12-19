package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadsViewModelTest {

    @Test
    fun threadsGroupingFiltersPinArchiveReverseStatesAndPagination() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)

        // Active excludes archived by default; grouped by project
        assertEquals(ThreadGroupingMode.BY_PROJECT, vm.uiState.value.groupingMode)
        assertEquals(3, vm.uiState.value.flatThreads.size)
        assertEquals(2, vm.uiState.value.projectGroups.size)

        // Flat mode + OwnedAgentsOnly + Machine filter + Search
        vm.setGroupingMode(ThreadGroupingMode.FLAT)
        vm.toggleOwnedAgentsOnly()
        assertEquals(2, vm.uiState.value.flatThreads.size)

        vm.selectMachine("cc-03 (Linux Builder)")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.first().id)

        vm.resetFilters()
        vm.updateSearchQuery("backoff")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.first().id)
        vm.resetFilters()

        // Reverse state: Pin / Unpin updates pinned flag
        vm.togglePin("thread-pen-relay")
        assertTrue(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)
        vm.togglePin("thread-pen-relay")
        assertFalse(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)

        // Regression (P2 #8): Archiving a pinned thread and pressing Undo restores BOTH archive & pin!
        val pinnedThread = vm.uiState.value.flatThreads.first { it.id == "thread-m3b" }
        assertTrue(pinnedThread.isPinned)
        vm.setArchived(pinnedThread, archived = true)
        assertFalse(vm.uiState.value.flatThreads.any { it.id == "thread-m3b" })
        assertNotNull(vm.uiState.value.undoArchive)

        vm.setStatusFilter(ThreadStatusFilter.ARCHIVED)
        val archivedView = vm.uiState.value.flatThreads.first { it.id == "thread-m3b" }
        assertTrue(archivedView.isArchived)
        assertFalse(archivedView.isPinned)

        vm.undoLastArchiveChange()
        assertNull(vm.uiState.value.undoArchive)
        vm.setStatusFilter(ThreadStatusFilter.ACTIVE)
        val restored = vm.uiState.value.flatThreads.first { it.id == "thread-m3b" }
        assertFalse(restored.isArchived)
        assertTrue(restored.isPinned)

        // Keyset pagination loadMore appends page 2 and clears hasMorePages
        assertTrue(vm.uiState.value.hasMorePages)
        val countBefore = vm.uiState.value.allThreads.size
        vm.loadMore()
        assertFalse(vm.uiState.value.hasMorePages)
        assertTrue(vm.uiState.value.allThreads.size > countBefore)
    }
}
