package si.goat.mobile.parity6

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel

/**
 * Pass 7 N8-401: RN MobileBoardRescue.tsx:54-63 always opens the member's thread from "Open thread". Without a host
 * callback that opens a thread, the Android section would offer a button that only closes the sheet, so it stays
 * hidden (as Search history does without onOpenHistoryHit).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity6N8401Test {
    @Before fun setUp() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun tearDown() { Dispatchers.resetMain() }

    private val client = object : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    @Test fun manageLiveWorkNeedsAWayToOpenTheThread() {
        val vm = ThreadBoardViewModel(client, "board")
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("m1", true, threadKey = "thr_m1")), activeCount = 1)
        val state = vm.uiState.value
        assertFalse(state.showsRescueSection(hasExternalRescueClient = true, canOpenThread = false))
        assertTrue(state.showsRescueSection(hasExternalRescueClient = true, canOpenThread = true))
    }
}
