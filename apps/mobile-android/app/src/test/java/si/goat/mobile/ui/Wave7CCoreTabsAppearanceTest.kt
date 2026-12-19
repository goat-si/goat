package si.goat.mobile.ui

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotScheduleOutcome
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricOutcome
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.inbox.inboxKindBadgeSpec
import si.goat.mobile.ui.features.inbox.requiresBiometricProtection
import si.goat.mobile.ui.features.inbox.resolveInboxConnectionBanner
import si.goat.mobile.ui.features.inbox.resolveInboxEmptyPresentation
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.threads.ThreadsCatalogEmptyInput
import si.goat.mobile.ui.features.threads.ThreadsEmptyActionKind
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.features.threads.deriveThreadsEmptyState
import si.goat.mobile.ui.features.threads.toThreadsCatalogEmptyInput
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.workspace.WorkspaceHeaderActionKind
import si.goat.mobile.ui.workspace.WorkspaceTab
import si.goat.mobile.ui.workspace.isLibrarySectionNavigable
import si.goat.mobile.ui.workspace.resolveWorkspaceHeaderActionKind
import java.io.File

/**
 * Wave 7C-Android (Audit-N1) quality, security, and Recessed Precision PHIL-01..07 regression tests
 * covering Core 4 Tabs, Workspace Shell, and Pairing.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class Wave7CCoreTabsAppearanceTest {
    // ---- P1: 12sp floor, PHIL-01..07, touch targets, TalkBack ----

    @Test
    fun p1_typographyEnforces12spFloorAndNoSubFloorLabelSmallInOwnedUi() {
        val ownedFiles = listOf(
            "ui/components/GoatCommonComponents.kt",
            "ui/workspace/WorkspaceShell.kt",
            "ui/workspace/WorkspaceTabHeader.kt",
            "ui/workspace/WorkspaceNavChrome.kt",
            "ui/features/bots/BotsScreen.kt",
            "ui/features/bots/BotsRosterContent.kt",
            "ui/features/threads/ThreadsScreen.kt",
            "ui/features/threads/ThreadsTabHeader.kt",
            "ui/features/threads/ThreadsFilterRow.kt",
            "ui/features/threads/ThreadsComponents.kt",
            "ui/features/threads/ThreadsRowMetaComponents.kt",
            "ui/features/threads/ThreadsRowContextMenu.kt",
            "ui/features/threads/ThreadsActionDialogs.kt",
            "ui/features/threads/ThreadsSectionComponents.kt",
            "ui/features/threads/ThreadsTerminalsView.kt",
            "ui/features/threads/ThreadsEmptyBody.kt",
            "ui/features/threads/OfflineHubRecoveryBanner.kt",
            "ui/components/GoatWorkspaceControls.kt",
            "ui/components/GoatEmptyAndRosterComponents.kt",
            "ui/components/GoatListSectionComponents.kt",
            "ui/components/GoatRowInteractionComponents.kt",
            "ui/features/inbox/InboxScreen.kt",
            "ui/features/inbox/InboxComponents.kt",
            "ui/features/library/LibraryScreen.kt",
            "ui/features/library/LibraryComponents.kt",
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
            // PHIL-02: Default / healthy / completed states are silent (null badge).
            assertNull(inboxKindBadgeSpec(InboxItemKind.RUN_DONE, palette))

            // PHIL-03: Running states stay monochrome (never chromatic green statusOnline).
            val runningInbox = inboxKindBadgeSpec(InboxItemKind.RUN_ACTIVE, palette)!!
            assertNotEquals(palette.statusOnline, runningInbox.contentColor)

            // Live signals & genuine failures still surface clearly.

            // C-Gate P2: Resolved approvals/decisions mute to neutral monochrome (no stale attention tint).
            assertEquals(
                palette.foregroundMuted,
                inboxKindBadgeSpec(InboxItemKind.APPROVAL, palette, isResolved = true)!!.contentColor,
            )
        }

        // RN BotsTabScreen.rosterStatus.ts:105-133: settled bots show purpose, without an Idle badge.
        val bot = si.goat.mobile.core.BotRosterEntry("member", "Helper", purpose = "Support")
        assertEquals("Support", si.goat.mobile.core.botStatusLine(bot, "Mac", 0).subtitle)

        val botsComponents = source("ui/features/bots/BotsRosterContent.kt")
        val threadsComponents = source("ui/features/threads/ThreadsComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val libraryComponents = source("ui/features/library/LibraryComponents.kt")

        assertFalse("P1/PHIL-02: BotsComponents must not render 'Online' badge", botsComponents.contains("\"Online\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'Idle' badge", botsComponents.contains("\"Idle\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'OK' badge", botsComponents.contains("\"OK\""))
        assertFalse("P1/PHIL-02: InboxComponents must not render 'Completed' badge", inboxComponents.contains("\"Completed\""))
        assertTrue("P1: Unread finished inbox row must emphasize title with SemiBold 600", inboxComponents.contains("isUnreadFinished") && inboxComponents.contains("FontWeight.SemiBold"))

        val threadsSectionComponents = source("ui/features/threads/ThreadsSectionComponents.kt")
        assertFalse("P1/PHIL-03: BotsComponents must not use green statusOnline", botsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsComponents must not use green statusOnline", threadsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsSectionComponents must not use green statusOnline", threadsSectionComponents.contains("statusOnline"))
        // TICKET-09 / pass-3 N2-08: RN Android thread rows are flat (no BorderStroke card, no MoreVert
        // overflow button) and gate the interactive PR control on navigator.canOpen.
        assertFalse("TICKET-09: ThreadsComponents must use flat rows, not bordered cards", threadsComponents.contains("BorderStroke"))
        assertFalse("TICKET-09: ThreadsComponents must not show fabricated MoreVert overflow button", threadsComponents.contains("MoreVert"))
        assertTrue(
            "pass-3 N2-08: ThreadsComponents must gate PR control on navigator.canOpen",
            threadsComponents.contains("navigator.canOpen("),
        )
        assertFalse("P1/PHIL-03: InboxComponents must not use green statusOnline", inboxComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: LibraryComponents must not use green statusOnline", libraryComponents.contains("statusOnline"))
    }

    @Test
    fun p1_noNestedCardBordersOrTripleMarkedSelectionsAndAccessibilityIntact() {
        val libraryComponents = source("ui/features/library/LibraryComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val header = source("ui/workspace/WorkspaceTabHeader.kt")

        // ConnectedMachineRow: flat divider-separated row, no nested bordered Surface.
        val machineRowBlock = functionBody(libraryComponents, "private fun ConnectedMachineRow(")
        assertFalse("P1/PHIL-01: ConnectedMachineRow must not wrap each row in a nested Surface", machineRowBlock.contains("Surface("))

        // InboxItemCard commandPreview: recessed well without nested BorderStroke.
        val inboxCardBlock = functionBody(inboxComponents, "internal fun InboxItemCard(")
        val cmdIdx = inboxCardBlock.indexOf("commandPreview")
        assertTrue("expected commandPreview in InboxItemCard", cmdIdx >= 0)
        val cmdSection = inboxCardBlock.substring(cmdIdx, minOf(inboxCardBlock.length, cmdIdx + 500))
        assertFalse("P1/PHIL-01: commandPreview inside InboxItemCard must not add nested BorderStroke", cmdSection.contains("BorderStroke"))

        // Topbar icon buttons stay borderless with 48dp hit target and TalkBack contentDescription.
        assertFalse("DESIGN.md §3.4 NO 5: WorkspaceTabHeader icons stay borderless", header.contains(".border("))
        assertTrue("WorkspaceTabHeader keeps 48dp touch targets", header.contains("GoatTokens.MinTouchTarget"))
        assertTrue("WorkspaceTabHeader merges semantics with contentDescription", header.contains("mergeDescendants = true"))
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
