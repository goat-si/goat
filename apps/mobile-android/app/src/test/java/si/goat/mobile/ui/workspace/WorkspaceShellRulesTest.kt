package si.goat.mobile.ui.workspace

import android.content.pm.ActivityInfo
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.AccountMenuRow
import si.goat.mobile.navigation.DockComposer
import si.goat.mobile.navigation.MachineStatus
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.accountMenuRows
import si.goat.mobile.navigation.androidFallbackBackTab
import si.goat.mobile.navigation.botCardAction
import si.goat.mobile.navigation.dictationPillFloor
import si.goat.mobile.navigation.machineStatus
import si.goat.mobile.navigation.mediaStudioBadge
import si.goat.mobile.navigation.mediaStudioTarget
import si.goat.mobile.navigation.phoneOrientation
import si.goat.mobile.navigation.resolveDockComposer
import si.goat.mobile.navigation.WorkspaceBottomSpace
import si.goat.mobile.navigation.workspaceBottomSpace

/** RN Android shell rules (WorkspaceMuseDock.tsx, AccountMenuPopover.tsx, workspace-tabs-state.ts). */
class WorkspaceShellRulesTest {
    private fun host(id: String, online: Boolean, name: String = id) =
        HostConnectionSummary(id, name, ConnectionRouteKind.PEN_RELAY, "", isActive = false, isOnline = online)

    @Test
    fun theComposerRowFollowsTheTabSettingsAndRegisteredActions() {
        fun composer(tab: WorkspaceTab, settings: Boolean = false, goat: Boolean = true, task: Boolean = true, terminals: Boolean = false, launcher: Boolean = true) =
            resolveDockComposer(tab, settings, goat, task, terminals, launcher)
        assertEquals(DockComposer.MESSAGE_GOAT, composer(WorkspaceTab.BOTS))
        assertEquals(DockComposer.NEW_THREAD, composer(WorkspaceTab.THREADS))
        assertEquals(DockComposer.NEW_TERMINAL, composer(WorkspaceTab.THREADS, terminals = true))
        // The Terminals filter without a launcher keeps New thread (WorkspaceMuseDock.tsx:149-150).
        assertEquals(DockComposer.NEW_THREAD, composer(WorkspaceTab.THREADS, terminals = true, launcher = false))
        assertNull(composer(WorkspaceTab.INBOX))
        assertNull(composer(WorkspaceTab.LIBRARY))
        assertNull(composer(WorkspaceTab.BOTS, settings = true))
        // Unregistered actions stay hidden.
        assertNull(composer(WorkspaceTab.BOTS, goat = false))
        assertNull(composer(WorkspaceTab.THREADS, task = false))
    }

    @Test
    fun dockClearanceMatchesRnAndTheKeyboardShortensThePanes() {
        // The dock: lists scroll under it and keep RN's 12 above what it covers.
        assertEquals(WorkspaceBottomSpace(keyboardInset = 0.dp, listClearance = 180.dp + 12.dp), workspaceBottomSpace(180.dp, keyboardUp = false))
        // The keyboard (P0-20): the panes end at its top, and lists keep RN's 16 above it.
        assertEquals(WorkspaceBottomSpace(keyboardInset = 300.dp, listClearance = 16.dp), workspaceBottomSpace(300.dp, keyboardUp = true))
    }

    @Test
    fun backOnAnotherTabReturnsToBotsAndBotsLetsTheSystemLeave() {
        assertEquals(WorkspaceTab.BOTS, androidFallbackBackTab(WorkspaceTab.INBOX))
        assertEquals(WorkspaceTab.BOTS, androidFallbackBackTab(WorkspaceTab.THREADS))
        assertEquals(WorkspaceTab.BOTS, androidFallbackBackTab(WorkspaceTab.LIBRARY))
        assertNull(androidFallbackBackTab(WorkspaceTab.BOTS))
    }

    @Test
    fun accountMenuShowsRnRowsInOrderOnlyForRegisteredScreens() {
        val all = accountMenuRows({ true }, machineCount = 2)
        assertEquals(
            listOf(AccountMenuRow.ACCOUNT, AccountMenuRow.PAIRED_HOSTS, AccountMenuRow.PULL_REQUESTS, AccountMenuRow.MEDIA_STUDIO, AccountMenuRow.USAGE),
            all.primary,
        )
        assertEquals(listOf(AccountMenuRow.SETTINGS, AccountMenuRow.PAIR_MACHINE), all.secondary)
        // Media Studio needs a machine (AccountMenuPopover.tsx:314).
        assertEquals(false, AccountMenuRow.MEDIA_STUDIO in accountMenuRows({ true }, machineCount = 0).primary)
        val trunkToday = accountMenuRows({ it == GoatRouteName.PullRequests || it == GoatRouteName.Thread }, machineCount = 3)
        assertEquals(listOf(AccountMenuRow.PULL_REQUESTS), trunkToday.primary)
        assertEquals(emptyList<AccountMenuRow>(), trunkToday.secondary)
        // A Settings page row needs only its page; without the Settings list the Settings row stays hidden
        // (pass-6 N7-501).
        val pageOnly = accountMenuRows({ it == GoatRouteName.SettingsUsage }, machineCount = 0)
        assertEquals(listOf(AccountMenuRow.USAGE), pageOnly.primary)
        assertEquals(emptyList<AccountMenuRow>(), pageOnly.secondary)
    }

    @Test
    fun statusMediaTargetAndBadgeFollowTheMachines() {
        assertEquals(MachineStatus.NoHosts, machineStatus(emptyList()))
        assertEquals(MachineStatus.Online(1, 2), machineStatus(listOf(host("a", true), host("b", false))))
        assertEquals("a", mediaStudioTarget(listOf(host("a", true)), selectedMachineId = null))
        assertNull(mediaStudioTarget(listOf(host("a", true), host("b", true)), selectedMachineId = null))
        assertEquals("b", mediaStudioTarget(listOf(host("a", true), host("b", true)), selectedMachineId = "b"))
        assertEquals("Studio", mediaStudioBadge(listOf(host("a", true), host("b", true, "Studio")), "b"))
        assertNull(mediaStudioBadge(listOf(host("a", true, "Studio")), "a"))
    }

    @Test
    fun phonesStayPortraitWhileTabletsAndMultiWindowRotate() {
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT, phoneOrientation(411, inMultiWindow = false))
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_FULL_USER, phoneOrientation(600, inMultiWindow = false))
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_FULL_USER, phoneOrientation(411, inMultiWindow = true))
    }

    @Test
    fun aBotCardOpensItsGoatBotChatOnlyWhileThatRouteIsRegistered() {
        val bot = BotSummary("bot-7", "Release Bot", "Mac Studio", BotRunStatus.RUNNING, "", activeThreadCount = 0)
        // Unregistered: no action, so the card is not a tap target (never a "bot:" thread in its place).
        assertNull(botCardAction(GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())))
        // Registered: RN selectDetail GoatBot with the bot's id (BotsTabScreen.tsx:495-507).
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.GoatBot) { } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        checkNotNull(botCardAction(navigator)).invoke(bot)
        assertEquals(listOf<GoatRoute>(GoatRoute.GoatBot(botId = "bot-7")), navigator.stack.map { it.route })
    }

    @Test
    fun theDictationPillClearsTheDockOnlyWhileItShows() {
        assertEquals(180.dp + 12.dp, dictationPillFloor(180.dp, dockShowing = true))
        assertEquals(0.dp, dictationPillFloor(180.dp, dockShowing = false))
        assertEquals(0.dp, dictationPillFloor(0.dp, dockShowing = true))
    }

    @Test
    fun deliveredLinksAreHandedOverOnceInOrder() {
        val state = GoatNavigationState()
        state.deliverLink("goat2://inbox")
        state.deliverLink("goat2://threads")
        assertEquals(2, state.pendingLinkCount)
        assertEquals(listOf("goat2://inbox", "goat2://threads"), state.takePendingLinks())
        assertEquals(emptyList<String>(), state.takePendingLinks())
    }
}
