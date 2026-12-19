package si.goat.mobile.ui.workspace

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.core.FleetSelectionState
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.core.fleetMachines
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.ui.components.fleet.FleetSwitcherSheet
import si.goat.mobile.ui.components.fleet.MachinePill
import si.goat.mobile.ui.features.pairing.openAddEnvironment

/** Lane A2's fleet selection (RN fleetModel.ts:523-812), observable by the shell. */
internal class WorkspaceFleet(private val store: FleetSelectionStore) {
    var selection: FleetSelectionState by mutableStateOf(store.state)
        private set

    fun select(id: String?) {
        store.select(id)
        selection = store.state
    }

    fun togglePin(id: String) {
        store.togglePin(id)
        selection = store.state
    }
}

/**
 * The shell's machine selection, shared with tab bodies: RN's Inbox filters by it and Library and the account
 * menu read it (InboxTabScreen.tsx:430, LibraryTabScreen.tsx:154, AccountMenuPopover.tsx:157). Null outside
 * the workspace shell.
 */
internal val LocalWorkspaceFleet = staticCompositionLocalOf<WorkspaceFleet?> { null }

@Composable
internal fun rememberWorkspaceFleet(): WorkspaceFleet {
    val context = LocalContext.current.applicationContext
    return remember(context) {
        WorkspaceFleet(FleetSelectionStore(FleetPreferences(context.getSharedPreferences("goat.fleet.ui", Context.MODE_PRIVATE))))
    }
}

/**
 * RN's pairing entry, Add Environment (`openSettings(navigation, "SettingsEnvironmentNew")`), through lane A5's
 * `openAddEnvironment`; null while the page is unregistered. The tab and header Pair buttons pass no intent,
 * so with a saved machine RN shows Change machine (connectHubIntent.ts:6-16).
 */
internal fun pairingEntry(navigator: GoatNavigator): (() -> Unit)? =
    pairingEntryWithIntent(navigator)?.let { open -> { open(null) } }

/**
 * The same entry taking RN's `intent` param: "Pair another machine" passes [ConnectHubIntent.ADD_SERVER]
 * (SettingsEnvironmentsRouteScreen.tsx:271), which adds a machine instead of replacing the current one.
 */
internal fun pairingEntryWithIntent(navigator: GoatNavigator): ((ConnectHubIntent?) -> Unit)? =
    if (navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) {
        { intent -> navigator.openAddEnvironment(intent) }
    } else {
        null
    }

/**
 * The Bots header title (BotsTabScreen.tsx:761-774): the machine pill, which opens the fleet sheet, or Add
 * Environment when no machine is paired. Null (the plain title) when there is no machine and pairing has no
 * registered screen, so the pill never offers a dead "Pair machine".
 */
internal fun botsMachinePillTitle(
    snapshot: WorkspaceSnapshot,
    fleet: WorkspaceFleet,
    navigator: GoatNavigator,
    onOpenFleetSheet: () -> Unit,
): (@Composable () -> Unit)? {
    val hosts = snapshot.hosts
    val pair = pairingEntry(navigator)
    if (hosts.isEmpty() && pair == null) return null
    val selected = hosts.firstOrNull { it.id == fleet.selection.selectedMachineId }
    return {
        MachinePill(
            machineName = selected?.name,
            onlineCount = hosts.count { it.isOnline },
            totalCount = hosts.size,
            needsYouCount = hosts.sumOf { it.waitingCount },
            active = selected != null,
            onClick = { if (hosts.isNotEmpty()) onOpenFleetSheet() else pair?.invoke() },
        )
    }
}

/** RN FleetSwitcherSheet from the Bots header (BotsTabScreen.tsx:956-968): all machines allowed, pins and recents. */
@Composable
internal fun WorkspaceFleetSheet(
    open: Boolean,
    onClose: () -> Unit,
    snapshot: WorkspaceSnapshot,
    fleet: WorkspaceFleet,
    navigator: GoatNavigator,
) {
    if (!open) return
    val selection = fleet.selection
    FleetSwitcherSheet(
        machines = snapshot.fleetMachines(),
        onClose = onClose,
        onSelect = { fleet.select(it) },
        onPair = pairingEntry(navigator),
        selectedId = selection.selectedMachineId,
        pinnedIds = selection.pinnedIds,
        recentIds = selection.recentIds,
        allowAllOption = true,
        onTogglePin = { fleet.togglePin(it) },
    )
}
