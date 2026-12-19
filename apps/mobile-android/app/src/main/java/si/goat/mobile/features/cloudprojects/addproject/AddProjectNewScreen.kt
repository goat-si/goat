package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.core.AddProjectRemoteSourceStatus
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.CreateNewProjectRequest
import si.goat.mobile.core.PublishNewProjectRepositoryRequest
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.features.newtask.rememberNewTaskFlowStore
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * RN `AddProjectNewScreen` / `AddProjectNewRoute`
 * (apps/mobile/src/features/projects/AddProjectScreen.tsx:686-958,
 * apps/mobile/src/features/projects/AddProjectNewRoute.tsx:8-12,
 * apps/mobile/src/Stack.tsx:864-868).
 */
@Composable
fun AddProjectNewScreen(
    coreClient: Wave12GAddProjectCoreCalls,
    params: GoatRouteParams,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val flowStore = rememberNewTaskFlowStore()
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val (allEnvironments, loadingEnvironments) = rememberLoadedAddProjectEnvironments(coreClient)
    val environmentOptions = allEnvironments
        .filter { it.newProjectsRoot != null && canCreateProjectInEnvironment(it.connectionPhase) }
        .sortedBy { it.label }

    var selectedEnvironmentId by remember(params[AddProjectRouteKeys.ENVIRONMENT_ID]) {
        mutableStateOf(params[AddProjectRouteKeys.ENVIRONMENT_ID])
    }
    val environment = resolveAddProjectEnvironment(environmentOptions, selectedEnvironmentId)

    var remoteSources by remember(environment?.environmentId) {
        mutableStateOf<List<AddProjectRemoteSourceStatus>?>(null)
    }
    LaunchedEffect(coreClient, environment?.environmentId) {
        val envId = environment?.environmentId ?: run {
            remoteSources = null
            return@LaunchedEffect
        }
        when (val result = coreClient.loadAddProjectRemoteSources(envId)) {
            is CoreValueResult.Success -> remoteSources = result.value
            is CoreValueResult.Failure -> remoteSources = null
        }
    }

    val publishTargets = getNewProjectPublishTargets(remoteSources, environment?.offeredSourceControlProviders)
    var name by remember { mutableStateOf("") }
    var publishes by remember { mutableStateOf(false) }
    var publishKind by remember { mutableStateOf<String?>(null) }
    val publishTarget = getNewProjectPublishTarget(publishTargets, publishKind)
    var isSubmitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var alert by remember { mutableStateOf<AddProjectAlertState?>(null) }

    val coordinator = remember(coreClient, navigator, flowStore) {
        AddProjectCreationCoordinator(coreClient, navigator, flowStore) { title, message ->
            alert = AddProjectAlertState(title, message)
        }
    }

    val trimmedName = name.trim()
    val pathPreview = environment?.newProjectsRoot?.let { root ->
        getNewProjectPathPreview(root, trimmedName)
    }
    val showMachines = environmentOptions.size > 1 || (environment == null && environmentOptions.isNotEmpty())

    fun submit() {
        val env = environment ?: return
        if (trimmedName.isEmpty() || isSubmitting) return
        val origin = navigator.stack.lastOrNull()
        isSubmitting = true
        error = null
        scope.launch {
            val createResult = coreClient.createNewProject(
                CreateNewProjectRequest(
                    environmentId = env.environmentId,
                    name = trimmedName,
                    publishProvider = if (publishes) publishTarget?.kind else null,
                    publishRepository = if (publishes && publishTarget != null && pathPreview != null) {
                        getNewProjectRepository(publishTarget, pathPreview)
                    } else {
                        null
                    },
                ),
            )
            when (createResult) {
                is CoreValueResult.Failure -> {
                    isSubmitting = false
                    error = createResult.message.ifBlank { "An error occurred." }
                }
                is CoreValueResult.Success -> {
                    val created = createResult.value
                    if (!created.commitError.isNullOrBlank()) {
                        alert = AddProjectAlertState(
                            title = "Created without a first commit",
                            message = created.commitError,
                        )
                    }
                    val target = publishTarget
                    if (publishes && target != null) {
                        scope.launch {
                            val publishResult = coreClient.publishAddProjectRepository(
                                PublishNewProjectRepositoryRequest(
                                    environmentId = env.environmentId,
                                    cwd = created.workspaceRoot,
                                    provider = target.kind,
                                    repository = getNewProjectRepository(target, created.workspaceRoot),
                                    visibility = "private",
                                ),
                            )
                            when (publishResult) {
                                is CoreActionResult.Rejected -> {
                                    alert = AddProjectAlertState(
                                        title = "Could not create the ${target.label} repository",
                                        message = publishResult.message.ifBlank { "An error occurred." },
                                    )
                                }
                                is CoreActionResult.Unavailable -> {
                                    alert = AddProjectAlertState(
                                        title = "Could not create the ${target.label} repository",
                                        message = publishResult.reason.ifBlank { "An error occurred." },
                                    )
                                }
                                CoreActionResult.Accepted,
                                is CoreActionResult.QueuedOffline,
                                -> Unit
                            }
                        }
                    }
                    val projected = when (val wait = coreClient.waitForAddProjectProjected(env.environmentId, created.projectId)) {
                        is CoreValueResult.Success -> wait.value
                        is CoreValueResult.Failure -> null
                    }
                    isSubmitting = false
                    if (projected == null) {
                        name = ""
                        error = AddProjectCreationCoordinator.PROJECTION_TIMEOUT_MESSAGE
                        return@launch
                    }
                    coordinator.openNewTaskDraft(
                        environmentId = env.environmentId,
                        projectId = created.projectId,
                        title = trimmedName,
                        origin = origin,
                    )
                }
            }
        }
    }

    AddProjectAlertDialog(alert = alert, onDismiss = { alert = null })

    AddProjectShell(
        title = "New project",
        onBack = { navigator.goBack() },
        modifier = modifier,
    ) {
        val err = error
        if (err != null) {
            AddProjectErrorBanner(message = err)
        }
        if (loadingEnvironments && allEnvironments.isEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    color = colors.foregroundMuted,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(24.dp),
                )
            }
            return@AddProjectShell
        }

        if (environment != null) {
            AddProjectPathInput(
                value = name,
                onValueChange = { name = it },
                onSubmit = ::submit,
                placeholder = "Project name",
                enabled = !isSubmitting,
                normalizePaste = false,
            )
            if (pathPreview != null) {
                val previewText = when {
                    trimmedName.isNotEmpty() && showMachines -> "Creates $pathPreview on ${environment.label}"
                    trimmedName.isNotEmpty() -> "Creates $pathPreview"
                    showMachines -> "Goes in ${environment.newProjectsRoot.orEmpty()} on ${environment.label}"
                    else -> "Goes in ${environment.newProjectsRoot.orEmpty()}"
                }
                Text(
                    text = previewText,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
            if (showMachines) {
                NewProjectMachineRows(
                    options = environmentOptions,
                    selectedId = environment.environmentId,
                    disabled = isSubmitting,
                    onSelect = { selectedEnvironmentId = it },
                )
            }
            if (publishTarget != null) {
                val toggleLabel = "Create private repository on ${publishTarget.label}"
                val toggleSubtitle = if (trimmedName.isNotEmpty() && pathPreview != null) {
                    getNewProjectRepository(publishTarget, pathPreview)
                } else {
                    publishTarget.owner
                }
                AddProjectListSection {
                    AddProjectListRow(
                        title = toggleLabel,
                        subtitle = toggleSubtitle,
                        icon = { SourceControlIcon(kind = publishTarget.kind, size = 24.dp, tint = colors.foreground) },
                        isFirst = true,
                        showChevron = false,
                        disabled = isSubmitting,
                        trailing = {
                            Switch(
                                checked = publishes,
                                onCheckedChange = { publishes = it },
                                enabled = !isSubmitting,
                                colors = SwitchDefaults.colors(
                                    checkedThumbColor = colors.switchActiveThumb,
                                    checkedTrackColor = colors.switchActiveTrack,
                                    uncheckedThumbColor = colors.switchInactiveThumb,
                                    uncheckedTrackColor = colors.switchInactiveTrack,
                                ),
                                modifier = Modifier
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .semantics { contentDescription = toggleLabel },
                            )
                        },
                        onClick = { publishes = !publishes },
                    )
                    if (publishes && publishTargets.size > 1) {
                        publishTargets.forEach { target ->
                            val isSelected = target.kind == publishTarget.kind
                            AddProjectListRow(
                                title = target.label,
                                icon = { SourceControlIcon(kind = target.kind, size = 24.dp, tint = colors.foreground) },
                                selected = isSelected,
                                disabled = isSubmitting,
                                isFirst = false,
                                showChevron = false,
                                trailing = if (isSelected) {
                                    {
                                        Icon(
                                            imageVector = Icons.Rounded.Check,
                                            contentDescription = null,
                                            tint = colors.foreground,
                                            modifier = Modifier.size(20.dp),
                                        )
                                    }
                                } else {
                                    null
                                },
                                onClick = { publishKind = target.kind },
                            )
                        }
                    }
                }
            }
            AddProjectPrimaryButton(
                label = "Create project",
                disabled = isSubmitting || trimmedName.isEmpty(),
                loading = isSubmitting,
                onClick = ::submit,
            )
            val canGoToExisting = navigator.stack.size > 1 || navigator.canOpen(GoatRouteName.AddProject)
            if (canGoToExisting) {
                AddProjectListSection {
                    AddProjectListRow(
                        title = "Add existing project",
                        subtitle = "Open a folder or clone a repository",
                        icon = {
                            Icon(
                                imageVector = Icons.Rounded.CreateNewFolder,
                                contentDescription = null,
                                tint = colors.foreground,
                                modifier = Modifier.size(24.dp),
                            )
                        },
                        isFirst = true,
                        onClick = {
                            if (navigator.stack.size > 1) {
                                navigator.goBack()
                            } else if (navigator.canOpen(GoatRouteName.AddProject)) {
                                navigator.replace(GoatRoute.AddProject())
                            }
                        },
                    )
                }
            }
        } else if (environmentOptions.isNotEmpty()) {
            NewProjectMachineRows(
                options = environmentOptions,
                selectedId = null,
                disabled = isSubmitting,
                onSelect = { selectedEnvironmentId = it },
            )
        } else {
            EmptyEnvironmentState(environments = allEnvironments)
        }
    }
}

@Composable
private fun NewProjectMachineRows(
    options: List<si.goat.mobile.core.AddProjectEnvironmentOption>,
    selectedId: String?,
    disabled: Boolean,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    AddProjectListSection {
        options.forEachIndexed { index, option ->
            val selected = option.environmentId == selectedId
            AddProjectListRow(
                title = option.label,
                icon = { EnvironmentMachineIcon(option.machineKind) },
                selected = selected,
                disabled = disabled,
                isFirst = index == 0,
                showChevron = false,
                trailing = if (selected) {
                    {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                } else {
                    null
                },
                onClick = { onSelect(option.environmentId) },
            )
        }
    }
}
