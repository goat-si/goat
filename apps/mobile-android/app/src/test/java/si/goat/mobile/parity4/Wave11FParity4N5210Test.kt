package si.goat.mobile.parity4

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlQueue
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserUiState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel

/**
 * Parity tests for N5-210:
 * - HoldToggle disabled when the board is not writable (RN MobileBoardSteer.tsx:157-163)
 * - Release control disabled while pendingReleaseCount > 0 || addressOpening || stopInFlight
 *   (RN BrowserPreviewRouteScreen.tsx:760)
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity4N5210Test {

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class NoOpBoardClient : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    private inner class ControllableBrowserClient : RemoteBrowserClient {
        var openGate: CompletableDeferred<RemoteBrowserOpenResult>? = null
        var stopGate: CompletableDeferred<Unit>? = null
        var releaseGate: CompletableDeferred<Unit>? = null

        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState = leasedControl(threadId = threadId, surface = surface, tabId = tabId)

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            releaseGate?.await()
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) = Unit

        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult =
            openGate?.await() ?: RemoteBrowserOpenResult(
                control = leasedControl(threadId = threadId, tabId = tabId),
                openedTabId = tabId,
            )

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) {
            stopGate?.await()
        }
    }

    private fun leasedControl(
        threadId: String = "thr_1",
        surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
        tabId: String? = "tab_1",
        controller: RemoteBrowserController = RemoteBrowserController.YOU,
        canOperate: Boolean = true,
    ) = RemoteBrowserControlState(
        threadId = threadId,
        surface = surface,
        tabId = tabId,
        controller = controller,
        canOperate = canOperate,
        generation = 1L,
    )

    @Test
    fun n5_210_holdToggleDisabledWhenBoardNotWritable() {
        // Writable board: enabled and toggles held true -> false.
        val writableVm = ThreadBoardViewModel(NoOpBoardClient(), "board", canWrite = true)
        writableVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership("m1", true)),
            activeCount = 1,
            plan = BoardPlanView(),
        )
        assertTrue(writableVm.uiState.value.canToggleHold)
        writableVm.toggleHold()
        assertTrue(writableVm.uiState.value.steer.held)
        writableVm.toggleHold()
        assertFalse(writableVm.uiState.value.steer.held)

        // Read-only plan: disabled and toggleHold is a no-op.
        writableVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership("m1", true)),
            activeCount = 1,
            plan = BoardPlanView(readOnly = true),
        )
        assertFalse(writableVm.uiState.value.writable)
        assertFalse(writableVm.uiState.value.canToggleHold)
        writableVm.toggleHold()
        assertFalse(writableVm.uiState.value.steer.held)

        // Tombstoned plan: disabled and toggleHold is a no-op.
        writableVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership("m1", true)),
            activeCount = 1,
            plan = BoardPlanView(tombstoned = true),
        )
        assertFalse(writableVm.uiState.value.canToggleHold)
        writableVm.toggleHold()
        assertFalse(writableVm.uiState.value.steer.held)

        // Viewer without write permission: disabled and toggleHold is a no-op.
        val readOnlyViewerVm = ThreadBoardViewModel(NoOpBoardClient(), "board", canWrite = false)
        readOnlyViewerVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership("m1", true)),
            activeCount = 1,
            plan = BoardPlanView(),
        )
        assertFalse(readOnlyViewerVm.uiState.value.canToggleHold)
        readOnlyViewerVm.toggleHold()
        assertFalse(readOnlyViewerVm.uiState.value.steer.held)
    }

    @Test
    fun n5_210_releaseControlDisabledWhileBusyOrStopping() {
        val base = RemoteBrowserUiState(control = leasedControl())
        assertTrue(base.hasControlLease)
        assertTrue(base.canReleaseControl)

        assertFalse(base.copy(pendingReleaseCount = 1).canReleaseControl)
        assertFalse(base.copy(addressOpening = true).canReleaseControl)
        assertFalse(base.copy(stopInFlight = true).canReleaseControl)
        assertFalse(base.copy(pendingReleaseCount = 2, addressOpening = true, stopInFlight = true).canReleaseControl)

        // Without an active control lease, Release control is never enabled.
        assertFalse(base.copy(control = leasedControl(controller = RemoteBrowserController.NONE)).canReleaseControl)
        assertFalse(base.copy(control = leasedControl(canOperate = false)).canReleaseControl)
    }

    @Test
    fun n5_210_releaseControlDisablesDuringLiveViewModelOperations() {
        val scope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher())
        try {
            val client = ControllableBrowserClient()
            val queue = RemoteBrowserControlQueue()
            val vm = RemoteBrowserViewModel(
                client = client,
                initialControl = leasedControl(),
                releaseScope = scope,
                controlQueue = queue,
            )
            vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
            assertTrue(vm.uiState.value.canReleaseControl)

            // Address opening disables Release control until open settles.
            val openGate = CompletableDeferred<RemoteBrowserOpenResult>()
            client.openGate = openGate
            vm.updateAddress("https://example.com")
            vm.submitAddress()
            assertTrue(vm.uiState.value.addressOpening)
            assertFalse(vm.uiState.value.canReleaseControl)
            openGate.complete(RemoteBrowserOpenResult(control = leasedControl(), openedTabId = "tab_1"))
            assertFalse(vm.uiState.value.addressOpening)
            assertTrue(vm.uiState.value.canReleaseControl)

            // Emergency stop in flight disables Release control.
            val stopGate = CompletableDeferred<Unit>()
            client.stopGate = stopGate
            vm.emergencyStop()
            assertTrue(vm.uiState.value.stopInFlight)
            assertFalse(vm.uiState.value.canReleaseControl)
            stopGate.complete(Unit)
            assertFalse(vm.uiState.value.stopInFlight)

            // Pending release disables Release control while release is in flight.
            val releaseGate = CompletableDeferred<Unit>()
            client.releaseGate = releaseGate
            vm.releaseControl()
            assertTrue(vm.uiState.value.pendingReleaseCount > 0)
            assertFalse(vm.uiState.value.canReleaseControl)
            releaseGate.complete(Unit)
        } finally {
            scope.cancel()
        }
    }
}
