package si.goat.mobile.navigation

import android.content.pm.ActivityInfo
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.LibrarySectionId

/** What the dock's composer row offers (RN WorkspaceMuseDock.tsx:147-171). */
enum class DockComposer { MESSAGE_GOAT, NEW_THREAD, NEW_TERMINAL }

/**
 * The composer row for the selected tab, or null when the row is not shown: only Bots and Threads, never while
 * Settings is open (WorkspaceMuseDock.tsx:147). The Terminals filter turns the Threads row into New terminal
 * only when a launcher exists (:149-150). An action whose screen is not registered stays hidden (lane rule).
 */
fun resolveDockComposer(
    tab: WorkspaceTab,
    settingsOpen: Boolean,
    canMessageGoat: Boolean,
    canStartNewTask: Boolean,
    terminalsFilterOn: Boolean,
    canOpenTerminalLauncher: Boolean,
): DockComposer? = when {
    settingsOpen -> null
    tab == WorkspaceTab.BOTS -> DockComposer.MESSAGE_GOAT.takeIf { canMessageGoat }
    tab != WorkspaceTab.THREADS -> null
    terminalsFilterOn && canOpenTerminalLauncher -> DockComposer.NEW_TERMINAL
    canStartNewTask -> DockComposer.NEW_THREAD
    else -> null
}

/**
 * The room at the bottom of the workspace tabs. [contentPadding] is what the floating dock layout reports: what the
 * dock covers (its height and the navigation bar under it), or the keyboard while the dock is hidden for it.
 *
 * Lists scroll under the dock, so with the dock they keep [WorkspaceBottomSpace.listClearance] of what it covers plus
 * RN's 12 gap (RN museDockBottomClearance, workspace-tabs-state.ts:154-159, WorkspaceRootScreen.android.tsx:183-209).
 * The keyboard is different: nothing may scroll or sit under it, so the panes end at its top
 * ([WorkspaceBottomSpace.keyboardInset]), as an adjustResize window does, and lists keep RN's 16 above it. A field
 * or a Submit button at the bottom of a tab then stays in sight while the person types.
 */
fun workspaceBottomSpace(contentPadding: Dp, keyboardUp: Boolean): WorkspaceBottomSpace =
    if (keyboardUp) {
        WorkspaceBottomSpace(keyboardInset = contentPadding, listClearance = 16.dp)
    } else {
        WorkspaceBottomSpace(keyboardInset = 0.dp, listClearance = contentPadding + 12.dp)
    }

/** [keyboardInset] pads the tab panes; [listClearance] is the room a list leaves at its end ([LocalWorkspaceDockClearance]). */
data class WorkspaceBottomSpace(val keyboardInset: Dp, val listClearance: Dp)

/**
 * The dictation pill's floor above the phone dock: RN's Android pill offset assumes a 56dp FAB
 * (EdgeDictationPill.tsx:68-71) and would sit over the dock's composer row, so while the dock shows the pill
 * keeps 12dp above what the dock covers (coordinator, pass 12). Zero when no dock shows.
 */
fun dictationPillFloor(dockCovers: Dp, dockShowing: Boolean): Dp = if (dockShowing && dockCovers > 0.dp) dockCovers + 12.dp else 0.dp

/**
 * RN `androidFallbackBackTab` (workspace-tabs-state.ts:201-208): Back on another tab returns to Bots; on Bots
 * there is nothing to return to and the system may leave the app. All four tabs are always enabled.
 */
fun androidFallbackBackTab(current: WorkspaceTab): WorkspaceTab? = WorkspaceTab.BOTS.takeIf { current != it }

/**
 * Library sections that open a screen: only those whose RN route is registered. RN's Library has no Archive
 * section (LibraryTabScreen.tsx:383-385), so Archive never opens anything (pass-3 N1-03).
 */
fun workspaceNavigableLibrarySections(canOpen: (GoatRouteName) -> Boolean): Set<LibrarySectionId> =
    if (canOpen(GoatRouteName.PullRequests)) setOf(LibrarySectionId.PULL_REQUESTS) else emptySet()

/**
 * What a bot card does (BotsTabScreen.tsx:495-507): RN opens the bot's GOAT Bot chat with selectDetail. Null while
 * GoatBot has no registered screen, so the card is not a tap target; never a thread in its place (pass-3 N1-03,
 * the trunk's "bot:" thread). The native roster has no roster environment, so only the bot id is passed.
 */
fun botCardAction(navigator: GoatNavigator): ((BotSummary) -> Unit)? =
    if (navigator.canOpen(GoatRouteName.GoatBot)) {
        { bot -> navigator.selectDetail(GoatRoute.GoatBot(botId = bot.id, rosterEnvironmentId = bot.rosterEnvironmentId)) }
    } else {
        null
    }

/** The account menu rows, in RN order and groups (AccountMenuPopover.tsx:294-346). */
enum class AccountMenuRow { ACCOUNT, PAIRED_HOSTS, PULL_REQUESTS, MEDIA_STUDIO, USAGE, SETTINGS, PAIR_MACHINE }

data class AccountMenuRows(val primary: List<AccountMenuRow>, val secondary: List<AccountMenuRow>)

/**
 * The rows the menu shows: RN's rows (Media Studio only with a machine, :314) minus those whose screen is not
 * registered. A Settings page row needs only its page: it opens over the Settings list while lane 12F's list is
 * registered and on its own until then ([openSettingsPage]), as lane A5's Add Environment does.
 */
fun accountMenuRows(canOpen: (GoatRouteName) -> Boolean, machineCount: Int): AccountMenuRows {
    fun settingsPage(name: GoatRouteName) = canOpen(name)
    val primary = buildList {
        if (settingsPage(GoatRouteName.SettingsAccount)) add(AccountMenuRow.ACCOUNT)
        if (settingsPage(GoatRouteName.SettingsEnvironments)) add(AccountMenuRow.PAIRED_HOSTS)
        if (canOpen(GoatRouteName.PullRequests)) add(AccountMenuRow.PULL_REQUESTS)
        if (machineCount > 0 && canOpen(GoatRouteName.MediaStudio)) add(AccountMenuRow.MEDIA_STUDIO)
        if (settingsPage(GoatRouteName.SettingsUsage)) add(AccountMenuRow.USAGE)
    }
    val secondary = buildList {
        if (canOpen(GoatRouteName.Settings)) add(AccountMenuRow.SETTINGS)
        if (settingsPage(GoatRouteName.SettingsEnvironmentNew)) add(AccountMenuRow.PAIR_MACHINE)
    }
    return AccountMenuRows(primary, secondary)
}

/**
 * RN `openSettings(navigation, page)`: the page over the Settings list. Until lane 12F registers the list
 * (pass-6 N7-501) the registered page opens on its own, so Back returns to where it was opened.
 */
fun openSettingsPage(navigator: GoatNavigator, name: GoatRouteName): Boolean {
    val page = GoatRoute.settingsPageRoute(name) ?: return false
    return if (navigator.canOpen(GoatRouteName.Settings)) navigator.openSettings(page) else navigator.navigate(page)
}

/** The account menu's status line (AccountMenuPopover.tsx:165-176): no hosts, or online of paired. */
sealed interface MachineStatus {
    data object NoHosts : MachineStatus
    data class Online(val online: Int, val total: Int) : MachineStatus
}

fun machineStatus(hosts: List<HostConnectionSummary>): MachineStatus =
    if (hosts.isEmpty()) MachineStatus.NoHosts else MachineStatus.Online(hosts.count { it.isOnline }, hosts.size)

/**
 * Where the Media Studio row goes (AccountMenuPopover.tsx:155-162, 194-204): the selected machine, else the only
 * machine, else null for the in-menu machine list.
 */
fun mediaStudioTarget(hosts: List<HostConnectionSummary>, selectedMachineId: String?): String? =
    hosts.firstOrNull { it.id == selectedMachineId }?.id ?: hosts.singleOrNull()?.id

/** The row's badge: the selected machine's name when there are several machines (:318-322). */
fun mediaStudioBadge(hosts: List<HostConnectionSummary>, selectedMachineId: String?): String? =
    if (hosts.size > 1) hosts.firstOrNull { it.id == selectedMachineId }?.name?.takeIf { it.isNotBlank() } else null

/**
 * RN's Android orientation rule (withAndroidTabletOrientation.cjs:13-20, app.config.ts:271): phones stay in
 * portrait; multi-window and windows at least 600dp on their smallest side follow the user's rotation.
 */
fun phoneOrientation(smallestScreenWidthDp: Int, inMultiWindow: Boolean): Int =
    if (inMultiWindow || smallestScreenWidthDp >= 600) {
        ActivityInfo.SCREEN_ORIENTATION_FULL_USER
    } else {
        ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
    }
