package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.AddProjectRemoteSourceStatus
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Shared route param keys matching RN `AddProject*Route.tsx` and A9's `NewTaskProjectScreen.kt:283-290`.
 */
internal object AddProjectRouteKeys {
    const val ENVIRONMENT_ID = "environmentId"
    const val SOURCE = "source"
    const val REMOTE_URL = "remoteUrl"
    const val REPOSITORY_TITLE = "repositoryTitle"
    const val REPOSITORY_NAME = "repositoryName"
    const val PROMPT = "prompt"
}

@Composable
internal fun rememberLoadedAddProjectEnvironments(
    coreClient: Wave12GAddProjectCoreCalls,
): Pair<List<AddProjectEnvironmentOption>, Boolean> {
    var environments by remember(coreClient) { mutableStateOf<List<AddProjectEnvironmentOption>>(emptyList()) }
    var loading by remember(coreClient) { mutableStateOf(true) }
    LaunchedEffect(coreClient) {
        loading = true
        when (val result = coreClient.loadAddProjectEnvironments()) {
            is CoreValueResult.Success -> environments = result.value
            is CoreValueResult.Failure -> environments = emptyList()
        }
        loading = false
    }
    return environments to loading
}

/**
 * RN `AddProjectSourceScreen` / `AddProjectSourceRoute`
 * (apps/mobile/src/features/projects/AddProjectScreen.tsx:272-427,
 * apps/mobile/src/features/projects/AddProjectSourceRoute.tsx:8-12,
 * apps/mobile/src/Stack.tsx:840-848).
 */
@Composable
fun AddProjectSourceScreen(
    coreClient: Wave12GAddProjectCoreCalls,
    requestedEnvironmentId: String? = null,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val (rawEnvironments, loadingEnvironments) = rememberLoadedAddProjectEnvironments(coreClient)
    val selector = remember(coreClient) { AddProjectSourceEnvironmentSelector() }
    var selectionTick by remember { mutableIntStateOf(0) }
    selector.syncRequestedEnvironment(requestedEnvironmentId)
    @Suppress("UNUSED_EXPRESSION")
    selectionTick

    val environmentOptions = selector.filterAndSort(rawEnvironments)
    val selectedEnvironment = selector.resolve(rawEnvironments)
    val isConnected = canCreateProjectInEnvironment(selectedEnvironment?.connectionPhase)
    val canCreateProject = selectedEnvironment?.canCreateProject == true
    val canCloneProject = selectedEnvironment?.effectiveCanCloneProject() == true

    var remoteSources by remember(selectedEnvironment?.environmentId) {
        mutableStateOf<List<AddProjectRemoteSourceStatus>?>(null)
    }
    var discoveryPending by remember(selectedEnvironment?.environmentId) { mutableStateOf(false) }

    LaunchedEffect(coreClient, selectedEnvironment?.environmentId, isConnected) {
        val envId = selectedEnvironment?.environmentId
        if (envId == null || !isConnected) {
            remoteSources = null
            discoveryPending = false
            return@LaunchedEffect
        }
        discoveryPending = true
        when (val result = coreClient.loadAddProjectRemoteSources(envId)) {
            is CoreValueResult.Success -> remoteSources = result.value
            is CoreValueResult.Failure -> remoteSources = null
        }
        discoveryPending = false
    }

    val readiness = buildAddProjectRemoteSourceReadiness(remoteSources)
    val canOpenNew = navigator.canOpen(GoatRouteName.AddProjectNew)
    val canOpenLocal = navigator.canOpen(GoatRouteName.AddProjectLocal)
    val canOpenRepo = navigator.canOpen(GoatRouteName.AddProjectRepository)

    AddProjectShell(
        title = "Add project",
        onBack = { navigator.goBack() },
        modifier = modifier,
    ) {
        if (loadingEnvironments && rawEnvironments.isEmpty()) {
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

        if (selectedEnvironment == null) {
            EmptyEnvironmentState(environments = rawEnvironments)
        }

        if (environmentOptions.size > 1 || (selectedEnvironment != null && !isConnected)) {
            AddProjectSectionTitle("Environments")
            AddProjectListSection {
                environmentOptions.forEachIndexed { index, environment ->
                    val envConnected = canCreateProjectInEnvironment(environment.connectionPhase)
                    val isSelected = environment.environmentId == selectedEnvironment?.environmentId
                    AddProjectListRow(
                        title = environment.label,
                        subtitle = if (envConnected) {
                            null
                        } else {
                            addProjectConnectionStatusText(
                                phase = environment.connectionPhase,
                                error = environment.connectionError,
                                unreachable = environment.connectionUnreachable,
                            )
                        },
                        icon = { EnvironmentMachineIcon(environment.machineKind) },
                        selected = isSelected,
                        disabled = !envConnected,
                        isFirst = index == 0,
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
                        onClick = {
                            selector.selectManual(environment.environmentId)
                            selectionTick += 1
                        },
                    )
                }
            }
        }

        if (selectedEnvironment != null) {
            val showNewRow = selectedEnvironment.newProjectsRoot != null && canOpenNew
            val remoteCandidates = buildList {
                if (canOpenRepo) {
                    add("url")
                    addAll(
                        sortAddProjectProviderSources(
                            readiness = readiness,
                            offeredProviders = selectedEnvironment.offeredSourceControlProviders,
                        ),
                    )
                }
            }
            if (showNewRow || canOpenLocal || remoteCandidates.isNotEmpty()) {
                var renderedFirst = false
                AddProjectListSection {
                    if (showNewRow) {
                        val isFirst = !renderedFirst
                        renderedFirst = true
                        AddProjectListRow(
                            title = "New project",
                            subtitle = "Start a new Git repository from a name",
                            disabled = !isConnected,
                            icon = {
                                Icon(
                                    imageVector = Icons.Rounded.Add,
                                    contentDescription = null,
                                    tint = colors.foreground,
                                    modifier = Modifier.size(24.dp),
                                )
                            },
                            isFirst = isFirst,
                            onClick = {
                                navigator.push(
                                    GoatRoute.AddProjectNew(
                                        GoatRouteParams(
                                            mapOf(AddProjectRouteKeys.ENVIRONMENT_ID to selectedEnvironment.environmentId),
                                        ),
                                    ),
                                )
                            },
                        )
                    }
                    if (canOpenLocal) {
                        val isFirst = !renderedFirst
                        renderedFirst = true
                        AddProjectListRow(
                            title = "Local folder",
                            subtitle = if (canCreateProject) {
                                "Browse a folder on disk"
                            } else {
                                "This connection cannot add projects."
                            },
                            icon = {
                                Icon(
                                    imageVector = Icons.Rounded.CreateNewFolder,
                                    contentDescription = null,
                                    tint = colors.foreground,
                                    modifier = Modifier.size(24.dp),
                                )
                            },
                            isFirst = isFirst,
                            disabled = !isConnected || !canCreateProject,
                            onClick = {
                                navigator.push(
                                    GoatRoute.AddProjectLocal(
                                        GoatRouteParams(
                                            mapOf(AddProjectRouteKeys.ENVIRONMENT_ID to selectedEnvironment.environmentId),
                                        ),
                                    ),
                                )
                            },
                        )
                    }
                    remoteCandidates.forEach { candidate ->
                        val isFirst = !renderedFirst
                        renderedFirst = true
                        val entry = readiness(candidate)
                        val ready = canCloneProject && entry.ready
                        val hint = when {
                            !canCloneProject -> "This connection cannot clone projects."
                            entry.ready -> addProjectRemoteSourcePathHint(candidate)
                            else -> entry.hint.orEmpty()
                        }
                        SourceControlRow(
                            source = candidate,
                            selectedEnvironmentId = selectedEnvironment.environmentId,
                            ready = ready,
                            hint = hint,
                            isFirst = isFirst,
                        )
                    }
                }
            }
            if (discoveryPending) {
                Box(
                    modifier = Modifier.fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        color = colors.foregroundMuted,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
    }
}

/** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:214-270. */
@Composable
private fun SourceControlRow(
    source: String,
    selectedEnvironmentId: String,
    ready: Boolean,
    hint: String,
    isFirst: Boolean,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val providerLabel = addProjectRemoteSourceLabel(source)
    val title = if (source == "url") "Git URL" else "$providerLabel repository"
    val subtitle = when {
        !ready -> hint
        source == "url" -> "Clone from a remote URL"
        else -> "Clone $providerLabel $hint"
    }
    AddProjectListRow(
        title = title,
        subtitle = subtitle,
        icon = {
            if (source == "url") {
                Icon(
                    imageVector = Icons.Rounded.Link,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(24.dp),
                )
            } else {
                SourceControlIcon(kind = source, size = 24.dp, tint = colors.foreground)
            }
        },
        disabled = !ready,
        isFirst = isFirst,
        onClick = if (ready) {
            {
                navigator.push(
                    GoatRoute.AddProjectRepository(
                        GoatRouteParams(
                            mapOf(
                                AddProjectRouteKeys.ENVIRONMENT_ID to selectedEnvironmentId,
                                AddProjectRouteKeys.SOURCE to source,
                            ),
                        ),
                    ),
                )
            }
        } else {
            null
        },
    )
}

/**
 * RN `AddProjectRepositoryScreen` / `AddProjectRepositoryRoute`
 * (apps/mobile/src/features/projects/AddProjectScreen.tsx:437-544,
 * apps/mobile/src/features/projects/AddProjectRepositoryRoute.tsx:15-28,
 * apps/mobile/src/Stack.tsx:849-853).
 */
@Composable
fun AddProjectRepositoryScreen(
    coreClient: Wave12GAddProjectCoreCalls,
    params: GoatRouteParams,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val (environments, loadingEnvironments) = rememberLoadedAddProjectEnvironments(coreClient)
    val requestedEnvironmentId = params[AddProjectRouteKeys.ENVIRONMENT_ID]
    val environment = resolveAddProjectEnvironment(environments, requestedEnvironmentId)
    val source = parseAddProjectRemoteSource(params[AddProjectRouteKeys.SOURCE])
    val screenTitle = if (source == "url") "Git URL" else addProjectRemoteSourceLabel(source)

    var repositoryInput by remember(params) { mutableStateOf("") }
    var isSubmitting by remember(params) { mutableStateOf(false) }
    var error by remember(params) { mutableStateOf<String?>(null) }
    var activeLookupJob by remember { mutableStateOf<Job?>(null) }
    val originEntry = remember(navigator.stack.lastOrNull()?.key, params) { navigator.stack.lastOrNull() }

    DisposableEffect(Unit) {
        onDispose {
            activeLookupJob?.cancel()
            activeLookupJob = null
        }
    }

    fun isStillActive(): Boolean {
        val current = navigator.stack.lastOrNull() ?: return false
        return originEntry != null && current.key == originEntry.key && current.route == originEntry.route
    }

    fun lookupRepository() {
        val env = environment ?: return
        val trimmed = repositoryInput.trim()
        if (trimmed.isEmpty() || activeLookupJob?.isActive == true || isSubmitting) return
        if (!isStillActive()) return
        val incompleteOwner = githubIncompleteOwnerRepositoryMessage(source, repositoryInput)
        if (incompleteOwner != null) {
            error = incompleteOwner
            return
        }
        error = null
        val provider = addProjectRemoteSourceProvider(source)
        if (provider == null) {
            if (!navigator.canOpen(GoatRouteName.AddProjectDestination)) return
            val remoteUrl = normalizePastedCloneUrl(repositoryInput)
            navigator.push(
                GoatRoute.AddProjectDestination(
                    GoatRouteParams(
                        mapOf(
                            AddProjectRouteKeys.ENVIRONMENT_ID to env.environmentId,
                            AddProjectRouteKeys.SOURCE to source,
                            AddProjectRouteKeys.REMOTE_URL to remoteUrl,
                            AddProjectRouteKeys.REPOSITORY_TITLE to remoteUrl,
                            AddProjectRouteKeys.REPOSITORY_NAME to getCloneDirectoryName(remoteUrl),
                        ),
                    ),
                ),
            )
            return
        }
        isSubmitting = true
        activeLookupJob = scope.launch {
            val result = coreClient.lookupAddProjectRepository(env.environmentId, provider, trimmed)
            activeLookupJob = null
            isSubmitting = false
            if (!isStillActive()) return@launch
            when (result) {
                is CoreValueResult.Failure -> {
                    error = result.message.ifBlank { "An error occurred." }
                }
                is CoreValueResult.Success -> {
                    if (!navigator.canOpen(GoatRouteName.AddProjectDestination)) return@launch
                    val repo = result.value
                    navigator.push(
                        GoatRoute.AddProjectDestination(
                            GoatRouteParams(
                                mapOf(
                                    AddProjectRouteKeys.ENVIRONMENT_ID to env.environmentId,
                                    AddProjectRouteKeys.SOURCE to source,
                                    AddProjectRouteKeys.REMOTE_URL to getDefaultCloneUrl(repo),
                                    AddProjectRouteKeys.REPOSITORY_TITLE to repo.nameWithOwner,
                                    AddProjectRouteKeys.REPOSITORY_NAME to getCloneDirectoryName(repo.nameWithOwner),
                                ),
                            ),
                        ),
                    )
                }
            }
        }
    }

    AddProjectShell(
        title = screenTitle,
        onBack = { navigator.goBack() },
        modifier = modifier,
    ) {
        val err = error
        if (err != null) {
            AddProjectErrorBanner(message = err)
        }
        if (loadingEnvironments && environments.isEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    color = GoatTheme.colors.foregroundMuted,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(24.dp),
                )
            }
        } else if (environment != null) {
            val placeholder = if (source == "url") {
                defaultHostCloneUrl("org/repo") ?: "https://example.com/org/repo.git"
            } else {
                addProjectRemoteSourcePathHint(source)
            }
            AddProjectPathInput(
                value = repositoryInput,
                onValueChange = { repositoryInput = it },
                onSubmit = ::lookupRepository,
                placeholder = placeholder,
                imeAction = ImeAction.Next,
                enabled = !isSubmitting,
                normalizePaste = false,
            )
            AddProjectPrimaryButton(
                label = if (source == "url") "Continue" else "Lookup repository",
                disabled = isSubmitting || repositoryInput.trim().isEmpty() ||
                    !navigator.canOpen(GoatRouteName.AddProjectDestination),
                loading = isSubmitting,
                onClick = ::lookupRepository,
            )
        } else {
            EmptyEnvironmentState(environments = environments)
        }
    }
}
