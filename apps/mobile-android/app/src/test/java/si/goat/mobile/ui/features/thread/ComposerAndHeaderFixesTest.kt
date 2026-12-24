package si.goat.mobile.ui.features.thread

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.goatBotComposerPlaceholder
import si.goat.mobile.designsystem.components.HeaderCircleShadowOffsetY
import si.goat.mobile.designsystem.components.HeaderCircleShadowRadius
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.R
import si.goat.mobile.features.threads.detail.ComposerPlaceholder
import si.goat.mobile.features.threads.detail.composerPlaceholder
import si.goat.mobile.features.threads.detail.pendingRequestSlotMaxHeightDp

/**
 * Focused regression tests for:
 * - P0 composer: unified single-row GoatComposerCapsule in ThreadDetail and BotChat,
 *   "Ask anything" default / "Decline with feedback" when approval is pending, zero paper plane
 *   icon and zero legacy "Message GOAT 2" copy.
 * - P0 ThreadDetail: capped pending request slot when approval and question coexist, docked
 *   normal-flow live-view strip without feed overlays.
 * - P2 header: unclipped circular shadow geometry on GoatHeaderCircleButton and z-ordered headers.
 */
class ComposerAndHeaderFixesTest {

    @Test
    fun eachPlaceholderShowsItsOwnSentence() {
        assertEquals(
            listOf(R.string.b29_composer_connect_host, R.string.b29_composer_decline_with_feedback, R.string.b29_composer_ask_anything),
            listOf(ComposerPlaceholder.CONNECT_HOST, ComposerPlaceholder.DECLINE_WITH_FEEDBACK, ComposerPlaceholder.ASK_ANYTHING).map { it.text },
        )
    }

    @Test
    fun threadComposerPlaceholderUsesAskAnythingAndDeclineWithFeedback() {
        val base = ThreadUiState(threadId = "t-1", hasSnapshot = true)
        assertEquals(ComposerPlaceholder.ASK_ANYTHING, composerPlaceholder(base))
        assertEquals(ComposerPlaceholder.ASK_ANYTHING, composerPlaceholder(base.copy(isOffline = true)))
        assertEquals(ComposerPlaceholder.CONNECT_HOST, composerPlaceholder(base.copy(hasSnapshot = false)))

        assertEquals(
            ComposerPlaceholder.DECLINE_WITH_FEEDBACK,
            composerPlaceholder(base.copy(hasPendingApproval = true)),
        )
        assertEquals(
            ComposerPlaceholder.DECLINE_WITH_FEEDBACK,
            composerPlaceholder(base, hasPendingApproval = true),
        )

        val inlineApproval = ThreadFeedItem(
            id = "appr-1",
            kind = ThreadMessageKind.APPROVAL,
            authorLabel = "Agent",
            body = "",
            timestampLabel = "now",
            approval = InlineApprovalPayload(
                approvalId = "a-1",
                title = "Run command",
                command = "echo ok",
                riskLabel = "",
                decisionState = InlineDecisionState.PENDING,
            ),
        )
        assertEquals(
            ComposerPlaceholder.DECLINE_WITH_FEEDBACK,
            composerPlaceholder(base.copy(items = listOf(inlineApproval))),
        )
        assertEquals(
            ComposerPlaceholder.ASK_ANYTHING,
            composerPlaceholder(
                base.copy(
                    items = listOf(
                        inlineApproval.copy(
                            approval = inlineApproval.approval!!.copy(decisionState = InlineDecisionState.APPROVED),
                        ),
                    ),
                ),
            ),
        )
    }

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

    @Test
    fun headerCircleShadowFitsInsideEdgeInsetAndMainSourcesEliminateLegacyComposer() {
        assertTrue(
            "Header circle shadow radius (${HeaderCircleShadowRadius}) must stay below screen edge padding (${GoatLayout.ScreenHorizontalPadding})",
            HeaderCircleShadowRadius < GoatLayout.ScreenHorizontalPadding,
        )
        assertTrue(HeaderCircleShadowOffsetY <= HeaderCircleShadowRadius)

        val mainRoot = locateMainJavaRoot()
        val ktFiles = mainRoot.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        assertTrue("Expected Kotlin main sources under $mainRoot", ktFiles.isNotEmpty())

        for (file in ktFiles) {
            val text = file.readText()
            assertFalse(
                "Legacy 'Message GOAT 2' text must not remain in ${file.name}",
                text.contains("Message GOAT 2"),
            )
            assertFalse(
                "Paper-plane Send icon must not remain in ${file.name}",
                Regex("""Icons\.(?:AutoMirrored\.)?(?:Rounded|Outlined|Filled)\.Send\b""").containsMatchIn(text),
            )
        }

        val threadComposer = mainRoot.resolve("si/goat/mobile/features/threads/detail/ThreadComposerComponents.kt").readText()
        assertTrue("ThreadComposerBar must use GoatComposerCapsule", threadComposer.contains("GoatComposerCapsule("))
        assertFalse("ThreadComposerBar must not use OutlinedTextField", threadComposer.contains("OutlinedTextField("))

        val botComposer = mainRoot.resolve("si/goat/mobile/features/bots/chat/GoatBotComposerBar.kt").readText()
        assertTrue("GoatBotComposerBar must use GoatComposerCapsule", botComposer.contains("GoatComposerCapsule("))

        val header = mainRoot.resolve("si/goat/mobile/designsystem/components/GoatHeader.kt").readText()
        assertFalse(
            "GoatHeaderCircleButtonFrame must not use clipping Modifier.alpha",
            header.contains(".alpha(DISABLED_ALPHA)"),
        )
        assertTrue("GoatHeaderCircleButtonFrame must use unclipped graphicsLayer", header.contains("clip = false"))
        assertTrue("GoatTabHeader must lift above sibling content with zIndex", header.contains(".zIndex(1f)"))
    }

    private fun locateMainJavaRoot(): File {
        val candidates = listOf(
            File("src/main/java"),
            File("app/src/main/java"),
            File("apps/mobile-android/app/src/main/java"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate Android main/java source root from ${File("").absolutePath}")
    }
}
