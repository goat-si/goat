package si.goat.mobile.ui

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.inboxVisibleKinds
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.File

/**
 * Wave 7C-Android (Audit-N1) quality, security, and Recessed Precision PHIL-01..07 regression tests
 * covering Core 4 Tabs, Workspace Shell, and Pairing.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class Wave7CCoreTabsAppearanceTest {
    // ---- P1: 12sp floor, PHIL-01..07, touch targets, TalkBack ----

    @Test
    fun p1_typographyEnforces12spFloorAndNoSubFloorLabelSmallInOwnedUi() {
        val ownedFiles = listOf(
            "designsystem/components/GoatCommonComponents.kt",
            "navigation/WorkspaceShell.kt",
            "navigation/WorkspaceTabHeader.kt",
            "navigation/WorkspaceMuseDock.kt",
            "features/bots/tab/BotsScreen.kt",
            "features/bots/tab/BotsRosterContent.kt",
            "features/threads/list/ThreadsScreen.kt",
            "features/threads/list/ThreadsTabHeader.kt",
            "features/threads/list/ThreadsFilterRow.kt",
            "features/threads/list/ThreadsComponents.kt",
            "features/threads/list/ThreadsRowMetaComponents.kt",
            "features/threads/list/ThreadsRowContextMenu.kt",
            "features/threads/list/ThreadsActionDialogs.kt",
            "features/threads/list/ThreadsSectionComponents.kt",
            "features/threads/list/ThreadsTerminalsView.kt",
            "features/threads/list/ThreadsEmptyBody.kt",
            "features/threads/list/OfflineHubRecoveryBanner.kt",
            "designsystem/components/GoatWorkspaceControls.kt",
            "designsystem/components/GoatEmptyAndRosterComponents.kt",
            "designsystem/components/GoatListSectionComponents.kt",
            "designsystem/components/GoatRowInteractionComponents.kt",
            "features/inbox/InboxScreen.kt",
            "designsystem/components/GoatInboxGroup.kt",
            "designsystem/components/GoatInboxControls.kt",
            "features/library/memory/LibraryScreen.kt",
            "designsystem/components/GoatLibraryComponents.kt",
        )
        ownedFiles.forEach { path ->
            val content = source(path)
            assertFalse(
                "P1: $path must not use sub-floor 11.sp typography (labelSmall)",
                content.contains("labelSmall"),
            )
            val subFloorSp = Regex("""\b([0-9]|10|11)\.sp\b""").find(content)
            assertTrue(
                "P1: $path must not hardcode <12.sp font size (found ${subFloorSp?.value})",
                subFloorSp == null,
            )
        }
    }

    @Test
    fun p1_defaultIsSilentAndMonochromeRunningAndCompletedRows() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            // PHIL-02 / PHIL-03: Primary monochrome ink and muted tones stay distinct from chromatic statusOnline.
            assertNotEquals(palette.statusOnline, palette.foreground)
            assertNotEquals(palette.statusOnline, palette.foregroundMuted)
            assertNotEquals(palette.statusOnline, palette.attention)
        }

        // PHIL-02: Empty inbox queue shows no mode switch and no extra kind chips.
        assertFalse(InboxQueueState().showModeSwitch)
        assertEquals(listOf<InboxQueueKind?>(null), inboxVisibleKinds(emptyList()))
        assertEquals(
            listOf(null, InboxQueueKind.APPROVAL),
            inboxVisibleKinds(
                listOf(
                    InboxQueueItem("a1", InboxQueueKind.APPROVAL, "m1", "Mac", "Thread", "Approve"),
                ),
            ),
        )

        // RN BotsTabScreen.rosterStatus.ts:105-133: settled bots show purpose, without an Idle badge.
        val bot = BotRosterEntry("member", "Helper", purpose = "Support")
        val settledStatus = botStatusLine(bot, "Mac", 0)
        assertFalse(settledStatus.needsYou)
        assertFalse(settledStatus.working)
        assertEquals("Support", settledStatus.subtitle)

        val botsComponents = source("features/bots/tab/BotsRosterContent.kt")
        val threadsComponents = source("features/threads/list/ThreadsComponents.kt")
        val inboxScreen = source("features/inbox/InboxScreen.kt")
        val inboxGroup = source("designsystem/components/GoatInboxGroup.kt")
        val inboxControls = source("designsystem/components/GoatInboxControls.kt")
        val libraryComponents = source("designsystem/components/GoatLibraryComponents.kt")

        assertFalse("P1/PHIL-02: BotsRosterContent must not render 'Online' badge", botsComponents.contains("\"Online\""))
        assertFalse("P1/PHIL-02: BotsRosterContent must not render 'Idle' badge", botsComponents.contains("\"Idle\""))
        assertFalse("P1/PHIL-02: BotsRosterContent must not render 'OK' badge", botsComponents.contains("\"OK\""))
        assertFalse("P1/PHIL-02: InboxScreen must not render 'Completed' badge", inboxScreen.contains("\"Completed\""))
        assertFalse("P1/PHIL-02: GoatInboxGroup must not render 'Completed' badge", inboxGroup.contains("\"Completed\""))

        // Two greens are RN's own: the finished dot of a launch group (thread-list-v2-group-rows.tsx:20) and the dot of a
        // running bot in the closed bots fold (ThreadListBotsFold.tsx:55, bg-status-online).
        val threadsSectionComponents = source("features/threads/list/ThreadsSectionComponents.kt")
            .replace("ThreadListV2LaunchChildState.FINISHED -> colors.statusOnline", "")
            .replace("entry.runningThreadKeys.forEach { _ -> FoldDot(colors.statusOnline) }", "")
        assertFalse("P1/PHIL-03: BotsRosterContent must not use green statusOnline", botsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsComponents must not use green statusOnline", threadsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsSectionComponents must not use green statusOnline", threadsSectionComponents.contains("statusOnline"))
        // TICKET-09 / pass-3 N2-08: RN Android thread rows are flat (no BorderStroke card, no MoreVert
        // overflow button) and gate the interactive PR control on navigator.canOpen.
        assertFalse("TICKET-09: ThreadsComponents must use flat rows, not bordered cards", threadsComponents.contains("BorderStroke"))
        assertFalse("TICKET-09: ThreadsComponents must not show fabricated MoreVert overflow button", threadsComponents.contains("MoreVert"))
        val threadsScreen = source("features/threads/list/ThreadsScreen.kt")
        assertTrue(
            "pass-3 N2-08: ThreadsScreen must gate row/PR navigation on navigator.canOpen",
            threadsScreen.contains("navigator.canOpen("),
        )
        assertFalse("P1/PHIL-03: InboxScreen must not use green statusOnline", inboxScreen.contains("statusOnline"))
        assertFalse("P1/PHIL-03: GoatInboxGroup must not use green statusOnline", inboxGroup.contains("statusOnline"))
        assertFalse("P1/PHIL-03: GoatInboxControls must not use green statusOnline", inboxControls.contains("statusOnline"))
        assertFalse("P1/PHIL-03: GoatLibraryComponents must not use green statusOnline", libraryComponents.contains("statusOnline"))
    }

    @Test
    fun p1_noNestedCardBordersOrTripleMarkedSelectionsAndAccessibilityIntact() {
        val libraryComponents = source("designsystem/components/GoatLibraryComponents.kt")
        val inboxControls = source("designsystem/components/GoatInboxControls.kt")
        val header = source("navigation/WorkspaceTabHeader.kt")
        val goatHeader = source("designsystem/components/GoatHeader.kt")

        // Library rows use one shared card, without another nested surface.
        val libraryRowBlock = functionBody(libraryComponents, "fun GoatLibraryRow(")
        assertFalse("P1/PHIL-01: GoatLibraryRow must not wrap each row in a nested Surface", libraryRowBlock.contains("Surface("))

        // GoatInboxExpanded uses a recessed groupedCard well without nested BorderStroke.
        val inboxExpandedBlock = functionBody(inboxControls, "fun GoatInboxExpanded(")
        assertFalse("P1/PHIL-01: GoatInboxExpanded must not add nested BorderStroke", inboxExpandedBlock.contains("BorderStroke"))

        // Topbar icon buttons stay borderless with 48dp hit target and TalkBack contentDescription.
        assertFalse("DESIGN.md §3.4 NO 5: WorkspaceTabHeader icons stay borderless", header.contains(".border("))
        assertTrue("GoatHeader keeps 48dp touch targets", goatHeader.contains("GoatLayout.MinTouchTarget"))
        assertTrue("GoatHeader exposes TalkBack contentDescription", goatHeader.contains("contentDescription"))
    }

    private fun source(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }

    private fun functionBody(text: String, signature: String): String {
        val start = text.indexOf(signature)
        assertTrue("missing $signature", start >= 0)
        val next = Regex("""\n(@Composable|internal |private |@OptIn)""").find(text, start + signature.length)
        return text.substring(start, next?.range?.first ?: text.length)
    }
}
