package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.goatBotComposerPlaceholder
import si.goat.mobile.features.threads.detail.pendingRequestSlotMaxHeightDp

class ComposerAndHeaderFixesTest {

    @Test
    fun botChatComposerPlaceholderUsesAskAnythingAndDeclineWithFeedback() {
        val emptyState = GoatBotFullUiState()
        assertEquals("Ask anything", goatBotComposerPlaceholder(emptyState))

        val approvalRow = GoatBotChatRow.Item(
            entry = GoatBotEntry.Approval(
                id = "entry-appr-1",
                createdAtMillis = 1L,
                request = GoatBotApprovalRequest(
                    requestId = "req-1",
                    kind = GoatBotApprovalKind.COMMAND,
                    detail = "ls",
                ),
            ),
            position = GoatBotGroupPosition.SINGLE,
            showReceipt = false,
        )
        assertEquals(
            "Decline with feedback",
            goatBotComposerPlaceholder(emptyState.copy(rows = listOf(approvalRow))),
        )
        assertEquals(
            "Ask anything",
            goatBotComposerPlaceholder(
                emptyState.copy(
                    rows = listOf(approvalRow),
                    closedApprovalIds = setOf("req-1"),
                ),
            ),
        )
    }

    @Test
    fun pendingRequestSlotCapKeepsFeedAndComposerVisibleWhenCoexisting() {
        val phoneBoth = pendingRequestSlotMaxHeightDp(screenHeightDp = 891, bothPresent = true)
        val phoneSingle = pendingRequestSlotMaxHeightDp(screenHeightDp = 891, bothPresent = false)
        assertTrue("Coexisting cap ($phoneBoth) must stay compact (<= 268dp)", phoneBoth in 220..268)
        assertTrue("Coexisting cap ($phoneBoth) must be tighter than single cap ($phoneSingle)", phoneBoth < phoneSingle)

        val smallPhoneBoth = pendingRequestSlotMaxHeightDp(screenHeightDp = 640, bothPresent = true)
        assertEquals(220, smallPhoneBoth)
    }
}
