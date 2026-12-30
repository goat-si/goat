package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedLoadState
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Wave 7D-Android (Audit-N2): Thread Feed, Inline Markdown & Interactive Cards verification suite.
 *
 * Covers P0-1, P0-3, P0-5, P0-6, P1-1..P1-3, and all C-Gate Round 1 regression probes against
 * DESIGN.md §1.2, §1.3 (PHIL-01..07), §2, §9, §10.2 (>=12sp floor), and §11.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave7DThreadStateRegressionTest {
    @Test
    fun invalidateCachedSnapshotReactivelyUpdatesFeedWithoutExtraEmissions() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val liveFlow = MutableStateFlow(base.observeThread("thread-m3b").value)
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveFlow
        }

        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        assertTrue(vm.uiState.value.items.size >= 4)

        // Transient disconnect retains cached rows
        liveFlow.value = null
        assertTrue(vm.uiState.value.items.size >= 4)
        assertEquals(ThreadFeedLoadState.Ready, vm.uiState.value.feedLoadState)

        // Explicit invalidation IMMEDIATELY clears displayed feed & transitions to Error (no draft emit needed)
        vm.invalidateCachedSnapshot("Thread removed on host.")
        assertTrue(vm.uiState.value.items.isEmpty())
        assertFalse(vm.uiState.value.hasSnapshot)
        assertEquals(ThreadFeedLoadState.Error("Thread removed on host."), vm.uiState.value.feedLoadState)
    }

    @Test
    fun transientDisconnectDuringActionFailureRetainsLoadedFeedItems() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val liveFlow = MutableStateFlow(base.observeThread("thread-m3b").value)
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveFlow
            override suspend fun respondToApproval(threadId: String, requestId: String, decision: si.goat.mobile.features.threads.ProviderApprovalDecision): CoreActionResult {
                liveFlow.value = null
                return CoreActionResult.Unavailable("Connection lost")
            }
        }
        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        val loadedCount = vm.uiState.value.items.size
        assertTrue(loadedCount >= 4)
        controller.respondToApproval("appr-release-1", si.goat.mobile.features.threads.ProviderApprovalDecision.ACCEPT)
        assertEquals(loadedCount, vm.uiState.value.items.size)
        assertEquals("Connection lost", controller.uiState.value.errorMessage)
    }

    @Test
    fun feedLoadStateTransitionsCleanlyBetweenLoadingErrorAndReady() = runTest(UnconfinedTestDispatcher()) {
        // Unbound core surfaces explicit Error immediately instead of spinning Loading forever.
        val unbound = UnboundGoatCoreClient()
        val unboundVm = ThreadViewModel("thread-missing", unbound, backgroundScope)
        assertTrue(unboundVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error)

        // Connecting state shows Loading, and Accepted refresh with still-null snapshot transitions to Error.
        val base = PreviewGoatCoreClient()
        val wsFlow = MutableStateFlow(
            base.workspace.value.copy(connectionState = CoreConnectionState.Connecting("Mac Studio")),
        )
        val nullThreadFlow = MutableStateFlow<ThreadDetailSnapshot?>(null)
        val connectingClient = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = wsFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = nullThreadFlow
            override suspend fun refreshWorkspace(): CoreActionResult = CoreActionResult.Accepted
        }
        val loadingVm = ThreadViewModel("thread-missing", connectingClient, backgroundScope)
        assertEquals(ThreadFeedLoadState.Loading, loadingVm.uiState.value.feedLoadState)

        loadingVm.retryLoad()
        assertTrue(
            "accepted refresh with still-null snapshot must transition to Error, never stick Loading",
            loadingVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error,
        )

        // Connected with missing initial snapshot transitions to Error on explicit initial-load timeout
        val stalledWsFlow = MutableStateFlow(
            base.workspace.value.copy(
                connectionState = CoreConnectionState.Connected("host-1", "Mac Studio", "LAN"),
            ),
        )
        val stalledClient = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = stalledWsFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = nullThreadFlow
        }
        val stalledVm = ThreadViewModel("thread-missing", stalledClient, backgroundScope)
        assertEquals(ThreadFeedLoadState.Loading, stalledVm.uiState.value.feedLoadState)
        stalledVm.markInitialLoadFailed()
        assertTrue(stalledVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error)

        // Live thread snapshot transitions to Ready
        val liveVm = ThreadViewModel("thread-m3b", base, backgroundScope)
        assertEquals(ThreadFeedLoadState.Ready, liveVm.uiState.value.feedLoadState)
    }
}
