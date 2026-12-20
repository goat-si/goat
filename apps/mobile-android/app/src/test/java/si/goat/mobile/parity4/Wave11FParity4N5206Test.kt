package si.goat.mobile.parity4

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.R
import si.goat.mobile.features.threads.board.BOARD_ERROR_NOT_AVAILABLE
import si.goat.mobile.features.threads.board.BOARD_ERROR_REMOTE_OUTDATED
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardHandoffClient
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.BoardPeekState
import si.goat.mobile.features.threads.board.BoardPeekSummary
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.RemoteMachineThreadId
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardHandoffViewModel
import si.goat.mobile.features.threads.board.ThreadBoardLoadState
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.boardRemoteFailureMessage
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import si.goat.mobile.features.liveview.overlay.Wave11FText

/**
 * Parity tests for N5-206:
 * - RN MobileBoardHandoff.tsx:11-160 (Handoff details, Join board confirmation, Open thread, retry/read-only/machine rules)
 * - RN MobileBoardHost.tsx:48-51,99-113 (loading spinner, remote_outdated / not_available failure + Try again)
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity4N5206Test {

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class RecordingBoardClient : ThreadBoardClient {
        val reloadedBoards = mutableListOf<String>()
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) {
            reloadedBoards += boardId
        }
    }

    private class RecordingHandoffClient : BoardHandoffClient {
        val peekRequests = mutableListOf<Pair<String, String>>()
        val joinRequests = mutableListOf<Triple<String, String, String>>()
        var peekHandler: suspend (String, String) -> BoardPeekState = { _, _ ->
            BoardPeekState.Ready(
                summary = BoardPeekSummary(),
                plan = BoardPlanView(goal = BoardGoal("Ship", "Clean release")),
                members = emptyList(),
            )
        }
        var joinHandler: suspend (String, String, String) -> BoardWriteResult = { _, _, _ -> BoardWriteResult.Ok }

        override suspend fun readPeek(environmentId: String, boardThreadId: String): BoardPeekState {
            peekRequests += environmentId to boardThreadId
            return peekHandler(environmentId, boardThreadId)
        }

        override suspend fun joinThread(
            environmentId: String,
            boardThreadId: String,
            threadId: String,
        ): BoardWriteResult {
            joinRequests += Triple(environmentId, boardThreadId, threadId)
            return joinHandler(environmentId, boardThreadId, threadId)
        }
    }

    @Test
    fun n5_206_remoteMachineThreadIdCodecMatchesClientRuntime() {
        assertNull(decodeRemoteMachineThreadId("thr_local"))
        assertNull(decodeRemoteMachineThreadId("goat2-remote:"))
        assertNull(decodeRemoteMachineThreadId("goat2-remote::thr_1"))
        assertNull(decodeRemoteMachineThreadId("goat2-remote:peer:"))
        assertNull(decodeRemoteMachineThreadId("goat2-remote:%ZZ:thr_1"))

        assertEquals(
            RemoteMachineThreadId("peer", "thread"),
            decodeRemoteMachineThreadId("goat2-remote:peer:thread"),
        )
        val encoded = encodeRemoteMachineThreadId("mac studio:1/dev", "thr_42")
        assertEquals("goat2-remote:mac%20studio%3A1%2Fdev:thr_42", encoded)
        assertEquals(
            RemoteMachineThreadId("mac studio:1/dev", "thr_42"),
            decodeRemoteMachineThreadId(encoded),
        )
    }

    @Test
    fun n5_206_boardSheetLoadingAndRemoteFailureStates() {
        assertEquals(Wave11FText.Res(R.string.w11f_board_remote_outdated, "peer"), boardRemoteFailureMessage("peer", BOARD_ERROR_REMOTE_OUTDATED))
        assertEquals(Wave11FText.Res(R.string.w11f_board_remote_unavailable, "peer"), boardRemoteFailureMessage("peer", BOARD_ERROR_NOT_AVAILABLE))
        assertNull(boardRemoteFailureMessage("peer", "unknown"))
        assertNull(boardRemoteFailureMessage(null, BOARD_ERROR_REMOTE_OUTDATED))

        val client = RecordingBoardClient()
        val remoteVm = ThreadBoardViewModel(
            client = client,
            boardId = "brd_thread",
            threadId = "goat2-remote:peer:thread",
            initialLoadState = ThreadBoardLoadState.Loading,
        )
        assertTrue(remoteVm.uiState.value.isLoading)
        assertFalse(remoteVm.uiState.value.isReady)
        assertFalse(remoteVm.uiState.value.showsLoadRetry)
        assertFalse(remoteVm.uiState.value.isBoardAvailable)

        // Remote not_available before first snapshot: available = true with exact RN copy and Try again.
        remoteVm.applyError(message = "host refusal", code = BOARD_ERROR_NOT_AVAILABLE, boardKnown = false)
        assertFalse(remoteVm.uiState.value.isLoading)
        assertTrue(remoteVm.uiState.value.showsLoadRetry)
        assertTrue(remoteVm.uiState.value.isBoardAvailable)
        assertEquals(Wave11FText.Res(R.string.w11f_board_remote_unavailable, "peer"), remoteVm.uiState.value.remoteFailureMessage)

        // Remote remote_outdated before first snapshot: available = true with exact RN copy.
        remoteVm.applyError(message = "host refusal", code = BOARD_ERROR_REMOTE_OUTDATED, boardKnown = false)
        assertTrue(remoteVm.uiState.value.isBoardAvailable)
        assertEquals(Wave11FText.Res(R.string.w11f_board_remote_outdated, "peer"), remoteVm.uiState.value.remoteFailureMessage)

        // Retry transitions back to loading and reloads the board.
        remoteVm.retryLoad()
        assertTrue(remoteVm.uiState.value.isLoading)
        assertFalse(remoteVm.uiState.value.showsLoadRetry)
        assertEquals(listOf("brd_thread"), client.reloadedBoards)

        // Snapshot transitions back to Ready.
        remoteVm.applySnapshot(emptyList(), emptyMap(), emptyList(), 0)
        assertTrue(remoteVm.uiState.value.isReady)
        assertFalse(remoteVm.uiState.value.isLoading)
        assertFalse(remoteVm.uiState.value.showsLoadRetry)
        assertNull(remoteVm.uiState.value.remoteFailureMessage)

        // Local thread error: no remote failure message, availability follows boardKnown.
        val localVm = ThreadBoardViewModel(client = client, boardId = "brd_local", threadId = "thr_local")
        localVm.applyError(message = "failed", code = BOARD_ERROR_NOT_AVAILABLE, boardKnown = false)
        assertNull(localVm.uiState.value.remoteFailureMessage)
        assertFalse(localVm.uiState.value.isBoardAvailable)
        assertTrue(localVm.uiState.value.showsLoadRetry)

        localVm.applyError(message = "failed", code = null, boardKnown = true)
        assertNull(localVm.uiState.value.remoteFailureMessage)
        assertTrue(localVm.uiState.value.isBoardAvailable)
        assertTrue(localVm.uiState.value.showsLoadRetry)
    }

    @Test
    fun n5_206_handoffOffErrorAndReadyPeekDisplay() {
        val client = RecordingHandoffClient()
        val offVm = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = "owner",
            boardTitle = "Release",
            threadId = "worker",
            initialPeek = BoardPeekState.Off,
        )
        assertTrue(offVm.uiState.value.isOff)
        assertFalse(offVm.uiState.value.showsHandoffDetails)
        assertFalse(offVm.uiState.value.showsJoinButton)

        val remoteBoardId = encodeRemoteMachineThreadId("mac-1", "owner")
        val remoteWorkerId = encodeRemoteMachineThreadId("mac-1", "worker")
        val memberThreadKey = encodeRemoteMachineThreadId("mac-1", "thr_alpha")
        client.peekHandler = { _, _ ->
            BoardPeekState.Ready(
                summary = BoardPeekSummary(readOnly = false, tombstoned = false),
                plan = BoardPlanView(
                    goal = BoardGoal("Ship", "Zero regressions"),
                    outcomes = listOf(BoardOutcome("o1", "Build"), BoardOutcome("o2", "Test")),
                ),
                members = listOf(
                    BoardMembership(memberId = "bmb_0123456789abcdef", active = true, threadKey = "thr_alpha"),
                    BoardMembership(memberId = "bmb_inactive", active = false, threadKey = "thr_old"),
                    BoardMembership(memberId = "bmb_untitled_123456", active = true, threadKey = "thr_beta"),
                ),
            )
        }
        val vm = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = remoteBoardId,
            boardTitle = "Release",
            threadId = remoteWorkerId,
            initialPeek = BoardPeekState.Error("offline"),
            threadTitles = mapOf(memberThreadKey to "Alpha Worker"),
        )
        assertTrue(vm.uiState.value.showsHandoffDetails)
        assertTrue(vm.uiState.value.showsPeekRetry)

        vm.retryPeek()
        assertEquals(listOf("env" to remoteBoardId), client.peekRequests)
        val state = vm.uiState.value
        assertFalse(state.showsPeekRetry)
        assertEquals(Wave11FText.Res(R.string.w11f_board_outcomes), state.outcomesHeading)
        assertEquals(2, state.outcomesCount)
        assertEquals(2, state.activeMembers.size)
        assertEquals("Alpha Worker", state.memberDisplayName(state.activeMembers[0]))
        assertEquals("bmb_untitled", state.memberDisplayName(state.activeMembers[1]))
        assertTrue(state.showsJoinButton)
    }

    @Test
    fun n5_206_handoffJoinAsksBeforeJoiningAndCancelDoesNotJoin() {
        val client = RecordingHandoffClient()
        val vm = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = "owner",
            boardTitle = "Release",
            threadId = "worker",
            initialPeek = BoardPeekState.Ready(
                summary = BoardPeekSummary(),
                plan = BoardPlanView(goal = BoardGoal("Ship", "")),
                members = emptyList(),
            ),
        )
        vm.requestJoin()
        assertTrue(vm.uiState.value.showsJoinConfirmation)
        assertEquals(Wave11FText.Res(R.string.w11f_board_join_confirm_title, "Release"), vm.uiState.value.joinConfirmationTitle)

        vm.dismissJoinConfirmation()
        assertFalse(vm.uiState.value.showsJoinConfirmation)
        assertTrue(client.joinRequests.isEmpty())

        vm.requestJoin()
        vm.confirmJoin()
        assertEquals(listOf(Triple("env", "owner", "worker")), client.joinRequests)
        assertEquals(1, client.peekRequests.size)
    }

    @Test
    fun n5_206_handoffReadOnlyAndTombstonedBoardsBlockJoinAndRetry() {
        for (summary in listOf(
            BoardPeekSummary(readOnly = true, tombstoned = false),
            BoardPeekSummary(readOnly = false, tombstoned = true),
        )) {
            val client = RecordingHandoffClient()
            val vm = ThreadBoardHandoffViewModel(
                client = client,
                environmentId = "env",
                boardThreadId = "owner",
                boardTitle = "Release",
                threadId = "worker",
                initialPeek = BoardPeekState.Ready(summary = summary, plan = BoardPlanView(), members = emptyList()),
            )
            assertTrue(vm.uiState.value.showsReadOnlyNotice)
            assertFalse(vm.uiState.value.showsJoinButton)
            vm.requestJoin()
            assertFalse(vm.uiState.value.showsJoinConfirmation)
            vm.confirmJoin()
            assertTrue(client.joinRequests.isEmpty())
        }

        // Retries use current state: once board becomes read-only after a failure, error & retry disappear and retryJoin is ignored.
        val client = RecordingHandoffClient()
        client.joinHandler = { _, _, _ -> BoardWriteResult.Refused("unavailable", "Board is unavailable.") }
        val vm = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = "owner",
            boardTitle = "Release",
            threadId = "worker",
            initialPeek = BoardPeekState.Ready(summary = BoardPeekSummary(), plan = BoardPlanView(), members = emptyList()),
        )
        vm.requestJoin()
        vm.confirmJoin()
        assertTrue(vm.uiState.value.showsJoinError)
        assertEquals(Wave11FText.Raw("Board is unavailable."), vm.uiState.value.joinError)

        vm.applyPeek(BoardPeekState.Ready(summary = BoardPeekSummary(readOnly = true), plan = BoardPlanView(), members = emptyList()))
        assertFalse(vm.uiState.value.showsJoinError)
        vm.retryJoin()
        assertEquals(1, client.joinRequests.size)
    }

    @Test
    fun n5_206_handoffJoinPendingOnceAndInlineRetryDoesNotReloadPeek() {
        val client = RecordingHandoffClient()
        val firstGate = CompletableDeferred<BoardWriteResult>()
        val secondGate = CompletableDeferred<BoardWriteResult>()
        var call = 0
        client.joinHandler = { _, _, _ ->
            call++
            if (call == 1) firstGate.await() else secondGate.await()
        }
        client.peekHandler = { _, _ ->
            BoardPeekState.Ready(
                summary = BoardPeekSummary(),
                plan = BoardPlanView(),
                members = listOf(BoardMembership(memberId = "bmb_w", active = true, threadKey = "worker")),
            )
        }
        val vm = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = "owner",
            boardTitle = "Release",
            threadId = "worker",
            initialPeek = BoardPeekState.Ready(summary = BoardPeekSummary(), plan = BoardPlanView(), members = emptyList()),
        )
        vm.requestJoin()
        vm.confirmJoin()
        vm.confirmJoin()
        assertEquals(1, client.joinRequests.size)
        assertTrue(vm.uiState.value.joining)
        assertFalse(vm.uiState.value.joinButtonEnabled)

        firstGate.complete(BoardWriteResult.Refused("unavailable", "Board is unavailable."))
        assertFalse(vm.uiState.value.joining)
        assertTrue(vm.uiState.value.showsJoinError)
        assertEquals(Wave11FText.Raw("Board is unavailable."), vm.uiState.value.joinError)
        assertTrue(client.peekRequests.isEmpty())

        vm.retryJoin()
        assertEquals(2, client.joinRequests.size)
        assertTrue(client.peekRequests.isEmpty())

        secondGate.complete(BoardWriteResult.Ok)
        assertFalse(vm.uiState.value.joining)
        assertFalse(vm.uiState.value.showsJoinError)
        assertEquals(1, client.peekRequests.size)
        // Refreshed peek now contains worker as an active member, so Join board disappears.
        assertFalse(vm.uiState.value.showsJoinButton)
    }

    @Test
    fun n5_206_handoffAlreadyMemberAndMachineMismatchRules() {
        val client = RecordingHandoffClient()
        val remoteBoard = encodeRemoteMachineThreadId("mac-a", "owner")
        val sameMachineWorker = encodeRemoteMachineThreadId("mac-a", "worker")
        val otherMachineWorker = encodeRemoteMachineThreadId("mac-b", "worker")

        // Already an active member on remote machine -> Join hidden.
        val alreadyMember = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = remoteBoard,
            boardTitle = "Release",
            threadId = sameMachineWorker,
            initialPeek = BoardPeekState.Ready(
                summary = BoardPeekSummary(),
                plan = BoardPlanView(),
                members = listOf(BoardMembership(memberId = "m1", active = true, threadKey = "worker")),
            ),
        )
        assertTrue(alreadyMember.uiState.value.isThreadMember)
        assertFalse(alreadyMember.uiState.value.showsJoinButton)

        // Different machine -> Join hidden and confirmJoin fails closed with conflicting_machine message.
        val mismatched = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = remoteBoard,
            boardTitle = "Release",
            threadId = otherMachineWorker,
            initialPeek = BoardPeekState.Ready(summary = BoardPeekSummary(), plan = BoardPlanView(), members = emptyList()),
        )
        assertFalse(mismatched.uiState.value.isSameMachine)
        assertFalse(mismatched.uiState.value.showsJoinButton)
        mismatched.confirmJoin()
        assertEquals(Wave11FText.Res(si.goat.mobile.R.string.w11f_board_conflicting_machine), mismatched.uiState.value.joinError)
        assertTrue(client.joinRequests.isEmpty())

        // Malformed remote prefix on local board -> conflicting machine.
        val malformed = ThreadBoardHandoffViewModel(
            client = client,
            environmentId = "env",
            boardThreadId = "owner",
            boardTitle = "Release",
            threadId = "goat2-remote:malformed",
            initialPeek = BoardPeekState.Ready(summary = BoardPeekSummary(), plan = BoardPlanView(), members = emptyList()),
        )
        assertFalse(malformed.uiState.value.isSameMachine)
        assertFalse(malformed.uiState.value.showsJoinButton)
    }
}
