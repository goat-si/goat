package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class BotsViewModelTest {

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
}
