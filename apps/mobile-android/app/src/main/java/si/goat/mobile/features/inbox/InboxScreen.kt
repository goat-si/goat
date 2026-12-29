package si.goat.mobile.features.inbox

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.bots.string
import si.goat.mobile.R
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.designsystem.components.GoatInboxModeSwitch
import si.goat.mobile.designsystem.components.GoatInboxPill
import si.goat.mobile.designsystem.components.GoatInboxEmpty
import si.goat.mobile.designsystem.components.GoatInboxGroup
import si.goat.mobile.designsystem.components.GoatInboxLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatInboxRow
import si.goat.mobile.designsystem.components.GoatInboxUnreachable
import si.goat.mobile.designsystem.components.GoatInboxUndo
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.components.GoatInboxExpanded
import si.goat.mobile.designsystem.components.GoatInboxFocusHeader
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.designsystem.components.fleet.rememberFleetSelectionStore
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import si.goat.mobile.features.bots.LocalMarkdownClient
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.designsystem.l10n.appCopy

/** RN features/workspace/InboxTabScreen.tsx:329-392, 812-1330. */
@Composable
fun InboxScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: InboxViewModel? = null,
    modifier: Modifier = Modifier,
) = CompositionLocalProvider(LocalMarkdownClient provides coreClient) { InboxContent(coreClient, onOpenPairing, onOpenThread, viewModel, modifier) }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun InboxContent(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: InboxViewModel?,
    modifier: Modifier,
) {
    val fleet = rememberFleetSelectionStore()
    val fleetState by fleet.stateFlow.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val client = coreClient as? InboxQueueClient
    val navigator = LocalGoatNavigator.current
    val biometricAuthorizer = LocalInboxBiometricAuthorizer.current
    val sharedActions = remember(viewModel, coreClient) { viewModel?.queueViewModelFor(coreClient) }
    val actionScope = remember(client, sharedActions) {
        if (client != null && sharedActions == null) CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) else null
    }
    val actions = remember(client, sharedActions, actionScope, biometricAuthorizer) {
        sharedActions ?: client?.let { InboxQueueViewModel(it, requireNotNull(actionScope), biometricAuthorizer = biometricAuthorizer) }
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(actions, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                actions?.flush()
                actions?.clearOpenedHandoffs(clearClipboard = false)
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    DisposableEffect(actions, sharedActions) {
        onDispose {
            actions?.clearOpenedHandoffs()
            if (sharedActions != null) actions?.flush() else actions?.close()
        }
    }
    LaunchedEffect(navigator.stack, actions) {
        if (navigator.stack.isNotEmpty()) actions?.flush()
    }
    val emptyActions = remember { mutableStateOf(InboxActionState()) }
    val actionState by (actions?.actions?.collectAsStateWithLifecycle() ?: emptyActions)
    val emptyQueue = remember { mutableStateOf(InboxQueueSnapshot()) }
    val rawQueue by (client?.inboxQueue?.collectAsStateWithLifecycle() ?: emptyQueue)
    // S3-02 + #6417: Exclude stale items from offline/connecting/auth-expired hosts and deduplicate fleet fan-in.
    val awaitsFirst = rememberInboxAwaitsFirstAnswer(coreClient, workspace.connectionState)
    val queue = remember(rawQueue, workspace.hosts, awaitsFirst) {
        val liveItems = inboxLiveQueueItems(rawQueue.items, workspace.hosts)
        rawQueue.copy(
            items = liveItems,
            isLoading = rawQueue.isLoading || (awaitsFirst && liveItems.isEmpty()),
            checkingItem = rawQueue.checkingItem?.let { item -> inboxLiveQueueItems(listOf(item), workspace.hosts).firstOrNull() },
        )
    }
    val emptyPresentation = remember { mutableStateOf(InboxPresentationState()) }
    val presentation by (actions?.presentation?.collectAsStateWithLifecycle() ?: emptyPresentation)
    val mode = presentation.mode
    val kind = presentation.kind
    val skipped = presentation.skipped
    val focusedId = presentation.focusedId
    var expanded by remember { mutableStateOf<String?>(null) }
    var fleetOpen by remember { mutableStateOf(false) }
    var unreachableOpen by remember { mutableStateOf(false) }
    var nextByPending by remember { mutableStateOf<Map<String, String?>>(emptyMap()) }
    LaunchedEffect(queue.items, queue.checkingItem) {
        val liveIds = queue.items.map { it.id }.toSet() + listOfNotNull(queue.checkingItem?.id)
        actions?.updatePresentation { it.copy(skipped = it.skipped.filter { id -> id in liveIds }) }
    }
    LaunchedEffect(actionState.pending) {
        val completed = nextByPending.keys - actionState.pending.keys
        completed.forEach { id ->
            val next = nextByPending[id]
            if (next != null && next == expanded && next !in actionState.pending) actions?.updatePresentation { it.copy(focusedId = next) }
        }
        if (completed.isNotEmpty()) nextByPending = nextByPending - completed
    }
    val canPair = navigator.canOpen(GoatRouteName.Settings) && navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)
    val pair: (() -> Unit)? = if (canPair) ({
        navigator.openSettings(requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew)))
    }) else null
    val machines = workspace.fleetMachines()
    val state = InboxQueueState(queue.items, queue.isLoading, selectedMachineId = fleetState.selectedMachineId,
        selectedKind = kind, expandedId = expanded, mode = mode, searchQuery = presentation.searchQuery)
    val colors = GoatTheme.colors
    fun threadAction(item: InboxQueueItem): (() -> Unit)? =
        if (navigator.canOpen(GoatRouteName.Thread) && !item.environmentId.isNullOrBlank() && item.threadId.isNotBlank()) ({
            navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(item.environmentId, item.threadId))))
        }) else null
    val openSideChat = navigator.inboxSideChatOpener()

    val empty = queue.items.isEmpty() && queue.checkingItem == null && !queue.isLoading && queue.unreachable.isEmpty()
    val haptics = LocalGoatHaptics.current
    val hostView = LocalView.current
    val refreshScope = rememberCoroutineScope()
    var isPullRefreshing by remember { mutableStateOf(false) }
    val onPullRefresh: () -> Unit = remember(haptics, hostView, coreClient, refreshScope) {
        {
            if (!isPullRefreshing) {
                if (haptics !== NoOpGoatHapticEngine) {
                    haptics.lightTap()
                } else {
                    hostView.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                }
                isPullRefreshing = true
                refreshScope.launch {
                    try {
                        coreClient.refreshWorkspace()
                    } finally {
                        isPullRefreshing = false
                    }
                }
            }
        }
    }
    PullToRefreshBox(
        isRefreshing = isPullRefreshing,
        onRefresh = onPullRefresh,
        modifier = modifier.fillMaxSize().background(colors.screen),
    ) {
        if (empty) {
            BoxWithConstraints(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                GoatInboxEmpty(Modifier.fillMaxWidth().heightIn(min = maxHeight))
            }
            return@PullToRefreshBox
        }
        val bottomClearance = si.goat.mobile.navigation.LocalWorkspaceDockClearance.current
        Column(Modifier.fillMaxSize().background(colors.screen).verticalScroll(rememberScrollState())
            .padding(start = 16.dp, end = 16.dp, top = 6.dp, bottom = bottomClearance + 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val countLine = state.count?.let { (kind, value) -> stringResource(when (kind) {
                InboxCountKind.LOADED -> R.string.inbox_queue_loaded
                InboxCountKind.NEED_YOU -> R.string.inbox_queue_need_you
                InboxCountKind.WITH_AGENTS -> R.string.inbox_queue_with_agents
            }, value) }.orEmpty()
            Text(countLine, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
            if (state.showModeSwitch) {
                GoatInboxModeSwitch(
                    groupedLabel = stringResource(R.string.inbox_queue_grouped),
                    focusLabel = stringResource(R.string.inbox_queue_focus),
                    isGrouped = mode == InboxDisplayMode.GROUPED,
                    onSelectGrouped = { actions?.updatePresentation { it.copy(mode = InboxDisplayMode.GROUPED) } },
                    onSelectFocus = { actions?.updatePresentation { it.copy(mode = InboxDisplayMode.FOCUS) } },
                )
            }
        }
        if (inboxShowsFilters(queue.items.size, machines.size)) {
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (machines.isNotEmpty() || pair != null) {
                    MachinePill(machines.find { it.id == fleetState.selectedMachineId }?.label,
                        machines.count { it.status == FleetStatus.ONLINE }, machines.size,
                        inboxLiveActionableBadgeCount(queue, workspace.hosts),
                        active = fleetState.selectedMachineId != null, compact = true,
                        onClick = if (machines.isEmpty()) pair else ({ fleetOpen = true }))
                }
                inboxVisibleKinds(queue.items).forEach { chip ->
                    GoatInboxPill(if (chip == null) stringResource(R.string.inbox_queue_all) else inboxKindLabel(chip, true), kind == chip,
                        count = if (chip == null) queue.items.size else queue.items.count { it.kind == chip }) { actions?.updatePresentation { it.copy(kind = chip) } }
                }
            }
        }
        if (presentation.searchQuery.isNotEmpty() || inboxShowsFilters(queue.items.size, machines.size)) {
            InboxSearchField(presentation.searchQuery) { query -> actions?.updatePresentation { it.copy(searchQuery = query) } }
        }
        if (queue.isLoading) {
            Text(stringResource(if (queue.items.isEmpty()) R.string.inbox_queue_loading else R.string.inbox_queue_checking),
                style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (queue.items.isEmpty()) GoatInboxLoadingSkeleton()
        }
        val checking = queue.checkingItem?.takeUnless { it.id in skipped }
        val selected = checking ?: focusedId?.let { id -> queue.items.find { it.id == id } } ?: queue.items.firstOrNull()
        if (checking != null || selected?.paused == true) Text(
            stringResource(R.string.inbox_queue_checking_decision),
            style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        if (queue.unreachable.isNotEmpty()) {
            val count = queue.unreachable.map { it.machineId }.distinct().size
            GoatInboxUnreachable(count, unreachableOpen || queue.items.isEmpty() && count == 1,
                queue.unreachable.map { it.message }) { unreachableOpen = !unreachableOpen }
        }
        val checkingMatches = queue.checkingItem?.takeUnless { it.id in skipped }?.let {
            (fleetState.selectedMachineId == null || it.machineId == fleetState.selectedMachineId) && (kind == null || it.kind == kind) &&
                inboxMatchesSearch(it, presentation.searchQuery)
        } == true
        if (state.filteredItems.isEmpty() && queue.items.isNotEmpty() && (mode != InboxDisplayMode.FOCUS || !checkingMatches)) {
            InboxNoMatches(searching = presentation.searchQuery.isNotBlank())
        } else if (mode == InboxDisplayMode.FOCUS && actions != null) {
            val ordered = state.focusOrder(skipped)
            val item = queue.checkingItem?.takeIf { checkingMatches }?.copy(paused = true)
                ?: focusedId?.let { id -> ordered.find { it.id == id } } ?: ordered.firstOrNull()
            if (item != null && ((fleetState.selectedMachineId == null || item.machineId == fleetState.selectedMachineId) &&
                    (kind == null || item.kind == kind))) {
                val position = ordered.indexOfFirst { it.id == item.id } + 1
                GoatInboxFocusHeader("${item.threadTitle} · ${item.machineLabel}",
                    if (position > 0) stringResource(R.string.inbox_queue_position, position, queue.items.size)
                    else stringResource(R.string.inbox_queue_position_checking))
                InboxRoutingLines(item)
                GoatInboxActionCard {
                    InboxRequestBody(item, true, actions, actionState,
                        onApprove = { decision -> actions.approve(item, decision, grouped = false) }, onOpenThread = null, onOpenSideChat = openSideChat)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (ordered.size > 1 || position == 0 && ordered.isNotEmpty()) GoatInboxPill(stringResource(R.string.inbox_queue_next), false,
                        enabled = item.id !in actionState.busy && !item.responding) {
                        val nextSkipped = skipped.filterNot { it == item.id } + item.id
                        val next = state.focusOrder(nextSkipped).firstOrNull()?.id
                        actions.updatePresentation { it.copy(skipped = nextSkipped, focusedId = next) }
                    }
                    threadAction(item)?.let { open -> GoatInboxPill(stringResource(R.string.inbox_queue_open_thread), false, onClick = open) }
                }
                Text(stringResource(R.string.inbox_queue_attachments), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        } else if (actions != null) {
            state.filteredItems.groupBy { it.machineId to it.machineLabel }.forEach { (machine, items) ->
                GoatInboxGroup(machine.second, items.size) {
                    items.forEachIndexed { index, item ->
                        if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                        val pending = actionState.pending[item.id]
                        if (pending != null) {
                            GoatInboxUndo(pending.item.title, stringResource(if (pending.decision == "decline") R.string.inbox_queue_declined_undo else R.string.inbox_queue_approved_undo),
                                stringResource(R.string.inbox_queue_undo_item, pending.item.title)) {
                                if (actions.undo(item.id)) { expanded = item.id; actions.updatePresentation { it.copy(focusedId = item.id) } }
                            }
                            return@forEachIndexed
                        }
                        val open = expanded == item.id
                        val kindLabel = if (item.kind == InboxQueueKind.HANDOFF && item.desktopHandoff)
                            stringResource(R.string.inbox_queue_desktop_handoff) else inboxKindLabel(item.kind, false)
                        GoatInboxRow(inboxItemTitle(item), "$kindLabel · ${item.threadTitle}", kindLabel, open) {
                            expanded = state.toggleRow(item.id).expandedId
                            if (expanded != null) actions.updatePresentation { current ->
                                val unresolved = queue.checkingItem?.id?.takeIf { it != item.id }
                                current.copy(focusedId = item.id, skipped = if (unresolved == null || unresolved in current.skipped) current.skipped else current.skipped + unresolved)
                            }
                        }
                        if (!open) actionState.errors[item.id]?.let { error ->
                            GoatInboxError(appCopy().phrase(error), Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp))
                        }
                        if (open) GoatInboxExpanded {
                            InboxRoutingLines(item)
                            InboxRequestBody(item, false, actions, actionState, onApprove = { decision ->
                                if (actions.approve(item, decision, grouped = true)) {
                                    actions.updatePresentation { it.copy(focusedId = item.id) }
                                    val next = items.drop(index + 1).firstOrNull { it.id !in actions.actions.value.pending }?.id
                                    nextByPending = nextByPending + (item.id to next)
                                    expanded = next
                                }
                            }, onOpenThread = threadAction(item), onOpenSideChat = openSideChat)
                        }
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

/** RN features/workspace/InboxTabScreen.tsx:1090-1113, 1350-1373. */
@Composable
private fun InboxRoutingLines(item: InboxQueueItem) {
    val color = GoatTheme.colors.foregroundMuted
    item.routing.parent?.let { Text(stringResource(R.string.inbox_queue_asked_by, it), color = color, style = MaterialTheme.typography.bodySmall) }
    if (item.routedToAgent) Text(stringResource(R.string.inbox_queue_parent_handling,
        item.routing.parent ?: stringResource(R.string.inbox_queue_parent_agent)), color = color, style = MaterialTheme.typography.bodySmall)
    if (item.routing.escalationBy != null && item.routing.reason != null) Text(
        stringResource(R.string.inbox_queue_handed_by, item.routing.escalationBy, item.routing.reason), color = color, style = MaterialTheme.typography.bodySmall)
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
