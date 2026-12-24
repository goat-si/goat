package si.goat.mobile.features.threads.newtask

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskDefaultMachine
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.designsystem.l10n.appCopy

/** What a computer reports about where new work starts; machine ids are environment ids of this phone. */
internal data class DefaultMachineInput(
    /** The computer whose setting this is, and where work starts without another choice. */
    val primary: String?,
    /** `defaultExecutionMachine`: "last", "hub" or a machine id; null when an older computer does not report it. */
    val setting: String?,
    val settingsKnown: Boolean,
    /** The machine this phone last started new work on; null for none. */
    val lastUsed: String?,
    /** The fleet's Home machine; null when none is set. */
    val hub: String?,
    val fleetKnown: Boolean,
    val environments: List<NewTaskEnvironment>,
)

/**
 * RN `resolveDefaultExecutionMachine` (packages/goat2-client/src/defaultExecutionMachine.ts). An offline last machine
 * gives way to the computer itself. A chosen machine or Hub that cannot take work is named, so the person decides.
 */
internal fun resolveNewTaskDefaultMachine(input: DefaultMachineInput): NewTaskDefaultMachine {
    val primary = input.primary ?: return NewTaskDefaultMachine.Unknown
    if (!input.settingsKnown) return NewTaskDefaultMachine.Unknown
    val here = NewTaskDefaultMachine.Ready(primary)
    fun find(id: String) = input.environments.firstOrNull { it.environmentId == id }
    fun chosen(id: String): NewTaskDefaultMachine {
        if (id == primary) return NewTaskDefaultMachine.Ready(primary, chosen = true)
        val machine = find(id)
        return when {
            machine != null && machine.takesNewWork -> NewTaskDefaultMachine.Ready(id, chosen = true)
            machine != null -> NewTaskDefaultMachine.Unavailable(machine.label)
            input.fleetKnown -> NewTaskDefaultMachine.Unavailable(id)
            else -> NewTaskDefaultMachine.Unknown
        }
    }
    return when (val setting = input.setting?.trim().orEmpty().ifEmpty { SETTING_LAST }) {
        SETTING_LAST -> input.lastUsed?.let(::find)?.takeIf { it.takesNewWork }?.let { NewTaskDefaultMachine.Ready(it.environmentId) } ?: here
        SETTING_HUB -> when {
            input.hub != null -> chosen(input.hub)
            input.fleetKnown -> NewTaskDefaultMachine.Ready(primary, chosen = true)
            else -> NewTaskDefaultMachine.Unknown
        }
        else -> chosen(setting)
    }
}

private const val SETTING_LAST = "last"
private const val SETTING_HUB = "hub"

private val NewTaskEnvironment.takesNewWork: Boolean
    get() = fleet?.status?.selectable ?: (phase == NewTaskConnectionPhase.CONNECTED)

/** The connected computer new work falls back to: one this phone is paired with before a machine it relays. */
internal val NewTaskCatalog.fallbackEnvironment: NewTaskEnvironment?
    get() = connectedEnvironments.firstOrNull { it.fleet == null } ?: connectedEnvironments.firstOrNull()

/**
 * RN initialDraftMachine (initialDraftMachine.ts:17-30): the suggested project's copy on the chosen default machine, or
 * No project there. Never another project of that machine.
 */
internal fun projectOnDefaultMachine(catalog: NewTaskCatalog, suggested: NewTaskProject, environmentId: String): NewTaskProject {
    if (suggested.environmentId == environmentId) return suggested
    val there = catalog.projects.filter { it.environmentId == environmentId && !it.isArchived && !it.isScratch }
    return matchCarriedFleetProject(there, suggested.takeUnless { it.isScratch }) ?: noProjectStartLocation(environmentId)
}

private const val SUGGESTED_ENVIRONMENT = "suggestedEnvironmentId"
private const val SUGGESTED_PROJECT = "suggestedProjectId"

/** Choose project for a [suggested] project whose default machine is not open yet, or cannot be used. */
internal fun defaultMachineRoute(suggested: NewTaskProjectRef) = GoatRoute.NewTaskProject(
    defaultMachine = true,
    params = GoatRouteParams(mapOf(SUGGESTED_ENVIRONMENT to suggested.environmentId, SUGGESTED_PROJECT to suggested.projectId)),
)

/** Opens the suggested project of a [defaultMachineRoute] on the default machine, as if it was picked, once that is ready. */
@Composable
internal fun OpenSuggestedProject(route: GoatRoute.NewTaskProject, view: DefaultMachineView, coreClient: GoatCoreClient, onOpen: (NewTaskProject) -> Unit) {
    val environment = route.params[SUGGESTED_ENVIRONMENT] ?: return
    val project = route.params[SUGGESTED_PROJECT] ?: return
    LaunchedEffect(view is DefaultMachineView.Ready) {
        if (view !is DefaultMachineView.Ready) return@LaunchedEffect
        val target = coreClient.newTaskCatalog.value.defaultMachine as? NewTaskDefaultMachine.Ready ?: return@LaunchedEffect
        val id = target.environmentId
        val catalog = if (coreClient.newTaskCatalog.value.environment(id)?.fleet == null) {
            // A paired computer that just connected still sends its projects; the chooser stays usable meanwhile.
            coreClient.newTaskCatalog.first { id !in it.pendingProjectEnvironmentIds }
        } else {
            // The catalog may list the projects of a relayed machine that just opened a moment later; it may have none.
            withTimeoutOrNull(CATALOG_WAIT_MS) { coreClient.newTaskCatalog.first { catalog -> catalog.projects.any { it.environmentId == id } } }
                ?: coreClient.newTaskCatalog.value
        }
        catalog.project(NewTaskProjectRef(environment, project))?.let { onOpen(projectOnDefaultMachine(catalog, it, id)) }
    }
}

private const val CATALOG_WAIT_MS = 1_000L

/** The default machine as Choose project shows it: ready, still opening, or named with why it cannot be used now. */
internal sealed interface DefaultMachineView {
    data object Ready : DefaultMachineView
    data class Opening(val label: String) : DefaultMachineView
    data class Notice(val title: String, val detail: String, val onRetry: (() -> Unit)? = null) : DefaultMachineView

    /** A default machine that did not open is not started on: every row then names the machine it starts on. */
    fun applyTo(catalog: NewTaskCatalog): NewTaskCatalog =
        if (this is Notice) catalog.copy(defaultMachine = NewTaskDefaultMachine.Unavailable(title)) else catalog
}

/**
 * RN InitialProjectPicker (NewTaskRouteScreen.tsx:236-289): a relayed default machine is opened through its computer
 * first, because its projects and models are not known before.
 */
@Composable
internal fun rememberDefaultMachineView(active: Boolean, catalog: NewTaskCatalog, coreClient: GoatCoreClient): DefaultMachineView {
    val default = catalog.defaultMachine.takeIf { active }
    val machine = catalog.environment((default as? NewTaskDefaultMachine.Ready)?.environmentId)
    val fleet = machine?.fleet
    var attempt by remember { mutableIntStateOf(0) }
    var opened by remember { mutableStateOf<Pair<String, String?>?>(null) }
    LaunchedEffect(machine?.environmentId, attempt) {
        val id = machine?.environmentId ?: return@LaunchedEffect
        val transport = fleet?.transportEnvironmentId ?: return@LaunchedEffect
        if (opened?.first == id && opened?.second == null) return@LaunchedEffect
        opened = null
        opened = when (val result = coreClient.openNewTaskFleetMachine(transport, id)) {
            is CoreValueResult.Success -> id to null
            is CoreValueResult.Failure -> id to result.message.trim().ifEmpty { "${machine.label} did not answer." }
        }
    }
    if (default is NewTaskDefaultMachine.Unavailable) {
        return DefaultMachineView.Notice("Your default machine ${default.label} is not available", "Start on another machine, or try again when it is back.")
    }
    if (machine == null || fleet == null) return DefaultMachineView.Ready
    val (id, error) = opened ?: return DefaultMachineView.Opening(machine.label)
    return when {
        id != machine.environmentId -> DefaultMachineView.Opening(machine.label)
        error == null -> DefaultMachineView.Ready
        else -> DefaultMachineView.Notice("Could not open ${machine.label}", error) { opened = null; attempt++ }
    }
}

@Composable
internal fun DefaultMachineNotice(notice: DefaultMachineView.Notice) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    NewTaskGroupedCard {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(tr(notice.title), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(tr.message(notice.detail), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            notice.onRetry?.let { GoatSecondaryButton(text = stringResource(R.string.action_try_again), onClick = it) }
        }
    }
}
