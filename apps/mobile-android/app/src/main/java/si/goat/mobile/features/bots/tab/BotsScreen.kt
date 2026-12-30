package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.setValue
import kotlinx.coroutines.delay
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsSheet
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotTapAction
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.botTapAction
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.bots.generatedBotName
import si.goat.mobile.features.bots.rosterFailure
import si.goat.mobile.features.bots.string
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme

internal enum class BotsRecoveryKind { RETRY, MANAGE_MACHINES }

/**
 * Pure recovery action resolver for the Bots tab: while waiting/syncing or on a connected roster
 * failure, `Try again` ALWAYS refreshes in-place (`state::retry`) and NEVER navigates away to
 * Manage Machines / Settings.
 */
internal fun resolveBotsRecoveryKind(
    roster: BotRosterSnapshot,
    waiting: Boolean,
    resolvedFailure: String?,
): BotsRecoveryKind {
    val canInPlaceRetry = roster.canRetry &&
        roster.phase != BotRosterPhase.REFUSED &&
        (waiting || (roster.connected && resolvedFailure != null))
    return if (canInPlaceRetry) BotsRecoveryKind.RETRY else BotsRecoveryKind.MANAGE_MACHINES
}

/** RN features/workspace/BotsTabScreen.tsx:780-976. */
@Composable
internal fun BotsScreen(coreClient: GoatCoreClient, state: BotsTabState, onOpenPairing: (() -> Unit)?,
    onManageMachines: (() -> Unit)?, modifier: Modifier = Modifier, bottomClearance: Dp = 0.dp, onOpenSettings: ((SettingsRoute) -> Unit)? = null) {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val rosterClient = coreClient as? GoatBotRosterClient
    val emptyRoster = remember { mutableStateOf(BotRosterSnapshot()) }
    val roster by (rosterClient?.botRoster?.collectAsStateWithLifecycle() ?: emptyRoster)
    val lifecycleOwner = LocalLifecycleOwner.current
    val hasWorkingBot = remember(roster.entries) { roster.entries.any { it.working } }
    var nowMs by remember { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(hasWorkingBot, lifecycleOwner) {
        if (!hasWorkingBot) return@LaunchedEffect
        lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                nowMs = System.currentTimeMillis()
                delay(60_000)
            }
        }
    }
    LaunchedEffect(workspace.hosts, roster.environmentId) { state.synchronizeSelection(workspace) }
    val paneVisible = si.goat.mobile.navigation.LocalWorkspacePaneVisible.current
    LaunchedEffect(workspace.hosts, roster.environmentId, state.fleetState.selectedMachineId, paneVisible) { if (paneVisible) state.syncConnectApps(workspace) }
    val machines = workspace.fleetMachines()
    val computer = roster.environmentId ?: state.fleetState.selectedMachineId.orEmpty()
    val places = state.places(computer, roster.entries)
    val sections = state.sections(computer, roster.entries)
    var lastCounts by remember(computer) { mutableStateOf(Triple(3, 0, false)) }
    SideEffect {
        if (roster.phase == BotRosterPhase.READY && roster.entries.isNotEmpty()) {
            lastCounts = Triple(sections.pinned.size, sections.visibleUnpinned.size.coerceAtMost(6), sections.collapsible)
        }
    }
    val waiting = workspace.hosts.isNotEmpty() && roster.phase == BotRosterPhase.PENDING && roster.entries.isEmpty()
    var stageExpired by remember(waiting, roster.reading, roster.connecting) { mutableStateOf(false) }
    var overallExpired by remember(waiting) { mutableStateOf(false) }
    LaunchedEffect(waiting, roster.reading, roster.connecting) {
        stageExpired = false
        if (waiting && !roster.reading) { delay(if (roster.connecting) 45_000 else 3_000); stageExpired = true }
    }
    LaunchedEffect(waiting) {
        overallExpired = false
        if (waiting) { delay(45_000); overallExpired = true }
    }
    val timedOut = waiting && (stageExpired || overallExpired)
    val resolvedFailure = rosterFailure(roster, timedOut)
    val recoveryKind = resolveBotsRecoveryKind(roster, waiting, resolvedFailure)
    val retry = recoveryKind == BotsRecoveryKind.RETRY
    val recoveryLabel = if (retry) stringResource(R.string.bot_roster_retry) else stringResource(R.string.bot_roster_manage)
    val recover: (() -> Unit)? = if (retry) state::retry else onManageMachines
    val failure = state.refreshError ?: if (timedOut && roster.error == null && roster.refusedBy == null)
        stringResource(R.string.bot_roster_timeout) else resolvedFailure

    val computerFallback = stringResource(R.string.bot_roster_its_computer)
    val canOpenBot = state.canOpenBot()
    val reduceMotion = rememberSystemReduceMotionEnabled()
    LazyColumn(
        modifier = modifier.fillMaxSize().background(GoatTheme.colors.screen),
        contentPadding = PaddingValues(bottom = bottomClearance),
    ) {
        if (workspace.hosts.isNotEmpty()) {
            if (roster.phase == BotRosterPhase.PENDING && !roster.displayOnlyRefresh && failure == null && !workspace.isOffline) {
                item(key = "pending", contentType = "pending") {
                    BotsPending(
                        pinned = lastCounts.first, rows = lastCounts.second, more = lastCounts.third,
                        immediateRecovery = retry || roster.environmentId == null,
                        recoveryLabel = recoveryLabel, onRecover = recover,
                    )
                }
            } else {
                if (state.query.isNotBlank() && sections.unpinned.isEmpty()) {
                    item(key = "search-none", contentType = "notice") { BotsNoMatches(Modifier.padding(horizontal = 20.dp, vertical = 12.dp)) }
                }
                botsRosterItems(
                    sections = sections,
                    places = places,
                    computer = roster.computerLabel ?: computerFallback,
                    nowMs = nowMs,
                    showAll = state.showAll,
                    hiddenOpen = state.hiddenOpen || state.query.isNotBlank(),
                    enabled = !roster.displayOnlyRefresh,
                    reduceMotion = reduceMotion,
                    canOpenEntry = { bot -> canOpenBot || botTapAction(bot, roster.error, roster.environmentId) is BotTapAction.Alert },
                    onOpen = { state.openBot(it, roster) },
                    onPin = { state.pin(computer, roster.entries, it.id) },
                    onUnpin = { state.unpin(computer, roster.entries, it.id) },
                    onToggleShowAll = { state.showAll = !state.showAll },
                    onToggleHidden = { state.hiddenOpen = !state.hiddenOpen },
                    imageClient = rosterClient,
                    environmentId = roster.environmentId,
                )
                if (roster.entries.isEmpty() && roster.connected && !roster.reading && !roster.displayOnlyRefresh && failure == null && !workspace.isOffline) {
                    item(key = "empty", contentType = "notice") { BotsEmpty(onRefresh = state::retry) }
                }
            }
            if (roster.displayOnlyRefresh) {
                item(key = "refresh-notice", contentType = "notice") {
                    BotsRefreshNotice(failure, if (retry) state::retry else null)
                }
            }
            if (!roster.displayOnlyRefresh && (roster.phase != BotRosterPhase.PENDING || failure != null || workspace.isOffline) && (failure != null || !roster.connected || workspace.isOffline)) {
                item(key = "connection-strip", contentType = "strip") {
                    val title = when {
                        failure != null -> roster.computerLabel ?: stringResource(R.string.bot_roster_goat_bot)
                        workspace.isOffline -> stringResource(R.string.bot_roster_offline)
                        roster.computerLabel != null -> stringResource(R.string.bot_roster_computer_offline, roster.computerLabel.orEmpty())
                        else -> stringResource(R.string.bot_roster_machine_offline)
                    }
                    BotsConnectionStrip(title, failure ?: stringResource(R.string.bot_roster_offline_detail), workspace.isOffline, recoveryLabel, recover)
                }
            }
        } else if (workspace.isLoading || roster.catalogLoading) {
            item(key = "catalog-loading", contentType = "pending") {
                BotsPending(
                    pinned = 3, rows = 0, more = false, immediateRecovery = false,
                    recoveryLabel = recoveryLabel, onRecover = recover, showRecoveryAction = false,
                )
            }
        } else {
            item(key = "pair-card", contentType = "pair") {
                BotsPairCard(onOpenPairing, Modifier.padding(horizontal = 16.dp, vertical = 16.dp))
            }
        }
    }
    if (!paneVisible) return
    if (state.connectAppsOpen) ConnectAppsSheet(state.connectApps, onClose = { state.connectAppsOpen = false }, onOpenSettings = onOpenSettings)
    if (state.fleetSheetOpen) FleetSwitcherSheet(machines = machines, selectedId = state.fleetState.selectedMachineId,
        pinnedIds = state.fleetState.pinnedIds, recentIds = state.fleetState.recentIds, allowAllOption = true,
        onClose = { state.fleetSheetOpen = false }, onSelect = state::selectMachine, onPair = onOpenPairing, onTogglePin = state::toggleMachinePin)
    state.alert?.let { alert ->
        val title = when (alert) { is BotsAlert.Member -> alert.title; is BotsAlert.NewBot -> stringResource(R.string.bot_roster_new) }
        val message = when (alert) { is BotsAlert.Member -> alert.message; is BotsAlert.NewBot -> localizedNewBotUnavailable(alert.roster) }
        AlertDialog(onDismissRequest = { state.alert = null }, title = { Text(title) }, text = { Text(message) },
            confirmButton = { TextButton(onClick = { state.alert = null }) { Text(stringResource(android.R.string.ok)) } })
    }
    state.newBotOn?.let { targetId ->
        val availability = rosterClient?.botCreationAvailability(targetId)
        val effectiveTargetId = availability?.targetEnvironmentId ?: targetId
        val target = machines.find { it.id == effectiveTargetId }
        val selectableMachines = availability?.selectableDirectEnvironmentIds?.let { allowed ->
            machines.filter { it.id in allowed }
        } ?: machines
        val hubBlocked = availability?.poolTarget?.let(si.goat.mobile.features.bots.BotsHubTargetResolver::blockedMessage)
        val reason = when {
            hubBlocked != null -> hubBlocked
            target == null -> stringResource(R.string.bot_roster_no_computer)
            target.status != FleetStatus.ONLINE -> stringResource(R.string.bot_roster_computer_offline, target.label)
            availability?.canCreate == false && effectiveTargetId == roster.environmentId -> localizedNewBotUnavailable(roster)
            else -> availability?.block?.let { localizedCreateBlock(it, target.label) } ?: availability?.reason
        }
        BotsNewBotSheet(initialName = generatedBotName(roster.entries.map { it.name }, stringResource(R.string.b31_bot_new_name)),
            machineName = target?.label ?: roster.computerLabel ?: stringResource(R.string.bot_roster_its_computer),
            busy = state.creating, error = state.sheetError, onClose = { state.newBotOn = null }, onCreate = state::create,
            machines = selectableMachines, onSelectMachine = { state.newBotOn = it }, canSubmit = availability?.canCreate == true,
            unavailableReason = reason, service = rosterClient, environmentId = effectiveTargetId, mainName = if (effectiveTargetId == roster.environmentId) roster.entries.firstOrNull { it.isMain }?.name ?: "GOAT Bot" else "GOAT Bot", onCreateProfile = state::createProfile)
    }
}
