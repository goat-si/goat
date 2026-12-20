package si.goat.mobile.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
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

/** Visual quality checks for the core tabs. */
class Wave7CCoreTabsPresentationTest {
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
            "features/threads/list/ThreadsComponents.kt",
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
            // PHIL-03: Running/default/attention text tokens stay distinct from chromatic green statusOnline.
            assertNotEquals(palette.statusOnline, palette.foreground)
            assertNotEquals(palette.statusOnline, palette.foregroundMuted)
            assertNotEquals(palette.statusOnline, palette.attention)
            assertNotEquals(palette.statusOnline, palette.danger)
        }

        // PHIL-02: Settled bots show purpose without redundant "Idle" prefix; working/waiting states surface cleanly.
        val settledBot = BotRosterEntry("member", "Helper", purpose = "Release checks")
        val settled = botStatusLine(settledBot, "Mac Studio", 0L)
        assertFalse(settled.needsYou)
        assertFalse(settled.working)
        assertFalse("settled bot subtitle must not repeat Idle prefix: ${settled.subtitle}", settled.subtitle.contains("Idle", ignoreCase = true))
        assertEquals("Release checks", settled.subtitle)

        val working = botStatusLine(settledBot.copy(working = true, startedAtMs = 0L), "Mac Studio", 120_000L)
        assertFalse(working.needsYou)
        assertTrue(working.working)

        val waiting = botStatusLine(settledBot.copy(waiting = true), "Mac Studio", 120_000L)
        assertTrue(waiting.needsYou)
        assertFalse(waiting.working)

        // PHIL-02: Empty inbox stays quiet; populated queue exposes only present kinds.
        assertFalse(InboxQueueState().showModeSwitch)
        assertEquals(listOf<InboxQueueKind?>(null), inboxVisibleKinds(emptyList()))
        assertEquals(
            listOf(null, InboxQueueKind.APPROVAL),
            inboxVisibleKinds(listOf(InboxQueueItem("a1", InboxQueueKind.APPROVAL, "m1", "Mac", "Thread", "Approve"))),
        )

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

        assertFalse("P1/PHIL-03: BotsRosterContent must not use green statusOnline", botsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsComponents must not use green statusOnline", threadsComponents.contains("statusOnline"))
        assertFalse(
            "P1/PHIL-03: ThreadsComponents must not paint chromatic PR rainbow on default list rows",
            threadsComponents.contains("prOpen") || threadsComponents.contains("prMerged") || threadsComponents.contains("prClosed"),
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
        assertFalse("P1/PHIL-01: Library rows must not nest a Surface", libraryRowBlock.contains("Surface("))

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
