package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.*
import si.goat.mobile.R
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatInboxPill
import si.goat.mobile.ui.components.GoatInboxEmpty
import si.goat.mobile.ui.components.GoatInboxGroup
import si.goat.mobile.ui.components.GoatInboxLoadingSkeleton
import si.goat.mobile.ui.components.GoatInboxNoMatches
import si.goat.mobile.ui.components.GoatInboxRow
import si.goat.mobile.ui.components.GoatInboxUnreachable
import si.goat.mobile.ui.components.fleet.FleetSwitcherSheet
import si.goat.mobile.ui.components.fleet.MachinePill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** RN features/workspace/InboxTabScreen.tsx:329-392, 812-1330. */
@Composable
fun InboxScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: InboxViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val fleet = remember { FleetSelectionStore(FleetPreferences(context.getSharedPreferences("goat.fleet.ui", 0))) }
    val fleetState by fleet.stateFlow.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val client = coreClient as? InboxQueueClient
    val emptyQueue = remember { mutableStateOf(InboxQueueSnapshot()) }
    val queue by (client?.inboxQueue?.collectAsStateWithLifecycle() ?: emptyQueue)
    var mode by remember { mutableStateOf(InboxDisplayMode.GROUPED) }
    var kind by remember { mutableStateOf<InboxQueueKind?>(null) }
    var expanded by remember { mutableStateOf<String?>(null) }
    var fleetOpen by remember { mutableStateOf(false) }
    var unreachableOpen by remember { mutableStateOf(false) }
    val navigator = LocalGoatNavigator.current
    val canPair = navigator.canOpen(GoatRouteName.Settings) && navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)
    val pair: (() -> Unit)? = if (canPair) ({
        navigator.openSettings(requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew)))
    }) else null
    val machines = workspace.fleetMachines()
    val state = InboxQueueState(queue.items, queue.isLoading, selectedMachineId = fleetState.selectedMachineId,
        selectedKind = kind, expandedId = expanded, mode = mode)
    val colors = GoatTheme.colors

    if (queue.items.isEmpty() && !queue.isLoading && queue.unreachable.isEmpty()) {
        GoatInboxEmpty(modifier.background(colors.screen))
        return
    }
    Column(modifier.fillMaxSize().background(colors.screen).verticalScroll(rememberScrollState())
        .padding(horizontal = 16.dp, vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            val countLine = state.count?.let { (kind, value) -> stringResource(when (kind) {
                InboxCountKind.LOADED -> R.string.inbox_queue_loaded
                InboxCountKind.NEED_YOU -> R.string.inbox_queue_need_you
                InboxCountKind.WITH_AGENTS -> R.string.inbox_queue_with_agents
            }, value) }.orEmpty()
            Text(countLine, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
            if (state.showModeSwitch) Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                GoatInboxPill(stringResource(R.string.inbox_queue_grouped), mode == InboxDisplayMode.GROUPED) { mode = InboxDisplayMode.GROUPED }
                GoatInboxPill(stringResource(R.string.inbox_queue_focus), mode == InboxDisplayMode.FOCUS) { mode = InboxDisplayMode.FOCUS }
            }
        }
        if (queue.items.isNotEmpty() || machines.isNotEmpty()) {
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (machines.isNotEmpty() || pair != null) {
                    Box(Modifier.width(200.dp), propagateMinConstraints = true) {
                        MachinePill(machines.find { it.id == fleetState.selectedMachineId }?.label,
                            machines.count { it.status == FleetStatus.ONLINE }, machines.size, queue.items.size,
                            active = fleetState.selectedMachineId != null,
                            onClick = if (machines.isEmpty()) pair else ({ fleetOpen = true }))
                    }
                }
                inboxVisibleKinds(queue.items).forEach { chip ->
                    GoatInboxPill(if (chip == null) stringResource(R.string.inbox_queue_all) else inboxKindLabel(chip, true), kind == chip,
                        count = if (chip == null) queue.items.size else queue.items.count { it.kind == chip }) { kind = chip }
                }
            }
        }
        if (queue.isLoading) {
            Text(stringResource(if (queue.items.isEmpty()) R.string.inbox_queue_loading else R.string.inbox_queue_checking),
                style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (queue.items.isEmpty()) GoatInboxLoadingSkeleton()
        }
        if (queue.unreachable.isNotEmpty()) {
            val count = queue.unreachable.map { it.machineId }.distinct().size
            GoatInboxUnreachable(count, unreachableOpen || queue.items.isEmpty() && count == 1,
                queue.unreachable.map { it.message }) { unreachableOpen = !unreachableOpen }
        }
        if (state.filteredItems.isEmpty() && queue.items.isNotEmpty()) {
            GoatInboxNoMatches()
        } else {
            val visible = if (mode == InboxDisplayMode.FOCUS) state.filteredItems.take(1) else state.filteredItems
            visible.groupBy { it.machineId to it.machineLabel }.forEach { (machine, items) ->
                GoatInboxGroup(machine.second, items.size) {
                    items.forEachIndexed { index, item ->
                        if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                        val open = expanded == item.id || mode == InboxDisplayMode.FOCUS
                        val kindLabel = inboxKindLabel(item.kind, false)
                        GoatInboxRow(item.title, "$kindLabel · ${item.threadTitle}", kindLabel, open) {
                            expanded = state.toggleRow(item.id).expandedId
                        }
                        if (open) Column(Modifier.fillMaxWidth().background(colors.groupedCard).padding(16.dp)) {
                            Text(item.detail ?: item.title, color = colors.foreground)
                            item.questions.forEach { Text(it.text, color = colors.foregroundMuted) }
                            item.routing.parent?.let { Text(it, color = colors.foregroundMuted) }
                        }
                    }
                }
            }
        }
    }
    if (fleetOpen) FleetSwitcherSheet(machines = machines, selectedId = fleetState.selectedMachineId,
        pinnedIds = fleetState.pinnedIds, recentIds = fleetState.recentIds, allowAllOption = true,
        onClose = { fleetOpen = false }, onSelect = fleet::select, onPair = pair, onTogglePin = fleet::togglePin)
}

/** RN features/workspace/InboxTabScreen.tsx:745-768, 800-809. */
@Composable
private fun inboxKindLabel(kind: InboxQueueKind, plural: Boolean): String = stringResource(when (kind) {
    InboxQueueKind.APPROVAL -> if (plural) R.string.inbox_queue_approvals else R.string.inbox_queue_approval
    InboxQueueKind.QUESTION -> if (plural) R.string.inbox_queue_questions else R.string.inbox_queue_question
    InboxQueueKind.DECISION -> if (plural) R.string.inbox_queue_decisions else R.string.inbox_queue_decision
    InboxQueueKind.HANDOFF -> if (plural) R.string.inbox_queue_handoffs else R.string.inbox_queue_handoff
    InboxQueueKind.SECRET -> if (plural) R.string.inbox_queue_secrets else R.string.inbox_queue_secret
})
