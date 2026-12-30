package si.goat.mobile.wave11fmount

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.board.BOARD_CHANNEL_ALL
import si.goat.mobile.features.threads.board.BOARD_JUMP_HIGHLIGHT_MS
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel

/** A jump to a board event: Back clears it before it closes the board, and an old timer never ends a newer one (N5-201). */
class Wave11FBoardJumpTest {

    private class NoOpBoardClient : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    private fun event(seq: Long, channel: String? = null, text: String = "Update #$seq") = BoardEvent(
        seq = seq,
        eventId = "evt-$seq",
        author = BoardAuthor.Member("m1"),
        kind = BoardEventKind.PROGRESS,
        text = text,
        channel = channel,
    )

    private val sampleEvents = listOf(
        event(seq = 3, channel = "release"),
        event(seq = 1, channel = null),
        event(seq = 2, channel = ""),
        event(seq = 4, channel = "bugs"),
    )

    private val sampleChannels = listOf(
        BoardChannel(name = "release", createdAtMs = 1_000L),
        BoardChannel(name = "bugs", createdAtMs = 2_000L),
    )

    // --- ViewModel jump, highlight, reduce-motion, channel reset, and Back (U7-06) ---

    @Test
    fun viewModelJumpSwitchesChannelArmsHighlightAndClearsOnBackBeforeClosing() {
        assertEquals(200L, BOARD_JUMP_HIGHLIGHT_MS)

        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd-1")
        vm.applySnapshot(
            events = sampleEvents,
            receipts = emptyMap(),
            memberships = emptyList(),
            activeCount = 1,
            channels = sampleChannels,
        )
        vm.selectChannel("bugs")
        assertEquals("bugs", vm.uiState.value.channel)
        assertFalse(vm.uiState.value.hasActiveEventJump)
        assertFalse(vm.handleBack())

        // Cross-channel jump to #3 switches channel to "all", records jumpSeq, arms highlight, increments nonce.
        val firstResolution = vm.jumpToEvent(seq = 3, reduceMotion = false)
        assertEquals(BOARD_CHANNEL_ALL, firstResolution.channel)
        assertEquals(2, firstResolution.timelineIndex)
        with(vm.uiState.value) {
            assertEquals(BOARD_CHANNEL_ALL, channel)
            assertEquals(3L, jumpedEventSeq)
            assertEquals(3L, highlightedEventSeq)
            assertEquals(1, jumpNonce)
            assertTrue(hasActiveEventJump)
            assertFalse(isJumpedEventMissing)
        }

        // Re-jumping to the same #3 increments jumpNonce so Compose re-scrolls and restarts highlight.
        vm.jumpToEvent(seq = 3, reduceMotion = false)
        assertEquals(2, vm.uiState.value.jumpNonce)
        assertEquals(3L, vm.uiState.value.highlightedEventSeq)

        // Stale highlight timeout (nonce 1) must NOT clear the newer jump's highlight (nonce 2).
        vm.clearEventHighlight(expectedNonce = 1)
        assertEquals(3L, vm.uiState.value.highlightedEventSeq)

        // Matching nonce clears the temporary highlight while keeping jumpedEventSeq active for Back (U7-06).
        vm.clearEventHighlight(expectedNonce = 2)
        assertNull(vm.uiState.value.highlightedEventSeq)
        assertEquals(3L, vm.uiState.value.jumpedEventSeq)
        assertTrue(vm.uiState.value.hasActiveEventJump)

        // U7-06: first Back clears the active jump and consumes Back; second Back returns false so sheet closes.
        assertTrue(vm.handleBack())
        assertNull(vm.uiState.value.jumpedEventSeq)
        assertNull(vm.uiState.value.highlightedEventSeq)
        assertFalse(vm.uiState.value.hasActiveEventJump)
        assertFalse(vm.handleBack())
    }

    @Test
    fun viewModelRespectsReduceMotionHandlesMissingSeqAndResetsJumpOnChannelSelectOrDismiss() {
        val vm = ThreadBoardViewModel(NoOpBoardClient(), "brd-1")
        vm.applySnapshot(
            events = sampleEvents,
            receipts = emptyMap(),
            memberships = emptyList(),
            activeCount = 1,
            channels = sampleChannels,
        )

        // Reduce motion: jumps and tracks jumpedEventSeq, but skips the highlight flash (MobileBoardTimeline.tsx:31).
        vm.selectChannel("bugs")
        vm.jumpToEvent(seq = 1, reduceMotion = true)
        with(vm.uiState.value) {
            assertEquals(BOARD_CHANNEL_ALL, channel)
            assertEquals(1L, jumpedEventSeq)
            assertNull(highlightedEventSeq)
            assertTrue(hasActiveEventJump)
            assertFalse(isJumpedEventMissing)
        }

        // Manual channel select clears jump and highlight (RN MobileBoardHost.tsx:77-80).
        vm.selectChannel("release")
        with(vm.uiState.value) {
            assertEquals("release", channel)
            assertNull(jumpedEventSeq)
            assertNull(highlightedEventSeq)
            assertFalse(hasActiveEventJump)
        }

        // Jumping to a missing seq flags isJumpedEventMissing without highlighting any row.
        val missingRes = vm.jumpToEvent(seq = 999, reduceMotion = false)
        assertTrue(missingRes.isMissing)
        with(vm.uiState.value) {
            assertEquals(BOARD_CHANNEL_ALL, channel)
            assertEquals(999L, jumpedEventSeq)
            assertNull(highlightedEventSeq)
            assertTrue(isJumpedEventMissing)
            assertTrue(hasActiveEventJump)
        }

        // Back while missing clears the missing state before closing.
        assertTrue(vm.handleBack())
        assertFalse(vm.uiState.value.isJumpedEventMissing)
        assertFalse(vm.uiState.value.hasActiveEventJump)

        // Explicit close (clearEventJump) clears both jumpedEventSeq and active highlight immediately.
        vm.jumpToEvent(seq = 3, reduceMotion = false)
        assertEquals(3L, vm.uiState.value.highlightedEventSeq)
        vm.clearEventJump()
        assertNull(vm.uiState.value.jumpedEventSeq)
        assertNull(vm.uiState.value.highlightedEventSeq)
        assertFalse(vm.uiState.value.hasActiveEventJump)
    }
}
