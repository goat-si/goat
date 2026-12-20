package si.goat.mobile.features.pullrequests.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.prs.thread.ThreadPullRequestsStateHolder

/**
 * Emulator walk finding: "Linked pull requests" opened from a streaming thread on an online machine said
 * "Environment offline". The thread's machine id must be one the pull request calls answer for.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ThreadPullRequestsMachineTest {
    @Test
    fun aStreamingThreadOnAnOnlineMachineListsItsLinkedPullRequests() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val thread = client.workspace.value.threads.first { it.isRunning }
        val machine = client.workspace.value.hosts.first { it.id == thread.environmentId }
        assertTrue("the demo thread runs on an online machine", machine.isOnline)

        val holder = ThreadPullRequestsStateHolder(GoatThreadRef(thread.environmentId, thread.id), client, backgroundScope)
        holder.load()

        val state = holder.uiState.value
        assertNull(state.error)
        assertFalse(state.isUnavailable)
        assertEquals(true, state.environment?.connected)
        assertTrue(state.lines.isNotEmpty())
        assertTrue(state.canLink)
    }

    @Test
    fun aMachineTheWorkspaceDisconnectsIsOfflineForItsThreads() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val thread = client.workspace.value.threads.first { it.isRunning }
        client.disconnectHost(thread.environmentId)

        val holder = ThreadPullRequestsStateHolder(GoatThreadRef(thread.environmentId, thread.id), client, backgroundScope)
        holder.load()

        assertTrue(holder.uiState.value.isUnavailable)
        assertFalse(holder.uiState.value.canLink)
    }
}
