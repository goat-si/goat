package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.features.threads.ThreadGroupingMode
import si.goat.mobile.ui.features.threads.ThreadStatusFilter
import si.goat.mobile.ui.features.threads.ThreadsViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class BotsAndThreadsViewModelTest {

    @Test
    fun botsSearchOwnedFilterAndQuickPromptLaunchWorkEndToEnd() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        var openedThreadId: String? = null
        val vm = BotsViewModel(
            coreClient = client,
            scope = backgroundScope,
            onOpenThread = { openedThreadId = it },
        )

        assertEquals(3, vm.uiState.value.visibleBots.size)

        // OwnedAgentsOnly hides shared fleet bot
        vm.toggleOwnedAgentsOnly()
        assertEquals(2, vm.uiState.value.visibleBots.size)
        assertTrue(vm.uiState.value.visibleBots.all { it.isOwnedByMe })

        // Search matches schedule name too
        vm.updateSearchQuery("nightly")
        assertEquals(1, vm.uiState.value.visibleBots.size)
        assertEquals("bot-android", vm.uiState.value.visibleBots.first().id)

        vm.clearFilters()
        assertEquals(3, vm.uiState.value.visibleBots.size)

        // Quick prompt blank rejection then valid launch
        val targetBot = vm.uiState.value.allBots.first { it.id == "bot-docs" }
        vm.openQuickPrompt(targetBot)
        assertNotNull(vm.uiState.value.quickPromptBot)

        vm.submitQuickPrompt()
        assertNotNull(vm.uiState.value.feedbackMessage)
        assertNull(openedThreadId)

        vm.updateQuickPromptText("Generate Android preview changelog")
        vm.submitQuickPrompt()
        assertNull(vm.uiState.value.quickPromptBot)
        assertNotNull(openedThreadId)
        val updatedBot = client.workspace.value.bots.first { it.id == "bot-docs" }
        assertEquals(BotRunStatus.RUNNING, updatedBot.status)
        assertTrue(client.workspace.value.threads.any { it.id == openedThreadId })
    }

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

        // Reverse state: Pin / Unpin updates pinned flag and sort precedence
        vm.togglePin("thread-pen-relay")
        assertTrue(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)
        vm.togglePin("thread-pen-relay")
        assertFalse(vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }.isPinned)

        // Reverse state: Archive -> Undo (Unarchive) restores thread into Active list
        val penThread = vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }
        vm.setArchived(penThread, archived = true)
        assertFalse(vm.uiState.value.flatThreads.any { it.id == "thread-pen-relay" })
        assertNotNull(vm.uiState.value.undoArchive)

        vm.setStatusFilter(ThreadStatusFilter.ARCHIVED)
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-pen-relay" })

        vm.undoLastArchiveChange()
        assertNull(vm.uiState.value.undoArchive)
        vm.setStatusFilter(ThreadStatusFilter.ACTIVE)
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-pen-relay" })

        // Keyset pagination loadMore appends page 2 and clears hasMorePages
        assertTrue(vm.uiState.value.hasMorePages)
        val countBefore = vm.uiState.value.allThreads.size
        vm.loadMore()
        assertFalse(vm.uiState.value.hasMorePages)
        assertTrue(vm.uiState.value.allThreads.size > countBefore)
    }
}
