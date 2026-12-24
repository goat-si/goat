package si.goat.mobile.features.threads.newtask

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.text.DateFormat
import java.util.Date
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/** RN fleetMachineDotState (NewTaskContextPickerScreens.tsx:86-88). */
internal fun NewTaskFleetStatus.dotPhase(): NewTaskConnectionPhase = when (this) {
    NewTaskFleetStatus.ONLINE -> NewTaskConnectionPhase.CONNECTED
    NewTaskFleetStatus.CONNECTING -> NewTaskConnectionPhase.CONNECTING
    else -> NewTaskConnectionPhase.OFFLINE
}

/**
 * RN NewTaskEnvironmentPickerRouteScreen (NewTaskContextPickerScreens.tsx:259-330): the draft's machine. A paired
 * machine's row expands to its connection details and Reconnect now; a fleet machine is opened through its relaying
 * host first (its projects and models), with a spinner on its row and RN's alert when it cannot open.
 */
@Composable
fun NewTaskEnvironmentScreen(coreClient: GoatCoreClient, flow: NewTaskFlow) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val store = flow.store
    val controller = flow.controller
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val drafts by store.all.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val state = draft?.let { drafts[it.requestId] ?: store.get(it.requestId) }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    var expanded by remember { mutableStateOf(emptySet<String>()) }
    val switching = draft?.let { active ->
        (state?.fleetOpen as? FleetOpen.Running)?.environmentId?.takeIf { controller.isOpeningFleetMachine(active.requestId) }
    }

    DisposableEffect(draft?.requestId) {
        onDispose { draft?.requestId?.let(controller::cancelFleetOpen) }
    }

    fun moveDraft(target: NewTaskProject) {
        val current = draft ?: return
        navigator.goBack()
        store.resetWorkspace(current.requestId)
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(current.copy(environmentId = target.environmentId, projectId = target.id))))
    }

    // RN switchToFleetMachine's outcome, read from the catalog the machine's options just filled.
    fun switchToFleet(environmentId: String) {
        val latest = coreClient.newTaskCatalog.value
        val project = draft?.projectRef()?.let { resolveDraftProject(latest, it) }
        when (val switch = project?.let { fleetSwitch(latest, it, environmentId) }) {
            is FleetSwitch.Switched -> moveDraft(switch.project)
            // No single copy of the draft's project there: the draft stays; pick one of that machine's projects.
            FleetSwitch.ChooseProject, null ->
                navigator.replace(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to environmentId))))
        }
    }

    LaunchedEffect(state?.fleetOpen) {
        val requestId = draft?.requestId ?: return@LaunchedEffect
        when (val open = state?.fleetOpen) {
            is FleetOpen.Done -> {
                controller.consumeFleetOpen(requestId)
                // RN isCurrent: a pick the person left behind moves nothing.
                if (navigator.topRoute is GoatRoute.NewTaskEnvironment) switchToFleet(open.environmentId)
            }
            is FleetOpen.Failed -> {
                controller.consumeFleetOpen(requestId)
                alert = NewTaskAlert(open.title, open.message)
            }
            else -> Unit
        }
    }

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(title = stringResource(R.string.palette_hint_environment), onBack = { navigator.goBack() })
        LazyColumn(Modifier.fillMaxSize().navigationBarsPadding(), contentPadding = PaddingValues(16.dp)) {
            item("environments") {
                NewTaskGroupedCard {
                    catalog.environments.forEachIndexed { index, environment ->
                        if (index > 0) NewTaskRowDivider()
                        val selected = environment.environmentId == draft?.environmentId
                        val fleet = environment.fleet
                        if (fleet != null) {
                            NewTaskSelectionRow(
                                title = environment.label,
                                subtitle = fleetStatusLine(catalog, environment),
                                selected = selected && switching == null,
                                enabled = fleet.status.selectable && switching == null,
                                dimmed = !fleet.status.selectable,
                                leading = { Icon(Icons.Outlined.Dns, null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp)) },
                                subtitleLeading = { NewTaskPhaseDot(fleet.status.dotPhase()) },
                                trailing = if (switching == environment.environmentId) {
                                    { CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp)) }
                                } else {
                                    null
                                },
                                onClick = {
                                    if (draft == null || selected) navigator.goBack() else controller.openFleetMachine(draft.requestId, environment)
                                },
                            )
                        } else {
                            PairedEnvironmentRow(
                                environment = environment,
                                selected = selected,
                                enabled = switching == null,
                                expanded = environment.environmentId in expanded,
                                onToggle = {
                                    expanded = if (environment.environmentId in expanded) expanded - environment.environmentId else expanded + environment.environmentId
                                },
                                onReconnect = { controller.reconnect(environment.environmentId) },
                                onPick = {
                                    val project = draft?.projectRef()?.let { resolveDraftProject(catalog, it) }
                                    if (draft == null || selected) {
                                        navigator.goBack()
                                    } else {
                                        moveDraft(
                                            project?.let { projectOnEnvironment(catalog, it, environment.environmentId) }
                                                ?: noProjectStartLocation(environment.environmentId),
                                        )
                                    }
                                },
                            )
                        }
                    }
                }
            }
        }
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

/** RN EnvironmentPickerRow (NewTaskContextPickerScreens.tsx:154-237). */
@Composable
private fun PairedEnvironmentRow(
    environment: NewTaskEnvironment,
    selected: Boolean,
    enabled: Boolean,
    expanded: Boolean,
    onToggle: () -> Unit,
    onReconnect: () -> Unit,
    onPick: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val localizedPhaseStatus = when (environment.phase) {
        NewTaskConnectionPhase.CONNECTED -> stringResource(R.string.library_connected)
        NewTaskConnectionPhase.CONNECTING -> stringResource(R.string.fleet_connecting)
        NewTaskConnectionPhase.OFFLINE -> stringResource(R.string.fleet_offline)
        NewTaskConnectionPhase.UNSUPPORTED -> stringResource(R.string.threads_empty_unsupported_title)
        else -> environment.phase.statusText()
    }
    val status = environment.statusText.ifEmpty { localizedPhaseStatus }
    val hideLabel = stringResource(R.string.genui_hide)
    val showLabel = stringResource(R.string.genui_show)
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            NewTaskSelectionRow(
                title = environment.label,
                subtitle = tr.phrase(status),
                selected = selected,
                enabled = enabled,
                modifier = Modifier.weight(1f),
                leading = { Icon(Icons.Outlined.Dns, null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp)) },
                subtitleLeading = { NewTaskPhaseDot(environment.phase) },
                onClick = onPick,
            )
            IconButton(onClick = onToggle, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(
                    if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = if (expanded) tr("Hide connection details for ${environment.label}") else tr("Show connection details for ${environment.label}"),
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        if (expanded) {
            Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                // RN ConnectionDiagnosisDetails, else the status: the host's diagnosis reaches the catalog as its last error.
                Text(tr.phrase(environment.connectionError ?: status), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                environment.nextReconnectAtEpochMs?.let { at ->
                    Text(
                        tr("Next reconnect at ${DateFormat.getTimeInstance(DateFormat.MEDIUM).format(Date(at))}"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
                if (environment.phase != NewTaskConnectionPhase.CONNECTED) {
                    Button(
                        onClick = onReconnect,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    ) { Text(tr("Reconnect now")) }
                }
            }
        }
    }
}
