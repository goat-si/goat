package si.goat.mobile.ui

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
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.features.bots.botScheduleOutcomePresentation
import si.goat.mobile.ui.features.bots.botStatusPresentation
import si.goat.mobile.ui.features.bots.formatBotStatusSubtitle
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricOutcome
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.inbox.inboxKindBadgeSpec
import si.goat.mobile.ui.features.inbox.requiresBiometricProtection
import si.goat.mobile.ui.features.inbox.resolveInboxConnectionBanner
import si.goat.mobile.ui.features.inbox.resolveInboxEmptyPresentation
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.threads.ThreadGroupingMode
import si.goat.mobile.ui.features.threads.ThreadStatusFilter
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.features.threads.resolveThreadsConnectionBanner
import si.goat.mobile.ui.features.threads.resolveThreadsEmptyPresentation
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.workspace.WorkspaceHeaderActionKind
import si.goat.mobile.ui.workspace.WorkspaceTab
import si.goat.mobile.ui.workspace.resolveWorkspaceHeaderActionKind
import java.io.File

/** Visual quality checks for the core tabs. */
class Wave7CCoreTabsVisualQualityTest {
    // ---- P1: 12sp floor, PHIL-01..07, touch targets, TalkBack ----

    @Test
    fun p1_typographyEnforces12spFloorAndNoSubFloorLabelSmallInOwnedUi() {
        val ownedFiles = listOf(
            "ui/components/GoatCommonComponents.kt",
            "ui/workspace/WorkspaceShell.kt",
            "ui/workspace/WorkspaceTabHeader.kt",
            "ui/workspace/WorkspaceNavChrome.kt",
            "ui/features/bots/BotsScreen.kt",
            "ui/features/bots/BotsComponents.kt",
            "ui/features/threads/ThreadsScreen.kt",
            "ui/features/threads/ThreadsComponents.kt",
            "ui/features/inbox/InboxScreen.kt",
            "ui/features/inbox/InboxComponents.kt",
            "ui/features/library/LibraryScreen.kt",
            "ui/components/GoatLibraryComponents.kt",
            "ui/features/pairing/PairingScreen.kt",
            "ui/features/pairing/PairingComponents.kt",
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
            assertNull(botStatusPresentation(BotRunStatus.ONLINE, palette))
            assertNull(botStatusPresentation(BotRunStatus.IDLE, palette))
            assertNull(botScheduleOutcomePresentation(BotScheduleOutcome.SUCCESS, palette))
            assertNull(inboxKindBadgeSpec(InboxItemKind.RUN_DONE, palette))

            // PHIL-03: Running states stay monochrome (never chromatic green statusOnline).
            val runningBot = botStatusPresentation(BotRunStatus.RUNNING, palette)!!
            assertNotEquals(palette.statusOnline, runningBot.contentColor)
            assertNotEquals(palette.statusOnline, runningBot.dotColor)

            val runningSchedule = botScheduleOutcomePresentation(BotScheduleOutcome.RUNNING, palette)!!
            assertNotEquals(palette.statusOnline, runningSchedule.contentColor)

            val runningInbox = inboxKindBadgeSpec(InboxItemKind.RUN_ACTIVE, palette)!!
            assertNotEquals(palette.statusOnline, runningInbox.contentColor)

            // Live signals & genuine failures still surface clearly.
            assertEquals(palette.attention, botStatusPresentation(BotRunStatus.NEEDS_ATTENTION, palette)!!.contentColor)
            assertEquals(palette.danger, botScheduleOutcomePresentation(BotScheduleOutcome.FAILED, palette)!!.contentColor)

            // C-Gate P2: Resolved approvals/decisions mute to neutral monochrome (no stale attention tint).
            assertEquals(
                palette.foregroundMuted,
                inboxKindBadgeSpec(InboxItemKind.APPROVAL, palette, isResolved = true)!!.contentColor,
            )
        }

        // C-Gate P2: Idle bot subtitle strips redundant "Idle · " prefix.
        val idleBot = PreviewGoatCoreClient().workspace.value.bots.first { it.status == BotRunStatus.IDLE }
        val subtitle = formatBotStatusSubtitle(idleBot)
        assertFalse("idle bot subtitle must not repeat Idle prefix: $subtitle", subtitle.contains("Idle", ignoreCase = true))
        assertTrue("idle bot subtitle preserves environment & sync time: $subtitle", subtitle.contains("synced 12m ago"))

        val botsComponents = source("ui/features/bots/BotsComponents.kt")
        val threadsComponents = source("ui/features/threads/ThreadsComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val libraryComponents = source("ui/components/GoatLibraryComponents.kt")
        val pairingComponents = source("ui/features/pairing/PairingComponents.kt")

        assertFalse("P1/PHIL-02: BotsComponents must not render 'Online' badge", botsComponents.contains("\"Online\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'Idle' badge", botsComponents.contains("\"Idle\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'OK' badge", botsComponents.contains("\"OK\""))
        assertFalse("P1/PHIL-02: InboxComponents must not render 'Completed' badge", inboxComponents.contains("\"Completed\""))
        assertTrue("P1: Unread finished inbox row must emphasize title with SemiBold 600", inboxComponents.contains("isUnreadFinished") && inboxComponents.contains("FontWeight.SemiBold"))

        assertFalse("P1/PHIL-03: BotsComponents must not use green statusOnline", botsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsComponents must not use green statusOnline", threadsComponents.contains("statusOnline"))
        assertFalse(
            "P1/PHIL-03: ThreadsComponents must not paint chromatic PR rainbow on default list rows",
            threadsComponents.contains("prOpen") || threadsComponents.contains("prMerged") || threadsComponents.contains("prClosed"),
        )
        assertFalse("P1/PHIL-03: InboxComponents must not use green statusOnline", inboxComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: LibraryComponents must not use green statusOnline", libraryComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: PairingComponents must not use green statusOnline", pairingComponents.contains("statusOnline"))
    }

    @Test
    fun p1_noNestedCardBordersOrTripleMarkedSelectionsAndAccessibilityIntact() {
        val pairingComponents = source("ui/features/pairing/PairingComponents.kt")
        val libraryComponents = source("ui/components/GoatLibraryComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val header = source("ui/workspace/WorkspaceTabHeader.kt")

        // Library rows use one shared card, without another nested surface.
        val libraryRowBlock = functionBody(libraryComponents, "fun GoatLibraryRow(")
        assertFalse("P1/PHIL-01: Library rows must not nest a Surface", libraryRowBlock.contains("Surface("))

        // HostSwitcherRow: single mark (ink fill only — no border, no trailing Check icon).
        val switcherRowBlock = functionBody(pairingComponents, "private fun HostSwitcherRow(")
        assertFalse("P1/PHIL-01: HostSwitcherRow must not carry Check icon alongside fill", switcherRowBlock.contains("Icons.Rounded.Check"))
        assertFalse("P1/PHIL-01: HostSwitcherRow must not carry nested card border", switcherRowBlock.contains("BorderStroke"))
        assertTrue("HostSwitcherRow keeps >= 48dp touch target", switcherRowBlock.contains("GoatTokens.MinTouchTarget"))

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

        // C-Gate P2: PairingEntryCard renders inline borderless status strip (no nested bordered GoatFeedbackBanner).
        val pairingScreen = source("ui/features/pairing/PairingScreen.kt")
        val entryCard = functionBody(pairingScreen, "private fun PairingEntryCard(")
        assertFalse("P1/PHIL-01: PairingEntryCard must not nest bordered GoatFeedbackBanner", entryCard.contains("GoatFeedbackBanner("))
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
