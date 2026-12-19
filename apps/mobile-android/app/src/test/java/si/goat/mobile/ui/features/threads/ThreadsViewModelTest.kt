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
    fun threadsFiltersPinArchiveUndoAndPaginationFollowRnRules() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)

        // Active list excludes archived threads by default (RN HomeScreen.tsx).
        assertEquals(3, vm.uiState.value.flatThreads.size)
        assertEquals(2, vm.uiState.value.availableProjects.size)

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

        // Archiving a pinned thread and pressing Undo restores BOTH archive & pin
        val pinnedThread = vm.uiState.value.flatThreads.first { it.id == "thread-m3b" }
        assertTrue(pinnedThread.isPinned)
        vm.setArchived(pinnedThread, archived = true)
        assertFalse(vm.uiState.value.flatThreads.any { it.id == "thread-m3b" })
        assertNotNull(vm.uiState.value.undoArchive)

        vm.undoLastArchiveChange()
        assertNull(vm.uiState.value.undoArchive)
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
