package si.goat.mobile.features.notes

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NoteModelOption
import si.goat.mobile.core.NoteModelSelection
import si.goat.mobile.core.NoteRemoteHostKind
import si.goat.mobile.core.NoteRemoteProject
import si.goat.mobile.core.NoteStartWorkOutcome
import si.goat.mobile.core.NoteWorkTarget
import si.goat.mobile.core.NoteWorkTargetsSnapshot
import si.goat.mobile.features.domainkit.DomainButton
import si.goat.mobile.features.domainkit.DomainButtonTone
import si.goat.mobile.features.domainkit.DomainHeader
import si.goat.mobile.navigation.GoatBeforeRemove
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import java.util.UUID

/**
 * Start work form sheet — RN `apps/mobile/src/features/notes/NoteStartWorkRouteScreen.tsx`
 * (`Stack.tsx:697-706`, Android formSheet detent 0.92). The host sheet provides the surface,
 * grabber, scrim, and bottom insets.
 */
@Composable
fun NoteStartWorkDestination(
    route: GoatRoute.NoteStartWork,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val environmentId = route.params[NoteRouteParamKeys.ENVIRONMENT_ID].orEmpty()
    val path = route.params[NoteRouteParamKeys.PATH].orEmpty()

    var workState by rememberSaveable(
        environmentId,
        path,
        stateSaver = NoteStartWorkSavedStateSaver,
    ) {
        val initialAttempt = NotesWorkAttemptStore.getOrCreate(environmentId, path) {
            UUID.randomUUID().toString()
        }
        mutableStateOf(
            NoteStartWorkSavedState(
                selectedHost = (initialAttempt.input?.target as? NoteWorkTarget.Host)?.host,
                selectedTarget = initialAttempt.input?.target,
                selectedModel = initialAttempt.input?.modelSelection,
                attempt = initialAttempt,
                error = null,
            ),
        )
    }
    val attempt = workState.attempt
    val selectedHost = workState.selectedHost
    val selectedTarget = workState.selectedTarget
    val selectedModel = workState.selectedModel
    val error = workState.error

    fun storeAttempt(next: NoteWorkAttempt) {
        NotesWorkAttemptStore.put(environmentId, path, next)
        workState = workState.copy(attempt = next)
    }

    var allowed by remember(environmentId) { mutableStateOf(true) }
    var models by remember(environmentId) { mutableStateOf<List<NoteModelOption>>(emptyList()) }
    var targets by remember(environmentId) { mutableStateOf<NoteWorkTargetsSnapshot?>(null) }
    var targetsLoading by remember(environmentId) { mutableStateOf(true) }
    var targetsError by remember(environmentId) { mutableStateOf<String?>(null) }
    var remoteProjects by remember(environmentId, selectedHost) { mutableStateOf<List<NoteRemoteProject>?>(null) }
    var remoteLoading by remember(environmentId, selectedHost) { mutableStateOf(false) }
    var remoteError by remember(environmentId, selectedHost) { mutableStateOf<String?>(null) }
    var reloadNonce by remember { mutableIntStateOf(0) }
    var pending by remember { mutableStateOf(false) }
    var completed by remember { mutableStateOf(false) }
    var nodeMenuExpanded by remember { mutableStateOf(false) }
    var modelMenuExpanded by remember { mutableStateOf(false) }

    LaunchedEffect(environmentId, path, attempt, completed) {
        if (!completed) {
            NotesWorkAttemptStore.put(environmentId, path, attempt)
        }
    }

    BackHandler(enabled = pending) { /* RN usePreventRemove(pending) */ }
    // RN usePreventRemove(pending) also covers the scrim tap and the drag down (NoteStartWorkRouteScreen.tsx:53).
    GoatBeforeRemove { pending }

    LaunchedEffect(completed, pending) {
        if (completed && !pending) navigator.goBack()
    }

    LaunchedEffect(coreClient, environmentId, reloadNonce) {
        if (environmentId.isEmpty()) return@LaunchedEffect
        targetsLoading = true
        targetsError = null
        when (val access = coreClient.loadNotesEnvironmentAccess(environmentId)) {
            is CoreValueResult.Success -> {
                allowed = access.value.canWrite
                models = access.value.models
            }
            is CoreValueResult.Failure -> allowed = false
        }
        when (val res = coreClient.loadNoteWorkTargets(environmentId)) {
            is CoreValueResult.Success -> targets = res.value
            is CoreValueResult.Failure -> targetsError = res.message
        }
        targetsLoading = false
    }

    LaunchedEffect(coreClient, environmentId, selectedHost, reloadNonce) {
        val host = selectedHost ?: return@LaunchedEffect
        remoteLoading = true
        remoteError = null
        when (val res = coreClient.loadNoteWorkTargetProjects(environmentId, host)) {
            is CoreValueResult.Success -> remoteProjects = res.value
            is CoreValueResult.Failure -> remoteError = res.message
        }
        remoteLoading = false
    }

    val sortedHosts = remember(targets?.hosts) {
        targets?.hosts.orEmpty().sortedByDescending { it.kind == NoteRemoteHostKind.LINKED }
    }
    val hubProjects = targets?.hubProjects.orEmpty()
    val hubProject = hubProjects.find {
        val t = selectedTarget
        t is NoteWorkTarget.Hub && t.projectId == it.projectId
    } ?: hubProjects.firstOrNull()
    val remoteProject = remoteProjects.orEmpty().find {
        val t = selectedTarget
        t is NoteWorkTarget.Host && t.host == selectedHost && t.projectPath == it.path
    } ?: remoteProjects?.firstOrNull()

    val effectiveTarget: NoteWorkTarget? = attempt.input?.target ?: if (selectedHost == null) {
        hubProject?.let { NoteWorkTarget.Hub(it.projectId) }
    } else {
        remoteProject?.let { NoteWorkTarget.Host(selectedHost!!, it.path) }
    }

    val discoveringProjects = if (selectedHost == null) targetsLoading else remoteLoading
    val hasProjectData = if (selectedHost == null) targets != null else remoteProjects != null
    val loadingProjects = discoveringProjects && !hasProjectData
    val queryError = targetsError ?: if (selectedHost == null) null else remoteError
    val discoveryBlocked = attempt.input == null && (discoveringProjects || queryError != null)
    val frozen = pending || completed || attempt.input != null

    val selectedModelOption = models.find {
        it.selection.instanceId == selectedModel?.instanceId && it.selection.model == selectedModel?.model
    }
    val groupedModels = remember(models) { models.groupBy { it.providerLabel } }

    fun launchWork() {
        val target = effectiveTarget ?: return
        if (pending || completed || !allowed || discoveryBlocked || attempt.ambiguous) return
        val captured = captureNoteWorkAttempt(attempt, path, target, selectedModel)
        storeAttempt(captured)
        val input = captured.input ?: return
        scope.launch {
            pending = true
            workState = workState.copy(error = null)
            when (val res = coreClient.startNoteWork(environmentId, input)) {
                is CoreValueResult.Success -> when (val outcome = res.value) {
                    is NoteStartWorkOutcome.Started -> {
                        NotesWorkAttemptStore.remove(environmentId, path)
                        completed = true
                    }
                    is NoteStartWorkOutcome.Ambiguous -> {
                        storeAttempt(captured.copy(ambiguous = true))
                        workState = workState.copy(error = outcome.message)
                    }
                }
                is CoreValueResult.Failure -> workState = workState.copy(error = res.message)
            }
            pending = false
        }
    }

    val startWorkTitle = stringResource(R.string.a8_notes_start_work_title)
    val thisHubLabel = stringResource(R.string.a8_notes_this_hub)
    val chooseNodeLabel = stringResource(R.string.a8_notes_start_work_choose_node)
    val hubDefaultLabel = stringResource(R.string.a8_notes_start_work_hub_default)
    val chooseModelLabel = stringResource(R.string.a8_notes_start_work_choose_model)

    Column(modifier = Modifier.fillMaxWidth()) {
        DomainHeader(
            title = startWorkTitle,
            onClose = { if (!pending) navigator.goBack() },
            showBottomBorder = true,
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                text = path,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            // Node picker
            Text(
                text = stringResource(R.string.a8_notes_start_work_node),
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Box(Modifier.fillMaxWidth()) {
                val nodeLabel = if (selectedHost == null) {
                    thisHubLabel
                } else {
                    sortedHosts.find { it.host == selectedHost }?.label ?: selectedHost!!
                }
                DomainButton(
                    label = nodeLabel,
                    tone = DomainButtonTone.Secondary,
                    enabled = !frozen,
                    onClick = { nodeMenuExpanded = true },
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = chooseNodeLabel },
                )
                DropdownMenu(
                    expanded = nodeMenuExpanded,
                    onDismissRequest = { nodeMenuExpanded = false },
                ) {
                    DropdownMenuItem(
                        text = { Text(if (selectedHost == null) "✓ $thisHubLabel" else thisHubLabel) },
                        enabled = !frozen,
                        onClick = {
                            nodeMenuExpanded = false
                            if (selectedHost != null) {
                                workState = workState.copy(
                                    selectedHost = null,
                                    selectedTarget = hubProjects.firstOrNull()?.let { NoteWorkTarget.Hub(it.projectId) },
                                )
                            }
                        },
                    )
                    sortedHosts.forEach { entry ->
                        val checked = selectedHost == entry.host
                        DropdownMenuItem(
                            text = { Text(if (checked) "✓ ${entry.label}" else entry.label) },
                            enabled = !frozen,
                            onClick = {
                                nodeMenuExpanded = false
                                if (selectedHost != entry.host) {
                                    workState = workState.copy(
                                        selectedHost = entry.host,
                                        selectedTarget = null,
                                    )
                                }
                            },
                        )
                    }
                }
            }

            // Project picker
            Text(
                text = stringResource(R.string.a8_notes_start_work_project),
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            if (selectedHost == null) {
                hubProjects.forEach { project ->
                    val isSelected = effectiveTarget is NoteWorkTarget.Hub && effectiveTarget.projectId == project.projectId
                    DomainButton(
                        label = if (isSelected) {
                            stringResource(R.string.a8_notes_start_work_project_selected, project.title)
                        } else {
                            project.title
                        },
                        tone = if (isSelected) DomainButtonTone.Primary else DomainButtonTone.Secondary,
                        enabled = !frozen,
                        onClick = {
                            workState = workState.copy(selectedTarget = NoteWorkTarget.Hub(project.projectId))
                        },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            } else {
                remoteProjects.orEmpty().forEach { project ->
                    val isSelected = effectiveTarget is NoteWorkTarget.Host &&
                        effectiveTarget.host == selectedHost &&
                        effectiveTarget.projectPath == project.path
                    DomainButton(
                        label = if (isSelected) {
                            stringResource(R.string.a8_notes_start_work_project_selected, project.title)
                        } else {
                            project.title
                        },
                        tone = if (isSelected) DomainButtonTone.Primary else DomainButtonTone.Secondary,
                        enabled = !frozen,
                        onClick = {
                            workState = workState.copy(selectedTarget = NoteWorkTarget.Host(selectedHost!!, project.path))
                        },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            if (loadingProjects) {
                Text(
                    text = stringResource(R.string.a8_notes_start_work_loading_projects),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else if (
                !discoveringProjects &&
                queryError == null &&
                ((selectedHost == null && hubProjects.isEmpty()) ||
                    (selectedHost != null && remoteProjects.orEmpty().isEmpty()))
            ) {
                Text(
                    text = stringResource(R.string.a8_notes_start_work_no_projects),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }

            // Model picker
            Text(
                text = stringResource(R.string.a8_notes_start_work_model),
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Box(Modifier.fillMaxWidth()) {
                val modelLabel = if (selectedModel != null) {
                    "${selectedModelOption?.providerLabel ?: selectedModel!!.instanceId} · ${selectedModelOption?.label ?: selectedModel!!.model}"
                } else {
                    hubDefaultLabel
                }
                DomainButton(
                    label = modelLabel,
                    tone = DomainButtonTone.Secondary,
                    enabled = !frozen,
                    onClick = { modelMenuExpanded = true },
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = chooseModelLabel },
                )
                DropdownMenu(
                    expanded = modelMenuExpanded,
                    onDismissRequest = { modelMenuExpanded = false },
                ) {
                    DropdownMenuItem(
                        text = { Text(if (selectedModel == null) "✓ $hubDefaultLabel" else hubDefaultLabel) },
                        enabled = !frozen,
                        onClick = {
                            modelMenuExpanded = false
                            workState = workState.copy(selectedModel = null)
                        },
                    )
                    groupedModels.forEach { (providerLabel, options) ->
                        HorizontalDivider()
                        options.forEach { option ->
                            val isSelected = option == selectedModelOption
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        if (isSelected) "✓ $providerLabel · ${option.label}" else "$providerLabel · ${option.label}",
                                    )
                                },
                                enabled = !frozen && !option.isUnavailable,
                                onClick = {
                                    modelMenuExpanded = false
                                    workState = workState.copy(selectedModel = option.selection)
                                },
                            )
                        }
                    }
                }
            }

            Text(
                text = stringResource(R.string.a8_notes_start_work_runtime_note),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (attempt.input != null) {
                Text(
                    text = stringResource(R.string.a8_notes_start_work_retry_note),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            if (attempt.ambiguous) {
                GoatFeedbackBanner(
                    message = stringResource(R.string.a8_notes_start_work_ambiguous),
                    isDanger = true,
                )
            }
            val bannerError = error ?: queryError
            if (bannerError != null) {
                GoatFeedbackBanner(message = bannerError, isDanger = true)
            }

            DomainButton(
                label = when {
                    pending -> stringResource(R.string.a8_notes_start_work_starting)
                    attempt.input != null -> stringResource(R.string.a8_notes_start_work_retry)
                    else -> startWorkTitle
                },
                tone = DomainButtonTone.Primary,
                enabled = allowed && effectiveTarget != null && !pending && !completed && !discoveryBlocked && !attempt.ambiguous,
                onClick = ::launchWork,
                modifier = Modifier.fillMaxWidth(),
            )
            if (attempt.input != null) {
                DomainButton(
                    label = stringResource(R.string.a8_notes_start_work_start_again),
                    tone = DomainButtonTone.Secondary,
                    enabled = !pending && !completed,
                    onClick = {
                        storeAttempt(beginNoteWorkAttempt(UUID.randomUUID().toString()))
                        workState = workState.copy(error = null)
                    },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            DomainButton(
                label = stringResource(R.string.a8_notes_start_work_reload_targets),
                tone = DomainButtonTone.Secondary,
                enabled = !pending && !completed,
                onClick = { reloadNonce += 1 },
                modifier = Modifier.fillMaxWidth(),
            )
            Spacer(Modifier.height(8.dp))
        }
    }
}
