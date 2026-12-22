package si.goat.mobile.features.settings.machines

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.DEFAULT_MACHINE_KEY
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.bot.SettingsGoatBotLogic
import si.goat.mobile.features.settings.ensureLiveHostSettings
import si.goat.mobile.features.settings.saveDefaultMachineImpl
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsPullRequestRouting
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.pages.selected

/**
 * Settings > Machines screen matching RN SettingsEnvironmentsRouteScreen.tsx:107-390.
 */
@Composable
internal fun SettingsMachinesScreen(
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val colors = GoatTheme.colors
    val machines = snapshot.machines
    val hub = machines.firstOrNull { it.isHub }
    val onlineCount = machines.count { it.online }
    val canPair = actions.canOpen(SettingsTarget.PairMachine())

    LazyColumn(
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (machines.isEmpty()) {
            item {
                Column(
                    Modifier.padding(horizontal = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(stringResource(R.string.settings_suite_no_machine_paired), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(
                        stringResource(R.string.settings_machines_empty_detail),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (canPair) {
                item {
                    PairingActionCard(
                        label = stringResource(R.string.settings_suite_account_pair_machine),
                        subtitle = null,
                        onClick = { actions.open(machinesPairingTarget(hubEnvironmentId = null)) },
                    )
                }
            }
            return@LazyColumn
        }

        if (canPair) {
            item {
                PairingActionCard(
                    label = stringResource(
                        if (hub != null) R.string.settings_suite_change_machine else R.string.settings_suite_account_pair_machine,
                    ),
                    subtitle = hub?.label,
                    onClick = { actions.open(machinesPairingTarget(hub?.id)) },
                )
            }
        }

        if (machines.size > 1 || hub == null) {
            item {
                MachinesHubCard(
                    hubLabel = hub?.label ?: stringResource(R.string.settings_machines_no_hub_selected),
                    onlineCount = onlineCount,
                    totalCount = machines.size,
                )
            }
        }

        val recovery = OfflineHubRecoveryEvaluator.evaluate(machines, snapshot.hubFailover)
        if (machines.size > 1 && recovery !is OfflineHubRecovery.None) {
            item {
                OfflineHubRecoveryBannerCard(
                    recovery = recovery,
                    busy = state.isMutating,
                    viewModel = viewModel,
                    actions = actions,
                )
            }
        }

        item {
            Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                Column {
                    machines.forEachIndexed { index, machine ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        val detailTarget = SettingsTarget.EnvironmentDetail(machine.id)
                        val canOpenDetail = actions.canOpen(detailTarget)
                        MachineRow(
                            machine = machine,
                            showHubBadge = machines.size >= 2 && machine.isHub,
                            canOpenDetail = canOpenDetail,
                            onOpen = { actions.open(detailTarget) },
                        )
                    }
                }
            }
        }

        if (canPair) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_suite_advanced), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                    PairingActionCard(
                        label = stringResource(R.string.settings_suite_pair_another_machine),
                        subtitle = null,
                        onClick = { actions.open(PAIR_ANOTHER_MACHINE_TARGET) },
                    )
                }
            }
        }

        item(key = "default-machine") { DefaultMachineSection(snapshot) }

        item {
            PullRequestRoutingSection(
                machines = machines,
                goatConnectEnabled = snapshot.goatConnectEnabled,
                saving = state.isMutating,
                onSelect = { machineId, permission ->
                    viewModel.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + machineId, permission.ordinal))
                },
            )
        }
    }
}

/** One choice of the default machine: "last", "hub" or a machine's node id (crates/goat2-contracts execution_machine.rs). */
internal data class DefaultMachineOption(val value: String, val label: String?, val online: Boolean = true)

/** The choices for a computer: its fleet, plus paired machines the fleet has not listed yet, plus a saved unknown id. */
internal fun defaultMachineOptions(
    fleet: List<DefaultMachineOption>,
    paired: List<DefaultMachineOption>,
    saved: String,
): List<DefaultMachineOption> {
    val machines = (fleet + paired.filter { p -> fleet.none { it.value == p.value || it.label == p.label } }).distinctBy { it.value }
    val fixed = listOf(DefaultMachineOption("last", null), DefaultMachineOption("hub", null))
    val missing = if ((fixed + machines).any { it.value == saved }) emptyList() else listOf(DefaultMachineOption(saved, saved, online = false))
    return fixed + machines + missing
}

/** Where new work starts by default (RN HostExecutionMachineSetting.tsx). The choice belongs to the computer. */
@Composable
internal fun DefaultMachineSection(snapshot: SettingsSuiteSnapshot) {
    val live = AttachedLiveSettings.service ?: return
    val colors = GoatTheme.colors
    val host = SettingsGoatBotLogic.currentHomeEnvironment(snapshot)?.takeIf { it.connected }
        ?: snapshot.environments.firstOrNull { it.connected } ?: return
    val scope = rememberCoroutineScope()
    var saved by remember(host.id) { mutableStateOf<String?>(null) }
    var loaded by remember(host.id) { mutableStateOf(false) }
    var saving by remember(host.id) { mutableStateOf(false) }
    var error by remember(host.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(live, host.id) {
        saved = live.ensureLiveHostSettings(host.id)?.optString(DEFAULT_MACHINE_KEY)?.takeIf { it.isNotBlank() }
        loaded = true
    }
    if (!loaded) return
    val enabled = !saving && SettingsGoatBotLogic.isWritable(snapshot, host.id)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.b21_machine_title, host.label), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        val current = saved
        if (current == null) {
            Text(stringResource(R.string.b21_machine_update, host.label), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            return@Column
        }
        val options = defaultMachineOptions(
            fleet = live.runtime.frames.fleetState.allMachines().map { DefaultMachineOption(it.nodeId, it.name, it.isOnline) },
            paired = snapshot.environments.map { DefaultMachineOption(it.id, it.label, it.connected) },
            saved = current,
        )
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.fillMaxWidth().selectableGroup()) {
                options.forEachIndexed { index, option ->
                    if (index > 0) HorizontalDivider(color = colors.divider)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .selectable(option.value == current, enabled = enabled, role = Role.RadioButton) {
                                if (option.value == current) return@selectable
                                saving = true
                                error = null
                                scope.launch {
                                    try {
                                        when (val result = live.saveDefaultMachineImpl(host.id, option.value)) {
                                            is M4CResult.Success -> saved = option.value
                                            is M4CResult.Failure -> error = result.error.message
                                        }
                                    } finally {
                                        saving = false
                                    }
                                }
                            }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        RadioButton(selected = option.value == current, onClick = null, enabled = enabled)
                        Column(Modifier.weight(1f)) {
                            Text(
                                when (option.value) {
                                    "last" -> stringResource(R.string.b21_machine_last)
                                    "hub" -> stringResource(R.string.b21_machine_hub)
                                    else -> option.label ?: option.value
                                },
                                style = MaterialTheme.typography.bodyLarge, color = colors.foreground,
                            )
                            if (!option.online) {
                                Text(stringResource(R.string.b21_machine_offline), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            }
                        }
                    }
                }
            }
        }
        Text(stringResource(R.string.b21_machine_detail), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        error?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.danger) }
    }
}

@Composable
private fun PairingActionCard(
    label: String,
    subtitle: String?,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(onClick = onClick)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                subtitle?.takeIf { it.isNotBlank() }?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
        }
    }
}

@Composable
private fun MachinesHubCard(
    hubLabel: String,
    onlineCount: Int,
    totalCount: Int,
) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(
                    Modifier
                        .clip(RoundedCornerShape(999.dp))
                        .background(colors.foreground)
                        .padding(horizontal = 8.dp, vertical = 2.dp),
                ) {
                    Text(stringResource(R.string.fleet_hub), style = MaterialTheme.typography.bodySmall, color = colors.screen)
                }
                Text(
                    hubLabel,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            }
            Text(
                stringResource(R.string.settings_machines_hub_summary),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            Text(
                stringResource(R.string.settings_machines_fleet_online_count, onlineCount, totalCount),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun MachineRow(
    machine: SettingsMachine,
    showHubBadge: Boolean,
    canOpenDetail: Boolean,
    onOpen: () -> Unit,
) {
    val colors = GoatTheme.colors
    val dotColor = if (machine.online) colors.statusOnline else colors.danger
    val baseModifier = Modifier
        .fillMaxWidth()
        .heightIn(min = GoatTokens.MinTouchTarget)
    val rowModifier = if (canOpenDetail) baseModifier.clickable(onClick = onOpen) else baseModifier
    Row(
        rowModifier.padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(dotColor))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    machine.label,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (showHubBadge) {
                    Box(
                        Modifier
                            .clip(RoundedCornerShape(999.dp))
                            .background(colors.foreground)
                            .padding(horizontal = 8.dp, vertical = 2.dp),
                    ) {
                        Text(stringResource(R.string.fleet_hub), style = MaterialTheme.typography.bodySmall, color = colors.screen)
                    }
                }
            }
            val detail = listOfNotNull(
                machine.displayUrl?.takeIf { it.isNotBlank() },
                stringResource(if (machine.online) R.string.settings_suite_connected else R.string.settings_suite_offline),
            ).joinToString(" \u00b7 ")
            Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (canOpenDetail) {
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
        }
    }
}

/**
 * Offline Hub recovery & standby promotion card matching RN OfflineHubRecoveryBanner.tsx:118-210.
 */
@Composable
private fun OfflineHubRecoveryBannerCard(
    recovery: OfflineHubRecovery,
    busy: Boolean,
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val title = when (recovery) {
        OfflineHubRecovery.None -> return
        is OfflineHubRecovery.FailedOverToStandby -> stringResource(R.string.threads_hub_standby_title, recovery.standby.label)
        is OfflineHubRecovery.HubOfflineStandbyAvailable -> stringResource(R.string.threads_hub_offline_title, recovery.offlineHub.label)
        is OfflineHubRecovery.HubOfflineNoStandby -> stringResource(R.string.threads_hub_offline_title, recovery.offlineHub.label)
    }
    val detail = when (recovery) {
        OfflineHubRecovery.None -> return
        is OfflineHubRecovery.FailedOverToStandby -> when (recovery.recoveryPhase) {
            StandbyHubRecoveryPhase.OFFLINE -> stringResource(R.string.threads_hub_recovery_offline, recovery.offlineHub.label)
            StandbyHubRecoveryPhase.CHECKING -> stringResource(R.string.threads_hub_recovery_checking, recovery.offlineHub.label)
            StandbyHubRecoveryPhase.BACK -> stringResource(R.string.threads_hub_recovery_back, recovery.offlineHub.label)
        }
        is OfflineHubRecovery.HubOfflineStandbyAvailable -> stringResource(R.string.threads_hub_standby_available_detail, recovery.standby.label)
        is OfflineHubRecovery.HubOfflineNoStandby -> stringResource(R.string.threads_hub_no_standby_detail)
    }
    val onStandby = recovery is OfflineHubRecovery.FailedOverToStandby
    val dotColor = if (onStandby) colors.foregroundMuted else colors.attention
    Surface(color = colors.groupedCard, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(Modifier.padding(top = 6.dp).size(8.dp).clip(CircleShape).background(dotColor))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                when (recovery) {
                    is OfflineHubRecovery.HubOfflineStandbyAvailable -> {
                        val standbyTarget = SettingsTarget.EnvironmentDetail(recovery.standby.id)
                        if (actions.canOpen(standbyTarget)) {
                            TextButton(onClick = { actions.open(standbyTarget) }) {
                                Text(stringResource(R.string.threads_hub_action_use, recovery.standby.label), color = colors.foreground)
                            }
                        }
                        OfflineHubRecoveryEvaluator.promoteConfirmation(recovery)?.let { confirm ->
                            Button(
                                onClick = { viewModel.request(confirm) },
                                enabled = !busy,
                                colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                            ) {
                                Text(stringResource(R.string.threads_hub_action_set_as_hub, recovery.standby.label))
                            }
                        }
                    }
                    is OfflineHubRecovery.FailedOverToStandby -> {
                        OfflineHubRecoveryEvaluator.promoteConfirmation(recovery)?.let { confirm ->
                            Button(
                                onClick = { viewModel.request(confirm) },
                                enabled = !busy,
                                colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                            ) {
                                Text(stringResource(R.string.threads_hub_action_set_as_hub, recovery.standby.label))
                            }
                        }
                    }
                    is OfflineHubRecovery.HubOfflineNoStandby -> {
                        Button(
                            onClick = { viewModel.reconnectMachine(recovery.offlineHub.id) },
                            enabled = !busy,
                            colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                        ) {
                            Text(stringResource(R.string.settings_suite_retry))
                        }
                    }
                    OfflineHubRecovery.None -> Unit
                }
            }
        }
    }
}

@Composable
private fun localizedPrRoutingLabel(option: SettingsPullRequestRouting): String = when (option) {
    SettingsPullRequestRouting.OFF -> stringResource(R.string.settings_machines_pr_routing_off_label)
    SettingsPullRequestRouting.READ -> stringResource(R.string.settings_machines_pr_routing_read_label)
    SettingsPullRequestRouting.READ_WRITE -> stringResource(R.string.settings_machines_pr_routing_read_write_label)
}

@Composable
private fun localizedPrRoutingDescription(option: SettingsPullRequestRouting): String = when (option) {
    SettingsPullRequestRouting.OFF -> stringResource(R.string.settings_machines_pr_routing_off_desc)
    SettingsPullRequestRouting.READ -> stringResource(R.string.settings_machines_pr_routing_read_desc)
    SettingsPullRequestRouting.READ_WRITE -> stringResource(R.string.settings_machines_pr_routing_read_write_desc)
}

/**
 * Pull request routing settings matching RN PullRequestRoutingSettings.tsx:21-124.
 */
@Composable
private fun PullRequestRoutingSection(
    machines: List<SettingsMachine>,
    goatConnectEnabled: Boolean,
    saving: Boolean,
    onSelect: (String, SettingsPullRequestRouting) -> Unit,
) {
    if (machines.isEmpty()) return
    val colors = GoatTheme.colors
    var expandedId by remember { mutableStateOf<String?>(null) }
    val savedEnvFallback = stringResource(R.string.settings_machines_saved_environment)

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.settings_suite_pull_request_routing), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column {
                machines.forEachIndexed { index, machine ->
                    if (index > 0) HorizontalDivider(color = colors.divider)
                    val isExpanded = expandedId == machine.id
                    val subtitle = machine.displayUrl?.takeIf { it.isNotBlank() }
                        ?: if (goatConnectEnabled) "GOAT Connect" else savedEnvFallback
                    val disabled = saving || !machine.pullRequestRoutingEligible
                    val rowA11y = stringResource(R.string.settings_machines_pr_routing_a11y, machine.label)
                    Column {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = rowA11y }
                                .clickable { expandedId = if (isExpanded) null else machine.id }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(machine.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            Text(localizedPrRoutingLabel(machine.pullRequestRouting), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            Icon(
                                imageVector = if (isExpanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                            )
                        }
                        if (isExpanded) {
                            SettingsPullRequestRouting.entries.forEach { option ->
                                val selected = machine.pullRequestRouting == option
                                Row(
                                    Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .alpha(if (disabled) 0.45f else 1f)
                                        .selectable(
                                            selected = selected,
                                            enabled = !disabled,
                                            role = Role.RadioButton,
                                        ) { onSelect(machine.id, option) }
                                        .padding(horizontal = 16.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    RadioButton(selected = selected, onClick = null, enabled = !disabled)
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text(localizedPrRoutingLabel(option), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                                        Text(localizedPrRoutingDescription(option), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Text(
            stringResource(R.string.settings_machines_pr_routing_footer),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
    }
}

/**
 * The Machines page's pairing row (RN SettingsEnvironmentsRouteScreen.tsx:109-118): Change machine replaces the
 * hub, Pair a machine pairs the first one.
 */
internal fun machinesPairingTarget(hubEnvironmentId: String?): SettingsTarget.PairMachine =
    if (hubEnvironmentId != null) {
        SettingsTarget.PairMachine(ConnectHubIntent.CHANGE_HUB, replaceEnvironmentId = hubEnvironmentId)
    } else {
        SettingsTarget.PairMachine(ConnectHubIntent.HUB)
    }

/** Advanced -> Pair another machine (RN SettingsEnvironmentsRouteScreen.tsx:271). */
internal val PAIR_ANOTHER_MACHINE_TARGET = SettingsTarget.PairMachine(ConnectHubIntent.ADD_SERVER)
