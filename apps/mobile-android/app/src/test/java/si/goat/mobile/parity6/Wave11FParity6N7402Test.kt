package si.goat.mobile.parity6

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.R
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueAction
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardLoadState
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import si.goat.mobile.features.liveview.overlay.Wave11FText

/**
 * Parity6 regression tests for N7-402:
 * - RN MobileBoardHost.tsx:149-151 (`canOperateThread` mounts `MobileBoardRescue`, independent of `boardReadOnly`,
 *   with remote member thread keys encoded via `encodeRemoteMachineThreadId` at lines 62-64)
 * - RN MobileBoardRescue.tsx:15-121 ('Manage live work', active member filtering, `memberDisplay`,
 *   Open thread / Stop / Force stop disabled & in-flight states, Force stop confirmation, and failure alerts)
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity6N7402Test {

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

    private class RecordingRescueClient : BoardRescueClient {
        val stopCalls = mutableListOf<Pair<String, String>>()
        val forceStopCalls = mutableListOf<Pair<String, String>>()
        var stopHandler: suspend (String, String) -> BoardRescueResult = { _, _ -> BoardRescueResult.Ok }
        var forceStopHandler: suspend (String, String) -> BoardRescueResult = { _, _ -> BoardRescueResult.Ok }

        override suspend fun stop(threadId: String, runId: String): BoardRescueResult {
            stopCalls += threadId to runId
            return stopHandler(threadId, runId)
        }

        override suspend fun forceStop(threadId: String, runId: String): BoardRescueResult {
            forceStopCalls += threadId to runId
            return forceStopHandler(threadId, runId)
        }
    }

    @Test
    fun n7_402_visibilityFollowsCanOperateLoadStateAndRescueClientNotBoardReadOnly() {
        val members = listOf(BoardMembership(memberId = "m_active", active = true, threadKey = "thr_a"))

        // Hidden when no rescue client is supplied even if canWrite = true and members are active.
        val noClientVm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true)
        noClientVm.applySnapshot(emptyList(), emptyMap(), members, activeCount = 1)
        assertFalse(noClientVm.uiState.value.showsRescueSection)
        // Supplying an external rescue client (as ThreadBoardSheet does) shows the section.
        assertTrue(noClientVm.uiState.value.showsRescueSection(hasExternalRescueClient = true))

        // Hidden when canWrite (RN canOperateThread) is false, even with a rescue client.
        val rescueClient = RecordingRescueClient()
        val readOnlyViewerVm = ThreadBoardViewModel(
            NoOpBoardClient(),
            "brd_1",
            canWrite = false,
            rescueClient = rescueClient,
        )
        readOnlyViewerVm.applySnapshot(emptyList(), emptyMap(), members, activeCount = 1)
        assertFalse(readOnlyViewerVm.uiState.value.showsRescueSection)
        assertFalse(readOnlyViewerVm.uiState.value.showsRescueSection(hasExternalRescueClient = true))

        // Hidden while loading or in error (MobileBoardHost.tsx:99-115).
        val loadingVm = ThreadBoardViewModel(
            NoOpBoardClient(),
            "brd_1",
            canWrite = true,
            initialLoadState = ThreadBoardLoadState.Loading,
            rescueClient = rescueClient,
        )
        assertFalse(loadingVm.uiState.value.showsRescueSection)
        loadingVm.applyError(message = "offline", boardKnown = true)
        assertFalse(loadingVm.uiState.value.showsRescueSection)

        // Shown once Ready when canWrite = true, including when board plan is read-only or tombstoned
        // (RN MobileBoardHost.tsx:149 gates Rescue on canOperateThread only, NOT boardReadOnly).
        loadingVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = members,
            activeCount = 1,
            plan = BoardPlanView(readOnly = true),
        )
        assertFalse(loadingVm.uiState.value.writable)
        assertTrue(loadingVm.uiState.value.showsRescueSection)

        loadingVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = members,
            activeCount = 1,
            plan = BoardPlanView(tombstoned = true),
        )
        assertFalse(loadingVm.uiState.value.writable)
        assertTrue(loadingVm.uiState.value.showsRescueSection)

        // RN MobileBoardRescue.tsx:36-40 renders the card header even with zero active members.
        loadingVm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership(memberId = "m_gone", active = false, threadKey = "thr_gone")),
            activeCount = 0,
        )
        assertTrue(loadingVm.uiState.value.showsRescueSection)
        assertTrue(loadingVm.uiState.value.rescueRows.isEmpty())
    }

    @Test
    fun n7_402_activeMemberFilteringDisplayNameAndRemoteThreadEncoding() {
        val rescueClient = RecordingRescueClient()
        val remoteOwner = encodeRemoteMachineThreadId("mac-studio", "thr_owner")
        val encodedAlpha = encodeRemoteMachineThreadId("mac-studio", "thr_alpha")
        val encodedBeta = encodeRemoteMachineThreadId("mac-studio", "thr_beta")

        val vm = ThreadBoardViewModel(
            client = NoOpBoardClient(),
            boardId = "brd_remote",
            canWrite = true,
            threadId = remoteOwner,
            rescueClient = rescueClient,
        )
        vm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(
                BoardMembership(memberId = "bmb_0123456789abcdef", active = true, threadKey = "thr_alpha"),
                BoardMembership(memberId = "bmb_departed_member", active = false, threadKey = "thr_old"),
                BoardMembership(memberId = "bmb_untitled_999999", active = true, threadKey = "thr_beta"),
            ),
            activeCount = 2,
            threadTitles = mapOf(encodedAlpha to "Alpha Worker"),
        )
        vm.applyRescueContext(
            activeRunIds = mapOf(encodedAlpha to "run_alpha"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )

        val rows = vm.uiState.value.rescueRows
        assertEquals(2, rows.size)

        // First active member: encoded remote threadId, resolved title, active run enabled.
        assertEquals("bmb_0123456789abcdef", rows[0].memberId)
        assertEquals(encodedAlpha, rows[0].threadId)
        assertEquals("Alpha Worker", rows[0].displayName)
        assertEquals("run_alpha", rows[0].activeRunId)
        assertTrue(rows[0].canStop)
        assertTrue(rows[0].canForceStop)

        // Second active member: falls back to memberId.take(12), no active run -> Stop & Force stop disabled.
        assertEquals("bmb_untitled_999999", rows[1].memberId)
        assertEquals(encodedBeta, rows[1].threadId)
        assertEquals("bmb_untitled", rows[1].displayName)
        assertNull(rows[1].activeRunId)
        assertFalse(rows[1].canStop)
        assertFalse(rows[1].canForceStop)
    }

    @Test
    fun n7_402_disabledStatesRequireRunIdPermissionAndCapability() {
        val rescueClient = RecordingRescueClient()
        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true, rescueClient = rescueClient)
        val members = listOf(BoardMembership(memberId = "m1", active = true, threadKey = "thr_1"))
        vm.applySnapshot(emptyList(), emptyMap(), members, activeCount = 1)

        // No runId -> both Stop and Force stop disabled even with permission + capability.
        vm.applyRescueContext(activeRunIds = emptyMap(), forceStopAllowed = true, threadForceStopSupported = true)
        var row = vm.uiState.value.rescueRows.single()
        assertFalse(row.canStop)
        assertFalse(row.canForceStop)
        vm.stopMember("m1")
        vm.requestForceStopMember("m1")
        assertTrue(rescueClient.stopCalls.isEmpty())
        assertNull(vm.uiState.value.rescue.pendingForceStop)

        // Has runId, missing server capability -> Stop enabled, Force stop disabled.
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = true,
            threadForceStopSupported = false,
        )
        row = vm.uiState.value.rescueRows.single()
        assertTrue(row.canStop)
        assertFalse(row.canForceStop)
        vm.requestForceStopMember("m1")
        assertNull(vm.uiState.value.rescue.pendingForceStop)

        // Has runId, missing permission -> Stop enabled, Force stop disabled.
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = false,
            threadForceStopSupported = true,
        )
        row = vm.uiState.value.rescueRows.single()
        assertTrue(row.canStop)
        assertFalse(row.canForceStop)
        vm.requestForceStopMember("m1")
        assertNull(vm.uiState.value.rescue.pendingForceStop)

        // Has runId + permission + capability -> both enabled.
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )
        row = vm.uiState.value.rescueRows.single()
        assertTrue(row.canStop)
        assertTrue(row.canForceStop)
    }

    @Test
    fun n7_402_stopInFlightIsolationAndFailureAlert() {
        val rescueClient = RecordingRescueClient()
        val gateA = CompletableDeferred<BoardRescueResult>()
        val gateB = CompletableDeferred<BoardRescueResult>()
        rescueClient.stopHandler = { threadId, _ ->
            if (threadId == "thr_a") gateA.await() else gateB.await()
        }

        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true, rescueClient = rescueClient)
        vm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(
                BoardMembership(memberId = "m_a", active = true, threadKey = "thr_a"),
                BoardMembership(memberId = "m_b", active = true, threadKey = "thr_b"),
            ),
            activeCount = 2,
        )
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_a" to "run_a", "thr_b" to "run_b"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )

        // Start Stop on member A: in-flight disables A's buttons & blocks duplicate taps, B stays enabled.
        vm.stopMember("m_a")
        vm.stopMember("m_a")
        vm.requestForceStopMember("m_a")
        assertEquals(listOf("thr_a" to "run_a"), rescueClient.stopCalls)
        assertNull(vm.uiState.value.rescue.pendingForceStop)

        val rowA = vm.uiState.value.rescueRows.first { it.memberId == "m_a" }
        val rowB = vm.uiState.value.rescueRows.first { it.memberId == "m_b" }
        assertEquals(BoardRescueAction.STOP, rowA.inFlightAction)
        assertFalse(rowA.canStop)
        assertFalse(rowA.canForceStop)
        assertNull(rowB.inFlightAction)
        assertTrue(rowB.canStop)
        assertTrue(rowB.canForceStop)

        // Member B can stop independently while A is still in flight.
        vm.stopMember("m_b")
        assertEquals(listOf("thr_a" to "run_a", "thr_b" to "run_b"), rescueClient.stopCalls)

        // Member B succeeds: clears B in-flight, no alert.
        gateB.complete(BoardRescueResult.Ok)
        assertNull(vm.uiState.value.rescueRows.first { it.memberId == "m_b" }.inFlightAction)
        assertNull(vm.uiState.value.rescue.alert)

        // Member A fails: clears A in-flight and shows Stop alert with host error message (MobileBoardRescue.tsx:77).
        gateA.complete(BoardRescueResult.Failure("Turn could not be interrupted"))
        val afterA = vm.uiState.value.rescueRows.first { it.memberId == "m_a" }
        assertNull(afterA.inFlightAction)
        assertTrue(afterA.canStop)
        val alert = vm.uiState.value.rescue.alert
        assertNotNull(alert)
        assertEquals(BoardRescueAction.STOP, alert!!.action)
        assertEquals(Wave11FText.Res(R.string.w11f_board_stop), alert.title)
        assertEquals(Wave11FText.Raw("Turn could not be interrupted"), alert.message)

        vm.dismissRescueAlert()
        assertNull(vm.uiState.value.rescue.alert)
    }

    @Test
    fun n7_402_forceStopRequiresConfirmationAndSurfacesFailure() {
        val rescueClient = RecordingRescueClient()
        val forceGate = CompletableDeferred<BoardRescueResult>()
        rescueClient.forceStopHandler = { _, _ -> forceGate.await() }

        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true, rescueClient = rescueClient)
        vm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership(memberId = "m1", active = true, threadKey = "thr_1")),
            activeCount = 1,
        )
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )

        // Request opens confirmation without calling host.
        vm.requestForceStopMember("m1")
        val pending = vm.uiState.value.rescue.pendingForceStop
        assertNotNull(pending)
        assertEquals("m1", pending!!.memberId)
        assertEquals("thr_1", pending.threadId)
        assertEquals("run_1", pending.runId)
        assertTrue(rescueClient.forceStopCalls.isEmpty())

        // Cancel clears confirmation with zero host calls.
        vm.dismissForceStopConfirmation()
        assertNull(vm.uiState.value.rescue.pendingForceStop)
        assertTrue(rescueClient.forceStopCalls.isEmpty())

        // Request + Confirm calls host forceStop once and enters in-flight state.
        vm.requestForceStopMember("m1")
        vm.confirmForceStopMember()
        assertNull(vm.uiState.value.rescue.pendingForceStop)
        assertEquals(listOf("thr_1" to "run_1"), rescueClient.forceStopCalls)
        val inFlightRow = vm.uiState.value.rescueRows.single()
        assertEquals(BoardRescueAction.FORCE_STOP, inFlightRow.inFlightAction)
        assertFalse(inFlightRow.canStop)
        assertFalse(inFlightRow.canForceStop)

        // Failure raises Force stop alert (MobileBoardRescue.tsx:103-106).
        forceGate.complete(BoardRescueResult.Failure("Force stop refused"))
        val alert = vm.uiState.value.rescue.alert
        assertNotNull(alert)
        assertEquals(BoardRescueAction.FORCE_STOP, alert!!.action)
        assertEquals(Wave11FText.Res(R.string.w11f_board_force_stop), alert.title)
        assertEquals(Wave11FText.Raw("Force stop refused"), alert.message)
    }

    @Test
    fun n7_402_staleForceStopConfirmationClearsWhenRunEndsOrPermissionDrops() {
        val rescueClient = RecordingRescueClient()
        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true, rescueClient = rescueClient)
        vm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership(memberId = "m1", active = true, threadKey = "thr_1")),
            activeCount = 1,
        )
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )

        vm.requestForceStopMember("m1")
        assertNotNull(vm.uiState.value.rescue.pendingForceStop)

        // Run ends before confirmation completes -> stale confirmation clears and confirm is a no-op.
        vm.applyRescueContext(activeRunIds = emptyMap(), forceStopAllowed = true, threadForceStopSupported = true)
        assertNull(vm.uiState.value.rescue.pendingForceStop)
        vm.confirmForceStopMember()
        assertTrue(rescueClient.forceStopCalls.isEmpty())

        // Permission revoked while confirmation open -> clears and confirm is a no-op.
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_2"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )
        vm.requestForceStopMember("m1")
        assertNotNull(vm.uiState.value.rescue.pendingForceStop)
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_2"),
            forceStopAllowed = false,
            threadForceStopSupported = true,
        )
        assertNull(vm.uiState.value.rescue.pendingForceStop)
        vm.confirmForceStopMember()
        assertTrue(rescueClient.forceStopCalls.isEmpty())
    }

    @Test
    fun n7_402_externalRescueClientOverrideAndThrownExceptionHandling() {
        val externalClient = RecordingRescueClient()
        externalClient.stopHandler = { _, _ -> throw IllegalStateException("Host disconnected") }

        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd_1", canWrite = true)
        vm.applySnapshot(
            events = emptyList(),
            receipts = emptyMap(),
            memberships = listOf(BoardMembership(memberId = "m1", active = true, threadKey = "thr_1")),
            activeCount = 1,
        )
        vm.applyRescueContext(
            activeRunIds = mapOf("thr_1" to "run_1"),
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )

        // Calling stopMember without any client is a safe no-op.
        vm.stopMember("m1")
        assertTrue(externalClient.stopCalls.isEmpty())
        assertNull(vm.uiState.value.rescue.alert)

        // Passing external client (as ThreadBoardSheet does) executes and catches thrown failures cleanly.
        vm.stopMember("m1", clientOverride = externalClient)
        assertEquals(listOf("thr_1" to "run_1"), externalClient.stopCalls)
        assertNull(vm.uiState.value.rescueRows.single().inFlightAction)
        val alert = vm.uiState.value.rescue.alert
        assertNotNull(alert)
        assertEquals(Wave11FText.Res(R.string.w11f_board_stop), alert!!.title)
        assertEquals(Wave11FText.Raw("Host disconnected"), alert.message)

        // Empty failure message falls back to RN's Board is unavailable. resource rather than blank text.
        vm.dismissRescueAlert()
        externalClient.forceStopHandler = { _, _ -> BoardRescueResult.Failure("") }
        vm.requestForceStopMember("m1")
        vm.confirmForceStopMember(clientOverride = externalClient)
        val fallbackAlert = vm.uiState.value.rescue.alert
        assertNotNull(fallbackAlert)
        assertEquals(Wave11FText.Res(R.string.w11f_board_force_stop), fallbackAlert!!.title)
        assertEquals(Wave11FText.Res(R.string.w11f_board_unavailable), fallbackAlert.message)
    }
}
