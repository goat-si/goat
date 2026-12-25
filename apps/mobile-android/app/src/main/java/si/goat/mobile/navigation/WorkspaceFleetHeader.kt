package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.core.transport.FleetSelectionState
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.features.bots.tab.BotsTabHeaderTitle
import si.goat.mobile.features.pairing.flow.openAddEnvironment

/** Lane A2's fleet selection (RN fleetModel.ts:523-812), observable by the shell. */
internal class WorkspaceFleet(
    val store: FleetSelectionStore,
    val selection: FleetSelectionState,
) {
    fun select(id: String?) = store.select(id)
    fun togglePin(id: String) = store.togglePin(id)
}

/**
 * The shell's machine selection, shared with tab bodies: RN's Inbox filters by it and Library and the account
 * menu read it (InboxTabScreen.tsx:430, LibraryTabScreen.tsx:154, AccountMenuPopover.tsx:157). Null outside
 * the workspace shell.
 */
internal val LocalWorkspaceFleet = staticCompositionLocalOf<WorkspaceFleet?> { null }

@Composable
internal fun rememberWorkspaceFleet(): WorkspaceFleet {
    val store = checkNotNull(LocalFleetSelectionStore.current)
    val selection by store.stateFlow.collectAsStateWithLifecycle()
    return remember(store, selection) { WorkspaceFleet(store, selection) }
}

/**
 * RN's pairing entry, Add Environment (`openSettings(navigation, "SettingsEnvironmentNew")`), through lane A5's
 * `openAddEnvironment`; null while the page is unregistered. With [hasSavedMachine] it says that another machine is
 * added. Without it the page chooses from the saved machines, and never replaces one (resolveConnectHubIntent).
 */
internal fun pairingEntry(navigator: GoatNavigator, hasSavedMachine: Boolean = false): (() -> Unit)? =
    pairingEntryWithIntent(navigator)?.let { open -> { open(if (hasSavedMachine) ConnectHubIntent.ADD_SERVER else null) } }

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
 * Unified RN-parity person-routed waiting count (`!routedToAgent` across all connected hosts)
 * for the Bots header pill, matching `workspace.needsYouCount` and `InboxQueueState.count`.
 */
internal fun resolveFleetHeaderNeedsYouCount(snapshot: WorkspaceSnapshot): Int =
    snapshot.needsYouCount.coerceAtLeast(0)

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
    val pair = pairingEntry(navigator, hasSavedMachine = hosts.isNotEmpty())
    if (hosts.isEmpty() && pair == null) return null
    val selected = hosts.firstOrNull { it.id == fleet.selection.selectedMachineId }
    return {
        BotsTabHeaderTitle(
            machineName = selected?.name,
            online = hosts.count { it.isOnline },
            total = hosts.size,
            needsYou = resolveFleetHeaderNeedsYouCount(snapshot),
            active = selected != null,
            machineOnline = selected?.isOnline ?: hosts.any { it.isOnline },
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
        onPair = pairingEntry(navigator, hasSavedMachine = snapshot.hosts.isNotEmpty()),
        selectedId = selection.selectedMachineId,
        pinnedIds = selection.pinnedIds,
        recentIds = selection.recentIds,
        allowAllOption = true,
        onTogglePin = { fleet.togglePin(it) },
    )
}
