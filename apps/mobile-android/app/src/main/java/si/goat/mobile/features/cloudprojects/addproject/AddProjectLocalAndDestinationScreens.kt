package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.core.CloneProjectRequest
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.features.newtask.rememberNewTaskFlowStore
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme

/**
 * RN `AddProjectLocalFolderScreen` / `AddProjectLocalRoute`
 * (apps/mobile/src/features/projects/AddProjectScreen.tsx:960-1023,
 * apps/mobile/src/features/projects/AddProjectLocalRoute.tsx:8-12,
 * apps/mobile/src/Stack.tsx:859-863).
 */
@Composable
fun AddProjectLocalFolderScreen(
    coreClient: Wave12GAddProjectCoreCalls,
    params: GoatRouteParams,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val flowStore = rememberNewTaskFlowStore()
    val scope = rememberCoroutineScope()
    val (environments, loadingEnvironments) = rememberLoadedAddProjectEnvironments(coreClient)
    val environment = resolveAddProjectEnvironment(environments, params[AddProjectRouteKeys.ENVIRONMENT_ID])
    val canCreateProject = environment?.canCreateProject == true

    val browseController = remember(coreClient) {
        BrowsePathController { envId, partialPath ->
            coreClient.browseAddProjectFolderWithOutcome(envId, partialPath)
        }
    }
    DisposableEffect(browseController) {
        onDispose { browseController.invalidate() }
    }
    var browseTick by remember { mutableIntStateOf(0) }
    @Suppress("UNUSED_EXPRESSION")
    browseTick
    val pathInput = browseController.pathFor(environment)
    val isBrowseNavigating = browseController.isBrowseNavigating(environment?.environmentId)

    var isSubmitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var alert by remember { mutableStateOf<AddProjectAlertState?>(null) }

    val coordinator = remember(coreClient, navigator, flowStore) {
        AddProjectCreationCoordinator(coreClient, navigator, flowStore) { title, message ->
            alert = AddProjectAlertState(title, message)
        }
    }

    fun submitPath() {
        val env = environment ?: return
        if (isBrowseNavigating || isSubmitting) return
        error = null
        val resolved = resolveAddProjectPath(pathInput, env.platform)
        if (resolved is AddProjectPathResolution.Error) {
            error = resolved.error
            return
        }
        val resolvedPath = (resolved as AddProjectPathResolution.Ok).path
        val origin = navigator.stack.lastOrNull()
        isSubmitting = true
        scope.launch {
            val lookupPath = if (resolvedPath.startsWith("~")) {
                browseController.resolveHomePath(env, resolvedPath)
            } else {
                resolvedPath
            }
            val failure = coordinator.createLocalProject(
                environment = env,
                workspaceRoot = resolvedPath,
                origin = origin,
                lookupPath = lookupPath,
            )
            if (failure != null) error = failure
            isSubmitting = false
        }
    }

    AddProjectAlertDialog(alert = alert, onDismiss = { alert = null })

    AddProjectShell(
        title = "Local folder",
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
            if (!canCreateProject) {
                AddProjectErrorBanner(message = "This connection cannot add projects.")
            }
            AddProjectPathInput(
                value = pathInput,
                onValueChange = { next ->
                    browseController.setPathInput(environment, next)
                    browseTick += 1
                },
                onSubmit = ::submitPath,
                enabled = !isSubmitting,
            )
            AddProjectPrimaryButton(
                label = "Add project",
                disabled = !canCreateProject || isBrowseNavigating || isSubmitting,
                loading = isSubmitting,
                onClick = ::submitPath,
            )
            FolderBrowserSection(
                coreClient = coreClient,
                environment = environment,
                pathInput = pathInput,
                onNavigateToBrowsePath = { dir, selected ->
                    val ok = browseController.navigateToBrowsePath(
                        environment = environment,
                        browseDirectoryPath = dir,
                        selectedDirectoryName = selected,
                    )
                    browseTick += 1
                    ok
                },
            )
        } else {
            EmptyEnvironmentState(environments = environments)
        }
    }
}

/**
 * RN `AddProjectDestinationScreen` / `AddProjectDestinationRoute`
 * (apps/mobile/src/features/projects/AddProjectScreen.tsx:1025-1205,
 * apps/mobile/src/features/projects/AddProjectDestinationRoute.tsx:13-17,
 * apps/mobile/src/Stack.tsx:854-858).
 */
@Composable
fun AddProjectDestinationScreen(
    coreClient: Wave12GAddProjectCoreCalls,
    params: GoatRouteParams,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val flowStore = rememberNewTaskFlowStore()
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val (environments, loadingEnvironments) = rememberLoadedAddProjectEnvironments(coreClient)
    val environment = resolveAddProjectEnvironment(environments, params[AddProjectRouteKeys.ENVIRONMENT_ID])

    val remoteUrl = params[AddProjectRouteKeys.REMOTE_URL]?.takeIf { it.isNotBlank() }
    val repositoryTitle = params[AddProjectRouteKeys.REPOSITORY_TITLE]?.takeIf { it.isNotBlank() }
    val prompt = params[AddProjectRouteKeys.PROMPT]?.takeIf { it.isNotBlank() }
    val repositoryName = params[AddProjectRouteKeys.REPOSITORY_NAME]?.trim().orEmpty()
    val canCloneProject = environment?.effectiveCanCloneProject() == true

    val ghqDirectoryPath = if (remoteUrl != null && environment?.ghqCloneLayout == true) {
        getCloneDirectoryPath(remoteUrl, ghqCloneLayout = true, repository = repositoryName)
    } else {
        null
    }
    val cloneDirectoryName = ghqDirectoryPath?.split('/')?.lastOrNull() ?: repositoryName

    val browseController = remember(coreClient) {
        BrowsePathController { envId, partialPath ->
            coreClient.browseAddProjectFolderWithOutcome(envId, partialPath)
        }
    }
    DisposableEffect(browseController) {
        onDispose { browseController.invalidate() }
    }
    var browseTick by remember { mutableIntStateOf(0) }
    @Suppress("UNUSED_EXPRESSION")
    browseTick
    val pathInput = browseController.pathFor(
        environment = environment,
        pinnedDirectoryName = cloneDirectoryName,
        cloneDirectoryPath = ghqDirectoryPath ?: repositoryName,
    )
    val isBrowseNavigating = browseController.isBrowseNavigating(environment?.environmentId)

    var isSubmitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var alert by remember { mutableStateOf<AddProjectAlertState?>(null) }

    val coordinator = remember(coreClient, navigator, flowStore) {
        AddProjectCreationCoordinator(coreClient, navigator, flowStore) { title, message ->
            alert = AddProjectAlertState(title, message)
        }
    }

    fun submitPath() {
        val env = environment ?: return
        if (!env.effectiveCanCloneProject() || remoteUrl == null || isBrowseNavigating || isSubmitting) return
        error = null
        val resolved = resolveAddProjectPath(pathInput, env.platform)
        if (resolved is AddProjectPathResolution.Error) {
            error = resolved.error
            return
        }
        val resolvedPath = (resolved as AddProjectPathResolution.Ok).path
        val origin = navigator.stack.lastOrNull()
        isSubmitting = true
        scope.launch {
            val lookupPath = browseController.resolveHomePath(env, resolvedPath)
            val openedExisting = coordinator.openExistingProject(
                environment = env,
                lookupPath = lookupPath,
                origin = origin,
                clone = AddProjectCloneMatchContext(remoteUrl = remoteUrl, prompt = prompt),
            )
            if (openedExisting) {
                isSubmitting = false
                return@launch
            }
            if (env.supportsCloneTracking) {
                val title = inferProjectTitleFromPath(resolvedPath)
                when (
                    val startResult = coreClient.cloneProjectRepository(
                        CloneProjectRequest(
                            environmentId = env.environmentId,
                            remoteUrl = remoteUrl,
                            destinationPath = resolvedPath,
                            title = title,
                            tracked = true,
                        ),
                    )
                ) {
                    is CoreValueResult.Failure -> {
                        error = startResult.message.ifBlank { "An error occurred." }
                    }
                    is CoreValueResult.Success -> {
                        val projectId = startResult.value.projectId
                        val projected = when (val wait = coreClient.waitForAddProjectProjected(env.environmentId, projectId)) {
                            is CoreValueResult.Success -> wait.value
                            is CoreValueResult.Failure -> null
                        }
                        if (projected == null) {
                            error = AddProjectCreationCoordinator.PROJECTION_TIMEOUT_MESSAGE
                        } else {
                            coordinator.openNewTaskDraft(
                                environmentId = env.environmentId,
                                projectId = projectId,
                                title = title,
                                origin = origin,
                                cloning = true,
                                prompt = prompt,
                            )
                        }
                    }
                }
                isSubmitting = false
                return@launch
            }
            when (
                val cloneResult = coreClient.cloneProjectRepository(
                    CloneProjectRequest(
                        environmentId = env.environmentId,
                        remoteUrl = remoteUrl,
                        destinationPath = resolvedPath,
                        tracked = false,
                    ),
                )
            ) {
                is CoreValueResult.Failure -> {
                    error = cloneResult.message.ifBlank { "An error occurred." }
                }
                is CoreValueResult.Success -> {
                    val failure = coordinator.createLocalProject(
                        environment = env,
                        workspaceRoot = cloneResult.value.workspaceRoot,
                        origin = origin,
                    )
                    if (failure != null) error = failure
                }
            }
            isSubmitting = false
        }
    }

    AddProjectAlertDialog(alert = alert, onDismiss = { alert = null })

    AddProjectShell(
        title = "Clone destination",
        onBack = { navigator.goBack() },
        modifier = modifier,
    ) {
        val err = error
        if (err != null) {
            AddProjectErrorBanner(message = err)
        }
        if (repositoryTitle != null) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(AddProjectFieldRadius))
                    .background(colors.groupedCard)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = repositoryTitle,
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (remoteUrl != null) {
                    Text(
                        text = remoteUrl,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (loadingEnvironments && environments.isEmpty()) {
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
        } else if (environment != null) {
            AddProjectPathInput(
                value = pathInput,
                onValueChange = { next ->
                    browseController.setPathInput(environment, next)
                    browseTick += 1
                },
                onSubmit = ::submitPath,
                enabled = !isSubmitting,
            )
            AddProjectPrimaryButton(
                label = "Clone project",
                disabled = !canCloneProject || isBrowseNavigating || isSubmitting || remoteUrl == null,
                loading = isSubmitting,
                onClick = ::submitPath,
            )
            if (!canCloneProject) {
                Text(
                    text = "This connection cannot clone projects.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            FolderBrowserSection(
                coreClient = coreClient,
                environment = environment,
                pathInput = pathInput,
                pinnedDirectoryName = cloneDirectoryName,
                cloning = remoteUrl != null,
                onNavigateToBrowsePath = { dir, selected ->
                    val ok = browseController.navigateToBrowsePath(
                        environment = environment,
                        browseDirectoryPath = dir,
                        selectedDirectoryName = selected,
                        pinnedDirectoryName = cloneDirectoryName,
                    )
                    browseTick += 1
                    ok
                },
            )
        } else {
            EmptyEnvironmentState(environments = environments)
        }
    }
}
